//! Non-deliverable FX options: the vanilla with a cash settlement at a fixing,
//! and the 37 EMTA NDO templates that draft one.
//!
//! The tests cover the two pricing branches, the fixings needed, the rows and
//! the drafting verb. The physical option's reference figures are pinned in
//! `fx_options.rs`.

use crate::common::d;
use std::sync::Arc;

use helixrs::instruments::Product;
use helixrs::instruments::fx::{FixingSource, Settlement};
use helixrs::models::analytic::OptionKind;
use helixrs::statics::templates::registry::{codes, lookup};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, CurrencyPair, Curve, DayCountFraction,
    DeltaConvention, FixingStore, FxOption, FxRates, FxVolSmile, FxVolSurface, MarketContext,
    PiecewiseDiscount, Strike, YieldCurve,
};
use jiff::civil::Date;

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn months(n: i32) -> Period {
    Period::new(n, PeriodUnit::Month)
}

const NOTIONAL: f64 = 1.0e7;

fn flat(as_of: Date, z: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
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

/// USD and KRW discounting, the USD/KRW spot, a flat-smile surface at `vol`,
/// and any fixings, as of `as_of`.
fn market(as_of: Date, spot: f64, vol: f64, fixings: &[(&str, Date, f64)]) -> MarketContext {
    let pair = CurrencyPair::new(ccy("USD"), ccy("KRW"));
    let smile = || FxVolSmile::from_quotes(vol, 0.0, 0.0).expect("well formed");
    let surface = FxVolSurface::new(
        pair,
        DeltaConvention::Fwd,
        as_of,
        vec![
            (as_of + jiff::Span::new().days(90), smile()),
            (as_of + jiff::Span::new().days(450), smile()),
        ],
    )
    .expect("well formed");
    let mut m = MarketContext::new(as_of)
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(as_of, 0.042))
        .with_discount(CollateralSpec::Currency(ccy("KRW")), flat(as_of, 0.028))
        // The same curve offshore: a cash-settled option's won leg reads it.
        .with_discount(
            CollateralSpec::under_csa(ccy("KRW"), ccy("USD")),
            flat(as_of, 0.028),
        )
        .with_fx_rates(FxRates::from_quotes(&[(pair, spot)]).expect("quotes"))
        .with_fx_vols(surface);
    if !fixings.is_empty() {
        m = m.with_fixings(FixingStore::from_observations(fixings).expect("fixings"));
    }
    m
}

/// A USD call / KRW put on 10M USD struck at 1,385, fixing 6 January 2027 and
/// delivering 8 January, physical or cash-settled in `settle`.
fn option(settle: Option<&str>) -> FxOption {
    let o = FxOption::new(
        ccy("USD"),
        ccy("KRW"),
        NOTIONAL,
        OptionKind::Call,
        d(2027, 1, 6),
        d(2027, 1, 8),
        Strike::Absolute(1_385.0),
    );
    match settle {
        None => o,
        Some(code) => o
            .cash_settled("FX-USDKRW", d(2027, 1, 6), ccy(code))
            .expect("in the pair"),
    }
}

fn npv(o: &FxOption, m: &MarketContext) -> f64 {
    AnyInstrument::FxOption(o.clone()).npv(m).expect("prices")
}

#[test]
fn an_unfixed_ndo_equals_the_vanilla() {
    let m = market(d(2026, 10, 6), 1_385.0, 0.12, &[]);
    let vanilla = npv(&option(None), &m);
    // Settled in dollars it values in dollars, at today's rate.
    let today = m
        .fx_rate_today(
            CurrencyPair::new(ccy("USD"), ccy("KRW")),
            ccy("USD"),
            ccy("KRW"),
        )
        .expect("today");
    for (settle, spot) in [("KRW", 1.0), ("USD", today)] {
        let ndo = npv(&option(Some(settle)), &m) * spot;
        assert!(
            (ndo - vanilla).abs() < 1e-9 * vanilla.abs(),
            "{settle}: {ndo} vs {vanilla}"
        );
    }
}

