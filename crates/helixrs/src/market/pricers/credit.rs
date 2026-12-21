//! Credit swaps, options, structured credit and correlation products.

use super::common::require_annuity;
use super::fx::today_rate_between;
use crate::core::scalar::Scalar;
use crate::core::sides::TradeSide;
use crate::curves::discount::YieldCurve;
use crate::curves::survival::SurvivalProbability;
use crate::instruments::credit::{
    AccrualBias, CdoTranche, CdsDiagnostics, ConfiguredCds, CreditDefaultSwap, CreditLinkedNote,
    ForwardsInCouponPeriod, IndexCreditDefaultSwap, IsdaCdsConfig, NthToDefaultSwap, NumericalFix,
    SettlementDateFlows,
};
use crate::market::context::{
    Priceable, PricingError, PricingRiskFactors, PricingView, ResolvedCredit, ResolvedCurve,
    RiskFactors,
};
use crate::qad::FirstOrderForward;
use crate::statics::credit_identity::{CreditIndexId, ReferenceEntity};

// --- CreditDefaultSwap -------------------------------------------------------

/// Fixed inputs for one CDS calibration instrument during one survival solve. A new solve,
/// including a refit, always starts with empty caches. Only the discount
/// curve is passive in the Newton pass; never cache survival or tape values.
pub(crate) struct CdsSolveCache<R> {
    grid: CdsGrid,
    discounts: Vec<(i32, R)>,
    settlement: Option<R>,
}

struct CdsGrid {
    protection: Vec<jiff::civil::Date>,
    accrual: Vec<i32>,
}

/// The protection integral over one interval on which the forward rate and
/// the hazard are flat, per unit of loss: `df_a`, `df_b` discount to its
/// ends and `ls_a`, `ls_b` are the log survival there.
///
/// The closed form divides by the interval's combined rate `x`. `mode`
/// chooses what is done where `x` is small, following the `NumericalFix`
/// option of QuantLib's `IsdaCdsEngine`, from which the series, its `1e-4`
/// switch and the `1e-50` nudge of the unfixed form are taken (see
/// `THIRD_PARTY_LICENSES.txt`).
pub(crate) fn comparison_protection<R: Scalar>(
    df_a: R,
    df_b: R,
    ls_a: R,
    ls_b: R,
    mode: NumericalFix,
) -> R {
    let hazard = ls_a - ls_b;
    let x = df_a.ln() - df_b.ln() + hazard;
    if mode == NumericalFix::Taylor && x.value() < 1e-4 {
        let x2 = x * x;
        df_a * ls_a.exponential()
            * hazard
            * (-x * 0.5 + x2 * (1.0 / 6.0) - x2 * x * (1.0 / 24.0) + x2 * x2 * (1.0 / 120.0) + 1.0)
    } else {
        hazard / denominator(x, mode) * (df_a * ls_a.exponential() - df_b * ls_b.exponential())
    }
}
fn denominator<R: Scalar>(x: R, mode: NumericalFix) -> R {
    if mode == NumericalFix::None {
        x + 1e-50
    } else {
        x
    }
}

impl PricingRiskFactors for CreditDefaultSwap {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut rf = RiskFactors::discounted_by(&self.collateral).referencing(&self.credit);
        rf.needs_market_recovery = self.needs_market_recovery();
        Ok(rf)
    }
}

