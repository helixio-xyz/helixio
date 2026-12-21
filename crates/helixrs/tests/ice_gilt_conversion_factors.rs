//! The ICE Long Gilt conversion factor.
//!
//! The factor is the gilt's clean price per unit
//! nominal at the 4% notional coupon on the delivery month's first calendar
//! day, under gilt conventions, to seven decimals.

use crate::common::d;
use helixrs::{DayCountFraction, FixedRateBond, Frequency, ice_gilt_conversion_factor};
use jiff::civil::Date;

fn gilt(issue: Date, maturity: Date, coupon: f64) -> FixedRateBond {
    FixedRateBond::bullet(
        "GBP".parse().expect("a currency"),
        issue,
        maturity,
        coupon,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
}

#[test]
fn a_notional_coupon_gilt_on_a_coupon_date_is_par() {
    // Priced on its coupon date at its own coupon, a 4% gilt is worth par.
    let at_notional = gilt(d(2020, 6, 1), d(2035, 6, 1), 0.04);
    let factor = ice_gilt_conversion_factor(&at_notional, d(2025, 12, 1), 0.04);
    assert!((factor - 1.0).abs() < 1e-7, "{factor}");
}
