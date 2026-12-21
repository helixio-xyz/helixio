//! A zero-coupon inflation cap or floor: one option on a price index's growth
//! over the trade's life.
//!
//! At maturity `T` it pays `N·max(ω(I(T)/I(T0) − (1+k)^τ), 0)` — `ω` one for
//! a cap, minus one for a floor, `k` the annualised zero-coupon strike and `τ`
//! the day count from the base date to maturity, the year fraction a
//! [`ZeroCouponInflationSwap`] on the same dates compounds its fixed rate over.
//! Both levels are observed as the swap observes them, so
//! a cap less a floor at `k` is the swap paying `k`, by construction.
//!
//! The option is Black-76 on the forward index ratio for a lognormal
//! [`CpiVolSurface`], Bachelier on it for a normal one (see
//! [`crate::marketdata::inflation_vol`]).
//!
//! [`ZeroCouponInflationSwap`]: crate::instruments::rates::ZeroCouponInflationSwap
//! [`CpiVolSurface`]: crate::marketdata::inflation_vol::CpiVolSurface

use jiff::civil::Date;

use crate::instruments::cap_floor::{CapFloorError, CapFloorKind};
use crate::market::context::CollateralSpec;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// A zero-coupon inflation cap or floor on a price index.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ZeroCouponInflationCapFloor {
    /// The currency the option pays in.
    pub currency: Currency,
    /// The price index, by registry code.
    pub index: String,
    /// The discounting the option is priced on.
    pub collateral: CollateralSpec,
    /// The base date: the flow date whose lagged observation is the ratio's
    /// denominator, and where the strike's compounding starts.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub base_date: Date,
    /// Maturity: the flow date whose lagged observation is the numerator, and
    /// the payment date before [`payment`](Self::payment) rolls it.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// The notional.
    pub notional: f64,
    /// The annualised zero-coupon strike `k`, as a decimal.
    pub strike: f64,
    /// Cap or floor.
    pub kind: CapFloorKind,
    /// The day count `τ` in `(1+k)^τ` is measured on.
    pub day_count: DayCountFraction,
    /// The indexation lag, in whole months.
    pub lag_months: u32,
    /// How the maturity rolls to the payment date. The index is still observed
    /// at the unadjusted maturity; only the payment and its discounting move.
    pub payment: crate::cashflows::legs::PaymentRule,
}

impl crate::instruments::Product for ZeroCouponInflationCapFloor {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // One option on an index ratio, scaled at valuation: no strip.
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.payment_date())
    }
}

/// The terms of a [`ZeroCouponInflationCapFloor`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug, PartialEq)]
pub struct ZeroCouponInflationCapFloorTerms {
    /// The currency the option pays in.
    pub currency: Currency,
    /// The price index observed.
    pub index: String,
    /// The date the indexation starts from.
    pub base_date: Date,
    /// The date the option matures.
    pub maturity: Date,
    /// The notional, in `currency`.
    pub notional: f64,
    /// The annualised strike rate, a decimal.
    pub strike: f64,
    /// Cap or floor.
    pub kind: CapFloorKind,
    /// The observation lag, in months.
    pub lag_months: u32,
}

impl ZeroCouponInflationCapFloor {
    /// A `kind` option on `index` from `base_date` to `maturity`, on
    /// `notional`, struck at the annualised rate `strike`, observing at
    /// `lag_months`, `τ` on ACT/365F.
    ///
    /// # Errors
    /// [`CapFloorError::NonFiniteStrike`] for a NaN or infinite strike;
    /// [`CapFloorError::StrikeNotAboveMinusOne`] for a strike at or below
    /// −100% (`(1+k)^τ` is then undefined);
    /// [`CapFloorError::EmptyStrip`] if `maturity` is not after `base_date`.
    pub fn new(terms: ZeroCouponInflationCapFloorTerms) -> Result<Self, CapFloorError> {
        let ZeroCouponInflationCapFloorTerms {
            currency,
            index,
            base_date,
            maturity,
            notional,
            strike,
            kind,
            lag_months,
        } = terms;
        if !strike.is_finite() {
            return Err(CapFloorError::NonFiniteStrike);
        }
        if strike <= -1.0 {
            return Err(CapFloorError::StrikeNotAboveMinusOne);
        }
        if maturity <= base_date {
            return Err(CapFloorError::EmptyStrip);
        }
        Ok(Self {
            currency,
            index,
            collateral: CollateralSpec::Currency(currency),
            base_date,
            maturity,
            notional,
            strike,
            kind,
            day_count: DayCountFraction::Act365Fixed,
            lag_months,
            payment: crate::cashflows::legs::PaymentRule::none(),
        })
    }

