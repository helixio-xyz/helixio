//! A calendar derived from another reproduces it wherever the delta is silent.
//!
//! # Why this is a sweep and not a handful of dates
//!
//! `amended` reads a calendar's holidays back out and rebuilds a grid from them.
//! Whether that round-trips is not a claim to be reasoned about — it depends on
//! how the `Calendar` impls answer three predicates, and on a generated horizon
//! the grid degrades outside of. Every interesting failure here is *silent*: a
//! calendar that is wrong on a thousand days prices, it just prices wrongly.
//!
//! So each case is compared day by day across 1995-01-01 .. 2110-12-31, a range
//! chosen to fall outside the generated 2000–2100 horizon on **both** sides, and
//! the assertion is on the count of differing days rather than on samples.
//!
//! Every `Calendar` impl reads `is_holiday` one way, so
//! [`a_joint_base_round_trips_exactly`] needs no tolerance.

use crate::common::d;
use std::collections::HashSet;
use std::sync::Arc;

use helixrs::statics::calendars::lookup;
use helixrs::{Calendar, CalendarAmendError, DataCalendar, amended};
use jiff::civil::{Date, Weekday};

/// The sweep bounds. Outside the generated 2000–2100 horizon on both sides, so a
/// derivation that only agrees *inside* the grid fails here.
fn sweep_start() -> Date {
    d(1995, 1, 1)
}
fn sweep_end() -> Date {
    d(2110, 12, 31)
}

const WEEKEND: [bool; 7] = [false, false, false, false, false, true, true];

/// Per-predicate counts of days on which two calendars disagree.
#[derive(Debug, Default, PartialEq, Eq)]
struct Divergence {
    business: u32,
    weekend: u32,
    holiday: u32,
    first_business: Option<Date>,
}

/// Compares two calendars on every day of the sweep range.
fn diverge(a: &dyn Calendar, b: &dyn Calendar) -> Divergence {
    let mut out = Divergence::default();
    let mut day = sweep_start();
    while day <= sweep_end() {
        if a.is_business_day(day) != b.is_business_day(day) {
            out.business += 1;
            out.first_business.get_or_insert(day);
        }
        if a.is_weekend(day) != b.is_weekend(day) {
            out.weekend += 1;
        }
        if a.is_holiday(day) != b.is_holiday(day) {
            out.holiday += 1;
        }
        day = day.tomorrow().expect("sweep stays in range");
    }
    out
}

/// The days on which two calendars disagree about `is_business_day`.
fn business_day_differences(a: &dyn Calendar, b: &dyn Calendar) -> Vec<Date> {
    let mut out = Vec::new();
    let mut day = sweep_start();
    while day <= sweep_end() {
        if a.is_business_day(day) != b.is_business_day(day) {
            out.push(day);
        }
        day = day.tomorrow().expect("sweep stays in range");
    }
    out
}

/// Asserts two calendars agree on all three predicates, every day of the sweep.
fn assert_identical(base: &dyn Calendar, derived: &dyn Calendar, label: &str) {
    let got = diverge(base, derived);
    assert_eq!(
        got,
        Divergence::default(),
        "{label}: an empty-delta derivation must reproduce its base exactly"
    );
}

fn empty(base: &dyn Calendar) -> Arc<dyn Calendar> {
    amended(base, &[], &[]).expect("an empty delta contradicts nothing")
}

// --- exact reproduction where the delta is silent ----------------------------

#[test]
fn a_constructed_base_round_trips_exactly() {
    // The `from_holidays` shape: a calendar that was itself built from a set.
    let holidays: HashSet<Date> = [d(2026, 3, 17), d(2027, 3, 17)].into_iter().collect();
    let base: Arc<dyn Calendar> = Arc::new(DataCalendar::new("MYMKT", holidays, WEEKEND));
    assert_identical(base.as_ref(), empty(base.as_ref()).as_ref(), "MYMKT");
}

#[test]
fn a_joint_base_round_trips_exactly() {
    // Plain equality on all four predicates: every impl reads `is_holiday` as
    // listed-only, so a joint base and its flat derivation agree on every day,
    // and a lost holiday shows up as a differing one.
    let base = lookup("GBLO,EUTA").expect("both centres are registered");
    assert_identical(base.as_ref(), empty(base.as_ref()).as_ref(), "GBLO,EUTA");
}

