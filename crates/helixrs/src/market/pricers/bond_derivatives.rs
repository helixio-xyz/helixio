//! Bond options, deliverable baskets and futures.

use super::common::hull_white_parameters;
use crate::core::scalar::Scalar;
use crate::core::sides::TradeSide;
use crate::curves::discount::YieldCurve;
use crate::instruments::bond_derivatives::{
    BondFuture, BondFutureAnalysis, BondFutureError, BondFuturePosition, BondOption,
    BondOptionDiagnostics, BondOptionEngine, Deliverable, DeliverableAnalysis, RepoTier,
};
use crate::instruments::bonds;
use crate::market::context::{
    CollateralSpec, Priceable, PricingError, PricingRiskFactors, PricingView, ResolvedCurve,
    RiskFactors,
};
use crate::marketdata::rate_vol::VolConvention;
use crate::statics::securities::PriceBasis;

// --- BondOption ----------------------------------------------------------------

/// A passively solved forward yield that cannot be found, as a pricing error.
fn forward_yield_error(e: bonds::YieldSolveError) -> PricingError {
    match e {
        bonds::YieldSolveError::Unbracketed { lo, hi } => PricingError::UnbracketedSolve { lo, hi },
        bonds::YieldSolveError::Unconverged {
            residual,
            iterations,
        } => PricingError::SolverUnconverged {
            solver: "the bond option's forward yield",
            residual,
            iterations,
        },
    }
}

impl PricingRiskFactors for BondOption {
    /// Discounts on the bond's collateral with its security spread, carries
    /// on the declared repo curve, and declares only what the engine reads:
    /// the currency's bond yield vols, or its Hull-White parameters.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = RiskFactors::discounted_by(&self.bond.collateral);
        if let Some(key) = &self.bond.security_spread {
            base = base.spread_by(key);
        }
        if let Some(key) = &self.repo_key {
            base = base.financed_on(key);
        }
        let ccy = self.bond.bond.currency;
        Ok(match self.engine {
            BondOptionEngine::YieldVol => base.with_bond_yield_vols(self.yield_vol_key()),
            BondOptionEngine::HullWhite => base.under_hull_white(ccy),
        })
    }
}

