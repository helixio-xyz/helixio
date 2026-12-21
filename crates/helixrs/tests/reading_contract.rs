//! The reading contract: `x` returns an input or refuses naming it, `try_x`
//! answers `None` where it is absent.

use helixrs::{CollateralSpec, Currency, MarketContext, PricingError};
use jiff::civil::date;

fn usd() -> Currency {
    "USD".parse().expect("a currency")
}

#[test]
fn a_pinned_scalar_is_returned_and_a_missing_one_refused_by_label() {
    let market = MarketContext::new(date(2026, 1, 5)).with_pinned_input("MY-LABEL", 1.5);
    assert_eq!(market.pinned_input("MY-LABEL"), Ok(1.5));
    assert_eq!(market.try_pinned_input("MY-LABEL"), Some(1.5));
    assert_eq!(market.try_pinned_input("NOPE"), None);
    assert!(matches!(
        market.pinned_input("NOPE"),
        Err(PricingError::MissingExogenous { label }) if label == "NOPE"
    ));
}

#[test]
fn model_inputs_refuse_naming_the_first_label_missing() {
    let market = MarketContext::new(date(2026, 1, 5));
    assert!(market.try_hull_white(usd()).is_none());
    let refusal = market.hull_white(usd()).expect_err("nothing pinned");
    assert_eq!(
        refusal.missing_input(),
        Some(("watched", "HW-USD-MEAN-REVERSION".to_owned()))
    );
    let eur: Currency = "EUR".parse().expect("a currency");
    assert!(market.try_rate_correlation(usd(), eur).is_none());
    assert!(matches!(
        market.rate_correlation(usd(), eur),
        Err(PricingError::MissingExogenous { .. })
    ));
}

#[test]
fn reference_data_refuses_naming_the_key_and_the_remedy() {
    let market = MarketContext::new(date(2026, 1, 5));
    assert!(market.try_counterparty("NOBODY").is_none());
    let refusal = market.counterparty("NOBODY").expect_err("no master");
    assert_eq!(
        refusal.to_string(),
        "no counterparty carried for NOBODY; carry the master with with_counterparties"
    );
    assert_eq!(
        refusal.missing_input(),
        Some(("counterparty", "NOBODY".to_owned()))
    );
    let key = CollateralSpec::Currency(usd());
    assert!(market.recipe(&key).is_ok(), "the shipped base carries USD");
    assert_eq!(market.recipe(&key).ok(), market.try_recipe(&key));
}

#[test]
fn a_curve_setter_has_a_getter_that_refuses_with_the_missing_curve_error() {
    let market = MarketContext::new(date(2026, 1, 5));
    let key = CollateralSpec::Currency(usd());
    assert!(market.try_discount(&key).is_none());
    assert!(market.try_projection("USD-SOFR").is_none());
    assert!(market.try_repo_curve("GC").is_none());
    assert!(market.try_repo_spread("GC").is_none());
    assert!(market.try_security_spread("BOND").is_none());
    for refusal in [
        market.discount(&key).err(),
        market.projection("USD-SOFR").err(),
        market.repo_curve("GC").err(),
        market.repo_spread("GC").err(),
        market.security_spread("BOND").err(),
    ] {
        let refusal = refusal.expect("nothing pinned");
        assert!(
            matches!(refusal, PricingError::MissingCurve { .. }),
            "{refusal}"
        );
        assert!(refusal.missing_input().is_some());
    }
}