    /// This option paying on its maturity rolled on `calendar` under
    /// `convention`, as the zero-coupon swap on the same dates does. The
    /// index is still observed for the unadjusted maturity.
    #[must_use]
    pub fn with_payment_calendar(
        mut self,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        self.payment = crate::instruments::rates::rolled_payment(calendar, convention);
        self
    }

    /// The date the option pays: the maturity, rolled if a payment calendar is set.
    #[must_use]
    pub fn payment_date(&self) -> Date {
        self.payment.payment_date(self.maturity)
    }

    /// This option with `τ` measured on `day_count`.
    #[must_use]
    pub fn accruing(mut self, day_count: DayCountFraction) -> Self {
        self.day_count = day_count;
        self
    }

    /// `τ`, the day count from the base date to maturity.
    #[must_use]
    pub fn year_fraction(&self) -> f64 {
        self.day_count.year_fraction(self.base_date, self.maturity)
    }

    /// The strike on the index ratio, `(1+k)^τ`.
    #[must_use]
    pub fn ratio_strike(&self) -> f64 {
        (1.0 + self.strike).powf(self.year_fraction())
    }
}

#[cfg(test)]
mod tests {
    use super::ZeroCouponInflationCapFloor;
    use crate::instruments::cap_floor::{CapFloorError, CapFloorKind};
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid")
    }

    #[test]
    fn a_strike_compounds_over_the_life() {
        let usd = "USD".parse().expect("a currency");
        let cap = ZeroCouponInflationCapFloor::new(crate::ZeroCouponInflationCapFloorTerms {
            currency: usd,
            index: "US-CPI-U".into(),
            base_date: d(2026, 1, 1),
            maturity: d(2031, 1, 1),
            notional: 1.0,
            strike: 0.02,
            kind: CapFloorKind::Cap,
            lag_months: 3,
        })
        .expect("builds");
        let tau = 1826.0 / 365.0;
        assert!((cap.year_fraction() - tau).abs() < 1e-15);
        assert!((cap.ratio_strike() - 1.02_f64.powf(tau)).abs() < 1e-15);
    }

    #[test]
    fn a_malformed_trade_is_refused() {
        let usd = "USD".parse().expect("a currency");
        let build = |strike: f64, maturity| {
            ZeroCouponInflationCapFloor::new(crate::ZeroCouponInflationCapFloorTerms {
                currency: usd,
                index: "US-CPI-U".into(),
                base_date: d(2026, 1, 1),
                maturity,
                notional: 1.0,
                strike,
                kind: CapFloorKind::Floor,
                lag_months: 3,
            })
        };
        assert_eq!(
            build(f64::NAN, d(2030, 1, 1)),
            Err(CapFloorError::NonFiniteStrike)
        );
        assert_eq!(
            build(-1.0, d(2030, 1, 1)),
            Err(CapFloorError::StrikeNotAboveMinusOne)
        );
        assert_eq!(
            CapFloorError::StrikeNotAboveMinusOne.to_string(),
            "an annualised inflation strike must be above -100%"
        );
        assert_eq!(build(0.02, d(2026, 1, 1)), Err(CapFloorError::EmptyStrip));
    }
}
