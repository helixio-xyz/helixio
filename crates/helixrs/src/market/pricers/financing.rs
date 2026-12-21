//! Bond forwards, repos, financing swaps and fees.

use super::common::{ONE_BP, require_annuity};
use super::fx::today_rate_between;
use crate::cashflows::legs::OneCurve;
use crate::core::scalar::Scalar;
use crate::core::sides::TradeSide;
use crate::curves::discount::YieldCurve;
use crate::curves::survival::SurvivalProbability;
use crate::instruments::bonds;
use crate::instruments::financing::{BondForward, BondTotalReturnSwap};
use crate::instruments::repo::{CouponTreatment, Repo, RepoMargin, RepoRate, RepoValuation};
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, ResolvedCurve, RiskFactors,
};
use crate::statics::securities::PriceBasis;

// --- BondForward -------------------------------------------------------------

impl PricingRiskFactors for BondForward {
    /// Discounts on the declared collateral, carries on the repo curve, and —
    /// only when the forward knocks out — references the issuer.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let factors = RiskFactors::discounted_by(&self.collateral).financed_on(&self.repo_key);
        Ok(match &self.knockout_issuer {
            Some(issuer) => factors.referencing(issuer),
            None => factors,
        })
    }
}

impl<R: Scalar> Priceable<R> for BondForward {
    /// `sign · (F_dirty·N/100 − strike_amount) · DF_disc(settle)`, scaled by
    /// the issuer's survival to the forward date when the forward knocks out.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let unsupported = || PricingError::UnsupportedForProduct {
            entry_point: "npv",
            product: "BondForward",
        };
        // Settled: the bond and the cash have changed hands, and the curves
        // are not asked for the forward date behind them.
        if self.settlement_date <= view.as_of {
            return Ok(R::additive_identity());
        }
        let repo = view.repo.as_ref().ok_or_else(unsupported)?;
        let forward: R = bonds::forward_price_on_curves(
            &self.bond,
            self.forward_date,
            &view.disc,
            repo,
            PriceBasis::Dirty,
            self.coupon_discounting,
        )?;
        let mut discount = view.disc.discount(self.settlement_date)?;
        if self.knockout_issuer.is_some() {
            let credit = view.credit.as_ref().ok_or_else(unsupported)?;
            discount = discount * credit.survival_probability(self.forward_date)?;
        }
        let payoff = forward * (self.notional / 100.0) - self.strike_amount();
        Ok(payoff * discount * self.position.sign())
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "BondForward",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "BondForward",
        })
    }
}

// --- Repo --------------------------------------------------------------------

impl PricingRiskFactors for Repo {
    /// Accrual does not use a financing curve. Discounted modes are
    /// financed on the cascade's last key — the currency's general collateral,
    /// or the one key named — which must resolve, and on the tiers before it,
    /// which may be absent; discounted by its own currency for the seam; and,
    /// floating, projecting its overnight index.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let (gc, tiers) = self
            .repo_keys
            .split_last()
            .expect("a repo always carries a repo key");
        self.validate_valuation()
            .map_err(|e| PricingError::MalformedDeclaration {
                product: "Repo",
                detail: e.to_string(),
            })?;
        let mut factors = RiskFactors::discounted_by(&self.discount);
        if self.valuation != RepoValuation::Accrual {
            factors = factors.financed_on(gc);
            if !tiers.is_empty() {
                factors = factors.financed_on_basket(tiers);
            }
        }
        // A foreign bond is valued on its own currency's curve for margin.
        if let Some(foreign) = &self.collateral_discount {
            factors = factors.also_discounted_by(foreign);
        }
        Ok(match &self.terms.rate {
            RepoRate::Floating { index, .. } => factors.projecting(index),
            RepoRate::Fixed(_) => factors,
        })
    }
}

impl Repo {
    fn discounted_cash_leg<R: Scalar>(
        &self,
        as_of: jiff::civil::Date,
        curve: &impl YieldCurve<R>,
        redemption: R,
    ) -> Result<R, PricingError> {
        let value = if self.terms.start < as_of {
            redemption
        } else {
            redemption - curve.discount(self.terms.start)? * self.cash
        };
        Ok(value * self.sign())
    }

    /// Single-payment classic repo on one directly held financing curve.
    pub(crate) fn fixed_cash_leg(
        &self,
        as_of: jiff::civil::Date,
        curve: &impl YieldCurve<f64>,
        rate: f64,
    ) -> Result<f64, PricingError> {
        if self.terms.end <= as_of {
            return Ok(0.0);
        }
        let tau = self
            .terms
            .day_count
            .year_fraction(self.terms.start, self.terms.end);
        let far = (rate * tau + 1.0) * self.cash;
        let redemption = curve.discount(self.terms.end)? * far;
        // Every yield curve is anchored at one on its reference date.
        if self.terms.start == as_of && curve.reference_date() == as_of {
            return Ok((redemption - self.cash) * self.sign());
        }
        self.discounted_cash_leg(as_of, curve, redemption)
    }

