//! Date adjustments threaded through leg resolution.
//!
//! Entirely passive and curve-free: these decide *when* a payment lands, never
//! how much it is. They are consumed once, when a schedule is compiled, so the
//! calendar walk does not run again per valuation.

use std::sync::Arc;

use jiff::civil::Date;

use crate::statics::calendars::{Calendar, add_period};
use crate::statics::conventions::{BusinessDayConvention, DayType};
use crate::statics::schedules::Schedule;
use crate::statics::time::period::{Period, PeriodUnit};

/// A payment-lag (or generic date) adjustment.
///
/// [`apply`](Self::apply) advances by `offset × unit` on the calendar and then
/// rolls by the convention. A zero business-day offset is the identity on a date
/// that is already a good business day, so "no lag" keeps the payment date equal
/// to the accrual end.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LagAdjustment {
    /// Signed offset length in `unit`s; negative looks back.
    pub offset: i32,
    /// The unit the offset is measured in.
    pub unit: DayType,
    /// The business-day convention applied after advancing.
    pub convention: BusinessDayConvention,
    /// The calendar the offset and convention roll against.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub calendar: Arc<dyn Calendar>,
}

impl std::fmt::Debug for LagAdjustment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LagAdjustment")
            .field("offset", &self.offset)
            .field("unit", &self.unit)
            .field("convention", &self.convention)
            .field("calendar", &self.calendar.name())
            .finish()
    }
}

impl PartialEq for LagAdjustment {
    fn eq(&self, other: &Self) -> bool {
        self.offset == other.offset
            && self.unit == other.unit
            && self.convention == other.convention
            && self.calendar.name() == other.calendar.name()
    }
}

impl LagAdjustment {
    /// A `T+offset` business-days lag against `(convention, calendar)`.
    #[must_use]
    pub fn business_days(
        offset: i32,
        convention: BusinessDayConvention,
        calendar: Arc<dyn Calendar>,
    ) -> Self {
        Self {
            offset,
            unit: DayType::Business,
            convention,
            calendar,
        }
    }

    /// Advances `date` by `offset × unit` on the calendar, then adjusts.
    ///
    /// For [`DayType::Business`] each counted step already lands on a
    /// business day, so no post-adjustment is needed; for calendar days the
    /// advanced date is rolled by the convention.
    #[must_use]
    pub fn apply(&self, date: Date) -> Date {
        match self.unit {
            DayType::Business => self
                .calendar
                .add_business_days(date, i64::from(self.offset)),
            DayType::Calendar => {
                let advanced = add_period(
                    date,
                    Period {
                        multiplier: self.offset,
                        unit: PeriodUnit::Day,
                    },
                );
                self.calendar.adjust(advanced, self.convention)
            }
        }
    }
}