impl CreditDefaultSwap {
    /// Both legs under the **ISDA CDS Standard Model** (JPMCDS), on piecewise
    /// flat forward and hazard curves, which is what a standard contract's
    /// upfront is quoted on. Where an interval's combined rate is near zero,
    /// its integral is taken by series rather than by the closed form, so the
    /// value stays smooth in the hazard.
    ///
    /// **The premium leg** pays each coupon's accrual, discounted from its
    /// payment date and weighted by survival to the day **before** it —
    /// protection is observed from the start of each day, so a coupon is paid
    /// if the entity survived to the end of the previous one. A coupon counts
    /// when it pays after the effective protection start. The final period
    /// accrues inclusive of its end date; that is a term of the contract, so
    /// it lives on the coupon, not here.
    ///
    /// **Accrual on default** (`Proportional`, the standard) is the model's
    /// per-coupon integral of `(t − t_start)·h·P·Q` from the later of the
    /// accrual start and the protection start, less a day, to the payment
    /// date less a day, over every curve node inside, with `t_start` the
    /// accrual start less a day and less the half-day bias `1/730`, scaled by
    /// `365/360` for an ACT/360 coupon on ACT/365F time.
    ///
    /// **The protection leg** is `(1 − R)·N·∫ P·dQ`, integrated from the day
    /// protection is observed from — the trade date for a contract valued on
    /// it — over the union of both curves' nodes and the premium dates, each
    /// interval closed-form on a flat forward and a flat hazard (splitting a
    /// flat interval changes nothing: the closed form telescopes).
    ///
    /// **The accrual rebate and the upfront** settle on the cash-settlement
    /// date and are discounted from it; once that date has passed they are
    /// no longer owed. The rebate comes out of the annuity as well as the
    /// value, so a contract struck at its own `par_rate` is worthless:
    /// `par = protection / (premium + accrual − rebate)`, the model's
    /// `−protection·s / (couponLeg + rebate)`.
    pub(crate) fn legs<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<CdsLegs<R>, PricingError> {
        self.configured_legs(view, IsdaCdsConfig::default())
    }
    #[inline]
    pub(crate) fn configured_legs<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        config: IsdaCdsConfig,
    ) -> Result<CdsLegs<R>, PricingError> {
        // Select the native specialization once. The unconfigured valuation
        // then folds away the convention branches in both integration loops.
        if config == IsdaCdsConfig::default() {
            self.integrate::<R, true, false>(
                view.as_of,
                &view.disc,
                view.credit.as_ref(),
                config,
                &mut None,
            )
        } else {
            self.integrate::<R, false, false>(
                view.as_of,
                &view.disc,
                view.credit.as_ref(),
                config,
                &mut None,
            )
        }
    }

    #[allow(clippy::too_many_lines)]
    fn integrate<R: Scalar, const NATIVE: bool, const CACHE: bool>(
        &self,
        as_of: jiff::civil::Date,
        disc: &ResolvedCurve<'_, R>,
        credit: Option<&ResolvedCredit<'_, R>>,
        config: IsdaCdsConfig,
        cache: &mut Option<CdsSolveCache<R>>,
    ) -> Result<CdsLegs<R>, PricingError> {
        use crate::curves::survival::SurvivalProbability;
        use crate::instruments::credit::{
            AccrualOnDefault, accrual_halfway_kernel, protection_kernel,
        };
        let config = if NATIVE {
            IsdaCdsConfig::default()
        } else {
            config
        };
        let excluded = |date, cutoff| {
            if NATIVE {
                return date <= cutoff;
            }
            date < cutoff
                || (date == cutoff && config.settlement_date_flows == SettlementDateFlows::Exclude)
        };
        // Each missing input named, as the risky bond's are: a bare "npv"
        // read as "unsupported" where only a recovery was missing.
        let missing = |entry_point| PricingError::UnsupportedForProduct {
            entry_point,
            product: "CreditDefaultSwap",
        };
        let credit = credit.ok_or_else(|| missing("npv without a resolved credit curve"))?;
        let recovery = match self.fixed_recovery {
            Some(r) => R::from(r),
            None => credit
                .recovery()
                .ok_or_else(|| missing("npv without a market recovery"))?,
        };
        let day = jiff::Span::new().days(1);
        let observed_from = self.protection_observed_from(as_of);
        let effective = observed_from + day;
        let act365 = crate::statics::daycounts::DayCountFraction::Act365Fixed;
        let reference = disc.reference_date();
        // The same ACT/365F time from a day ordinal: actual days over 365.
        let reference_ordinal = crate::dates::ordinal(reference);
        let time_at = |ordinal: i32| f64::from(ordinal - reference_ordinal) / 365.0;

        let make_grid = || {
            let pillars = credit.storage().pillar_dates();
            let disc_nodes = disc.storage().node_dates();
            let mut nodes = Vec::with_capacity(pillars.len() + disc_nodes.len());
            nodes.extend_from_slice(pillars);
            nodes.extend(disc_nodes);
            nodes.sort_unstable();
            nodes.dedup();
            let protection = self.integration_grid(as_of, &nodes);
            let accrual = if self.accrual_on_default == AccrualOnDefault::Proportional
                && config.forwards_in_coupon_period == ForwardsInCouponPeriod::Piecewise
            {
                nodes.into_iter().map(crate::dates::ordinal).collect()
            } else {
                Vec::new()
            };
            CdsGrid {
                protection,
                accrual,
            }
        };
        let inputs = cache.get_or_insert_with(|| CdsSolveCache {
            grid: make_grid(),
            discounts: Vec::with_capacity(if CACHE {
                self.premium.coupons().len() * 2 + 2
            } else {
                0
            }),
            settlement: None,
        });
        let mut cursor = 0;
        // The discount reads follow the same schedule on every Newton step.
        // Match ordinals as well so a changed traversal cannot reuse a wrong day.
        let mut discount = |day: i32| -> Result<R, PricingError> {
            if !CACHE {
                return Ok(disc.discount_at_ordinal(day)?);
            }
            let index = cursor;
            cursor += 1;
            if let Some(&(key, df)) = inputs.discounts.get(index) {
                if key == day {
                    return Ok(df);
                }
                inputs.discounts.truncate(index);
            }
            let df = disc.discount_at_ordinal(day)?;
            inputs.discounts.push((day, df));
            Ok(df)
        };

        // The premium leg: accruals discounted at payment and survival-weighted
        // to the day before it, as the ISDA standard model reads it — the last
        // coupon too, so a maturity on a
        // weekend, paid the Monday after, observes a day of hazard past it.
        //
        // A folding mode sums the annuity as it walks — `weighted_dot`'s own
        // fold, from zero, `df·accrual·survival` per coupon in order — and
        // collects nothing; a recording mode collects the three columns its
        // one statement reads.
        let coupons = self.premium.coupons();
        let mut coupon_rate = 0.0;
        let mut last_coupon = None;
        let columns = if R::DOT_FOLDS { 0 } else { coupons.len() };
        let (mut accruals, mut p_dfs, mut p_survivals) = (
            Vec::with_capacity(columns),
            Vec::with_capacity(columns),
            Vec::with_capacity(columns),
        );
        let mut folded = R::additive_identity();
        for (index, c) in coupons.iter().enumerate() {
            if excluded(c.payment_date(), effective) || c.notional() * c.year_fraction() == 0.0 {
                continue;
            }
            last_coupon = Some(index);
            coupon_rate = c.contract_rate().ok_or_else(|| missing("npv"))?;
            let accrual = c.notional() * c.year_fraction();
            let df = discount(c.payment_ordinal())?;
            let survival = credit.survival_probability_at_ordinal(c.payment_ordinal() - 1)?;
            if R::DOT_FOLDS {
                folded = folded + df * accrual * survival;
            } else {
                accruals.push(accrual);
                p_dfs.push(df);
                p_survivals.push(survival);
            }
        }
        let annuity_unit = if R::DOT_FOLDS {
            folded
        } else if accruals.is_empty() {
            R::additive_identity()
        } else {
            R::weighted_inner_product(&accruals, &p_dfs, &p_survivals)
        };
        let premium = annuity_unit * coupon_rate;

        // The protection integral, with the halfway accrual collected on the
        // same intervals when that convention is asked for.
        let grid = &inputs.grid.protection;
        // The loss weights are passive, at the recovery's value, so the
        // value is the one the stored recovery gives bit for bit; the
        // zero-valued shift reattaches the recovery's adjoint,
        // `∂/∂R = −N·Σ terms`, as the bond option reattaches its yield. A
        // folding mode takes both weighted sums' folds as the terms come.
        let at = recovery.value();
        let (loss_weight, unit_weight) = (self.notional * (1.0 - at), self.notional);
        let (mut loss_sum, mut unit_sum, mut any_term) =
            (R::additive_identity(), R::additive_identity(), false);
        let (mut p_terms, mut a_terms) = (
            Vec::with_capacity(if R::DOT_FOLDS { 0 } else { grid.len() }),
            Vec::with_capacity(if self.accrual_on_default == AccrualOnDefault::Halfway {
                grid.len()
            } else {
                0
            }),
        );
        let mut carry: Option<(jiff::civil::Date, R, R)> = None;
        // Each interval read by day ordinal — the curves' integer read, the
        // same factor as the date's — and its ACT/365F length from the same
        // two ordinals: actual days over 365, as the day count takes it.
        for w in grid.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (oa, ob) = (crate::dates::ordinal(a), crate::dates::ordinal(b));
            let delta = f64::from(ob - oa) / 365.0;
            if delta <= 0.0 {
                carry = None;
                continue;
            }
            let (df_a, ls_a) = match carry.take() {
                Some((date, df, ls)) if date == a => (df, ls),
                _ => (discount(oa)?, credit.log_survival_at_ordinal(oa)?),
            };
            let df_b = discount(ob)?;
            let ls_b = credit.log_survival_at_ordinal(ob)?;
            carry = Some((b, df_b, ls_b));
            let h = (ls_a - ls_b) / delta;
            let r = (df_a.ln() - df_b.ln()) / delta;
            let s_a = ls_a.exponential();
            let term = if config.numerical_fix == NumericalFix::Automatic {
                protection_kernel(h, df_a, s_a, r, delta)
            } else {
                comparison_protection(df_a, df_b, ls_a, ls_b, config.numerical_fix)
            };
            if R::DOT_FOLDS {
                loss_sum = loss_sum + term * loss_weight;
                unit_sum = unit_sum + term * unit_weight;
                any_term = true;
            } else {
                p_terms.push(term);
            }
            if self.accrual_on_default == AccrualOnDefault::Halfway {
                let alpha = self.enclosing_accrual(a, b);
                a_terms.push(accrual_halfway_kernel(alpha, h, df_a, s_a, r, delta));
            }
        }
        let protection = if R::DOT_FOLDS {
            if any_term {
                loss_sum - (recovery - at) * unit_sum
            } else {
                R::additive_identity()
            }
        } else if p_terms.is_empty() {
            R::additive_identity()
        } else {
            let weights = vec![loss_weight; p_terms.len()];
            let shift = recovery - at;
            R::weighted_accumulate(&weights, &p_terms)
                - shift * R::weighted_accumulate(&vec![unit_weight; p_terms.len()], &p_terms)
        };

        // Accrual on default observes the day before each boundary. Work in
        // curve ordinals throughout, including the strict interior pillar test.
        let mut accrual_unit = R::additive_identity();
        if self.accrual_on_default == AccrualOnDefault::Proportional {
            let pillars = &inputs.grid.accrual;
            let first = crate::dates::ordinal(observed_from);
            let mut last: Option<(i32, f64, R, R)> = None;
            for c in coupons {
                let (Some(accrual_start), Some(accrual_end)) = (c.accrual_start(), c.accrual_end())
                else {
                    continue;
                };
                if accrual_end <= effective || c.notional() * c.year_fraction() == 0.0 {
                    continue;
                }
                let origin = crate::dates::ordinal(accrual_start) - 1;
                let start = origin.max(first);
                let end = c.payment_ordinal() - 1;
                if end <= start {
                    continue;
                }
                let t_start = time_at(origin)
                    - match config.accrual_bias {
                        AccrualBias::HalfDay => 1.0 / 730.0,
                        AccrualBias::None => 0.0,
                    };
                let inside =
                    pillars.partition_point(|d| *d <= start)..pillars.partition_point(|d| *d < end);
                // Every point read by day ordinal, as the protection
                // integral's are: the same time and factors as the date's.
                let (mut t0, mut p0, mut q0) = match last {
                    Some((date, t, p, q)) if date == start => (t, p, q),
                    _ => {
                        let o = start;
                        (
                            time_at(o),
                            discount(o)?,
                            credit.log_survival_at_ordinal(o)?.exponential(),
                        )
                    }
                };
                let mut this_coupon = R::additive_identity();
                for o in pillars[inside].iter().copied().chain(std::iter::once(end)) {
                    let (t1, p1, q1) = (
                        time_at(o),
                        discount(o)?,
                        credit.log_survival_at_ordinal(o)?.exponential(),
                    );
                    let f_hat = p0.ln() - p1.ln();
                    let h_hat = q0.ln() - q1.ln();
                    let x = f_hat + h_hat;
                    let (lead, span) = (t0 - t_start, t1 - t0);
                    this_coupon = this_coupon
                        + if config.numerical_fix != NumericalFix::None && x.value() < 1e-4 {
                            let x2 = x * x;
                            h_hat
                                * p0
                                * q0
                                * ((-x * 0.5 + x2 * (1.0 / 6.0) - x2 * x * (1.0 / 24.0) + 1.0)
                                    * lead
                                    + (-x * (1.0 / 3.0) + x2 * (1.0 / 8.0) - x2 * x * (1.0 / 30.0)
                                        + 0.5)
                                        * span)
                        } else {
                            let x = denominator(x, config.numerical_fix);
                            let pq0 = p0 * q0;
                            let pq1 = p1 * q1;
                            h_hat / x * (((pq0 - pq1) / x - pq1) * span + (pq0 - pq1) * lead)
                        };
                    (t0, p0, q0) = (t1, p1, q1);
                }
                last = Some((end, t0, p0, q0));
                // The integral runs in ACT/365F time; the premium accrues on
                // the coupon's own day count, so convert by the ratio of the
                // two over the period — 365/360 for the standard ACT/360
                // coupon (the model's constant, kept exact), 1 on ACT/365F.
                let per_year = match c.day_count() {
                    Some(crate::statics::daycounts::DayCountFraction::Act360) | None => {
                        365.0 / 360.0
                    }
                    Some(dc) => {
                        dc.year_fraction(accrual_start, accrual_end)
                            / act365.year_fraction(accrual_start, accrual_end)
                    }
                };
                accrual_unit = accrual_unit + this_coupon * (c.notional() * per_year);
            }
        } else if !a_terms.is_empty() {
            let weights = vec![self.notional; a_terms.len()];
            accrual_unit = R::weighted_accumulate(&weights, &a_terms);
        }

        // Settlement: the upfront and the rebate are paid on the cash-settlement
        // date, discounted from it, and are no longer owed once it has passed.
        let settlement_df = match self.cash_settlement {
            None => R::multiplicative_identity(),
            Some(date) if excluded(date, as_of) => R::additive_identity(),
            Some(date) if CACHE => {
                if let Some(df) = inputs.settlement {
                    df
                } else {
                    let df = disc.discount(date)?;
                    inputs.settlement = Some(df);
                    df
                }
            }
            Some(date) => disc.discount(date)?,
        };
        let rebate_unit = settlement_df * self.accrued_to_effective();
        if ![
            protection,
            premium,
            accrual_unit,
            annuity_unit,
            rebate_unit,
            settlement_df,
        ]
        .iter()
        .all(|v| v.value().is_finite())
        {
            return Err(PricingError::MalformedTerms {
                product: "CreditDefaultSwap",
                detail: "non-finite CDS calculation".into(),
            });
        }
        Ok(CdsLegs {
            units: (annuity_unit, accrual_unit, rebate_unit),
            last_coupon,
            annuity: annuity_unit + accrual_unit - rebate_unit,
            premium,
            accrual: accrual_unit * coupon_rate,
            rebate: rebate_unit * coupon_rate,
            settlement_df,
            protection,
        })
    }
}

/// A CDS's leg values from one pass: the premium leg's annuity and value,
/// the protection leg's value, and the settlement flows.
pub(crate) struct CdsLegs<R> {
    units: (R, R, R),
    last_coupon: Option<usize>,
    /// The risky annuity at unit coupon: the premium accruals discounted and
    /// survival-weighted, plus accrual on default at unit coupon, less the
    /// accrued rebated at settlement.
    pub(crate) annuity: R,
    pub(crate) premium: R,
    pub(crate) accrual: R,
    /// The accrued the first coupon charges for but protection did not cover,
    /// returned to the buyer at cash settlement and discounted from it.
    pub(crate) rebate: R,
    /// The discount factor to the cash-settlement date the upfront and rebate
    /// pay on: one when the contract names none, zero once it has passed.
    pub(crate) settlement_df: R,
    pub(crate) protection: R,
}

impl CreditDefaultSwap {
    /// Each part of the contract's value, signed as it enters that value, and
    /// the risky annuity behind its quote.
    ///
    /// The one reading that cannot be assembled from outside: the premium leg
    /// is survival-weighted inside the walk, and the protection leg is an
    /// integral over a grid rather than a schedule of payments, so neither is
    /// reachable from the contract's cashflow leg.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn diagnostics<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<CdsDiagnostics, PricingError> {
        self.diagnostics_with(view, IsdaCdsConfig::default())
    }
    pub(crate) fn diagnostics_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        config: IsdaCdsConfig,
    ) -> Result<CdsDiagnostics, PricingError> {
        let legs = self.configured_legs(view, config)?;
        let sign = self.premium.direction().sign();
        Ok(CdsDiagnostics {
            cds_config: config,
            premium: (legs.premium * sign).value(),
            accrual: (legs.accrual * sign).value(),
            // The rebate offsets the premium, so it enters against it.
            rebate: (legs.rebate * -sign).value(),
            upfront: (legs.settlement_df * (self.upfront * self.notional * sign)).value(),
            protection: (legs.protection * -sign).value(),
            annuity: legs.annuity.value(),
        })
    }
}