impl BondOption {
    /// The forward dirty price per 100 at exercise settlement: the spot
    /// carried on the repo curve when the option declares one, on the
    /// discount curve otherwise — bit-identical to the discount-only price
    /// rebased to settlement in that case.
    fn forward_dirty<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let b = &self.bond.bond;
        Ok(match &view.repo {
            Some(repo) => {
                bonds::forward_price_with(b, self.settlement, &view.disc, repo, PriceBasis::Dirty)?
            }
            None => bonds::forward_price_with(
                b,
                self.settlement,
                &view.disc,
                &view.disc,
                PriceBasis::Dirty,
            )?,
        })
    }

    /// What exercising at expiry is worth, in money of the expiry: the
    /// intrinsic on the forward dirty price, exchanged at the exercise
    /// settlement, zero out of the money.
    ///
    /// # Errors
    /// Whatever the curves report.
    pub(crate) fn exercise_value(&self, view: &PricingView<'_, f64>) -> Result<f64, PricingError> {
        let forward: f64 = self.forward_dirty(view)?;
        let per_100 = ((forward - self.dirty_strike()) * self.kind.sign()).max(0.0);
        let carried = view.disc.discount(self.settlement)? / view.disc.discount(self.expiry)?;
        Ok(per_100 * carried * self.bond.bond.face / 100.0)
    }

    /// The yield-vol engine's premium with the quantities it was built from.
    ///
    /// The forward yield and duration are solved **passively** on the forward
    /// and reattached in the mode by the implicit-function slopes
    /// `∂y/∂F = 1/P′` and `∂D/∂F = (−P″/P + (P′/P)²)/P′` from one second-order
    /// pricing pass — so the surface is read at a duration that carries the
    /// curve's adjoints, and the price vol carries them through both factors.
    /// Freezing either would drop its slope from the sensitivities.
    ///
    /// # Errors
    /// [`PricingError::UnsupportedForProduct`] under the Hull-White engine or
    /// for an expired option, a missing surface, or the solver's failures.
    pub fn npv_with_diagnostics<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<(R, BondOptionDiagnostics), PricingError> {
        if self.engine != BondOptionEngine::YieldVol {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "diagnostics under the Hull-White engine",
                product: "BondOption",
            });
        }
        let valuation = view.as_of;
        if self.expiry <= valuation {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "diagnostics of an expired option",
                product: "BondOption",
            });
        }
        let surface = view
            .bond_yield_vol
            .as_ref()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv without a resolved bond yield vol surface",
                product: "BondOption",
            })?;
        let b = &self.bond.bond;
        let basis = crate::statics::conventions::YieldBasis::compounded(b.frequency);
        let t = surface.day_count().year_fraction(valuation, self.expiry);
        let forward = self.forward_dirty(view)?;
        let f = forward.value();
        let y = bonds::yield_solve(b, f, self.settlement, basis)
            .map_err(forward_yield_error)?
            .value;
        let m = bonds::yield_moments(b, y, self.settlement, basis);
        let d = m.modified_duration();
        let dy_df = m.yield_sensitivity();
        let dd_df = (-m.second / m.price + (m.first / m.price).powi(2)) / m.first;
        // Zero-valued, carrying the forward's adjoints: the reattachment.
        let shift = forward - f;
        let y_in = shift * dy_df + y;
        let d_in = shift * dd_df + d;
        let sigma_y = surface.vol_at_tenor_in(t, d_in);
        let strike = self.dirty_strike();
        // The strike is paid, and the forward is struck, at exercise
        // settlement: the payoff is a cashflow on that date.
        let df = view.disc.discount(self.settlement)?;
        let (sigma_p, premium) = match surface.convention() {
            VolConvention::Normal => {
                let sp = sigma_y * d_in * forward;
                (
                    sp,
                    crate::models::analytic::bachelier(forward, strike, sp, t, self.kind),
                )
            }
            VolConvention::Lognormal => {
                let sp = sigma_y * d_in * y_in;
                (
                    sp,
                    crate::models::analytic::black76(forward, strike, sp, t, self.kind)
                        .map_err(|_| PricingError::UnsupportedForProduct {
                            entry_point: "a non-positive forward or strike under a lognormal surface",
                            product: "BondOption",
                        })?,
                )
            }
        };
        let diagnostics = BondOptionDiagnostics {
            forward_dirty: f,
            forward_yield: y,
            forward_duration: d,
            yield_vol: sigma_y.value(),
            price_vol: sigma_p.value(),
            accrued_at_exercise: self.accrued_at_exercise(),
            dirty_strike: strike,
            expiry_years: t,
        };
        Ok((premium * df * (b.face / 100.0), diagnostics))
    }
}

impl<R: Scalar> Priceable<R> for BondOption {
    /// Under the yield-vol engine, [`npv_with_diagnostics`](BondOption::npv_with_diagnostics)'s
    /// premium; under Hull-White, the Jamshidian kernel on the deliverable
    /// flows after exercise settlement against the dirty strike, per unit
    /// face, scaled by the face. An expired option is worth nothing.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let valuation = view.as_of;
        if self.expiry <= valuation {
            return Ok(R::additive_identity());
        }
        match self.engine {
            BondOptionEngine::YieldVol => Ok(self.npv_with_diagnostics(view)?.0),
            BondOptionEngine::HullWhite => {
                let params = hull_white_parameters(view, "BondOption")?;
                let b = &self.bond.bond;
                let (dates, coupons): (Vec<jiff::civil::Date>, Vec<R>) = b
                    .dated_flows_per_100(self.settlement)
                    .into_iter()
                    .map(|(date, amount)| (date, R::from(amount / 100.0)))
                    .unzip();
                // Exercised at expiry, the strike changing hands at exercise
                // settlement — the swaption's forward-starting kernel, which
                // is the expiry-paid one when the two dates coincide.
                let per_unit = crate::models::short_rate::coupon_bond_option_from(
                    &params,
                    &view.disc,
                    self.expiry,
                    self.settlement,
                    &dates,
                    &coupons,
                    self.dirty_strike() / 100.0,
                    self.kind,
                )
                .map_err(PricingError::Curve)?;
                Ok(per_unit * b.face)
            }
        }
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "BondOption",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "BondOption",
        })
    }
}

