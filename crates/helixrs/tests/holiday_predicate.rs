//! `is_holiday` means one thing, and `is_business_day` is independent of it.
//!
//! # The one reading
//!
//! Five `Calendar` impls answer the same predicate: *closed beyond the
//! weekend*, so a Saturday is not a holiday. `is_holiday` is public vocabulary
//! and crosses to Python, so two calendars over the *same* closures must give
//! the same answer; reading it as *not a business day* would split them on
//! roughly 104 days a year.
//!
//! # Why the fixture is `"GBLO,WEEKDAYS"` and not `"GBLO,EUTA"`
//!
//! To compare two *implementations* the closures have to be identical, or the
//! comparison measures a data difference instead. `WEEKDAYS` closes only weekends, so
//! `"GBLO,WEEKDAYS"` is a `JointCalendar` carrying exactly `"GBLO"`'s closures.
//! `"GBLO,EUTA"` is the wrong pair — EUTA has 59 closures GBLO does not, and
//! those would swamp the signal.
//!
//! # The load-bearing test
//!
//! [`the_business_day_classification_matches_its_fingerprint`]. Every price in
//! the library goes through `is_business_day`, so it must not depend on the
//! neighbouring predicate. It is asserted against a pinned fingerprint, not
//! against a re-derivation of the code being tested.

use crate::common::d;
use std::collections::HashSet;
use std::sync::Arc;

use helixrs::statics::calendars::lookup;
use helixrs::{Calendar, DataCalendar};
use jiff::civil::{Date, Weekday};

fn resolve(expression: &str) -> Arc<dyn Calendar> {
    lookup(expression).expect("registered")
}

fn sweep_start() -> Date {
    d(1995, 1, 1)
}
fn sweep_end() -> Date {
    d(2110, 12, 31)
}

const WEEKEND: [bool; 7] = [false, false, false, false, false, true, true];

/// An ordinary Saturday: no jurisdiction in the registry lists a closure on it.
fn plain_saturday() -> Date {
    let day = d(2026, 5, 30);
    assert_eq!(
        day.weekday(),
        Weekday::Saturday,
        "fixture must be a Saturday"
    );
    day
}

// --- the reading -------------------------------------------------------------

#[test]
fn a_weekend_day_is_not_a_holiday() {
    let saturday = plain_saturday();
    // One case per impl the disagreement spanned.
    let data = lookup("GBLO").expect("registered");
    let joint = lookup("GBLO,WEEKDAYS").expect("registered");
    let weekends_only = lookup("WEEKDAYS").expect("reserved");
    let built: Arc<dyn Calendar> = Arc::new(DataCalendar::new("MYMKT", HashSet::new(), WEEKEND));

    for (label, cal) in [
        ("GBLO (DataCalendar)", &data),
        ("GBLO,WEEKDAYS (Joint)", &joint),
        ("WEEKDAYS (WeekendsOnly)", &weekends_only),
        ("constructed", &built),
    ] {
        assert!(cal.is_weekend(saturday), "{label}: fixture is a weekend");
        assert!(
            !cal.is_business_day(saturday),
            "{label}: a weekend is not a business day"
        );
        assert!(
            !cal.is_holiday(saturday),
            "{label}: a weekend carrying no listed closure is not a holiday"
        );
    }
}

#[test]
fn a_listed_closure_is_a_holiday_whatever_answers() {
    // Christmas Day 2026 is a Friday, and every one of these closes on it.
    let christmas = d(2026, 12, 25);
    assert_eq!(
        christmas.weekday(),
        Weekday::Friday,
        "fixture must be a weekday"
    );
    for expression in ["GBLO", "GBLO,WEEKDAYS", "GBLO,EUTA"] {
        let cal = resolve(expression);
        assert!(cal.is_holiday(christmas), "{expression}");
        assert!(!cal.is_business_day(christmas), "{expression}");
        assert!(!cal.is_weekend(christmas), "{expression}");
    }
    // And a constructed calendar's own listed date.
    let listed = d(2026, 3, 17);
    let built = DataCalendar::new("MYMKT", [listed].into_iter().collect(), WEEKEND);
    assert!(built.is_holiday(listed));
}

#[test]
fn a_listed_closure_on_a_weekend_is_not_a_holiday_either() {
    // The edge a random-scatter test found. "Beyond the weekend" has to mean
    // something for a date the weekend already closed: the listing adds nothing
    // observable there, so the answer is no. This is not a free choice -- it is
    // what `JointCalendar::is_holiday` and `holidays` with weekends excluded
    // both already say, each being `!is_business_day && !is_weekend`.
    let saturday = plain_saturday();
    let monday = saturday
        .tomorrow()
        .ok()
        .and_then(|d| d.tomorrow().ok())
        .expect("Monday");
    assert_eq!(monday.weekday(), Weekday::Monday);

    let listed: HashSet<Date> = [saturday, monday].into_iter().collect();
    let cal = DataCalendar::new("SCATTER", listed, WEEKEND);

    // Both are closed...
    assert!(!cal.is_business_day(saturday));
    assert!(!cal.is_business_day(monday));
    // ...but only the weekday is closed for a reason beyond the weekend.
    assert!(!cal.is_holiday(saturday));
    assert!(cal.is_holiday(monday));

    // And the listing agrees, which is the property that keeps the two from
    // drifting into separate notions of a holiday.
    let from_list: HashSet<Date> = cal.holidays(saturday, monday, false).into_iter().collect();
    assert_eq!(from_list, [monday].into_iter().collect::<HashSet<_>>());
}