    /// Cash outstanding for the current period, before the side sign.
    pub(crate) fn accrued_balance<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let from = self.unpaid_from(view.as_of);
        let to = view.as_of.min(self.terms.end);
        if to <= from {
            return Ok(R::from(self.cash));
        }
        let interest = match &self.terms.rate {
            RepoRate::Fixed(rate) => R::from(rate * self.terms.day_count.year_fraction(from, to)),
            RepoRate::Floating { index, spread } => {
                let strip = crate::instruments::repo::strip(&self.terms, index, from, to, *spread)
                    .map_err(|e| PricingError::MalformedDeclaration {
                        product: "Repo",
                        detail: e.to_string(),
                    })?;
                let fwd: &dyn YieldCurve<R> = view.projection();
                strip.rate(Some(fwd), &view.fixings, view.as_of)? * strip.accrual
            }
        };
        Ok((interest + 1.0) * self.cash)
    }

    /// Dirty collateral value in cash currency, independent of haircut and margin basis.
    pub(crate) fn security_value<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let (curve, fx) = if self.fx_rate.is_some() {
            let foreign = view
                .foreign
                .as_ref()
                .ok_or(PricingError::UnsupportedForProduct {
                    product: "Repo",
                    entry_point: "security leg without foreign discount curve",
                })?;
            let pair = crate::marketdata::fx::CurrencyPair::new(
                self.collateral.currency,
                self.terms.currency,
            );
            (
                foreign,
                today_rate_between(view, pair, foreign, &view.disc, "Repo")?,
            )
        } else {
            (&view.disc, R::multiplicative_identity())
        };
        let dirty = bonds::forward_price_with(
            &self.collateral,
            view.as_of,
            curve,
            curve,
            PriceBasis::Dirty,
        )?;
        Ok(dirty * fx * (self.face / 100.0))
    }

    fn net_cash<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        include_opening: bool,
    ) -> Result<R, PricingError> {
        let curve = self.repo_curve_of(view)?;
        let redemption = curve.discount(self.terms.end)? * self.far_amount(view)?
            + self.interim_interest(view, curve)?;
        if include_opening && self.terms.start >= view.as_of {
            Ok(redemption - curve.discount(self.terms.start)? * self.cash)
        } else {
            Ok(redemption)
        }
    }

    /// The repo curve that prices and the tier it came from, counting the
    /// cascade from the security (0) to the general collateral (last).
    fn priced_curve<'v, 'a, R: Scalar>(
        &self,
        view: &'v PricingView<'a, R>,
    ) -> Result<(&'v ResolvedCurve<'a, R>, usize), PricingError> {
        if let Some((tier, curve)) = view
            .repo_basket
            .iter()
            .enumerate()
            .find_map(|(i, c)| c.as_ref().map(|c| (i, c)))
        {
            return Ok((curve, tier));
        }
        let gc = view
            .repo
            .as_ref()
            .ok_or(PricingError::UnsupportedForProduct {
                entry_point: "npv",
                product: "Repo",
            })?;
        Ok((gc, self.repo_keys.len() - 1))
    }

    /// The repo curve that prices this repo on `view`.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn repo_curve_of<'v, 'a, R: Scalar>(
        &self,
        view: &'v PricingView<'a, R>,
    ) -> Result<&'v ResolvedCurve<'a, R>, PricingError> {
        Ok(self.priced_curve(view)?.0)
    }

    /// The accrual `I` over the strip from `from` to the far date: `r·τ` for a
    /// fixed rate, the compounded index plus the spread times `τ` for a
    /// floating one.
    fn accrual<R: Scalar>(
        &self,
        from: jiff::civil::Date,
        strip: Option<&crate::cashflows::coupons::OvernightCoupon>,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        match (&self.terms.rate, strip) {
            (RepoRate::Fixed(r), _) => Ok(R::from(
                r * self.terms.day_count.year_fraction(from, self.terms.end),
            )),
            (RepoRate::Floating { .. }, Some(coupon)) => {
                let fwd: &dyn YieldCurve<R> = view.projection();
                Ok(coupon.rate(Some(fwd), &view.fixings, view.as_of)? * coupon.accrual)
            }
            // A coupon paid on the far date itself is reinvested over nothing.
            (RepoRate::Floating { .. }, None) => Ok(R::additive_identity()),
        }
    }

    /// What one unit of `coupon` is worth at the far date: grown at the repo's
    /// own rate from its payment date, `1 + I(t_c, end)` — or, paid after the
    /// far date, carried back, `1 − I(end, t_c)`, the simple period run in
    /// reverse.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn coupon_growth<R: Scalar>(
        &self,
        coupon: &crate::instruments::repo::WindowCoupon,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let end = self.terms.end;
        if coupon.paid_after(end) {
            let back = match &self.terms.rate {
                RepoRate::Fixed(r) => {
                    R::from(r * self.terms.day_count.year_fraction(end, coupon.date))
                }
                RepoRate::Floating { .. } => match &coupon.reinvested {
                    Some(strip) => {
                        let fwd: &dyn YieldCurve<R> = view.projection();
                        strip.rate(Some(fwd), &view.fixings, view.as_of)? * strip.accrual
                    }
                    None => R::additive_identity(),
                },
            };
            return Ok(R::multiplicative_identity() - back);
        }
        Ok(self.accrual(coupon.date, coupon.reinvested.as_ref(), view)? + 1.0)
    }

    /// The far amount the contract fixes: `N·(1 + I)`, less — for a
    /// buy/sell-back — each coupon the lender is entitled to over the term,
    /// carried to the far date at the repo's own rate.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn far_amount<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        // A scheduled repo has paid every earlier period's interest already;
        // the far date pays the last period's with the principal.
        let from = self
            .interest_dates
            .last()
            .copied()
            .unwrap_or(self.terms.start);
        let interest = self.accrual(from, self.floating.as_ref(), view)?;
        let mut far = (interest + 1.0) * self.cash;
        if self.coupons == CouponTreatment::BuySellBack && self.fx_rate.is_some() {
            // Its coupons are in another currency than the cash they would net
            // against, at a rate the contract does not state.
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "a cross-currency buy/sell-back",
                product: "Repo",
            });
        }
        if self.coupons == CouponTreatment::BuySellBack {
            for coupon in &self.window {
                let grown = self.coupon_growth(coupon, view)?;
                far = far - grown * (coupon.per_100 * self.face / 100.0);
            }
        }
        Ok(far)
    }

    /// The interim periods still unpaid as `(start, end, τ, rate)`: the fixed
    /// rate, or the period's compounded index plus spread on its own strip.
    ///
    /// # Errors
    /// Whatever the projection and fixings report.
    pub fn interim_periods<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<Vec<(jiff::civil::Date, jiff::civil::Date, f64, R)>, PricingError> {
        let periods = self.interest_periods();
        let mut out = Vec::new();
        for (i, (start, end, tau)) in periods[..periods.len() - 1].iter().enumerate() {
            if *end <= view.as_of {
                continue;
            }
            out.push(match (&self.terms.rate, self.interest_strips.get(i)) {
                (RepoRate::Fixed(r), _) => (*start, *end, *tau, R::from(*r)),
                (RepoRate::Floating { .. }, Some(strip)) => {
                    let fwd: &dyn YieldCurve<R> = view.projection();
                    let rate = strip.rate(Some(fwd), &view.fixings, view.as_of)?;
                    (*start, *end, strip.accrual, rate)
                }
                (RepoRate::Floating { .. }, None) => {
                    unreachable!("a scheduled floating repo carries a strip per period")
                }
            });
        }
        Ok(out)
    }

    /// The interim interest payments still owed, each `cash · r · τ`
    /// discounted on `curve` from its own date; zero on an unscheduled repo.
    fn interim_interest<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        curve: &dyn YieldCurve<R>,
    ) -> Result<R, PricingError> {
        let mut total = R::additive_identity();
        if self.interest_dates.is_empty() {
            return Ok(total);
        }
        self.scheduled_terms()?;
        for (_, end, tau, rate) in self.interim_periods(view)? {
            total = total + curve.discount(end)? * rate * (self.cash * tau);
        }
        Ok(total)
    }

    /// `cash · Σ DF(tᵢ) τᵢ` over the periods still unpaid, the last included,
    /// each `τ` the one its interest accrues on.
    fn unpaid_annuity<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        curve: &dyn YieldCurve<R>,
    ) -> Result<R, PricingError> {
        let mut annuity = R::additive_identity();
        for (_, end, tau, _) in self.interim_periods(view)? {
            annuity = annuity + curve.discount(end)? * (self.cash * tau);
        }
        let periods = self.interest_periods();
        let last_tau = match (&self.terms.rate, &self.floating) {
            (RepoRate::Floating { .. }, Some(strip)) => strip.accrual,
            _ => periods[periods.len() - 1].2,
        };
        Ok(annuity + curve.discount(self.terms.end)? * (self.cash * last_tau))
    }

    /// A schedule booked and the coupons switched to buy/sell-back after it:
    /// the far amount nets coupons a periodic leg has no place for.
    fn scheduled_terms(&self) -> Result<(), PricingError> {
        if self.coupons == CouponTreatment::BuySellBack {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "npv of a buy/sell-back with an interest schedule",
                product: "Repo",
            });
        }
        Ok(())
    }

    /// How the far amount moves per unit of rate (fixed) or spread
    /// (floating): `N·τ` less each netted coupon's `c·τ_c`.
    fn far_slope(&self) -> f64 {
        let mut slope = self.cash * self.year_fraction();
        if self.coupons == CouponTreatment::BuySellBack {
            for coupon in &self.window {
                let tau = if coupon.paid_after(self.terms.end) {
                    -self
                        .terms
                        .day_count
                        .year_fraction(self.terms.end, coupon.date)
                } else {
                    self.terms
                        .day_count
                        .year_fraction(coupon.date, self.terms.end)
                };
                slope -= coupon.per_100 * self.face / 100.0 * tau;
            }
        }
        slope
    }

    /// The rate (fixed) or spread (floating) at which the cash leg is worth
    /// nothing: the far amount that repays the cash at the repo curve's own
    /// forward, reached from the trade's along the far amount's slope.
    fn par_level<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.valuation != RepoValuation::NetCash {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "par quote requires net_cash valuation",
                product: "Repo",
            });
        }
        let (curve, _) = self.priced_curve(view)?;
        let at_end = curve.discount(self.terms.end)?;
        let lent = if self.terms.start < view.as_of {
            R::multiplicative_identity()
        } else {
            curve.discount(self.terms.start)?
        };
        let current = match &self.terms.rate {
            RepoRate::Fixed(r) => *r,
            RepoRate::Floating { spread, .. } => *spread,
        };
        if !self.interest_dates.is_empty() {
            // Linear in the rate over the unpaid periods' annuity:
            // the rate that returns what was lent.
            let annuity = self.unpaid_annuity(view, curve)?;
            let received = self.interim_interest(view, curve)? + at_end * self.far_amount(view)?;
            return Ok((lent * self.cash - received) / annuity + current);
        }
        let target = lent / at_end * self.cash;
        Ok((target - self.far_amount(view)?) / self.far_slope() + current)
    }
}

