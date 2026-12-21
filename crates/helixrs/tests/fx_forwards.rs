//! FX forwards and swaps, verified: the seam's second discount, the swap's
//! validations, covered interest parity and the fixing rule, risk on the spot
//! and both curves, cross-mode identity, and the reference tie-outs.
//!
//! # The reference fixture
//!
//! Figures recorded at full precision: valuation
//! 2026-01-01, buy 1,000,000 EUR against USD at 1.10 for 2026-07-01, spot 1.10,
//! flat continuously-compounded USD 4.5% and EUR 2.5%. Recorded: physical NPV
//! **10,483.8188** USD off the pair's spot date, 2026-01-05 (the from-today
//! reading is 10,721.9181), and the NDF the same before its fixing; a fixed NDF
//! valued on its value date at fixing 1.20 is **100,000.0000** whatever the
//! spot.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.
//! The physical forward's value is also an independent hand calculation: the
//! covered-parity formula written out in `the_reference_figures_are_reproduced`.

use crate::common::pricing::npv;
use crate::common::{d, eur, usd};
use jiff::civil::Date;

use helixrs::{
    AnyInstrument, Book, CurrencyPair, DayCountFraction, FixingStore, FxError, FxForward, FxRates,
    FxSwap, MarketInputId, RiskAxis, Trade,
};

use helixrs::market::risk::axis_of;

use helixrs::{
    CollateralSpec, Curve, MarketContext, PiecewiseDiscount, Priceable, PricingError,
    PricingRiskFactors, RiskFactors, YieldCurve, fair_forward_rate,
};

const VALUE_DATE: (i32, u32, u32) = (2026, 7, 1);
const NOTIONAL: f64 = 1_000_000.0;
const CONTRACT: f64 = 1.10;
const SPOT: f64 = 1.10;
const FIXING_INDEX: &str = "FX-EURUSD";

fn value_date() -> Date {
    d(VALUE_DATE.0, VALUE_DATE.1, VALUE_DATE.2)
}

/// A flat continuously-compounded curve referenced at `valuation`.
fn flat(valuation: Date, z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("flat"))
}

/// USD 4.5%, EUR 2.5%, EURUSD spot, optionally a published fixing.
fn market(valuation: Date, spot: f64, fixing: Option<(Date, f64)>) -> MarketContext {
    let mut m = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd()),
            std::sync::Arc::new(flat(valuation, 0.045)),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            std::sync::Arc::new(flat(valuation, 0.025)),
        )
        // The same curve under dollar collateral: what a cash-settled leg in
        // euro discounts on, so an NDF and its physical twin agree.
        .with_discount(
            CollateralSpec::under_csa(eur(), usd()),
            std::sync::Arc::new(flat(valuation, 0.025)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), spot)]).expect("well formed"),
        );
    if let Some((date, rate)) = fixing {
        m = m.with_fixings(
            FixingStore::from_observations(&[(FIXING_INDEX, date, rate)]).expect("well formed"),
        );
    }
    m
}

fn forward() -> FxForward {
    FxForward::new(eur(), usd(), NOTIONAL, CONTRACT, value_date())
}

fn ndf() -> FxForward {
    forward()
        .cash_settled(FIXING_INDEX, d(2026, 6, 29), usd())
        .expect("USD is in the pair")
}

// --- the seam -----------------------------------------------------------------

#[test]
fn a_missing_foreign_curve_fails_like_a_missing_primary() {
    let no_eur = MarketContext::new(d(2026, 1, 1))
        .with_discount(
            CollateralSpec::Currency(usd()),
            std::sync::Arc::new(flat(d(2026, 1, 1), 0.045)),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), SPOT)]).expect("well formed"),
        );
    let lifted = no_eur.lift::<f64>();
    let view = no_eur.view(&lifted).expect("layout");
    let Err(err) = view.resolve(&forward().risk_factors().expect("declares")) else {
        panic!("a market without the EUR curve must not resolve")
    };
    match err {
        PricingError::MissingCurve { key, .. } => assert!(key.contains("EUR"), "{key}"),
        other => panic!("wrong error: {other}"),
    }
    // Undeclared products are untouched: the same factors without the
    // foreign key resolve fine.
    let f = forward();
    let quote_only = RiskFactors::discounted_by(&f.quote_collateral);
    assert!(view.resolve(&quote_only).is_ok());
}