// --- BondFuture ----------------------------------------------------------------

impl BondFuture {
    /// The basket at a quoted `futures_price` (per 100): every deliverable
    /// resolved through `securities` into a [`Deliverable`] — `key` its ISIN,
    /// the group tier its static's repo group — then analysed by
    /// [`BondFuture::analyze_resolved`].
    ///
    /// # Errors
    /// [`BondFutureError`] for an unregistered or non-fixed deliverable, and
    /// whatever the analytics raise.
    pub fn analyze(
        &self,
        market: &crate::market::store::MarketContext,
        securities: &crate::statics::security_master::Securities,
        futures_price: f64,
    ) -> Result<BondFutureAnalysis, BondFutureError> {
        let deliverables = self.resolve_basket(securities)?;
        self.analyze_resolved(market, &deliverables, futures_price)
    }

    /// Every basket ISIN resolved through the security master into a
    /// [`Deliverable`] — `key` the ISIN, the repo group the static's.
    ///
    /// This is the seam a **position** resolves across at construction, so that
    /// pricing a booked future consults no security master and the pricing view
    /// need carry none. [`BondFuture::analyze`] resolves across it per call.
    ///
    /// # Errors
    /// [`BondFutureError::UnknownDeliverable`] for an ISIN the master does not
    /// hold; [`BondFutureError::NotFixedCoupon`] for a deliverable that is not
    /// a fixed-coupon bond.
    pub fn resolve_basket(
        &self,
        securities: &crate::statics::security_master::Securities,
    ) -> Result<Vec<Deliverable>, BondFutureError> {
        let mut deliverables = Vec::with_capacity(self.basket.len());
        for (isin, cf) in &self.basket {
            let stat = securities
                .resolve(isin)
                .ok_or_else(|| BondFutureError::UnknownDeliverable { isin: isin.clone() })?;
            if stat.coupon_type != crate::statics::securities::CouponType::Fixed {
                return Err(BondFutureError::NotFixedCoupon { isin: isin.clone() });
            }
            let bond = bonds::FixedRateBond::from_static(&stat).map_err(PricingError::Curve)?;
            deliverables.push(Deliverable {
                key: isin.clone(),
                bond,
                conversion_factor: *cf,
                repo_group: stat.repo_group.clone(),
            });
        }
        Ok(deliverables)
    }

