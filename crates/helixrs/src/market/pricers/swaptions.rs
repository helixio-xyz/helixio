//! European and Bermudan swaptions and callable swaps.

mod exercise;
mod portfolio;
mod simulation;
use super::common::{ONE_BP, hull_white_parameters, require_annuity};
use crate::cashflows::coupons::Direction;
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::instruments::swaptions::{
    BermudanSwaption, CallableSwap, EuropeanSwaption, SwaptionEngine, SwaptionSettlement,
    SwaptionUnderlying,
};
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};
use crate::models::lattice::{
    DEFAULT_STEPS_PER_YEAR, DiscretizedAsset, HullWhiteLattice, TimeGrid,
};
pub use portfolio::{BermudanPortfolio, ExerciseRegion};
pub use simulation::{Gaussian2, least_squares_mc};

// --- Swaptions ---------------------------------------------------------------

/// The underlying's forward swap rate and its fixed-leg annuity
/// `Σ τ_i·N·P(t, T_i)` — the two curve quantities the option formula needs,
/// both read off the swap's own legs. The annuity is reported **positive**
/// whichever side pays fixed: the option formula supplies the sign.
///
/// # Errors
/// [`PricingError::DegenerateAnnuity`] when no fixed coupon survives the
/// as-of filter.
fn forward_and_annuity<R: Scalar>(
    underlying: &SwaptionUnderlying,
    view: &PricingView<'_, R>,
    product: &'static str,
) -> Result<(R, R), PricingError> {
    let floating = underlying.floating().npv(
        &view.disc,
        &view.curve_for(underlying.index())?,
        &view.fixings,
    )?;
    let fixed = underlying.fixed();
    let signed_annuity = fixed.bpv(&view.disc)? / ONE_BP;
    require_annuity(&signed_annuity, "npv", product)?;
    let forward = -floating / signed_annuity;
    let annuity = signed_annuity * fixed.direction().sign();
    Ok((forward, annuity))
}

/// The deterministic basis spread a Hull-White swaption strikes on, entering
/// on `start` the fixed periods `entered` as `(payment date, accrual)`:
/// `s = (P(S) − P(tₙ) − FL)/A` per unit notional, so that the discount par leg the one-factor
/// model values, `P(S) − P(tₙ)`, less `(K + s)·A` is the delivered swap's own
/// value `FL − K·A`. `FL` is the present value of the floating coupons whose
/// accrual starts on or after `S`, off the index's projection curve — the
/// payment lag, a projection curve other than the discount curve and a float
/// schedule other than the fixed one are all in it. In the mode, so the
/// basis carries its curve risk.
fn hull_white_basis<R: Scalar>(
    underlying: &SwaptionUnderlying,
    start: jiff::civil::Date,
    entered: &[(jiff::civil::Date, f64)],
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    let Some(&(last, _)) = entered.last() else {
        return Ok(R::additive_identity());
    };
    let coupons: Vec<crate::cashflows::coupons::AnyCoupon> = underlying
        .floating()
        .coupons()
        .iter()
        .filter(|c| c.accrual_start().is_some_and(|d| d >= start))
        .cloned()
        .collect();
    let floating = crate::cashflows::legs::Leg::new(coupons, Direction::Receive).npv(
        &view.disc,
        &view.curve_for(underlying.index())?,
        &view.fixings,
    )? / underlying.notional();
    let mut annuity = R::additive_identity();
    for (pay, tau) in entered {
        annuity = annuity + view.disc.discount(*pay)? * *tau;
    }
    let par = view.disc.discount(start)? - view.disc.discount(last)?;
    Ok((par - floating) / annuity)
}

/// The par-yield cash annuity: `DF(S)·N·Σ τₖ·(1 + F/f)^(−f·tₖ)` over the
/// fixed periods entered on or after the expiry, with `S` the first entered
/// period's accrual start, `tₖ` the fixed day count's year fraction from `S`
/// to each payment and `f` the fixed leg's periods a year — the fixed leg
/// discounted at the forward swap rate itself, as the ISDA cash-settlement
/// par yield curve method defines it. In the mode, so its
/// rate sensitivity flows through the forward.
///
/// `S` rather than the expiry: ISDA 2006 §18.2 values the cash settlement
/// amount as of the Cash Settlement Payment Date, the swap's effective date,
/// so the annuity anchors on the first fixed coupon's accrual start. The two
/// coincide for a swap starting on the expiry; for the market's spot-starting
/// underlying they differ by the spot lag.
fn cash_annuity<R: Scalar>(
    underlying: &SwaptionUnderlying,
    expiry: jiff::civil::Date,
    forward: R,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    use crate::cashflows::coupons::AnyCoupon;
    let day_count = underlying
        .fixed()
        .coupons()
        .iter()
        .find_map(|c| match c {
            AnyCoupon::Fixed(f) => Some(f.day_count),
            _ => None,
        })
        .ok_or(PricingError::UnsupportedForProduct {
            entry_point: "cash settlement without a fixed coupon to discount",
            product: "EuropeanSwaption",
        })?;
    let periods = underlying.periods_entered_on(expiry);
    let Some(settles) = underlying
        .fixed_periods()
        .into_iter()
        .map(|(start, _, _)| start)
        .find(|start| *start >= expiry)
    else {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "cash settlement with no fixed period after the expiry",
            product: "EuropeanSwaption",
        });
    };
    // The fixed leg's frequency, from its own period count over its tenor.
    let per_year = (crate::core::convert::count_to_f64(periods.len()) / underlying.tenor_years())
        .round()
        .max(1.0);
    let log_growth = (forward / per_year + 1.0).ln();
    let mut annuity = R::additive_identity();
    for (pay, tau) in periods {
        let t = day_count.year_fraction(settles, pay);
        annuity = annuity + (log_growth * (-(per_year * t))).exponential() * tau;
    }
    let df = view.disc.discount(settles).map_err(PricingError::Curve)?;
    Ok(df * annuity * underlying.notional())
}