// --- the instruments ----------------------------------------------------------

#[test]
fn a_malformed_swap_is_refused_by_rule() {
    let near = forward();
    let far_ok = FxForward::new(eur(), usd(), -NOTIONAL, 1.12, d(2027, 1, 1));
    assert!(FxSwap::new(near.clone(), far_ok.clone()).is_ok());

    let other_pair = FxForward::new(usd(), eur(), -NOTIONAL, 0.9, d(2027, 1, 1));
    assert_eq!(
        FxSwap::new(near.clone(), other_pair).err(),
        Some(FxError::MixedPairs)
    );

    let same_direction = FxForward::new(eur(), usd(), NOTIONAL, 1.12, d(2027, 1, 1));
    assert_eq!(
        FxSwap::new(near.clone(), same_direction).err(),
        Some(FxError::SameDirection)
    );

    let earlier = FxForward::new(eur(), usd(), -NOTIONAL, 1.12, d(2026, 3, 1));
    assert!(matches!(
        FxSwap::new(near.clone(), earlier).err(),
        Some(FxError::NonAscendingDates { .. })
    ));

    let other_collateral = far_ok.with_collateral(
        CollateralSpec::Currency(usd()),
        CollateralSpec::Currency(usd()),
    );
    assert_eq!(
        FxSwap::new(near, other_collateral).err(),
        Some(FxError::MixedCollateral)
    );

    assert!(matches!(
        forward().cash_settled(
            FIXING_INDEX,
            d(2026, 6, 29),
            "GBP".parse().expect("a currency")
        ),
        Err(FxError::SettlementOutsidePair { .. })
    ));
}

// --- pricing ------------------------------------------------------------------

#[test]
fn a_forward_at_its_fair_rate_is_worth_nothing() {
    let m = market(d(2026, 1, 1), SPOT, None);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    // The view carries the declaration it was resolved for, so the instrument
    // that reported it must outlive the view rather than being a temporary.
    let declaring = forward();
    let resolved = view
        .resolve(&declaring.risk_factors().expect("declares"))
        .expect("resolves");
    let fair: f64 = fair_forward_rate(&forward(), &resolved).expect("parity");
    let at_fair = FxForward::new(eur(), usd(), NOTIONAL, fair, value_date());
    let value: f64 = at_fair.npv(&resolved).expect("prices");
    assert!(
        value.abs() < 1e-9 * NOTIONAL,
        "NPV at the fair rate: {value}"
    );
    // And the parity forward depends on both curves: a flat-rate market has
    // F = S·e^{(r_q − r_b)τ}, above spot when the quote rate is higher.
    assert!(
        fair > SPOT,
        "USD 4.5% over EUR 2.5% puts the forward above spot"
    );
}

#[test]
fn a_fixed_ndf_ignores_the_spot_and_a_missing_fixing_is_typed() {
    // Valued the day before the value date with the fixing published: the
    // value is (fixing − contract)·N discounted one day, at any spot.
    let fixing = (d(2026, 6, 29), 1.20);
    let eve = value_date() - jiff::Span::new().days(1);
    let values: Vec<f64> = [1.05, 1.20, 1.35]
        .into_iter()
        .map(|spot| npv(&ndf(), &market(eve, spot, Some(fixing))))
        .collect();
    let df = (-0.045_f64 / 365.0).exp();
    for v in &values {
        assert!(
            (v - 100_000.0 * df).abs() < 1e-6,
            "fixed NDF {v} vs 100,000·DF"
        );
    }
    assert_eq!(values[0], values[1]);
    assert_eq!(values[1], values[2]);

    // Past the fixing date with nothing published: the store's own error.
    let m = market(eve, SPOT, None);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let declaring = ndf();
    let resolved = view
        .resolve(&declaring.risk_factors().expect("declares"))
        .expect("resolves");
    match ndf().npv(&resolved) {
        Err(PricingError::MarketData(e)) => assert!(e.to_string().contains(FIXING_INDEX), "{e}"),
        other => panic!("expected the fixings store's error, got {other:?}"),
    }
}

