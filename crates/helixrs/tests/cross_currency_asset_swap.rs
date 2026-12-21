//! A cross-currency asset swap: a EUR bond packaged with a USD floating leg,
//! par-par at a contract EURUSD.
//!
//! On one curve under both keys, at a spot equal to the contract rate, it is
//! the single-currency package on the same bond and floating leg, scaled into
//! dollars; its par spread zeroes it; and it moves with spot as the bond's
//! dollar value does.

use crate::common::d;
use std::sync::Arc;

use helixrs::{
    AssetSwap, CallableBond, CollateralSpec, CrossCurrencyAssetSwap, CurrencyPair, Curve,
    DayCountFraction, FixedRateBond, Frequency, FxRates, MarketContext, Period, PeriodUnit,
    PiecewiseDiscount, Priceable, PricingRiskFactors,
};
use jiff::civil::Date;

const INDEX: &str = "USD-SOFR-TERM-3M";
const FACE: f64 = 10_000_000.0;
const FX: f64 = 1.10;

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn as_of() -> Date {
    d(2025, 12, 1)
}
fn flat(z: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 1), d(2032, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(as_of(), &pillars).expect("a curve"),
    ))
}

/// A EUR five-year 3% bullet, packaged against USD Term SOFR 3M from 2026.
fn package(spread: f64) -> AssetSwap {
    let bond = FixedRateBond::bullet(
        ccy("EUR"),
        d(2026, 1, 1),
        d(2031, 1, 1),
        0.03,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        FACE,
    )
    .expect("a bond");
    AssetSwap::new(
        CallableBond::new(bond, vec![]),
        d(2026, 1, 1),
        INDEX,
        Period::new(3, PeriodUnit::Month),
        FACE,
        98.5,
        spread,
    )
    .expect("a package")
}

/// USD and EUR-under-USD on one curve, unless `eur` differs, at `spot`.
fn market(eur: f64, spot: f64) -> MarketContext {
    MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.04))
        .with_discount(CollateralSpec::under_csa(ccy("EUR"), ccy("USD")), flat(eur))
        .with_projection(INDEX, flat(0.04))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("EUR"), ccy("USD")), spot)])
                .expect("a quote"),
        )
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("prices")
}
fn par_spread<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.par_spread(&resolved).expect("prices")
}

#[test]
fn on_one_curve_at_the_contract_rate_it_is_the_package_in_dollars() {
    let xccy =
        CrossCurrencyAssetSwap::new(package(0.0050), ccy("USD"), FX).expect("two currencies");
    // The single-currency package on the same bond and leg, everything on the
    // one curve: the bond's own key pinned to it.
    let single = MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.04))
        .with_projection(INDEX, flat(0.04));
    let (cross, plain) = (
        npv(&xccy, &market(0.04, FX)),
        npv(&package(0.0050), &single),
    );
    assert!(
        (cross - FX * plain).abs() < 1e-8 * FACE,
        "{cross} vs {}",
        FX * plain
    );
}

#[test]
fn its_par_spread_zeroes_it_and_spot_moves_the_bond_leg() {
    let m = market(0.025, 1.08);
    let base = CrossCurrencyAssetSwap::new(package(0.0), ccy("USD"), FX).expect("two currencies");
    let par = par_spread(&base, &m);
    let at_par = CrossCurrencyAssetSwap::new(package(par), ccy("USD"), FX).expect("two currencies");
    assert!(npv(&at_par, &m).abs() < 1e-6 * FACE);
    // The buyer pays the bond's flows away: each cent on spot costs it a cent
    // of the bond's value on its own curve.
    let (lo, hi) = (
        npv(&base, &market(0.025, 1.08)),
        npv(&base, &market(0.025, 1.09)),
    );
    let on_its_curve = MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.025))
        .with_projection(INDEX, flat(0.04));
    let lifted = on_its_curve.lift::<f64>();
    let view = on_its_curve.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&base.package.risk_factors().expect("declares"))
        .expect("resolves");
    let euros: f64 = base.package.bond_value(&resolved).expect("a value");
    assert!(
        (hi - lo + 0.01 * euros).abs() < 1e-6 * FACE,
        "{} vs {}",
        hi - lo,
        -0.01 * euros
    );
    // One currency or a non-positive rate is refused.
    assert!(CrossCurrencyAssetSwap::new(package(0.0), ccy("EUR"), FX).is_err());
    assert!(CrossCurrencyAssetSwap::new(package(0.0), ccy("USD"), 0.0).is_err());
}

/// On proceeds the floating leg runs on the converted proceeds: on one curve
/// at the contract rate it is the proceeds package in dollars, and its par
/// spread zeroes it.
#[test]
fn a_proceeds_package_runs_its_leg_on_the_converted_proceeds() {
    use helixrs::AssetSwapKind::Proceeds;
    let proceeds = |spread| package(spread).with_kind(Proceeds);
    let xccy =
        CrossCurrencyAssetSwap::new(proceeds(0.0050), ccy("USD"), FX).expect("two currencies");
    assert!(
        (xccy.float_notional() - FX * proceeds(0.0).proceeds()).abs() < 1e-9,
        "the leg's notional is the proceeds at the contract rate"
    );
    let single = MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.04))
        .with_projection(INDEX, flat(0.04));
    let (cross, plain) = (
        npv(&xccy, &market(0.04, FX)),
        npv(&proceeds(0.0050), &single),
    );
    assert!(
        (cross - FX * plain).abs() < 1e-8 * FACE,
        "{cross} vs {}",
        FX * plain
    );
    let m = market(0.025, 1.08);
    let par = par_spread(&xccy, &m);
    let at_par =
        CrossCurrencyAssetSwap::new(proceeds(par), ccy("USD"), FX).expect("two currencies");
    assert!(npv(&at_par, &m).abs() < 1e-6 * FACE);
}