impl Repo {
    /// The trade with its collateral: the cash leg plus the bond received,
    /// less the bond returned at its repo forward, less — classic — the
    /// coupons manufactured back. The forwards are financed and discounted on
    /// the repo curve, the spot on the trade's discount curve. A foreign bond
    /// (a cross-currency repo) is valued in its own currency on its own
    /// discount curve — no repo curve of the cash currency finances it — and
    /// converted at spot, as its margin is.
    ///
    /// # Errors
    /// As [`Priceable::npv`], and a cross-currency repo without the
    /// collateral currency's discount curve.
    pub fn package_value_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let as_of = view.as_of;
        if self.terms.end <= as_of {
            return Ok(R::additive_identity());
        }
        let (disc, repo, spot): (&ResolvedCurve<'_, R>, &ResolvedCurve<'_, R>, R) =
            if self.fx_rate.is_none() {
                (&view.disc, self.priced_curve(view)?.0, R::from(1.0))
            } else {
                let foreign = view
                .foreign
                .as_ref()
                .ok_or(PricingError::UnsupportedForProduct {
                    entry_point: "package_value without the collateral currency's discount curve",
                    product: "Repo",
                })?;
                let pair = crate::marketdata::fx::CurrencyPair::new(
                    self.collateral.currency,
                    self.terms.currency,
                );
                let spot = today_rate_between(view, pair, foreign, &view.disc, "Repo")?;
                (foreign, foreign, spot)
            };
        let forward = |t| {
            crate::instruments::bonds::forward_price_with(
                &self.collateral,
                t,
                disc,
                repo,
                crate::statics::securities::PriceBasis::Dirty,
            )
        };
        let received = if self.terms.start <= as_of {
            forward(as_of)?
        } else {
            forward(self.terms.start)? * repo.discount(self.terms.start)?
        };
        let returned = forward(self.terms.end)? * repo.discount(self.terms.end)?;
        let mut leg = received - returned;
        if self.coupons == CouponTreatment::Classic {
            for coupon in &self.window {
                if coupon.date > as_of {
                    // Paid inside the term it is carried on the repo curve, as
                    // the forward nets it; paid after, ex-dividend, it is a
                    // claim on the bond's own curve, as the spot counts it.
                    let df = if coupon.paid_after(self.terms.end) {
                        disc.discount(coupon.date)?
                    } else {
                        repo.discount(coupon.date)?
                    };
                    leg = leg - df * coupon.per_100;
                }
            }
        }
        let collateral = leg * spot * (self.sign() * self.face / 100.0);
        Ok(self.net_cash(view, true)? * self.sign() + collateral)
    }

    /// [`package_value_with`](Self::package_value_with) against `market`.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn package_value(
        &self,
        market: &crate::market::store::MarketContext,
    ) -> Result<f64, PricingError> {
        self.package_measure(market, Self::package_value_with)
    }

    /// Fixed decimal rate that zeros the complete package on or before opening.
    ///
    /// # Errors
    /// As [`Self::package_value`], or for floating, started or rate-insensitive repos.
    pub fn package_par_rate(
        &self,
        market: &crate::market::store::MarketContext,
    ) -> Result<f64, PricingError> {
        self.package_measure(market, Self::package_par_rate_with)
    }

    /// Fixed rate that zeros [`Self::package_value_with`].
    ///
    /// # Errors
    /// As [`Self::package_par_rate`].
    pub fn package_par_rate_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        let RepoRate::Fixed(rate) = self.terms.rate else {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "package_par_rate",
                product: "Repo (floating)",
            });
        };
        // After opening the initial exchange is settled, so the residual
        // package no longer defines an inception quote.
        if view.as_of > self.terms.start {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "package_par_rate after opening",
                product: "Repo",
            });
        }
        let curve = self.repo_curve_of(view)?;
        // Collateral forwards are independent of the contractual rate.
        let annuity = if self.interest_dates.is_empty() {
            curve.discount(self.terms.end)? * self.far_slope()
        } else {
            self.unpaid_annuity(view, curve)?
        };
        if annuity.value() == 0.0 {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "package_par_rate with zero annuity",
                product: "Repo",
            });
        }
        Ok(R::from(rate) - self.package_value_with(view)? * self.sign() / annuity)
    }

    fn package_measure(
        &self,
        market: &crate::market::store::MarketContext,
        measure: impl FnOnce(&Self, &PricingView<'_, f64>) -> Result<f64, PricingError>,
    ) -> Result<f64, PricingError> {
        // Package valuation always prices the complete exchanges on repo.
        if self.valuation == RepoValuation::Accrual {
            let mut financed = self.clone();
            financed.valuation = RepoValuation::NetCash;
            financed.include_security_leg = false;
            return financed.priced_passive(market, measure);
        }
        self.priced_passive(market, measure)
    }

    // On repayment the collateral is released. No outstanding cash or
    // collateral remains to mark, even if historical prints are unavailable.
    fn settled_margin(&self, market: &crate::market::store::MarketContext) -> Option<RepoMargin> {
        (market.as_of()? >= self.terms.end).then(|| RepoMargin {
            exposure: 0.0,
            collateral_value: 0.0,
            required: 0.0,
            excess: 0.0,
            haircut: self.haircut(),
        })
    }

    /// The margin position on `market`, the collateral priced off its curves
    /// on the margin basis.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn margin(
        &self,
        market: &crate::market::store::MarketContext,
    ) -> Result<RepoMargin, PricingError> {
        if let Some(settled) = self.settled_margin(market) {
            return Ok(settled);
        }
        self.priced_passive(market, |repo, view| {
            // The collateral on its own currency's curve.
            let curve = match (&repo.collateral_discount, &view.foreign) {
                (None, _) => &view.disc,
                (Some(_), Some(foreign)) => foreign,
                (Some(_), None) => {
                    return Err(PricingError::UnsupportedForProduct {
                        entry_point: "margin without the collateral currency's discount curve",
                        product: "Repo",
                    });
                }
            };
            let dirty: f64 = crate::instruments::bonds::forward_price_with(
                &repo.collateral,
                view.as_of,
                curve,
                curve,
                crate::statics::securities::PriceBasis::Dirty,
            )?;
            let price = match repo.terms.margin_basis {
                crate::statics::securities::PriceBasis::Dirty => dirty,
                crate::statics::securities::PriceBasis::Clean => {
                    dirty - repo.collateral.accrued(view.as_of)
                }
            };
            repo.margin_on(view, price)
        })
    }

    /// The margin position on `market` with the collateral at a quoted
    /// `price` per 100 on the margin basis — a screen mark.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn margin_at(
        &self,
        market: &crate::market::store::MarketContext,
        price: f64,
    ) -> Result<RepoMargin, PricingError> {
        if let Some(settled) = self.settled_margin(market) {
            return Ok(settled);
        }
        self.priced_passive(market, |repo, view| repo.margin_on(view, price))
    }

    fn margin_on(
        &self,
        view: &PricingView<'_, f64>,
        price: f64,
    ) -> Result<RepoMargin, PricingError> {
        let exposure = self.accrued_balance(view)?;
        // A foreign bond's value in the cash currency, at spot.
        let spot = match self.fx_rate {
            None => 1.0,
            Some(_) => view.fx.rate(crate::marketdata::fx::CurrencyPair::new(
                self.collateral.currency,
                self.terms.currency,
            ))?,
        };
        let collateral_value = self.face * price / 100.0 * spot;
        let required = exposure * self.terms.margin_ratio;
        Ok(RepoMargin {
            exposure,
            collateral_value,
            required,
            excess: collateral_value - required,
            haircut: self.haircut(),
        })
    }

    /// Signed financing payments leaving the valuation between two closes.
    /// The opening exchange remains in net PV on its own date. Interest and
    /// redemption leave PV on their payment dates, including under accrual.
    pub(crate) fn cash_through(
        &self,
        market: &crate::market::store::MarketContext,
        to: jiff::civil::Date,
        open: bool,
    ) -> Result<f64, PricingError> {
        let from = market.reference_date();
        let opening = if self.valuation == RepoValuation::NetCash
            && from <= self.terms.start
            && self.terms.start < to
        {
            -self.cash
        } else {
            0.0
        };
        let due = |date| from < date && date <= to;
        if open || !(due(self.terms.end) || self.interest_dates.iter().copied().any(due)) {
            return Ok(self.sign() * opening);
        }
        self.priced_passive(market, |repo, view| {
            let mut paid = opening;
            for (_, end, tau, rate) in repo.interim_periods(view)? {
                if due(end) {
                    paid += repo.cash * rate * tau;
                }
            }
            if due(repo.terms.end) {
                paid += repo.far_amount(view)?;
            }
            Ok(repo.sign() * paid)
        })
    }

    fn priced_passive<T>(
        &self,
        market: &crate::market::store::MarketContext,
        measure: impl FnOnce(&Self, &PricingView<'_, f64>) -> Result<T, PricingError>,
    ) -> Result<T, PricingError> {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        let resolved = view.resolve(&self.risk_factors()?)?;
        measure(self, &resolved)
    }
}

