//! A cash settlement fixing on the cross of two FX series through USD — EMTA's
//! Cross Currency Settlement Rate — and the nine cross-currency NDF templates
//! that settle on it.
//!
//! The tests cover the fixing source, its one orientation point, the fixings
//! it needs, the rows, and a drafted cross row.

use crate::common::d;
use std::sync::Arc;

use helixrs::instruments::fx::{FixingSource, FxError, Settlement};
use helixrs::statics::calendars::center;
use helixrs::statics::templates::registry::{codes, lookup};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, CurrencyPair, Curve, DayCountFraction, FixingStore,
    FxForward, FxRates, MarketContext, PiecewiseDiscount,
};
use jiff::civil::Date;

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}

fn flat(as_of: Date, z: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2036, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of, date);
            (date, (-z * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(as_of, &pillars).expect("flat"),
    ))
}

/// EUR, KRW and JPY discounting, the USD/KRW, EUR/USD and USD/JPY spots, and
/// any fixings, as of `as_of`.
fn market(as_of: Date, fixings: &[(&str, Date, f64)]) -> MarketContext {
    let mut m = MarketContext::new(as_of)
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(as_of, 0.021))
        // A won or yen leg settled in cash discounts on its offshore curve.
        .with_discount(
            CollateralSpec::under_csa(ccy("KRW"), ccy("USD")),
            flat(as_of, 0.028),
        )
        .with_discount(
            CollateralSpec::under_csa(ccy("JPY"), ccy("USD")),
            flat(as_of, 0.005),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[
                (CurrencyPair::new(ccy("USD"), ccy("KRW")), 1_400.0),
                (CurrencyPair::new(ccy("EUR"), ccy("USD")), 1.10),
                (CurrencyPair::new(ccy("USD"), ccy("JPY")), 150.0),
            ])
            .expect("quotes"),
        );
    if !fixings.is_empty() {
        m = m.with_fixings(FixingStore::from_observations(fixings).expect("fixings"));
    }
    m
}

const FIXING: (i32, u32, u32) = (2026, 12, 1);
fn fixing() -> Date {
    d(FIXING.0, FIXING.1, FIXING.2)
}

/// A EUR 1,000,000 / KRW forward at 1,500, value 3 December 2026, cash-settled
/// in EUR on `source`.
fn eur_krw(source: impl Into<FixingSource>) -> Result<FxForward, FxError> {
    FxForward::new(ccy("EUR"), ccy("KRW"), 1.0e6, 1_500.0, d(2026, 12, 3)).cash_settled(
        source,
        fixing(),
        ccy("EUR"),
    )
}

fn eur_krw_cross() -> FxForward {
    eur_krw(FixingSource::cross("FX-USDKRW", "FX-EURUSD").expect("a cross")).expect("builds")
}

fn npv(forward: &FxForward, m: &MarketContext) -> f64 {
    AnyInstrument::FxForward(forward.clone())
        .npv(m)
        .expect("prices")
}

#[test]
fn a_krw_per_eur_cross_reads_two_series() {
    let after = d(2026, 12, 2);
    let m = market(
        after,
        &[
            ("FX-USDKRW", fixing(), 1_400.0),
            ("FX-EURUSD", fixing(), 1.10),
            ("FX-EURKRW", fixing(), 1_540.0),
        ],
    );
    let cross = npv(&eur_krw_cross(), &m);
    let single = npv(&eur_krw("FX-EURKRW").expect("builds"), &m);
    assert!((cross - single).abs() < 1e-9, "{cross} vs {single}");
    // 1,540 against a 1,500 contract: KRW 40M owed, not zero.
    assert!(cross.abs() > 1.0);
}

