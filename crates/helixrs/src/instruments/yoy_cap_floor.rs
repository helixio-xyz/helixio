//! A year-on-year inflation cap or floor: a strip of options on a price
//! index's annual growth.
//!
//! Each period is a [`YoyInflationCoupon`] and each caplet (floorlet) is a
//! call (put) on its year-on-year rate `I(end)/I(start) − 1` — the same
//! optionlet a capped or floored YoY coupon composes its payoff from, so a cap
//! is the plain YoY leg less the leg capped at the strike, by construction.

use jiff::civil::Date;

use crate::cashflows::coupons::{AnyCoupon, Direction, YoyInflationCoupon};
use crate::cashflows::legs::Leg;
use crate::instruments::cap_floor::{CapFloorError, CapFloorKind};
use crate::market::context::CollateralSpec;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// A strip of year-on-year inflation caplets or floorlets on a price index.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct YoyInflationCapFloor {
    /// The strip's plain year-on-year coupons, received: what each option is
    /// written on.
    pub leg: Leg,
    /// The strike every optionlet is struck at, on the YoY rate.
    pub strike: f64,
    /// Cap or floor.
    pub kind: CapFloorKind,
    /// The currency the strip pays in.
    pub currency: Currency,
    /// The price index, by registry code.
    pub index: String,
    /// The observation lag, in whole months.
    pub lag_months: u32,
    /// The discounting the strip is priced on.
    pub collateral: CollateralSpec,
}

impl crate::instruments::Product for YoyInflationCapFloor {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&Leg>> {
        // What a cap pays is its optionlets, not the coupons they are
        // struck on.
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        self.leg.coupons().last().map(AnyCoupon::payment_date)
    }
}

/// The terms of a [`YoyInflationCapFloor`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug, PartialEq)]
pub struct YoyInflationCapFloorTerms {
    /// The currency the strip pays in.
    pub currency: Currency,
    /// The price index observed.
    pub index: String,
    /// The start of the first annual period.
    pub base_date: Date,
    /// The end of the last annual period.
    pub maturity: Date,
    /// The notional, in `currency`.
    pub notional: f64,
    /// The year-on-year strike rate, a decimal.
    pub strike: f64,
    /// Cap or floor.
    pub kind: CapFloorKind,
    /// The observation lag, in months.
    pub lag_months: u32,
}

impl YoyInflationCapFloor {
    /// A `kind` strip on `index` over annual periods from `base_date` up to
    /// and including `maturity`, on `notional`, struck at `strike`, observing
    /// at `lag_months` — the periods a [`YoyInflationSwap`] on the same
    /// dates generates: unadjusted, accruing ACT/365F, each paying on its end.
    ///
    /// [`YoyInflationSwap`]: crate::instruments::rates::YoyInflationSwap
    ///
    /// # Errors
    /// [`CapFloorError::NonFiniteStrike`] for a NaN or infinite strike;
    /// [`CapFloorError::EmptyStrip`] if `maturity` is not after `base_date`.
    pub fn new(terms: YoyInflationCapFloorTerms) -> Result<Self, CapFloorError> {
        let YoyInflationCapFloorTerms {
            currency,
            index,
            base_date,
            maturity,
            notional,
            strike,
            kind,
            lag_months,
        } = terms;
        let dates = crate::instruments::rates::YoyInflationSwap::new(
            currency, "", base_date, maturity, notional, 0.0, lag_months,
        )
        .dates;
        Self::from_dates(
            YoyInflationCapFloorTerms {
                currency,
                index,
                base_date,
                maturity,
                notional,
                strike,
                kind,
                lag_months,
            },
            &dates,
        )
    }

    /// A strip over caller-supplied boundaries: `n + 1` dates for `n`
    /// periods, each paying on its end, accruing ACT/365F. The boundaries
    /// are `dates`; the terms' `base_date` and `maturity` are not read.
    ///
    /// # Errors
    /// [`CapFloorError::NonFiniteStrike`] for a NaN or infinite strike;
    /// [`CapFloorError::EmptyStrip`] for fewer than two boundaries.
    pub fn from_dates(
        terms: YoyInflationCapFloorTerms,
        dates: &[Date],
    ) -> Result<Self, CapFloorError> {
        let YoyInflationCapFloorTerms {
            currency,
            index,
            notional,
            strike,
            kind,
            lag_months,
            ..
        } = terms;
        if !strike.is_finite() {
            return Err(CapFloorError::NonFiniteStrike);
        }
        let coupons: Vec<AnyCoupon> = dates
            .windows(2)
            .map(|w| {
                AnyCoupon::YoyInflation(YoyInflationCoupon::new(
                    w[0],
                    w[1],
                    w[1],
                    notional,
                    currency,
                    index.clone(),
                    lag_months,
                    DayCountFraction::Act365Fixed,
                ))
            })
            .collect();
        if coupons.is_empty() {
            return Err(CapFloorError::EmptyStrip);
        }
        Ok(Self {
            leg: Leg::new(coupons, Direction::Receive),
            strike,
            kind,
            currency,
            index,
            lag_months,
            collateral: CollateralSpec::Currency(currency),
        })
    }

    /// This strip with every period accruing on `day_count`.
    #[must_use]
    pub fn accruing(mut self, day_count: DayCountFraction) -> Self {
        let coupons: Vec<AnyCoupon> = self
            .leg
            .coupons()
            .iter()
            .map(|c| match c {
                AnyCoupon::YoyInflation(y) => AnyCoupon::YoyInflation(YoyInflationCoupon::new(
                    y.accrual_start,
                    y.accrual_end,
                    y.payment_date,
                    y.notional,
                    y.currency,
                    y.index.clone(),
                    y.lag_months,
                    day_count,
                )),
                other => other.clone(),
            })
            .collect();
        self.leg = Leg::new(coupons, Direction::Receive);
        self
    }

    /// This strip paying each period on its end rolled on `calendar` under
    /// `convention`, as the year-on-year swap on the same dates does; each
    /// optionlet still observes its unadjusted boundaries.
    #[must_use]
    pub fn with_payment_calendar(
        mut self,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        let rule = crate::instruments::rates::rolled_payment(calendar, convention);
        let coupons: Vec<AnyCoupon> = self
            .leg
            .coupons()
            .iter()
            .map(|c| match c {
                AnyCoupon::YoyInflation(y) => {
                    let mut rolled = y.clone();
                    rolled.payment_date = rule.payment_date(y.accrual_end);
                    rolled.payment_ordinal = crate::dates::ordinal(rolled.payment_date);
                    AnyCoupon::YoyInflation(rolled)
                }
                other => other.clone(),
            })
            .collect();
        self.leg = Leg::new(coupons, Direction::Receive);
        self
    }

    /// The notional the periods accrue on.
    #[must_use]
    pub fn notional(&self) -> f64 {
        self.leg.coupons().first().map_or(0.0, AnyCoupon::notional)
    }
}
