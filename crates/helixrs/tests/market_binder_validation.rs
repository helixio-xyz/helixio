//! A market binder fails where the caller is.
//!
//! Binding a projection curve under an unregistered key is refused at bind, as
//! *product* construction refuses the same spelling on the same namespace: one
//! identifier space, one policy. Accepted, it would fail much later, elsewhere,
//! as a missing curve. These hold the one policy, and hold the resolution
//! failure to naming what the book needed against what the market carried.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::indices::registry;
use helixrs::{
    CollateralSpec, Curve, CurveError, CurveId, MarketContext, PiecewiseDiscount, PricingError,
};

fn curve() -> Arc<Curve> {
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            d(2026, 1, 1),
            &[(d(2027, 1, 1), 0.96), (d(2031, 1, 1), 0.82)],
        )
        .expect("a curve"),
    ))
}

#[test]
fn an_unregistered_projection_key_is_refused_where_it_is_bound() {
    let err = MarketContext::new(d(2026, 1, 1))
        .with_projection_checked("SOFR", curve())
        .expect_err("SOFR is not a registered index");
    let message = err.to_string();
    assert!(message.contains("SOFR"), "{message}");
    assert!(
        message.contains("USD-SOFR"),
        "the refusal names the registered indices: {message}"
    );
    assert!(matches!(err, CurveError::UnknownIndex(_)));
}

#[test]
fn a_template_code_is_not_accepted_as_an_index_name() {
    // The plausible confusion: `USD-SOFR-OIS` is a registered *template*, and a
    // registered template is not a registered index. Stored, it would key a
    // curve no valuation reads.
    assert!(
        registry::lookup("USD-SOFR-OIS").is_none(),
        "the fixture depends on this being a template code and not an index"
    );
    let err = MarketContext::new(d(2026, 1, 1))
        .with_projection_checked("USD-SOFR-OIS", curve())
        .expect_err("a template code is not an index name");
    assert!(err.to_string().contains("USD-SOFR"), "{err}");
}

#[test]
fn one_namespace_one_policy() {
    // The product builder and binder both reject this spelling and name the registry.
    let from_product =
        helixrs::products::swap_builder_on_index(d(2026, 1, 1), d(2031, 1, 1), "SOFR")
            .expect_err("product construction refuses an unregistered index");
    let from_binder = MarketContext::new(d(2026, 1, 1))
        .with_projection_checked("SOFR", curve())
        .expect_err("the binder refuses it too");
    for message in [from_product.to_string(), from_binder.to_string()] {
        assert!(message.contains("SOFR"), "{message}");
        assert!(message.contains("USD-SOFR"), "{message}");
    }
}

#[test]
fn a_resolution_failure_names_the_needs_against_the_holdings() {
    let market = MarketContext::new(d(2026, 1, 1))
        .with_discount(
            CollateralSpec::Currency("EUR".parse().expect("a currency")),
            curve(),
        )
        .with_projection("USD-SOFR", curve());
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("a layout");
    let err = view
        .curve(&CurveId::Discount(CollateralSpec::Currency(
            "USD".parse().expect("a currency"),
        )))
        .expect_err("no USD discount curve is carried");
    let message = err.to_string();
    assert!(
        message.contains("discount(USD)"),
        "names the need: {message}"
    );
    assert!(
        message.contains("discount(EUR)"),
        "names the holding, so a mismatched spelling is visible: {message}"
    );
    assert!(matches!(err, PricingError::MissingCurve { .. }));
}

#[test]
fn an_empty_market_says_it_holds_none() {
    let market = MarketContext::new(d(2026, 1, 1));
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("a layout");
    let err = view
        .curve(&CurveId::Discount(CollateralSpec::Currency(
            "USD".parse().expect("a currency"),
        )))
        .expect_err("an empty market resolves nothing");
    let message = err.to_string();
    assert!(
        message.contains("holds no curve at all"),
        "an empty market says so rather than naming one key as though it were the only one: \
         {message}"
    );
    assert_eq!(
        err,
        market.missing_curve(&CurveId::Discount(CollateralSpec::Currency(
            "USD".parse().expect("a currency"),
        )))
    );
}

/// A projection curve missing beside a discount curve says the market holds
/// no curve *of that kind*, and names the one it does hold — not "none", which
/// reads as an empty market.
#[test]
fn a_missing_projection_names_the_discount_curve_held() {
    let market = MarketContext::new(d(2026, 1, 1)).with_discount(
        CollateralSpec::Currency("USD".parse().expect("a currency")),
        curve(),
    );
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("a layout");
    let err = view
        .curve(&CurveId::Projection("USD-SOFR".to_owned()))
        .expect_err("no projection curve is held");
    let message = err.to_string();
    assert!(
        message.contains("projection(USD-SOFR)")
            && message.contains("holds no curve of that kind")
            && message.contains("discount(USD)"),
        "{message}"
    );
    let PricingError::MissingCurve { detail, .. } = &err else {
        panic!("a missing curve, not {err:?}")
    };
    assert!(detail.held.is_empty());
    assert_eq!(detail.elsewhere, ["discount(USD)".to_owned()]);
}

/// A curve missed while resolving a declaration names what the declaration
/// needs; a bare lookup declares nothing and names nothing.
#[test]
fn a_resolution_names_what_the_valuation_needs() {
    let usd = CollateralSpec::Currency("USD".parse().expect("a currency"));
    let market = MarketContext::new(d(2026, 1, 1)).with_discount(usd.clone(), curve());
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("a layout");
    let factors = helixrs::RiskFactors::discounted_by(&usd).projecting("USD-SOFR");
    let err = view
        .resolve(&factors)
        .expect_err("no projection curve is held");
    let message = err.to_string();
    assert!(
        message.ends_with("the valuation needs discount(USD), projection(USD-SOFR)"),
        "{message}"
    );
    let bare = view
        .curve(&CurveId::Projection("USD-SOFR".to_owned()))
        .expect_err("no projection curve is held");
    assert!(!bare.to_string().contains("needs"), "{bare}");
}