#[test]
fn a_jpy_cross_inverts_the_settlement_key() {
    let after = d(2026, 12, 2);
    let store = FixingStore::from_observations(&[
        ("FX-USDKRW", fixing(), 1_400.0),
        ("FX-USDJPY", fixing(), 150.0),
    ])
    .expect("fixings");
    let source = FixingSource::cross("FX-USDKRW", "FX-USDJPY").expect("a cross");
    let fixed = store
        .view::<f64>()
        .observe_source(&source, fixing(), after)
        .expect("reads")
        .expect("printed");
    assert!((fixed - 1_400.0 / 150.0).abs() < 1e-12, "{fixed}");
    // And EUR's key, quoted USD per EUR, inverts to EUR per USD.
    let store = FixingStore::from_observations(&[
        ("FX-USDKRW", fixing(), 1_400.0),
        ("FX-EURUSD", fixing(), 1.10),
    ])
    .expect("fixings");
    let eur = FixingSource::cross("FX-USDKRW", "FX-EURUSD").expect("a cross");
    let fixed = store
        .view::<f64>()
        .observe_source(&eur, fixing(), after)
        .expect("reads")
        .expect("printed");
    assert!((fixed - 1_540.0).abs() < 1e-9, "{fixed}");
}

#[test]
fn one_series_missing_names_itself() {
    let m = market(d(2026, 12, 2), &[("FX-USDKRW", fixing(), 1_400.0)]);
    let err = AnyInstrument::FxForward(eur_krw_cross())
        .npv(&m)
        .expect_err("a gap");
    let text = err.to_string();
    assert!(text.contains("FX-EURUSD"), "{text}");
    assert!(text.contains("2026-12-01"), "{text}");
}

#[test]
fn before_the_fixing_the_cross_costs_nothing() {
    // No fixing stored at all: the parity forward from the EUR/KRW spot, which
    // the store triangulates from USD/KRW and EUR/USD.
    let m = market(d(2026, 10, 6), &[]);
    let cross = npv(&eur_krw_cross(), &m);
    let single = npv(&eur_krw("FX-EURKRW").expect("builds"), &m);
    assert!((cross - single).abs() < 1e-9, "{cross} vs {single}");
    // The physical twin on the cash-settled forward's collateral: the won leg
    // offshore. It values in won, the cash-settled one in the EUR it pays, so
    // the comparison converts at today's EUR/KRW rate: the cross (1.10 x
    // 1,400) carried from its spot date through the euro curve and the won
    // curve under dollar collateral.
    let settled = eur_krw_cross();
    let physical = npv(
        &FxForward::new(ccy("EUR"), ccy("KRW"), 1.0e6, 1_500.0, d(2026, 12, 3))
            .with_collateral(settled.base_collateral, settled.quote_collateral),
        &m,
    );
    let today = m
        .fx_rate_today(
            CurrencyPair::new(ccy("EUR"), ccy("KRW")),
            ccy("EUR"),
            ccy("USD"),
        )
        .expect("a dated cross over held curves");
    assert!((today - 1_540.0).abs() < 1.0 && today != 1_540.0, "{today}");
    assert!(
        (cross * today - physical).abs() < 1e-6,
        "{cross} vs {physical}"
    );
}

#[test]
fn a_cash_settled_forward_values_in_the_currency_it_pays() {
    use helixrs::instruments::Product;
    let cross = eur_krw_cross();
    assert_eq!(cross.currency(), ccy("EUR"));
    let physical = FxForward::new(ccy("EUR"), ccy("KRW"), 1.0e6, 1_500.0, d(2026, 12, 3));
    assert_eq!(physical.currency(), ccy("KRW"));
}

#[test]
fn a_cross_lists_two_keys_on_one_date() {
    let needed = AnyInstrument::FxForward(eur_krw_cross()).fixings_needed(d(2026, 12, 2));
    assert_eq!(
        needed,
        vec![
            ("FX-EURUSD".to_owned(), fixing()),
            ("FX-USDKRW".to_owned(), fixing()),
        ]
    );
}

