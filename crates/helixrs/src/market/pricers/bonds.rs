//! Bond valuations, callability, spreads and asset swaps.

use super::common::{
    OAS_ITERATION_CAP, ONE_BP, exact_step, exercise_steps, oas_solve, require_annuity,
    risky_on_view, step_credit,
};
use super::fx::today_rate_between;
use crate::cashflows::legs::{CurveByIndex, OneCurve};
use crate::core::scalar::Scalar;
use crate::core::sides::TradeSide;
use crate::core::solve::{SolveFailure, SolveTolerance, brent_monotone};
use crate::curves::discount::YieldCurve;
use crate::instruments::asset_swap::AssetSwap;
use crate::instruments::bonds;
use crate::instruments::bonds::zero_coupon::ZeroCouponBond;
use crate::instruments::pik::PaymentInKindBond;
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};
use crate::models::lattice::{
    DEFAULT_STEPS_PER_YEAR, DiscretizedAsset, HullWhiteLattice, TimeGrid,
};
use crate::qad::SecondOrderForward;

// --- CallableBond ------------------------------------------------------------

/// The rollback asset for a callable/puttable bond: face-scaled `(step, amount)`
/// cashflow injections plus `(step, dirty redemption, kind)` exercise entries,
/// all on exact grid slices, step-sorted. Amounts are **passive** — they are
/// contract terms — and enter the mode arithmetic as right-hand operands.
struct DiscretizedCallableBond {
    coupons: Vec<(usize, f64)>,
    exercises: Vec<(usize, f64, bonds::CallKind)>,
    last: usize,
}

impl DiscretizedCallableBond {
    /// Assembles the asset from `bond` on `grid`, injecting only flows strictly
    /// after `cut`. Make-whole entries are skipped — non-exercisable data.
    ///
    /// # Errors
    /// [`PricingError::Curve`] if a flow or exercise date is not an exact grid
    /// slice; the grid must be built with the bond's own mandatory dates.
    fn assemble(
        bond: &bonds::CallableBond,
        grid: &TimeGrid,
        cut: jiff::civil::Date,
        flows: &[(jiff::civil::Date, f64)],
    ) -> Result<Self, PricingError> {
        let scale = bond.bond.face / 100.0;
        let mut coupons = Vec::with_capacity(flows.len());
        for &(date, amount) in flows {
            coupons.push((exact_step(grid, date)?, amount * scale));
        }
        let maturity = bond.bond.maturity();
        // A call price is quoted per 100 of the face alive on its date —
        // the sinking-fund convention — and the asset is per 100 of the
        // original face, so the price is scaled by the fraction alive.
        // The accrued is already per 100 of the original face (it accrues
        // on the fraction alive) and is not scaled again. A paydown on
        // the call date is this slice's flow, added after exercise: the
        // holder receives it and the call retires the remainder. A
        // bullet's fraction is exactly one. A make-whole entry is
        // curve-dependent redemption: data only, non-exercisable here.
        let dirty_per_100 = |entry: &bonds::Callability, on: jiff::civil::Date| -> f64 {
            let alive = bond.bond.outstanding_fraction(on);
            match &entry.price {
                bonds::CallPrice::Clean(p) => p * alive + bond.bond.accrued(on),
                bonds::CallPrice::Dirty(p) => p * alive,
                bonds::CallPrice::MakeWhole { .. } => f64::NAN,
            }
        };
        let live: Vec<&bonds::Callability> = bond
            .schedule
            .iter()
            .filter(|e| !e.price.is_make_whole() && e.date < maturity)
            .collect();
        let exercises = exercise_steps(
            live,
            bond.american,
            grid,
            cut,
            |date| bond.bond.payment_date(date),
            |entry, on| dirty_per_100(entry, on) * scale,
        )?;
        Ok(Self::from_parts(coupons, exercises))
    }

    /// The asset from its step-placed flows and exercises, sorted, rolling
    /// back from its last flow.
    fn from_parts(
        mut coupons: Vec<(usize, f64)>,
        mut exercises: Vec<(usize, f64, bonds::CallKind)>,
    ) -> Self {
        let last = coupons.iter().map(|c| c.0).max().unwrap_or(0);
        coupons.sort_by_key(|(s, _)| *s);
        exercises.sort_by_key(|(s, _, _)| *s);
        DiscretizedCallableBond {
            coupons,
            exercises,
            last,
        }
    }
}

impl<R: Scalar> DiscretizedAsset<R> for DiscretizedCallableBond {
    fn last_step(&self) -> usize {
        self.last
    }

    fn adjust_values(&self, step: usize, _l: &HullWhiteLattice<R>, values: &mut [R]) {
        // Exercise first, on the ex-coupon continuation (the rolled-back values
        // exclude this slice's flows): a call on a coupon date redeems at the
        // clean price while the holder keeps that coupon, added after. The
        // decision compares passive values and freezes the exercised node to a
        // constant — the envelope theorem, not a kink.
        let lo = self.exercises.partition_point(|e| e.0 < step);
        let hi = self.exercises.partition_point(|e| e.0 <= step);
        for &(_, k, kind) in &self.exercises[lo..hi] {
            for v in values.iter_mut() {
                let exercised = match kind {
                    bonds::CallKind::Call => k < v.value(),
                    bonds::CallKind::Put => k > v.value(),
                };
                if exercised {
                    *v = R::from(k);
                }
            }
        }
        let lo = self.coupons.partition_point(|c| c.0 < step);
        let hi = self.coupons.partition_point(|c| c.0 <= step);
        for &(_, amount) in &self.coupons[lo..hi] {
            for v in values.iter_mut() {
                *v = *v + amount;
            }
        }
    }
}

