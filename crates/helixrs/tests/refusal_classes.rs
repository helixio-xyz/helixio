//! A missing-input refusal names the input as the market
//! lists it, and the classifiers a binding dispatches on answer by variant.
//!
//! The row a refusal names is the row [`MarketContext::contents`] lists once
//! the input is supplied — so each case here refuses, supplies, and finds the
//! refusal's row in the listing.

use crate::common::d;
use std::sync::Arc;

use helixrs::marketdata::fixings::FixingStore;
use helixrs::{
    CalibrationError, CollateralSpec, CurrencyPair, Curve, CurveId, FxRates, MarketContext,
    MarketDataError, PiecewiseDiscount, PricingError, RiskError,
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
fn a_missing_curve_names_the_row_the_market_lists_once_it_is_supplied() {
    let usd = CollateralSpec::Currency("USD".parse().expect("a currency"));
    let bare = MarketContext::new(d(2026, 1, 1)).with_discount(usd.clone(), curve());
    for id in [
        CurveId::Projection("USD-SOFR".to_owned()),
        CurveId::Discount(CollateralSpec::Currency("EUR".parse().expect("a currency"))),
    ] {
        let refusal = bare.missing_curve(&id);
        let missing = refusal
            .missing_input()
            .expect("a missing curve is a missing input");
        let supplied = match &id {
            CurveId::Projection(key) => bare.clone().with_projection(key.clone(), curve()),
            CurveId::Discount(spec) => bare.clone().with_discount(spec.clone(), curve()),
            _ => unreachable!(),
        };
        assert!(
            supplied.contents().contains(&missing),
            "{missing:?} is not among {:?}",
            supplied.contents()
        );
        // The same row through a trade the refusal is reported against.
        assert_eq!(
            refusal.clone().in_trade("SWAP-001").missing_input(),
            Some(missing)
        );
        assert!(!refusal.is_unsolved());
    }
}

#[test]
fn a_missing_fixing_and_fx_rate_name_their_rows() {
    let date = d(2026, 1, 2);
    let lookup = FixingStore::new()
        .view::<f64>()
        .fixing("EUR-EURIBOR-6M", date)
        .expect_err("no fixing published");
    let missing = lookup.missing_input().expect("a missing fixing");
    let supplied = MarketContext::new(d(2026, 1, 5)).with_fixings(
        FixingStore::from_observations(&[("EUR-EURIBOR-6M", date, 0.025)]).expect("fixings"),
    );
    assert!(supplied.contents().contains(&missing), "{missing:?}");
    // Inside a valuation the same row, through the pricing layer.
    assert_eq!(
        PricingError::MarketData(lookup).missing_input(),
        Some(missing)
    );

    let pair = CurrencyPair::new(
        "EUR".parse().expect("a currency"),
        "USD".parse().expect("a currency"),
    );
    let fx_miss = FxRates::new()
        .view::<f64>()
        .rate(pair)
        .expect_err("no rate supplied");
    let missing = fx_miss.missing_input().expect("a missing fx rate");
    let supplied = MarketContext::new(d(2026, 1, 5))
        .with_fx_rates(FxRates::from_quotes(&[(pair, 1.08)]).expect("fx"));
    assert!(
        supplied.contents().contains(&missing),
        "{missing:?} not among {:?}",
        supplied.contents()
    );
    assert_eq!(MarketDataError::Malformed("x").missing_input(), None);
}

#[test]
fn every_missing_variant_names_a_listing_kind() {
    let usd = "USD".parse().expect("a currency");
    let cases = [
        (
            PricingError::MissingVolSurface {
                pair: "EUR/USD".to_owned(),
            },
            ("fx_vol", "EUR/USD"),
        ),
        (
            PricingError::MissingSwaptionVols { currency: usd },
            ("swaption_vol", "USD"),
        ),
        (
            PricingError::MissingBondYieldVols {
                key: "USD".to_owned(),
            },
            ("bond_yield_vol", "USD"),
        ),
        (
            PricingError::MissingCapVols { currency: usd },
            ("cap_vol", "USD"),
        ),
        (
            PricingError::MissingCreditVols {
                credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            },
            ("credit_vol", "ACME/SeniorUnSec/XR14/USD"),
        ),
        (
            PricingError::MissingYoyInflationVols {
                index: "EU-HICP".to_owned(),
            },
            ("yoy_inflation_vol", "EU-HICP"),
        ),
        (
            PricingError::MissingCpiInflationVols {
                index: "EU-HICP".to_owned(),
            },
            ("cpi_inflation_vol", "EU-HICP"),
        ),
        (
            PricingError::MissingExogenous {
                label: "VIX".to_owned(),
            },
            ("watched", "VIX"),
        ),
        (
            PricingError::MissingBaseCorrelation {
                index: "CDX.NA.IG.46v1".parse().unwrap(),
            },
            ("base_correlation", "CDX.NA.IG.46v1"),
        ),
        (
            PricingError::MissingBasketCorrelation {
                basket: "B1".to_owned(),
            },
            ("basket_correlation", "B1"),
        ),
        (
            PricingError::missing_cms_spread_correlation("EUR-CMS-2Y", "EUR-CMS-10Y"),
            ("cms_spread_correlation", "EUR-CMS-10Y/EUR-CMS-2Y"),
        ),
        (
            PricingError::MissingRecoveryFloor {
                index: "CDX.NA.IG.46v1".parse().unwrap(),
            },
            ("recovery_floor", "CDX.NA.IG.46v1"),
        ),
        (
            PricingError::MissingCopulaDof {
                index: "CDX.NA.IG.46v1".parse().unwrap(),
            },
            ("copula_dof", "CDX.NA.IG.46v1"),
        ),
    ];
    for (refusal, (kind, key)) in cases {
        let got = refusal.missing_input().expect("a missing input");
        assert_eq!(got.0, kind, "{refusal}");
        if kind == "cms_spread_correlation" {
            // The market's own order, whichever it is: both codes named.
            assert!(got.1.contains("EUR-CMS-10Y") && got.1.contains("EUR-CMS-2Y"));
        } else {
            assert_eq!(got.1, key, "{refusal}");
        }
    }
    // An exogenous scalar supplied lists under the same row.
    let watched = MarketContext::new(d(2026, 1, 1)).with_pinned_input("VIX", 20.0);
    assert!(watched.contents().contains(&("watched", "VIX".to_owned())));
}

#[test]
fn the_solve_convergence_and_ladder_classifiers_answer_by_variant() {
    assert!(PricingError::UnbracketedSolve { lo: 0.0, hi: 1.0 }.is_unsolved());
    assert!(
        PricingError::SolverUnconverged {
            solver: "brent",
            residual: 1e-3,
            iterations: 100,
        }
        .in_trade("T")
        .is_unsolved()
    );
    assert_eq!(
        PricingError::UnbracketedSolve { lo: 0.0, hi: 1.0 }.missing_input(),
        None
    );
    assert!(
        CalibrationError::NoConvergence {
            pillar: 3,
            date: d(2030, 1, 1),
            residual: 1e-4,
        }
        .is_unconverged()
    );
    assert!(CalibrationError::StripNoConvergence { residual: 1.0 }.is_unconverged());
    assert!(!CalibrationError::SingularJacobian.is_unconverged());
    assert!(
        RiskError::NoLadder {
            curve: CurveId::Projection("USD-SOFR".to_owned()),
        }
        .lacks_ladder()
    );
    assert!(!RiskError::NoValuationDate.lacks_ladder());
}
