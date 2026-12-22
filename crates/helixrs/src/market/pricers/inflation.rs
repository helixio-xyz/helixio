//! Indexed bonds, inflation swaps and options.

use super::common::risky_on_view;
use crate::core::scalar::Scalar;
use crate::core::sides::TradeSide;
use crate::curves::discount::YieldCurve;
use crate::instruments::bonds;
use crate::instruments::cap_floor::CapFloorKind;
use crate::instruments::rates::{YoyInflationSwap, ZeroCouponInflationSwap};
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, RiskFactors,
};
use crate::statics::conventions::AccrualCompounding;

// --- InflationLinkedBond -----------------------------------------------------

impl PricingRiskFactors for bonds::InflationLinkedBond {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = RiskFactors::discounted_by(&self.collateral).indexed_on(&self.index);
        if let Some(key) = &self.security_spread {
            base = base.spread_by(key);
        }
        if let Some(issuer) = &self.issuer {
            base = base.referencing(issuer);
            base.needs_market_recovery = true;
        }
        Ok(base)
    }
}

impl bonds::InflationLinkedBond {
    /// The index ratio applied to a flow paying at `date`: the level at the
    /// lagged observation — a published fixing first, the curve otherwise —
    /// over the base index.
    ///
    /// # Errors
    /// The product error if the view carries no inflation curve; otherwise
    /// whatever the curve reports.
    pub fn index_ratio<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        date: jiff::civil::Date,
    ) -> Result<R, PricingError> {
        let level = view.observed_index_level_under(
            &self.index,
            self.lag_months,
            self.interpolation,
            date,
            "InflationLinkedBond",
        )?;
        Ok(level / self.base_index)
    }

    /// The indexed flows after the valuation: each real coupon scaled by its
    /// ratio, the redemption scaled or — when the floor binds — returned as
    /// the par amount **unmultiplied**, so the kink carries a one-sided
    /// derivative and no spurious index sensitivity.
    fn indexed_flows<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<Vec<(jiff::civil::Date, R)>, PricingError> {
        let valuation = view.as_of;
        let scale = self.real.face / 100.0;
        let per_100 = self.real.accrued_coupons_and_principal_per_100(valuation);
        let mut flows = Vec::with_capacity(per_100.len() + 1);
        for (accrual_end, date, coupon, principal) in per_100 {
            // The observation belongs to the period, not to the day the flow
            // happens to settle on: a payment rolled off a holiday pays the
            // same indexed amount, later. The two dates coincide unless the
            // bond carries a payment calendar.
            let ratio = self.index_ratio(view, accrual_end)?;
            flows.push((date, ratio * (coupon * scale)));
            // Every principal payment — a paydown at a period end, the
            // remaining face at maturity — is indexed at the period's ratio,
            // and the par floor guarantees each one in nominal terms, as the
            // cashflow table's redemption rows are floored. A bullet has one.
            if principal != 0.0 {
                let face = principal * scale;
                let redemption = if self.redemption_floor && ratio.value() < 1.0 {
                    R::from(face)
                } else {
                    ratio * face
                };
                flows.push((date, redemption));
            }
        }
        Ok(flows)
    }
}

impl<R: Scalar> Priceable<R> for bonds::InflationLinkedBond {
    /// The indexed flows discounted on the collateral curve; survival-weighted
    /// on the current indexed face when tagged.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let flows = self.indexed_flows(view)?;
        if self.issuer.is_some() {
            let valuation = view.as_of;
            let ratio_now = self.index_ratio(view, valuation)?.value();
            // Recovery on the face alive at default, as a fixed-rate
            // amortiser recovers, indexed at today's ratio (floored where the
            // redemption is). A bullet's face alive is its face throughout.
            let indexation = if self.redemption_floor {
                ratio_now.max(1.0)
            } else {
                ratio_now
            };
            return risky_on_view(
                &flows,
                |date| self.real.current_face(date) * indexation,
                self.real.maturity(),
                view,
                "InflationLinkedBond",
            );
        }
        let mut total = R::additive_identity();
        for (date, amount) in flows {
            total = total + amount * view.disc.discount(date)?;
        }
        Ok(total)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "InflationLinkedBond",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "InflationLinkedBond",
        })
    }
}

// --- inflation swaps ----------------------------------------------------------
//
// Both read the index through `PricingView::observed_index_level_under`, which
// is the linker's own path: same lag rule, same fixings-before-curve precedence, same
// typed refusal when no curve was resolved. Neither carries an index-ratio
// implementation of its own, and that is the requirement rather than an
// incidental tidiness — a second one would be the one nobody reconciles against
// the figures the linker is tied out to.