impl bonds::CallableBond {
    /// The price and its first two sensitivities to a parallel continuous
    /// shift of the discounting at `oas`, from one lattice pass — effective
    /// duration, convexity and DV01 read off one [`LatticeMoments`].
    ///
    /// # Errors
    /// [`PricingError`] where the market lacks the bond's curves or the
    /// Hull-White parameters.
    pub fn effective_risk(
        &self,
        market: &crate::market::store::MarketContext,
        oas: f64,
    ) -> Result<LatticeMoments, PricingError> {
        effective_risk_of(self, market, oas)
    }

    /// Whether any entry can actually exercise before maturity after `cut` —
    /// make-whole entries cannot, and neither can entries on or past maturity.
    pub(crate) fn has_exercisable(&self, cut: jiff::civil::Date) -> bool {
        let maturity = self.bond.maturity();
        self.schedule
            .iter()
            .any(|c| !c.price.is_make_whole() && c.date > cut && c.date < maturity)
    }

    /// The grid every callable valuation runs on: the bond's own flow dates and
    /// exercisable call dates as exact slices, at the default density.
    ///
    /// `flows` are the bond's remaining dated flows after `valuation`, built
    /// once by the caller and shared with `assemble`.
    ///
    /// The grid runs to the **last mandatory date**, not to the maturity. Under
    /// a payment calendar the final payment can roll past the maturity — a
    /// bond maturing on a Saturday pays on the Monday — and
    /// [`TimeGrid::build_with_mandatory`] keeps only the anchors strictly
    /// inside its horizon, so a horizon at the maturity would drop that payment
    /// and `assemble` would fail to find its slice. When no payment rolls,
    /// the last mandatory date coincides with maturity.
    fn lattice_grid(
        &self,
        valuation: jiff::civil::Date,
        flows: &[(jiff::civil::Date, f64)],
    ) -> Result<TimeGrid, PricingError> {
        let mut mandatory: Vec<jiff::civil::Date> = flows.iter().map(|&(d, _)| d).collect();
        mandatory.extend(
            self.schedule
                .iter()
                .filter(|c| !c.price.is_make_whole())
                .map(|c| self.bond.payment_date(c.date)),
        );
        let horizon = mandatory
            .iter()
            .copied()
            .fold(self.bond.maturity(), jiff::civil::Date::max);
        TimeGrid::build_with_mandatory(valuation, horizon, DEFAULT_STEPS_PER_YEAR, &mandatory)
            .map_err(PricingError::Curve)
    }
}

impl PricingRiskFactors for bonds::CallableBond {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = RiskFactors::discounted_by(&self.collateral);
        if let Some(key) = &self.security_spread {
            base = base.spread_by(key);
        }
        if let Some(issuer) = &self.issuer {
            base = base.referencing(issuer);
            base.needs_market_recovery = true;
        }
        // The model parameters are declared only when something can exercise:
        // an empty (or make-whole-only) schedule prices by discounting alone,
        // and demanding a σ it will not read would be a false requirement. A
        // tagged bond with a live right goes on the lattice with its credit.
        Ok(if self.has_exercisable(jiff::civil::Date::MIN) {
            base.under_hull_white(self.bond.currency)
        } else {
            base
        })
    }
}

impl<R: Scalar> Priceable<R> for bonds::CallableBond {
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let valuation = view.as_of;
        // A tagged bond with nothing left to exercise is the risky bullet,
        // walked on its recovery grid; one with a live right rolls back on
        // the risky lattice below.
        if self.issuer.is_some() && !self.has_exercisable(valuation) {
            let scale = self.bond.face / 100.0;
            let flows: Vec<(jiff::civil::Date, R)> = self
                .bond
                .dated_flows_per_100(valuation)
                .into_iter()
                .map(|(date, amount)| (date, R::from(amount * scale)))
                .collect();
            return risky_on_view(
                &flows,
                |date| self.bond.current_face(date),
                self.bond.maturity(),
                view,
                "CallableBond",
            );
        }
        // The bullet degeneracy is an identity, not a tolerance: with nothing
        // exercisable the value IS the discounted flows, through the same body
        // a bare fixed-rate bond prices with.
        if !self.has_exercisable(valuation) {
            return bonds::curve_npv(&self.bond, &view.disc, valuation)
                .map_err(PricingError::Curve);
        }
        let params = view
            .hull_white
            .clone()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv without resolved Hull-White parameters",
                product: "CallableBond",
            })?;
        let flows = self.bond.dated_flows_per_100(valuation);
        let grid = self.lattice_grid(valuation, &flows)?;
        let lattice =
            HullWhiteLattice::build(params, grid, &view.disc).map_err(PricingError::Curve)?;
        let asset = DiscretizedCallableBond::assemble(self, lattice.grid(), valuation, &flows)?;
        let credit = match &self.issuer {
            None => None,
            Some(_) => Some(step_credit(
                lattice.grid(),
                |date| self.bond.current_face(date),
                view,
                "CallableBond",
            )?),
        };
        Ok(lattice.rollback_risky(&asset, R::from(0.0), credit.as_ref()))
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "CallableBond",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "CallableBond",
        })
    }
}