/// On the fixing date itself the fixing may not have printed yet: the NDF
/// values off the parity forward until it has, then off the print.
#[test]
fn an_ndf_fixing_today_reads_the_print_once_it_is_out() {
    let fixing_date = d(2026, 6, 29);
    let unprinted = market(fixing_date, SPOT, None);
    let physical = npv(&forward(), &unprinted);
    let cash = npv(&ndf(), &unprinted);
    assert!(
        (physical - cash).abs() < 1e-9 * physical.abs().max(1.0),
        "unprinted NDF {cash} should equal the physical forward {physical}"
    );

    let printed = market(fixing_date, SPOT, Some((fixing_date, 1.20)));
    let at_print = npv(&ndf(), &printed);
    let at_other_spot = npv(
        &ndf(),
        &market(fixing_date, 1.35, Some((fixing_date, 1.20))),
    );
    // Fixed at the print, so the spot no longer moves it.
    assert_eq!(at_print, at_other_spot);
    assert!(
        at_print > 0.0,
        "1.20 over a 1.10 contract is a gain: {at_print}"
    );
}

#[test]
fn a_swap_is_its_near_plus_its_far_exactly() {
    let m = market(d(2026, 1, 1), SPOT, None);
    let near = forward();
    let far = FxForward::new(eur(), usd(), -NOTIONAL, 1.12, d(2027, 1, 1));
    let swap = FxSwap::new(near.clone(), far.clone()).expect("well formed");
    assert_eq!(npv(&swap, &m), npv(&near, &m) + npv(&far, &m));
}

// --- risk, identity, tie-outs -------------------------------------------------

