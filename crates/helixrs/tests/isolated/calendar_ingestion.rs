//! Ingesting a calendar binds its code process-wide: a new code becomes
//! resolvable, a shipped one is overridden, composites naming it are rebuilt,
//! and nothing anyone already holds changes.
//!
//! The binding table is process-global, so every test here takes one lock and
//! clears the table on entry — and the file is a test target of its own, not a
//! module of the suite. An override of a shipped centre is seen by every
//! thread in the process: inside the suite's, `USNY` rebound with one holiday
//! makes New Year's Day a business day under whichever fixture happens to be
//! scheduling on it, which breaks a bit-identity gate there intermittently.

use std::sync::{Arc, Mutex, MutexGuard};

use helixrs::statics::calendars::{
    CalendarIngestError, CalendarSpec, clear_ingested_calendars, ingest_calendar,
    ingested_calendars, lookup,
};
use helixrs::{AnyTemplate, template};
use jiff::civil::Date;

fn d(y: i32, m: u32, day: u32) -> Date {
    helixrs::dates::from_ymd(y, m, day).expect("valid date")
}

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    let guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    clear_ingested_calendars();
    guard
}

/// The spot date a USD SOFR OIS drafted on `trade` starts on.
fn sofr_spot(draft: &AnyTemplate, trade: Date) -> Date {
    match draft {
        AnyTemplate::Ois(t) => t.effective_date(trade),
        other => panic!("USD-SOFR-OIS drafted as {}", other.family()),
    }
}

#[test]
fn a_new_code_becomes_resolvable_and_joins() {
    let _g = serial();
    assert!(lookup("XDSK").is_err());
    ingest_calendar(&CalendarSpec::new("xdsk", vec![d(2026, 3, 2)])).unwrap();

    let desk = lookup("XDSK").unwrap();
    assert!(!desk.is_business_day(d(2026, 3, 2)));
    assert!(desk.is_business_day(d(2026, 3, 3)));

    // It joins like any registry code: New York's Independence Day closes the
    // union, the desk's own holiday too.
    let joined = lookup("XDSK,USNY").unwrap();
    assert!(!joined.is_business_day(d(2026, 3, 2)));
    assert!(!joined.is_business_day(d(2026, 7, 3)));
    assert_eq!(ingested_calendars(), vec!["XDSK".to_owned()]);
}

#[test]
fn a_shipped_centre_is_overridden_for_a_trade_drafted_afterwards() {
    let _g = serial();
    // Thanksgiving 2026 is Thursday 26 November, so a SOFR OIS traded on the
    // Tuesday spots two business days later, on Friday the 27th.
    let trade = d(2026, 11, 24);
    let shipped = template("USD-SOFR-OIS").unwrap();
    assert_eq!(sofr_spot(&shipped, trade), d(2026, 11, 27));

    let mut holidays: Vec<Date> = Vec::new();
    let base = lookup("USNY.SOFR").unwrap();
    let mut day = d(2000, 1, 1);
    while day <= d(2030, 12, 31) {
        if !base.is_business_day(day) && !base.is_weekend(day) {
            holidays.push(day);
        }
        day = day.tomorrow().unwrap();
    }
    holidays.push(d(2026, 11, 27));
    ingest_calendar(&CalendarSpec::new("USNY.SOFR", holidays)).unwrap();

    let drafted_after = template("USD-SOFR-OIS").unwrap();
    assert_eq!(sofr_spot(&drafted_after, trade), d(2026, 11, 30));
    assert_eq!(ingested_calendars(), vec!["USNY.SOFR".to_owned()]);

    // The draft taken before the ingest keeps the calendar it resolved.
    assert_eq!(sofr_spot(&shipped, trade), d(2026, 11, 27));
}

#[test]
fn an_alias_reaches_the_override() {
    let _g = serial();
    // NYSE is an alias of USNY.NYSE: an ingest under the alias answers a
    // lookup through the canonical code, and the reverse.
    ingest_calendar(&CalendarSpec::new("NYSE", vec![d(2026, 6, 1)])).unwrap();
    assert_eq!(ingested_calendars(), vec!["USNY.NYSE".to_owned()]);
    for code in ["NYSE", "USNY.NYSE", "usny.nyse"] {
        assert!(
            !lookup(code).unwrap().is_business_day(d(2026, 6, 1)),
            "{code} missed the override"
        );
    }
}

#[test]
fn an_ingest_leaves_a_held_handle_untouched() {
    let _g = serial();
    let held = lookup("USNY").unwrap();
    assert!(held.is_business_day(d(2026, 11, 27)));
    ingest_calendar(&CalendarSpec::new("USNY", vec![d(2026, 11, 27)])).unwrap();
    assert!(held.is_business_day(d(2026, 11, 27)));
    assert!(!lookup("USNY").unwrap().is_business_day(d(2026, 11, 27)));
}