impl PricingRiskFactors for crate::instruments::repo::TriPartyRepo {
    /// The cash leg's: the schedule's repo curve, then general collateral.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.cash_leg.risk_factors()
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::repo::TriPartyRepo {
    /// The cash leg on the schedule's repo curve.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.cash_leg.npv(view)
    }

    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.cash_leg.par_rate(view)
    }

    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.cash_leg.par_spread(view)
    }
}

impl crate::instruments::repo::TriPartyRepo {
    /// The margin position on `market`: the exposure the cash leg carries,
    /// against the allocation at its dirty value on its discount curve, each
    /// bond counted net of its haircut. `required` is the exposure plus the
    /// haircuts, so `excess` is the haircut value less the exposure, and
    /// `haircut` the basket's value-weighted one.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn margin(
        &self,
        market: &crate::market::store::MarketContext,
    ) -> Result<RepoMargin, PricingError> {
        self.margin_with_allocation(market, |_, _, _, _| {})
    }

    pub(crate) fn margin_with_allocation(
        &self,
        market: &crate::market::store::MarketContext,
        mut visit: impl FnMut(&crate::TriPartyAllocation, f64, f64, f64),
    ) -> Result<RepoMargin, PricingError> {
        if let Some(settled) = self.cash_leg.settled_margin(market) {
            return Ok(settled);
        }
        self.cash_leg.priced_passive(market, |leg, view| {
            let exposure = leg.margin_on(view, 0.0)?.exposure;
            let (mut value, mut eligible) = (0.0, 0.0);
            for held in &self.allocation {
                let dirty: f64 = crate::instruments::bonds::forward_price_with(
                    &held.bond,
                    view.as_of,
                    &view.disc,
                    &view.disc,
                    crate::statics::securities::PriceBasis::Dirty,
                )?;
                let worth = held.face * dirty / 100.0;
                value += worth;
                let net = worth * (1.0 - held.haircut);
                eligible += net;
                visit(held, dirty, worth, net);
            }
            Ok(RepoMargin {
                exposure,
                collateral_value: value,
                required: exposure + (value - eligible),
                excess: eligible - exposure,
                haircut: 1.0 - eligible / value,
            })
        })
    }
}

impl PricingRiskFactors for crate::instruments::repo::SecuritiesLoan {
    /// The loan's repo's: its discount curve, and the financing curve the
    /// bond's forward value is carried on.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        if self.collateral != crate::LoanCollateral::Cash
            && self.fee_valuation == crate::FundingValuation::Accrual
        {
            return Ok(RiskFactors::discounted_by(&self.loan.discount));
        }
        self.loan.risk_factors()
    }
}