impl PricingRiskFactors for ZeroCouponInflationSwap {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral).indexed_on(&self.index))
    }
}

impl ZeroCouponInflationSwap {
    /// The index ratio the swap pays on: the level observed for maturity over
    /// the level observed for the base date, or over the agreed base level
    /// where the swap states one.
    ///
    /// # Errors
    /// The product error if the view carries no inflation curve and no fixing
    /// covers an observation; otherwise whatever the curve reports.
    pub fn index_ratio<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        // An agreed base is contract data, not a market observation.
        let base = match self.base_index {
            Some(level) => R::from(level),
            None => view.observed_index_level_under(
                &self.index,
                self.lag_months,
                self.interpolation,
                self.base_date,
                "ZeroCouponInflationSwap",
            )?,
        };
        let terminal = view.observed_index_level_under(
            &self.index,
            self.lag_months,
            self.interpolation,
            self.maturity,
            "ZeroCouponInflationSwap",
        )?;
        Ok(terminal / base)
    }

    /// The fixed side's terminal amount at `rate`: `N · (growth − 1)` under the
    /// swap's compounding over its whole life — the same shape a
    /// [`ZeroCouponSwap`](crate::instruments::rates::ZeroCouponSwap)'s fixed side takes.
    #[must_use]
    pub fn fixed_amount(&self, rate: f64) -> f64 {
        let tau = self.fixed_year_fraction();
        let growth_minus_one = match self.fixed_compounding {
            AccrualCompounding::Simple => rate * tau,
            AccrualCompounding::Compounded => (1.0 + rate).powf(tau) - 1.0,
            AccrualCompounding::Continuous => (rate * tau).exp() - 1.0,
        };
        self.notional * growth_minus_one
    }
}

/// An inflation swap's terms, checked before any curve is read: a maturity
/// after its base date and finite amounts. The builders are infallible, so
/// this is where a degenerate swap is refused.
fn inflation_swap_terms(
    product: &'static str,
    base_date: jiff::civil::Date,
    maturity: jiff::civil::Date,
    notional: f64,
    fixed_rate: f64,
) -> Result<(), PricingError> {
    let refuse = |detail: String| PricingError::MalformedTerms { product, detail };
    if maturity <= base_date {
        return Err(refuse(format!(
            "its maturity {maturity} is not after its base date {base_date}"
        )));
    }
    if !notional.is_finite() {
        return Err(refuse(format!("its notional is {notional}")));
    }
    if !fixed_rate.is_finite() {
        return Err(refuse(format!("its fixed rate is {fixed_rate}")));
    }
    Ok(())
}

impl ZeroCouponInflationSwap {
    fn checked_terms(&self) -> Result<(), PricingError> {
        inflation_swap_terms(
            "ZeroCouponInflationSwap",
            self.base_date,
            self.maturity,
            self.notional,
            self.fixed_rate,
        )
    }
}

impl<R: Scalar> Priceable<R> for ZeroCouponInflationSwap {
    /// `side · (N·(ratio − 1) − fixed) · DF(payment)`; nothing once the
    /// payment date has passed. The ratio reads the unadjusted maturity.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.checked_terms()?;
        let payment = self.payment_date();
        if payment <= view.as_of {
            return Ok(R::additive_identity());
        }
        let inflation = (self.index_ratio(view)? - 1.0) * self.notional;
        let fixed = self.fixed_amount(self.fixed_rate);
        Ok((inflation - fixed) * view.disc.discount(payment)? * self.receives.sign())
    }

    /// The breakeven inflation rate: the fixed rate whose terminal accrual
    /// matches the index's growth. Both sides pay on the same date, so the
    /// discount factor cancels and the inversion is closed-form.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.checked_terms()?;
        let tau = self.fixed_year_fraction();
        if tau <= 0.0 || self.notional == 0.0 {
            return Err(PricingError::DegenerateAnnuity {
                entry_point: "par_rate",
                product: "ZeroCouponInflationSwap",
            });
        }
        let growth = self.index_ratio(view)?;
        Ok(match self.fixed_compounding {
            AccrualCompounding::Simple => (growth - 1.0) / tau,
            AccrualCompounding::Compounded => (growth.ln() / tau).exponential() - 1.0,
            AccrualCompounding::Continuous => growth.ln() / tau,
        })
    }

    /// Unsupported: a zero-coupon inflation swap is quoted as a rate, and a
    /// margin over an index ratio is not a spread any contract carries.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "ZeroCouponInflationSwap",
        })
    }
}

