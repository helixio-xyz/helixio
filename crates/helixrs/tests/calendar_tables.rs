//! The NDF valuation centres and the shipped holiday tables.
//!
//! The 22 centres the primary source carries no calendar for come from the `holidays`
//! package through 2100, and two calendars are built by a published rule
//! (`GBLO.WMR`, `EGCA.NDF`). `tools/gen-calendars/README.md` records each
//! table's source.

use crate::common::d;
use helixrs::statics::calendars::lookup;

#[test]
fn every_new_centre_resolves_under_its_code() {
    for code in [
        "COBO", "PELI", "UYMO", "CRSJ", "DOSD", "PHMA", "MYKL", "VNHA", "KZAL", "AZBA", "UZTA",
        "EGCA", "NGLA", "GHAC", "KENA", "UGKA", "ZMLU", "AOLU", "MZMA", "DZAL", "MARA", "SNDA",
        "GBLO.WMR", "EGCA.NDF",
    ] {
        let cal = lookup(code).expect("a registered calendar");
        assert_eq!(cal.name(), code);
    }
}

#[test]
fn a_bogota_holiday_is_a_holiday() {
    let cal = lookup("COBO").expect("a registered calendar");
    // Monday 16 November 2026, the observed Independence of Cartagena.
    assert!(cal.is_holiday(d(2026, 11, 16)));
    assert!(!cal.is_business_day(d(2026, 11, 16)));
}

#[test]
fn a_second_source_calendar_keeps_its_weekend_past_2100() {
    let cal = lookup("COBO").expect("a registered calendar");
    // Friday 1 January 2100: inside the second source's horizon.
    assert!(cal.is_holiday(d(2100, 1, 1)));
    // Monday 25 December 2102: past it, so only the weekend mask is left.
    assert!(cal.is_business_day(d(2102, 12, 25)));
    // Sunday 1 January 2102: still a weekend day.
    assert!(!cal.is_business_day(d(2102, 1, 1)));
}

#[test]
fn cairo_weekend_is_friday_and_saturday_but_the_ndf_calendar_closes_sunday() {
    let cairo = lookup("EGCA").expect("a registered calendar");
    let ndf = lookup("EGCA.NDF").expect("a registered calendar");
    // Friday 13 and Sunday 15 November 2026.
    assert!(!cairo.is_business_day(d(2026, 11, 13)));
    assert!(cairo.is_business_day(d(2026, 11, 15)));
    assert!(!ndf.is_business_day(d(2026, 11, 13)));
    assert!(!ndf.is_business_day(d(2026, 11, 15)));
    // Monday 16 November is open on both.
    assert!(ndf.is_business_day(d(2026, 11, 16)));
}

#[test]
fn wmr_closes_on_its_own_days_not_londons() {
    let cal = lookup("GBLO.WMR").expect("a registered calendar");
    // Monday 31 August 2026: an English bank holiday, but the fix publishes.
    assert!(cal.is_business_day(d(2026, 8, 31)));
    // Good Friday 3 April 2026, Christmas 2026, and Tuesday 26 December 2028.
    for closed in [d(2026, 4, 3), d(2026, 12, 25), d(2028, 12, 26)] {
        assert!(!cal.is_business_day(closed), "{closed}");
    }
}

#[test]
fn a_new_centre_joins_with_new_york() {
    let joint = lookup("PELI,USNY").expect("a registered expression");
    let lima = lookup("PELI").expect("a registered calendar");
    let ny = lookup("USNY").expect("a registered calendar");
    let mut day = d(2026, 1, 1);
    while day < d(2028, 1, 1) {
        assert_eq!(
            joint.is_business_day(day),
            lima.is_business_day(day) && ny.is_business_day(day),
            "{day}"
        );
        day = day.tomorrow().expect("a next day");
    }
}

#[test]
fn a_lunar_holiday_past_the_first_sources_list_is_a_holiday() {
    // Lunar New Year in Hong Kong, National Day in Shanghai, Eid al-Fitr in Jakarta.
    for (code, day) in [
        ("HKHK", d(2026, 2, 17)),
        ("CNSH", d(2027, 10, 1)),
        ("IDJA", d(2025, 3, 31)),
    ] {
        let cal = lookup(code).expect("a registered calendar");
        assert!(
            cal.is_holiday(day) && !cal.is_business_day(day),
            "{code} {day}"
        );
    }
}

/// A source whose holiday list runs out leaves only fixed-date holidays; no
/// year from 2027 may fall below 35% of the table's 2022-2026 high. The
/// second source estimates Islamic dates through 2077 and Hindu festivals
/// through 2035, so the walk stops there.
#[test]
fn no_holiday_table_collapses() {
    use helixrs::statics::calendars::data::registry::CODES;
    for (code, _, dates, _) in CODES {
        let year_of = |n: u32| i32::try_from(n / 10_000).expect("a four-digit year");
        let in_year = |y: i32| dates.iter().filter(|&&n| year_of(n) == y).count();
        // Tel Aviv closed on Fridays until 2026, so its high is 2026's.
        let high = if *code == "ILTA" {
            in_year(2026)
        } else {
            (2022..=2026).map(in_year).max().unwrap_or(0)
        };
        let last = dates.last().map(|&n| year_of(n)).expect("a dated table");
        // A table that ends early makes every later weekday a business day,
        // and nothing downstream can tell "no data" from "open" — inside a
        // 30-year swap drafted today, for a table ending at 2050.
        let floor = if *code == "INMU" { 2035 } else { 2077 };
        assert!(
            last >= floor,
            "{code}: table ends in {last}, before {floor}"
        );
        let end = last.min(floor);
        for y in 2027..=end {
            assert!(
                20 * in_year(y) >= 7 * high,
                "{code} {y}: {} holidays, high {high}",
                in_year(y)
            );
        }
    }
}

/// The public listing is the registry: one row per shipped module, sorted,
/// every code resolving, names and weekends as the data modules state them.
#[test]
fn the_listing_names_every_shipped_calendar() {
    use helixrs::{RegisteredCalendar, registered_calendars};
    let rows = registered_calendars();
    assert_eq!(
        rows.len(),
        helixrs::statics::calendars::data::registry::CODES.len()
    );
    assert!(rows.windows(2).all(|w| w[0].code < w[1].code));
    for row in &rows {
        lookup(row.code).expect("a listed code resolves");
    }
    let by_code = |code: &str| -> RegisteredCalendar {
        *rows.iter().find(|r| r.code == code).expect("listed")
    };
    let brsp = by_code("BRSP");
    assert!(brsp.name.contains("Sao Paulo"), "{}", brsp.name);
    assert_eq!(
        brsp.weekend,
        [false, false, false, false, false, true, true]
    );
    assert_eq!(
        by_code("EGCA").weekend,
        [false, false, false, false, true, true, false]
    );
}