    /// The basket at a quoted `futures_price` (per 100) over deliverables
    /// already resolved to their bonds: each priced spot on its currency's
    /// discount curve and carried to delivery on its repo curve — keyed by
    /// its own `key`, then its repo group, then its currency, else the
    /// discount curve, the tier recorded on the row — with gross and net
    /// basis, implied repo, the minimum-net-basis CTD and the theoretical
    /// price off its forward.
    ///
    /// Passive analytics: the market is read without derivatives.
    ///
    /// # Errors
    /// [`BondFutureError::EmptyBasket`] with no deliverables,
    /// [`BondFutureError::DeliveryNotAfterValuation`] for a delivery on or
    /// before the valuation date, or [`BondFutureError::Pricing`] for a curve
    /// that will not resolve or answer.
    pub fn analyze_resolved(
        &self,
        market: &crate::market::store::MarketContext,
        deliverables: &[Deliverable],
        futures_price: f64,
    ) -> Result<BondFutureAnalysis, BondFutureError> {
        use crate::market::risk::CurveId;
        if deliverables.is_empty() {
            return Err(BondFutureError::EmptyBasket);
        }
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        let mut rows = Vec::with_capacity(deliverables.len());
        for deliverable in deliverables {
            let Deliverable {
                key,
                bond,
                conversion_factor: cf,
                repo_group,
            } = deliverable;
            if bond.is_amortising() {
                return Err(BondFutureError::AmortisingDeliverable { key: key.clone() });
            }
            let disc = view.curve(&CurveId::Discount(CollateralSpec::Currency(bond.currency)))?;
            let valuation = disc.reference_date();
            if self.delivery <= valuation {
                return Err(BondFutureError::DeliveryNotAfterValuation {
                    valuation,
                    delivery: self.delivery,
                });
            }
            let repo_day_count = self.repo_day_count_for(bond.currency);
            let spot_dirty: f64 =
                bonds::forward_price_with(bond, valuation, &disc, &disc, PriceBasis::Dirty)
                    .map_err(PricingError::Curve)?;
            let spot_clean = spot_dirty - bond.accrued(valuation);
            // The repo cascade: the row's own key, its group, its currency;
            // else the discount curve.
            let mut carry = None;
            let candidates = [
                (Some(key.as_str()), RepoTier::Security),
                (repo_group.as_deref(), RepoTier::Group),
                (Some(bond.currency.code()), RepoTier::Currency),
            ];
            for (key, tier) in candidates {
                let Some(key) = key else { continue };
                match view.curve(&CurveId::Repo(key.to_owned())) {
                    Ok(curve) => {
                        carry = Some((curve, tier));
                        break;
                    }
                    Err(PricingError::MissingCurve { .. }) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let (forward_clean, carry_tier): (f64, Option<RepoTier>) = match &carry {
                Some((curve, tier)) => (
                    bonds::forward_price_with(bond, self.delivery, &disc, curve, PriceBasis::Clean)
                        .map_err(PricingError::Curve)?,
                    Some(*tier),
                ),
                None => (
                    bonds::forward_price_with(bond, self.delivery, &disc, &disc, PriceBasis::Clean)
                        .map_err(PricingError::Curve)?,
                    None,
                ),
            };
            let accrued_delivery = bond.accrued(self.delivery);
            let invoice = futures_price * cf + accrued_delivery;
            let (interim_coupons, implied_repo) = implied_repo(
                bond,
                valuation,
                self.delivery,
                repo_day_count,
                spot_dirty,
                invoice,
            );
            rows.push(DeliverableAnalysis {
                key: key.clone(),
                conversion_factor: *cf,
                spot_clean,
                forward_clean,
                carry_tier,
                basis: spot_clean - futures_price * cf,
                net_basis: forward_clean - futures_price * cf,
                interim_coupons,
                repo_day_count,
                implied_repo,
            });
        }
        let (ctd_index, ctd_row) = rows
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.net_basis.total_cmp(&b.net_basis))
            .ok_or(BondFutureError::EmptyBasket)?;
        let theoretical_price = ctd_row.forward_clean / ctd_row.conversion_factor;
        let ctd = ctd_row.key.clone();
        Ok(BondFutureAnalysis {
            rows,
            ctd,
            ctd_index,
            theoretical_price,
        })
    }
}

/// A deliverable's implied repo and the coupons it pays inside the window:
/// every coupon paid after `valuation` and on or before `delivery`,
/// reinvested to delivery at the implied repo itself, so
/// `I + Σcᵢ(1 + r·τᵢ) = P(1 + r·τ)` and
/// `r = (I + Σcᵢ − P) / (P·τ − Σcᵢ·τᵢ)`, simple on `day_count`. A
/// non-positive price or denominator reads a rate of zero.
fn implied_repo(
    bond: &bonds::FixedRateBond,
    valuation: jiff::civil::Date,
    delivery: jiff::civil::Date,
    day_count: crate::statics::daycounts::DayCountFraction,
    spot_dirty: f64,
    invoice: f64,
) -> (f64, f64) {
    let (interim_coupons, coupon_carry) = bond
        .dated_flows_per_100(valuation)
        .into_iter()
        .filter(|(date, _)| *date <= delivery)
        .fold((0.0, 0.0), |(sum, carry), (date, amount)| {
            (
                sum + amount,
                carry + amount * day_count.year_fraction(date, delivery),
            )
        });
    let denominator = spot_dirty * day_count.year_fraction(valuation, delivery) - coupon_carry;
    let rate = if spot_dirty > 0.0 && denominator > 0.0 {
        (invoice + interim_coupons - spot_dirty) / denominator
    } else {
        0.0
    };
    (interim_coupons, rate)
}

// --- BondFuturePosition --------------------------------------------------------

impl PricingRiskFactors for BondFuturePosition {
    /// Discounts on the declared collateral and carries every deliverable on
    /// its own key — the variadic repo slot, mirroring the credit basket an
    /// nth-to-default swap declares.
    ///
    /// The cascade crosses the seam as a flat list read at a fixed stride, and
    /// the seam carries no arity: nothing downstream can tell a run short of its
    /// basket from a market holding no curve, because both surface as a `None`
    /// slot and both are read as the discount-curve fall back. So the
    /// correspondence is checked here, where the list is committed to, rather
    /// than at the read that cannot distinguish them.
    ///
    /// # Errors
    /// [`PricingError::MalformedDeclaration`] when the declared key list does
    /// not hold exactly one [`CARRY_TIERS`](BondFuturePosition::CARRY_TIERS)-wide
    /// run per deliverable.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        if !self.cascade_is_well_formed() {
            return Err(PricingError::MalformedDeclaration {
                product: "BondFuturePosition",
                detail: format!(
                    "{} carry keys declared for {} deliverables, but the cascade crosses the seam \
                     as {} keys a deliverable, so {} were expected",
                    self.carry_keys().len(),
                    self.deliverables.len(),
                    BondFuturePosition::CARRY_TIERS,
                    self.deliverables.len() * BondFuturePosition::CARRY_TIERS
                ),
            });
        }
        Ok(RiskFactors::discounted_by(&self.collateral).financed_on_basket(self.carry_keys()))
    }
}

