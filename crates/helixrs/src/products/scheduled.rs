//! Contracts whose dates and coupon terms are explicitly scheduled.
use crate::cashflows::coupons::{AnyCoupon as C, CpiRedemption, Direction, Redemption};
use crate::cashflows::legs::{Accumulation, Leg};
use crate::instruments::swaptions::{BermudanSwaption, SwaptionUnderlying};
use crate::{AnyInstrument, AnyTemplate, CollateralSpec, Side, StructuredNote, VanillaSwap};
use jiff::civil::Date;

type Built = Result<AnyInstrument, ScheduledProductError>;

fn validate(leg: &Leg) -> Result<(), ScheduledProductError> {
    validate_schedule(leg, false)
}
fn validate_schedule(leg: &Leg, preceding: bool) -> Result<(), ScheduledProductError> {
    if leg.coupons().is_empty()
        || leg.accumulation() != Accumulation::PerCoupon
        || leg.non_deliverable().is_some()
    {
        return Err(ScheduledProductError::NotADeliverablePerCouponLeg);
    }
    let mut previous = None;
    for c in leg.coupons() {
        let (Some(start), Some(end)) = (c.accrual_start(), c.accrual_end()) else {
            return Err(ScheduledProductError::PrincipalExchangesSupplied);
        };
        if end <= start
            || c.payment_date() <= start
            || (!preceding && c.payment_date() < end)
            || previous.is_some_and(|(d, p)| d != start || p > c.payment_date())
        {
            return Err(ScheduledProductError::PeriodsNotConsecutive);
        }
        previous = Some((end, c.payment_date()));
        if Some(c.currency()) != leg.currency()
            || !c.notional().is_finite()
            || c.notional() <= 0.0
            || !(c.year_fraction() > 0.0 && c.year_fraction().is_finite())
        {
            return Err(ScheduledProductError::CouponTerms);
        }
        let valid = match c {
            C::Fixed(x) => x.fixed_rate.is_finite(),
            C::Overnight(x) => x.spread.is_finite() && x.gearing.is_finite(),
            C::Ibor(x) => x.spread.is_finite() && x.gearing.is_finite(),
            C::MultiReset(x) => {
                x.spread.is_finite() && x.gearing.is_finite() && !x.resets.is_empty()
            }
            C::Cpi(x) => x.fixed_rate.is_finite() && x.base_index > 0.0 && x.base_index.is_finite(),
            C::Cms(x) => {
                x.spread.is_finite() && x.gearing.is_finite() && x.mean_reversion.is_finite()
            }
            _ => false,
        };
        if !valid {
            return Err(ScheduledProductError::ScheduledCouponTerms);
        }
    }
    Ok(())
}

fn principal(c: &C, amount: f64) -> C {
    C::Redemption(Redemption {
        payment_date: c.payment_date(),
        payment_ordinal: c.payment_ordinal(),
        currency: c.currency(),
        amount,
    })
}
fn exchanges(leg: &Leg, intermediate: bool, final_exchange: bool) -> Leg {
    let mut flows = Vec::new();
    for (i, c) in leg.coupons().iter().enumerate() {
        flows.push(c.clone());
        let amount = match leg.coupons().get(i + 1) {
            Some(next) if intermediate => c.notional() - next.notional(),
            None if final_exchange => c.notional(),
            _ => 0.0,
        };
        if amount != 0.0 {
            flows.push(principal(c, amount));
        }
    }
    Leg::new(flows, leg.direction())
}

fn coupon_spread(c: &C) -> f64 {
    match c {
        C::Ibor(x) => x.spread,
        C::Cms(x) => x.spread,
        C::Overnight(x) => x.spread,
        _ => 0.0,
    }
}

