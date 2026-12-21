//! `SettlementLag` — the single "advance a lag, then settle" primitive.
//!
//! A settlement lag advances a starting date by `n` units on one calendar and
//! then rolls the result under an ordinary business-day convention: onto a
//! business day of that calendar, or, when a settlement calendar is given, onto
//! a day that is a business day of both. It is the one authority for value-date
//! arithmetic: FX index value dates and single-currency swap spot dates both
//! route through it. A calendar answers for one axis only; the second calendar
//! is an argument of the lag, never part of a calendar.

use std::sync::Arc;

use jiff::civil::Date;

use super::Calendar;
use crate::statics::conventions::{BusinessDayConvention, DayType};

/// "Advance `n` [`DayType`]s on `business`, then settle."
///
/// When `settlement` is `None` the result is rolled onto a business day of
/// `business`. When it is `Some`, the result is rolled onto a day that is a
/// business day of both calendars, while the count itself follows `business`
/// alone — a settlement-calendar holiday is rolled past, never counted.
#[derive(Clone)]
pub struct SettlementLag {
    /// The lag length (`T+n`). May be negative for a backward lag.
    pub n: i32,
    /// Whether the lag counts business or calendar days.
    pub unit: DayType,
    /// The calendar the lag is counted on.
    pub business: Arc<dyn Calendar>,
    /// The settlement calendar, if any. `None` settles on `business` alone.
    pub settlement: Option<Arc<dyn Calendar>>,
    /// How the settled date is rolled over the days good on both calendars.
    pub convention: BusinessDayConvention,
}

impl SettlementLag {
    /// A lag counted in business days that settles on the calendar it counts on.
    pub fn business_days(
        n: i32,
        business: Arc<dyn Calendar>,
        business_day_convention: BusinessDayConvention,
    ) -> Self {
        SettlementLag {
            n,
            unit: DayType::Business,
            business,
            settlement: None,
            convention: business_day_convention,
        }
    }

    /// A lag that settles onto a day good on both `business` and `settlement`.
    #[must_use]
    pub fn with_settlement(
        n: i32,
        unit: DayType,
        business: Arc<dyn Calendar>,
        settlement: Arc<dyn Calendar>,
        business_day_convention: BusinessDayConvention,
    ) -> Self {
        SettlementLag {
            n,
            unit,
            business,
            settlement: Some(settlement),
            convention: business_day_convention,
        }
    }

    /// Advances `from` by the lag and settles the result.
    pub fn apply(&self, from: Date) -> Date {
        apply_lag(
            self.n,
            self.unit,
            &*self.business,
            self.settlement.as_deref(),
            self.convention,
            from,
        )
    }
}

/// [`SettlementLag::apply`] over borrowed calendars, for a caller that holds
/// the lag's parts and would otherwise clone them into one per call.
pub(crate) fn apply_lag(
    n: i32,
    unit: DayType,
    business: &dyn Calendar,
    settlement: Option<&dyn Calendar>,
    business_day_convention: BusinessDayConvention,
    from: Date,
) -> Date {
    let advanced = match unit {
        DayType::Business => business.add_business_days(from, i64::from(n)),
        DayType::Calendar => add_calendar_days(from, i64::from(n)),
    };
    match settlement {
        None => business.adjust(advanced, business_day_convention),
        Some(settle) => Both(business, settle).adjust(advanced, business_day_convention),
    }
}

/// The days good on both calendars, read as one for the settle roll only. A
/// per-call view, so the roll builds no holiday grid; private, so no caller
/// holds a calendar answering for two.
struct Both<'a>(&'a dyn Calendar, &'a dyn Calendar);

impl Calendar for Both<'_> {
    fn is_weekend(&self, date: Date) -> bool {
        self.0.is_weekend(date)
    }

    fn is_holiday(&self, date: Date) -> bool {
        self.0.is_holiday(date) || !self.1.is_business_day(date)
    }

    fn is_business_day(&self, date: Date) -> bool {
        self.0.is_business_day(date) && self.1.is_business_day(date)
    }
}