impl CreditDefaultSwap {
    fn value_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        config: IsdaCdsConfig,
    ) -> Result<R, PricingError> {
        let legs = self.configured_legs(view, config)?;
        self.value_from_legs(&legs)
    }

    pub(crate) fn solve_value(
        &self,
        disc: &ResolvedCurve<'_, FirstOrderForward<f64>>,
        credit: &ResolvedCredit<'_, FirstOrderForward<f64>>,
        config: IsdaCdsConfig,
        cache: &mut Option<CdsSolveCache<FirstOrderForward<f64>>>,
    ) -> Result<(FirstOrderForward<f64>, FirstOrderForward<f64>), PricingError> {
        let legs = self.integrate::<_, false, true>(
            disc.reference_date(),
            disc,
            Some(credit),
            config,
            cache,
        )?;
        Ok((self.value_from_legs(&legs)?, legs.settlement_df))
    }

    fn value_from_legs<R: Scalar>(&self, legs: &CdsLegs<R>) -> Result<R, PricingError> {
        // One side pays premium (and accrual on default, and the upfront),
        // receives the settlement rebate, and receives protection. The premium
        // leg's own direction says which side that is, so the protection side
        // is its negation.
        let premium_sign = self.premium.direction().sign();
        let outflow = legs.premium + legs.accrual - legs.rebate
            + legs.settlement_df * (self.upfront * self.notional);
        let value = outflow * premium_sign + legs.protection * (-premium_sign);
        if !value.value().is_finite() {
            return Err(PricingError::MalformedTerms {
                product: "CreditDefaultSwap",
                detail: "non-finite CDS value".into(),
            });
        }
        Ok(value)
    }

    fn rate_with<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        config: IsdaCdsConfig,
    ) -> Result<R, PricingError> {
        let legs = self.configured_legs(view, config)?;
        require_annuity(&legs.annuity, "par_rate", "CreditDefaultSwap")?;
        Ok(legs.protection / legs.annuity)
    }
}
impl PricingRiskFactors for ConfiguredCds {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.trade.risk_factors()
    }
}
impl<R: Scalar> Priceable<R> for ConfiguredCds {
    fn npv(&self, v: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.trade.value_with(v, self.config)
    }
    fn par_rate(&self, v: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.trade.rate_with(v, self.config)
    }
    fn par_spread(&self, v: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.par_rate(v)
    }
}
// Cached only within one market view and one recording. A bounded scan avoids
// building a hash of every payment schedule on heterogeneous books.
pub(crate) struct CdsBatch<'a, R> {
    entries: Vec<(&'a CreditDefaultSwap, CdsLegs<R>)>,
}

impl<'a, R: Scalar> CdsBatch<'a, R> {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub(crate) fn price(
        &mut self,
        cds: &'a CreditDefaultSwap,
        view: &PricingView<'_, R>,
    ) -> Result<R, PricingError> {
        for (other, legs) in &self.entries {
            if same_integration(cds, other) {
                let rate = legs
                    .last_coupon
                    .and_then(|i| cds.premium.coupons()[i].contract_rate())
                    .unwrap_or(0.);
                let (regular, default, rebate) = legs.units;
                let updated = CdsLegs {
                    premium: regular * rate,
                    accrual: default * rate,
                    rebate: rebate * rate,
                    ..*legs
                };
                return cds.value_from_legs(&updated);
            }
        }
        let legs = cds.legs(view)?;
        let value = cds.value_from_legs(&legs)?;
        if self.entries.len() < 32 {
            self.entries.push((cds, legs));
        }
        Ok(value)
    }
}

fn same_integration(a: &CreditDefaultSwap, b: &CreditDefaultSwap) -> bool {
    use crate::cashflows::coupons::AnyCoupon;
    let x = a.premium.coupons();
    let y = b.premium.coupons();
    x.len() == y.len()
        && a.notional == b.notional
        && a.effective == b.effective
        && a.fixed_recovery == b.fixed_recovery
        && a.cash_settlement == b.cash_settlement
        && a.accrual_on_default == b.accrual_on_default
        && a.currency == b.currency
        && a.credit == b.credit
        && a.collateral == b.collateral
        && a.protection_grid == b.protection_grid
        && x.iter().zip(y).all(|(l, r)| match (l, r) {
            (AnyCoupon::Fixed(l), AnyCoupon::Fixed(r)) => {
                let mut terms = r.clone();
                terms.fixed_rate = l.fixed_rate;
                *l == terms
            }
            _ => false,
        })
}

impl<R: Scalar> Priceable<R> for CreditDefaultSwap {
    fn npv(&self, v: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.value_with(v, IsdaCdsConfig::default())
    }
    fn par_rate(&self, v: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.rate_with(v, IsdaCdsConfig::default())
    }
    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        <Self as Priceable<R>>::par_rate(self, view)
    }
}

// --- IndexCreditDefaultSwap --------------------------------------------------

impl PricingRiskFactors for IndexCreditDefaultSwap {
    /// The underlying contract's factors: the index id is its entity.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.cds.risk_factors()
    }
}

impl<R: Scalar> Priceable<R> for IndexCreditDefaultSwap {
    /// The single-name value on the index curve, scaled by the factor.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(self.cds.npv(view)? * self.index_factor)
    }

    /// The fair spread — factor-invariant, the factor scaling both legs.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.cds.par_rate(view)
    }

    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        self.cds.par_spread(view)
    }
}

/// An index CDS measured against its constituents: the replicating
/// single-name portfolio's value, and its duration-weighted spread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IndexIntrinsic {
    /// `Σ wᵢ·Vᵢ`: each constituent's single-name contract on the index's
    /// terms, valued on its own curve, weighted by its share of the original
    /// index notional.
    pub value: f64,
    /// `Σ wᵢ·RPV01ᵢ·Sᵢ / Σ wᵢ·RPV01ᵢ`: the constituents' par spreads weighted
    /// by their risky annuities — the spread the index would trade at with no
    /// basis. The index's own par spread less this is the index basis.
    pub spread: f64,
}

/// The intrinsic value and spread of `index` from its constituents.
///
/// `constituents` are `(entity, weight)` pairs, the weight each name's share
/// of the **original** index notional (1/125 for CDX IG); a defaulted name is
/// simply left out, so the surviving weights sum to the index factor. Each
/// name's contract is the index's own — coupon, schedule, maturity, accrual
/// on default, upfront — re-referenced to the entity and valued on its survival
/// curve and market recovery. On a pool whose names all carry the index curve
/// the intrinsic value is the index's value and the intrinsic spread its par
/// spread.
///
/// # Errors
/// [`PricingError::Curve`] for an empty list or a weight that is not finite
/// and positive; the resolution's error — naming the entity — for a name the
/// market holds no curve for; a pricer's error otherwise.
pub fn index_intrinsic(
    index: &IndexCreditDefaultSwap,
    constituents: &[(ReferenceEntity, f64)],
    market: &crate::market::store::MarketContext,
) -> Result<IndexIntrinsic, PricingError> {
    if constituents.is_empty() {
        return Err(PricingError::Curve(
            crate::curves::discount::CurveError::Malformed(
                "an index's intrinsic value needs at least one constituent",
            ),
        ));
    }
    if constituents
        .iter()
        .any(|(_, w)| !w.is_finite() || *w <= 0.0)
    {
        return Err(PricingError::Curve(
            crate::curves::discount::CurveError::Malformed(
                "a constituent's weight must be finite and positive",
            ),
        ));
    }
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let (mut value, mut weighted_premium, mut weighted_annuity) = (0.0, 0.0, 0.0);
    // Only the reference changes. Reuse the schedule and integrate each
    // name once for both the signed value and the duration-weighted spread.
    let mut name = index.cds.clone();
    for (reference, weight) in constituents {
        name.credit = reference.clone().in_currency(index.cds.currency);
        let resolved = view.resolve(&name.risk_factors()?)?;
        let legs = name.legs(&resolved)?;
        let annuity = legs.annuity;
        require_annuity(&annuity, "par_rate", "CreditDefaultSwap")?;
        let spread = legs.protection / annuity;
        let npv = name.value_from_legs(&legs)?;
        value += weight * npv;
        weighted_premium += weight * annuity * spread;
        weighted_annuity += weight * annuity;
    }
    Ok(IndexIntrinsic {
        value,
        spread: weighted_premium / weighted_annuity,
    })
}

/// The skew adjustment of an index's constituents: one piecewise-constant
/// term structure of hazard multipliers, `(pillar, factor)` in pillar order,
/// that every constituent's curve is scaled by
/// ([`ScaledSurvival`](crate::curves::survival::ScaledSurvival)).
#[derive(Clone, Debug, PartialEq)]
pub struct IndexSkew {
    /// `(pillar, factor)`: the factor applies from the previous pillar (or
    /// the curve's reference date) to this one, the last one past it.
    pub segments: Vec<(jiff::civil::Date, f64)>,
    /// The index's currency — the currency each constituent's curve is keyed
    /// in when the skew is applied to it.
    pub currency: crate::statics::money::Currency,
}

impl IndexSkew {
    /// `curve` scaled by this skew.
    ///
    /// # Errors
    /// [`CurveError::Malformed`](crate::curves::discount::CurveError) if a
    /// pillar is not after the curve's reference date.
    pub fn adjust(
        &self,
        curve: &crate::curves::survival::Survival,
    ) -> Result<crate::curves::survival::Survival, crate::curves::discount::CurveError> {
        crate::curves::survival::ScaledSurvival::new(curve.clone(), &self.segments)
            .map(crate::curves::survival::Survival::Scaled)
    }

    /// `market` with every constituent re-pinned under its adjusted curve,
    /// its recovery kept. A re-pinned curve carries no calibration ladder:
    /// its node risk reads the base's parameters, its par-quote risk is gone.
    ///
    /// # Errors
    /// The market's missing-curve refusal for a constituent it holds no curve
    /// for; a curve error from [`adjust`](Self::adjust).
    pub fn adjusted_market(
        &self,
        market: &crate::market::store::MarketContext,
        constituents: &[(ReferenceEntity, f64)],
    ) -> Result<crate::market::store::MarketContext, PricingError> {
        let mut out = market.clone();
        for (reference, _) in constituents {
            let credit = reference.clone().in_currency(self.currency);
            let (curve, recovery) = market.credit_curve(&credit)?;
            let adjusted = self.adjust(&curve)?;
            out = out.with_credit_curve(credit, std::sync::Arc::new(adjusted), recovery);
        }
        Ok(out)
    }
}

/// Solves the skew that makes an index's constituents reprice it.
///
/// `indices` are the index contracts at strictly ascending maturities, each
/// valued on the index's own curve in `market`; `constituents` are as
/// [`index_intrinsic`] takes them. Tenor by tenor, the factor on the segment
/// ending at the k-th maturity is the root at which the scaled constituents'
/// intrinsic value equals the k-th index's value. The contract at maturity
/// `T_k` reads no factor beyond it, so the system is triangular, and each
/// root is bracketed from `[0, 1]` outward, since the protection value is
/// monotone in the hazard. A pool that already reprices the index solves to
/// factors of one.
///
/// # Errors
/// [`PricingError::Curve`] for no contracts, maturities that do not ascend,
/// or a value no non-negative factor reaches; [`index_intrinsic`]'s errors;
/// a pricer's error valuing an index.
pub fn index_skew(
    indices: &[IndexCreditDefaultSwap],
    constituents: &[(ReferenceEntity, f64)],
    market: &crate::market::store::MarketContext,
) -> Result<IndexSkew, PricingError> {
    let malformed =
        |m: &'static str| PricingError::Curve(crate::curves::discount::CurveError::Malformed(m));
    let Some(currency) = indices.first().map(|i| i.cds.currency) else {
        return Err(malformed("an index skew needs at least one index contract"));
    };
    let maturities: Vec<jiff::civil::Date> = indices
        .iter()
        .map(|i| {
            i.cds
                .protection_grid
                .last()
                .copied()
                .ok_or_else(|| malformed("an index contract has no protection grid"))
        })
        .collect::<Result<_, _>>()?;
    if maturities.windows(2).any(|w| w[1] <= w[0]) {
        return Err(malformed("index maturities must strictly increase"));
    }
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let mut segments: Vec<(jiff::civil::Date, f64)> = Vec::with_capacity(indices.len());
    for (index, maturity) in indices.iter().zip(&maturities) {
        let resolved = view.resolve(&index.risk_factors()?)?;
        let target: f64 = index.npv(&resolved)?;
        let tolerance = 1e-12 * index.cds.notional.abs().max(1.0);
        let gap = |factor: f64| -> Result<f64, PricingError> {
            let mut trial = segments.clone();
            trial.push((*maturity, factor));
            let adjusted = IndexSkew {
                segments: trial,
                currency,
            }
            .adjusted_market(market, constituents)?;
            Ok(index_intrinsic(index, constituents, &adjusted)?.value - target)
        };
        let factor = bracketed_root(gap, tolerance)?
            .ok_or_else(|| malformed("no non-negative hazard factor reprices the index"))?;
        segments.push((*maturity, factor));
    }
    Ok(IndexSkew { segments, currency })
}

