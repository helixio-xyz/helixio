//! An index's constituents adjusted to reprice it.
//!
//! One term structure of hazard multipliers, applied
//! to every constituent, solved tenor by tenor so the scaled constituents'
//! intrinsic value is the index's value at each maturity.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::credit::trade_date;
use crate::common::d;
use std::sync::Arc;

use helixrs::curves::survival::IsdaSurvival;
use helixrs::statics::templates::credit::cdx_na_ig;
use jiff::civil::Date;

/// A constituent's reference on the standard North American tier and clause.
fn re(name: &str) -> helixrs::ReferenceEntity {
    format!("{name}/SeniorUnSec/XR14")
        .parse()
        .expect("a reference entity")
}
use helixrs::{
    CollateralSpec, Curve, DayCountFraction, FlatHazard, IndexCreditDefaultSwap, MarketContext,
    PiecewiseDiscount, Priceable, PricingRiskFactors, ScaledSurvival, Survival,
    SurvivalProbability, index_intrinsic, index_skew,
};

const INDEX_ID: &str = "CDX.NA.IG.46v1";
const DC: DayCountFraction = DayCountFraction::Act365Fixed;

fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| (date, (-0.03 * DC.year_fraction(trade_date(), date)).exp()))
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(trade_date(), &pillars).expect("curve"),
    )
}

fn flat(hazard: f64) -> Arc<Survival> {
    Arc::new(Survival::FlatHazard(
        FlatHazard::new(trade_date(), hazard, DC).expect("curve"),
    ))
}

/// A name with a term structure of its own, so the skew differs by tenor.
fn sloped(short: f64, long: f64) -> Arc<Survival> {
    Arc::new(Survival::Isda(
        IsdaSurvival::new(
            trade_date(),
            &[(d(2029, 6, 20), short), (d(2033, 6, 20), long)],
            DC,
        )
        .expect("curve"),
    ))
}

fn indices() -> Vec<IndexCreditDefaultSwap> {
    [3, 5, 7]
        .into_iter()
        .map(|years| {
            IndexCreditDefaultSwap::standard(
                &cdx_na_ig(),
                trade_date(),
                46,
                years,
                10_000_000.0,
                true,
            )
        })
        .collect()
}

fn names() -> Vec<(helixrs::ReferenceEntity, f64)> {
    ["A", "B", "C", "D"]
        .into_iter()
        .map(|n| (re(n), 0.25))
        .collect()
}

fn market(curves: &[Arc<Survival>]) -> MarketContext {
    let usd = CollateralSpec::Currency("USD".parse().expect("a currency"));
    let mut m = MarketContext::new(trade_date())
        .with_discount(usd, Arc::new(discount()))
        .with_credit_curve(INDEX_ID.parse().unwrap(), flat(0.012), Some(0.40));
    for ((name, _), curve) in names().iter().zip(curves) {
        m = m.with_credit_curve(
            name.clone().in_currency("USD".parse().expect("a currency")),
            curve.clone(),
            Some(0.40),
        );
    }
    m
}

fn index_value(index: &IndexCreditDefaultSwap, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&index.risk_factors().expect("declares"))
        .expect("resolves");
    index.npv(&resolved).expect("prices")
}

#[test]
fn a_pool_on_the_index_curve_needs_no_adjustment() {
    let m = market(&[flat(0.012), flat(0.012), flat(0.012), flat(0.012)]);
    let skew = index_skew(&indices(), &names(), &m).expect("solves");
    for (_, factor) in &skew.segments {
        assert!((factor - 1.0).abs() < 1e-10, "{factor}");
    }
}

#[test]
fn a_pool_off_the_index_reprices_after_adjustment() {
    let m = market(&[
        sloped(0.006, 0.010),
        sloped(0.008, 0.012),
        sloped(0.010, 0.016),
        sloped(0.004, 0.009),
    ]);
    let indices = indices();
    let skew = index_skew(&indices, &names(), &m).expect("solves");
    assert_eq!(skew.segments.len(), 3);
    let adjusted = skew.adjusted_market(&m, &names()).expect("adjusts");
    for index in &indices {
        let before = index_intrinsic(index, &names(), &m).expect("values").value;
        let after = index_intrinsic(index, &names(), &adjusted)
            .expect("values")
            .value;
        let target = index_value(index, &m);
        assert!(
            (before - target).abs() > 1.0,
            "the pool already priced the index"
        );
        assert!(
            (after - target).abs() < 1e-10 * 10_000_000.0,
            "{after} vs {target}"
        );
    }
    // Each factor applies only from its previous pillar: the 3Y factor solved
    // alone is the 3Y factor solved with the rest.
    let alone = index_skew(&indices[..1], &names(), &m).expect("solves");
    assert!((alone.segments[0].1 - skew.segments[0].1).abs() < 1e-12);
    assert!(skew.segments.iter().any(|(_, f)| (f - 1.0).abs() > 1e-3));
}

#[test]
fn a_scaled_curve_is_exact_on_its_base() {
    let base = (*sloped(0.008, 0.015)).clone();
    let scaled = ScaledSurvival::new(base.clone(), &[(d(2040, 1, 1), 1.7)]).expect("scales");
    let (b, s) = (base.view::<f64>(), Survival::Scaled(scaled));
    let s = s.view::<f64>();
    for date in [d(2027, 1, 1), d(2029, 6, 20), d(2031, 3, 3), d(2045, 1, 1)] {
        let (lb, ls) = (b.log_survival(date).unwrap(), s.log_survival(date).unwrap());
        assert!((ls - 1.7 * lb).abs() < 1e-14, "{ls} vs {lb}");
        let (hb, hs) = (b.hazard_rate(date).unwrap(), s.hazard_rate(date).unwrap());
        assert!((hs - 1.7 * hb).abs() < 1e-14);
    }
}

#[test]
fn a_skew_is_refused_where_the_contracts_do_not_ascend() {
    let m = market(&[flat(0.01), flat(0.01), flat(0.01), flat(0.01)]);
    let mut backwards = indices();
    backwards.reverse();
    assert!(index_skew(&backwards, &names(), &m).is_err());
    assert!(index_skew(&[], &names(), &m).is_err());
}