impl AnyInstrument {
    /// Signed PV, basis point value and first coupon spread after a parallel
    /// break-even shift for each leg. A zero annuity has no fair spread.
    /// # Errors
    /// Requires a basis swap and its market inputs.
    pub fn float_float_report(
        &self,
        market: &crate::MarketContext,
        reprice: bool,
    ) -> Result<crate::market::frame::Records, crate::PricingError> {
        use crate::PricingRiskFactors;
        use crate::market::frame::{Column, Records};
        let Self::TenorBasis(s) = self else {
            return Err(crate::PricingError::UnsupportedForProduct {
                entry_point: "float_float_report",
                product: "expected tenor basis",
            });
        };
        market.priced(&self.risk_factors()?, |v| {
            let mut pv = Vec::new();
            let mut bps = Vec::new();
            let mut spreads = Vec::new();
            for leg in [&s.spread_leg, &s.base_leg] {
                pv.push(leg.npv(&v.disc, v, &v.fixings)?);
                bps.push(leg.bpv(&v.disc)?);
                spreads.push(leg.coupons().first().map_or(0.0, coupon_spread));
            }
            let total = pv[0] + pv[1];
            let mut fair: Vec<f64> = (0..2)
                .map(|i| {
                    if bps[i] == 0.0 {
                        f64::NAN
                    } else {
                        spreads[i] - total * 1e-4 / bps[i]
                    }
                })
                .collect();
            if reprice {
                for (i, leg) in [&s.spread_leg, &s.base_leg].into_iter().enumerate() {
                    if bps[i] != 0. {
                        fair[i] = spreads[i] + leg.break_even_shift(v, pv[1 - i])?;
                    }
                }
            }
            Ok(Records::new(vec![
                ("leg", Column::Number(vec![1., 2.])),
                ("npv", Column::Number(pv)),
                ("bps", Column::Number(bps)),
                ("fair_spread", Column::Number(fair)),
            ]))
        })
    }
}

impl AnyTemplate {
    fn scheduled_index(&self) -> Result<String, ScheduledProductError> {
        match self {
            Self::Vanilla(t) => Ok(t.float_index.code()),
            _ => Err(ScheduledProductError::NotAFixedIborTemplate),
        }
    }

    fn cms_note(
        &self,
        coupons: &Leg,
        discount: CollateralSpec,
        amortising: bool,
        redemption: f64,
    ) -> Built {
        validate(coupons)?;
        let index = self.scheduled_index()?;
        let first = coupons.coupons()[0].notional();
        let mut outstanding = first;
        for c in coupons.coupons() {
            if !matches!(c,C::Cms(x) if x.projection==index && x.spread_against.is_none()) {
                return Err(ScheduledProductError::CmsCouponsOffTemplateProjection);
            }
            if c.notional() > outstanding || (!amortising && c.notional() != first) {
                return Err(ScheduledProductError::NotionalProfile);
            }
            outstanding = c.notional();
        }
        if !(first * redemption).is_finite() || redemption <= 0.0 {
            return Err(ScheduledProductError::Redemption);
        }
        let mut note = StructuredNote::new(coupons, first, discount)
            .map_err(|_| ScheduledProductError::CmsBondPaysCoupons)?;
        if amortising {
            note.coupons = exchanges(coupons, true, true);
        } else if redemption != 1.0 {
            let mut flows = coupons.coupons().to_vec();
            flows.push(principal(&flows[flows.len() - 1], first * redemption));
            note.coupons = Leg::new(flows, Direction::Receive);
        }
        Ok(AnyInstrument::StructuredNote(Box::new(note)))
    }

    /// Bullet CMS bond. Redemption is a fraction of face.
    /// # Errors
    /// Requires received CMS coupons with constant face and a matching index.
    pub fn cms_rate_bond(&self, coupons: &Leg, discount: CollateralSpec, redemption: f64) -> Built {
        self.cms_note(coupons, discount, false, redemption)
    }

    /// Return each reduction in outstanding principal on its coupon payment date.
    /// # Errors
    /// Requires positive nonincreasing face and a matching CMS projection.
    pub fn amortising_cms_rate_bond(&self, coupons: &Leg, discount: CollateralSpec) -> Built {
        self.cms_note(coupons, discount, true, 1.0)
    }

    fn scheduled_pair(&self, fixed: &Leg, floating: &Leg) -> Result<String, ScheduledProductError> {
        validate(fixed)?;
        validate(floating)?;
        let index = self.scheduled_index()?;
        if fixed.direction() == floating.direction() || fixed.currency() != floating.currency() {
            return Err(ScheduledProductError::LegsDirectionsOrCurrency);
        }
        if floating
            .coupons()
            .iter()
            .any(|c| c.index() != Some(index.as_str()))
            || !matches!(self,Self::Vanilla(t) if t.float_index.currency==floating.coupons()[0].currency().to_string())
        {
            return Err(ScheduledProductError::FundingOffSwapTemplate);
        }
        Ok(index)
    }