/// The root of a monotone `f` on `[0, ∞)`: bracketed from `[0, 1]` by
/// doubling the upper end, then refined by Illinois false position until
/// `|f| ≤ tolerance`. `None` when no bracket is found.
fn bracketed_root(
    f: impl Fn(f64) -> Result<f64, PricingError>,
    tolerance: f64,
) -> Result<Option<f64>, PricingError> {
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    let (mut f_lo, mut f_hi) = (f(lo)?, f(hi)?);
    if f_hi.abs() <= tolerance {
        return Ok(Some(hi));
    }
    while f_lo.signum() == f_hi.signum() {
        if hi > 1e6 {
            return Ok(None);
        }
        (lo, f_lo) = (hi, f_hi);
        hi *= 2.0;
        f_hi = f(hi)?;
    }
    let mut side = 0_i8;
    for _ in 0..200 {
        let x = (lo * f_hi - hi * f_lo) / (f_hi - f_lo);
        let fx = f(x)?;
        if fx.abs() <= tolerance {
            return Ok(Some(x));
        }
        if fx.signum() == f_hi.signum() {
            (hi, f_hi) = (x, fx);
            if side == 1 {
                f_lo /= 2.0;
            }
            side = 1;
        } else {
            (lo, f_lo) = (x, fx);
            if side == -1 {
                f_hi /= 2.0;
            }
            side = -1;
        }
    }
    Ok(None)
}

/// A single-name CDS option's value, and the forward it was struck against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CdsOptionValue {
    /// `A·Black(F, K, σ, T)`, in money on the underlying's notional.
    pub value: f64,
    /// `F`: the forward CDS spread, the underlying's protection over its annuity.
    pub forward: f64,
    /// `A`: the forward risky annuity, survival-weighted from the valuation
    /// date — which is what knocks the option out on a default before expiry.
    pub annuity: f64,
}

/// A single-name CDS option under Black's model on the forward spread: the
/// right at `expiry` to enter `underlying` — the CDS the option exercises
/// into, its protection starting after expiry — a **payer** (the right to pay
/// the `strike` spread, buying protection) or a **receiver** (the right to
/// receive it). `short` is the seller's side: the same option, its value
/// negated.
///
/// `V = A(0)·Black(F, K, σ, T)`, `F = protection/annuity` of the
/// underlying valued today on its entity's curve and `A(0)` its risky annuity.
/// The annuity is survival-weighted from today, so a default before expiry
/// leaves the option worthless — the standard single-name knockout. `T` is
/// ACT/365F from the valuation date to expiry. Index options (front-end
/// protection, no knockout, exercise-price adjustment) are not this.
///
/// # Errors
/// [`PricingError::Curve`] for an expiry on or before the valuation date, an
/// underlying whose protection starts on or before expiry, or a strike or vol
/// that is not positive; the resolution's and the pricer's errors otherwise.
pub fn cds_option_value(
    underlying: &CreditDefaultSwap,
    expiry: jiff::civil::Date,
    strike: f64,
    vol: f64,
    kind: crate::statics::conventions::Side,
    short: bool,
    market: &crate::market::store::MarketContext,
) -> Result<CdsOptionValue, PricingError> {
    if !(vol.is_finite() && vol > 0.0) {
        return Err(crate::curves::discount::CurveError::Malformed(
            "a CDS option's vol must be finite and positive",
        )
        .into());
    }
    let (forward, annuity, t, option) =
        cds_option_inputs(underlying, expiry, strike, kind, market)?;
    let black =
        crate::models::analytic::black76(forward, strike, vol, t, option).map_err(|_| {
            PricingError::UnsupportedForProduct {
                entry_point: "a non-positive forward spread",
                product: "CreditDefaultSwapOption",
            }
        })?;
    let sign = if short { -1.0 } else { 1.0 };
    Ok(CdsOptionValue {
        value: sign * annuity * black,
        forward,
        annuity,
    })
}

fn cds_option_inputs(
    underlying: &CreditDefaultSwap,
    expiry: jiff::civil::Date,
    strike: f64,
    kind: crate::statics::conventions::Side,
    market: &crate::market::store::MarketContext,
) -> Result<(f64, f64, f64, crate::models::analytic::OptionKind), PricingError> {
    use crate::curves::discount::CurveError;
    let as_of = market.reference_date();
    if expiry <= as_of {
        return Err(PricingError::Curve(CurveError::Malformed(
            "a CDS option's expiry must follow the valuation date",
        )));
    }
    if underlying.effective <= expiry {
        return Err(PricingError::Curve(CurveError::Malformed(
            "a CDS option's underlying must start its protection after the expiry",
        )));
    }
    if !(strike.is_finite() && strike > 0.0) {
        return Err(PricingError::Curve(CurveError::Malformed(
            "a CDS option's strike must be finite and positive",
        )));
    }
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&underlying.risk_factors()?)?;
    let legs = underlying.legs(&resolved)?;
    require_annuity(&legs.annuity, "par_rate", "CreditDefaultSwap")?;
    let annuity = legs.annuity.abs();
    let forward = legs.protection / legs.annuity;
    let t = crate::statics::daycounts::DayCountFraction::Act365Fixed.year_fraction(as_of, expiry);
    // A payer holds the call on the forward spread, a receiver the put.
    let option = match kind {
        crate::statics::conventions::Side::Payer => crate::models::analytic::OptionKind::Call,
        crate::statics::conventions::Side::Receiver => crate::models::analytic::OptionKind::Put,
    };
    Ok((forward, annuity, t, option))
}

/// Implied annual Black volatility of a long knockout CDS option.
/// The premium is in contract currency and the strike is a decimal spread.
/// Payers buy protection and receivers sell it. At intrinsic the result is zero.
///
/// # Errors
/// Invalid forward terms, unavailable curves or a premium outside the
/// attainable range of the Black solver (annual volatility up to 5).
pub fn cds_option_implied_vol(
    underlying: &CreditDefaultSwap,
    expiry: jiff::civil::Date,
    strike: f64,
    premium: f64,
    kind: crate::statics::conventions::Side,
    market: &crate::market::store::MarketContext,
) -> Result<f64, PricingError> {
    use crate::curves::discount::CurveError;
    let (f, a, t, side) = cds_option_inputs(underlying, expiry, strike, kind, market)?;
    let invalid = || {
        PricingError::Curve(CurveError::Malformed(
            "invalid CDS option premium or non-positive forward",
        ))
    };
    let intrinsic = (side.sign() * (f - strike)).max(0.) * a;
    let bound = match side {
        crate::models::analytic::OptionKind::Call => f,
        crate::models::analytic::OptionKind::Put => strike,
    } * a;
    if !(f.is_finite() && f > 0. && a.is_finite() && premium >= intrinsic && premium < bound) {
        return Err(invalid());
    }
    if premium == intrinsic {
        return Ok(0.);
    }
    // Homogeneity keeps the solver's absolute price tolerance in units
    // of the forward spread, including for tight investment-grade names.
    crate::models::analytic::black76_implied_vol(premium / a / f, 1., strike / f, t, side)
        .ok_or_else(invalid)
}

/// Signed change in contract currency on default at the current step-in.
/// The scenario pays the protection amount immediately, cancels all other
/// future flows and charges no additional accrual. A fixed recovery overrides
/// the market. A protection buyer receives the loss and a seller pays it.
///
/// # Errors
/// Requires an active single-name CDS covering the next calendar day,
/// a valid recovery and all market inputs needed to mark the trade.
pub fn cds_jump_to_default(
    cds: &CreditDefaultSwap,
    market: &crate::market::store::MarketContext,
) -> Result<f64, PricingError> {
    use crate::curves::discount::CurveError;
    let today = market.reference_date();
    if !matches!(cds.credit, crate::CreditCurveId::Name { .. })
        || cds.maturity() <= today
        || (cds.effective - today).get_days() > 1
    {
        return Err(CurveError::Malformed(
            "jump to default requires single-name protection at step-in",
        )
        .into());
    }
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&cds.risk_factors()?)?;
    let pv = cds.npv(&resolved)?;
    let recovery = cds
        .fixed_recovery
        .or_else(|| resolved.credit.as_ref()?.recovery())
        .filter(|r| (0.0..=1.0).contains(r))
        .ok_or(CurveError::Malformed(
            "jump to default requires recovery in [0,1]",
        ))?;
    let signed = if cds.buys_protection() {
        cds.notional
    } else {
        -cds.notional
    };
    Ok(signed * (1. - recovery) - pv)
}

// --- CreditDefaultSwapOption ----------------------------------------------------------------

impl PricingRiskFactors for crate::instruments::credit::CreditDefaultSwapOption {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        Ok(self
            .underlying
            .risk_factors()?
            .with_credit_vols(&self.underlying.credit))
    }
}

impl<R: Scalar> Priceable<R> for crate::instruments::credit::CreditDefaultSwapOption {
    /// By [`style`](crate::instruments::credit::CdsOptionStyle): Black on the
    /// underlying's forward spread `F` over its forward risky annuity `A`,
    /// both survival-weighted from today, at the name's credit vol for the
    /// expiry — a payer adding its front-end protection where the option
    /// does not knock out — or the index model. Nothing once expired:
    /// exercise was decided then.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        use crate::instruments::credit::CdsOptionStyle;
        use crate::statics::conventions::Side;
        if self.expiry <= view.as_of {
            return Ok(R::additive_identity());
        }
        let t = crate::statics::daycounts::DayCountFraction::Act365Fixed
            .year_fraction(view.as_of, self.expiry);
        let vol = view
            .credit_vol
            .as_ref()
            .ok_or_else(|| PricingError::MissingCreditVols {
                credit: self.underlying.credit.clone(),
            })?
            .vol(t);
        let legs = self.underlying.legs(view)?;
        let value = match self.style {
            CdsOptionStyle::Index => self.index_value(view, &legs, vol, t)?,
            CdsOptionStyle::SingleName | CdsOptionStyle::FrontEndProtection => {
                let annuity = if legs.annuity.value() < 0.0 {
                    -legs.annuity
                } else {
                    legs.annuity
                };
                let forward = self.underlying.par_rate(view)?;
                let option = match self.kind {
                    Side::Payer => crate::models::analytic::OptionKind::Call,
                    Side::Receiver => crate::models::analytic::OptionKind::Put,
                };
                let black = crate::models::analytic::black76(forward, self.strike, vol, t, option)
                    .map_err(|_| PricingError::UnsupportedForProduct {
                        entry_point: "a non-positive forward spread",
                        product: "CreditDefaultSwapOption",
                    })?;
                let mut value = annuity * black;
                if self.style == CdsOptionStyle::FrontEndProtection && self.kind == Side::Payer {
                    let (recovery, survival, df) = self.at_expiry(view)?;
                    value = value
                        + (-recovery + 1.0) * (-survival + 1.0) * df * self.underlying.notional;
                }
                value
            }
        };
        Ok(if self.short { -value } else { value })
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_rate",
            product: "CreditDefaultSwapOption",
        })
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "CreditDefaultSwapOption",
        })
    }
}