#[test]
fn a_malformed_cross_is_refused_by_name() {
    let err = FixingSource::cross("FX-EURKRW", "FX-EURUSD").expect_err("no USD leg");
    assert!(err.to_string().contains("FX-EURKRW"));
    // A cross on GBP cannot settle a EUR/KRW forward.
    let gbp = FixingSource::cross("FX-USDKRW", "FX-GBPUSD").expect("a cross");
    assert!(matches!(
        eur_krw(gbp),
        Err(FxError::SourceOutsidePair { .. })
    ));
}

// --- the cross rows -------------------------------------------------------------

fn months(n: i32) -> Period {
    Period::new(n, PeriodUnit::Month)
}

fn cash(forward: &FxForward) -> (&FixingSource, Date, &str) {
    match &forward.settlement {
        Settlement::Cash {
            index,
            fixing_date,
            settle,
        } => (index, *fixing_date, settle.code()),
        other => panic!("cash-settled, got {other:?}"),
    }
}

#[test]
fn a_3m_krw_eur_ndf() {
    let f = lookup("KRW-EUR-NDF")
        .expect("registered")
        .ndf(d(2026, 10, 6), months(3), 1.0e7, 1_540.0, false)
        .expect("drafts");
    assert_eq!((f.base.code(), f.quote.code()), ("EUR", "KRW"));
    assert_eq!(f.base_amount, 1.0e7);
    assert_eq!(f.value_date, d(2027, 1, 8));
    let (source, fixing_date, settle) = cash(&f);
    assert_eq!(fixing_date, d(2027, 1, 6));
    assert_eq!(settle, "EUR");
    assert_eq!(
        source,
        &FixingSource::cross("FX-USDKRW", "FX-EURUSD").expect("a cross")
    );
}

#[test]
fn a_brl_eur_row_fixes_on_brazil_days() {
    let f = lookup("BRL-EUR-NDF")
        .expect("registered")
        .ndf(d(2026, 10, 6), months(3), 1.0e7, 6.0, false)
        .expect("drafts");
    let (source, fixing_date, settle) = cash(&f);
    assert_eq!(settle, "EUR");
    assert_eq!(
        source,
        &FixingSource::cross("FX-USDBRL", "FX-EURUSD").expect("a cross")
    );
    let brazil = center("BRBD");
    let anchored = brazil.adjust(
        f.value_date,
        helixrs::statics::conventions::BusinessDayConvention::Preceding,
    );
    assert_eq!(fixing_date, brazil.add_business_days(anchored, -2));
}

#[test]
fn the_cross_rows_are_registered_and_say_what_they_do_not_know() {
    let rows = [
        ("BRL-EUR-NDF", "BRL09", "EUR", "BRBD", "EUTA"),
        ("CLP-EUR-NDF", "CLP10", "EUR", "CLSA,USNY", "EUTA"),
        ("CNY-EUR-NDF", "CNY01", "EUR", "CNSH.IB", "EUTA"),
        ("COP-EUR-NDF", "COP02", "EUR", "COBO,USNY", "EUTA"),
        ("INR-EUR-NDF", "INR01", "EUR", "INMU", "EUTA"),
        ("INR-GBP-NDF", "INR01", "GBP", "INMU", "GBLO"),
        ("KRW-EUR-NDF", "KRW02", "EUR", "KRSE", "EUTA"),
        ("KRW-JPY-NDF", "KRW02", "JPY", "KRSE", "JPTO"),
        ("TWD-EUR-NDF", "TWD03", "EUR", "TWTA", "EUTA"),
    ];
    for (code, option, settlement, valuation, settles) in rows {
        let Some(AnyTemplate::Ndf(t)) = lookup(code) else {
            panic!("{code} is an NDF row")
        };
        assert!(t.crosses_usd, "{code}");
        assert_eq!(t.rate_option, option, "{code}");
        assert_eq!(t.settlement_ccy.code(), settlement, "{code}");
        assert_eq!(t.valuation_centers, valuation, "{code}");
        assert_eq!(t.settlement_centers, settles, "{code}");
        // EMTA leaves the settlement currency's option to the confirmation.
        assert_eq!(t.settlement_rate_option, None, "{code}");
        assert_eq!(
            (t.max_postponement_days, t.deferral_days, t.cumulative_days),
            (14, 14, 14),
            "{code}"
        );
        assert_eq!(t.fixing_lag, 2, "{code}");
    }
    // No other row crosses, XOF/EUR included.
    let crossing = codes()
        .into_iter()
        .filter(|(g, _, _)| *g == "ndf")
        .filter(|(_, _, code)| matches!(lookup(code), Some(AnyTemplate::Ndf(t)) if t.crosses_usd))
        .count();
    assert_eq!(crossing, rows.len());
}