#[test]
fn two_impls_over_the_same_closures_now_agree() {
    // The disagreement itself, measured. `"GBLO,WEEKDAYS"` carries exactly `"GBLO"`'s
    // closures, so any difference here is the implementations differing.
    let data = lookup("GBLO").expect("registered");
    let joint = lookup("GBLO,WEEKDAYS").expect("registered");

    let (mut holiday, mut business, mut weekend) = (0u32, 0u32, 0u32);
    let mut first: Option<Date> = None;
    let mut day = sweep_start();
    while day <= sweep_end() {
        if data.is_holiday(day) != joint.is_holiday(day) {
            holiday += 1;
            first.get_or_insert(day);
        }
        if data.is_business_day(day) != joint.is_business_day(day) {
            business += 1;
        }
        if data.is_weekend(day) != joint.is_weekend(day) {
            weekend += 1;
        }
        day = day.tomorrow().expect("sweep stays in range");
    }
    assert_eq!(business, 0, "the fixture must carry identical closures");
    assert_eq!(weekend, 0, "the fixture must carry identical weekends");
    assert_eq!(
        holiday, 0,
        "two impls over one closure set disagree about {holiday} days, first {first:?} \
         -- this was 12,105 before the predicate was settled"
    );
}

#[test]
fn beyond_the_horizon_there_is_no_holiday_to_report() {
    // Past the generated horizon a calendar has no holiday data, so it reports no
    // closure -- while still classifying the weekend as a non-business day, which
    // is `is_business_day`'s documented degradation and is unchanged.
    let cal = lookup("GBLO").expect("registered");
    let mut saturday = d(2150, 1, 1);
    while saturday.weekday() != Weekday::Saturday {
        saturday = saturday.tomorrow().expect("in range");
    }
    assert!(cal.is_weekend(saturday));
    assert!(
        !cal.is_business_day(saturday),
        "still closed on the weekend rule"
    );
    assert!(
        !cal.is_holiday(saturday),
        "but there is no listed closure out here"
    );

    // A weekday past the horizon is open and is not a holiday either.
    let weekday = saturday
        .tomorrow()
        .ok()
        .and_then(|d| d.tomorrow().ok())
        .expect("Monday");
    assert_eq!(weekday.weekday(), Weekday::Monday);
    assert!(cal.is_business_day(weekday));
    assert!(!cal.is_holiday(weekday));
}

#[test]
fn the_listing_and_the_predicate_select_the_same_dates() {
    // `holidays` filters on `is_business_day`/`is_weekend` and never calls
    // `is_holiday`, so the two could drift apart without anything noticing.
    let (from, to) = (d(2024, 1, 1), d(2030, 12, 31));
    for expression in ["GBLO", "GBLO,WEEKDAYS", "GBLO,EUTA", "WEEKDAYS"] {
        let cal = resolve(expression);
        let listed: HashSet<Date> = cal.holidays(from, to, false).into_iter().collect();

        let mut by_predicate = HashSet::new();
        let mut day = from;
        while day <= to {
            if cal.is_holiday(day) {
                by_predicate.insert(day);
            }
            day = day.tomorrow().expect("in range");
        }
        assert_eq!(
            listed, by_predicate,
            "{expression}: the listing and the predicate must mean one thing"
        );
    }
}

// --- the guard that no price moved -------------------------------------------

/// The bit-packed `is_business_day` classification over the sweep, digested.
///
/// Packing then hashing rather than comparing lists keeps the expected value a
/// single literal that can be pinned from one run.
fn business_day_fingerprint(cal: &dyn Calendar) -> (u32, u64) {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut byte = 0u8;
    let mut bit = 0u32;
    let mut count = 0u32;
    let fold = |b: u8, hash: &mut u64| {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    };
    let mut day = sweep_start();
    while day <= sweep_end() {
        if cal.is_business_day(day) {
            byte |= 1 << bit;
            count += 1;
        }
        bit += 1;
        if bit == 8 {
            fold(byte, &mut hash);
            byte = 0;
            bit = 0;
        }
        day = day.tomorrow().expect("sweep stays in range");
    }
    if bit > 0 {
        fold(byte, &mut hash);
    }
    (count, hash)
}

#[test]
fn the_business_day_classification_matches_its_fingerprint() {
    // Every price goes through `is_business_day`, so this is the assertion
    // that the meaning of `DataCalendar::is_holiday` is confined to that
    // neighbouring predicate.
    //
    // `DataCalendar::is_business_day` reads the grid directly and never consults
    // `is_holiday`, which is why it is safe -- but that is an argument, and this
    // is a measurement.
    //
    // The sweep runs to 2110, and the tables hold holidays past 2100.
    for (expression, days, digest) in [
        ("GBLO", 29_369u32, 0x1d5c_bd96_6096_37adu64),
        ("GBLO,EUTA", 29_304, 0xfb64_fa9d_60bf_f5f9),
    ] {
        let cal = resolve(expression);
        assert_eq!(
            business_day_fingerprint(cal.as_ref()),
            (days, digest),
            "{expression}: the business-day classification moved"
        );
    }
}
