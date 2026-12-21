//! A fixed bond's coupon grid under the end-of-month roll.
//!
//! A bullet's grid steps back from maturity by
//! a clamping month shift, so a 30 November maturity pays on 30 May where the
//! market pays 31 May. With the flag set and the maturity a month end, every
//! regular boundary is the calendar last day of its month, unadjusted. Off a month-end
//! maturity, or without the flag, nothing moves.

use crate::common::d;
use helixrs::cashflows::coupons::AnyCoupon;
use helixrs::statics::securities::{BondStatic, CouponType};
use helixrs::{DayCountFraction, FixedRateBond, Frequency};
use jiff::civil::Date;

fn bond(issue: Date, maturity: Date) -> FixedRateBond {
    FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        issue,
        maturity,
        0.045,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
}

#[test]
fn a_30_november_maturity_pays_on_31_may_under_the_roll() {
    let plain = bond(d(2024, 11, 30), d(2034, 11, 30));
    let rolled = plain.clone().with_end_of_month(true);
    assert!(!plain.end_of_month && rolled.end_of_month);
    assert_eq!(
        plain.schedule[..3],
        [d(2024, 11, 30), d(2025, 5, 30), d(2025, 11, 30)]
    );
    assert_eq!(
        rolled.schedule[..3],
        [d(2024, 11, 30), d(2025, 5, 31), d(2025, 11, 30)]
    );
    assert_eq!(rolled.schedule.len(), plain.schedule.len());
    assert_eq!(rolled.schedule[rolled.schedule.len() - 2], d(2034, 5, 31));
    assert_eq!(*rolled.schedule.last().unwrap(), d(2034, 11, 30));
    assert!(
        !rolled.irregular_first,
        "issue on the grid is a regular first period"
    );
    // The flag is undone the same way.
    assert_eq!(rolled.with_end_of_month(false).schedule, plain.schedule);
}

#[test]
fn a_february_maturity_reaches_29_february_in_a_leap_year() {
    let plain = bond(d(2025, 2, 28), d(2031, 2, 28));
    let rolled = plain.clone().with_end_of_month(true);
    assert!(plain.schedule.contains(&d(2027, 8, 28)));
    assert!(plain.schedule.contains(&d(2028, 2, 28)));
    assert!(rolled.schedule.contains(&d(2027, 8, 31)));
    assert!(rolled.schedule.contains(&d(2028, 2, 29)));
    assert!(rolled.schedule.contains(&d(2028, 8, 31)));
    assert!(!rolled.schedule.contains(&d(2028, 2, 28)));
}

#[test]
fn the_flag_is_inert_off_a_month_end_maturity() {
    let plain = bond(d(2024, 11, 15), d(2034, 11, 15));
    let rolled = plain.clone().with_end_of_month(true);
    assert_eq!(rolled.schedule, plain.schedule);
    assert_eq!(rolled.irregular_first, plain.irregular_first);
}

#[test]
fn a_long_first_coupon_lies_on_the_promoted_grid() {
    let rolled = bond(d(2025, 1, 10), d(2034, 11, 30)).with_end_of_month(true);
    let long = rolled
        .clone()
        .with_first_coupon(d(2026, 5, 31))
        .expect("on the promoted grid");
    assert_eq!(
        long.schedule[..3],
        [d(2025, 1, 10), d(2026, 5, 31), d(2026, 11, 30)]
    );
    assert!(long.irregular_first);
    assert!(
        rolled.with_first_coupon(d(2026, 5, 30)).is_err(),
        "off the promoted grid"
    );
    // And the order of the two builders does not matter.
    let other_order = bond(d(2025, 1, 10), d(2034, 11, 30))
        .with_first_coupon(d(2026, 5, 30))
        .expect("on the clamped grid")
        .with_end_of_month(true);
    // `with_end_of_month` regenerates as a bullet, so the stated first coupon
    // is replaced by the bullet grid's; what survives is the flag.
    assert!(other_order.end_of_month);
    assert_eq!(other_order.schedule[1], d(2025, 5, 31));
}

