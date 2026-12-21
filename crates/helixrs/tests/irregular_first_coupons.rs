//! Irregular first coupon periods under ACT/ACT ICMA, verified.
//!
//! ISDA's 1998 *EMU and Market Conventions* memo
//! states the ISMA rule with worked examples: a short first period accrues its
//! days over the notional regular period ending on the first coupon date; a
//! long one splits at the notional payment date, each part over its own
//! notional period. Both examples reproduce here.

use crate::common::d;
use helixrs::{DayCountFraction, FixedRateBond, Frequency};
use jiff::civil::Date;

fn bond(issue: Date, maturity: Date, coupon: f64, frequency: Frequency) -> FixedRateBond {
    FixedRateBond::bullet(
        "GBP".parse().expect("a currency"),
        issue,
        maturity,
        coupon,
        frequency,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
}

fn first_flow(b: &FixedRateBond) -> (Date, f64) {
    b.dated_flows_per_100(b.schedule[0])[0]
}

#[test]
fn isda_short_first_period() {
    // 10% annual from 1 Feb 1999, first coupon 1 Jul 1999: 150/365 of a
    // year's coupon — £410.96 on £10,000.
    let b = bond(d(1999, 2, 1), d(2003, 7, 1), 0.10, Frequency::Annual);
    assert!(b.irregular_first);
    let (date, amount) = first_flow(&b);
    assert_eq!(date, d(1999, 7, 1));
    assert!((amount - 10.0 * 150.0 / 365.0).abs() < 1e-12, "{amount}");
    // Accrued runs up to the coupon and is continuous into it.
    let before = b.accrued(d(1999, 6, 30));
    assert!((before - 10.0 * 149.0 / 365.0).abs() < 1e-12, "{before}");
}

#[test]
fn isda_long_first_period() {
    // 10% semi-annual from 15 Aug 2002, first coupon 15 Jul 2003, notional
    // payment date 15 Jan 2003: 5 × (1 + 153/184) — £915.76 on £10,000.
    let b = bond(d(2002, 8, 15), d(2005, 7, 15), 0.10, Frequency::SemiAnnual)
        .with_first_coupon(d(2003, 7, 15))
        .expect("on the grid");
    assert!(b.irregular_first);
    assert_eq!(
        b.schedule[..3],
        [d(2002, 8, 15), d(2003, 7, 15), d(2004, 1, 15)]
    );
    let (date, amount) = first_flow(&b);
    assert_eq!(date, d(2003, 7, 15));
    let expected = 5.0 * (1.0 + 153.0 / 184.0);
    assert!((amount - expected).abs() < 1e-12, "{amount} vs {expected}");
    assert!((expected * 100.0 - 915.76).abs() < 0.01);

    // Accrued before the notional date: days over the first notional period.
    let early = b.accrued(d(2002, 10, 15));
    assert!((early - 5.0 * 61.0 / 184.0).abs() < 1e-12, "{early}");
    // After it: the whole first part, then days over the second.
    let late = b.accrued(d(2003, 3, 15));
    assert!(
        (late - 5.0 * (153.0 / 184.0 + 59.0 / 181.0)).abs() < 1e-12,
        "{late}"
    );
}

/// Priced inside the long first period, the first coupon is discounted over
/// the quasi periods it actually spans: from 15 Oct 2002, the 92 days left of
/// the first notional period (15 Jul 2002 to 15 Jan 2003, 184 days) and the
/// whole second; from 15 Mar 2003,
/// the 122 days left of the second (of 181).
#[test]
fn a_long_first_coupon_is_discounted_over_the_quasi_periods_it_spans() {
    let b = bond(d(2002, 8, 15), d(2005, 7, 15), 0.10, Frequency::SemiAnnual)
        .with_first_coupon(d(2003, 7, 15))
        .expect("on the grid");
    for (settlement, periods) in [
        (d(2002, 10, 15), 1.0 + 92.0 / 184.0),
        (d(2003, 3, 15), 122.0 / 181.0),
    ] {
        let flows = b.timed_flows_per_100(settlement, None);
        let period = flows[1].0 - flows[0].0;
        let first = flows[0].0;
        assert!(
            (first - periods * period).abs() < 1e-12,
            "{settlement}: {first} vs {periods} periods of {period}"
        );
    }
}

#[test]
fn a_regular_first_period_is_unchanged() {
    let regular = bond(d(2020, 3, 7), d(2030, 3, 7), 0.04, Frequency::SemiAnnual);
    assert!(!regular.irregular_first);
    assert!((first_flow(&regular).1 - 2.0).abs() < 1e-12);
}

#[test]
fn a_supplied_schedule_measures_each_period_against_itself() {
    use helixrs::statics::securities::{BondStatic, CouponType};
    // A day-chained market's schedule arrives whole: 91-day steps whose first
    // period is not a calendar step, measured against its own length.
    let dates = vec![d(2025, 1, 2), d(2025, 4, 3), d(2025, 7, 3), d(2025, 10, 2)];
    let stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "CHAIN".into(),
        currency: helixrs::Currency::TRY,
        coupon_rate: 0.20,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::Quarterly,
        face_amount: 100.0,
        issue: d(2025, 1, 2),
        maturity: d(2025, 10, 2),
    })
    .with_schedule(dates.clone());
    let b = FixedRateBond::from_static(&stat).expect("builds");
    assert!(!b.irregular_first);
    assert_eq!(b.schedule, dates);
    assert!(
        (first_flow(&b).1 - 5.0).abs() < 1e-12,
        "{}",
        first_flow(&b).1
    );
}