/// The schedule's payment-date projection.
///
/// `Schedule` is a statics-layer type and this is an inherent method on it, but
/// the `impl` block lives here rather than beside [`ScheduleBuilder::build`](crate::statics::schedules::ScheduleBuilder::build):
/// [`LagAdjustment`] belongs to this layer, and writing the method in
/// `statics::schedules` would make the reference-data layer import the cashflow
/// layer above it. Split this way, callers still write `schedule.payment_dates(&lag)`
/// and the dependency edge points down, which is the direction the layering
/// allows.
impl Schedule {
    /// The payment date of every period, under a lag supplied at the call.
    ///
    /// One date per period, so this is one shorter than `Schedule::dates`.
    ///
    /// The schedule carries **no** payment lag of its own and stores nothing
    /// here. When a period pays is the coupon's business: two legs sharing one
    /// schedule may pay under different lags against different calendars, which
    /// a stored lag could not express. The lag is therefore handed in, and this
    /// is a projection over it rather than a property of the schedule.
    ///
    /// It routes through [`LagAdjustment::apply`] — the same operation a
    /// coupon's payment date is computed by — rather than a second walk, so a
    /// lag cannot mean one thing in a schedule and another in a leg. That is the
    /// discipline `RollConvention::apply` already holds between the schedule
    /// generator and a caller.
    ///
    /// A zero lag is the identity on a date that is already a good business day;
    /// a caller with no lag reads the accrual ends off `Schedule::periods`, which
    /// is what "no lag" means.
    #[must_use]
    pub fn payment_dates(&self, lag: &LagAdjustment) -> Vec<Date> {
        // Skip the first boundary: a period pays off its *end* date, and `n`
        // boundaries delimit `n - 1` periods.
        self.dates
            .iter()
            .skip(1)
            .map(|end| lag.apply(*end))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{LagAdjustment, Schedule};
    use crate::statics::calendars::center;
    use crate::statics::conventions::{BusinessDayConvention, DayType};
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    /// Four boundaries, so three periods — enough that a length confusion
    /// between boundaries and periods shows up.
    fn quarterly() -> Schedule {
        Schedule::from_dates(vec![
            d(2026, 1, 5),
            d(2026, 4, 6),
            d(2026, 7, 6),
            d(2026, 10, 5),
        ])
        .expect("well formed")
    }

    /// One payment date per *period*, not per boundary.
    #[test]
    fn the_projection_returns_one_date_per_period() {
        let schedule = quarterly();
        let lag = LagAdjustment::business_days(2, BusinessDayConvention::Following, center("USNY"));

        let paying = schedule.payment_dates(&lag);
        assert_eq!(paying.len(), schedule.dates.len() - 1);
        assert_eq!(paying.len(), schedule.periods().len());

        // Each payment date follows its own period's end, and the first
        // boundary — which ends no period — pays nothing.
        for ((_, end), pay) in schedule.periods().iter().zip(&paying) {
            assert!(pay >= end, "a period paid before it ended");
        }
        assert!(
            !paying.contains(&schedule.dates[0]),
            "the projection paid off the first boundary, which ends no period"
        );
    }

    /// A zero lag pays on the accrual end.
    #[test]
    fn a_zero_lag_pays_on_the_accrual_end() {
        // Every boundary here is a good business day, so a zero business-day
        // lag is the identity on each — which is what "no lag" has to mean.
        let schedule = quarterly();
        let lag = LagAdjustment::business_days(0, BusinessDayConvention::Following, center("USNY"));
        let ends: Vec<Date> = schedule.periods().iter().map(|(_, end)| *end).collect();
        assert_eq!(schedule.payment_dates(&lag), ends);
    }

    /// The schedule stores no lag: two different lags give two different
    /// answers, and the schedule is unchanged by having been asked.
    #[test]
    fn the_schedule_stores_no_lag() {
        let schedule = quarterly();
        let before = schedule.clone();

        let two = LagAdjustment::business_days(2, BusinessDayConvention::Following, center("USNY"));
        let five =
            LagAdjustment::business_days(5, BusinessDayConvention::Following, center("USNY"));

        let by_two = schedule.payment_dates(&two);
        let by_five = schedule.payment_dates(&five);

        assert_ne!(
            by_two, by_five,
            "the answer did not follow the lag it was given"
        );
        for (a, b) in by_two.iter().zip(&by_five) {
            assert!(b > a, "the longer lag did not pay later");
        }
        // Asking twice under the first lag gives the first answer again: no
        // state was carried from the second call.
        assert_eq!(schedule.payment_dates(&two), by_two);
        assert_eq!(schedule, before, "the projection mutated the schedule");
    }

    #[test]
    fn a_business_day_lag_steps_over_a_holiday() {
        let lag = LagAdjustment::business_days(1, BusinessDayConvention::Following, center("USNY"));
        // 2026-01-01 is New Year's Day; T+1 from 2025-12-31 lands on 2026-01-02.
        assert_eq!(lag.apply(d(2025, 12, 31)), d(2026, 1, 2));
    }

    #[test]
    fn a_calendar_day_lag_advances_then_rolls() {
        let lag = LagAdjustment {
            offset: 31,
            unit: DayType::Calendar,
            convention: BusinessDayConvention::Following,
            calendar: center("USNY"),
        };
        // 2026-05-04 + 31 days = 2026-06-04, already a business day.
        assert_eq!(lag.apply(d(2026, 5, 4)), d(2026, 6, 4));
    }

    #[test]
    fn a_negative_lag_looks_back() {
        let lag =
            LagAdjustment::business_days(-2, BusinessDayConvention::Preceding, center("USNY"));
        assert_eq!(lag.apply(d(2026, 1, 6)), d(2026, 1, 2));
    }
}
