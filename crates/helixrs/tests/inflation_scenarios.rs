//! Scenarios on the inflation axis, verified.
//!
//! An inflation shock is written in the unit the market quotes: the annually
//! compounded zero inflation rate, `I(T) = I(base)·(1 + z)^t` as the curve
//! projects it, moved to `z + Δ`. A "+10bp breakevens" scenario moves a
//! zero-coupon inflation swap's par rate by close to 10bp and makes a linker
//! worth more; it leaves every rate curve where it was, reaches only the curves
//! it selects, and — owning no parameters — lifts the shocked market to the
//! same vector as the base.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::{
    AnyInstrument, Book, CollateralSpec, Curve, CurveId, DayCountFraction, Frequency, Inflation,
    InflationCurve, InflationLinkedBond, LevelInterpolation, MarketContext, PiecewiseDiscount,
    PiecewiseInflation, Priceable, PricingRiskFactors, RiskAxis, Scenario, Selector, Shift, Trade,
    ZeroCouponInflationSwap,
};
use jiff::civil::Date;

const LAG: u32 = 3;

fn valuation() -> Date {
    d(2026, 7, 1)
}

fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = (1..=12)
        .map(|i| {
            let date = d(2026 + i, 7, 1);
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-0.04 * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("ordered"),
    )
}

fn inflation(base: f64, growth: f64) -> Inflation {
    let nodes: Vec<(Date, f64)> = (0..14_i32)
        .map(|i| {
            (
                d(2026 + i, 1, 1),
                base * (1.0 + growth).powf(f64::from(i) - 0.5),
            )
        })
        .collect();
    Inflation::Piecewise(
        PiecewiseInflation::new(
            valuation(),
            &nodes,
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("curve"),
    )
}

fn market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve("USCPI", Arc::new(inflation(250.0, 0.025)))
        .with_inflation_curve("UKRPI", Arc::new(inflation(380.0, 0.030)))
}

fn breakevens(shift: f64) -> Scenario {
    Scenario::new("breakevens").with(Selector::Axis(RiskAxis::Inflation), Shift::Parallel(shift))
}

fn priced<P: Priceable<f64> + PricingRiskFactors, T>(
    product: &P,
    m: &MarketContext,
    f: impl Fn(&P, &helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    f(product, &resolved)
}

fn level(m: &MarketContext, key: &str, at: Date) -> f64 {
    m.inflation_curve(key)
        .expect("pinned")
        .view::<f64>()
        .index_level(at)
        .expect("projects")
}

#[test]
fn a_breakeven_shock_moves_a_zero_coupon_swaps_par_rate_by_about_its_size() {
    let base = market();
    let shocked = base.under(&breakevens(0.0010)).expect("applies");
    let swap = ZeroCouponInflationSwap::new(
        usd(),
        "USCPI",
        d(2027, 7, 1),
        d(2032, 7, 1),
        10_000_000.0,
        0.025,
        LAG,
    );
    let before = priced(&swap, &base, |s, v| s.par_rate(v).expect("par"));
    let after = priced(&swap, &shocked, |s, v| s.par_rate(v).expect("par"));
    let moved = after - before;
    assert!((0.0008..0.0012).contains(&moved), "moved {moved}");
}

#[test]
fn a_linker_is_worth_more_under_higher_breakevens_and_rates_do_not_move() {
    let base = market();
    let shocked = base.under(&breakevens(0.0010)).expect("applies");
    let linker = InflationLinkedBond::new(
        usd(),
        "USCPI",
        250.0,
        0.01875,
        LAG,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        d(2026, 1, 15),
        d(2036, 1, 15),
    )
    .expect("well formed");
    let book = Book::new().with(Trade::new(
        "TIPS",
        AnyInstrument::InflationLinkedBond(Box::new(linker)),
        1_000_000.0,
    ));
    let value = |m: &MarketContext| -> f64 {
        let lifted = m.lift::<f64>();
        book.npv_with(&m.view(&lifted).expect("layout"))
            .expect("values")
    };
    assert!(
        value(&shocked) > value(&base),
        "{} vs {}",
        value(&shocked),
        value(&base)
    );

    // Every rate curve is the one the base holds.
    let rates =
        |m: &MarketContext| -> Vec<CurveId> { m.curves().into_iter().map(|(id, _)| id).collect() };
    assert_eq!(rates(&shocked), rates(&base));
    for ((_, a), (_, b)) in shocked.curves().into_iter().zip(base.curves()) {
        assert!(Arc::ptr_eq(&a, &b), "a rate curve was replaced");
    }
}

#[test]
fn a_curve_selector_reaches_only_its_curve() {
    let base = market();
    let one = base
        .under(&Scenario::new("us only").with(
            Selector::Curve(CurveId::Inflation("USCPI".to_owned())),
            Shift::Parallel(0.0010),
        ))
        .expect("applies");
    let at = d(2031, 1, 1);
    assert!(level(&one, "USCPI", at) > level(&base, "USCPI", at));
    assert_eq!(level(&one, "UKRPI", at), level(&base, "UKRPI", at));
}

#[test]
fn every_shape_applies_and_the_layout_is_the_bases() {
    let base = market();
    let at = d(2033, 1, 1);
    for shift in [
        Shift::Parallel(0.0010),
        Shift::Slope {
            level: 0.0005,
            per_year: 0.0001,
            pivot_years: 5.0,
        },
        Shift::Bucket {
            from: d(2032, 1, 1),
            to: d(2034, 1, 1),
            shift: 0.0010,
        },
    ] {
        let shocked = base
            .under(&Scenario::new("shape").with(Selector::Axis(RiskAxis::Inflation), shift))
            .expect("applies");
        assert!(
            level(&shocked, "USCPI", at) > level(&base, "USCPI", at),
            "{shift:?}"
        );
        // History before the anchor never moves.
        assert_eq!(
            level(&shocked, "USCPI", d(2025, 6, 1)),
            level(&base, "USCPI", d(2025, 6, 1))
        );

        let (lb, ls) = (base.lift::<f64>(), shocked.lift::<f64>());
        let (vb, vs) = (
            base.view(&lb).expect("layout"),
            shocked.view(&ls).expect("layout"),
        );
        assert_eq!(vb.input_ids(), vs.input_ids(), "{shift:?}");
    }
}