impl BondFuturePosition {
    /// The theoretical futures price: the cheapest-to-deliver's forward clean
    /// price over its conversion factor.
    ///
    /// Mode-generic, which is the whole point — the passive analytics on
    /// [`BondFuture`] answer the same question without derivatives, and this
    /// answers it in whichever mode the caller lifted, so a booked position
    /// reports risk.
    ///
    /// Each row carries on its own basket curve, falling back to the discount
    /// curve where the market holds none, exactly as `analyze_resolved` does.
    ///
    /// # Errors
    /// [`PricingError`] for a curve that will not resolve or answer, and for an
    /// empty basket or a delivery on or before the valuation date.
    pub fn model_price<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let unsupported = |entry_point: &'static str| PricingError::UnsupportedForProduct {
            entry_point,
            product: "BondFuturePosition",
        };
        if self.deliverables.is_empty() {
            return Err(unsupported("model_price"));
        }
        let valuation = view.as_of;
        if self.delivery <= valuation {
            return Err(unsupported("model_price"));
        }
        let mut best: Option<(f64, R)> = None;
        for (i, deliverable) in self.deliverables.iter().enumerate() {
            let carry = Self::repo_basket_curve(view, i);
            let forward_clean: R = match carry {
                Some(curve) => bonds::forward_price_with(
                    &deliverable.bond,
                    self.delivery,
                    &view.disc,
                    curve,
                    PriceBasis::Clean,
                ),
                None => bonds::forward_price_with(
                    &deliverable.bond,
                    self.delivery,
                    &view.disc,
                    &view.disc,
                    PriceBasis::Clean,
                ),
            }
            .map_err(PricingError::Curve)?;
            // The CTD is the minimum net basis; the futures price it implies is
            // its forward over its conversion factor. Ranking on the *value*
            // keeps the comparison passive while the price stays in the mode.
            let net_basis =
                forward_clean.value() - self.traded_price * deliverable.conversion_factor;
            let implied = forward_clean / R::from(deliverable.conversion_factor);
            match &best {
                Some((best_basis, _)) if *best_basis <= net_basis => {}
                _ => best = Some((net_basis, implied)),
            }
        }
        best.map(|(_, price)| price)
            .ok_or_else(|| unsupported("model_price"))
    }

    /// The carry curve for deliverable `i`: the first of its declared cascade
    /// that resolved, or `None` for the discount fall back — a row no key
    /// answered, or a basket the view did not resolve because no repo basket
    /// was declared.
    ///
    /// The keys cross the seam as a flat list with a fixed stride, so row `i`'s
    /// tiers are the run at `i · CARRY_TIERS`, in preference order. Taking the
    /// first `Some` of that run is the cascade `analyze_resolved` walks.
    fn repo_basket_curve<'v, R: Scalar>(
        view: &'v PricingView<'_, R>,
        i: usize,
    ) -> Option<&'v ResolvedCurve<'v, R>> {
        let base = i * BondFuturePosition::CARRY_TIERS;
        (0..BondFuturePosition::CARRY_TIERS)
            .find_map(|tier| view.repo_basket.get(base + tier).and_then(Option::as_ref))
    }
}

