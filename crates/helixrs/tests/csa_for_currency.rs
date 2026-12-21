//! A CSA named by its currency alone pays the
//! overnight index that currency's shipped own-collateral curve calibrates on.

use helixrs::statics::recipes::collaterals;
use helixrs::statics::templates::xccy::CsaSpec;
use helixrs::{CollateralSpec, Currency};

fn ccy(code: &str) -> Currency {
    code.parse().expect("a currency")
}

fn same(a: &CsaSpec, b: &CsaSpec) -> bool {
    a.currency == b.currency && a.overnight_index.name == b.overnight_index.name
}

#[test]
fn a_currency_names_the_index_its_own_curve_calibrates_on() {
    for (currency, index) in [
        ("USD", "USD-SOFR"),
        ("EUR", "EUR-ESTR"),
        ("TRY", "TRY-TLREF"),
    ] {
        let by_currency = CsaSpec::for_currency(ccy(currency)).expect("a shipped own curve");
        let by_index = CsaSpec::on(index).expect("a registered overnight index");
        assert!(
            same(&by_currency, &by_index),
            "{currency} did not resolve to {index}"
        );
    }
}

/// The currencies whose shipped own curve is one curve off term-index swaps:
/// it calibrates on no overnight index, so there is none for a CSA to pay.
const SINGLE_CURVE: [&str; 2] = ["HUF", "CZK"];

#[test]
fn every_currency_whose_own_curve_calibrates_on_an_overnight_index_resolves() {
    let own: Vec<Currency> = collaterals()
        .into_iter()
        .filter_map(|key| match key {
            CollateralSpec::Currency(c) => Some(c),
            _ => None,
        })
        .collect();
    assert!(own.len() >= 10, "{own:?}");
    for currency in own {
        if SINGLE_CURVE.contains(&currency.code()) {
            assert!(
                CsaSpec::for_currency(currency).is_err(),
                "{currency:?} calibrates on a term index"
            );
            continue;
        }
        let csa = CsaSpec::for_currency(currency).unwrap_or_else(|e| panic!("{currency:?}: {e}"));
        assert_eq!(csa.currency, currency.code());
    }
}

#[test]
fn a_currency_without_a_shipped_own_curve_is_refused_naming_it() {
    let Err(refused) = CsaSpec::for_currency(ccy("RON")) else {
        panic!("no shipped RON curve, yet a default CSA resolved");
    };
    let message = refused.to_string();
    assert!(
        message.contains("RON") && message.contains("overnight index code"),
        "{message}"
    );
}

#[test]
fn a_csa_argument_is_read_by_its_shape() {
    use helixrs::statics::collateral::collateral_currency;
    // A draft needs only the currency, so a currency with no default index serves.
    assert_eq!(CsaSpec::currency_of("EUR").expect("a currency"), ccy("EUR"));
    assert_eq!(
        CsaSpec::currency_of("EUR-ESTR").expect("an index"),
        ccy("EUR")
    );
    assert_eq!(CsaSpec::currency_of("RON").expect("a currency"), ccy("RON"));
    // A template needs the index, so a currency resolves to its default.
    let named = CsaSpec::named("EUR").expect("a default index");
    assert!(same(&named, &CsaSpec::on("EUR-ESTR").expect("an index")));
    assert!(CsaSpec::named("RON").is_err());
    for bad in ["EURO", "E", ""] {
        let Err(refused) = CsaSpec::currency_of(bad) else {
            panic!("{bad:?} is neither a currency nor an index");
        };
        let message = refused.to_string();
        assert!(
            message.contains("collateral currency") && message.contains("overnight index"),
            "{message}"
        );
    }
    assert_eq!(collateral_currency("EUR").expect("a currency"), ccy("EUR"));
    let refused = collateral_currency("EUR-ESTR").expect_err("an index is not collateral");
    assert!(
        refused
            .to_string()
            .contains("collateral is a currency code"),
        "{refused}"
    );
}