/// A payer is a call on the forward swap rate, a receiver a put.
fn option_kind(kind: crate::statics::conventions::Side) -> crate::models::analytic::OptionKind {
    match kind {
        crate::statics::conventions::Side::Payer => crate::models::analytic::OptionKind::Call,
        crate::statics::conventions::Side::Receiver => crate::models::analytic::OptionKind::Put,
    }
}

impl EuropeanSwaption {
    /// What exercising at expiry is worth, in money of the expiry: the
    /// annuity its settlement states times the intrinsic on `view`'s forward
    /// swap rate, zero out of the money.
    ///
    /// # Errors
    /// Whatever the curves, or the settlement's annuity, report.
    pub(crate) fn exercise_value(&self, view: &PricingView<'_, f64>) -> Result<f64, PricingError> {
        let (forward, annuity) = forward_and_annuity(&self.underlying, view, "EuropeanSwaption")?;
        let annuity = match self.settlement {
            SwaptionSettlement::Physical => annuity,
            SwaptionSettlement::Cash => cash_annuity(&self.underlying, self.expiry, forward, view)?,
        };
        let intrinsic = ((forward - self.strike) * option_kind(self.kind).sign()).max(0.0);
        Ok(intrinsic * annuity / view.disc.discount(self.expiry)?)
    }

    /// The option's passive value at a stated flat volatility under the
    /// resolved surface's convention — Bachelier for a normal surface,
    /// Black-76 for a lognormal one — with the surface's own vol replaced.
    /// Surface engine only: a Hull-White swaption states no flat vol.
    ///
    /// # Errors
    /// As [`Priceable::npv`], and `UnsupportedForProduct` under the Hull-White
    /// engine.
    pub fn npv_at_vol(&self, view: &PricingView<'_, f64>, vol: f64) -> Result<f64, PricingError> {
        if self.engine != SwaptionEngine::Surface {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "npv_at_vol under the Hull-White engine",
                product: "EuropeanSwaption",
            });
        }
        let valuation = view.as_of;
        if self.expiry <= valuation {
            return Ok(0.0);
        }
        let surface = view
            .swaption_vol
            .as_ref()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv_at_vol without a resolved swaption vol surface",
                product: "EuropeanSwaption",
            })?;
        let (forward, annuity) = forward_and_annuity(&self.underlying, view, "EuropeanSwaption")?;
        let t = surface.day_count().year_fraction(valuation, self.expiry);
        let kind = option_kind(self.kind);
        // Replace only the volatility. The smile's displacement also
        // applies when solving a premium back to its implied volatility.
        let undiscounted = surface
            .undiscounted(forward, self.strike, vol, t, kind)
            .map_err(|_| PricingError::UnsupportedForProduct {
                entry_point: "a non-positive forward or strike under a lognormal surface",
                product: "EuropeanSwaption",
            })?;
        Ok(undiscounted * annuity)
    }
}

impl PricingRiskFactors for EuropeanSwaption {
    /// Discounts on the underlying's collateral and projects its index; the
    /// surface engine declares the currency's swaption vols, the Hull-White
    /// engine the currency's model parameters — each only what it will read.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let u = &self.underlying;
        let base = RiskFactors::discounted_by(u.collateral()).projecting(u.index());
        Ok(match self.engine {
            SwaptionEngine::Surface => base.with_swaption_vols(u.currency()),
            SwaptionEngine::HullWhite => base.under_hull_white(u.currency()),
        })
    }
}