    /// A received strip with inferred principal, or an explicit face and all
    /// payments supplied by the caller. Ex days count backwards from payment.
    /// # Errors
    /// Rejects invalid dates, nonpositive face and mixed currencies.
    #[allow(clippy::too_many_arguments)]
    pub fn generic_bond(
        &self,
        coupons: &Leg,
        discount: CollateralSpec,
        face: Option<f64>,
        issue: Option<Date>,
        settlement_days: u16,
        ex_days: u16,
        maturity: Option<Date>,
        compounds_per_year: u16,
        include_today: bool,
    ) -> Built {
        let Self::Vanilla(t) = self else {
            return Err(ScheduledProductError::NotACurrencyIrsTemplate);
        };
        let mut flows = coupons.coupons().to_vec();
        if compounds_per_year > 0 {
            let n = f64::from(compounds_per_year);
            for flow in &mut flows {
                if let C::Fixed(c) = flow {
                    if c.fixed_rate <= -n {
                        return Err(ScheduledProductError::CompoundingBase);
                    }
                    c.fixed_rate =
                        (n * c.accrual * (c.fixed_rate / n).ln_1p()).exp_m1() / c.accrual;
                }
            }
        }
        flows.sort_by_key(|c| (c.payment_date(), matches!(c, C::Redemption(_))));
        let first = flows.first().ok_or(ScheduledProductError::EmptyBond)?;
        if coupons.non_deliverable().is_some()
            || coupons.accumulation() != Accumulation::PerCoupon
            || coupons.direction() != Direction::Receive
            || first.currency().code() != t.float_index.currency
            || issue.is_some_and(|d| d >= first.payment_date())
            || flows.iter().any(|c| {
                c.currency() != first.currency()
                    || match c {
                        C::Redemption(x) => face.is_none() || !x.amount.is_finite(),
                        _ => {
                            !c.notional().is_finite()
                                || c.notional() <= 0.
                                || !c.year_fraction().is_finite()
                                || c.year_fraction() <= 0.
                                || c.accrual_start() >= c.accrual_end()
                                || c.contract_rate().is_some_and(|x| !x.is_finite())
                        }
                    }
            })
        {
            return Err(ScheduledProductError::BondPayments);
        }
        let amount = face.unwrap_or_else(|| first.notional());
        let sorted = Leg::new(flows, Direction::Receive);
        let mut note = StructuredNote::new(&sorted, amount, discount)
            .map_err(|_| ScheduledProductError::FaceOrCashflows)?;
        if let Some(last) = maturity {
            if last < note.maturity {
                return Err(ScheduledProductError::MaturityBeforeLastPayment);
            }
            note.maturity = last;
        }
        note.coupons = if face.is_some() {
            sorted
        } else {
            exchanges(&sorted, true, true)
        };
        note.bond_terms = Some(crate::instruments::structured::BondTerms {
            template: t.name.clone(),
            issue: issue.map(crate::dates::ordinal),
            settlement_days,
            include_today,
            compounds_per_year,
            inferred: face.is_none(),
            ex_days,
        });
        Ok(AnyInstrument::StructuredNote(Box::new(note)))
    }

    /// Two independently signed floating strips on the basis template's indices.
    /// # Errors
    /// Rejects inconsistent currencies, directions, projections and coupon terms.
    pub fn float_float_swap(
        &self,
        leg1: &Leg,
        leg2: &Leg,
        discount: CollateralSpec,
        intermediate_exchange: bool,
        final_exchange: bool,
    ) -> Built {
        let Self::TenorBasis(t) = self else {
            return Err(ScheduledProductError::NotATenorBasisTemplate);
        };
        if leg1.direction() == leg2.direction() || leg1.currency() != leg2.currency() {
            return Err(ScheduledProductError::DirectionsOrCurrency);
        }
        let terms = |leg: &Leg| -> Result<(String, f64), ScheduledProductError> {
            validate_schedule(leg, true)?;
            let first = &leg.coupons()[0];
            let index = first
                .index()
                .ok_or(ScheduledProductError::NoFloatingIndex)?;
            let allowed = |i: &str| i == t.spread.index_code || i == t.base.index_code;
            if !allowed(index)
                || !index.starts_with(first.currency().code())
                || leg.coupons().iter().any(|c| {
                    !matches!(c, C::Ibor(_) | C::Cms(_) | C::Overnight(_))
                        || c.index() != Some(index)
                        || c.indices().iter().any(|x| !allowed(x))
                })
            {
                return Err(ScheduledProductError::FloatingOffBasisTemplate);
            }
            Ok((index.to_owned(), coupon_spread(first)))
        };
        let (spread_index, spread) = terms(leg1)?;
        let (base_index, _) = terms(leg2)?;
        Ok(AnyInstrument::TenorBasis(Box::new(crate::TenorBasisSwap {
            currency: leg1.coupons()[0].currency(),
            collateral: discount,
            spread_index,
            base_index,
            spread,
            spread_leg: exchanges(leg1, intermediate_exchange, final_exchange),
            base_leg: exchanges(leg2, intermediate_exchange, final_exchange),
        })))
    }

