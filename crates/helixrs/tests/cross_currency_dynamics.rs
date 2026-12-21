//! The market inputs a cross-currency repack simulation reads: the bond
//! currency's Hull-White factor and five correlations, each a watched label
//! with its own risk row, resolved only when declared and refused when
//! missing or when they are not a correlation matrix.

use crate::common::d;
use helixrs::{
    CollateralSpec, CurrencyPair, MarketContext, PricingError, RiskFactors,
    credit_rate_correlation_label, fx_credit_correlation_label, fx_rate_correlation_label,
    rate_rate_correlation_label,
};

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn issuer() -> helixrs::CreditCurveId {
    "ACME/SeniorUnSec/XR14/EUR".parse().expect("an identity")
}
fn pair() -> CurrencyPair {
    CurrencyPair::new(ccy("EUR"), ccy("USD"))
}

/// Everything but the curves the view would also need: the two Hull-White
/// factors, the intensity and the five correlations at `fx_credit`.
fn market(fx_credit: f64) -> MarketContext {
    MarketContext::new(d(2026, 1, 1))
        .with_hull_white(ccy("USD"), 0.03, vec![(d(2036, 1, 1), 0.010)])
        .with_hull_white(ccy("EUR"), 0.02, vec![(d(2036, 1, 1), 0.008)])
        .with_credit_intensity(&issuer(), ccy("USD"), 0.2, 0.01, 0.1)
        .with_fx_rate_correlation(pair(), ccy("USD"), 0.2)
        .with_fx_rate_correlation(pair(), ccy("EUR"), -0.1)
        .with_fx_credit_correlation(pair(), &issuer(), fx_credit)
        .with_rate_correlation(ccy("EUR"), ccy("USD"), 0.6)
        .with_pinned_input(credit_rate_correlation_label(ccy("EUR"), &issuer()), 0.05)
}

#[test]
fn the_labels_are_the_canonical_spellings() {
    assert_eq!(
        fx_rate_correlation_label(pair(), ccy("USD")),
        "CORR-FX:EUR/USD-IR:USD"
    );
    assert_eq!(
        fx_credit_correlation_label(pair(), &issuer()),
        "CORR-FX:EUR/USD-CR:ACME/SeniorUnSec/XR14/EUR"
    );
    // In code order, whichever comes first.
    assert_eq!(
        rate_rate_correlation_label(ccy("USD"), ccy("EUR")),
        "CORR-IR:EUR-IR:USD"
    );
}

#[test]
fn a_declared_simulation_reads_the_dynamics_and_refuses_a_bad_matrix() {
    let read = |m: &MarketContext| {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        view.cross_currency_dynamics(pair(), ccy("USD"), ccy("EUR"), &issuer())
            .map(|c| c.passive())
    };
    let c = read(&market(-0.3)).expect("a correlation matrix");
    assert_eq!(
        (
            c.fx_domestic_rate,
            c.fx_foreign_rate,
            c.fx_credit,
            c.domestic_foreign_rate,
            c.foreign_rate_credit
        ),
        (0.2, -0.1, -0.3, 0.6, 0.05)
    );
    // FX nearly one with the USD rate but nearly minus one with the EUR rate,
    // while the two rates move together, is no correlation matrix.
    let bad = market(-0.3)
        .with_fx_rate_correlation(pair(), ccy("USD"), 0.95)
        .with_fx_rate_correlation(pair(), ccy("EUR"), -0.95);
    assert!(matches!(
        read(&bad),
        Err(PricingError::MalformedDeclaration { .. })
    ));
    let missing = MarketContext::new(d(2026, 1, 1));
    assert!(matches!(
        read(&missing),
        Err(PricingError::MissingExogenous { .. })
    ));
    // Declaring it without a credit entity is refused.
    let usd = CollateralSpec::Currency(ccy("USD"));
    let factors = RiskFactors::discounted_by(&usd)
        .under_hull_white(ccy("USD"))
        .under_cross_currency(pair(), ccy("EUR"));
    let m = market(-0.3);
    let lifted = m.lift::<f64>();
    assert!(m.view(&lifted).expect("layout").resolve(&factors).is_err());
}
