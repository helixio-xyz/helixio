//! FX spot scenarios, verified.
//!
//! An FX leg moves a quoted spot relatively — `S → S·(1 + Δ)` in the
//! direction the selector names — and the store's one-direction-per-pair layout makes a pair
//! named against its stored direction move by `1/(1 + Δ)` underneath.
//! Crosses follow the legs they are triangulated through; a cross the market
//! only derives cannot move alone and is refused by name. Rate curves are held.

use crate::common::d;
use std::sync::Arc;

use helixrs::{
    AnyInstrument, Book, CollateralSpec, CurrencyPair, Curve, DayCountFraction, FxForward, FxRates,
    MarketContext, PiecewiseDiscount, RiskAxis, Scenario, ScenarioError, Selector, Shift, Trade,
};
use jiff::civil::Date;

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn pair(base: &str, quote: &str) -> CurrencyPair {
    CurrencyPair::new(ccy(base), ccy(quote))
}

fn valuation() -> Date {
    d(2026, 1, 1)
}

fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

/// EUR/USD 1.10 and USD/JPY 150 quoted; EUR/JPY only derived.
fn market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("USD")), Arc::new(flat(0.045)))
        .with_discount(CollateralSpec::Currency(ccy("EUR")), Arc::new(flat(0.025)))
        .with_fx_rates(
            FxRates::from_quotes(&[(pair("EUR", "USD"), 1.10), (pair("USD", "JPY"), 150.0)])
                .expect("well formed"),
        )
}

fn rate(m: &MarketContext, p: CurrencyPair) -> f64 {
    m.fx().view::<f64>().rate(p).expect("quoted or derived")
}

fn shocked(selector: Selector, shift: f64) -> Result<MarketContext, ScenarioError> {
    market().under(&Scenario::new("fx").with(selector, Shift::Parallel(shift)))
}

#[test]
fn one_pair_moves_by_its_relative_shift_both_ways_round() {
    let m = shocked(Selector::FxPair(pair("EUR", "USD")), 0.05).expect("applies");
    assert!((rate(&m, pair("EUR", "USD")) - 1.155).abs() < 1e-12);
    assert!((rate(&m, pair("USD", "EUR")) - 1.0 / 1.155).abs() < 1e-12);
    // The other quote is where it was.
    assert_eq!(rate(&m, pair("USD", "JPY")), 150.0);
}

#[test]
fn a_pair_named_against_its_stored_direction_moves_in_the_named_one() {
    let base = market();
    let m = shocked(Selector::FxPair(pair("JPY", "USD")), 0.10).expect("applies");
    let moved = rate(&m, pair("JPY", "USD")) / rate(&base, pair("JPY", "USD"));
    assert!((moved - 1.10).abs() < 1e-12, "{moved}");
}

#[test]
fn crosses_follow_their_legs_and_the_axis_moves_every_quote() {
    let base = market();
    let m = shocked(Selector::FxPair(pair("EUR", "USD")), 0.05).expect("applies");
    let cross = rate(&m, pair("EUR", "JPY")) / rate(&base, pair("EUR", "JPY"));
    assert!((cross - 1.05).abs() < 1e-12, "{cross}");

    let all = shocked(Selector::Axis(RiskAxis::Fx), 0.01).expect("applies");
    for p in [pair("EUR", "USD"), pair("USD", "JPY")] {
        assert!((rate(&all, p) / rate(&base, p) - 1.01).abs() < 1e-12);
    }
}

#[test]
fn a_forward_reprices_and_rates_are_held() {
    let base = market();
    let forward = FxForward::new(ccy("EUR"), ccy("USD"), 1_000_000.0, 1.10, d(2027, 1, 1));
    let book = Book::new().with(Trade::new("FWD", AnyInstrument::FxForward(forward), 1.0));
    let value = |m: &MarketContext| {
        let lifted = m.lift::<f64>();
        book.npv_with(&m.view(&lifted).expect("layout"))
            .expect("values")
    };
    let up = base
        .under(
            &Scenario::new("fx").with(Selector::FxPair(pair("EUR", "USD")), Shift::Parallel(0.01)),
        )
        .expect("applies");
    assert!(
        value(&up) > value(&base),
        "long EUR gains when EUR/USD rises"
    );

    for ((ia, a), (ib, b)) in up.curves().into_iter().zip(base.curves()) {
        assert_eq!(ia, ib);
        assert!(Arc::ptr_eq(&a, &b), "a rate curve was replaced");
    }
    let (lb, lu) = (base.lift::<f64>(), up.lift::<f64>());
    assert_eq!(
        base.view(&lb).expect("layout").input_ids(),
        up.view(&lu).expect("layout").input_ids()
    );
}

#[test]
fn what_an_fx_leg_cannot_move_it_refuses() {
    let err = shocked(Selector::FxPair(pair("EUR", "JPY")), 0.05).expect_err("a derived cross");
    assert!(matches!(err, ScenarioError::UnquotedPair { pair: p } if p == pair("EUR", "JPY")));
    assert!(err.to_string().contains("EUR/JPY"), "{err}");

    let err = shocked(Selector::FxPair(pair("EUR", "USD")), -1.0).expect_err("to zero");
    assert!(matches!(err, ScenarioError::NonPositiveSpot { .. }));

    let err = market()
        .under(&Scenario::new("fx").with(
            Selector::Axis(RiskAxis::Fx),
            Shift::Slope {
                level: 0.0,
                per_year: 0.01,
                pivot_years: 1.0,
            },
        ))
        .expect_err("a spot has no tenor");
    assert!(matches!(
        err,
        ScenarioError::UnsupportedShape { shape: "slope", .. }
    ));
}