impl<R: Scalar> Priceable<R> for BondFuturePosition {
    /// `side · contracts · price-point value · (model − traded)`, in the
    /// position's currency and **undiscounted**: a daily-margined future
    /// settles variation margin, so there is no discounted claim to value.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let model = self.model_price(view)?;
        let scale = self.position.sign() * self.price_point_value();
        Ok((model - R::from(self.traded_price)) * R::from(scale))
    }

    /// The futures price at which the position is worth nothing — its model
    /// price.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.model_price(view)
    }
}

// --- BondFutureOption -----------------------------------------------------------

impl PricingRiskFactors for crate::instruments::bond_derivatives::BondFutureOption {
    /// Reads the contract's quoted price and its option vol surface, and
    /// discounts on the option's collateral — which only a paid premium
    /// reads, so a futures-style option's risk carries no rate row.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral).on_listed_future(&self.contract))
    }
}

/// A futures option's per-100 value and the parts it is built from, in the
/// mode.
struct FutureOptionParts<R> {
    value: R,
    european: R,
    early_exercise: R,
    futures_price: R,
    vol: R,
    time: f64,
    discount: R,
    critical: Option<f64>,
    convention: VolConvention,
}

/// A futures option is European or American; construction refuses a
/// Bermudan one, and so does the pricer for a value built by hand.
fn bermudan_refused(product: &'static str) -> PricingError {
    PricingError::UnsupportedForProduct {
        entry_point: "Bermudan exercise (a futures option is European or American)",
        product,
    }
}