/// Gauss–Legendre points on each side of an index option's exercise boundary.
const INDEX_OPTION_NODES: usize = 64;

/// How far into either tail of the spread's normal driver an index option
/// integrates: `|z| ≤ 8` holds the density to ~1e-15.
const INDEX_OPTION_BOUND: f64 = 8.0;

/// `E[max(±X(z), 0)]` over a standard normal driver `z`, for a payoff `X`
/// rising in `z`: the payer's side above the exercise boundary, the
/// receiver's below it, each by Gauss–Legendre. The boundary is found
/// passively — the payoff is zero on it, so it carries no first-order term.
fn exercised<R: Scalar>(payoff: impl Fn(f64) -> R, payer: bool) -> R {
    let (mut lo, mut hi) = (-INDEX_OPTION_BOUND, INDEX_OPTION_BOUND);
    let boundary = if payoff(lo).value() >= 0.0 {
        lo
    } else if payoff(hi).value() <= 0.0 {
        hi
    } else {
        for _ in 0..200 {
            let mid = f64::midpoint(lo, hi);
            if payoff(mid).value() >= 0.0 {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        f64::midpoint(lo, hi)
    };
    let rule = crate::models::credit::gauss_legendre(INDEX_OPTION_NODES);
    let integral = |a: f64, b: f64, sign: f64| -> R {
        if b <= a {
            return R::additive_identity();
        }
        let (mid, half) = (f64::midpoint(a, b), 0.5 * (b - a));
        let mut total = R::additive_identity();
        for (x, w) in &rule {
            let z = mid + half * x;
            let density = (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt();
            total = total + payoff(z) * (sign * w * half * density);
        }
        total
    };
    if payer {
        integral(boundary, INDEX_OPTION_BOUND, 1.0)
    } else {
        integral(-INDEX_OPTION_BOUND, boundary, -1.0)
    }
}

impl crate::instruments::credit::CreditDefaultSwapOption {
    /// The recovery, the survival probability to expiry and the discount
    /// factor to it: what a default before expiry is settled on.
    fn at_expiry<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<(R, R, R), PricingError> {
        use crate::curves::survival::SurvivalProbability;
        let missing = |entry_point| PricingError::UnsupportedForProduct {
            entry_point,
            product: "CreditDefaultSwapOption",
        };
        let credit = view
            .credit
            .as_ref()
            .ok_or_else(|| missing("a CDS option without a credit curve"))?;
        let recovery = match self.underlying.fixed_recovery {
            Some(r) => R::from(r),
            None => credit
                .recovery()
                .ok_or_else(|| missing("a CDS option without a market recovery"))?,
        };
        Ok((
            recovery,
            credit.survival_probability(self.expiry)?,
            view.disc.discount(self.expiry)?,
        ))
    }

    /// The index model; see
    /// [`CdsOptionStyle::Index`](crate::instruments::credit::CdsOptionStyle::Index).
    ///
    /// The spread's mean is solved passively by Newton and then taken one
    /// Newton step in the mode from the solution, which carries the implicit
    /// function's first derivatives exactly; the exercise boundary is passive,
    /// the payoff being zero on it.
    fn index_value<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        legs: &CdsLegs<R>,
        vol: R,
        t: f64,
    ) -> Result<R, PricingError> {
        use crate::statics::conventions::Side;
        let malformed = |what: &'static str| PricingError::UnsupportedForProduct {
            entry_point: what,
            product: "CreditDefaultSwapOption",
        };
        let notional = self.underlying.notional;
        let coupon = self
            .underlying
            .premium
            .coupons()
            .first()
            .and_then(crate::cashflows::coupons::AnyCoupon::contract_rate)
            .ok_or_else(|| malformed("an index option on a contract with no fixed coupon"))?;
        let (recovery, survival, df) = self.at_expiry(view)?;
        let years = |from: jiff::civil::Date, to: jiff::civil::Date| {
            crate::statics::daycounts::DayCountFraction::Act365Fixed
                .year_fraction(from, to)
                .max(0.0)
        };
        let mut periods: Vec<IndexPeriod<R>> = Vec::new();
        for c in self.underlying.premium.coupons() {
            let pay = c.payment_date();
            if pay <= self.expiry {
                continue;
            }
            let accrual_start = c.accrual_start().unwrap_or(self.expiry);
            let start = accrual_start.max(self.expiry);
            periods.push(IndexPeriod {
                from: years(self.expiry, start),
                to: years(self.expiry, pay),
                accrual: c.year_fraction(),
                lead: years(accrual_start, start),
                df_from: view.disc.discount(start)? / df,
                df_to: view.disc.discount(pay)? / df,
            });
        }
        if periods.is_empty() {
            return Err(malformed(
                "an index option on a contract paying nothing after expiry",
            ));
        }
        let lgd = -recovery + 1.0;
        let annuity = |s: R| isda_annuity(&periods, lgd, s);
        let upfront = |s: R| (s - coupon) * annuity(s);
        let root_v = (vol * vol * t).sqrt();
        let spread_at = |mean: R, z: f64| mean * (root_v * z - root_v * root_v * 0.5).exponential();
        // The forward index value per unit notional, and what the mean must
        // make E[Q·U(S)] match.
        let forward_value = (legs.protection - legs.annuity * coupon) / notional;
        let target = forward_value / (df * survival);
        let grid = crate::models::credit::factor_grid();
        let expected = |mean: R| -> R {
            let mut total = R::additive_identity();
            for (z, w) in grid {
                total = total + upfront(spread_at(mean, *z)) * *w;
            }
            total
        };
        // Passive Newton on the mean, from the forward spread.
        let passive = |x: R| x.value();
        let target_f = passive(target);
        let f64_expected = |m: f64| passive(expected(R::from(m)));
        let mut mean = passive(self.underlying.par_rate(view)?).max(1e-8);
        for _ in 0..50 {
            let h = 1e-7 * mean;
            let g = f64_expected(mean) - target_f;
            let slope = (f64_expected(mean + h) - f64_expected(mean - h)) / (2.0 * h);
            if slope <= 0.0 || !slope.is_finite() {
                return Err(malformed(
                    "an index option whose upfront does not rise with the spread",
                ));
            }
            let step = g / slope;
            mean -= step;
            if step.abs() <= 1e-15 * mean.abs() {
                break;
            }
        }
        let h = 1e-7 * mean;
        let slope = (f64_expected(mean + h) - f64_expected(mean - h)) / (2.0 * h);
        let mean_r = R::from(mean) - (expected(R::from(mean)) - target) / slope;
        // The payoff at the driver `z`, per unit notional.
        let exercise_price = match self.strike_type {
            crate::instruments::credit::CdsStrikeType::Spread => {
                annuity(R::from(self.strike)) * (self.strike - coupon)
            }
            crate::instruments::credit::CdsStrikeType::Price => R::from(1.0 - self.strike),
        };
        let losses = lgd * (-survival + 1.0);
        let payoff = |z: f64| upfront(spread_at(mean_r, z)) * survival + losses - exercise_price;
        let per_unit = exercised(payoff, self.kind == Side::Payer);
        Ok(per_unit * df * notional)
    }
}

/// One premium period an index pays after an option's expiry: years from
/// expiry to its start (expiry itself, for the period running across it) and
/// its payment, its accrual, the years it had accrued by its start, and the
/// forward discount factors from expiry to its start and payment.
struct IndexPeriod<R> {
    from: f64,
    to: f64,
    accrual: f64,
    lead: f64,
    df_from: R,
    df_to: R,
}

impl<R: Scalar> IndexPeriod<R> {
    /// The period's premium per unit spread and its protection per unit loss
    /// under a flat hazard `h` from expiry: the ISDA standard model's
    /// kernels, accrual on default proportional to the time accrued.
    fn legs(&self, h: R) -> (R, R) {
        let delta = self.to - self.from;
        let q_from = (-(h * self.from)).exponential();
        let q_to = (-(h * self.to)).exponential();
        let premium = self.df_to * q_to * self.accrual;
        if delta <= 0.0 {
            return (premium, R::additive_identity());
        }
        let r = (self.df_from / self.df_to).ln() / delta;
        let accrued = crate::instruments::credit::accrual_proportional_kernel(
            self.lead,
            h,
            self.df_from,
            q_from,
            r,
            delta,
        ) * (self.accrual / (self.lead + delta));
        let protection =
            crate::instruments::credit::protection_kernel(h, self.df_from, q_from, r, delta);
        (premium + accrued, protection)
    }
}

/// The risky annuity from expiry at a quoted spread `s`, as the ISDA standard
/// model converts a quote to an upfront: the flat hazard at which the
/// periods' protection, at loss `lgd`, is worth `s` times their premium, and
/// the premium's value per unit spread at that hazard.
///
/// The hazard is solved passively by Newton from the credit triangle
/// `s/lgd`, then taken one Newton step in the mode, which carries the
/// implicit function's first derivatives exactly.
fn isda_annuity<R: Scalar>(periods: &[IndexPeriod<R>], lgd: R, s: R) -> R {
    let gap = |h: R| {
        periods.iter().fold(R::additive_identity(), |acc, p| {
            let (premium, protection) = p.legs(h);
            acc + protection * lgd - premium * s
        })
    };
    let passive = |h: f64| gap(R::from(h)).value();
    let mut h = (s.value() / lgd.value()).max(1e-10);
    let slope_at = |h: f64| {
        let step = 1e-7 * h.max(1e-6);
        (passive(h + step) - passive(h - step)) / (2.0 * step)
    };
    for _ in 0..50 {
        let step = passive(h) / slope_at(h);
        h -= step;
        if step.abs() <= 1e-15 * h.abs() {
            break;
        }
    }
    let hazard = R::from(h) - gap(R::from(h)) / slope_at(h);
    periods
        .iter()
        .fold(R::additive_identity(), |acc, p| acc + p.legs(hazard).0)
}

// --- CreditLinkedNote --------------------------------------------------------

impl PricingRiskFactors for CreditLinkedNote {
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        self.cds.risk_factors()
    }
}

/// What a credit-linked note's investor holds, part by part; the note's value
/// is their sum, signed by side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteComponents<R> {
    /// The survival-weighted coupons.
    pub coupons: R,
    /// The survival-weighted par redemption.
    pub redemption: R,
    /// The recovery of face on default.
    pub recovery: R,
}