#[test]
fn a_selector_reads_back_what_it_prints() {
    for selector in [
        Selector::Axis(RiskAxis::Fx),
        Selector::Axis(RiskAxis::Rate),
        Selector::FxPair(pair("EUR", "USD")),
        Selector::Curve("projection(USD-SOFR)".parse().expect("a curve")),
        Selector::Curve("inflation(USCPI)".parse().expect("a curve")),
    ] {
        let text = selector.to_string();
        assert_eq!(text.parse::<Selector>(), Ok(selector.clone()), "{text}");
    }
    assert_eq!(
        "fx(EURUSD)".parse::<Selector>(),
        Ok(Selector::FxPair(pair("EUR", "USD")))
    );
    let err = "vega".parse::<Selector>().expect_err("names nothing");
    assert!(err.to_string().contains("fx(BASE/QUOTE)"), "{err}");
    assert!("fx(EUR/EUR)".parse::<Selector>().is_err());
}

// --- an FX-implied curve: hold the rates, or the outrights ------------------------

/// EUR discounts on its own curve; USD discounts on a curve implied from it
/// by EUR/USD 1.10 and outrights consistent with 4.5% against 2.5%.
fn implied_market() -> MarketContext {
    let outright = |date: Date| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
        1.10 * ((0.045 - 0.025) * t).exp()
    };
    let forwards: Vec<(Date, f64)> = [d(2027, 1, 1), d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| (date, outright(date)))
        .collect();
    let implied =
        helixrs::curves::binary::FxImplied::new(flat(0.025), 1.10, valuation(), &forwards)
            .expect("well formed")
            .with_pair(pair("EUR", "USD"));
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("EUR")), Arc::new(flat(0.025)))
        .with_discount(
            CollateralSpec::Currency(ccy("USD")),
            Arc::new(Curve::FxImplied(implied)),
        )
        .with_fx_rates(FxRates::from_quotes(&[(pair("EUR", "USD"), 1.10)]).expect("well formed"))
}

/// With the outrights held, an FX shock moves the implied curve's spot with
/// the pair's, and its P&L is the AD FX delta's first order — the pair's row
/// and the curve's spot row together. Holding the implied rates instead (the
/// default) moves only the pair, and the two disagree.
#[test]
fn holding_outrights_makes_an_fx_shock_the_ad_delta() {
    let m = implied_market();
    let forward = FxForward::new(ccy("EUR"), ccy("USD"), 1_000_000.0, 1.12, d(2027, 6, 1));
    let book = Book::new().with(Trade::new("FWD", AnyInstrument::FxForward(forward), 1.0));
    let value = |m: &MarketContext| {
        let lifted = m.lift::<f64>();
        book.npv_with(&m.view(&lifted).expect("layout"))
            .expect("values")
    };
    let (_, risk) = book.risk_on(&m).expect("risks");
    let rows: Vec<_> = risk.on_axis(RiskAxis::Fx);
    assert_eq!(
        rows.len(),
        2,
        "the pair's spot and the implied curve's: {rows:?}"
    );
    let ad: f64 = rows.iter().map(|e| e.value).sum();

    let h = 1e-5;
    let bumped = |holding_outrights: bool, s: f64| {
        let mut scenario =
            Scenario::new("fx").with(Selector::Axis(RiskAxis::Fx), Shift::Parallel(s));
        if holding_outrights {
            scenario = scenario.holding_outrights();
        }
        value(&m.under(&scenario).expect("applies"))
    };
    let per_spot = |held: bool| (bumped(held, h) - bumped(held, -h)) / (2.0 * h * 1.10);
    let outrights_held = per_spot(true);
    assert!(
        (outrights_held - ad).abs() < 1e-6 * ad.abs(),
        "outrights held {outrights_held} vs AD {ad}"
    );
    let rates_held = per_spot(false);
    assert!(
        (rates_held - ad).abs() > 1e-3 * ad.abs(),
        "holding the rates should miss the curve's spot row: {rates_held} vs {ad}"
    );

    // A pair leg reaches the curve stating that pair, either way round.
    let pair_leg = m
        .under(
            &Scenario::new("pair")
                .with(Selector::FxPair(pair("USD", "EUR")), Shift::Parallel(0.01))
                .holding_outrights(),
        )
        .expect("applies");
    let Some(Curve::FxImplied(moved)) = pair_leg
        .curve(&helixrs::CurveId::Discount(CollateralSpec::Currency(ccy(
            "USD",
        ))))
        .map(|(c, _)| c.as_ref().clone())
    else {
        panic!("the implied curve is still pinned");
    };
    assert!(
        (moved.spot() - 1.10 / 1.01).abs() < 1e-14,
        "{}",
        moved.spot()
    );
}