#[test]
fn business_day_counts_agree_across_and_beyond_the_horizon() {
    let base = lookup("GBLO").expect("GBLO is registered");
    let derived = empty(base.as_ref());
    for (from, to, where_) in [
        (d(2024, 1, 1), d(2025, 1, 1), "inside the horizon"),
        (d(2000, 1, 1), d(2100, 12, 31), "the whole horizon"),
        (d(1998, 1, 1), d(2003, 1, 1), "straddling the start"),
        (d(2098, 1, 1), d(2105, 1, 1), "straddling the end"),
        (d(1990, 1, 1), d(1995, 1, 1), "entirely before"),
        (d(2105, 1, 1), d(2110, 1, 1), "entirely after"),
    ] {
        assert_eq!(
            base.business_days_between(from, to),
            derived.business_days_between(from, to),
            "counts must agree {where_} ({from}..{to})"
        );
    }
}

// --- the delta itself --------------------------------------------------------

#[test]
fn a_delta_moves_exactly_the_dates_it_names() {
    let base = lookup("GBLO").expect("GBLO is registered");
    // A business day to close, and a listed holiday to open.
    let close = d(2026, 6, 2);
    let open = d(2026, 8, 31);
    assert!(
        base.is_business_day(close),
        "fixture: {close} must start open"
    );
    assert!(
        !base.is_business_day(open),
        "fixture: {open} must start closed"
    );

    let derived = amended(base.as_ref(), &[close], &[open]).expect("no contradiction");
    assert!(!derived.is_business_day(close));
    assert!(derived.is_business_day(open));

    // Across 116 years, those two dates and no others.
    let moved = business_day_differences(base.as_ref(), derived.as_ref());
    assert_eq!(
        moved,
        vec![close, open],
        "a delta must not move anything else"
    );
}

#[test]
fn the_base_and_the_registry_are_unchanged() {
    let base = lookup("GBLO").expect("GBLO is registered");
    let before: Vec<Date> = base.holidays(d(2026, 1, 1), d(2026, 12, 31), false);

    let _derived =
        amended(base.as_ref(), &[d(2026, 6, 2)], &[d(2026, 8, 31)]).expect("no contradiction");

    // The handle in hand still answers as it did.
    assert_eq!(base.holidays(d(2026, 1, 1), d(2026, 12, 31), false), before);

    // And so does a calendar resolved fresh from the registry afterwards -- the
    // caches were not disturbed and nothing was registered.
    let after = lookup("GBLO").expect("GBLO is still registered");
    assert_eq!(
        diverge(base.as_ref(), after.as_ref()),
        Divergence::default()
    );
    assert_eq!(
        after.holidays(d(2026, 1, 1), d(2026, 12, 31), false),
        before
    );
}

#[test]
fn an_out_of_horizon_closure_reaches_only_the_date_it_names() {
    let base = lookup("GBLO").expect("GBLO is registered");
    // Past the 2100 horizon, and a weekday -- a weekend probe would pass whether
    // or not the closure landed, which makes it no test at all.
    let mut far = d(2150, 7, 1);
    while far.weekday() == Weekday::Saturday || far.weekday() == Weekday::Sunday {
        far = far.tomorrow().expect("in range");
    }
    assert!(
        base.is_business_day(far),
        "fixture: past the horizon a calendar is weekend-only, so {far} is open"
    );

    let derived = amended(base.as_ref(), &[far], &[]).expect("no contradiction");
    assert!(
        !derived.is_business_day(far),
        "the closure must be honoured"
    );

    // Honouring it widens the grid. That must not disturb anything else: not the
    // horizon the base's data covers, and not the stretch the widening now spans.
    let mut perturbed = Vec::new();
    for (from, to) in [
        (d(2000, 1, 1), d(2100, 12, 31)),
        (d(2101, 1, 1), d(2149, 12, 31)),
    ] {
        let mut day = from;
        while day <= to {
            if base.is_business_day(day) != derived.is_business_day(day) {
                perturbed.push(day);
            }
            day = day.tomorrow().expect("in range");
        }
    }
    assert!(
        perturbed.is_empty(),
        "widening the grid perturbed {} other days, first {:?}",
        perturbed.len(),
        perturbed.first()
    );
}

