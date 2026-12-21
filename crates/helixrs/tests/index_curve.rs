//! An index survival curve calibrates from index
//! contracts quoted as upfronts, pins under the index id, prices a tranche
//! and feeds the base-correlation bootstrap.
//!
//! The fixture is the credit-correlation one: CDX.NA.IG series 46, trade
//! date 2026-05-21, flat 3% discount, 40% recovery, the fixture skew.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::credit::trade_date;
use crate::common::pricing::npv;
use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::curves::survival::IsdaSurvival;
use helixrs::statics::templates::credit::cdx_na_ig;
use helixrs::{
    AnyInstrument, BaseCorrelation, CalibrationInstrument, CdoTranche, CollateralSpec, Curve,
    CurveId, DayCountFraction, IndexCreditDefaultSwap, MarketContext, PiecewiseDiscount, Priceable,
    PricingRiskFactors, Survival, Tolerance, calibrate_base_correlation, calibrate_survival_on,
};
use jiff::civil::Date;

const POOL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";
const RECOVERY: f64 = 0.40;
const TENORS: [u32; 4] = [3, 5, 7, 10];
const HAZARDS: [f64; 4] = [0.010, 0.012, 0.014, 0.016];
const FIXTURE_SKEW: [(f64, f64); 3] = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)];

fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2040, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade_date(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(trade_date(), &pillars).expect("curve"),
    )
}
fn contract(tenor: u32) -> IndexCreditDefaultSwap {
    IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade_date(), 46, tenor, POOL, true)
}
fn known() -> IsdaSurvival {
    let segments: Vec<(Date, f64)> = TENORS
        .iter()
        .zip(HAZARDS)
        .map(|(t, h)| (contract(*t).cds.maturity(), h))
        .collect();
    IsdaSurvival::new(trade_date(), &segments, DayCountFraction::Act365Fixed).expect("curve")
}
fn market(curve: impl Into<helixrs::market::store::PinnedSurvival>) -> MarketContext {
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(INDEX_ID.parse().unwrap(), curve, Some(RECOVERY))
        .with_base_correlation(
            INDEX_ID.parse().unwrap(),
            Arc::new(BaseCorrelation::new(&FIXTURE_SKEW).expect("curve")),
        )
}
fn tranche(attach: f64, detach: f64, spread: f64) -> CdoTranche {
    CdoTranche::standard(
        &cdx_na_ig(),
        trade_date(),
        46,
        5,
        POOL,
        attach,
        detach,
        spread,
        true,
    )
    .expect("well formed")
}

#[test]
fn the_index_ladder_recovers_its_curve_and_feeds_the_tranche() {
    let on_known = market(Survival::Isda(known()));
    // The market's quote: the fair upfront at the standard 100bp coupon — the
    // one the contract carrying it is worth nothing at. It is paid at cash
    // settlement, so it is the value over the settlement discount factor,
    // which the value's slope in the upfront gives.
    let calibration_instruments: Vec<CalibrationInstrument> = TENORS
        .iter()
        .map(|t| {
            let c = contract(*t);
            let bare = npv(&c, &on_known);
            let upfront = bare / (bare - npv(&c.clone().with_upfront(1.0), &on_known));
            CalibrationInstrument::upfront(
                c.cds.maturity(),
                AnyInstrument::IndexCds(Box::new(c)),
                upfront,
            )
        })
        .collect();
    let solved = calibrate_survival_on(
        &helixrs::MarketContext::new(trade_date()),
        &calibration_instruments,
        &discount(),
        Some(RECOVERY),
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    for (i, (h, expected)) in solved.curve.parameters().iter().zip(HAZARDS).enumerate() {
        assert!((h - expected).abs() < 1e-9, "pillar {i}: {h} vs {expected}");
    }
    let calibrated_curve = solved.curve.clone();
    let on_solved = market(solved);
    assert!(
        on_solved
            .provenance(&CurveId::Credit(INDEX_ID.parse().unwrap()))
            .is_some(),
        "the index curve pins with its ladder"
    );
    let equity = tranche(0.0, 0.03, 0.01);
    let a = npv(&equity, &on_known);
    let b = npv(&equity, &on_solved);
    assert!((a - b).abs() < 1e-6, "tranche on known {a} vs solved {b}");
    // The skew bootstrapped on the solved curve is the fixture's.
    let mut attach = 0.0;
    let structure: Vec<CdoTranche> = FIXTURE_SKEW
        .iter()
        .map(|&(detach, _)| {
            let lifted = on_known.lift::<f64>();
            let view = on_known.view(&lifted).expect("layout");
            let probe = tranche(attach, detach, 0.01);
            let resolved = view
                .resolve(&probe.risk_factors().expect("declares"))
                .expect("resolves");
            let fair = probe.par_rate(&resolved).expect("prices");
            let t = tranche(attach, detach, fair);
            attach = detach;
            t
        })
        .collect();
    let skew = calibrate_base_correlation(
        &discount(),
        &Survival::Isda(calibrated_curve),
        Some(RECOVERY),
        &structure,
        Tolerance::default(),
    )
    .expect("bootstraps");
    for &(detach, rho) in &FIXTURE_SKEW {
        assert!((skew.curve.correlation(detach) - rho).abs() < 1e-8);
    }
}
