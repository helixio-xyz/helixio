//! A non-deliverable leg settling in a currency other than its source's: the
//! NDS settlement override, the per-leg FX source on a cross-currency
//! template, and unsupported combinations.
//!
//! The tests cover the override, the per-leg rule and the deferred
//! both-legs-converting form. A crossed NDS lists both keys.

use crate::common::d;
use std::sync::Arc;

use helixrs::cashflows::legs::Conversion;
use helixrs::instruments::Product;
use helixrs::instruments::fx::FixingSource;
use helixrs::statics::calendars::center;
use helixrs::statics::conventions::BusinessDayConvention;
use helixrs::statics::templates::nds::FxSource;
use helixrs::statics::templates::registry::lookup;
use helixrs::statics::templates::xccy::{
    Deliverability, FixingAnchor, LegFx, XccyLegSide, XccyLegTemplate, XccySwapTemplate,
};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, CrossCurrencyError, CrossCurrencySwap,
    CurrencyPair, Curve, DayCountFraction, FxRates, MarketContext, PiecewiseDiscount,
};
use jiff::civil::Date;

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn months(n: i32) -> Period {
    Period::new(n, PeriodUnit::Month)
}
fn trade() -> Date {
    d(2026, 10, 6)
}

fn flat(z: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2036, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(trade(), &pillars).expect("flat"),
    ))
}

fn krw_nds(settle_in: Option<&str>) -> AnyInstrument {
    let mut t = lookup("KRW-CD-NDS").expect("registered");
    if let Some(code) = settle_in {
        t = t.with_settlement_currency(code).expect("an NDS takes it");
    }
    t.nds(trade(), months(12), 1.0e10, 0.03, false)
        .expect("drafts")
}

// --- the NDS override -------------------------------------------------------------

#[test]
fn a_krw_nds_settled_in_eur() {
    let swap = krw_nds(Some("EUR"));
    assert_eq!(swap.currency().code(), "EUR");
    let cross = FixingSource::cross("FX-USDKRW", "FX-EURUSD").expect("a cross");
    let seoul = center("KRSE");
    for leg in swap.legs().expect("a swap has legs") {
        let nd = leg.non_deliverable().expect("settles");
        assert_eq!(nd.settlement.code(), "EUR");
        assert_eq!(nd.fx_index, cross);
        for (pays, how) in leg.payment_dates().into_iter().zip(&nd.conversions) {
            let Conversion::Fixing { fixing, .. } = *how else {
                panic!("an NDS converts at fixings")
            };
            let anchored = seoul.adjust(pays, BusinessDayConvention::Preceding);
            assert_eq!(fixing, seoul.add_business_days(anchored, -2), "{pays}");
            // Payments fall on TARGET days too.
            assert!(center("EUTA").is_business_day(pays), "{pays}");
        }
    }
    // On a market whose EUR and USD curves are equal, KRW under EUR is KRW
    // under USD and the EUR/KRW forward is the USD/KRW forward times the
    // EUR/USD spot: the EUR swap is the USD swap converted at spot.
    let (usd_krw, eur_usd) = (1_400.0, 1.10);
    let market = MarketContext::new(trade())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.04))
        .with_discount(CollateralSpec::Currency(ccy("EUR")), flat(0.04))
        .with_discount(
            CollateralSpec::under_csa(ccy("KRW"), ccy("USD")),
            flat(0.031),
        )
        .with_discount(
            CollateralSpec::under_csa(ccy("KRW"), ccy("EUR")),
            flat(0.031),
        )
        .with_projection("KRW-CD-3M", flat(0.029))
        .with_fx_rates(
            FxRates::from_quotes(&[
                (CurrencyPair::new(ccy("USD"), ccy("KRW")), usd_krw),
                (CurrencyPair::new(ccy("EUR"), ccy("USD")), eur_usd),
            ])
            .expect("quotes"),
        );
    let in_eur = swap.npv(&market).expect("prices");
    let in_usd = krw_nds(None).npv(&market).expect("prices");
    // Each payment date is also a TARGET day in the EUR swap, so the two
    // schedules can differ on a TARGET holiday; on this trade they do not.
    assert!(
        (in_eur - in_usd / eur_usd).abs() < 1e-6 * in_usd.abs().max(1.0),
        "{in_eur} vs {}",
        in_usd / eur_usd
    );
}

#[test]
fn a_crossed_nds_lists_both_keys() {
    let needed = krw_nds(Some("EUR")).fixings_needed(d(2027, 1, 6));
    for key in ["FX-USDKRW", "FX-EURUSD"] {
        assert_eq!(
            needed
                .iter()
                .filter(|(k, date)| k == key && *date == d(2027, 1, 5))
                .count(),
            1,
            "{key}: {needed:?}"
        );
    }
    assert!(needed.iter().any(|(k, _)| k == "KRW-CD-3M"));
}