    /// Fixed and IBOR strips with independent payment dates and per-period terms.
    /// # Errors
    /// Requires opposite legs and one currency and projection.
    pub fn nonstandard_swap(
        &self,
        fixed: &Leg,
        floating: &Leg,
        discount: CollateralSpec,
        intermediate_exchange: bool,
        final_exchange: bool,
    ) -> Built {
        self.scheduled_pair(fixed, floating)?;
        if !fixed.coupons().iter().all(|x| matches!(x, C::Fixed(_)))
            || !floating.coupons().iter().all(|x| matches!(x, C::Ibor(_)))
        {
            return Err(ScheduledProductError::NotFixedAndIborCoupons);
        }
        super::swap_from_legs(
            exchanges(fixed, intermediate_exchange, final_exchange),
            exchanges(floating, intermediate_exchange, final_exchange),
            discount,
        )
        .map_err(|_| ScheduledProductError::NonstandardSwap)
    }

    /// Fixed against grouped resets. Each floating coupon owns its reset dates and method.
    /// # Errors
    /// Requires fixed and multi-reset strips on the template currency and index.
    pub fn multiple_reset_swap(
        &self,
        fixed: &Leg,
        floating: &Leg,
        discount: CollateralSpec,
    ) -> Built {
        self.scheduled_pair(fixed, floating)?;
        if !fixed.coupons().iter().all(|x| matches!(x, C::Fixed(_)))
            || !floating
                .coupons()
                .iter()
                .all(|x| matches!(x, C::MultiReset(_)))
        {
            return Err(ScheduledProductError::NotFixedAndMultipleResetCoupons);
        }
        super::swap_from_legs(fixed.clone(), floating.clone(), discount)
            .map_err(|_| ScheduledProductError::MultipleResetSwap)
    }

    /// Periodic real coupons and indexed principal against IBOR. With growth-only
    /// settlement, subtract the inflation face from both terminal payments.
    /// # Errors
    /// Requires a single CPI index, base and lag, and constant face on each side.
    pub fn periodic_cpi_swap(
        &self,
        indexed: &Leg,
        funding: &Leg,
        discount: CollateralSpec,
        growth_only: bool,
    ) -> Built {
        let index = self.scheduled_pair(indexed, funding)?;
        let C::Cpi(first) = &indexed.coupons()[0] else {
            return Err(ScheduledProductError::NotCpiCoupons);
        };
        if !matches!(crate::statics::indices::registry::lookup(&first.index),
            Some(crate::AnyIndex::Price(p)) if p.currency==first.currency.to_string())
        {
            return Err(ScheduledProductError::CpiIndexOffCurrency);
        }
        let mut final_coupon = first;
        for c in indexed.coupons() {
            let C::Cpi(x) = c else {
                return Err(ScheduledProductError::NotCpiCoupons);
            };
            if x.index != first.index
                || x.base_index != first.base_index
                || x.lag_months != first.lag_months
                || x.notional != first.notional
            {
                return Err(ScheduledProductError::CpiTermsDiffer);
            }
            final_coupon = x;
        }
        let face = funding.coupons()[0].notional();
        if !funding
            .coupons()
            .iter()
            .all(|c| matches!(c,C::Ibor(x) if x.notional==face && x.payoff.is_none()))
        {
            return Err(ScheduledProductError::FundingNotConstantIbor);
        }
        let mut real = indexed.coupons().to_vec();
        real.push(C::CpiRedemption(CpiRedemption {
            payment_date: final_coupon.payment_date,
            payment_ordinal: final_coupon.payment_ordinal,
            notional: first.notional,
            currency: first.currency,
            index: first.index.clone(),
            lag_months: first.lag_months,
            base_index: first.base_index,
            observation: final_coupon.accrual_end,
            growth_only,
            base_date: None,
            payoff: None,
        }));
        let mut nominal = funding.coupons().to_vec();
        let amount = if growth_only {
            face - first.notional
        } else {
            face
        };
        if amount != 0.0 {
            nominal.push(principal(&nominal[nominal.len() - 1], amount));
        }
        Ok(AnyInstrument::Vanilla(VanillaSwap::new(
            Leg::new(real, indexed.direction()),
            Leg::new(nominal, funding.direction()),
            first.currency,
            index,
            discount,
        )))
    }

