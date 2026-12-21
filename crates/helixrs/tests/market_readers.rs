//! The market's readers and writers under the Python spellings: each reader
//! refuses in the core, with the text the binding forwards, and `try_fixing`
//! answers absence where `fixing` refuses it.

use crate::common::d;
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::{
    CollateralSpec, CreditCurveId, CurrencyPair, Curve, CurveId, DayCountFraction, FixingStore,
    MarketContext, PiecewiseDiscount, PricingError,
};

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}

fn flat(valuation: Date, z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [
        valuation + jiff::Span::new().days(365 * 2),
        valuation + jiff::Span::new().days(365 * 12),
    ]
    .into_iter()
    .map(|date| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
        (date, (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("flat"))
}

const VAL: (i32, u32, u32) = (2026, 10, 5);

fn empty() -> MarketContext {
    MarketContext::new(d(VAL.0, VAL.1, VAL.2))
}

#[test]
fn each_reader_refuses_in_the_core_naming_its_key() {
    let m = empty();
    let usd = ccy("USD");
    let credit: CreditCurveId = "ACME/SeniorUnSec/XR14/USD".parse().expect("a credit id");
    let pair = CurrencyPair::new(ccy("EUR"), usd);
    let refusals: Vec<(PricingError, &str)> = vec![
        (
            m.swaption_vols(usd).expect_err("none pinned"),
            "no swaption vol surface carried for USD; pin one with with_swaption_vols",
        ),
        (
            m.bond_yield_vols("USD").expect_err("none pinned"),
            "no bond yield vol surface carried for USD; pin one with with_bond_yield_vols",
        ),
        (
            m.cap_vols(usd).expect_err("none pinned"),
            "no cap vol surface carried for USD; pin one with with_cap_vols",
        ),
        (
            m.fx_vols(pair).expect_err("none pinned"),
            "no FX vol surface carried for the pair EUR/USD; pin one with with_fx_vols",
        ),
        (
            m.credit_vols(&credit).expect_err("none pinned"),
            "no credit vol surface carried for ACME/SeniorUnSec/XR14/USD; pin one with with_credit_vols",
        ),
        (
            m.yoy_vols("UKRPI").expect_err("none pinned"),
            "no year-on-year inflation vol surface carried for UKRPI; pin one with with_yoy_vols",
        ),
        (
            m.cpi_vols("UKRPI").expect_err("none pinned"),
            "no zero-coupon CPI inflation vol surface carried for UKRPI; pin one with with_cpi_vols",
        ),
    ];
    for (err, text) in refusals {
        assert_eq!(err.to_string(), text);
    }
    assert!(matches!(
        m.swaption_vols(usd),
        Err(PricingError::MissingSwaptionVols { currency }) if currency == usd
    ));
}

#[test]
fn credit_curve_refuses_with_the_missing_curve_message() {
    let m = empty();
    let credit: CreditCurveId = "ACME/SeniorUnSec/XR14/USD".parse().expect("a credit id");
    let err = m.credit_curve(&credit).expect_err("none pinned");
    assert_eq!(
        err,
        m.missing_curve(&helixrs::CurveId::Credit(credit.clone()))
    );
}

#[test]
fn absence_is_an_answer_for_try_fixing_and_a_refusal_for_fixing() {
    let printed = d(2026, 10, 1);
    let m = empty().with_fixings(
        FixingStore::from_observations(&[("USD-SOFR", printed, 0.0412)]).expect("one print"),
    );
    assert_eq!(m.fixing("USD-SOFR", printed), Ok(0.0412));
    assert_eq!(m.try_fixing("USD-SOFR", printed), Some(0.0412));
    let missing = d(2026, 10, 2);
    assert_eq!(m.try_fixing("USD-SOFR", missing), None);
    let err = m.fixing("USD-SOFR", missing).expect_err("never printed");
    let text = err.to_string();
    assert!(
        text.contains("USD-SOFR") && text.contains("2026-10-02"),
        "{text}"
    );
}

#[test]
fn a_cross_key_pins_under_its_csa_key_and_an_off_date_curve_is_refused_when_read() {
    let val = d(VAL.0, VAL.1, VAL.2);
    let (usd, eur) = (ccy("USD"), ccy("EUR"));
    let curve = Arc::new(flat(val, 0.03));
    let pinned = empty().with_discount(CollateralSpec::under_csa(usd, eur), Arc::clone(&curve));
    assert!(
        pinned
            .curve(&CurveId::Discount("USD-CSA-EUR".parse().unwrap()))
            .is_some()
    );
    assert!(pinned.discount_factor(usd, eur, d(2027, 10, 2)).is_ok());
    let stale = Arc::new(flat(d(2026, 10, 2), 0.03));
    let err = empty()
        .with_discount(CollateralSpec::under_csa(usd, eur), stale)
        .discount_factor(usd, eur, d(2027, 10, 2))
        .expect_err("dated off the as-of")
        .to_string();
    assert!(
        err.contains("USD-CSA-EUR") && err.contains("2026-10-02"),
        "{err}"
    );
}

#[test]
fn with_flat_swaption_vol_is_the_watched_label() {
    let usd = ccy("USD");
    let (expiry, end) = (d(2027, 10, 5), d(2032, 10, 5));
    assert_eq!(
        empty().with_flat_swaption_vol(usd, expiry, end, 0.0095),
        empty().with_pinned_input(helixrs::swaption_normal_vol_label(usd, expiry, end), 0.0095)
    );
}
