//! A holiday past 2100 is a holiday.
//!
//! The generated tables run to 2198, the last full
//! year the source's own date range lets every calendar classify, so a
//! century bond's schedule rolls round a Christmas in 2150 as it does round
//! one in 2050.

use crate::common::d;

#[test]
fn a_christmas_past_2100_is_a_holiday() {
    for code in ["GBLO", "USNY", "EUTA"] {
        let cal = helixrs::statics::calendars::lookup(code).expect("a registered calendar");
        // Friday 25 December 2150.
        assert!(cal.is_holiday(d(2150, 12, 25)), "{code}");
        assert!(!cal.is_business_day(d(2150, 12, 25)), "{code}");
        assert!(cal.is_business_day(d(2150, 12, 24)), "{code}");
    }
}

#[test]
fn a_count_across_2100_includes_the_later_holidays() {
    let cal = helixrs::statics::calendars::lookup("GBLO").expect("a registered calendar");
    // 21 to 31 December 2150: nine weekdays, less Christmas and Boxing Day
    // (Friday 25th, Monday 28th in lieu).
    let days = cal.business_days_between(d(2150, 12, 21), d(2151, 1, 1));
    assert_eq!(days, 7);
}