/// The clean price per 100 face of `bond` at a given **continuous** OAS, in the
/// caller's mode.
///
/// # Errors
/// [`PricingError`] from the lattice build or the curve queries.
pub fn clean_price_at_oas_with<R: Scalar>(
    bond: &bonds::CallableBond,
    view: &PricingView<'_, R>,
    oas: R,
) -> Result<R, PricingError> {
    if bond.issuer.is_some() {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "clean_price_at_oas on a credit-tagged callable",
            product: "CallableBond",
        });
    }
    let valuation = view.as_of;
    let params = view
        .hull_white
        .clone()
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "clean_price_at_oas without resolved Hull-White parameters",
            product: "CallableBond",
        })?;
    // Quoted at the bond's settlement, its settlement value: the flows
    // still owed there, rolled back to today and carried to settlement.
    let settlement = bond.bond.settlement_date(valuation);
    let flows = bond.bond.dated_flows_per_100(settlement);
    let grid = bond.lattice_grid(valuation, &flows)?;
    let lattice =
        HullWhiteLattice::build(params.clone(), grid, &view.disc).map_err(PricingError::Curve)?;
    let asset = DiscretizedCallableBond::assemble(bond, lattice.grid(), valuation, &flows)?;
    let to_settlement = view.disc.discount(settlement)?;
    let dirty = lattice.rollback(&asset, oas) / (bond.bond.face / 100.0) / to_settlement;
    Ok(dirty - bond.bond.accrued(settlement))
}

/// The continuous OAS implied by a quoted clean price — a **passive** solve.
///
/// The solve runs through the derivative-free projection: a spread is a passive
/// quantity, and a solve through an active view would record a lattice per
/// iterate for derivatives nothing reads. The lattice is built **once** on
/// the projection and re-rolled per iteration, and the iterates are Brent's:
/// the price is smooth and monotone in the spread, so an interpolated step
/// lands in a handful of rollbacks where bisection halves for tens.
///
/// # Errors
/// [`PricingError::UnbracketedSolve`] when no spread in the bracket reprices
/// the quote; the lattice and curve errors otherwise.
pub fn callable_oas_with<R: Scalar>(
    bond: &bonds::CallableBond,
    view: &PricingView<'_, R>,
    clean_price: f64,
) -> Result<f64, PricingError> {
    if bond.issuer.is_some() {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "callable_oas on a credit-tagged callable",
            product: "CallableBond",
        });
    }
    let passive = view.passive();
    let valuation = passive.as_of;
    let params = passive
        .hull_white
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "callable_oas without resolved Hull-White parameters",
            product: "CallableBond",
        })?;
    // Quoted at the bond's settlement, as `clean_price_at_oas_with` reads it.
    let settlement = bond.bond.settlement_date(valuation);
    let flows = bond.bond.dated_flows_per_100(settlement);
    let grid = bond.lattice_grid(valuation, &flows)?;
    let lattice = HullWhiteLattice::build(params.clone(), grid, &passive.disc)
        .map_err(PricingError::Curve)?;
    let asset = DiscretizedCallableBond::assemble(bond, lattice.grid(), valuation, &flows)?;
    let accrued = bond.bond.accrued(settlement);
    let scale = bond.bond.face / 100.0 * passive.disc.discount(settlement)?;
    // One asset, one lattice, re-rolled per iterate: the rollback reads the
    // asset and never writes it, so nothing is cloned per step.
    let clean_at = |s: f64| -> f64 { lattice.rollback(&asset, s) / scale - accrued };
    oas_solve(clean_at, clean_price)
}

/// The callable's clean price and its first two derivatives with respect to a
/// **parallel continuous shift** of the discounting, from one lattice pass.
///
/// The lattice-space sibling of
/// [`YieldMoments`](crate::instruments::bonds::YieldMoments): every effective
/// measure is a ratio of these three numbers, so a caller wanting duration,
/// convexity and DV01 together prices once and reads three.
///
/// The price is the **clean** price per 100 face, matching
/// [`clean_price_at_oas`](crate::market::bond_readings::clean_price_at_oas) and
/// [`callable_oas`](crate::market::bond_readings::callable_oas), so the ratios are in the units
/// the bond is quoted in.
///
/// # Not the risk vector's sum
///
/// This is **not** the sum of the bond's zero-rate risk ladder, and the two
/// should not be reconciled. That sum is `Σᵢ ∂P/∂paramᵢ · ∂paramᵢ/∂s`, and
/// `∂paramᵢ/∂s` depends on what the curve family *stores* — `1` for a zero-rate
/// pillar, `−τᵢ` for a log-discount one — so the bare sum is only the parallel
/// sensitivity under one parameterisation. These moments are taken from a
/// shift of the discounting itself and are family-independent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatticeMoments {
    /// The clean price per 100 face.
    pub price: f64,
    /// `∂P/∂s` for a parallel continuous shift `s`.
    pub first: f64,
    /// `∂²P/∂s²`.
    pub second: f64,
}

