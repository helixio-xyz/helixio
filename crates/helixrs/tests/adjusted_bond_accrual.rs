//! A fixed-rate bond accruing over rolled boundaries, against the street's unadjusted default.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::conventions::BusinessDayConvention;
use helixrs::{DayCountFraction, FixedRateBond, Frequency, WeekendsOnly};
use jiff::civil::Date;

/// Issued on a Sunday, with coupon dates on a Saturday and a Sunday.
fn bond(maturity: Date) -> FixedRateBond {
    FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        d(2026, 1, 4),
        maturity,
        0.03,
        Frequency::SemiAnnual,
        DayCountFraction::Act360,
        100.0,
    )
    .expect("well formed")
}

fn rolled(bond: FixedRateBond) -> FixedRateBond {
    bond.with_accrual_adjustment(Arc::new(WeekendsOnly), BusinessDayConvention::Following)
}

#[test]
fn a_weekend_boundary_accrues_to_the_business_day() {
    let plain = bond(d(2028, 1, 4));
    assert_eq!(
        plain.schedule,
        [
            d(2026, 1, 4),
            d(2026, 7, 4),
            d(2027, 1, 4),
            d(2027, 7, 4),
            d(2028, 1, 4)
        ],
        "the default accrues unadjusted"
    );
    let adjusted = rolled(plain);
    assert_eq!(
        adjusted.schedule,
        [
            d(2026, 1, 5),
            d(2026, 7, 6),
            d(2027, 1, 4),
            d(2027, 7, 5),
            d(2028, 1, 4)
        ]
    );
    let first = &adjusted.coupons.coupons()[0];
    assert_eq!(first.accrual_start(), Some(d(2026, 1, 5)));
    assert_eq!(first.accrual_end(), Some(d(2026, 7, 6)));
    assert!((first.year_fraction() - 182.0 / 360.0).abs() < 1e-15);
    assert_eq!(first.payment_date(), d(2026, 7, 6));
}

#[test]
fn a_later_schedule_builder_keeps_the_roll() {
    // An end-of-month grid off a 2028-02-29 maturity puts a boundary on
    // Sunday 2027-02-28, which rolls to the Monday.
    let adjusted = rolled(bond(d(2028, 2, 29))).with_end_of_month(true);
    assert!(
        adjusted.schedule.contains(&d(2027, 3, 1)),
        "{:?}",
        adjusted.schedule
    );
    assert_eq!(
        adjusted.schedule[0],
        d(2026, 1, 5),
        "issue regenerated unadjusted, then rolled"
    );
    // Rolling again under the same calendar moves nothing.
    assert_eq!(rolled(adjusted.clone()).schedule, adjusted.schedule);
}
