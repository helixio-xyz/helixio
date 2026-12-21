//! The passive solvers terminate on tolerance, not on a halving count.
//!
//! A well-posed solve converges far inside its cap,
//! a change of notional changes neither the answer nor the step count, an
//! unreachable target is a typed error, and a Newton solve on the bond yield
//! takes a handful of steps.

use crate::common::d;
use helixrs::instruments::bonds::yield_solve;
use helixrs::{
    Callability, CallableBond, DayCountFraction, FixedRateBond, Frequency, YieldBasis,
    YieldSolveError, dirty_price,
};
use jiff::civil::Date;

use helixrs::{
    Curve, MarketContext, PiecewiseDiscount, PricingError, PricingRiskFactors, callable_oas_with,
    clean_price_at_oas_with, hull_white_mean_reversion_label, hull_white_sigma_label,
};

fn valuation() -> Date {
    d(2026, 1, 1)
}

fn bullet(face: f64) -> FixedRateBond {
    FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        valuation(),
        d(2036, 1, 1),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        face,
    )
    .expect("well formed")
}

// --- the bond yield: Newton, scale-free -----------------------------------------

#[test]
fn newton_on_the_bond_yield_takes_a_handful_of_steps() {
    let bond = bullet(100.0);
    let comp = YieldBasis::compounded(Frequency::SemiAnnual);
    let target = 0.0625;
    let dirty: f64 = dirty_price(&bond, target, valuation(), comp);
    let solved = yield_solve(&bond, dirty, valuation(), comp).expect("within range");
    assert!(
        (solved.value - target).abs() < 1e-12,
        "solved {} vs {target}",
        solved.value
    );
    assert!(
        solved.iterations <= 10,
        "{} Newton steps for a market-typical bond",
        solved.iterations
    );
}

#[test]
fn notional_changes_neither_the_yield_nor_the_step_count() {
    let comp = YieldBasis::compounded(Frequency::SemiAnnual);
    let target = 0.0625;
    let small = {
        let bond = bullet(100.0);
        let dirty: f64 = dirty_price(&bond, target, valuation(), comp);
        yield_solve(&bond, dirty, valuation(), comp).expect("within range")
    };
    let large = {
        let bond = bullet(10_000_000.0);
        let dirty: f64 = dirty_price(&bond, target, valuation(), comp);
        yield_solve(&bond, dirty, valuation(), comp).expect("within range")
    };
    assert!(
        (small.value - large.value).abs() < 1e-12,
        "yields differ by notional: {} vs {}",
        small.value,
        large.value
    );
    assert_eq!(
        small.iterations, large.iterations,
        "the step count moved with the notional"
    );
}

#[test]
fn an_unreachable_price_is_a_typed_error() {
    let bond = bullet(100.0);
    let comp = YieldBasis::compounded(Frequency::SemiAnnual);
    // Every yield in [−50%, 200%] prices the bond strictly above zero.
    match yield_solve(&bond, 0.0, valuation(), comp) {
        Err(YieldSolveError::Unbracketed { .. }) => {}
        other => panic!("expected an unbracketed error, got {other:?}"),
    }
}

// --- the OAS: tolerance exit, typed failure -------------------------------------

fn flat_curve(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

fn callable() -> CallableBond {
    let host = FixedRateBond::bullet(
        "USD".parse().expect("a currency"),
        valuation(),
        d(2031, 1, 1),
        0.06,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    CallableBond::new(host, vec![Callability::call(d(2028, 6, 15), 100.0)])
}

fn market() -> MarketContext {
    let ccy = "USD".parse().expect("a currency");
    MarketContext::new(valuation())
        .with_discount(
            helixrs::CollateralSpec::Currency(ccy),
            std::sync::Arc::new(flat_curve(0.045)),
        )
        .with_pinned_input(hull_white_mean_reversion_label(ccy), 0.03)
        .with_pinned_input(hull_white_sigma_label(ccy), 0.012)
}

#[test]
fn the_oas_reprices_the_quote_to_tolerance() {
    let market = market();
    let bond = callable();
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    for quote in [95.0, 98.0, 101.0] {
        let oas = callable_oas_with(&bond, &resolved, quote).expect("brackets");
        let back: f64 = clean_price_at_oas_with(&bond, &resolved, oas).expect("prices");
        assert!(
            (back - quote).abs() <= 1e-8,
            "at {quote}: repriced {back} at OAS {oas}"
        );
    }
    match callable_oas_with(&bond, &resolved, 500.0) {
        Err(PricingError::UnbracketedSolve { .. }) => {}
        other => panic!("expected UnbracketedSolve, got {other:?}"),
    }
}