impl<R: Scalar> Priceable<R> for EuropeanSwaption {
    /// Under the surface engine, `annuity · Black-or-Bachelier(F, K, σ, T)`
    /// with the formula chosen by the surface's convention and `σ` read at
    /// `(T, tenor)` **in the mode**, so vega per node flows. Under Hull-White,
    /// the Jamshidian kernel on the underlying's fixed payments after expiry.
    /// An expired option is worth nothing.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let valuation = view.as_of;
        if self.expiry <= valuation {
            return Ok(R::additive_identity());
        }
        match self.engine {
            SwaptionEngine::Surface => {
                let surface =
                    view.swaption_vol
                        .as_ref()
                        .ok_or(PricingError::UnsupportedForProduct {
                            entry_point: "npv without a resolved swaption vol surface",
                            product: "EuropeanSwaption",
                        })?;
                let (forward, annuity) =
                    forward_and_annuity(&self.underlying, view, "EuropeanSwaption")?;
                let annuity = match self.settlement {
                    SwaptionSettlement::Physical => annuity,
                    SwaptionSettlement::Cash => {
                        cash_annuity(&self.underlying, self.expiry, forward, view)?
                    }
                };
                let t = surface.day_count().year_fraction(valuation, self.expiry);
                // The market quotes a swaption smile against the forward, so
                // the read takes the instrument's forward and strike.
                let vol = surface
                    .vol_at(t, self.underlying.tenor_years(), forward, self.strike)
                    .map_err(|e| {
                        PricingError::MarketData(crate::marketdata::MarketDataError::from(e))
                    })?;
                let kind = option_kind(self.kind);
                let undiscounted = surface
                    .undiscounted(forward, self.strike, vol, t, kind)
                    .map_err(|_| PricingError::UnsupportedForProduct {
                        entry_point: "a non-positive forward or strike under a lognormal surface",
                        product: "EuropeanSwaption",
                    })?;
                Ok(undiscounted * annuity)
            }
            SwaptionEngine::HullWhite => {
                if self.settlement == SwaptionSettlement::Cash {
                    return Err(PricingError::UnsupportedForProduct {
                        entry_point: "cash settlement under the Hull-White engine",
                        product: "EuropeanSwaption",
                    });
                }
                let params = hull_white_parameters(view, "EuropeanSwaption")?;
                let entered: Vec<(jiff::civil::Date, jiff::civil::Date, f64)> = self
                    .underlying
                    .fixed_periods()
                    .into_iter()
                    .filter(|(start, _, _)| *start >= self.expiry)
                    .collect();
                // The par strike is paid where the delivered swap starts — a
                // spot lag after expiry in the market's standard — not on the
                // expiry: Jamshidian's decomposition runs its bond options from
                // the swap's first reset.
                let start = entered.first().map_or(self.expiry, |(s, _, _)| *s);
                let paid: Vec<(jiff::civil::Date, f64)> =
                    entered.iter().map(|(_, pay, tau)| (*pay, *tau)).collect();
                let basis = hull_white_basis(&self.underlying, start, &paid, view)?;
                let (dates, accruals): (Vec<jiff::civil::Date>, Vec<f64>) =
                    paid.into_iter().unzip();
                let payer = matches!(self.kind, crate::statics::conventions::Side::Payer);
                let per_unit = crate::models::short_rate::swaption_from(
                    &params,
                    &view.disc,
                    self.expiry,
                    start,
                    &dates,
                    &accruals,
                    basis + self.strike,
                    payer,
                )
                .map_err(PricingError::Curve)?;
                Ok(per_unit * self.underlying.notional())
            }
        }
    }

    /// The underlying's forward swap rate — the level the strike is measured
    /// against.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(forward_and_annuity(&self.underlying, view, "EuropeanSwaption")?.0)
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "EuropeanSwaption",
        })
    }
}

/// One remaining fixed payment seen from an exercise slice: the affine
/// factors `(A, B)` of its discount bond and its coupon `(K + s)·τ` (plus
/// the unit redemption on the last), `s` the slice's basis spread.
type AffinePayment<R> = (R, R, R);

/// The rollback asset for a Bermudan swaption: per exercise slice, the
/// affine factors of every remaining fixed payment's discount bond seen from
/// that date, so the co-terminal swap's model value at a node is
/// `N·(P(t,S) − Σ c_i·A_i·e^{−B_i·r})` with `c_i = (K + s)·τ_i` (`s` the basis
/// spread that strikes on the swap's own floating leg), the unit redemption
/// on the last, and `P(t,S)` the par leg at the delivered swap's start. The
/// factors are **in the mode** — they carry the curve's and
/// the parameters' sensitivities — and the exercise decision compares passive
/// values, freezing nothing: the exercised node takes the model value, which
/// is itself active.
struct DiscretizedBermudan<R: Scalar> {
    /// `(step, the curve forward f(0, t) the factors were built on, remaining
    /// payments as (A, B, coupon))`, ascending by step. The forward is kept so
    /// the factors can be re-keyed to the lattice's own at each slice.
    exercises: Vec<(usize, R, Vec<AffinePayment<R>>)>,
    notional: f64,
    /// `+1` for a payer (the holder receives `1 − bond`), `−1` for a receiver.
    sign: f64,
    last: usize,
}

// Physical delivery. Write each floating amount as a pair of discount
// bonds plus a deterministic adjustment at payment. This is exact for a
// single-curve par reset paid at accrual end. With a separate projection
// or lag it freezes the basis while matching the initial coupon PV.
fn scheduled_exercise<R: Scalar>(
    swap: &crate::VanillaSwap,
    rebate: (f64, i32),
    date: jiff::civil::Date,
    params: &crate::market::context::HullWhiteParameters<R>,
    view: &PricingView<'_, R>,
) -> Result<Vec<AffinePayment<R>>, PricingError> {
    affine_terms(
        scheduled_payments(swap, rebate, date, view)?,
        date,
        params,
        view,
    )
}