    /// Physical exercise into the remaining scheduled coupons, with a signed
    /// cash rebate paid after the specified business-day lag. One date gives European exercise.
    /// # Errors
    /// Requires a fixed/IBOR swap and ascending dates before the last period.
    pub fn nonstandard_swaption(
        &self,
        swap: &AnyInstrument,
        dates: Vec<Date>,
        rebates: Vec<f64>,
        rebate_lag: u16,
    ) -> Built {
        let AnyInstrument::Vanilla(s) = swap else {
            return Err(ScheduledProductError::NotANonstandardSwap);
        };
        if !matches!(s.fixed.coupons().first(),Some(C::Fixed(x)) if x.notional.is_finite() && x.notional>0.0)
            || s.fixed.accumulation() != Accumulation::PerCoupon
            || s.floating.accumulation() != Accumulation::PerCoupon
            || s.index != self.scheduled_index()?
            || s.foreign_collateral.is_some()
            || !s
                .fixed
                .coupons()
                .iter()
                .all(|c| matches!(c, C::Fixed(_) | C::Redemption(_)))
            || !s.floating.coupons().iter().all(|c| {
                matches!(c, C::Ibor(x) if x.payoff.is_none() && x.interpolation.is_none())
                    || matches!(c, C::Redemption(_))
            })
        {
            return Err(ScheduledProductError::ExerciseNeedsPlainCoupons);
        }
        if rebates.len() != dates.len() || rebates.iter().any(|r| !r.is_finite()) {
            return Err(ScheduledProductError::RebatePerExercise);
        }
        for date in &dates {
            let start = |leg: &Leg| {
                leg.coupons()
                    .iter()
                    .filter_map(C::accrual_start)
                    .find(|d| d >= date)
            };
            if start(&s.fixed).is_none() || start(&s.fixed) != start(&s.floating) {
                return Err(ScheduledProductError::ExerciseOffAccrualStart);
            }
        }
        let kind = if s.fixed.direction() == Direction::Pay {
            Side::Payer
        } else {
            Side::Receiver
        };
        let Self::Vanilla(terms) = self else {
            return Err(ScheduledProductError::NotAnIborTemplate);
        };
        let payments = dates
            .iter()
            .zip(rebates)
            .map(|(&date, amount)| {
                let pay = terms
                    .calendar
                    .add_business_days(date, i64::from(rebate_lag));
                (amount, crate::dates::ordinal(pay))
            })
            .collect();
        let underlying = SwaptionUnderlying::Nonstandard(s.clone(), payments);
        let option = BermudanSwaption::new(underlying, dates, 0.0, kind)
            .map_err(|_| ScheduledProductError::ExerciseDates)?;
        Ok(AnyInstrument::BermudanSwaption(Box::new(option)))
    }
}

impl Leg {
    /// Set the CMS reference date to period start or end, then apply a business-day lag.
    /// # Errors
    /// Requires received or paid single-index CMS coupons without exchanges.
    pub fn with_cms_fixing(
        &self,
        in_arrears: bool,
        fixing_days: Option<u16>,
    ) -> Result<Self, ScheduledProductError> {
        validate(self)?;
        let mut flows = self.coupons().to_vec();
        for c in &mut flows {
            let C::Cms(x) = c else {
                return Err(ScheduledProductError::NotCmsCoupons);
            };
            x.set_observation(in_arrears, fixing_days)?;
        }
        Ok(Self::new(flows, self.direction()))
    }