impl LatticeMoments {
    /// Effective duration: `−P′/P`.
    ///
    /// "Effective" because the exercise decision moves with the shift — the
    /// callable's cashflows are rate-dependent, so this is not its yield
    /// duration.
    #[must_use]
    pub fn effective_duration(self) -> f64 {
        -self.first / self.price
    }

    /// Effective convexity: `P″/P`. Negative where the call binds, which is
    /// the defining feature of a callable.
    #[must_use]
    pub fn effective_convexity(self) -> f64 {
        self.second / self.price
    }

    /// Effective DV01 per 100 face: the price change for a one-basis-point
    /// parallel shift.
    #[must_use]
    pub fn effective_dv01(self) -> f64 {
        -self.first / 10_000.0
    }
}

/// The callable's [`LatticeMoments`] at a given OAS: one lattice build, one
/// rollback, in second-order forward mode.
///
/// The OAS enters [`HullWhiteLattice::rollback`] as `exp(−(αᵢ + oas)·Δtᵢ)` — an
/// additive shift of the short rate at every node — and the Hull-White fit
/// absorbs a parallel curve shift into `α` the same way. So a shift of the OAS
/// *is* a parallel shift of the curve to this model, and seeding the OAS gives
/// the parallel-shift derivative exactly, with no bump and no second build.
///
/// Measured: pricing at OAS `s` and pricing on a curve shifted by `s` agree to
/// ~1e-14, provided the curve's pillars **span the bond**. Past the last pillar
/// the curve extrapolates, and bumping pillars there is not a parallel shift at
/// all — the seeded derivative stays well defined, but it will not agree with
/// such a bump, and the curve is what wants fixing.
///
/// Takes the **market** rather than a resolved view, unlike [`callable_oas_with`]
/// and [`clean_price_at_oas_with`] beside it. Those work in whatever mode the caller
/// is already in; this one needs second-order forward mode specifically, so it
/// does its own lifting rather than making every caller construct a `SecondOrderForward` view
/// to hand back.
///
/// # Errors
/// [`PricingError`] from the lattice build or the curve queries, and
/// [`PricingError::UnsupportedForProduct`] when the market resolved no
/// Hull-White parameters.
fn effective_risk_of(
    bond: &bonds::CallableBond,
    market: &crate::market::store::MarketContext,
    oas: f64,
) -> Result<LatticeMoments, PricingError> {
    let lifted = market.lift::<SecondOrderForward<f64>>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&bond.risk_factors()?)?;
    // The market lifts as constants; only the OAS carries the seed, so the
    // derivatives that come back are with respect to the shift and nothing
    // else.
    let priced = clean_price_at_oas_with(
        bond,
        &resolved,
        SecondOrderForward::with_derivatives(oas, 1.0, 0.0),
    )?;
    Ok(LatticeMoments {
        price: priced.value(),
        first: priced.first_derivative(),
        second: priced.second_derivative(),
    })
}

/// The z-spread implied by a bond's dirty price against a resolved view — a
/// **passive** solve, as the OAS is.
///
/// The kernel lives in [`bonds::z_spread_on_curve`]
/// over a bare curve, because a flat spread over a term structure needs no
/// market seam. This is the seam-side entry point, so a caller holding a
/// resolved view reaches it the same way it reaches
/// [`callable_oas_with`] — and so the two spreads, which coincide at zero
/// volatility, are requested through matching doors.
///
/// # Errors
/// [`PricingError::UnbracketedSolve`] when no spread in the bracket reprices
/// the quote; [`PricingError::SolverUnconverged`] on the cap; the curve errors
/// otherwise.
pub fn z_spread_with<R: Scalar>(
    bond: &bonds::FixedRateBond,
    view: &PricingView<'_, R>,
    price: f64,
    basis: crate::statics::securities::PriceBasis,
) -> Result<f64, PricingError> {
    let passive = view.passive();
    let settlement = bond.settlement_date(passive.as_of);
    bonds::z_spread_on_curve(bond, &passive.disc, price, basis, settlement)
        .map_err(spread_solve_error)
}

/// The z-spread implied by a structured note's dirty price per 100 of face —
/// the flat continuously-compounded spread `s` over the note's discounting for
/// which `Σ aᵢ·DF(tᵢ)·exp(−s·τᵢ)` reprices it: the note's twin of
/// [`z_spread_with`], and a **passive** solve as that is.
///
/// Each amount is projected through the spread-free view, so the coupons fix
/// where they would unmarked. The discounting is the note's own: a note marked
/// with a security spread solves the residual over it. The issuer's credit is
/// not read — a z-spread is a spread over discounting. `τ` is FlatSpread's
/// measure, so pinning the result as a flat security spread reprices the quote
/// exactly.
///
/// # Errors
/// [`PricingError::UnbracketedSolve`] when no spread in the bracket reprices
/// the quote; [`PricingError::SolverUnconverged`] on the cap; the fixing and
/// curve errors otherwise.
pub fn note_z_spread_with<R: Scalar>(
    note: &crate::instruments::structured::StructuredNote,
    view: &PricingView<'_, R>,
    dirty_price: f64,
) -> Result<f64, PricingError> {
    let passive = view.passive();
    let reference = passive.as_of;
    let curves = passive.spread_free();
    let per_100 = 100.0 / note.face;
    let mut terms: Vec<(f64, f64)> = Vec::new();
    for coupon in note.coupons.coupons() {
        let date = coupon.payment_date();
        if date <= reference {
            continue;
        }
        let amount = coupon
            .project_with(&curves, &curves.fixings, reference)?
            .amount;
        let tau = crate::curves::discount::year_fraction(reference, date)?;
        let df: f64 = passive.disc.discount(date)?;
        terms.push((tau, amount * per_100 * df));
    }
    bonds::solve_flat_spread(&terms, dirty_price).map_err(spread_solve_error)
}