#[test]
fn accrual_moves_by_a_day_under_icma() {
    let plain = bond(d(2024, 11, 30), d(2034, 11, 30));
    let rolled = plain.clone().with_end_of_month(true);
    // 15 June 2026 is 16 days into a period starting 30 May, 15 into one
    // starting 31 May; the ICMA period lengths differ too (184 vs 183).
    let settlement = d(2026, 6, 15);
    let plain_accrued = plain.accrued(settlement);
    let rolled_accrued = rolled.accrued(settlement);
    assert!(
        (plain_accrued - 2.25 * 16.0 / 184.0).abs() < 1e-12,
        "{plain_accrued}"
    );
    assert!(
        (rolled_accrued - 2.25 * 15.0 / 183.0).abs() < 1e-12,
        "{rolled_accrued}"
    );
}

#[test]
fn the_statics_flag_reaches_the_bond_unless_an_override_is_set() {
    let stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "US-EOM".into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.045,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2024, 11, 30),
        maturity: d(2034, 11, 30),
    })
    .with_end_of_month(true);
    let from_flag = FixedRateBond::from_static(&stat).expect("a bond");
    assert!(from_flag.end_of_month);
    assert_eq!(from_flag.schedule[1], d(2025, 5, 31));

    let stated = vec![d(2024, 11, 30), d(2025, 6, 1), d(2034, 11, 30)];
    let overridden =
        FixedRateBond::from_static(&stat.with_schedule(stated.clone())).expect("a bond");
    assert_eq!(overridden.schedule, stated);
}

/// An explicit schedule replaces the whole grid, not just the dates: the
/// notional profile and the compiled coupon leg follow it. A longer override
/// must not index past the generated profile, and a shorter one must not
/// report the generated coupons while valuation walks the stated dates.
#[test]
fn an_override_rebuilds_the_profile_and_the_coupons() {
    let stat = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "US-OVR".into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.045,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2024, 11, 30),
        maturity: d(2026, 11, 30),
    });
    let generated = FixedRateBond::from_static(&stat).expect("a bond");
    assert_eq!(generated.schedule.len(), 5);

    // Quarterly: more periods than the semi-annual grid generated.
    let longer = vec![
        d(2024, 11, 30),
        d(2025, 2, 28),
        d(2025, 5, 30),
        d(2025, 8, 30),
        d(2025, 11, 30),
        d(2026, 2, 28),
        d(2026, 5, 30),
        d(2026, 8, 30),
        d(2026, 11, 30),
    ];
    let bond =
        FixedRateBond::from_static(&stat.clone().with_schedule(longer.clone())).expect("a bond");
    assert_eq!(bond.outstanding, vec![1.0; 8]);
    let paid: Vec<Date> = bond
        .coupons
        .coupons()
        .iter()
        .map(AnyCoupon::payment_date)
        .collect();
    assert_eq!(paid.last(), Some(&d(2026, 11, 30)));
    // Eight coupons and one redemption, all on the stated dates.
    assert_eq!(paid.len(), 9);
    assert!(paid.iter().all(|p| longer.contains(p)));
    // The first price walks all eight periods without indexing past the profile.
    let flows = bond.dated_flows_per_100(d(2024, 12, 15));
    assert_eq!(flows.len(), 8);

    // Annual: fewer periods than generated.
    let shorter = vec![d(2024, 11, 30), d(2025, 11, 30), d(2026, 11, 30)];
    let bond =
        FixedRateBond::from_static(&stat.clone().with_schedule(shorter.clone())).expect("a bond");
    assert_eq!(bond.outstanding, vec![1.0; 2]);
    let paid: Vec<Date> = bond
        .coupons
        .coupons()
        .iter()
        .map(AnyCoupon::payment_date)
        .collect();
    assert_eq!(
        paid,
        vec![d(2025, 11, 30), d(2026, 11, 30), d(2026, 11, 30)]
    );

    // A malformed override is refused rather than booked.
    assert!(
        FixedRateBond::from_static(&stat.clone().with_schedule(vec![d(2024, 11, 30)])).is_err()
    );
    assert!(
        FixedRateBond::from_static(&stat.with_schedule(vec![
            d(2024, 11, 30),
            d(2026, 11, 30),
            d(2025, 11, 30)
        ]))
        .is_err()
    );
}