#[test]
fn an_ingest_invalidates_exactly_the_composites_naming_its_code() {
    let _g = serial();
    let before = lookup("USNY,GBLO").unwrap();
    let unrelated = lookup("EUTA,GBLO").unwrap();
    ingest_calendar(&CalendarSpec::new("USNY", vec![d(2026, 11, 27)])).unwrap();

    let after = lookup("USNY,GBLO").unwrap();
    assert!(!Arc::ptr_eq(&before, &after));
    assert!(before.is_business_day(d(2026, 11, 27)));
    assert!(!after.is_business_day(d(2026, 11, 27)));
    // London's own holidays still close the union.
    assert!(!after.is_business_day(d(2026, 12, 28)));

    assert!(Arc::ptr_eq(&unrelated, &lookup("EUTA,GBLO").unwrap()));
}

/// A composite first looked up while its member is being ingested is never
/// kept stale: a build that read the old member is not cached past the
/// ingest's eviction.
#[test]
fn a_composite_built_during_an_ingest_is_not_kept_stale() {
    let _g = serial();
    let holiday = d(2026, 11, 26);
    for round in 0..200 {
        ingest_calendar(&CalendarSpec::new("XRACE", vec![])).unwrap();
        // A fresh expression each round, so every lookup is a first sight.
        let key = format!("GBLO,XRACE{}", " ".repeat(round));
        let reader = {
            let key = key.clone();
            std::thread::spawn(move || lookup(&key).unwrap())
        };
        ingest_calendar(&CalendarSpec::new("XRACE", vec![holiday])).unwrap();
        reader.join().unwrap();
        assert!(
            !lookup(&key).unwrap().is_business_day(holiday),
            "round {round}: the composite kept the calendar from before the ingest"
        );
    }
}

#[test]
fn a_later_ingest_replaces_an_earlier_one() {
    let _g = serial();
    ingest_calendar(&CalendarSpec::new("XDSK", vec![d(2026, 3, 2)])).unwrap();
    ingest_calendar(&CalendarSpec::new("XDSK", vec![d(2026, 3, 3)])).unwrap();
    let desk = lookup("XDSK").unwrap();
    assert!(desk.is_business_day(d(2026, 3, 2)));
    assert!(!desk.is_business_day(d(2026, 3, 3)));
}

#[test]
fn a_reserved_or_compound_code_is_refused() {
    let _g = serial();
    let err = ingest_calendar(&CalendarSpec::new("weekdays", vec![])).unwrap_err();
    assert!(matches!(err, CalendarIngestError::Reserved { .. }));
    let message = err.to_string();
    assert!(
        message.contains("EVERYDAY") && message.contains("WEEKDAYS"),
        "{message}"
    );
    assert!(lookup("WEEKDAYS").unwrap().is_business_day(d(2026, 12, 25)));

    for code in ["", "USNY,GBLO", "USNY/GBLO", "USNY GBLO"] {
        assert!(matches!(
            ingest_calendar(&CalendarSpec::new(code, vec![])),
            Err(CalendarIngestError::Malformed(_))
        ));
    }
    assert!(ingested_calendars().is_empty());
}

/// Only the reserved spellings are reserved. A code that is not one of them is
/// an ordinary code: unknown until something is ingested under it, and
/// ingestable like any other.
#[test]
fn a_code_that_is_not_reserved_may_be_ingested() {
    let _g = serial();
    assert!(lookup("XTST").is_err());
    ingest_calendar(&CalendarSpec::new("xtst", vec![d(2026, 3, 2)])).unwrap();
    let desk = lookup("XTST").unwrap();
    assert!(!desk.is_business_day(d(2026, 3, 2)));
    assert_eq!(ingested_calendars(), vec!["XTST".to_owned()]);
    clear_ingested_calendars();
    assert!(lookup("XTST").is_err());
}

#[test]
fn a_weekend_mask_is_honoured() {
    let _g = serial();
    // A Friday–Saturday weekend.
    let spec = CalendarSpec::new("XGLF", vec![])
        .with_weekmask([false, false, false, false, true, true, false]);
    ingest_calendar(&spec).unwrap();
    let gulf = lookup("XGLF").unwrap();
    assert!(!gulf.is_business_day(d(2026, 10, 9))); // Friday
    assert!(gulf.is_business_day(d(2026, 10, 11))); // Sunday
}

#[test]
fn an_unknown_code_names_the_ingested_ones() {
    let _g = serial();
    ingest_calendar(&CalendarSpec::new("XDSK", vec![])).unwrap();
    let Err(err) = lookup("XXZZ") else {
        panic!("an unregistered code resolved")
    };
    let message = err.to_string();
    assert!(message.contains("XDSK"), "{message}");
}

#[test]
fn a_week_of_weekends_is_refused() {
    let _g = serial();
    assert!(matches!(
        ingest_calendar(&CalendarSpec::new("XNEVER", vec![]).with_weekmask([true; 7])),
        Err(CalendarIngestError::NoBusinessDay(_))
    ));
    assert!(lookup("XNEVER").is_err());
}