impl CreditLinkedNote {
    /// The investor's three components: survival-weighted coupons, the
    /// survival-weighted par redemption, and recovery of face on default.
    ///
    /// # Errors
    /// Whatever the underlying contract's legs report.
    pub fn components<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<NoteComponents<R>, PricingError> {
        use crate::curves::survival::SurvivalProbability;
        let missing = |entry_point| PricingError::UnsupportedForProduct {
            entry_point,
            product: "CreditLinkedNote",
        };
        let legs = self.cds.legs(view)?;
        let credit = view
            .credit
            .as_ref()
            .ok_or_else(|| missing("npv without a resolved credit curve"))?;
        let recovery = match self.cds.fixed_recovery {
            Some(r) => R::from(r),
            None => credit
                .recovery()
                .ok_or_else(|| missing("npv without a market recovery"))?,
        };
        let maturity = self.cds.maturity();
        let as_of = view.as_of;
        let redemption = if maturity > as_of {
            view.disc.discount(maturity)?
                * credit.survival_probability(maturity)?
                * self.cds.notional
        } else {
            R::additive_identity()
        };
        // The protection integral is `(1−R)·N·∫Z(−dS)`; the note recovers
        // `R·N` of face instead.
        let recovery_leg = legs.protection * (recovery / (-recovery + 1.0));
        Ok(NoteComponents {
            coupons: legs.premium,
            redemption,
            recovery: recovery_leg,
        })
    }
}

impl<R: Scalar> Priceable<R> for CreditLinkedNote {
    /// `coupons + redemption + recovery`, signed by side.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let parts = self.components(view)?;
        Ok((parts.coupons + parts.redemption + parts.recovery) * self.position.sign())
    }

    /// The note's natural rate is its coupon.
    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Ok(R::from(self.coupon()))
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(PricingError::UnsupportedForProduct {
            entry_point: "par_spread",
            product: "CreditLinkedNote",
        })
    }
}

// --- CreditLinkedSwap --------------------------------------------------------

use crate::instruments::credit_linked::{CreditLinkedSwap, CreditLinkedSwapDiagnostics, LegRole};

impl PricingRiskFactors for CreditLinkedSwap {
    /// The trade's discount key; every other leg collateral in the foreign
    /// discount basket; the entity's curve in the trade currency, and in
    /// every other leg currency in the credit basket; the market recovery
    /// unless the contract fixes one; every projection the legs read, the
    /// first two in their slots and the rest in the basket; the cap and
    /// swaption vols an optioned or CMS coupon reads — in one currency, as
    /// the declaration holds one surface of each kind; the CMS spread
    /// correlation and the price index the first leg to read one declares.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut base = RiskFactors::discounted_by(&self.collateral).referencing(&self.credit);
        base.needs_market_recovery = self.fixed_recovery.is_none();
        if !self.foreign_collaterals().is_empty() {
            base = base.also_discounted_by_each(self.foreign_collaterals());
        }
        if !self.foreign_credits().is_empty() {
            base = base.in_basket(self.foreign_credits());
        }
        if let Some((first, rest)) = self.indices().split_first() {
            base = base.projecting(first);
            if let Some((second, basket)) = rest.split_first() {
                base = base.also_projecting(second);
                if !basket.is_empty() {
                    base = base.projecting_basket(basket);
                }
            }
        }
        let one_currency =
            |held: Option<crate::statics::money::Currency>,
             found: Option<crate::statics::money::Currency>,
             entry_point: &'static str|
             -> Result<Option<crate::statics::money::Currency>, PricingError> {
                match (held, found) {
                    (Some(a), Some(b)) if a != b => Err(PricingError::UnsupportedForProduct {
                        entry_point,
                        product: "CreditLinkedSwap",
                    }),
                    (held, found) => Ok(held.or(found)),
                }
            };
        let (mut cap, mut swaption) = (None, None);
        for role_leg in &self.legs {
            let leg = &role_leg.leg;
            cap = one_currency(
                cap,
                leg.option_currency(),
                "risk_factors with optioned coupons in two currencies",
            )?;
            swaption = one_currency(
                swaption,
                leg.swaption_currency(),
                "risk_factors with CMS coupons in two currencies",
            )?;
            if base.cms_spread_correlation.is_none()
                && let Some((first, second)) = leg.cms_spread_correlation()
            {
                base = base.with_cms_spread_correlation(first, second);
            }
            if base.inflation.is_none()
                && let Some(index) = leg.price_index()
            {
                base = base.indexed_on(index);
            }
            if base.yoy_vol.is_none()
                && let Some(index) = leg.yoy_vol_index()
            {
                base = base.with_yoy_vols(index);
            }
            if base.cpi_vol.is_none()
                && let Some(index) = leg.cpi_vol_index()
            {
                base = base.with_cpi_vols(index);
            }
        }
        if let Some(currency) = cap {
            base = base.with_cap_vols(currency);
        }
        if let Some(currency) = swaption {
            base = base.with_swaption_vols(currency);
        }
        Ok(base)
    }
}

/// A credit-linked swap's components from one pass, in the trade currency.
struct CreditLinkedComponents<R> {
    independent: R,
    contingent: R,
    contingent_accrual: R,
    default_payments: R,
    recovery_payments: R,
}

impl CreditLinkedSwap {
    fn unsupported(entry_point: &'static str) -> PricingError {
        PricingError::UnsupportedForProduct {
            entry_point,
            product: "CreditLinkedSwap",
        }
    }

    fn undeclared(detail: String) -> PricingError {
        PricingError::MalformedDeclaration {
            product: "CreditLinkedSwap",
            detail,
        }
    }

    /// Every leg under its role, each on its own curves, converted at spot.
    ///
    /// An independent leg is its ordinary value. A contingent leg's payments
    /// are survival-weighted to their dates, each coupon's accrual to the
    /// default settled as the swap says: the midpoint rule or the exact
    /// integral on the curves' node grid. A
    /// default or recovery leg's amounts stand for the notional per payment
    /// date, integrated on the node grid — every payment date, credit pillar
    /// and discount node, on which the flat-hazard, flat-forward form is
    /// exact — a default in an interval paying the amount of the first
    /// payment date on or after it, discounted as the timing says, scaled by
    /// the loss or the recovery.
    #[allow(clippy::too_many_lines)]
    fn components<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<CreditLinkedComponents<R>, PricingError> {
        use crate::instruments::bonds::risky_value_over;
        use crate::instruments::credit::{AccrualOnDefault, accrual_proportional_kernel};
        use std::collections::BTreeMap;
        let as_of = view.as_of;
        let primary = view
            .credit
            .as_ref()
            .ok_or_else(|| Self::unsupported("npv without a resolved credit curve"))?;
        let recovery: R = match self.fixed_recovery {
            Some(r) => R::from(r),
            None => primary
                .recovery()
                .ok_or_else(|| Self::unsupported("npv without a market recovery"))?,
        };
        let act365 = crate::statics::daycounts::DayCountFraction::Act365Fixed;
        let mut out = CreditLinkedComponents {
            independent: R::additive_identity(),
            contingent: R::additive_identity(),
            contingent_accrual: R::additive_identity(),
            default_payments: R::additive_identity(),
            recovery_payments: R::additive_identity(),
        };
        for (i, role_leg) in self.legs.iter().enumerate() {
            let leg = &role_leg.leg;
            let leg_currency = self.leg_currencies()[i];
            let disc = view.discount_for(&role_leg.collateral).ok_or_else(|| {
                Self::undeclared(format!(
                    "leg {i} discounts on {}, which the swap did not declare",
                    role_leg.collateral
                ))
            })?;
            let credit_id = self.credit_in(leg_currency).ok_or_else(|| {
                Self::undeclared(format!(
                    "leg {i} pays {leg_currency}, a currency the swap holds no credit curve for"
                ))
            })?;
            let credit = view.credit_for(credit_id).ok_or_else(|| {
                Self::undeclared(format!(
                    "the curve {credit_id} was not resolved for leg {i}"
                ))
            })?;
            let sign = leg.direction().sign();
            let convert = |value: R| -> Result<R, PricingError> {
                if leg_currency == self.currency {
                    Ok(value)
                } else {
                    let pair =
                        crate::marketdata::fx::CurrencyPair::new(leg_currency, self.currency);
                    Ok(value
                        * today_rate_between(view, pair, disc, &view.disc, "CreditLinkedSwap")?)
                }
            };
            match role_leg.role {
                LegRole::Independent => {
                    let value = leg.npv(disc, view, &view.fixings)?;
                    out.independent = out.independent + convert(value)?;
                }
                LegRole::Contingent => {
                    let (mut value, mut accrual) = (R::additive_identity(), R::additive_identity());
                    // The node grid the exact accrual integral steps over.
                    let mut nodes: Vec<jiff::civil::Date> = Vec::new();
                    if self.accrual_on_default == AccrualOnDefault::Proportional {
                        nodes.extend(credit.storage().pillar_dates().iter().copied());
                        nodes.extend(disc.storage().node_dates());
                        nodes.sort_unstable();
                        nodes.dedup();
                    }
                    for coupon in leg.coupons() {
                        if coupon.payment_date() <= as_of {
                            continue;
                        }
                        let flow = coupon.project_with(view, &view.fixings, as_of)?;
                        let amount = flow.amount * sign;
                        value = value
                            + amount
                                * disc.discount(flow.date)?
                                * credit.survival_probability(flow.date)?;
                        let (Some(accrual_start), Some(accrual_end)) =
                            (coupon.accrual_start(), coupon.accrual_end())
                        else {
                            continue;
                        };
                        if accrual_end <= as_of || accrual_end <= accrual_start {
                            continue;
                        }
                        let start = accrual_start.max(as_of);
                        match self.accrual_on_default {
                            AccrualOnDefault::None => {}
                            // The coupon accrued to the midpoint of
                            // what remains of its period, paid with the period's
                            // default probability, discounted from the midpoint.
                            AccrualOnDefault::Halfway => {
                                let mid = start
                                    + jiff::Span::new().days((accrual_end - start).get_days() / 2);
                                let fraction = f64::from((mid - accrual_start).get_days())
                                    / f64::from((accrual_end - accrual_start).get_days());
                                accrual = accrual
                                    + amount
                                        * fraction
                                        * (credit.survival_probability(start)?
                                            - credit.survival_probability(accrual_end)?)
                                        * disc.discount(mid)?;
                            }
                            // The exact integral of the accrued fraction against
                            // the default density, node by node.
                            AccrualOnDefault::Proportional => {
                                let whole = act365.year_fraction(accrual_start, accrual_end);
                                let mut local = vec![start];
                                local.extend(
                                    nodes
                                        .iter()
                                        .copied()
                                        .filter(|d| *d > start && *d < accrual_end),
                                );
                                local.push(accrual_end);
                                let mut integral = R::additive_identity();
                                for w in local.windows(2) {
                                    let (a, b) = (w[0], w[1]);
                                    let delta = act365.year_fraction(a, b);
                                    if delta <= 0.0 {
                                        continue;
                                    }
                                    let (df_a, df_b) = (disc.discount(a)?, disc.discount(b)?);
                                    let (ls_a, ls_b) =
                                        (credit.log_survival(a)?, credit.log_survival(b)?);
                                    let h = (ls_a - ls_b) / delta;
                                    let r = (df_a.ln() - df_b.ln()) / delta;
                                    let lead = act365.year_fraction(accrual_start, a);
                                    integral = integral
                                        + accrual_proportional_kernel(
                                            lead,
                                            h,
                                            df_a,
                                            ls_a.exponential(),
                                            r,
                                            delta,
                                        );
                                }
                                accrual = accrual + amount * (integral * (1.0 / whole));
                            }
                        }
                    }
                    out.contingent = out.contingent + convert(value)?;
                    out.contingent_accrual = out.contingent_accrual + convert(accrual)?;
                }
                LegRole::Default | LegRole::Recovery => {
                    // The amounts per payment date still to come, signed by
                    // the leg's side; a floating leg's are its projected
                    // coupons.
                    let mut amounts: BTreeMap<jiff::civil::Date, R> = BTreeMap::new();
                    for coupon in leg.coupons() {
                        if coupon.payment_date() <= as_of {
                            continue;
                        }
                        let flow = coupon.project_with(view, &view.fixings, as_of)?;
                        let slot = amounts
                            .entry(flow.date)
                            .or_insert_with(R::additive_identity);
                        *slot = *slot + flow.amount * sign;
                    }
                    let Some(&last) = amounts.keys().next_back() else {
                        continue;
                    };
                    let mut grid: Vec<jiff::civil::Date> = vec![as_of];
                    grid.extend(amounts.keys().copied());
                    grid.extend(
                        credit
                            .storage()
                            .pillar_dates()
                            .iter()
                            .copied()
                            .filter(|d| *d > as_of && *d < last),
                    );
                    grid.extend(
                        disc.storage()
                            .node_dates()
                            .into_iter()
                            .filter(|d| *d > as_of && *d < last),
                    );
                    grid.sort_unstable();
                    grid.dedup();
                    // A default in an interval pays the amount of the first
                    // payment date on or after it — on that grid, the same
                    // date whether read at the interval's midpoint or its end.
                    let amount_at = |date: jiff::civil::Date| {
                        amounts
                            .range(date..)
                            .next()
                            .map_or_else(R::additive_identity, |(_, amount)| *amount)
                    };
                    let pays_on = |date: jiff::civil::Date| {
                        amounts.range(date..).next().map_or(last, |(pays, _)| *pays)
                    };
                    let weight = match role_leg.role {
                        LegRole::Recovery => recovery,
                        _ => -recovery + 1.0,
                    };
                    let value = risky_value_over(
                        &[],
                        amount_at,
                        grid,
                        disc,
                        credit,
                        weight,
                        self.default_payment_time,
                        &pays_on,
                    )?;
                    match role_leg.role {
                        LegRole::Recovery => {
                            out.recovery_payments = out.recovery_payments + convert(value)?;
                        }
                        _ => out.default_payments = out.default_payments + convert(value)?,
                    }
                }
            }
        }
        Ok(out)
    }

