//! A discount curve stated as zero rates, the rate at its reference date
//! included: linear in the zero rate, continuously
//! compounded.

use crate::common::d;
use helixrs::curves::interp::Interpolation;
use helixrs::{Curve, CurveError, DayCountFraction, PiecewiseDiscount, YieldCurve};
use jiff::civil::Date;

const REF: (i32, u32, u32) = (2026, 1, 2);

fn reference() -> Date {
    d(REF.0, REF.1, REF.2)
}

fn zero(curve: &Curve, at: Date) -> f64 {
    curve.view::<f64>().zero_rate(at).expect("a rate")
}

#[test]
fn the_nodes_are_reproduced_on_their_day_count() {
    let nodes = [
        (reference(), 0.010),
        (d(2026, 7, 2), 0.020),
        (d(2028, 1, 3), 0.030),
        (d(2036, 1, 2), 0.035),
    ];
    let dc = DayCountFraction::Act360;
    let curve = Curve::from_zero_rates(reference(), &nodes, dc).expect("well formed");
    for (at, r) in &nodes[1..] {
        let t = dc.year_fraction(reference(), *at);
        let df = curve.view::<f64>().discount(*at).expect("prices");
        assert!((df - (-r * t).exp()).abs() < 1e-14, "{at}");
        assert!(
            (zero(&curve, *at) - r).abs() < 1e-14,
            "{at} reads back on ACT/360"
        );
    }
}

#[test]
fn the_reference_rate_sets_the_first_segment() {
    let one_year = reference() + jiff::Span::new().days(365);
    let half = reference() + jiff::Span::new().days(365 / 2);
    let anchored = Curve::from_zero_rates(
        reference(),
        &[(reference(), 0.01), (one_year, 0.03)],
        DayCountFraction::Act365Fixed,
    )
    .expect("well formed");
    let t = 182.0 / 365.0;
    assert!((zero(&anchored, half) - (0.01 + 0.02 * t)).abs() < 1e-14);

    // Without the reference node the first rate holds flat back to today.
    let flat = Curve::from_zero_rates(
        reference(),
        &[(one_year, 0.03)],
        DayCountFraction::Act365Fixed,
    )
    .expect("well formed");
    assert!((zero(&flat, half) - 0.03).abs() < 1e-14);
}

#[test]
fn malformed_nodes_are_refused() {
    let dc = DayCountFraction::Act365Fixed;
    let refused = |nodes: &[(Date, f64)]| Curve::from_zero_rates(reference(), nodes, dc).is_err();
    assert!(
        refused(&[(d(2025, 12, 31), 0.01), (d(2027, 1, 2), 0.02)]),
        "before the reference"
    );
    assert!(
        refused(&[(reference(), 0.01)]),
        "nothing after the reference"
    );
    assert!(
        refused(&[(d(2028, 1, 2), 0.01), (d(2027, 1, 2), 0.02)]),
        "out of order"
    );
    assert!(
        refused(&[(reference(), f64::NAN), (d(2027, 1, 2), 0.02)]),
        "a NaN anchor"
    );
    assert!(
        refused(&[(d(2027, 1, 2), f64::INFINITY)]),
        "an infinite rate"
    );
}

#[test]
fn the_anchor_is_refused_on_the_long_side() {
    let curve = PiecewiseDiscount::from_discount_factors(
        reference(),
        &[(d(2027, 1, 2), 0.98), (d(2028, 1, 2), 0.95)],
    )
    .expect("well formed");
    let long = curve.with_long_interpolation(
        Interpolation::AnchoredLinearZero { anchor: 0.01 },
        d(2027, 1, 2),
    );
    assert!(matches!(long, Err(CurveError::Malformed(_))));
}