impl crate::instruments::bond_derivatives::BondFutureOption {
    /// The per-100 model value and its parts.
    ///
    /// On or after expiry, the intrinsic value against the quoted price.
    /// Before it: Black-76 (lognormal surface) or Bachelier (normal) on the
    /// quoted price at the surface's vol for the expiry and strike —
    /// undiscounted for a futures-style premium, where American exercise adds
    /// nothing; multiplied by the discount factor to expiry for a paid one,
    /// and for a paid American, Barone-Adesi–Whaley with zero carry.
    fn model_parts<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<FutureOptionParts<R>, PricingError> {
        use crate::instruments::bond_derivatives::{ExerciseStyle, PremiumStyle};
        let product = "BondFutureOption";
        let forward = view
            .future_price
            .ok_or_else(|| PricingError::MissingFuturePrice {
                contract: self.contract.clone(),
            })?;
        let vols = view.future_option_vol.as_ref().ok_or_else(|| {
            PricingError::MissingFutureOptionVols {
                contract: self.contract.clone(),
            }
        })?;
        let vol = vols.vol(self.expiry, self.strike);
        let convention = vols.convention();
        let lognormal_refused = |_| PricingError::UnsupportedForProduct {
            entry_point: "a non-positive futures price or strike under a lognormal surface",
            product,
        };
        if self.expiry <= view.as_of {
            let intrinsic =
                ((forward - self.strike) * self.kind.sign()).max(&R::additive_identity());
            return Ok(FutureOptionParts {
                value: intrinsic,
                european: intrinsic,
                early_exercise: R::additive_identity(),
                futures_price: forward,
                vol,
                time: 0.0,
                discount: R::multiplicative_identity(),
                critical: None,
                convention,
            });
        }
        let time = vols.year_fraction(self.expiry);
        let undiscounted = match convention {
            VolConvention::Lognormal => {
                crate::models::analytic::black76(forward, self.strike, vol, time, self.kind)
                    .map_err(lognormal_refused)?
            }
            VolConvention::Normal => {
                crate::models::analytic::bachelier(forward, self.strike, vol, time, self.kind)
            }
        };
        let european_only = |european: R, discount: R| FutureOptionParts {
            value: european,
            european,
            early_exercise: R::additive_identity(),
            futures_price: forward,
            vol,
            time,
            discount,
            critical: None,
            convention,
        };
        if self.premium_style == PremiumStyle::FuturesStyle {
            return Ok(european_only(undiscounted, R::multiplicative_identity()));
        }
        let discount = view.disc.discount(self.expiry)?;
        match (self.exercise, convention) {
            (ExerciseStyle::European, _) => Ok(european_only(undiscounted * discount, discount)),
            (ExerciseStyle::American, VolConvention::Lognormal) => {
                let american = crate::models::analytic::barone_adesi_whaley_on_future(
                    forward,
                    self.strike,
                    vol,
                    time,
                    discount,
                    self.kind,
                )
                .map_err(|e| match e {
                    crate::models::analytic::ModelError::CriticalPriceUnsolved => {
                        PricingError::SolverUnconverged {
                            solver: "the Barone-Adesi-Whaley critical price",
                            residual: f64::NAN,
                            iterations: 200,
                        }
                    }
                    other => lognormal_refused(other),
                })?;
                Ok(FutureOptionParts {
                    value: american.value,
                    european: american.european,
                    early_exercise: american.early_exercise,
                    futures_price: forward,
                    vol,
                    time,
                    discount,
                    critical: american.critical,
                    convention,
                })
            }
            (ExerciseStyle::American, VolConvention::Normal) => {
                Err(PricingError::UnsupportedForProduct {
                    entry_point: "American exercise with a paid premium on a normal vol surface \
                                  (Barone-Adesi-Whaley is lognormal)",
                    product,
                })
            }
            (ExerciseStyle::Bermudan, _) => Err(bermudan_refused(product)),
        }
    }

    /// The per-100 model value and the quantities it is priced from, on the
    /// passive view.
    ///
    /// # Errors
    /// As [`npv`](Priceable::npv).
    pub fn npv_with_diagnostics(
        &self,
        view: &PricingView<'_, f64>,
    ) -> Result<
        (
            f64,
            crate::instruments::bond_derivatives::BondFutureOptionDiagnostics,
        ),
        PricingError,
    > {
        let parts = self.model_parts(view)?;
        Ok((
            parts.value,
            crate::instruments::bond_derivatives::BondFutureOptionDiagnostics {
                futures_price: parts.futures_price,
                vol: parts.vol,
                convention: parts.convention,
                time: parts.time,
                discount: parts.discount,
                european: parts.european,
                early_exercise: parts.early_exercise,
                critical_price: parts.critical,
            },
        ))
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::bond_derivatives::BondFutureOption {
    /// `side · contracts · point value · (model − traded premium)` for a
    /// futures-style option — margined, so undiscounted and netting the price
    /// it was traded at — and `side · contracts · point value · model` for a
    /// paid one. The model is per 100: see `model_parts`.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        use crate::instruments::bond_derivatives::PremiumStyle;
        let model = self.model_parts(view)?.value;
        let per_100 = match self.premium_style {
            PremiumStyle::FuturesStyle => model - self.traded_premium,
            PremiumStyle::Paid => model,
        };
        Ok(per_100 * self.price_point_value())
    }

    /// Unsupported: an option is quoted as a price or a vol, not a rate.
    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "BondFutureOption",
        })
    }

    /// Unsupported: an option carries no margin.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "BondFutureOption",
        })
    }
}