// --- the cross pair's spot and discount ----------------------------------------

#[test]
fn the_fx_view_triangulates_eur_krw_through_usd() {
    let m = market(d(2026, 10, 6), &[]);
    let rate = m
        .fx()
        .view::<f64>()
        .rate(CurrencyPair::new(ccy("EUR"), ccy("KRW")))
        .expect("triangulated");
    assert!((rate - 1_540.0).abs() < 1e-9, "{rate}");
}

#[test]
fn krw_under_eur_triangulates_through_usd_on_the_shipped_recipes() {
    use helixrs::statics::recipes::{CurveRecipe, CurveRecipes};
    let key = CollateralSpec::under_csa(ccy("KRW"), ccy("EUR"));
    // The sources through USD are EUR's own curve, KRW under USD (an offshore
    // recipe) and EUR under USD (the one curve the EUR/USD collateral market
    // is solved as), so the cross closes through USD on the shipped recipes
    // alone: the book accepts the declaration with no other overlay.
    let mut book = CurveRecipes::with_defaults();
    assert!(book.resolve(&key).is_none(), "not shipped directly");
    book.insert(
        key.clone(),
        CurveRecipe::new("KRW").with_discount_via("USD"),
    )
    .expect("every source resolves untriangulated");
    let declared = book.resolve(&key).expect("declared");
    assert_eq!(declared.discount_via(), Some("USD"));
}

#[test]
fn a_reoriented_cross_reads_its_fixing_turned() {
    // KRW-based, the cross is read per KRW, as the single EUR/KRW key is.
    let m = market(
        d(2026, 12, 2),
        &[
            ("FX-USDKRW", fixing(), 1_400.0),
            ("FX-EURUSD", fixing(), 1.10),
            ("FX-EURKRW", fixing(), 1_540.0),
        ],
    );
    let cross = npv(&eur_krw_cross().reoriented(), &m);
    let single = npv(&eur_krw("FX-EURKRW").expect("builds").reoriented(), &m);
    assert!((cross - single).abs() < 1e-9, "{cross} vs {single}");
}

/// A swap whose far leg settles in EUR values in won, its near leg's quote
/// currency: the far leg's EUR value converts at today's EUR/KRW rate.
#[test]
fn a_swap_with_a_cash_settled_far_leg_converts_it_into_the_near_currency() {
    use helixrs::instruments::Product;
    use helixrs::instruments::fx::FxSwap;
    let m = market(d(2026, 10, 6), &[]);
    let far = eur_krw_cross();
    let near = FxForward::new(ccy("EUR"), ccy("KRW"), -1.0e6, 1_490.0, d(2026, 10, 8))
        .with_collateral(far.base_collateral.clone(), far.quote_collateral.clone());
    let swap = FxSwap::new(near.clone(), far.clone()).expect("a swap");
    assert_eq!(swap.currency(), ccy("KRW"));
    let value = AnyInstrument::FxSwap(swap).npv(&m).expect("prices");
    let today = m
        .fx_rate_today(
            CurrencyPair::new(ccy("EUR"), ccy("KRW")),
            ccy("EUR"),
            ccy("USD"),
        )
        .expect("a dated cross over held curves");
    let by_hand = npv(&near, &m) + npv(&far, &m) * today;
    assert!((value - by_hand).abs() < 1e-6, "{value} vs {by_hand}");
}