type Dated<R> = Vec<(jiff::civil::Date, R)>;

fn affine_terms<R: Scalar>(
    amounts: Dated<R>,
    date: jiff::civil::Date,
    params: &crate::HullWhiteParameters<R>,
    view: &PricingView<'_, R>,
) -> Result<Vec<AffinePayment<R>>, PricingError> {
    amounts
        .into_iter()
        .map(|(pay, amount)| {
            let (a, b) =
                crate::models::short_rate::discount_bond_affine(params, &view.disc, date, pay)?;
            Ok((a, b, amount))
        })
        .collect()
}

fn scheduled_payments<R: Scalar>(
    swap: &crate::VanillaSwap,
    rebate: (f64, i32),
    date: jiff::civil::Date,
    view: &PricingView<'_, R>,
) -> Result<Dated<R>, PricingError> {
    use crate::AnyCoupon;
    let scale = swap
        .fixed
        .coupons()
        .first()
        .map(AnyCoupon::notional)
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or_else(|| basket_error("expected a positive initial notional"))?;
    let mut terms = Vec::new();
    let mut add = |pay, amount: R| -> Result<(), PricingError> {
        terms.push((pay, amount / scale));
        Ok(())
    };
    let pay = crate::dates::from_ordinal(rebate.1)
        .filter(|d| *d >= date)
        .ok_or_else(|| basket_error("invalid rebate date"))?;
    add(pay, R::from(rebate.0 * swap.fixed.direction().sign()))?;
    let fwd = view.curve_for(&swap.index)?;
    for (leg, sign) in [(&swap.fixed, 1.0), (&swap.floating, -1.0)] {
        let mut entered = false;
        for c in leg.coupons() {
            // An exchange belongs to its preceding accrual, including
            // where the payment falls after a later exercise date.
            if let Some(start) = c.accrual_start() {
                entered = start >= date;
            }
            if !entered {
                continue;
            }
            let mut amount = c.project_with(&fwd, &view.fixings, view.as_of)?.amount;
            if let AnyCoupon::Ibor(x) = c {
                let (start, end, tau) = x
                    .fixing_window
                    .as_ref()
                    .map_or((x.accrual_start, x.accrual_end, x.accrual), |w| {
                        (w.start, w.end, w.tau)
                    });
                if start >= date && tau > 0.0 && x.fixing_date.unwrap_or(start) >= view.as_of {
                    let weight = x.notional * x.gearing * x.accrual / tau;
                    add(start, R::from(sign * weight))?;
                    add(end, R::from(-sign * weight))?;
                    amount = amount
                        - (view.disc.discount(start)? - view.disc.discount(end)?) * weight
                            / view.disc.discount(x.payment_date)?;
                }
            }
            add(c.payment_date(), amount * sign)?;
        }
    }
    Ok(terms)
}

// Both the lattice and terminal-measure simulation use these same dated cash flows.
fn exercise_payments<R: Scalar>(
    option: &BermudanSwaption,
    exercise: usize,
    date: jiff::civil::Date,
    view: &PricingView<'_, R>,
) -> Result<Dated<R>, PricingError> {
    let remaining = option.underlying.periods_entered_on(date);
    if remaining.is_empty() {
        return Ok(Vec::new());
    }
    if let SwaptionUnderlying::Nonstandard(swap, rebates) = &option.underlying {
        let rebate = rebates
            .get(exercise)
            .ok_or_else(|| basket_error("missing exercise rebate"))?;
        return scheduled_payments(swap, *rebate, date, view);
    }
    let start = option
        .underlying
        .fixed_periods()
        .into_iter()
        .map(|(s, _, _)| s)
        .find(|s| *s >= date)
        .unwrap_or(date);
    let strike = hull_white_basis(&option.underlying, start, &remaining, view)? + option.strike;
    let mut amounts = Vec::with_capacity(remaining.len() + 1);
    amounts.push((start, R::from(-1.)));
    for (k, (pay, tau)) in remaining.iter().enumerate() {
        amounts.push((
            *pay,
            strike * *tau + if k + 1 == remaining.len() { 1. } else { 0. },
        ));
    }
    Ok(amounts)
}