    /// Each part of the swap's value, in the trade currency, and their sum.
    ///
    /// # Errors
    /// As [`Priceable::npv`].
    pub fn diagnostics<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<CreditLinkedSwapDiagnostics, PricingError> {
        let c = self.components(view)?;
        let npv = c.independent
            + c.contingent
            + c.contingent_accrual
            + c.default_payments
            + c.recovery_payments;
        Ok(CreditLinkedSwapDiagnostics {
            independent: c.independent.value(),
            contingent: c.contingent.value(),
            contingent_accrual: c.contingent_accrual.value(),
            default_payments: c.default_payments.value(),
            recovery_payments: c.recovery_payments.value(),
            npv: npv.value(),
        })
    }
}

impl<R: Scalar> Priceable<R> for CreditLinkedSwap {
    /// The five components, summed in the trade currency.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let c = self.components(view)?;
        Ok(c.independent
            + c.contingent
            + c.contingent_accrual
            + c.default_payments
            + c.recovery_payments)
    }

    fn par_rate(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(Self::unsupported("par_rate"))
    }

    fn par_spread(&self, _view: &PricingView<'_, R>) -> Result<R, PricingError> {
        Err(Self::unsupported("par_spread"))
    }
}

// --- correlation products: the shared leg walk -----------------------------------

/// The premium schedule and protection start of a standard credit contract,
/// walked as the contract runs: periods ending on or before the protection
/// start are skipped (the first accrual still starts at the prior IMM date),
/// protection is discounted at each period's midpoint and premium at its
/// payment date, both clamped to the valuation.
struct CreditWalk<'c> {
    boundaries: &'c [jiff::civil::Date],
    effective: jiff::civil::Date,
    day_count: crate::statics::daycounts::DayCountFraction,
}

impl<'c> CreditWalk<'c> {
    fn of(cds: &'c CreditDefaultSwap) -> Self {
        Self {
            boundaries: &cds.protection_grid,
            effective: cds.effective,
            day_count: match cds.premium.coupons().first() {
                Some(crate::cashflows::coupons::AnyCoupon::Fixed(c)) => c.day_count,
                Some(crate::cashflows::coupons::AnyCoupon::Ibor(c)) => c.day_count,
                _ => crate::statics::daycounts::DayCountFraction::Act360,
            },
        }
    }

    /// `(premium annuity, protection)` for a trigger function `state(date)` —
    /// the expected tranche loss or the basket's trigger survival — with the
    /// premium accruing on `outstanding(state_prev, state_i)` and the
    /// protection on `increment(state_prev, state_i)`.
    fn legs<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        state: impl Fn(jiff::civil::Date) -> Result<R, PricingError>,
        outstanding: impl Fn(R, R) -> R,
        increment: impl Fn(R, R) -> R,
    ) -> Result<(R, R), PricingError> {
        let as_of = view.as_of;
        let mut protection = R::additive_identity();
        let mut annuity = R::additive_identity();
        let mut prev = self.effective;
        let mut state_prev = state(prev)?;
        for &t in self.boundaries {
            if t <= self.effective {
                prev = t;
                continue;
            }
            let state_i = state(t)?;
            let mid = prev + jiff::Span::new().days((t - prev).get_days() / 2);
            protection =
                protection + view.disc.discount(mid.max(as_of))? * increment(state_prev, state_i);
            annuity = annuity
                + view.disc.discount(t.max(as_of))?
                    * outstanding(state_prev, state_i)
                    * self.day_count.year_fraction(prev, t);
            state_prev = state_i;
            prev = t;
        }
        Ok((annuity, protection))
    }
}

/// The running coupon of a standard credit contract.
fn running_coupon(cds: &CreditDefaultSwap) -> f64 {
    cds.premium
        .coupons()
        .first()
        .and_then(crate::cashflows::coupons::AnyCoupon::contract_rate)
        .unwrap_or(0.0)
}

// --- CdoTranche --------------------------------------------------------------

impl PricingRiskFactors for CdoTranche {
    /// The index contract's factors plus its base correlation, and the
    /// index's market recovery floor and copula degrees of freedom where the
    /// tranche reads them from the market.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        use crate::instruments::credit::{TrancheCopula, TrancheRecovery};
        let index = self.index_or_unsupported()?;
        let mut factors = self.cds.risk_factors()?.under_base_correlation();
        if self.recovery_model == TrancheRecovery::Market {
            factors.recovery_floor = Some(index);
        }
        if self.copula == TrancheCopula::Market {
            factors.copula_dof = Some(index);
        }
        Ok(factors)
    }
}

impl CdoTranche {
    /// First and second derivatives of signed NPV with respect to a parallel
    /// additive shift of this index's base correlations. One second-order
    /// forward pass holds all other market inputs fixed. For a one-point
    /// move multiply delta by 0.01 and gamma by 0.0001 (no half factor).
    ///
    /// # Errors
    /// The same missing inputs and invalid terms as a tranche valuation.
    pub fn parallel_correlation_risk(
        &self,
        market: &crate::market::store::MarketContext,
    ) -> Result<(f64, f64), PricingError> {
        let lifted = market.lift::<crate::qad::SecondOrderForward<f64>>();
        let view = market.view(&lifted)?;
        let mut resolved = view.resolve(&self.risk_factors()?)?;
        if let Some(curve) = &mut resolved.base_correlation {
            curve.seed_parallel();
        }
        let pv = self.npv(&resolved)?;
        Ok((pv.first_derivative(), pv.second_derivative()))
    }

    /// The index the tranche's marks are keyed by; a tranche hand-built on a
    /// single name's identity has none to read them on.
    fn index_or_unsupported(&self) -> Result<&CreditIndexId, PricingError> {
        self.index().ok_or(PricingError::UnsupportedForProduct {
            entry_point: "a tranche on no index",
            product: "CdoTranche",
        })
    }

    /// `(premium annuity on the outstanding tranche notional, protection)`
    /// on the pool notional.
    fn legs<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<(R, R), PricingError> {
        use crate::curves::survival::SurvivalProbability;
        use crate::models::credit::expected_tranche_loss_marked;
        let unsupported = |entry_point: &'static str| PricingError::UnsupportedForProduct {
            entry_point,
            product: "CdoTranche",
        };
        if self.detach <= self.attach {
            // Exhausted by credit events: no notional left to protect or to
            // pay a premium on.
            return Ok((R::additive_identity(), R::additive_identity()));
        }
        let credit = view.credit.as_ref().ok_or_else(|| unsupported("npv"))?;
        let recovery = match self.cds.fixed_recovery {
            Some(r) => R::from(r),
            None => credit
                .recovery()
                .ok_or_else(|| unsupported("npv without a market recovery"))?,
        };
        let recovery_model = self.resolved_recovery(view, recovery)?;
        let (copula, marks) = self.resolved_copula(view)?;
        let corr = view
            .base_correlation
            .as_ref()
            .ok_or_else(|| unsupported("npv without a base-correlation curve"))?;
        let (rho_d, rho_a) = (corr.correlation(self.detach), corr.correlation(self.attach));
        let (attach, detach) = (self.attach, self.detach);
        // A finite pool is the binomial model under the Gaussian copula on
        // the contract's constant recovery; the rest is the large pool's.
        if self.names.is_some() {
            let constant = matches!(
                recovery_model,
                ResolvedRecovery::Contract(crate::models::credit::RecoveryModel::Constant)
            );
            if !constant {
                return Err(unsupported(
                    "npv of a finite pool with a stochastic recovery",
                ));
            }
            if !matches!(copula, crate::models::credit::Copula::Gaussian) {
                return Err(unsupported(
                    "npv of a finite pool under the double-t copula",
                ));
            }
        }
        // Both recovery models have a date-independent LGD. Prepare the
        // two correlation integrals once, keeping lifted market marks.
        let marginal = |pd| match recovery_model {
            ResolvedRecovery::Contract(model) => model.lhp_marginal(pd, recovery),
            ResolvedRecovery::Market(floor) => {
                crate::models::credit::amraoui_hitier_marginal(pd, recovery, floor)
            }
        };
        let gaussian = (self.names.is_none()
            && matches!(copula, crate::models::credit::Copula::Gaussian))
        .then(|| {
            use crate::models::credit::GaussianCap;
            let lgd = marginal(R::additive_identity()).1;
            (
                GaussianCap::new(lgd, detach, rho_d),
                GaussianCap::new(lgd, attach, rho_a),
            )
        });
        let etl = |date: jiff::civil::Date| -> Result<R, PricingError> {
            let (pd, lgd) = marginal(-credit.survival_probability(date)? + 1.0);
            if let Some((upper, lower)) = &gaussian {
                return Ok(upper.loss(pd) - lower.loss(pd));
            }
            let base = |cap: f64, rho: R| match self.names {
                Some(names) => {
                    crate::models::credit::finite_pool_tranche_loss(pd, lgd, 0.0, cap, rho, names)
                }
                None => expected_tranche_loss_marked(pd, lgd, 0.0, cap, rho, copula, marks),
            };
            let etl_d = base(detach, rho_d);
            if attach == 0.0 {
                return Ok(etl_d);
            }
            Ok(etl_d - base(attach, rho_a))
        };
        let width = self.width();
        let (annuity, protection) = CreditWalk::of(&self.cds).legs(
            view,
            etl,
            |prev, now| -((prev + now) * 0.5) + width,
            |prev, now| now - prev,
        )?;
        let pool = self.cds.notional * self.index_factor;
        Ok((annuity * pool, protection * pool))
    }
}