impl PricingRiskFactors for YoyInflationSwap {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral).indexed_on(&self.index))
    }
}

impl YoyInflationSwap {
    /// The net payments still to come, `(date, amount)`, signed by side: what
    /// [`npv`](Priceable::npv) discounts.
    ///
    /// # Errors
    /// As [`ZeroCouponInflationSwap::index_ratio`].
    pub(crate) fn projected_payments(
        &self,
        view: &PricingView<'_, f64>,
    ) -> Result<Vec<(jiff::civil::Date, f64)>, PricingError> {
        let mut out = Vec::new();
        self.walk(view, |date, ratio, tau, _| {
            let amount = (ratio - 1.0 - self.fixed_rate) * (self.notional * tau);
            out.push((date, amount * self.receives.sign()));
        })?;
        Ok(out)
    }

    /// One walk over the periods still to pay: each one's annual index ratio,
    /// observed on the unadjusted boundaries, its year fraction and the
    /// discount factor at its rolled payment date.
    ///
    /// The valuation and the par rate both read this, so they cannot disagree
    /// about which periods are live or what each observes.
    ///
    /// # Errors
    /// As [`ZeroCouponInflationSwap::index_ratio`].
    fn walk<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        mut visit: impl FnMut(jiff::civil::Date, R, f64, R),
    ) -> Result<(), PricingError> {
        let observe = |date| {
            view.observed_index_level_under(
                &self.index,
                self.lag_months,
                self.interpolation,
                date,
                "YoyInflationSwap",
            )
        };
        let mut previous = None;
        for pair in self.dates.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            let payment = self.payment_date(end);
            if payment <= view.as_of {
                previous = None;
                continue;
            }
            // Consecutive live coupons share the same unadjusted observation.
            let opening = match previous {
                Some(level) => level,
                None => observe(start)?,
            };
            let closing = observe(end)?;
            previous = Some(closing);
            visit(
                payment,
                closing / opening,
                self.day_count.year_fraction(start, end),
                view.disc.discount(payment)?,
            );
        }
        Ok(())
    }
}

impl YoyInflationSwap {
    /// A one-date grid is a maturity not after the base date.
    fn checked_terms(&self) -> Result<(), PricingError> {
        let base = self.dates[0];
        let maturity = *self.dates.last().unwrap_or(&base);
        inflation_swap_terms(
            "YoyInflationSwap",
            base,
            maturity,
            self.notional,
            self.fixed_rate,
        )
    }
}

impl<R: Scalar> Priceable<R> for YoyInflationSwap {
    /// `side · Σ N·τ_i·((ratio_i − 1) − K) · DF(pay_i)` over the periods still
    /// to pay, each discounted from its rolled payment date.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.checked_terms()?;
        let mut total = R::additive_identity();
        self.walk(view, |_, ratio, tau, df| {
            let amount = (ratio - 1.0 - self.fixed_rate) * (self.notional * tau);
            total = total + amount * df;
        })?;
        Ok(total * self.receives.sign())
    }

    /// The fixed rate that values the swap at zero: the annuity-weighted
    /// average of the periods' index growth.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.checked_terms()?;
        let mut annuity = R::additive_identity();
        let mut floating = R::additive_identity();
        self.walk(view, |_, ratio, tau, df| {
            annuity = annuity + df * tau;
            floating = floating + (ratio - 1.0) * tau * df;
        })?;
        if annuity.value() == 0.0 {
            return Err(PricingError::DegenerateAnnuity {
                entry_point: "par_rate",
                product: "YoyInflationSwap",
            });
        }
        Ok(floating / annuity)
    }

    /// Unsupported: the swap is quoted as a rate, and its floating side carries
    /// no margin a breakeven would be taken over.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "YoyInflationSwap",
        })
    }
}

// --- YoyInflationCapFloor ----------------------------------------------------

