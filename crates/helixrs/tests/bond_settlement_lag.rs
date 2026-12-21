//! A bond's settlement lag, the date a trade settles on, and the z-spread read
//! at it.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::securities::PriceBasis;
use helixrs::{
    CollateralSpec, Curve, DayCountFraction, FixedRateBond, Frequency, MarketContext,
    PiecewiseDiscount, WeekendsOnly, YieldCurve, z_spread,
};
use jiff::civil::Date;

/// A Thursday.
fn valuation() -> Date {
    d(2026, 1, 15)
}

fn bond(issue: Date) -> FixedRateBond {
    FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        issue,
        d(2031, 1, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

fn curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [(d(2027, 1, 15), 0.030), (d(2031, 1, 15), 0.042)]
        .into_iter()
        .map(|(date, z)| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("well formed"),
    )
}

#[test]
fn a_lag_walks_business_days_and_never_precedes_issue() {
    let lagged = bond(d(2025, 1, 15)).with_settlement_lag(3, Arc::new(WeekendsOnly));
    assert_eq!(
        lagged.settlement_date(valuation()),
        d(2026, 1, 20),
        "Thursday T+3 is Tuesday"
    );
    assert_eq!(
        bond(d(2025, 1, 15)).settlement_date(valuation()),
        valuation(),
        "no lag, T+0"
    );
    let unissued = bond(d(2026, 2, 2)).with_settlement_lag(2, Arc::new(WeekendsOnly));
    assert_eq!(
        unissued.settlement_date(valuation()),
        d(2026, 2, 2),
        "floored at issue"
    );
}

#[test]
fn a_lagged_z_spread_reprices_the_quote_at_settlement() {
    let b = bond(d(2025, 1, 15)).with_settlement_lag(2, Arc::new(WeekendsOnly));
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(b.currency), Arc::new(curve()));
    let dirty = 101.5;
    let s = z_spread(&b, &market, dirty, PriceBasis::Dirty, None).expect("solves");

    // Value the flows after settlement at that spread, back at settlement.
    let owned = curve();
    let c = owned.view::<f64>();
    let settle = b.settlement_date(valuation());
    let tau = |date| DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
    let at_settle = c.discount(settle).expect("on the curve") * (-s * tau(settle)).exp();
    let value: f64 = b
        .dated_flows_per_100(settle)
        .into_iter()
        .map(|(date, amount)| {
            amount * c.discount(date).expect("on the curve") * (-s * tau(date)).exp()
        })
        .sum::<f64>()
        / at_settle;
    assert!((value - dirty).abs() < 1e-8, "{value} against {dirty}");

    // The same quote read at T+0 is a different spread.
    let spot = z_spread(
        &bond(d(2025, 1, 15)),
        &market,
        dirty,
        PriceBasis::Dirty,
        None,
    )
    .expect("solves");
    assert!((spot - s).abs() > 1e-7);
}