/// A tranche's recovery model as the view resolves it: the contract's, or
/// Amraoui–Hitier on the market's lifted floor.
#[derive(Clone, Copy)]
enum ResolvedRecovery<R> {
    Contract(crate::models::credit::RecoveryModel),
    Market(R),
}

impl CdoTranche {
    /// The recovery model against `view`, a floor above the mean `recovery`
    /// refused under either source.
    fn resolved_recovery<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        recovery: R,
    ) -> Result<ResolvedRecovery<R>, PricingError> {
        use crate::instruments::credit::TrancheRecovery;
        use crate::models::credit::RecoveryModel;
        let (resolved, floor) = match self.recovery_model {
            TrancheRecovery::Contract(model) => (
                ResolvedRecovery::Contract(model),
                match model {
                    RecoveryModel::Constant => None,
                    RecoveryModel::AmraouiHitier { floor } => Some(floor),
                },
            ),
            TrancheRecovery::Market => {
                let index = self.index_or_unsupported()?;
                let floor =
                    view.recovery_floor
                        .ok_or_else(|| PricingError::MissingRecoveryFloor {
                            index: index.clone(),
                        })?;
                if !(0.0..1.0).contains(&floor.value()) {
                    return Err(PricingError::UnsupportedForProduct {
                        entry_point: "npv with a recovery floor outside [0, 1)",
                        product: "CdoTranche",
                    });
                }
                (ResolvedRecovery::Market(floor), Some(floor.value()))
            }
        };
        if floor.is_some_and(|floor| floor > recovery.value()) {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "npv with a recovery floor above the mean recovery",
                product: "CdoTranche",
            });
        }
        Ok(resolved)
    }

    /// The copula against `view`, and the degrees-of-freedom marks off its
    /// passive point where the market holds them.
    fn resolved_copula<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
    ) -> Result<(crate::models::credit::Copula, Option<(R, R)>), PricingError> {
        use crate::instruments::credit::TrancheCopula;
        match self.copula {
            TrancheCopula::Contract(copula) => Ok((copula, None)),
            TrancheCopula::Market => {
                let index = self.index_or_unsupported()?;
                let (factor, idiosyncratic) =
                    view.copula_dof
                        .ok_or_else(|| PricingError::MissingCopulaDof {
                            index: index.clone(),
                        })?;
                let copula =
                    crate::models::credit::Copula::student_t(factor.value(), idiosyncratic.value())
                        .map_err(|_| PricingError::UnsupportedForProduct {
                            entry_point: "npv with degrees of freedom outside (2, ∞)",
                            product: "CdoTranche",
                        })?;
                Ok((
                    copula,
                    Some((
                        factor - factor.value(),
                        idiosyncratic - idiosyncratic.value(),
                    )),
                ))
            }
        }
    }
}

impl<R: Scalar> Priceable<R> for CdoTranche {
    /// Buyer `protection − premium − upfront · tranche notional`, signed by
    /// side.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (annuity, protection) = self.legs(view)?;
        let buyer = protection
            - annuity * running_coupon(&self.cds)
            - self.upfront * self.tranche_notional();
        Ok(buyer * (-self.cds.premium.direction().sign()))
    }

    /// The fair running spread: protection over the outstanding-notional
    /// annuity.
    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (annuity, protection) = self.legs(view)?;
        require_annuity(&annuity, "par_rate", "CdoTranche")?;
        Ok(protection / annuity)
    }

    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        <Self as Priceable<R>>::par_rate(self, view)
    }
}

// --- NthToDefaultSwap --------------------------------------------------------

impl PricingRiskFactors for NthToDefaultSwap {
    /// The collateral and the basket; the contract's label is not an entity.
    fn risk_factors(&self) -> Result<RiskFactors<'_>, PricingError> {
        let mut factors =
            RiskFactors::discounted_by(&self.cds.collateral).in_basket(&self.entities);
        factors.needs_market_recovery = self.cds.fixed_recovery.is_none();
        if let crate::instruments::credit::BasketCorrelation::Market(key) = &self.correlation {
            factors.basket_correlation = Some(key);
        }
        factors.copula_dof = self.copula_dof.as_ref();
        Ok(factors)
    }
}

impl NthToDefaultSwap {
    /// `(premium annuity on the trigger survival, protection)` on the
    /// notional, with the uniform recovery applied.
    fn legs<R: Scalar>(&self, view: &PricingView<'_, R>) -> Result<(R, R), PricingError> {
        use crate::curves::survival::SurvivalProbability;
        let unsupported = |entry_point: &'static str| PricingError::UnsupportedForProduct {
            entry_point,
            product: "NthToDefaultSwap",
        };
        if view.basket.len() != self.entities.len() {
            return Err(unsupported("npv without every constituent resolved"));
        }
        let recovery = if let Some(r) = self.cds.fixed_recovery {
            R::from(r)
        } else {
            // Floating: the mean of the constituents' market recoveries.
            let mut total = R::additive_identity();
            for credit in &view.basket {
                total = total
                    + credit
                        .recovery()
                        .ok_or_else(|| unsupported("npv without a market recovery"))?;
            }
            total / u32::try_from(self.entities.len()).map_or(f64::NAN, f64::from)
        };
        let rho = match &self.correlation {
            crate::instruments::credit::BasketCorrelation::Contract(rho) => R::from(*rho),
            crate::instruments::credit::BasketCorrelation::Market(_) => view
                .basket_correlation
                .ok_or_else(|| unsupported("npv without the market basket correlation"))?,
        };
        // The market's degrees of freedom off their passive point, their
        // derivatives carried as the tranche's are.
        let (copula, marks) = match &self.copula_dof {
            None => (self.copula, None),
            Some(index) => {
                let (factor, idiosyncratic) =
                    view.copula_dof
                        .ok_or_else(|| PricingError::MissingCopulaDof {
                            index: index.clone(),
                        })?;
                let copula =
                    crate::models::credit::Copula::student_t(factor.value(), idiosyncratic.value())
                        .map_err(|_| unsupported("npv with degrees of freedom outside (2, ∞)"))?;
                (
                    copula,
                    Some((
                        factor - factor.value(),
                        idiosyncratic - idiosyncratic.value(),
                    )),
                )
            }
        };
        let n = self.n;
        let trigger = |date: jiff::civil::Date| -> Result<R, PricingError> {
            let mut pds = Vec::with_capacity(view.basket.len());
            for credit in &view.basket {
                pds.push(-credit.survival_probability(date)? + 1.0);
            }
            Ok(crate::models::credit::basket_survival_marked(
                &pds, rho, n, copula, marks,
            ))
        };
        let (annuity, protection) = CreditWalk::of(&self.cds).legs(
            view,
            trigger,
            |_prev, now| now,
            |prev, now| prev - now,
        )?;
        Ok((
            annuity * self.cds.notional,
            protection * ((-recovery + 1.0) * self.cds.notional),
        ))
    }
}

impl<R: Scalar> Priceable<R> for NthToDefaultSwap {
    /// Buyer `protection − premium`, signed by side.
    fn npv(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (annuity, protection) = self.legs(view)?;
        Ok((protection - annuity * running_coupon(&self.cds))
            * (-self.cds.premium.direction().sign()))
    }

    fn par_rate(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        let (annuity, protection) = self.legs(view)?;
        require_annuity(&annuity, "par_rate", "NthToDefaultSwap")?;
        Ok(protection / annuity)
    }

    fn par_spread(&self, view: &PricingView<'_, R>) -> Result<R, PricingError> {
        <Self as Priceable<R>>::par_rate(self, view)
    }
}

#[cfg(test)]
mod tests {
    /// Quarterly periods over five years from expiry on a flat continuous
    /// rate `r`, the first having accrued `lead` years by expiry.
    fn index_periods(r: f64, lead: f64) -> Vec<super::IndexPeriod<f64>> {
        (0..20)
            .map(|i| {
                let (from, to) = (f64::from(i) * 0.25, f64::from(i + 1) * 0.25);
                super::IndexPeriod {
                    from,
                    to,
                    accrual: 0.25 * 365.0 / 360.0 + if i == 0 { lead } else { 0.0 },
                    lead: if i == 0 { lead } else { 0.0 },
                    df_from: (-r * from).exp(),
                    df_to: (-r * to).exp(),
                }
            })
            .collect()
    }

    #[test]
    fn the_isda_annuity_reprices_the_spread_its_hazard_implies() {
        let (h, lgd) = (0.02, 0.6);
        let periods = index_periods(0.03, 0.1);
        let (premium, protection) = periods.iter().fold((0.0, 0.0), |(a, b), p| {
            let (x, y) = p.legs(h);
            (a + x, b + y)
        });
        let spread = lgd * protection / premium;
        let annuity = super::isda_annuity(&periods, lgd, spread);
        assert!(
            (annuity - premium).abs() < 1e-12 * premium,
            "{annuity} vs {premium}"
        );
        // Not the credit triangle's: the hazard is solved, not s/(1 − R).
        assert!((spread / lgd - h).abs() > 1e-6);
    }

    #[test]
    fn an_index_periods_legs_are_the_integrals_they_close() {
        // ∫ DF·Q·τ at the payment, plus the accrued fraction of the coupon and
        // the loss density, by a fine midpoint rule.
        let (h, r, lead) = (0.03, 0.025, 0.1);
        let p = &index_periods(r, lead)[0];
        let (premium, protection) = p.legs(h);
        let n = 200_000;
        let dt = (p.to - p.from) / f64::from(n);
        let (mut accrued, mut loss) = (0.0, 0.0);
        for i in 0..n {
            let t = p.from + (f64::from(i) + 0.5) * dt;
            let density = h * (-(r + h) * t).exp() * dt;
            accrued += p.accrual * (lead + t - p.from) / (lead + p.to - p.from) * density;
            loss += density;
        }
        let paid = p.accrual * (-(r + h) * p.to).exp();
        assert!((premium - (paid + accrued)).abs() < 1e-10, "{premium}");
        assert!((protection - loss).abs() < 1e-10, "{protection}");
    }
}