#[test]
fn risk_lands_on_the_spot_and_both_curves() {
    let m = market(d(2026, 1, 1), SPOT, None);
    let book = Book::new()
        .with(Trade::new(
            "FX-001",
            AnyInstrument::FxForward(forward()),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&m).expect("values and risks");
    let spot_row = risk
        .entries()
        .iter()
        .find(|e| matches!(e.id, MarketInputId::FxSpot { .. }))
        .expect("a spot row");
    // ∂V/∂S: the base notional at the value date, carried through the two
    // factors to the quote's settlement — the quote is for its spot date.
    let settle = m
        .fx_settlement(CurrencyPair::new(eur(), usd()))
        .expect("a dated quote");
    let eur_curve = flat(d(2026, 1, 1), 0.025);
    let usd_curve = flat(d(2026, 1, 1), 0.045);
    let df = |curve: &Curve, at: Date| curve.view::<f64>().discount(at).expect("in range");
    let analytic =
        NOTIONAL * df(&eur_curve, value_date()) * df(&usd_curve, settle) / df(&eur_curve, settle);
    assert!(
        (spot_row.value - analytic).abs() <= 1e-12 * analytic,
        "spot delta {} vs base·DF_base·DF_quote(settle)/DF_base(settle) {analytic}",
        spot_row.value
    );
    let rate_rows = risk
        .entries()
        .iter()
        .filter(|e| axis_of(&e.id) == Some(RiskAxis::Rate) && e.value != 0.0)
        .count();
    assert!(
        rate_rows >= 2,
        "expected rows on both curves, got {rate_rows}"
    );
}

/// Every curve-node row agrees with a central bump of that parameter, the
/// first node of each curve included: the quote's settlement factors reach
/// the rate axis through the curve they came from, not through the FX row.
#[test]
fn rate_rows_agree_with_a_bump_of_each_node() {
    let m = market(d(2026, 1, 1), SPOT, None);
    let book = Book::new()
        .with(Trade::new(
            "FX-001",
            AnyInstrument::FxForward(forward()),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&m).expect("values and risks");
    let base = m.lift::<f64>();
    let ids = m.view(&base).expect("layout").input_ids();
    let value_with = |index: usize, by: f64| {
        let mut lifted = m.lift::<f64>();
        lifted.parameters_mut()[index] += by;
        book.npv_with(&m.view(&lifted).expect("layout"))
            .expect("a value")
    };
    let h = 1e-6;
    let mut first_nodes = 0;
    for row in risk
        .entries()
        .iter()
        .filter(|e| matches!(e.id, MarketInputId::CurveNode { .. }))
    {
        let index = ids.iter().position(|id| *id == row.id).expect("laid out");
        let bumped = (value_with(index, h) - value_with(index, -h)) / (2.0 * h);
        assert!(
            (row.value - bumped).abs() <= 1e-6 * row.value.abs() + 1e-3,
            "{:?}: {} vs bump {bumped}",
            row.id,
            row.value
        );
        if matches!(row.id, MarketInputId::CurveNode { node_index: 0, .. }) && row.value != 0.0 {
            first_nodes += 1;
        }
    }
    assert_eq!(
        first_nodes, 2,
        "the first node of each discount curve carries a row"
    );
}

/// The reference figure, re-derived by hand from parity with the quote
/// settling on its spot date: `N · (S_today · DF_eur(T)/DF_usd(T) − K) ·
/// DF_usd(T)`, `S_today = S · DF_usd(settle)/DF_eur(settle)`. Off New Year's
/// Day the pair settles 2026-01-05, and the four days of 2% differential
/// move the valuation-date reference of 10,721.9181 by about 238.
#[test]
fn the_reference_figures_are_reproduced() {
    let valuation = d(2026, 1, 1);
    let m = market(valuation, SPOT, None);
    let settle = m
        .fx_settlement(CurrencyPair::new(eur(), usd()))
        .expect("a dated quote");
    assert_eq!(settle, d(2026, 1, 5), "T+2 off a holiday Thursday");
    let (eur_curve, usd_curve) = (flat(valuation, 0.025), flat(valuation, 0.045));
    let df = |curve: &Curve, at: Date| curve.view::<f64>().discount(at).expect("in range");
    let today = SPOT * df(&usd_curve, settle) / df(&eur_curve, settle);
    let parity = today * df(&eur_curve, value_date()) / df(&usd_curve, value_date());
    let expected = NOTIONAL * (parity - CONTRACT) * df(&usd_curve, value_date());
    assert!((expected - 10_483.818_8).abs() < 5e-5, "by hand {expected}");
    let physical = npv(&forward(), &m);
    assert!(
        (physical - expected).abs() < 1e-9,
        "physical {physical} vs by hand {expected}"
    );
    let cash = npv(&ndf(), &m);
    assert!(
        (cash - expected).abs() < 1e-9,
        "NDF {cash} vs by hand {expected}"
    );
    // Compare with spot treated as settling on the valuation date.
    let from_today = NOTIONAL
        * (SPOT * df(&eur_curve, value_date()) / df(&usd_curve, value_date()) - CONTRACT)
        * df(&usd_curve, value_date());
    assert!((from_today - 10_721.918_1).abs() < 5e-5, "{from_today}");
}

#[test]
fn a_cash_settled_far_leg_is_par_at_its_printed_fixing() {
    use helixrs::instruments::Product;
    // Valued on the far leg's fixing date with 1.20 printed: the par far
    // rate is the one that nets to nothing against the print, settled in
    // either currency, and it is not the parity forward any more.
    let as_of = d(2026, 6, 29);
    let m = market(as_of, SPOT, Some((as_of, 1.20)));
    let par = |p: &FxSwap| {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&p.risk_factors().expect("declares"))
            .expect("resolves");
        p.par_rate(&resolved).expect("a par rate")
    };
    let physical = FxSwap::new(
        FxForward::new(eur(), usd(), NOTIONAL, SPOT, d(2026, 6, 30)),
        FxForward::new(eur(), usd(), -NOTIONAL, 1.12, value_date()),
    )
    .expect("well formed");
    let parity = par(&physical);
    for settle in [usd(), eur()] {
        let far = FxForward::new(eur(), usd(), -NOTIONAL, 1.12, value_date())
            .cash_settled(FIXING_INDEX, as_of, settle)
            .expect("in the pair");
        // The near leg on the far leg's collateral, as an NDF calibration instrument's is.
        let near = FxForward::new(eur(), usd(), NOTIONAL, SPOT, d(2026, 6, 30))
            .with_collateral(far.base_collateral.clone(), far.quote_collateral.clone());
        let swap = FxSwap::new(near, far).expect("well formed");
        let rate = par(&swap);
        let Some(AnyInstrument::FxSwap(at_par)) = swap.restruck_at_rate(rate) else {
            panic!("restrikes")
        };
        let value = npv(&at_par, &m);
        assert!(value.abs() < 1e-6, "{settle}: {value} at {rate}");
        assert!((rate - parity).abs() > 1e-3, "{settle}: {rate} vs {parity}");
    }
}

/// Once the near leg has settled the swap is its far leg; on its own value
/// date a forward is settled too.
#[test]
fn a_seasoned_swap_is_its_far_leg() {
    let near = forward();
    let far = FxForward::new(eur(), usd(), -NOTIONAL, 1.12, d(2027, 1, 1));
    let swap = FxSwap::new(near.clone(), far.clone()).expect("well formed");
    let after = market(value_date() + jiff::Span::new().days(8), SPOT, None);
    assert_eq!(npv(&swap, &after), npv(&far, &after));
    assert_eq!(npv(&near, &market(value_date(), SPOT, None)), 0.0);
}

/// A book translates a trade's value into its reporting currency at today's
/// rate, each currency on its curve under the trade's collateral — its own
/// here — and refuses a reporting currency the market holds no curve for.
#[test]
fn a_book_reports_at_todays_rate_and_names_a_missing_reporting_curve() {
    use helixrs::swap_builder_on_index;
    let valuation = d(2026, 1, 1);
    // Spot off New Year's Day: the Monday, two New York business days on.
    let spot = d(2026, 1, 5);
    let swap = swap_builder_on_index(spot, d(2031, 1, 6), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.05)
        .build()
        .expect("well specified");
    let usd_curve = flat(valuation, 0.045);
    let m = market(valuation, SPOT, None)
        .with_projection("USD-SOFR", std::sync::Arc::new(usd_curve.clone()));
    let in_usd = Book::new()
        .with(Trade::new("usd-swap", swap.clone(), 1.0))
        .reporting_in(usd());
    let in_eur = Book::new()
        .with(Trade::new("usd-swap", swap.clone(), 1.0))
        .reporting_in(eur());
    let (usd_value, eur_value) = (
        in_usd.npv_on(&m).expect("prices"),
        in_eur.npv_on(&m).expect("prices"),
    );
    let settle = m
        .fx_settlement(CurrencyPair::new(eur(), usd()))
        .expect("a dated quote");
    let df = |curve: &Curve, at: Date| curve.view::<f64>().discount(at).expect("in range");
    let eur_curve = flat(valuation, 0.025);
    // USD per EUR today, carried from settlement; a dollar value divides by it.
    let today = SPOT * df(&usd_curve, settle) / df(&eur_curve, settle);
    assert!(usd_value.abs() > 1.0, "{usd_value}");
    assert!(
        (eur_value - usd_value / today).abs() < 1e-9 * usd_value.abs(),
        "{eur_value} vs {usd_value} / {today}"
    );
    assert!(
        (eur_value - usd_value / SPOT).abs() > 1e-6 * usd_value.abs(),
        "the quote itself is not the rate a book translates at"
    );
    // No euro curve: nothing to carry the quote through, and the refusal
    // names the key the market lacks.
    let bare = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd()),
            std::sync::Arc::new(usd_curve.clone()),
        )
        .with_projection("USD-SOFR", std::sync::Arc::new(usd_curve))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), SPOT)]).expect("well formed"),
        );
    let err = in_eur
        .npv_on(&bare)
        .expect_err("no euro curve to carry the quote through");
    assert!(err.to_string().contains("discount(EUR)"), "{err}");
    assert!(
        in_usd.npv_on(&bare).is_ok(),
        "the dollar book needs no conversion"
    );
}