/// The spread kernel's failure, in the seam's own taxonomy.
fn spread_solve_error(e: bonds::SpreadSolveError) -> PricingError {
    match e {
        bonds::SpreadSolveError::Unbracketed { lo, hi } => {
            PricingError::UnbracketedSolve { lo, hi }
        }
        bonds::SpreadSolveError::Unconverged {
            residual,
            iterations,
        } => PricingError::SolverUnconverged {
            solver: "z_spread",
            residual,
            iterations,
        },
        bonds::SpreadSolveError::Curve(e) => PricingError::Curve(e),
    }
}

// --- FloatingRateNote --------------------------------------------------------

impl PricingRiskFactors for bonds::FloatingRateNote {
    /// A capped or floored note also reads the currency's cap vol surface. A
    /// tagged note with a cap or floor is refused here, before any market is
    /// asked — the option would need survival weighting the strip does not
    /// carry — as is a cap on a note geared at or below zero, which has no
    /// caplet form.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let optioned = self.cap.is_some() || self.floor.is_some();
        if optioned && self.issuer.is_some() {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "a cap or floor on a credit-tagged note",
                product: "FloatingRateNote",
            });
        }
        if optioned && self.gearing <= 0.0 {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "a cap or floor on a note geared at or below zero",
                product: "FloatingRateNote",
            });
        }
        let mut base = RiskFactors::discounted_by(&self.collateral).projecting(&self.index);
        if let Some(key) = &self.security_spread {
            base = base.spread_by(key);
        }
        if optioned {
            base = base.with_cap_vols(self.currency);
        }
        if let Some(issuer) = &self.issuer {
            base = base.referencing(issuer);
            base.needs_market_recovery = true;
        }
        Ok(base)
    }
}

impl<R: Scalar> Priceable<R> for bonds::FloatingRateNote {
    /// The coupon leg on discount and projection — the redemption of face is a
    /// coupon of that leg, not a term added beside it — survival-weighted with
    /// recovery of face when the note is tagged. A capped or floored note is
    /// the leg less the cap's strip plus the floor's: a capped coupon pays
    /// `min(r, K) = r − max(r − K, 0)`; the shapes that cannot carry one were
    /// refused by the declaration.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let as_of = view.as_of;
        if self.cap.is_some() || self.floor.is_some() {
            let mut value = self
                .coupons
                .npv(&view.disc, &view.curve_for(&self.index)?, &view.fixings)
                .map_err(PricingError::from)?;
            if let Some(cap) = &self.cap_strip {
                value = value - cap.npv(view)?;
            }
            if let Some(floor) = &self.floor_strip {
                value = value + floor.npv(view)?;
            }
            return Ok(value);
        }
        if self.issuer.is_some() {
            // Every payment the leg makes, the redemption among them. Projected
            // rather than rebuilt as `rate · notional · year_fraction`, which is
            // zero for a redemption and would drop the face.
            let mut flows: Vec<(jiff::civil::Date, R)> = Vec::new();
            for coupon in self.coupons.coupons() {
                if coupon.payment_date() <= as_of {
                    continue;
                }
                let fwd = view.curve_of(coupon.index());
                let flow = coupon.project(fwd, &view.fixings, as_of)?;
                flows.push((coupon.payment_date(), flow.amount));
            }
            // Recovery pays on the face alive at default, which an amortiser
            // has paid down.
            return risky_on_view(
                &flows,
                |date| self.current_face(date),
                self.maturity,
                view,
                "FloatingRateNote",
            );
        }
        // The leg is the note's whole schedule, so its value is the note's.
        self.coupons
            .npv(&view.disc, &view.curve_for(&self.index)?, &view.fixings)
            .map_err(Into::into)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "FloatingRateNote",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "FloatingRateNote",
        })
    }
}

// --- the note's quoted measures ----------------------------------------------
//
// A note can be priced through the seam above; these are what it is *quoted*
// in. Those that project coupons need a view, which is why they live here
// rather than in `instruments`.

impl bonds::FloatingRateNote {
    /// The projected flows per 100 face strictly after the view's reference
    /// date: each of the leg's coupons on its own date, the redemption of face
    /// at maturity among them.
    ///
    /// # Errors
    /// A missing historical fixing, or a curve query.
    pub fn projected_flows_per_100<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<Vec<(jiff::civil::Date, R)>, PricingError> {
        let as_of = view.as_of;
        let fwd = view.projection();
        let scale = 100.0 / self.face;
        let mut flows = Vec::new();
        for coupon in self.coupons.coupons() {
            if coupon.payment_date() <= as_of {
                continue;
            }
            // The redemption is a coupon of the leg and comes through this walk
            // like any other, so nothing is appended after it.
            let flow = coupon.project(Some(fwd), &view.fixings, as_of)?;
            flows.push((coupon.payment_date(), flow.amount * scale));
        }
        Ok(flows)
    }

