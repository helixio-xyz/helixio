//! An index CDS against its constituents, verified.
//!
//! The intrinsic value is the index's own contract
//! re-referenced to each constituent and summed by its share of the original
//! notional; the intrinsic spread is the constituents' par spreads weighted by
//! their risky annuities. A pool whose names all carry the index curve
//! reproduces the index exactly; a mixed pool lands inside its names' range.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::credit::{discount, trade_date};
use crate::common::usd;
use std::sync::Arc;

use helixrs::statics::templates::credit::cdx_na_ig;

/// A single name's identity on the standard North American tier and clause.
fn cid(name: &str) -> helixrs::CreditCurveId {
    if let Ok(id) = name.parse::<helixrs::CreditCurveId>() {
        return id;
    }
    format!("{name}/SeniorUnSec/XR14/USD")
        .parse()
        .expect("a credit identity")
}

/// A constituent's reference on the standard North American tier and clause.
fn re(name: &str) -> helixrs::ReferenceEntity {
    format!("{name}/SeniorUnSec/XR14")
        .parse()
        .expect("a reference entity")
}
use helixrs::{
    CollateralSpec, DayCountFraction, FlatHazard, IndexCreditDefaultSwap, MarketContext, Priceable,
    PricingError, PricingRiskFactors, Survival, index_intrinsic,
};

const INDEX_ID: &str = "CDX.NA.IG.46v1";

fn flat(hazard: f64) -> Arc<Survival> {
    Arc::new(Survival::FlatHazard(
        FlatHazard::new(trade_date(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
    ))
}

fn index() -> IndexCreditDefaultSwap {
    IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade_date(), 46, 5, 10_000_000.0, true)
}

fn market(names: &[(&str, f64)]) -> MarketContext {
    let mut m = MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(INDEX_ID.parse().unwrap(), flat(0.012), Some(0.40));
    for (name, hazard) in names {
        m = m.with_credit_curve(cid(name), flat(*hazard), Some(0.40));
    }
    m
}

fn priced<T>(
    product: &IndexCreditDefaultSwap,
    m: &MarketContext,
    f: impl Fn(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    f(&resolved)
}

fn weights(names: &[&str], w: f64) -> Vec<(helixrs::ReferenceEntity, f64)> {
    names.iter().map(|n| (re(n), w)).collect()
}

#[test]
fn a_homogeneous_pool_is_the_index() {
    let m = market(&[("A", 0.012), ("B", 0.012), ("C", 0.012), ("D", 0.012)]);
    let idx = index();
    let intrinsic =
        index_intrinsic(&idx, &weights(&["A", "B", "C", "D"], 0.25), &m).expect("values");
    let value = priced(&idx, &m, |v| idx.npv(v).expect("prices"));
    let spread = priced(&idx, &m, |v| idx.par_rate(v).expect("prices"));
    assert!(
        (intrinsic.value - value).abs() < 1e-8 * value.abs().max(1.0),
        "{} vs {value}",
        intrinsic.value
    );
    assert!(
        (intrinsic.spread - spread).abs() < 1e-14,
        "{} vs {spread}",
        intrinsic.spread
    );
}

#[test]
fn a_mixed_pool_lands_inside_its_names() {
    let m = market(&[("A", 0.004), ("B", 0.010), ("C", 0.020), ("D", 0.050)]);
    let idx = index();
    let intrinsic =
        index_intrinsic(&idx, &weights(&["A", "B", "C", "D"], 0.25), &m).expect("values");
    let name_spread = |entity: &str| {
        let mut single = idx.cds.clone();
        single.credit = cid(entity);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&single.risk_factors().expect("declares"))
            .expect("resolves");
        (
            single.par_rate(&resolved).expect("par"),
            single.npv(&resolved).expect("npv"),
        )
    };
    let (low, _) = name_spread("A");
    let (high, _) = name_spread("D");
    assert!(
        low < intrinsic.spread && intrinsic.spread < high,
        "{low} < {} < {high}",
        intrinsic.spread
    );
    let sum: f64 = ["A", "B", "C", "D"]
        .iter()
        .map(|n| 0.25 * name_spread(n).1)
        .sum();
    assert!((intrinsic.value - sum).abs() < 1e-8 * sum.abs().max(1.0));
    // Duration weighting pulls the spread below the plain average: the
    // riskiest name has the shortest risky annuity.
    let plain: f64 = ["A", "B", "C", "D"]
        .iter()
        .map(|n| 0.25 * name_spread(n).0)
        .sum();
    assert!(intrinsic.spread < plain, "{} vs {plain}", intrinsic.spread);
}

#[test]
fn a_defaulted_name_drops_out() {
    let m = market(&[("A", 0.012), ("B", 0.012), ("C", 0.012)]);
    let mut idx = index();
    idx.index_factor = 0.75;
    let intrinsic = index_intrinsic(&idx, &weights(&["A", "B", "C"], 0.25), &m).expect("values");
    let value = priced(&idx, &m, |v| idx.npv(v).expect("prices"));
    assert!(
        (intrinsic.value - value).abs() < 1e-8 * value.abs().max(1.0),
        "{} vs {value}",
        intrinsic.value
    );
}

#[test]
fn a_bad_constituent_list_is_refused() {
    let m = market(&[("A", 0.012)]);
    let idx = index();
    assert!(matches!(
        index_intrinsic(&idx, &[], &m),
        Err(PricingError::Curve(_))
    ));
    assert!(matches!(
        index_intrinsic(&idx, &weights(&["A"], -0.5), &m),
        Err(PricingError::Curve(_))
    ));
    let err = index_intrinsic(&idx, &weights(&["NOBODY"], 1.0), &m).expect_err("no curve");
    assert!(err.to_string().contains("NOBODY"), "{err}");
}

#[test]
fn large_market_resolves_sparse_recoveries_in_lift_order() {
    let mut m = market(&[]).with_base_correlation(
        INDEX_ID.parse().unwrap(),
        Arc::new(helixrs::BaseCorrelation::flat(0.3).unwrap()),
    );
    let entries: Vec<_> = (0..513)
        .rev()
        .map(|i| {
            (
                cid(&format!("NAME{i}")),
                (i % 3 != 0).then_some(f64::from(i) / 1024.0),
            )
        })
        .collect();
    for (id, rec) in &entries {
        m = m.with_credit_curve(id.clone(), flat(0.01), *rec);
    }
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).unwrap();
    for (id, rec) in entries {
        assert_eq!(view.credit(&id).unwrap().recovery(), rec);
    }
}