impl crate::instruments::repo::SecuritiesLoan {
    /// Accrual marks elapsed days of the current period at today's dirty value.
    /// Cash settlement always uses the full contractual period.
    pub(crate) fn fee_mark<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        mut visit: impl FnMut(jiff::civil::Date, jiff::civil::Date, R, R),
    ) -> Result<R, PricingError> {
        if self.fee_valuation == crate::FundingValuation::Mtm {
            return self.fee_value(view, visit);
        }
        let from = self.loan.unpaid_from(view.as_of);
        if view.as_of <= from || view.as_of >= self.loan.terms.end || self.fee == 0.0 {
            return Ok(R::additive_identity());
        }
        let tau = self.loan.terms.day_count.year_fraction(from, view.as_of);
        let amount = self.loan.security_value(view)? * (self.fee_sign() * self.fee * tau);
        visit(from, view.as_of, amount, R::multiplicative_identity());
        Ok(amount)
    }

    /// The fee still to be paid: per interest period, `fee · N/100 · Σ
    /// τ_d·F(d)` over its days, `F(d)` the bond's forward dirty price on its
    /// financing curve, discounted from the period's end. A period paid by
    /// today is gone; a day already past accrues on today's price.
    fn fee_value<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        mut visit: impl FnMut(jiff::civil::Date, jiff::civil::Date, R, R),
    ) -> Result<R, PricingError> {
        let terms = &self.loan.terms;
        if terms.end <= view.as_of || self.fee == 0.0 {
            return Ok(R::additive_identity());
        }
        let financing = self.loan.repo_curve_of(view)?;
        // Fee dates advance monotonically. Keep the numerator in this pricing
        // mode and valuation only, including across fee payment boundaries.
        let bond = &self.loan.collateral;
        let mut cached = None;
        let mut paid = R::additive_identity();
        let mut previous = terms.start;
        for to in self.loan.interest_dates.iter().copied().chain([terms.end]) {
            let from = std::mem::replace(&mut previous, to);
            if to <= view.as_of {
                continue;
            }
            let mut accrued = R::additive_identity();
            let mut day = from;
            while day < to {
                let next = day.tomorrow().expect("day precedes the payment date");
                let t = day.max(view.as_of);
                let ex = bond.forgone_coupon_date(t);
                let pv = match cached {
                    Some((payment, entitlement, pv)) if t < payment && ex == entitlement => pv,
                    _ => {
                        let (pv, payment) = bonds::forward_numerator(
                            bond,
                            t,
                            &view.disc,
                            financing,
                            ex,
                            bonds::CouponDiscounting::Repo,
                        )?;
                        cached = Some((payment, ex, pv));
                        pv
                    }
                };
                let price = pv / financing.discount(t)?;
                accrued = accrued + price * terms.day_count.year_fraction(day, next);
                day = next;
            }
            let df = match self.fee_discounting {
                crate::FundingDiscounting::Csa => view.disc.discount(to)?,
                crate::FundingDiscounting::Repo => financing.discount(to)?,
            };
            visit(
                from,
                to,
                accrued * (self.fee_sign() * self.fee * self.loan.face / 100.0),
                df,
            );
            paid = paid + df * accrued;
        }
        Ok(paid * (self.fee_sign() * self.fee * self.loan.face / 100.0))
    }

    /// Signed fee and cash collateral settlements projected at the first close.
    pub(crate) fn cash_through(
        &self,
        market: &crate::market::store::MarketContext,
        to: jiff::civil::Date,
    ) -> Result<f64, PricingError> {
        let mut cash = if self.collateral == crate::LoanCollateral::Cash {
            self.loan.cash_through(market, to, false)?
        } else {
            0.0
        };
        let due = |date: &jiff::civil::Date| market.reference_date() < *date && *date <= to;
        if self.fee != 0.0
            && (due(&self.loan.terms.end) || self.loan.interest_dates.iter().any(due))
        {
            self.loan.priced_passive(market, |_, view| {
                self.fee_value(view, |_, end, amount, _| {
                    if end <= to {
                        cash += amount;
                    }
                })
            })?;
        }
        Ok(cash)
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::repo::SecuritiesLoan {
    /// The fee, and against cash the repo at the rebate.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let fee = self.fee_mark(view, |_, _, _, _| {})?;
        if self.collateral == crate::instruments::repo::LoanCollateral::Cash {
            Ok(fee + self.loan.npv(view)?)
        } else {
            Ok(fee)
        }
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "SecuritiesLoan",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "SecuritiesLoan",
        })
    }
}

impl PricingRiskFactors for crate::instruments::repo::OpenRepo {
    /// The repo's own: its far date changes nothing it reads.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.repo.risk_factors()
    }
}

impl crate::instruments::repo::OpenRepo {
    pub(crate) fn dated(&self, as_of: jiff::civil::Date) -> Result<Repo, PricingError> {
        self.on(as_of)
            .map_err(|error| PricingError::MalformedDeclaration {
                product: "OpenRepo",
                detail: error.to_string(),
            })
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::repo::OpenRepo {
    /// The repo ending on the next business day after the valuation.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.dated(view.as_of)?.npv(view)
    }

    /// The rate at which that repo is worth nothing.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.dated(view.as_of)?.par_rate(view)
    }

    /// That repo's par spread.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.dated(view.as_of)?.par_spread(view)
    }
}

impl<R: Scalar> Priceable<R> for Repo {
    /// The selected cash balance less optional dirty collateral, signed for
    /// the cash lender (+) or borrower (−). All modes expire on the far date.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let as_of = view.as_of;
        if self.terms.end <= as_of {
            return Ok(R::additive_identity());
        }
        let mut value = match self.valuation {
            RepoValuation::NetCash => self.net_cash(view, true)?,
            RepoValuation::OutstandingCash => self.net_cash(view, false)?,
            RepoValuation::Accrual => self.accrued_balance(view)?,
        };
        if self.include_security_leg {
            value = value - self.security_value(view)?;
        }
        Ok(value * self.sign())
    }

    /// The fixed simple rate at which this repo, under its own coupon
    /// treatment, is worth nothing. A floating repo quotes a par spread.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        match self.terms.rate {
            RepoRate::Fixed(_) => self.par_level(view),
            RepoRate::Floating { .. } => Err(PricingError::UnsupportedForProduct {
                entry_point: "par_rate",
                product: "Repo (floating)",
            }),
        }
    }

    /// Fixed: the trade's rate less the par rate. Floating: the spread over
    /// the compounded index at which the repo is worth nothing.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        match self.terms.rate {
            RepoRate::Fixed(r) => Ok(-(self.par_level(view)? - r)),
            RepoRate::Floating { .. } => self.par_level(view),
        }
    }
}

// --- BondTotalReturnSwap -----------------------------------------------------