#[test]
fn an_empty_delta_is_permitted_and_renames() {
    // How "give me this calendar under a name of my own" is expressed. The
    // classification is untouched; only the name moves.
    let base = lookup("GBLO").expect("GBLO is registered");
    let derived = empty(base.as_ref());
    assert_identical(base.as_ref(), derived.as_ref(), "empty delta");
    assert_ne!(derived.name(), base.name());
}

// --- what a derived calendar is, and is not ----------------------------------

#[test]
fn a_derived_name_is_refused_by_the_lookup() {
    // The guarantee that replaces refusing construction: a derived calendar is
    // reachable only as the value the caller holds, so it cannot be a second
    // calendar claiming a centre the registry already answers for.
    let bases = [
        lookup("GBLO").expect("registered"),
        lookup("GBLO,EUTA").expect("registered"),
    ];
    for base in bases {
        let derived = amended(base.as_ref(), &[d(2026, 6, 2)], &[]).expect("no contradiction");
        let name = derived.name();
        assert!(
            lookup(name).is_err(),
            "the derived name {name:?} must not resolve as a calendar expression"
        );
        // And it says what it is: derived, and from what.
        assert!(
            name.contains("amended"),
            "{name:?} must report being derived"
        );
        assert!(
            name.contains(base.name()),
            "{name:?} must name the base {:?} it came from",
            base.name()
        );
    }
}

#[test]
fn a_date_cannot_be_both_closed_and_opened() {
    let base = lookup("GBLO").expect("GBLO is registered");
    let clash = d(2026, 6, 2);
    let Err(err) = amended(base.as_ref(), &[clash], &[clash]) else {
        panic!("a date named as both closing and opening must be refused")
    };
    assert_eq!(err, CalendarAmendError::Contradictory(clash));
    assert!(
        err.to_string().contains(&clash.to_string()),
        "the refusal must name the date: {err}"
    );
}

#[test]
fn the_reported_contradiction_does_not_depend_on_argument_order() {
    // Two clashing dates: whichever order they arrive in, the earliest is named,
    // so the message is a property of the request rather than of how it was typed.
    let base = lookup("GBLO").expect("GBLO is registered");
    let (early, late) = (d(2026, 6, 2), d(2026, 8, 31));
    for closing in [vec![early, late], vec![late, early]] {
        let Err(err) = amended(base.as_ref(), &closing, &[early, late]) else {
            panic!("a contradiction must be refused whichever order it arrives in")
        };
        assert_eq!(err, CalendarAmendError::Contradictory(early));
    }
}

#[test]
fn a_derived_calendar_keeps_the_fast_probe() {
    // Rebuilding rather than wrapping is the whole reason `amended` costs what it
    // does. A calendar that consulted its base per query would answer this count
    // by walking ~18,000 days; the grid answers it with a prefix-sum subtraction.
    // The factor is deliberately loose -- this asserts a complexity class, not a
    // timing. It still reads the wall clock, so it runs only where the
    // `HELIXIO_TIMING_TESTS` environment variable is set.
    if std::env::var_os("HELIXIO_TIMING_TESTS").is_none() {
        return;
    }
    let base = lookup("GBLO").expect("GBLO is registered");
    let derived = empty(base.as_ref());
    let (from, to) = (d(2024, 1, 1), d(2074, 1, 1));

    let time = |cal: &dyn Calendar| {
        let start = std::time::Instant::now();
        let mut acc = 0i64;
        for _ in 0..200 {
            acc += cal.business_days_between(from, to);
        }
        assert!(acc > 0);
        start.elapsed()
    };
    // Warm both, then measure.
    let _ = (time(base.as_ref()), time(derived.as_ref()));
    let base_time = time(base.as_ref());
    let derived_time = time(derived.as_ref());

    assert!(
        derived_time < base_time * 50,
        "a derived calendar must count in the registry calendar's complexity \
         class, not by walking: base {base_time:?}, derived {derived_time:?}"
    );
}