    /// The accrued on the running coupon, per 100 face.
    ///
    /// The rate is the running period's, which has already reset whenever the
    /// note is seasoned — so this reads a published fixing, not a projection,
    /// exactly as the coupon itself does.
    ///
    /// # Errors
    /// A missing historical fixing, or a curve query.
    pub fn accrued_per_100<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<f64, PricingError> {
        use crate::cashflows::coupons::AnyCoupon;
        let passive = view.passive();
        let as_of = passive.as_of;
        let fwd = passive.projection();
        let scale = 100.0 / self.face;
        for coupon in self.coupons.coupons() {
            let AnyCoupon::Ibor(c) = coupon else { continue };
            if c.accrual_start <= as_of && as_of < c.accrual_end {
                let rate: f64 = coupon.rate(Some(fwd), &passive.fixings, as_of)?;
                let elapsed = c.day_count.year_fraction(c.accrual_start, as_of);
                return Ok(rate * c.notional * elapsed * scale);
            }
        }
        Ok(0.0)
    }

    /// The **discount margin**: the flat continuously-compounded spread on the
    /// *discount* curve that reprices the note's quoted clean price.
    ///
    /// The number an FRN actually trades on. Solved passively — a margin is a
    /// quoted quantity read off a price, so the iterations record nothing.
    ///
    /// The projected amounts and base discount factors are snapshotted **once**
    /// before the loop. They cannot depend on the margin: it sits on the
    /// discounting, not the projection. That is what makes each iteration one
    /// `exp` per flow with no curve queries at all — and it is an assumption
    /// this speed rests on, so a future variant that spread the projection must
    /// not inherit the snapshot.
    ///
    /// # Errors
    /// [`PricingError::UnbracketedSolve`] when no margin in `[−10%, 30%]`
    /// reproduces the quote; [`PricingError::SolverUnconverged`] on the cap;
    /// the fixing and curve errors otherwise.
    pub fn discount_margin_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        quoted_clean: f64,
    ) -> Result<f64, PricingError> {
        let passive = view.passive();
        let reference = passive.as_of;
        let target = quoted_clean + self.accrued_per_100(&passive)?;
        // (τ on the spread's own measure, amount·DF): everything the loop needs.
        let mut terms: Vec<(f64, f64)> = Vec::new();
        for (date, amount) in self.projected_flows_per_100(&passive)? {
            let tau = crate::curves::discount::year_fraction(reference, date)
                .map_err(PricingError::Curve)?;
            let df: f64 = passive.disc.discount(date)?;
            terms.push((tau, amount * df));
        }
        let price_at = |m: f64| -> f64 {
            terms
                .iter()
                .map(|&(tau, pv)| pv * (-m * tau).exp())
                .sum::<f64>()
        };
        let (lo, hi) = MARGIN_BRACKET;
        match brent_monotone(
            price_at,
            lo,
            hi,
            target,
            SolveTolerance::default(),
            OAS_ITERATION_CAP,
        ) {
            Ok(solved) => Ok(solved.value),
            Err(SolveFailure::Unbracketed { .. }) => Err(PricingError::UnbracketedSolve { lo, hi }),
            Err(SolveFailure::Unconverged {
                residual,
                iterations,
            }) => Err(PricingError::SolverUnconverged {
                solver: "discount_margin",
                residual,
                iterations,
            }),
        }
    }

    /// The **simple margin**: `((100 − clean)/years)/100 + quoted margin`, the
    /// years measured from `settlement` to maturity on the index day count.
    ///
    /// A closed-form shortcut to the discount margin — the pull-to-par spread
    /// over the note's remaining life, added to what it already pays. No curve,
    /// no projection, no solve; a matured note returns its quoted margin.
    #[must_use]
    pub fn simple_margin(&self, quoted_clean: f64, settlement: jiff::civil::Date) -> f64 {
        let years = self.day_count.year_fraction(settlement, self.maturity);
        if years <= 0.0 {
            return self.quoted_margin;
        }
        ((100.0 - quoted_clean) / years) / 100.0 + self.quoted_margin
    }

    /// **Spread duration**: the note's sensitivity to a flat continuous overlay
    /// on its discounting — its dominant risk, and of order the time to
    /// maturity, against a rate duration that resets to near zero each period.
    ///
    /// Taken by
    /// [`pv_weighted_time`](crate::instruments::bonds::pv_weighted_time) — the
    /// same call that produces Macaulay duration in yield space. Not an
    /// analogous formula: the same one. Passing a zero yield on a continuous
    /// basis makes the discount factor exactly one, so the body reduces to
    /// `Σ pvᵢ·exp(−s·τᵢ)` and its seeded derivative is the `t`-weighted moment.
    ///
    /// # Errors
    /// A missing historical fixing, or a curve query.
    pub fn spread_duration_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<f64, PricingError> {
        let passive = view.passive();
        let reference = passive.as_of;
        let mut terms: Vec<(f64, f64)> = Vec::new();
        for (date, amount) in self.projected_flows_per_100(&passive)? {
            let tau = crate::curves::discount::year_fraction(reference, date)
                .map_err(PricingError::Curve)?;
            let df: f64 = passive.disc.discount(date)?;
            terms.push((tau, amount * df));
        }
        Ok(crate::instruments::bonds::pv_weighted_time(
            &terms,
            0.0,
            crate::statics::conventions::YieldBasis::continuous(),
        ))
    }
}