/// Adds `n` calendar days to `date` (negative subtracts).
fn add_calendar_days(date: Date, n: i64) -> Date {
    date + jiff::Span::new().days(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::calendars::{WeekendsOnly, lookup};

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn business_day_lag_counts_on_the_business_calendar() {
        // Counted on EUTA, settled against USNY: T+2 from Mon 2024-06-03 over a
        // clean week = Wed 2024-06-05.
        let lag = SettlementLag::with_settlement(
            2,
            DayType::Business,
            lookup("EUTA").unwrap(),
            lookup("USNY").unwrap(),
            BusinessDayConvention::Following,
        );
        assert_eq!(lag.apply(d(2024, 6, 3)), d(2024, 6, 5));
    }

    #[test]
    fn a_settlement_holiday_is_rolled_past_not_counted() {
        // Counted on GBLO from Wed 2026-07-01: T+2 is Fri 2026-07-03, a London
        // business day and the observed US Independence Day, so it settles on
        // Mon 2026-07-06. The count skips nothing for New York.
        let gblo = lookup("GBLO").unwrap();
        let usny = lookup("USNY").unwrap();
        assert!(gblo.is_business_day(d(2026, 7, 3)) && !usny.is_business_day(d(2026, 7, 3)));
        let lag = SettlementLag::with_settlement(
            2,
            DayType::Business,
            gblo.clone(),
            usny,
            BusinessDayConvention::Following,
        );
        assert_eq!(lag.apply(d(2026, 7, 1)), d(2026, 7, 6));
        assert_eq!(gblo.add_business_days(d(2026, 7, 1), 2), d(2026, 7, 3));
    }

    #[test]
    fn calendar_day_lag_offsets_then_settles() {
        // +2 calendar days from Thu 2024-06-06 lands on Sat 2024-06-08, then
        // settles forward to Mon 2024-06-10.
        let cal: Arc<dyn Calendar> = Arc::new(WeekendsOnly);
        let lag = SettlementLag::with_settlement(
            2,
            DayType::Calendar,
            cal.clone(),
            cal,
            BusinessDayConvention::Following,
        );
        assert_eq!(lag.apply(d(2024, 6, 6)), d(2024, 6, 10));
    }

    #[test]
    fn no_settlement_equals_plain_business_advance() {
        let cal: Arc<dyn Calendar> = Arc::new(WeekendsOnly);
        let lag = SettlementLag::business_days(3, cal.clone(), BusinessDayConvention::Following);
        // n > 0 lands on a business day, so the settle is a no-op: equals
        // add_business_days.
        assert_eq!(
            lag.apply(d(2024, 6, 3)),
            cal.add_business_days(d(2024, 6, 3), 3)
        );
    }

    #[test]
    fn none_and_self_settlement_agree() {
        let cal: Arc<dyn Calendar> = Arc::new(WeekendsOnly);
        let none = SettlementLag::business_days(0, cal.clone(), BusinessDayConvention::Following);
        let selfsettle = SettlementLag::with_settlement(
            0,
            DayType::Business,
            cal.clone(),
            cal,
            BusinessDayConvention::Following,
        );
        for start in [d(2024, 6, 6), d(2024, 6, 7), d(2024, 6, 8), d(2024, 6, 10)] {
            assert_eq!(none.apply(start), selfsettle.apply(start));
        }
    }

    #[test]
    fn zero_lag_still_settles() {
        // Zero business-day lag on a Saturday still rolls to the next good day.
        let cal: Arc<dyn Calendar> = Arc::new(WeekendsOnly);
        let lag = SettlementLag::business_days(0, cal, BusinessDayConvention::Following);
        assert_eq!(lag.apply(d(2024, 6, 8)), d(2024, 6, 10)); // Sat -> Mon
    }

    #[test]
    fn modified_following_stays_within_month() {
        // A calendar-day lag landing near month end, settled ModifiedFollowing,
        // must not cross into the next month.
        let cal: Arc<dyn Calendar> = Arc::new(WeekendsOnly);
        let lag = SettlementLag::with_settlement(
            0,
            DayType::Calendar,
            cal.clone(),
            cal,
            BusinessDayConvention::ModifiedFollowing,
        );
        // Sat 2024-08-31 → Following would cross to Sep, so it rolls back to Fri
        // 2024-08-30.
        assert_eq!(lag.apply(d(2024, 8, 31)), d(2024, 8, 30));
    }
}