impl<R: Scalar> DiscretizedBermudan<R> {
    /// Assembles the asset on `grid`, keeping exercises strictly after the
    /// valuation date that still have a fixed payment to enter.
    fn assemble(
        swaption: &BermudanSwaption,
        grid: &TimeGrid,
        view: &PricingView<'_, R>,
        params: &crate::market::context::HullWhiteParameters<R>,
    ) -> Result<Self, PricingError> {
        let valuation = view.as_of;
        let mut exercises = Vec::with_capacity(swaption.exercise_dates.len());
        for (exercise, &date) in swaption.exercise_dates.iter().enumerate() {
            if date <= valuation {
                continue;
            }
            let amounts = exercise_payments(swaption, exercise, date, view)?;
            if amounts.is_empty() {
                continue;
            }
            let step = match grid.step_of(date) {
                Some(i) if grid.dates[i] == date => i,
                _ => {
                    return Err(PricingError::Curve(
                        crate::curves::discount::CurveError::Malformed(
                            "an exercise date is not an exact lattice slice — the grid must carry the swaption's own dates",
                        ),
                    ));
                }
            };
            let terms = affine_terms(amounts, date, params, view)?;
            let forward = crate::models::short_rate::instantaneous_forward(&view.disc, date)
                .map_err(PricingError::Curve)?;
            exercises.push((step, forward, terms));
        }
        let last = exercises.last().map_or(0, |e| e.0);
        Ok(DiscretizedBermudan {
            exercises,
            notional: swaption.underlying.notional(),
            sign: if swaption.is_payer() { 1.0 } else { -1.0 },
            last,
        })
    }

    /// The co-terminal swap's value to the holder at short rate `r`, per
    /// unit notional: `±(P(t,S) − Σ c_i·P(t,t_i))`, every bond `A·e^{−B·r}`
    /// with each `A` moved by `e^{B·shift}` from the forward it was built on
    /// to the lattice's. The par leg `P(t,S)` is the first term, carried at
    /// coupon `−1`.
    fn swap_value(&self, terms: &[AffinePayment<R>], r: R, shift: R) -> R {
        let mut bond = R::additive_identity();
        for (a, b, coupon) in terms {
            bond = bond + *a * (*b * (shift - r)).exponential() * *coupon;
        }
        bond * (-self.sign)
    }
}

impl<R: Scalar> DiscretizedAsset<R> for DiscretizedBermudan<R> {
    fn last_step(&self) -> usize {
        self.last
    }

    fn adjusts_at(&self, step: usize) -> bool {
        self.exercises.iter().any(|e| e.0 == step)
    }

    fn adjust_values(&self, step: usize, lattice: &HullWhiteLattice<R>, values: &mut [R]) {
        let Some((_, forward, terms)) = self.exercises.iter().find(|(s, _, _)| *s == step) else {
            return;
        };
        // The bond factors re-keyed from the curve's forward to the one this
        // lattice's nodes are fitted on: the node rates are the lattice's,
        // and a bond formula on another forward misprices every node.
        let shift = lattice.implied_forward(step) - *forward;
        for (j, v) in lattice.levels(step).zip(values.iter_mut()) {
            let exercise =
                self.swap_value(terms, lattice.node_rate(step, j), shift) * self.notional;
            if exercise.value() > v.value() {
                *v = exercise;
            }
        }
    }
}

impl BermudanSwaption {
    fn exercise_grid(
        &self,
        valuation: jiff::civil::Date,
    ) -> Result<Option<TimeGrid>, PricingError> {
        let Some(&horizon) = self.exercise_dates.iter().rfind(|d| **d > valuation) else {
            return Ok(None);
        };
        let mut mandatory = self.exercise_dates.clone();
        mandatory.extend(
            self.underlying
                .fixed_periods()
                .into_iter()
                .map(|(_, pay, _)| pay)
                .filter(|date| *date < horizon),
        );
        let grid =
            TimeGrid::build_with_mandatory(valuation, horizon, DEFAULT_STEPS_PER_YEAR, &mandatory)
                .map_err(PricingError::Curve)?;
        Ok(Some(grid))
    }
}

/// Passive solve diagnostics. Residual and slope are in trade currency.
pub(crate) struct CallableRate {
    pub(crate) rate: f64,
    pub(crate) residual: f64,
    pub(crate) slope: f64,
    pub(crate) bracket: [f64; 2],
    pub(crate) iterations: u32,
}

impl CallableSwap {
    // Only strike-independent geometry and fitted discounting are cached.
    // Each trial reconstructs both legs of the decomposition at that coupon.
    pub(crate) fn fair_rate(
        &self,
        view: &PricingView<'_, f64>,
    ) -> Result<CallableRate, PricingError> {
        let plain = Priceable::par_rate(&self.swap.as_instrument(), view)?;
        let scale = self.swap.notional();
        if !scale.is_finite() || scale <= 0.0 || !plain.is_finite() {
            return Err(PricingError::DegenerateAnnuity {
                entry_point: "par_rate",
                product: "CallableSwap",
            });
        }
        let tree = self
            .cancellation
            .exercise_grid(view.as_of)?
            .map(|grid| {
                let params = hull_white_parameters(view, "CallableSwap")?;
                let lattice = HullWhiteLattice::build(params.clone(), grid, &view.disc)
                    .map_err(PricingError::Curve)?;
                Ok::<_, PricingError>((params, lattice))
            })
            .transpose()?;
        let value = |rate: f64| -> Result<f64, PricingError> {
            let trial = self.at_rate(rate);
            let swap = Priceable::npv(&trial.swap.as_instrument(), view)?;
            let Some((params, lattice)) = &tree else {
                return Ok(swap);
            };
            let asset =
                DiscretizedBermudan::assemble(&trial.cancellation, lattice.grid(), view, params)?;
            if asset.exercises.is_empty() {
                return Ok(swap);
            }
            Ok(swap + self.sign() * lattice.rollback(&asset, 0.0))
        };
        solve_callable_coupon(plain, scale, value)
    }
}