#[test]
fn a_fixed_ndo_ignores_spot_and_vol() {
    let as_of = d(2027, 1, 7);
    let printed = [("FX-USDKRW", d(2027, 1, 6), 1_400.0)];
    let usd_df = flat(as_of, 0.042)
        .view::<f64>()
        .discount(d(2027, 1, 8))
        .expect("df");
    let krw_df = flat(as_of, 0.028)
        .view::<f64>()
        .discount(d(2027, 1, 8))
        .expect("df");
    for (spot, vol) in [(1_390.0, 0.10), (1_450.0, 0.25)] {
        let m = market(as_of, spot, vol, &printed);
        // In KRW, discounted on the KRW curve.
        let in_krw = npv(&option(Some("KRW")), &m);
        let expected = NOTIONAL * 15.0 * krw_df;
        assert!((in_krw - expected).abs() < 1e-6, "{in_krw} vs {expected}");
        // In USD: the payoff over the fixing, on the USD curve.
        let in_usd = npv(&option(Some("USD")), &m);
        let expected = NOTIONAL * 15.0 / 1_400.0 * usd_df;
        assert!((in_usd - expected).abs() < 1e-6, "{in_usd} vs {expected}");
    }
    // Out of the money at the print, it is worth nothing.
    let m = market(
        as_of,
        1_390.0,
        0.10,
        &[("FX-USDKRW", d(2027, 1, 6), 1_370.0)],
    );
    assert_eq!(npv(&option(Some("KRW")), &m), 0.0);
}

#[test]
fn the_two_branches_differ_away_from_the_forward() {
    // The day before the fixing, and the day after it printed at 1,450.
    let before = market(d(2027, 1, 5), 1_385.0, 0.12, &[]);
    let after = market(
        d(2027, 1, 7),
        1_385.0,
        0.12,
        &[("FX-USDKRW", d(2027, 1, 6), 1_450.0)],
    );
    let (a, b) = (
        npv(&option(Some("KRW")), &before),
        npv(&option(Some("KRW")), &after),
    );
    assert!((a - b).abs() > 1.0e6, "{a} vs {b}");
}

#[test]
fn a_passed_fixing_is_needed() {
    let ndo = AnyInstrument::FxOption(option(Some("USD")));
    assert!(ndo.fixings_needed(d(2027, 1, 6)).is_empty());
    assert_eq!(
        ndo.fixings_needed(d(2027, 1, 7)),
        vec![("FX-USDKRW".to_owned(), d(2027, 1, 6))]
    );
    assert!(
        AnyInstrument::FxOption(option(None))
            .fixings_needed(d(2027, 1, 7))
            .is_empty()
    );
}

#[test]
fn a_settlement_outside_the_pair_is_refused() {
    let err = option(None)
        .cash_settled("FX-USDKRW", d(2027, 1, 6), ccy("EUR"))
        .expect_err("EUR is not the pair's");
    assert!(err.to_string().contains("EUR"), "{err}");
}

// --- the rows -------------------------------------------------------------------

#[test]
fn a_3m_krw_ndo() {
    let Some(AnyTemplate::Ndo(row)) = lookup("KRW-USD-NDO") else {
        panic!("an NDO row")
    };
    assert_eq!(row.template_date, d(2008, 7, 1));
    let o = lookup("KRW-USD-NDO")
        .expect("registered")
        .ndo(
            d(2026, 10, 6),
            months(3),
            NOTIONAL,
            1_385.0,
            OptionKind::Call,
        )
        .expect("drafts");
    assert_eq!((o.base.code(), o.quote.code()), ("USD", "KRW"));
    assert_eq!(o.expiry, d(2027, 1, 6));
    assert_eq!(o.delivery, d(2027, 1, 8));
    let Settlement::Cash {
        index,
        fixing_date,
        settle,
    } = &o.settlement
    else {
        panic!("cash-settled")
    };
    assert_eq!(index, &FixingSource::from("FX-USDKRW"));
    assert_eq!(*fixing_date, d(2027, 1, 6));
    assert_eq!(settle.code(), "USD");
    // It values in the currency it pays, as the NDF does.
    assert_eq!(o.currency().code(), "USD");
}