impl PricingRiskFactors for BondTotalReturnSwap {
    /// Discounts in funding currency, carries on the package repo curve with each
    /// constituent's own carry curve declared as the repo basket, and
    /// projects the funding index when one is named.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut factors = RiskFactors::discounted_by(&self.funding_collateral);
        if let Some(fx) = &self.cross_currency {
            factors = factors.also_discounted_by(&fx.bond_curve);
        }
        if !self.fully_funded()
            || (self.coupon_treatment == crate::TrsCouponTreatment::Reinvested
                && self.reinvestment_rate.is_none())
        {
            factors = factors.financed_on(&self.repo_key).financed_on_basket(
                if self.funding_discounting == crate::FundingDiscounting::Repo {
                    &self.repo_keys
                } else {
                    self.repo_keys
                        .get(..self.basket.constituents.len())
                        .unwrap_or(&self.repo_keys)
                },
            );
        }
        if !self.issuers.is_empty() {
            // A credit-tagged constituent's return is contingent on its
            // issuer surviving, and default settles at the market recovery.
            factors = factors.in_basket(&self.issuers);
            factors.needs_market_recovery = true;
        }
        Ok(match &self.funding_index {
            Some(index) => factors.projecting(index),
            None => factors,
        })
    }
}

impl BondTotalReturnSwap {
    // A published observation on a contractual fixing date takes
    // precedence on the valuation date. Past observations are mandatory.
    pub(crate) fn return_fx<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        day: jiff::civil::Date,
    ) -> Result<R, PricingError> {
        let Some(fx) = &self.cross_currency else {
            return Ok(R::multiplicative_identity());
        };
        if let Some(value) = view.fixings.observe_for_pair(
            &fx.index,
            self.basket.currency().code(),
            fx.funding.code(),
            day,
            view.as_of,
        )? {
            return Ok(value);
        }
        let asset = view
            .foreign
            .as_ref()
            .ok_or(PricingError::UnsupportedForProduct {
                product: "BondTotalReturnSwap",
                entry_point: "FX conversion without bond discount curve",
            })?;
        let pair = crate::marketdata::fx::CurrencyPair::new(self.basket.currency(), fx.funding);
        let today = today_rate_between(view, pair, asset, &view.disc, "BondTotalReturnSwap")?;
        let value_date = fx.settlement.as_ref().map_or(day, |lag| lag.apply(day));
        Ok(today * asset.discount(value_date)? / view.disc.discount(value_date)?)
    }

    pub(crate) fn coupon_fx_date(
        &self,
        date: jiff::civil::Date,
        pay: jiff::civil::Date,
    ) -> jiff::civil::Date {
        if self.pay_coupons_immediately || self.coupon_treatment == crate::TrsCouponTreatment::Paid
        {
            date
        } else {
            pay
        }
    }

    // The haircut is returned at termination. For a pass-through the
    // terminal underlying already includes the investment, so no refund.
    pub(crate) fn capital_flows(
        &self,
        as_of: jiff::civil::Date,
    ) -> impl Iterator<Item = (jiff::civil::Date, f64)> {
        let amount = self.upfront_amount();
        let start = self.reset_schedule[0];
        let end = self.reset_schedule[self.reset_schedule.len() - 1];
        [
            (start, -amount),
            (end, if self.fully_funded() { 0.0 } else { amount }),
        ]
        .into_iter()
        .filter(move |&(day, cash)| cash != 0.0 && (day > as_of || (day == as_of && day == start)))
    }

    // Realized cash may use a print published between the two closes.
    // Pricing and projected carry never read beyond the valuation date.
    pub(crate) fn settlement_fx<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        day: jiff::civil::Date,
        close: Option<&crate::MarketContext>,
    ) -> Result<R, PricingError> {
        if let (Some(market), Some(fx)) = (close, &self.cross_currency)
            && day >= view.as_of
            && day <= market.reference_date()
            && let Some(value) = market.fixings().view::<f64>().observe_for_pair(
                &fx.index,
                self.basket.currency().code(),
                fx.funding.code(),
                day,
                day,
            )?
        {
            return Ok(R::from(value));
        }
        self.return_fx(view, day)
    }

    // The initial strike is contractual. Later periods start at a published
    // clean price or, until the reset date passes, a projected clean price.
    pub(crate) fn reset_prices<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        repo: &ResolvedCurve<'_, R>,
        k: usize,
        i: usize,
        settlement: (jiff::civil::Date, jiff::civil::Date),
        close: Option<&crate::MarketContext>,
    ) -> Result<(R, R), PricingError> {
        // No periodic price differences on a pass-through. At termination
        // deliver the remaining bond, valued dirty on its own discount curve.
        let asset = view.foreign.as_ref().unwrap_or(&view.disc);
        let constituent = &self.basket.constituents[k];
        let end_fx = self.settlement_fx(view, self.reset_schedule[i + 1], close)?;
        if self.fully_funded() {
            let end = if i + 2 == self.reset_schedule.len() {
                bonds::forward_price_on_curves(
                    &constituent.bond,
                    settlement.1,
                    asset,
                    asset,
                    PriceBasis::Dirty,
                    bonds::CouponDiscounting::Csa,
                )?
            } else {
                R::additive_identity()
            };
            return Ok((R::additive_identity(), end * end_fx));
        }
        let reset = self.reset_schedule[i];
        let price = |day, fixing| -> Result<R, PricingError> {
            if let Some(index) = self.reset_price_indices.get(k) {
                if let Some(market) = close
                    && fixing >= view.as_of
                    && fixing <= market.reference_date()
                    && let Some(value) = market.try_fixing(index, fixing)
                {
                    return Ok(R::from(value));
                }
                if let Some(value) = view.fixings.observe(index, fixing, view.as_of)? {
                    return Ok(value);
                }
            } else if fixing < view.as_of {
                return Err(PricingError::SeasonedReset {
                    product: "BondTotalReturnSwap",
                    reset: fixing,
                });
            }
            Ok(bonds::forward_price_on_curves(
                &constituent.bond,
                day,
                asset,
                repo,
                PriceBasis::Clean,
                self.coupon_discounting,
            )?)
        };
        let start = if i == 0 {
            R::from(constituent.initial_price * self.opening_fx())
        } else {
            price(settlement.0, reset)? * self.settlement_fx(view, reset, close)?
        };
        Ok((
            start,
            price(settlement.1, self.reset_schedule[i + 1])? * end_fx,
        ))
    }

    // Shared by pricing and records. The reset assigns entitlement once,
    // while the eventual settlement can fall outside that reset window.
    pub(crate) fn coupon_payment<R: Scalar>(
        &self,
        date: jiff::civil::Date,
        reset: jiff::civil::Date,
        repo: &ResolvedCurve<'_, R>,
        as_of: jiff::civil::Date,
    ) -> Result<(jiff::civil::Date, R), PricingError> {
        let pay = self.coupon_pay_date(date, reset);
        if self.pay_coupons_immediately
            || self.coupon_treatment != crate::TrsCouponTreatment::Reinvested
            || pay <= as_of
            || pay == date
        {
            return Ok((pay, R::multiplicative_identity()));
        }
        if date > pay {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "reinvestment before coupon receipt",
                product: "BondTotalReturnSwap",
            });
        }
        let growth = if let Some(rate) = self.reinvestment_rate {
            R::from(
                1.0 + rate
                    * crate::statics::daycounts::DayCountFraction::Act360.year_fraction(date, pay),
            )
        } else if date < as_of {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "historical coupon reinvestment requires a known reinvestment rate",
                product: "BondTotalReturnSwap",
            });
        } else {
            repo.discount(date)? / repo.discount(pay)?
        };
        Ok((pay, growth))
    }

    pub(crate) fn funding_discount<'v, 'a, R: Scalar>(
        &self,
        view: &'v PricingView<'a, R>,
    ) -> Result<&'v ResolvedCurve<'a, R>, PricingError> {
        match self.funding_discounting {
            crate::FundingDiscounting::Csa => Ok(&view.disc),
            crate::FundingDiscounting::Repo if self.cross_currency.is_some() => view
                .repo_basket
                .get(self.basket.constituents.len())
                .and_then(Option::as_ref)
                .ok_or(PricingError::UnsupportedForProduct {
                    product: "BondTotalReturnSwap",
                    entry_point: "missing funding currency repo curve",
                }),
            crate::FundingDiscounting::Repo => {
                view.repo
                    .as_ref()
                    .ok_or(PricingError::UnsupportedForProduct {
                        entry_point: "funding discount without repo curve",
                        product: "BondTotalReturnSwap",
                    })
            }
        }
    }

    // Only the currently unpaid period contributes, and only up to as_of.
    pub(crate) fn funding_accrual<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<Option<(jiff::civil::Date, jiff::civil::Date, f64, R)>, PricingError> {
        let Some((i, w)) = self
            .reset_schedule
            .windows(2)
            .enumerate()
            .find(|(_, w)| w[0] < view.as_of && view.as_of < w[1])
        else {
            return Ok(None);
        };
        if self.funding_gearing != 0.0 && self.funding_index.is_none() {
            return Err(PricingError::UnfixedFunding {
                product: "BondTotalReturnSwap",
                start: w[0],
            });
        }
        let leg = self.funding_leg(view.as_of, self.funding_margin);
        let rate =
            leg.coupons()[i].rate_with(&self.funding_curve(view)?, &view.fixings, view.as_of)?;
        Ok(Some((
            w[0],
            w[1],
            self.funding_day_count.year_fraction(w[0], view.as_of),
            rate,
        )))
    }

    /// The funding leg at `margin`, compiled against the valuation date.
    ///
    /// A named index resets at each period's start and reads its print for a
    /// reset already past, or dated today once it has printed; a leg
    /// projected off the discount curve names no index, so nothing could have
    /// printed and every period projects. The zero-gearing fixed-funding
    /// shape is the same leg with the margin as its whole rate.
    pub(crate) fn funding_leg(
        &self,
        as_of: jiff::civil::Date,
        margin: f64,
    ) -> crate::cashflows::legs::Leg {
        use crate::cashflows::coupons::{AnyCoupon, Direction, IborCoupon};
        let notional = self.funded_notional();
        // A registered term index projects as every term coupon does; a
        // funding leg on anything else reads its own reset period.
        let term_index = self.funding_index.as_deref().and_then(|code| {
            match crate::statics::indices::registry::lookup(code) {
                Some(crate::statics::indices::AnyIndex::Ibor(index)) => Some(index),
                _ => None,
            }
        });
        // At zero gearing the funding is the margin alone: fixed coupons,
        // known before and after a period begins.
        if self.funding_gearing == 0.0 {
            let coupons = self
                .reset_schedule
                .windows(2)
                .map(|w| {
                    AnyCoupon::Fixed(crate::cashflows::coupons::FixedRateCoupon {
                        accrual_start: w[0],
                        accrual_end: w[1],
                        payment_date: w[1],
                        notional,
                        fixed_rate: margin,
                        day_count: self.funding_day_count,
                        accrual: self.funding_day_count.year_fraction(w[0], w[1]),
                        payment_ordinal: crate::dates::ordinal(w[1]),
                        currency: self.funding_currency(),
                    })
                })
                .collect();
            return crate::cashflows::legs::Leg::new(coupons, Direction::Receive);
        }
        let coupons = self
            .reset_schedule
            .windows(2)
            .map(|w| {
                let fixing_date = match &self.funding_index {
                    Some(_) if w[0] <= as_of => Some(w[0]),
                    _ => None,
                };
                AnyCoupon::Ibor(IborCoupon {
                    accrual_start: w[0],
                    accrual_end: w[1],
                    payment_date: w[1],
                    notional,
                    gearing: self.funding_gearing,
                    spread: margin,
                    index: self.funding_index.clone().unwrap_or_default(),
                    fixing_date,
                    accrual_start_ordinal: crate::dates::ordinal(w[0]),
                    accrual_end_ordinal: crate::dates::ordinal(w[1]),
                    day_count: self.funding_day_count,
                    accrual: self.funding_day_count.year_fraction(w[0], w[1]),
                    payment_ordinal: crate::dates::ordinal(w[1]),
                    currency: self.funding_currency(),
                    fixing_window: term_index.as_ref().and_then(|index| {
                        crate::cashflows::legs::term_fixing_window(index, w[0], w[1])
                    }),
                    interpolation: None,
                    payoff: None,
                })
            })
            .collect();
        crate::cashflows::legs::Leg::new(coupons, Direction::Receive)
    }

    /// The return leg: per reset period the price return on forward clean
    /// prices carried on the repo curve (the first period anchored on the
    /// contractual initial price), paid at the period end, plus the bond's
    /// cashflows falling in the window — at their own dates or the period
    /// end — all discounted on the funding curve, matured flows excluded.
    ///
    /// Each constituent is carried on its own curve where the market holds
    /// the one it names, and on the package repo curve otherwise — the
    /// cascade the repo basket resolves optionally for, one tier deep. The
    /// package curve itself is required.
    ///
    /// # Errors
    /// [`PricingError::UnsupportedForProduct`] if the view carries no repo
    /// curve; otherwise whatever the curves report.
    pub fn return_leg_npv<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let package_repo = view.repo.as_ref().unwrap_or(&view.disc);
        let disc = &view.disc;
        let as_of = disc.reference_date();
        let mut pv = R::additive_identity();
        for (date, amount) in self.capital_flows(as_of) {
            pv = pv + disc.discount(date)? * amount;
        }
        // Replicated: each constituent's return and flows at its weight, on
        // the one reset schedule and its own carry curve. A basket of one is
        // the single-bond swap, term for term.
        //
        // A credit-tagged constituent contributes its return only while its
        // issuer survives, and a default inside a period terminates that
        // constituent's leg with the depreciation to the market recovery
        // settled at the default date — the standard credit event on a total
        // return swap. Its survival curve is the next in the resolved credit
        // basket, which the swap declared in the same order.
        let mut credit_at = view.basket.iter();
        for (i, constituent) in self.basket.constituents.iter().enumerate() {
            let bond = &constituent.bond;
            let repo = view
                .repo_basket
                .get(i)
                .and_then(Option::as_ref)
                .unwrap_or(package_repo);
            let credit = match constituent.issuer {
                Some(_) => {
                    let credit = credit_at
                        .next()
                        .ok_or(PricingError::UnsupportedForProduct {
                            entry_point: "npv without a resolved credit basket",
                            product: "BondTotalReturnSwap",
                        })?;
                    let recovery =
                        credit
                            .recovery()
                            .ok_or(PricingError::UnsupportedForProduct {
                                entry_point: "npv without a market recovery",
                                product: "BondTotalReturnSwap",
                            })?;
                    Some((credit, recovery))
                }
                None => None,
            };
            let n100 = self.notional * constituent.weight / 100.0;
            let flows = bond.accrued_coupons_and_principal_per_100(self.reset_schedule[0]);
            for (period_index, w) in self.reset_schedule.windows(2).enumerate() {
                let (t0, t1) = (w[0], w[1]);
                // The bond is priced where it settles from each reset — the
                // reset date plus the bond's settlement days — and
                // its coupons counted over the same window.
                let (s0, s1) = (bond.settlement_date(t0), bond.settlement_date(t1));
                if t1 > as_of {
                    let (p_start, p_end) =
                        self.reset_prices(view, repo, i, period_index, (s0, s1), None)?;
                    let mut period = (p_end - p_start) * n100 * disc.discount(t1)?;
                    if let Some((credit, recovery)) = credit {
                        period = period * credit.survival_probability(t1)?;
                        // Default settlement: the recovery price less the
                        // period's start price, paid when the default falls,
                        // integrated over quarter-long intervals as the
                        // risky bond's recovery leg is.
                        let mut prev = t0.max(as_of);
                        let mut s_prev = credit.survival_probability(prev)?;
                        while prev < t1 {
                            let next =
                                (prev + jiff::Span::new().days(bonds::RECOVERY_GRID_DAYS)).min(t1);
                            let mid = prev + jiff::Span::new().days((next - prev).get_days() / 2);
                            let s_next = credit.survival_probability(next)?;
                            let settled =
                                (-p_start + self.return_fx(view, mid)? * recovery * 100.0) * n100;
                            period = period + settled * disc.discount(mid)? * (s_prev - s_next);
                            prev = next;
                            s_prev = s_next;
                        }
                    }
                    pv = pv + period;
                }
                for &(_, date, coupon, principal) in &flows {
                    if date <= s0 || date > s1 {
                        continue;
                    }
                    let mut flow = R::additive_identity();
                    let principal_date = if self.fully_funded() { date } else { t1 };
                    if principal != 0.0 && principal_date > as_of {
                        flow = disc.discount(principal_date)?
                            * self.return_fx(view, principal_date)?
                            * principal;
                    }
                    if coupon != 0.0 {
                        let (pay, growth) = self.coupon_payment(date, t1, repo, as_of)?;
                        if pay > as_of {
                            flow = flow
                                + disc.discount(pay)?
                                    * self.return_fx(view, self.coupon_fx_date(date, pay))?
                                    * growth
                                    * coupon;
                        }
                    }
                    if let Some((credit, _)) = credit
                        && date > as_of
                    {
                        flow = flow * credit.survival_probability(date)?;
                    }
                    pv = pv + flow * n100;
                }
            }
        }
        Ok(pv)
    }

    /// The curve the funding leg projects off: the one its funding index
    /// names, or the view's first projection where the leg is a fixed one and
    /// names none.
    pub(crate) fn funding_curve<'v, R: Scalar>(
        &self,
        view: &'v PricingView<'_, R>,
    ) -> Result<OneCurve<'v, R>, PricingError> {
        match &self.funding_index {
            Some(index) => view.curve_for(index),
            None => Ok(OneCurve(view.projection())),
        }
    }

    /// The funding leg at its struck margin.
    ///
    /// # Errors
    /// Whatever the curves and fixings report.
    pub fn funding_leg_npv<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.fully_funded() {
            return Ok(R::additive_identity());
        }
        let as_of = view.as_of;
        if self.funding_valuation == crate::FundingValuation::Accrual {
            return Ok(self
                .funding_accrual(view)?
                .map_or(R::additive_identity(), |(_, _, tau, rate)| {
                    rate * (tau * self.funded_notional())
                }));
        }
        // A floating period under way with no index has no fixing to read:
        // its rate is a fact the market cannot hold.
        if self.funding_index.is_none()
            && self.funding_gearing != 0.0
            && let Some(start) = self
                .reset_schedule
                .windows(2)
                .find(|w| w[0] < as_of && as_of < w[1])
                .map(|w| w[0])
        {
            return Err(PricingError::UnfixedFunding {
                product: "BondTotalReturnSwap",
                start,
            });
        }
        Ok(self.funding_leg(as_of, self.funding_margin).npv(
            self.funding_discount(view)?,
            &self.funding_curve(view)?,
            &view.fixings,
        )?)
    }
}