fn solve_callable_coupon(
    plain: f64,
    scale: f64,
    value: impl Fn(f64) -> Result<f64, PricingError>,
) -> Result<CallableRate, PricingError> {
    use crate::core::solve::{SolveFailure, SolveTolerance, brent_monotone};
    let tolerance = scale * 1e-10;
    let mut width = 0.0025;
    let mut bounds = [plain - width, plain + width];
    let fail = |reason, bracket, residual, iterations| PricingError::CallableRateSolve {
        reason,
        bracket,
        residual,
        iterations,
    };
    let mut rate = plain;
    let mut iterations = 0;
    let mut residual = value(plain)?;
    if residual.abs() > tolerance {
        for n in 0..=10 {
            bounds = [plain - width, plain + width];
            let [lo, hi] = bounds;
            let (left, right) = (value(lo)?, value(hi)?);
            if !left.is_finite() || !right.is_finite() {
                return Err(fail("nonfinite trial value", bounds, residual, n));
            }
            if left == 0.0 || right == 0.0 || left.is_sign_positive() != right.is_sign_positive() {
                break;
            }
            if n == 10 {
                return Err(fail("no sign change", bounds, residual, n));
            }
            width *= 2.0;
        }
        let mut error = None;
        let solved = brent_monotone(
            |x| match value(x) {
                Ok(v) => v,
                Err(e) => {
                    error = Some(e);
                    f64::NAN
                }
            },
            bounds[0],
            bounds[1],
            0.0,
            SolveTolerance {
                residual: tolerance * 0.01,
                step: 1e-14,
            },
            100,
        );
        if let Some(e) = error {
            return Err(e);
        }
        let solution = solved.map_err(|err| match err {
            SolveFailure::Unbracketed { .. } => fail("invalid bracket", bounds, residual, 0),
            SolveFailure::Unconverged {
                residual,
                iterations,
            } => fail("iteration limit", bounds, residual, iterations),
        })?;
        rate = solution.value;
        iterations = solution.iterations;
        residual = value(rate)?;
    }
    if !residual.is_finite() || residual.abs() > tolerance {
        return Err(fail(
            "reprice outside tolerance",
            bounds,
            residual,
            iterations,
        ));
    }
    // A policy boundary can give two different one-sided derivatives.
    // Do not attach an implicit derivative to a kink or a zero plateau.
    let h = 1e-7;
    let left = (residual - value(rate - h)?) / h;
    let right = (value(rate + h)? - residual) / h;
    let slope = f64::midpoint(left, right);
    if !slope.is_finite() || slope.abs() < 1e-8 * scale || (left - right).abs() > 1e-4 * slope.abs()
    {
        return Err(fail(
            "flat or ambiguous exercise policy",
            bounds,
            residual,
            iterations,
        ));
    }
    Ok(CallableRate {
        rate,
        residual,
        slope,
        bracket: bounds,
        iterations: u32::try_from(iterations).expect("bounded by 100 solver iterations"),
    })
}

impl PricingRiskFactors for CallableSwap {
    /// The cancellation's: the same underlying, so its discounting and
    /// projection are the swap's, and the Hull-White parameters its own.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.cancellation.risk_factors()
    }
}

impl<R: Scalar> Priceable<R> for CallableSwap {
    /// The swap as booked plus the cancellation right, bought or sold, on
    /// one view: the swap plus its swaption.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let swap = Priceable::npv(&self.swap.as_instrument(), view)?;
        Ok(swap + self.cancellation.npv(view)? * self.sign())
    }

    /// Implicit first derivative dK/dx = −V_x / V_K at the full-contract
    /// root. Only the final reprice records market sensitivities.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let solved = self.fair_rate(&view.passive())?;
        let repriced = self.at_rate(solved.rate).npv(view)?;
        Ok(R::from(solved.rate) - (repriced - solved.residual) / solved.slope)
    }

    /// There is no contractual rule specifying whether a floating spread
    /// change follows the swap into the cancellation payoff.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "CallableSwap",
        })
    }
}

impl PricingRiskFactors for BermudanSwaption {
    /// Discounts on the underlying's collateral under the currency's
    /// Hull-White parameters, and projects its index: each exercise strikes
    /// on the delivered swap's own floating leg through the basis spread.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let u = &self.underlying;
        Ok(RiskFactors::discounted_by(u.collateral())
            .projecting(u.index())
            .under_hull_white(u.currency()))
    }
}