// --- the final period ------------------------------------------------------------

/// A penultimate coupon one regular period before maturity is the bullet, bit
/// for bit; a stated long first coupon survives an irregular final period, so
/// a bond can be irregular at both ends.
#[test]
fn a_penultimate_coupon_on_the_grid_is_the_bullet_and_composes_with_a_long_first() {
    let bullet = || {
        FixedRateBond::bullet(
            "USD".parse().expect("a currency"),
            d(2026, 1, 15),
            d(2030, 1, 15),
            0.05,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
        )
        .expect("well formed")
    };
    let regular = bullet()
        .with_penultimate_coupon(d(2029, 7, 15))
        .expect("on grid");
    assert!(!regular.irregular_last);
    assert_eq!(regular.schedule, bullet().schedule);
    assert_eq!(
        regular.accrued(d(2029, 10, 1)),
        bullet().accrued(d(2029, 10, 1))
    );

    // A long first coupon (issue 15 Jan, first coupon 15 Jan 2027, a year on)
    // and a long final one (penultimate 15 Jan 2029, maturity 15 Jan 2030).
    let both = bullet()
        .with_first_coupon(d(2027, 1, 15))
        .expect("on grid")
        .with_penultimate_coupon(d(2029, 1, 15))
        .expect("on grid");
    assert_eq!(
        both.schedule,
        vec![
            d(2026, 1, 15),
            d(2027, 1, 15),
            d(2027, 7, 15),
            d(2028, 1, 15),
            d(2028, 7, 15),
            d(2029, 1, 15),
            d(2030, 1, 15)
        ]
    );
    assert!(both.irregular_first && both.irregular_last);
    // Each long period is two regular half-years under ICMA: 5 per 100.
    let flows = both.dated_flows_per_100(d(2026, 1, 15));
    assert!((flows[0].1 - 5.0).abs() < 1e-12, "{}", flows[0].1);
    assert!((flows.last().expect("flows").1 - 105.0).abs() < 1e-12);
}

/// A bond issued a whole number of periods before its maturity has no
/// irregular first period, whatever day of the month it rolls on. On a cycle
/// on the 29th to the 31st a short month clamps the coupon dates between, and
/// the first period is still one whole period of the maturity's grid. The
/// oracle is the ICMA rule that a regular period pays the coupon over the
/// frequency.
#[test]
fn a_month_end_cycle_issued_on_its_grid_pays_a_full_first_coupon() {
    for (issue, maturity) in [
        (d(2024, 8, 30), d(2027, 8, 30)),
        (d(2024, 8, 31), d(2027, 8, 31)),
        (d(2024, 8, 29), d(2027, 8, 29)),
        (d(2024, 5, 31), d(2027, 5, 31)),
        (d(2024, 8, 15), d(2027, 8, 15)),
    ] {
        let b = bond(issue, maturity, 0.05, Frequency::SemiAnnual);
        assert!(!b.irregular_first, "{issue} to {maturity}");
        for (date, amount) in b.dated_flows_per_100(issue) {
            let coupon = if date == maturity {
                amount - 100.0
            } else {
                amount
            };
            assert!(
                (coupon - 2.5).abs() < 1e-12,
                "{issue} to {maturity}: {coupon} on {date}"
            );
        }
        // Stating the first coupon the grid already has changes nothing.
        let first = b.schedule[1];
        let restated = bond(issue, maturity, 0.05, Frequency::SemiAnnual)
            .with_first_coupon(first)
            .expect("on the grid");
        assert!(!restated.irregular_first, "{issue} to {maturity}");
        assert_eq!(restated.schedule, b.schedule);
    }
    // A bond issued off the grid keeps its short first period.
    let short = bond(d(2024, 9, 30), d(2027, 8, 30), 0.05, Frequency::SemiAnnual);
    assert!(short.irregular_first);
    assert!(first_flow(&short).1 < 2.5);
}

