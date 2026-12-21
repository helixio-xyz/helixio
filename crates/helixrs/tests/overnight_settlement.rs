//! Independent checks of margin placement and settlement.
use crate::common::d;
use helixrs::{
    CollateralSpec, Curve, DayCountFraction, MarketContext, OvernightSpreadCompounding,
    Termination, template,
};

#[test]
fn zero_margin_preserves_the_projection_and_rounding_changes_the_payment() {
    let today = d(2028, 5, 9);
    let curve = Curve::flat(today, 0.02745, DayCountFraction::Act365Fixed).unwrap();
    let market = MarketContext::new(today)
        .with_discount(
            CollateralSpec::Currency("USD".parse().unwrap()),
            curve.clone(),
        )
        .with_projection("USD-SOFR", curve);
    let base = template("USD-SOFR-OIS")
        .unwrap()
        .swap(today)
        .unwrap()
        .with_maturity("2Y".parse::<Termination>().unwrap())
        .unwrap()
        .with_fixed_rate(0.028)
        .with_notional(50_000.0);
    let simple = base.build().unwrap().npv(&market).unwrap();
    let daily = base
        .with_spread_compounding(OvernightSpreadCompounding::Daily)
        .unwrap();
    assert_eq!(daily.build().unwrap().npv(&market).unwrap(), simple);
    let rounded = daily
        .with_spread(-0.0017)
        .unwrap()
        .with_rounding_precision(Some(4))
        .unwrap();
    assert!(rounded.at_par(&market).unwrap().npv(&market).unwrap().abs() < 1e-9);
    let stated = rounded.build().unwrap().npv(&market).unwrap();
    let raw = rounded
        .with_rounding_precision(None)
        .unwrap()
        .build()
        .unwrap()
        .npv(&market)
        .unwrap();
    assert!((stated - raw).abs() > 0.01);
}

#[test]
fn daily_margin_requires_geometric_accumulation() {
    let averaged = template("USD-EFFR-AVERAGED-OIS")
        .unwrap()
        .swap(d(2028, 5, 9))
        .unwrap();
    assert!(
        averaged
            .clone()
            .with_spread_compounding(OvernightSpreadCompounding::Daily)
            .is_err()
    );
    assert!(averaged.with_rounding_precision(Some(17)).is_err());
}

/// A saved overnight swap loads back equal under every accrual calculation:
/// compounded with a simple margin, compounded with a daily margin and a
/// rounded rate, and averaged.
#[cfg(feature = "serde")]
#[test]
fn every_accrual_calculation_round_trips_through_saved_state() {
    let today = d(2028, 5, 9);
    let draft = |code: &str| {
        template(code)
            .unwrap()
            .swap(today)
            .unwrap()
            .with_maturity("2Y".parse::<Termination>().unwrap())
            .unwrap()
            .with_fixed_rate(0.028)
            .with_spread(-0.0017)
            .unwrap()
    };
    let compounded = draft("USD-SOFR-OIS");
    let daily = compounded
        .clone()
        .with_spread_compounding(OvernightSpreadCompounding::Daily)
        .unwrap()
        .with_rounding_precision(Some(4))
        .unwrap();
    let averaged = draft("USD-EFFR-AVERAGED-OIS");
    let swaps = [compounded, daily, averaged].map(|d| d.build().unwrap());
    assert_ne!(swaps[0], swaps[1]);
    for swap in swaps {
        let bytes = helixrs::persist::to_bytes(&swap).expect("a swap saves");
        let back = helixrs::persist::from_bytes(&bytes).expect("a swap loads");
        assert_eq!(swap, back);
    }
}