#[test]
fn a_settlement_with_no_usd_cross_is_refused() {
    for code in ["XYZ", "KRW"] {
        let err = lookup("KRW-CD-NDS")
            .expect("registered")
            .with_settlement_currency(code)
            .expect("an NDS takes it")
            .nds(trade(), months(12), 1.0, 0.03, false)
            .expect_err("refused");
        assert!(err.to_string().contains(code), "{code}: {err}");
    }
    let Err(err) = lookup("USD-SOFR-OIS")
        .expect("registered")
        .with_settlement_currency("EUR")
    else {
        panic!("an OIS settles in its own currency")
    };
    assert!(err.to_string().contains("OIS"), "{err}");
}

// --- the per-leg rule -------------------------------------------------------------

fn xccy(code: &str) -> XccySwapTemplate {
    match lookup(code) {
        Some(AnyTemplate::Xccy(t)) => t,
        _ => panic!("{code} is a cross-currency template"),
    }
}

fn draft(t: &XccySwapTemplate) -> Result<CrossCurrencySwap, CrossCurrencyError> {
    CrossCurrencySwap::from_template(t, d(2026, 10, 8), d(2028, 10, 8), 1.0e9, 1.0 / 950.0, 0.06)
}

#[test]
fn a_usd_leg_carrying_a_source_is_refused() {
    let t = xccy("CLP-USD-NDCCS").with_leg_fx(
        XccyLegSide::Leg2,
        Some(LegFx {
            source: FxSource::Ndf("CLP-USD-NDF"),
            fixing_centers: None,
        }),
    );
    let err = draft(&t).expect_err("refused");
    assert!(
        matches!(&err, CrossCurrencyError::LegSettlement { leg, .. } if leg == "USD"),
        "{err}"
    );
}

#[test]
fn an_ndccs_settled_in_eur_needs_its_usd_leg_to_convert() {
    let t = xccy("CLP-USD-NDCCS")
        .with_settlement_currency("EUR")
        .expect("non-deliverable");
    let err = draft(&t).expect_err("the USD leg pays in neither");
    assert!(
        matches!(&err, CrossCurrencyError::LegSettlement { leg, .. } if leg == "USD"),
        "{err}"
    );
    // A CLP leg against a EUR leg, settling in EUR, crosses the CLP fixing.
    let clp = xccy("CLP-USD-NDCCS").leg1;
    let eur = XccyLegTemplate::on_index("EUR-ESTR").expect("an overnight leg");
    let mut custom = XccySwapTemplate::custom(
        "CLP-EUR-NDCCS-TEST",
        clp,
        eur,
        helixrs::statics::templates::xccy::CsaSpec::new("EUR-ESTR"),
    )
    .expect("two currencies");
    custom.deliverability = Deliverability::NonDeliverable {
        settlement: "EUR".to_owned(),
        coupon_anchor: FixingAnchor::PeriodEnd,
    };
    let swap = draft(&custom).expect("drafts");
    let nd = swap.recv.coupons.non_deliverable().expect("CLP converts");
    assert_eq!(nd.settlement.code(), "EUR");
    assert_eq!(
        nd.fx_index,
        FixingSource::cross("FX-USDCLP", "FX-EURUSD").expect("a cross")
    );
    assert!(swap.pay.coupons.non_deliverable().is_none());
    assert_eq!(swap.currency().code(), "EUR");
}

#[test]
fn a_both_legs_converting_swap_is_refused_for_now() {
    let inr = xccy("INR-USD-NDCCS").leg1;
    let chf = XccyLegTemplate {
        fx: Some(LegFx {
            source: FxSource::Terms {
                rate_option: "CHF WMR",
                settlement: "USD",
                centers: "CHZU,USNY",
                lag: 2,
            },
            fixing_centers: None,
        }),
        ..XccyLegTemplate::on_index("CHF-SARON").expect("an overnight leg")
    };
    let mut custom = XccySwapTemplate::custom(
        "INR-CHF-NDCCS-TEST",
        inr,
        chf,
        helixrs::statics::templates::xccy::CsaSpec::usd_sofr(),
    )
    .expect("two currencies");
    custom.deliverability = Deliverability::NonDeliverable {
        settlement: "USD".to_owned(),
        coupon_anchor: FixingAnchor::PeriodEnd,
    };
    let err = draft(&custom).expect_err("two legs convert");
    assert_eq!(
        err,
        CrossCurrencyError::TwoConvertingLegs {
            template: "INR-CHF-NDCCS-TEST".to_owned()
        }
    );
}

#[test]
fn a_deliverable_template_has_no_settlement_currency() {
    let Err(err) = lookup("EUR-USD-ESTR-SOFR-BASIS")
        .expect("registered")
        .with_settlement_currency("USD")
    else {
        panic!("a deliverable template has no settlement currency")
    };
    assert!(err.to_string().contains("deliverable"), "{err}");
}