#[test]
fn the_family_is_enumerated() {
    let ndo: Vec<&str> = codes()
        .into_iter()
        .filter(|(group, _, _)| *group == "ndo")
        .map(|(_, _, code)| code)
        .collect();
    assert_eq!(ndo.len(), 37, "{ndo:?}");
    for code in &ndo {
        let Some(AnyTemplate::Ndo(row)) = lookup(code) else {
            panic!("{code} is an NDO row")
        };
        // Each resolves to NDF terms on its own pair.
        let terms = row.ndf();
        assert!(
            code.starts_with(&format!("{}-{}", terms.reference_ccy, terms.settlement_ccy)),
            "{code}"
        );
    }
    // The cross rows: three follow their cross NDF rows, two state terms.
    for code in [
        "INR-EUR-NDO",
        "KRW-EUR-NDO",
        "KRW-JPY-NDO",
        "KRW-GBP-NDO",
        "RUB-EUR-NDO",
    ] {
        let Some(AnyTemplate::Ndo(row)) = lookup(code) else {
            panic!("{code} is an NDO row")
        };
        assert!(row.ndf().crosses_usd, "{code}");
    }
    let Some(AnyTemplate::Ndo(rub)) = lookup("RUB-EUR-NDO") else {
        panic!("an NDO row")
    };
    let terms = rub.ndf();
    assert_eq!(
        (
            terms.rate_option,
            terms.valuation_centers,
            terms.settlement_centers
        ),
        ("WMR03", "GBLO.WMR", "EUTA")
    );
    assert_eq!(terms.settle_after_moved_fixing, 1);
    assert_eq!(rub.template_date, d(2024, 9, 30));
    // A cross NDO drafts on the cross.
    let o = lookup("KRW-GBP-NDO")
        .expect("registered")
        .ndo(
            d(2026, 10, 6),
            months(3),
            NOTIONAL,
            1_850.0,
            OptionKind::Put,
        )
        .expect("drafts");
    let Settlement::Cash { index, settle, .. } = &o.settlement else {
        panic!("cash-settled")
    };
    assert_eq!(
        index,
        &FixingSource::cross("FX-USDKRW", "FX-GBPUSD").expect("a cross")
    );
    assert_eq!(settle.code(), "GBP");
}

#[test]
fn an_ndf_template_drafts_no_ndo() {
    let err = lookup("KRW-USD-NDF")
        .expect("registered")
        .ndo(d(2026, 10, 6), months(3), 1.0, 1_385.0, OptionKind::Call)
        .expect_err("an NDF drafts no NDO");
    assert!(err.to_string().contains("NDF"), "{err}");
}

#[test]
fn trial_premiums_use_the_payment_currency_and_known_fixing() {
    use helixrs::PricingRiskFactors;
    for (date, fixes) in [
        (d(2026, 10, 6), vec![]),
        (d(2027, 1, 7), vec![("FX-USDKRW", d(2027, 1, 6), 1400.)]),
    ] {
        let m = market(date, 1385., 0.12, &fixes);
        let lift = m.lift::<f64>();
        let v = m.view(&lift).unwrap();
        for code in ["USD", "KRW"] {
            for kind in [OptionKind::Call, OptionKind::Put] {
                let mut o = option(Some(code));
                o.kind = kind;
                let view = v.resolve(&o.risk_factors().unwrap()).unwrap();
                let price = npv(&o, &m);
                let trial = o.npv_at_vol(&view, 0.12).unwrap();
                assert!((price - trial).abs() < 1e-5);
                let recovered = AnyInstrument::FxOption(o.clone()).implied_vol(&m, Some(price));
                if fixes.is_empty() {
                    assert!((recovered.unwrap() - 0.12).abs() < 1e-9);
                } else {
                    assert_eq!(price, o.npv_at_vol(&view, 0.30).unwrap());
                    assert!(recovered.is_err());
                }
            }
        }
    }
}

#[test]
fn a_published_fixing_contributes_a_constant_to_a_live_strategy() {
    use helixrs::{Book, Trade};
    let m = market(
        d(2027, 1, 7),
        1385.,
        0.12,
        &[("FX-USDKRW", d(2027, 1, 6), 1400.)],
    );
    for code in ["USD", "KRW"] {
        let fixed = option(Some(code));
        let mut live = option(None);
        live.expiry = d(2027, 4, 6);
        live.delivery = d(2027, 4, 8);
        let live = live
            .cash_settled("FX-USDKRW", d(2027, 4, 6), ccy(code))
            .unwrap();
        let premium = npv(&fixed, &m) + npv(&live, &m);
        let book = Book::new()
            .with(Trade::new("fixed", AnyInstrument::FxOption(fixed), 1.))
            .with(Trade::new("live", AnyInstrument::FxOption(live), 1.));
        assert!((book.implied_vol_on(&m, Some(premium)).unwrap() - 0.12).abs() < 1e-9);
    }
}