    /// Group an explicit IBOR reset schedule into payments. The final reset
    /// supplies each group's payment date. A short last group is permitted.
    /// # Errors
    /// Requires homogeneous terms per group, with no optionality or stub interpolation.
    pub fn group_resets(
        &self,
        resets_per_coupon: usize,
        compounding: crate::ResetCompounding,
    ) -> Result<Self, ScheduledProductError> {
        use crate::cashflows::coupons::{FixingWindow, MultiResetCoupon, Reset};
        validate(self)?;
        if resets_per_coupon == 0 {
            return Err(ScheduledProductError::ResetsPerCoupon);
        }
        let mut payments = Vec::new();
        for group in self.coupons().chunks(resets_per_coupon) {
            let (C::Ibor(first), C::Ibor(last)) = (&group[0], &group[group.len() - 1]) else {
                return Err(ScheduledProductError::NotIborResetPeriods);
            };
            let mut resets = Vec::new();
            for period in group {
                let C::Ibor(c) = period else {
                    return Err(ScheduledProductError::NotIborResetPeriods);
                };
                if c.index != first.index
                    || c.day_count != first.day_count
                    || c.notional != first.notional
                    || c.gearing != first.gearing
                    || c.spread != first.spread
                    || c.interpolation.is_some()
                    || c.payoff.is_some()
                {
                    return Err(ScheduledProductError::ResetTermsDiffer);
                }
                resets.push(Reset {
                    accrual_start: c.accrual_start,
                    accrual_end: c.accrual_end,
                    tau: c.accrual,
                    fixing_date: c.fixing_date.unwrap_or(c.accrual_start),
                    window: c.fixing_window.unwrap_or(FixingWindow {
                        start: c.accrual_start,
                        end: c.accrual_end,
                        tau: c.accrual,
                    }),
                });
            }
            payments.push(C::MultiReset(MultiResetCoupon {
                accrual_start: first.accrual_start,
                accrual_end: last.accrual_end,
                payment_date: last.payment_date,
                payment_ordinal: last.payment_ordinal,
                index: first.index.clone(),
                notional: first.notional,
                currency: first.currency,
                day_count: first.day_count,
                gearing: first.gearing,
                spread: first.spread,
                accrual: first
                    .day_count
                    .year_fraction(first.accrual_start, last.accrual_end),
                method: compounding,
                resets,
                stub: None,
            }));
        }
        Ok(Self::new(payments, self.direction()))
    }
}

impl AnyInstrument {
    /// CMS bond settlement on an explicit date. Prices and accrued interest
    /// are per 100 outstanding, excluding payments on the settlement date.
    /// # Errors
    /// Requires a live CMS note and all its projection and volatility inputs.
    pub fn cms_bond_settlement(
        &self,
        market: &crate::MarketContext,
        settlement: Date,
        basis: crate::YieldBasis,
        clean_price: Option<f64>,
        yield_quote: Option<f64>,
    ) -> Result<crate::market::frame::Records, crate::PricingError> {
        if !matches!(self,Self::StructuredNote(n) if n.coupons.coupons().iter().any(|c|matches!(c,C::Cms(_))) && n.coupons.coupons().iter().all(|c| matches!(c,C::Cms(_)|C::Redemption(_))))
        {
            return Err(crate::PricingError::UnsupportedForProduct {
                entry_point: "cms_bond_settlement",
                product: "expected a CMS bond",
            });
        }
        self.bond_settlement(market, settlement, basis, clean_price, yield_quote)
    }

    /// Settlement date, outstanding principal and adjacent payment dates, even after expiry.
    /// # Errors
    /// Requires a generic bond and its registered calendar.
    pub fn bond_status(
        &self,
        trade_date: Date,
    ) -> Result<crate::market::frame::Records, ScheduledProductError> {
        use crate::market::frame::{Column, Records};
        let Self::StructuredNote(n) = self else {
            return Err(ScheduledProductError::NotAGenericBond);
        };
        let t = n
            .bond_terms
            .as_ref()
            .ok_or(ScheduledProductError::NotAGenericBond)?;
        let Ok(AnyTemplate::Vanilla(template)) = crate::template(&t.template) else {
            return Err(ScheduledProductError::UnknownBondTemplate);
        };
        let issue = t.issue.and_then(crate::dates::from_ordinal);
        let date = template
            .calendar
            .add_business_days(trade_date, i64::from(t.settlement_days));
        let date = issue.map_or(date, |d| date.max(d));
        let flows = n.coupons.coupons();
        let next = flows.iter().find(|c| c.payment_date() > date);
        let prev = flows.iter().rev().find(|c| c.payment_date() <= date);
        let notional = if date >= n.maturity {
            0.
        } else if t.inferred {
            flows
                .iter()
                .find(|c| c.payment_date() > date && c.accrual_start().is_some())
                .map_or(0., C::notional)
        } else {
            n.face
        };
        let rate = |c: Option<&C>| c.and_then(C::contract_rate).unwrap_or(f64::NAN);
        Ok(Records::new(vec![
            ("issue_date", Column::Date(vec![issue])),
            ("maturity", Column::Date(vec![Some(n.maturity)])),
            ("settlement", Column::Date(vec![Some(date)])),
            ("outstanding", Column::Number(vec![notional])),
            (
                "is_tradable",
                Column::Number(vec![f64::from(notional > 0.)]),
            ),
            (
                "is_expired",
                Column::Number(vec![f64::from(
                    flows.last().is_none_or(|x| x.payment_date() <= trade_date),
                )]),
            ),
            (
                "previous_payment",
                Column::Date(vec![prev.map(C::payment_date)]),
            ),
            (
                "next_payment",
                Column::Date(vec![next.map(C::payment_date)]),
            ),
            (
                "previous_coupon_rate",
                Column::Number(vec![rate(
                    flows
                        .iter()
                        .rev()
                        .find(|c| c.payment_date() <= date && c.accrual_start().is_some()),
                )]),
            ),
            (
                "next_coupon_rate",
                Column::Number(vec![rate(
                    flows
                        .iter()
                        .find(|c| c.payment_date() > date && c.accrual_start().is_some()),
                )]),
            ),
        ]))
    }