/// The bracket a discount margin is searched over — the spread bracket, since
/// a margin is a spread.
const MARGIN_BRACKET: (f64, f64) = (-0.10, 0.30);

// --- PaymentInKindBond ---------------------------------------------------------

impl PricingRiskFactors for PaymentInKindBond {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let base = RiskFactors::discounted_by(&self.collateral);
        Ok(match &self.security_spread {
            Some(key) => base.spread_by(key),
            None => base,
        })
    }
}

impl<R: Scalar> Priceable<R> for PaymentInKindBond {
    /// The one cash event: the accreted redemption at maturity, discounted on
    /// the collateral curve (with any composed security spread). The
    /// accretion factor is contract data and enters as a constant.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let maturity = self.bond.maturity();
        if maturity <= view.as_of {
            return Ok(R::additive_identity());
        }
        let redemption = self.redemption_per_100() * (self.bond.face / 100.0);
        Ok(view.disc.discount(maturity)? * redemption)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "PaymentInKindBond",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "PaymentInKindBond",
        })
    }
}

// --- AssetSwap -------------------------------------------------------------------

impl PricingRiskFactors for AssetSwap {
    /// The bond's collateral curve — the risk-free curve of its currency —
    /// and the index's projection curve. A declared security spread is
    /// deliberately **not** composed: the spread this package quotes is the
    /// one over risk-free.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.bond.collateral).projecting(&self.index))
    }
}

impl AssetSwap {
    /// The date the bond's flows are cut at: the later of the package's start
    /// and the valuation date. A flow paid on or before the start is the
    /// seller's.
    fn cut(&self, as_of: jiff::civil::Date) -> jiff::civil::Date {
        self.start.max(as_of)
    }

    /// Whether the exchanges dated [`start`](AssetSwap::start) are still to
    /// come. A package settling today exchanges today, so they count; once the
    /// start is past they have been paid, like every other past flow.
    fn settles_ahead(&self, as_of: jiff::civil::Date) -> bool {
        self.start >= as_of
    }

    /// The bond's risk-free present value: its flows paid after the package
    /// starts and after the valuation date, on the collateral curve, in the
    /// bond's face.
    ///
    /// # Errors
    /// Whatever the curve reports.
    pub fn bond_value<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        bonds::curve_npv(&self.bond.bond, &view.disc, self.cut(view.as_of))
            .map_err(PricingError::Curve)
    }

    /// The floating spread annuity on `notional`: `notional · Σ τⱼ·DF(tⱼ₊₁)`
    /// over the periods paid after the valuation date.
    ///
    /// # Errors
    /// Whatever the curve reports.
    pub fn annuity<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        notional: f64,
    ) -> Result<R, PricingError> {
        Ok(self.floating_per_unit(view)?.1 * notional)
    }

    /// The floating leg on a unit notional: its index part with the notional
    /// exchanges, `Σ τ·F·DF + DF(end) − DF(start)`, and its annuity `Σ τ·DF`.
    ///
    /// On one curve, with nothing fixed, the index part telescopes to zero. It
    /// is not assumed to: a projection curve apart from the discount curve,
    /// or a reset already in the store, is what moves it.
    fn floating_per_unit<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<(R, R), PricingError> {
        let (coupons, bpv) =
            self.floating
                .npv_and_bpv(&view.disc, &OneCurve(view.projection()), &view.fixings)?;
        let mut index = coupons;
        if let Some(&end) = self.float_schedule.last()
            && end > view.as_of
        {
            index = index + view.disc.discount(end)?;
        }
        if self.settles_ahead(view.as_of) {
            index = index - view.disc.discount(self.start)?;
        }
        Ok((index, bpv / ONE_BP))
    }

    /// Everything in the package but the spread leg, to the buyer:
    /// `I − PV_bond + P_dirty·N·DF(start)`. Returned with the annuity on the
    /// convention's notional, which the spread multiplies.
    fn unspread<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<(R, R), PricingError> {
        let notional = self.annuity_notional();
        let (index, annuity) = self.floating_per_unit(view)?;
        let mut value = index * notional - self.bond_value(view)?;
        if self.settles_ahead(view.as_of) {
            value = value + view.disc.discount(self.start)? * self.proceeds();
        }
        Ok((value, annuity * notional))
    }

    /// The spread that zeroes the package — `−(I − PV_bond + P_dirty·N·DF(start))
    /// / A` on the convention's notional — read off in closed form, since the
    /// package is linear in the spread. Positive for a bond trading cheap to
    /// the curve.
    ///
    /// # Errors
    /// [`PricingError::DegenerateAnnuity`] when no floating period survives
    /// the valuation date; otherwise whatever the curves or the fixing store
    /// report.
    pub fn par_asset_swap_spread<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let (value, annuity) = self.unspread(view)?;
        require_annuity(&annuity, "par_spread", "AssetSwap")?;
        Ok(-value / annuity)
    }
}