impl<R: Scalar> Priceable<R> for BondTotalReturnSwap {
    /// `sign · (return − funding)`.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let r = self.return_leg_npv(view)?;
        let f = self.funding_leg_npv(view)?;
        Ok((r - f) * self.sign())
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "BondTotalReturnSwap",
        })
    }

    /// The fair margin: the swap's par measure is its funding margin.
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        fair_margin_with(self, view)
    }
}

/// The funding margin that zeroes a total return swap, closed-form.
///
/// The margin sits on one leg and moves no cashflow's date, so the package is
/// exactly affine in it: `funding(m) = funding(0) + m·A` with `A` the funding
/// leg's annuity, and the fair margin is `(return − funding(0)) / A` — a
/// division, not a solve.
///
/// # Errors
/// [`PricingError::DegenerateAnnuity`] for a matured swap; otherwise whatever
/// pricing the legs reports.
pub fn fair_margin_with<R: Scalar>(
    swap: &BondTotalReturnSwap,
    view: &PricingView<'_, R>,
) -> Result<R, PricingError> {
    let as_of = view.as_of;
    if swap.fully_funded() {
        return Err(PricingError::UnsupportedForProduct {
            entry_point: "fair_margin",
            product: "fully_funded bond TRS",
        });
    }
    let unmargined = swap.funding_leg(as_of, 0.0);
    let r = swap.return_leg_npv(view)?;
    let discount = swap.funding_discount(view)?;
    let f0 = unmargined.npv(discount, &swap.funding_curve(view)?, &view.fixings)?;
    let annuity = unmargined.bpv(discount)? / ONE_BP;
    require_annuity(&annuity, "fair_margin", "BondTotalReturnSwap")?;
    Ok((r - f0) / annuity)
}

// --- Fee ------------------------------------------------------------------------

impl PricingRiskFactors for crate::instruments::fee::Fee {
    /// The collateral's discount curve alone.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(RiskFactors::discounted_by(&self.collateral))
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::fee::Fee {
    /// `amount · P(payment)`; nothing once the payment date has passed.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        if self.payment_date <= view.as_of {
            return Ok(R::additive_identity());
        }
        Ok(view.disc.discount(self.payment_date)? * self.amount)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "Fee",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "Fee",
        })
    }
}