impl<R: Scalar> Priceable<R> for BermudanSwaption {
    /// Rolls back on a lattice whose grid carries every exercise date — and
    /// every fixed payment before the last one — as an exact slice, taking at
    /// each exercise slice the larger of continuation and the swap's model
    /// value. Nothing left to exercise after the valuation date is worth
    /// nothing.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let Some(grid) = self.exercise_grid(view.as_of)? else {
            return Ok(R::additive_identity());
        };
        let params = hull_white_parameters(view, "BermudanSwaption")?;
        let asset = DiscretizedBermudan::assemble(self, &grid, view, &params)?;
        if asset.exercises.is_empty() {
            return Ok(R::additive_identity());
        }
        let lattice =
            HullWhiteLattice::build(params, grid, &view.disc).map_err(PricingError::Curve)?;
        Ok(lattice.rollback(&asset, R::additive_identity()))
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "BermudanSwaption",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "BermudanSwaption",
        })
    }
}

fn basket_error(detail: &str) -> PricingError {
    PricingError::MalformedDeclaration {
        product: "NonstandardSwaption",
        detail: detail.into(),
    }
}

#[derive(Clone, Copy)]
struct BasketPoint {
    start: jiff::civil::Date,
    maturity: jiff::civil::Date,
    face: f64,
    strike: f64,
    forward: f64,
    annuity: f64,
    residual: f64,
    full_rank: bool,
}

// Value and first two short-rate derivatives of a portfolio of discount
// bonds at the exercise forward. All three use the same affine loadings.
fn moments(terms: &[AffinePayment<f64>], rate: f64) -> [f64; 3] {
    let mut out = [0.0; 3];
    for &(a, b, c) in terms {
        let value = c * a * (-b * rate).exp();
        out[0] += value;
        out[1] -= value * b;
        out[2] += value * b * b;
    }
    out
}

// Solve for nominal and nominal times strike at each candidate maturity.
// If exercise is exactly the start of the sole remaining period, only
// one stochastic bond remains. Match level and slope in that case.
fn match_moments(
    target: [f64; 3],
    float: [f64; 3],
    fixed: [f64; 3],
) -> Option<(f64, f64, f64, bool)> {
    for (i, j) in [(1, 2), (0, 1)] {
        let det = float[i] * fixed[j] - float[j] * fixed[i];
        if det.abs() <= 1e-12 {
            continue;
        }
        let face = (target[i] * fixed[j] - target[j] * fixed[i]) / det;
        let coupon = (target[i] * float[j] - target[j] * float[i]) / det;
        if face.abs() > 1e-12 && face.is_finite() && coupon.is_finite() {
            return Some((
                face,
                coupon / face,
                face * float[0] - coupon * fixed[0] - target[0],
                i == 1,
            ));
        }
    }
    None
}

fn basket_point(
    swap: &crate::VanillaSwap,
    expiry: jiff::civil::Date,
    rebate: (f64, i32),
    matched: bool,
    view: &PricingView<'_, f64>,
) -> Result<BasketPoint, PricingError> {
    use crate::{AnyCoupon, Leg};
    let params = hull_white_parameters(view, "NonstandardSwaption")?;
    let rate = crate::models::short_rate::instantaneous_forward(&view.disc, expiry)?;
    let target = moments(
        &scheduled_exercise(swap, rebate, expiry, &params, view)?,
        rate,
    )
    .map(|x| -x * swap.fixed.coupons()[0].notional());
    let mut unit = swap.clone();
    let mut fixed = Vec::new();
    let mut best: Option<BasketPoint> = None;
    let mut annuity = 0.0;
    let mut payments = Vec::new();
    let mut first = None;
    for c in swap.fixed.coupons() {
        let AnyCoupon::Fixed(x) = c else { continue };
        if x.accrual_start < expiry {
            continue;
        }
        let start = *first.get_or_insert(x.accrual_start);
        let mut zero = x.clone();
        zero.fixed_rate = 0.0;
        zero.notional = 1.0;
        fixed.push(AnyCoupon::Fixed(zero));
        annuity += x.accrual * view.disc.discount(x.payment_date)?;
        let (a, b) = crate::models::short_rate::discount_bond_affine(
            &params,
            &view.disc,
            expiry,
            x.payment_date,
        )?;
        payments.push((a, b, x.accrual));
        let maturity = x.accrual_end;
        if !matched
            && Some(maturity)
                != swap
                    .fixed
                    .coupons()
                    .iter()
                    .filter_map(AnyCoupon::accrual_end)
                    .max()
        {
            continue;
        }
        let mut floating = Vec::new();
        for cash in swap.floating.coupons() {
            let AnyCoupon::Ibor(f) = cash else { continue };
            if f.accrual_start < start || f.accrual_end > maturity {
                continue;
            }
            let mut u = f.clone();
            u.notional = 1.0;
            u.gearing = 1.0;
            u.spread = 0.0;
            floating.push(AnyCoupon::Ibor(u));
        }
        if floating.last().and_then(AnyCoupon::accrual_end) != Some(maturity) {
            continue;
        }
        unit.fixed = Leg::new(fixed.clone(), Direction::Pay);
        unit.floating = Leg::new(floating, Direction::Receive);
        let forward =
            unit.floating
                .npv(&view.disc, &view.curve_for(&swap.index)?, &view.fixings)?
                / annuity;
        let (face, strike, residual, full_rank) = if matched {
            let terms = scheduled_exercise(
                &unit,
                (0.0, crate::dates::ordinal(expiry)),
                expiry,
                &params,
                view,
            )?;
            let float = moments(&terms, rate).map(|x| -x);
            let Some(fit) = match_moments(target, float, moments(&payments, rate)) else {
                continue;
            };
            fit
        } else {
            (1.0, forward, 0.0, true)
        };
        if best.is_none_or(|p| {
            (full_rank && !p.full_rank)
                || (full_rank == p.full_rank && residual.abs() <= p.residual.abs())
        }) {
            best = Some(BasketPoint {
                start,
                maturity,
                face,
                strike,
                forward,
                annuity,
                residual,
                full_rank,
            });
        }
    }
    best.ok_or_else(|| basket_error("no common maturity supports a calibration swap"))
}