impl<R: Scalar> Priceable<R> for AssetSwap {
    /// To the buyer, `s·A + I − PV_bond + P_dirty·N·DF(start)`: the spread
    /// received and the index leg against what the bond is worth over what
    /// was paid for it. Zero at the par spread; negated for the seller.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (value, annuity) = self.unspread(view)?;
        Ok((annuity * self.spread + value) * self.sign())
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "AssetSwap",
        })
    }

    /// The par asset-swap spread.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.par_asset_swap_spread(view)
    }
}

// --- the cross-currency asset swap -----------------------------------------------

impl PricingRiskFactors for crate::instruments::asset_swap::CrossCurrencyAssetSwap {
    /// The floating currency's curve and index, and the bond's currency under
    /// the floating currency's CSA.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.float_discount)
            .projecting(&self.package.index)
            .also_discounted_by(&self.bond_discount))
    }
}

impl crate::instruments::asset_swap::CrossCurrencyAssetSwap {
    /// Everything but the spread leg, to the buyer in the floating currency,
    /// `I_Y − S·PV_bond + P_dirty·N·fx_rate·DF_Y(start)`, with the annuity on
    /// `N_Y` the spread multiplies.
    fn unspread<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<(R, R), PricingError> {
        let package = &self.package;
        let notional = self.float_notional();
        let (index, annuity) = package.floating_per_unit(view)?;
        let foreign = view
            .foreign
            .as_ref()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv without the bond currency's curve under the floating CSA",
                product: "CrossCurrencyAssetSwap",
            })?;
        let bond = bonds::curve_npv(&package.bond.bond, foreign, package.cut(view.as_of))
            .map_err(PricingError::Curve)?;
        let pair = crate::marketdata::fx::CurrencyPair::new(
            package.bond.bond.currency,
            self.float_currency,
        );
        let spot = today_rate_between(view, pair, foreign, &view.disc, "CrossCurrencyAssetSwap")?;
        let mut value = index * notional - bond * spot;
        if package.settles_ahead(view.as_of) {
            value =
                value + view.disc.discount(package.start)? * (package.proceeds() * self.fx_rate);
        }
        Ok((value, annuity * notional))
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::asset_swap::CrossCurrencyAssetSwap {
    /// To the buyer, `s·A_Y + I_Y − S·PV_bond + P_dirty·N·fx_rate·DF_Y(start)`;
    /// negated for the seller.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (value, annuity) = self.unspread(view)?;
        Ok((annuity * self.package.spread + value) * self.package.sign())
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "CrossCurrencyAssetSwap",
        })
    }

    /// The spread that zeroes the package, in closed form.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (value, annuity) = self.unspread(view)?;
        require_annuity(&annuity, "par_spread", "CrossCurrencyAssetSwap")?;
        Ok(-value / annuity)
    }
}

// --- the zero-coupon bond --------------------------------------------------------

impl PricingRiskFactors for ZeroCouponBond {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral))
    }
}

impl<R: Scalar> Priceable<R> for ZeroCouponBond {
    /// `side · N · (DF(maturity) − P·DF(settlement))`, wholly off the discount
    /// curve, where `P = 1 − d·τ` is the quoted price per unit of face.
    ///
    /// **The deposit's shape, and for the deposit's reasons.** A zero is a
    /// purchase: money out at settlement, the face back at maturity. Valuing it
    /// as the face alone would report a number that could not be zero and so
    /// admits no par rate; valuing it as the price discounted would report the
    /// present value of what was *paid*, which is not a position in anything.
    ///
    /// Three datings, the middle one as the deposit's: past the settlement the
    /// money has gone out and only the redemption is still owed; past the
    /// maturity there is nothing.
    ///
    /// **Nothing is read from the fixing store.** A zero names no index; a
    /// published rate on its dates belongs to some other instrument.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let as_of = view.as_of;
        if self.maturity <= as_of {
            return Ok(R::additive_identity());
        }
        let redemption = view.disc.discount(self.maturity)?;
        let value = if self.settlement < as_of {
            redemption
        } else {
            redemption - view.disc.discount(self.settlement)? * self.price()
        };
        Ok(value * (self.position.sign() * self.face))
    }

    /// The fair discount yield: `(1 − DF(maturity)/DF(settlement))/τ`, at which
    /// the zero is worth nothing.
    ///
    /// The same expression the value is built from, solved for the rate rather
    /// than for the money — so the quote and the valuation cannot disagree
    /// about what par means. **A rate on the face**, like the quote it inverts.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let tau = self.year_fraction();
        if tau <= 0.0 {
            return Err(PricingError::DegenerateAnnuity {
                entry_point: "par_rate",
                product: "ZeroCouponBond",
            });
        }
        let ratio = view.disc.discount(self.maturity)? / view.disc.discount(self.settlement)?;
        Ok((-ratio + 1.0) / tau)
    }

    /// Unsupported: a zero has no floating side for a margin to sit on, so a
    /// breakeven spread would be a number with no contract behind it — the
    /// money-market deposit refuses for the same reason.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "ZeroCouponBond",
        })
    }
}