    /// Project remaining payments, then price or invert a quote per 100 outstanding.
    /// # Errors
    /// Requires an unmarked live bond with valid settlement and quote inputs.
    #[allow(clippy::too_many_lines)]
    pub fn bond_settlement(
        &self,
        market: &crate::MarketContext,
        settlement: Date,
        basis: crate::YieldBasis,
        clean_price: Option<f64>,
        yield_quote: Option<f64>,
    ) -> Result<crate::market::frame::Records, crate::PricingError> {
        use crate::curves::discount::YieldCurve;
        use crate::market::frame::{Column, Records};
        use crate::{PricingError, PricingRiskFactors};
        let invalid = |detail: &str| PricingError::MalformedDeclaration {
            product: "bond",
            detail: detail.into(),
        };
        let Self::StructuredNote(note) = self else {
            return Err(invalid("expected bond"));
        };
        if note.issuer.is_some() || note.security_spread.is_some() {
            return Err(invalid("expected unmarked bond"));
        }
        market.priced(&self.risk_factors()?, |v| {
            if settlement < v.as_of || settlement >= note.maturity {
                return Err(invalid(
                    "settlement must be on or after valuation and before maturity",
                ));
            }
            if clean_price.is_some() && yield_quote.is_some() {
                return Err(invalid("supply clean_price or yield_, not both"));
            }
            if clean_price.or(yield_quote).is_some_and(|q| !q.is_finite()) {
                return Err(invalid("expected a finite price or yield"));
            }
            let mut flows = Vec::new();
            let mut pv = 0.0;
            let mut accrued = 0.0;
            let mut face = None;
            let mut ex = None;
            if let Some(t) = &note.bond_terms {
                if t.issue
                    .is_some_and(|d| d > crate::dates::ordinal(settlement))
                {
                    return Err(invalid("settlement precedes issue"));
                }
                if !t.inferred {
                    face = Some(note.face);
                }
                if t.ex_days > 0 {
                    let Ok(AnyTemplate::Vanilla(template)) = crate::template(&t.template) else {
                        return Err(invalid("unknown calendar"));
                    };
                    ex = Some((template.calendar, t.ex_days));
                }
            }
            for flow in note.coupons.coupons() {
                if flow.payment_date() <= settlement {
                    continue;
                }
                let amount = flow.project_with(v, &v.fixings, v.as_of)?.amount;
                if let (Some(start), Some(end), Some(dc)) =
                    (flow.accrual_start(), flow.accrual_end(), flow.day_count())
                {
                    face.get_or_insert(flow.notional());
                    if settlement > start {
                        let fraction =
                            dc.year_fraction(start, settlement.min(end)) / flow.year_fraction();
                        accrued += if matches!(flow, C::Fixed(_))
                            && note
                                .bond_terms
                                .as_ref()
                                .is_some_and(|t| t.compounds_per_year > 0)
                        {
                            flow.notional()
                                * ((amount / flow.notional()).ln_1p() * fraction).exp_m1()
                        } else {
                            amount * fraction
                        };
                    }
                    if ex.as_ref().is_some_and(|(cal, n)| {
                        cal.add_business_days(flow.payment_date(), -i64::from(*n)) <= settlement
                    }) {
                        accrued -= amount;
                        continue;
                    }
                }
                let time = basis
                    .day_count
                    .unwrap_or(crate::DayCountFraction::Act365Fixed)
                    .year_fraction(settlement, flow.payment_date());
                flows.push((time, amount));
                pv += v.disc.discount(flow.payment_date())? * amount;
            }
            let face = face.ok_or_else(|| invalid("no outstanding face"))?;
            let model_dirty = pv / v.disc.discount(settlement)? * 100.0 / face;
            let interest = accrued * 100.0 / face;
            let dirty = match (clean_price, yield_quote) {
                (Some(clean), _) => clean + interest,
                (_, Some(y)) => {
                    crate::instruments::bonds::dirty_price_of_flows(&flows, y, basis) * 100.0 / face
                }
                _ => model_dirty,
            };
            if !dirty.is_finite() || dirty <= 0.0 {
                return Err(invalid("invalid dirty price under the yield convention"));
            }
            let settlement_value = dirty * face / 100.0;
            let y = match yield_quote {
                Some(y) => y,
                None => {
                    crate::instruments::bonds::yield_solve_of_flows(
                        &flows,
                        0.03,
                        settlement_value,
                        basis,
                    )
                    .map_err(|_| invalid("could not solve yield for projected cashflows"))?
                    .value
                }
            };
            Ok(Records::new(vec![
                ("yield", Column::Number(vec![y])),
                ("model_dirty_price", Column::Number(vec![model_dirty])),
                ("settlement", Column::Date(vec![Some(settlement)])),
                ("outstanding", Column::Number(vec![face])),
                ("settlement_value", Column::Number(vec![settlement_value])),
                ("accrued", Column::Number(vec![interest])),
                ("dirty_price", Column::Number(vec![dirty])),
                ("clean_price", Column::Number(vec![dirty - interest])),
            ]))
        })
    }
}