impl crate::AnyInstrument {
    /// A physical nonstandard swaption's calibration basket. The naive basket
    /// uses unit ATM swaps. Delta-gamma matching selects a common coupon end
    /// by smallest remaining model value error after fitting the two Greeks.
    /// # Errors
    /// Requires the underlying curves, Hull-White parameters and swaption surface.
    pub fn swaption_basket(
        &self,
        market: &crate::MarketContext,
        method: BasketMethod,
    ) -> Result<crate::market::frame::Records, PricingError> {
        use crate::market::frame::{Column, Records};
        let Self::BermudanSwaption(option) = self else {
            return Err(basket_error("expected a nonstandard swaption"));
        };
        let SwaptionUnderlying::Nonstandard(swap, rebates) = &option.underlying else {
            return Err(basket_error("expected scheduled cashflows"));
        };
        if rebates.len() != option.exercise_dates.len() {
            return Err(basket_error("missing exercise rebate"));
        }
        let matched = method == BasketMethod::DeltaGamma;
        market.priced(
            &option.risk_factors()?.with_swaption_vols(swap.currency),
            |view| {
                let surface = view
                    .swaption_vol
                    .as_ref()
                    .ok_or_else(|| basket_error("missing swaption surface"))?;
                let mut expiry_dates = Vec::new();
                let mut maturities = Vec::new();
                let mut faces = Vec::new();
                let mut strikes = Vec::new();
                let mut vols = Vec::new();
                let mut values = Vec::new();
                let mut residuals = Vec::new();
                for (&date, &rebate) in option.exercise_dates.iter().zip(rebates) {
                    if date <= view.as_of {
                        continue;
                    }
                    let p = basket_point(swap, date, rebate, matched, view)?;
                    let time = surface.day_count().year_fraction(view.as_of, date);
                    let tenor =
                        crate::DayCountFraction::Act365Fixed.year_fraction(p.start, p.maturity);
                    let vol = surface
                        .vol_at(time, tenor, p.forward, p.strike)
                        .map_err(|e| {
                            PricingError::MarketData(crate::marketdata::MarketDataError::from(e))
                        })?;
                    let kind = if option.is_payer() == (p.face > 0.0) {
                        crate::Side::Payer
                    } else {
                        crate::Side::Receiver
                    };
                    let premium = surface
                        .undiscounted(p.forward, p.strike, vol, time, option_kind(kind))
                        .map_err(|_| basket_error("invalid basket quote for surface convention"))?;
                    expiry_dates.push(Some(date));
                    maturities.push(Some(p.maturity));
                    faces.push(p.face.abs());
                    strikes.push(p.strike);
                    vols.push(vol);
                    values.push(premium * p.annuity * p.face.abs());
                    residuals.push(p.residual);
                }
                Ok(Records::new(vec![
                    ("expiry", Column::Date(expiry_dates)),
                    ("maturity", Column::Date(maturities)),
                    ("nominal", Column::Number(faces)),
                    ("strike", Column::Number(strikes)),
                    ("volatility", Column::Number(vols)),
                    ("market_value", Column::Number(values)),
                    ("value_residual", Column::Number(residuals)),
                ]))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{PricingError, solve_callable_coupon};

    #[test]
    fn ambiguous_and_unbracketed_coupons_are_diagnostic_errors() {
        for result in [
            solve_callable_coupon(0.0, 1.0, |_| Ok(0.0)),
            solve_callable_coupon(0.0, 1.0, |x| Ok(x.max(0.0))),
            solve_callable_coupon(0.0, 1.0, |_| Ok(1.0)),
        ] {
            assert!(matches!(
                result,
                Err(PricingError::CallableRateSolve { .. })
            ));
        }
    }
}

/// How a Bermudan swaption's calibration basket is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BasketMethod {
    /// Co-terminal at-the-money swaptions on unit swaps.
    #[default]
    Naive,
    /// A common coupon end chosen by the smallest remaining model value
    /// error after fitting delta and gamma.
    DeltaGamma,
}

crate::core::vocabulary::impl_vocabulary! {
    BasketMethod, "basket method";
    Naive      => "naive";
    DeltaGamma => "delta_gamma";
}