/// Stating the penultimate coupon the maturity's grid already has states no
/// new cycle: the schedule, the regularity flags and every flow are the plain
/// bullet's, on a cycle a short month clamps as on any other. The oracle is
/// the bullet itself. A penultimate date off the grid still makes the last
/// period irregular.
#[test]
fn restating_the_penultimate_coupon_of_a_month_end_cycle_changes_nothing() {
    for (issue, maturity) in [
        (d(2024, 8, 30), d(2027, 8, 30)),
        (d(2024, 8, 31), d(2027, 8, 31)),
        (d(2024, 8, 29), d(2027, 8, 29)),
        (d(2024, 5, 31), d(2027, 5, 31)),
        (d(2024, 8, 15), d(2027, 8, 15)),
    ] {
        let plain = bond(issue, maturity, 0.05, Frequency::SemiAnnual);
        let penultimate = plain.schedule[plain.schedule.len() - 2];
        let restated = bond(issue, maturity, 0.05, Frequency::SemiAnnual)
            .with_penultimate_coupon(penultimate)
            .expect("between issue and maturity");
        assert_eq!(restated.schedule, plain.schedule, "{issue} to {maturity}");
        assert!(
            !restated.irregular_first && !restated.irregular_last,
            "{issue} to {maturity}"
        );
        assert_eq!(
            restated.dated_flows_per_100(issue),
            plain.dated_flows_per_100(issue),
            "{issue} to {maturity}"
        );
    }
    let long_last = bond(d(2024, 8, 30), d(2027, 8, 30), 0.05, Frequency::SemiAnnual)
        .with_penultimate_coupon(d(2026, 11, 30))
        .expect("between issue and maturity");
    assert!(long_last.irregular_last);
    assert_eq!(
        long_last.schedule[long_last.schedule.len() - 3..],
        [d(2026, 5, 30), d(2026, 11, 30), d(2027, 8, 30)]
    );
}

/// A bond odd at both ends: a long first period and a short last one, on a
/// cycle counted from the stated penultimate coupon. The oracle is the ICMA
/// rule applied by hand: each regular period pays half the coupon, the long
/// first pays a whole period and the part of the notional period before it,
/// and the short last pays its share of the notional period it starts.
#[test]
fn a_bond_can_be_odd_at_both_ends() {
    let (issue, maturity) = (d(2026, 1, 10), d(2029, 5, 15));
    let b = bond(issue, maturity, 0.05, Frequency::SemiAnnual)
        .with_penultimate_coupon(d(2029, 3, 15))
        .expect("between issue and maturity")
        .with_first_coupon(d(2026, 9, 15))
        .expect("on the penultimate coupon's grid");
    assert!(b.irregular_first && b.irregular_last);
    assert_eq!(
        b.schedule,
        [
            issue,
            d(2026, 9, 15),
            d(2027, 3, 15),
            d(2027, 9, 15),
            d(2028, 3, 15),
            d(2028, 9, 15),
            d(2029, 3, 15),
            maturity,
        ]
    );
    let flows = b.dated_flows_per_100(issue);
    // 10 January to 15 March is 64 of the 181 days from 15 September 2025.
    let long_first = 2.5 * (1.0 + 64.0 / 181.0);
    // 15 March to 15 May is 61 of the 184 days to 15 September 2029.
    let short_last = 2.5 * 61.0 / 184.0;
    assert!((flows[0].1 - long_first).abs() < 1e-12, "{}", flows[0].1);
    for (date, amount) in &flows[1..flows.len() - 1] {
        assert!((amount - 2.5).abs() < 1e-12, "{amount} on {date}");
    }
    let last = flows[flows.len() - 1].1 - 100.0;
    assert!((last - short_last).abs() < 1e-12, "{last}");

    // A first coupon off that cycle, or past the penultimate, is refused.
    for off in [d(2026, 9, 20), d(2029, 4, 15)] {
        assert!(
            bond(issue, maturity, 0.05, Frequency::SemiAnnual)
                .with_penultimate_coupon(d(2029, 3, 15))
                .expect("between issue and maturity")
                .with_first_coupon(off)
                .is_err(),
            "{off}"
        );
    }
}