crate::error::refusals! {
    /// Why explicitly scheduled legs do not make the product asked for.
    pub enum ScheduledProductError {
        PeriodsNotConsecutive => "coupon periods must be consecutive with ordered payments",
        CpiTermsDiffer => "CPI terms must agree across the leg",
        CouponTerms => "each coupon needs the leg currency and positive finite notional and accrual",
        ExerciseOffAccrualStart => "each exercise must enter a common remaining accrual start",
        EmptyBond => "empty bond",
        ExerciseNeedsPlainCoupons => "exercise requires plain fixed and IBOR coupons on the template index",
        NotACurrencyIrsTemplate => "expected a currency IRS template",
        NoFloatingIndex => "expected a floating index",
        NotAGenericBond => "expected a generic bond",
        NotADeliverablePerCouponLeg => "expected a nonempty deliverable leg paying each coupon",
        NotANonstandardSwap => "expected a nonstandard fixed/IBOR swap",
        NotATenorBasisTemplate => "expected a tenor basis template",
        CmsCouponsOffTemplateProjection => "expected CMS coupons on the template projection",
        NotCmsCoupons => "expected CMS coupons",
        FundingNotConstantIbor => "expected constant-notional IBOR funding",
        NotCpiCoupons => "expected CPI coupons",
        NotFixedAndIborCoupons => "expected fixed and IBOR coupons",
        NotFixedAndMultipleResetCoupons => "expected fixed and multiple-reset coupons",
        NotIborResetPeriods => "expected IBOR reset periods",
        DirectionsOrCurrency => "expected opposite directions and one currency",
        BondPayments => "expected valid received payments after issue, with explicit face for supplied principal",
        FloatingOffBasisTemplate => "floating coupons must match the basis template",
        FundingOffSwapTemplate => "funding coupons must match the swap template index and currency",
        ResetTermsDiffer => "IBOR resets in one payment must share terms and have no options or interpolation",
        CompoundingBase => "invalid compounding base",
        ScheduledCouponTerms => "invalid scheduled coupon terms",
        LegsDirectionsOrCurrency => "legs must have opposite directions and one currency",
        MaturityBeforeLastPayment => "maturity precedes last payment",
        RebatePerExercise => "one finite rebate is required per exercise date",
        Redemption => "redemption must be a positive fraction of face",
        ResetsPerCoupon => "resets_per_coupon must be positive",
        PrincipalExchangesSupplied => "supply coupons without principal exchanges",
        UnknownBondTemplate => "unknown bond template",
        NotAFixedIborTemplate => "use a fixed versus IBOR swap template",
        CpiIndexOffCurrency => "use a registered CPI index matching the payment currency",
        NotAnIborTemplate => "use an IBOR swap template",
        NotionalProfile => "use constant face for a bullet or nonincreasing notionals for amortization",
        NotANonstandardSwaption => "expected a nonstandard swaption",
        NoTerminationPayments => "missing termination payments",
        NotASingleCmsIndex => "expected a single CMS index",
        CmsBondPaysCoupons => "a CMS bond must receive its coupons",
        FaceOrCashflows => "invalid face or cashflows",
        NonstandardSwap => "invalid nonstandard swap",
        MultipleResetSwap => "invalid multiple-reset swap",
        ExerciseDates => "expected strictly increasing exercise dates before maturity",
        CmsIndex => "invalid CMS index",
        CmsFixingWindow => "invalid CMS fixing window",
    }
}