impl PricingRiskFactors for crate::instruments::yoy_cap_floor::YoyInflationCapFloor {
    /// Discounts on the strip's collateral, observes its price index and reads
    /// the index's year-on-year optionlet vol surface.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral)
            .indexed_on(&self.index)
            .with_yoy_vols(&self.index))
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::yoy_cap_floor::YoyInflationCapFloor {
    /// `Σ N·τᵢ·DF(payᵢ)·optionletᵢ(K)` over the periods still to pay, each
    /// optionlet the one a capped (floored) YoY coupon composes its payoff
    /// from — see [`YoyInflationCoupon::option_rate`](crate::cashflows::coupons::YoyInflationCoupon::option_rate).
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        use crate::cashflows::coupons::AnyCoupon;
        let kind = match self.kind {
            CapFloorKind::Cap => crate::models::analytic::OptionKind::Call,
            CapFloorKind::Floor => crate::models::analytic::OptionKind::Put,
        };
        let mut total = R::additive_identity();
        for coupon in self.leg.coupons() {
            let AnyCoupon::YoyInflation(c) = coupon else {
                continue;
            };
            if c.payment_date <= view.as_of {
                continue;
            }
            let option = c.option_rate(self.strike, kind, view, &view.fixings, view.as_of)?;
            let df = view.disc.discount(c.payment_date)?;
            total = total + option * df * (c.notional * c.accrual);
        }
        Ok(total)
    }

    /// Unsupported: a cap is quoted as a price or a vol, not a rate.
    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "YoyInflationCapFloor",
        })
    }

    /// Unsupported: a cap carries no margin.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "YoyInflationCapFloor",
        })
    }
}

// --- ZeroCouponInflationCapFloor ---------------------------------------------

impl PricingRiskFactors for crate::instruments::cpi_cap_floor::ZeroCouponInflationCapFloor {
    /// Discounts on the option's collateral, observes its price index and
    /// reads the index's zero-coupon CPI vol surface.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral)
            .indexed_on(&self.index)
            .with_cpi_vols(&self.index))
    }
}

impl crate::instruments::cpi_cap_floor::ZeroCouponInflationCapFloor {
    /// The forward index ratio `I(T)/I(T0)`, each level observed as the
    /// zero-coupon inflation swap observes it: a print first, the curve
    /// otherwise.
    ///
    /// # Errors
    /// As [`ZeroCouponInflationSwap::index_ratio`].
    pub fn index_ratio<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let product = "ZeroCouponInflationCapFloor";
        let base =
            view.observed_index_level(&self.index, self.lag_months, self.base_date, product)?;
        let terminal =
            view.observed_index_level(&self.index, self.lag_months, self.maturity, product)?;
        Ok(terminal / base)
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::cpi_cap_floor::ZeroCouponInflationCapFloor {
    /// `N·DF(payment)·option(F, (1+k)^τ)`, `F` the forward index ratio:
    /// Black-76 on `F` for a lognormal CPI vol surface, Bachelier on it for a
    /// normal one, the vol read at the optionlet time and `k`; the intrinsic
    /// value once the terminal observation is published or the time has run
    /// out; nothing once the payment date has passed. The ratio reads the
    /// unadjusted maturity.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        use crate::models::analytic::OptionKind;
        let payment = self.payment_date();
        if payment <= view.as_of {
            return Ok(R::additive_identity());
        }
        let kind = match self.kind {
            CapFloorKind::Cap => OptionKind::Call,
            CapFloorKind::Floor => OptionKind::Put,
        };
        let forward = self.index_ratio(view)?;
        let strike = self.ratio_strike();
        let time = if crate::cashflows::coupons::observation_published(
            &self.index,
            self.maturity,
            self.lag_months,
            &view.fixings,
        ) {
            0.0
        } else {
            crate::marketdata::inflation_vol::optionlet_time(
                view.as_of,
                self.maturity,
                self.lag_months,
            )
        };
        let option = if time <= 0.0 {
            ((forward - strike) * kind.sign()).max(&R::additive_identity())
        } else {
            let vols =
                view.cpi_vol
                    .as_ref()
                    .ok_or_else(|| PricingError::MissingCpiInflationVols {
                        index: self.index.clone(),
                    })?;
            crate::marketdata::inflation_vol::zero_coupon_optionlet(
                vols,
                forward,
                strike,
                self.strike,
                time,
                kind,
            )
            .map_err(|e| PricingError::MalformedDeclaration {
                product: "ZeroCouponInflationCapFloor",
                detail: e.to_string(),
            })?
        };
        Ok(option * view.disc.discount(payment)? * self.notional)
    }

    /// Unsupported: an option is quoted as a price or a vol, not a rate.
    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "ZeroCouponInflationCapFloor",
        })
    }

    /// Unsupported: an option carries no margin.
    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "ZeroCouponInflationCapFloor",
        })
    }
}
