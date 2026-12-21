//! A base-correlation curve calibrates from a tranche
//! capital structure.
//!
//! The fixture is the credit-correlation one: CDX.NA.IG series 46, 5Y,
//! trade date 2026-05-21, flat 3% discount, flat 1.2% hazard, 40% recovery,
//! and the skew 0.28 / 0.42 / 0.55 at 3% / 7% / 15%. The tranches'
//! own fair spreads are the quotes; the bootstrap must find the skew back.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::credit::{discount, trade_date};
use crate::common::usd;
use std::sync::Arc;

use helixrs::statics::templates::credit::cdx_na_ig;
use helixrs::{
    BaseCorrelation, CalibrationError, CdoTranche, CollateralSpec, DayCountFraction, FlatHazard,
    MarketContext, Priceable, PricingRiskFactors, Survival, Tolerance, calibrate_base_correlation,
};

const POOL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";
const RECOVERY: f64 = 0.40;
const FIXTURE_SKEW: [(f64, f64); 3] = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)];

fn survival() -> Survival {
    Survival::FlatHazard(
        FlatHazard::new(trade_date(), 0.012, DayCountFraction::Act365Fixed).expect("curve"),
    )
}
fn fixture_skew() -> BaseCorrelation {
    BaseCorrelation::new(&FIXTURE_SKEW).expect("curve")
}
fn market(correlation: BaseCorrelation) -> MarketContext {
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(
            INDEX_ID.parse().unwrap(),
            Arc::new(survival()),
            Some(RECOVERY),
        )
        .with_base_correlation(INDEX_ID.parse().unwrap(), Arc::new(correlation))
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
fn with_view<T>(
    product: &CdoTranche,
    market: &MarketContext,
    read: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    read(&resolved)
}
/// The fixture's structure, each tranche rebuilt at its fair spread on the skew.
fn structure() -> Vec<CdoTranche> {
    let known = market(fixture_skew());
    let mut attach = 0.0;
    FIXTURE_SKEW
        .iter()
        .map(|&(detach, _)| {
            let fair = with_view(&tranche(attach, detach, 0.01), &known, |v| {
                tranche(attach, detach, 0.01).par_rate(v).expect("prices")
            });
            let t = tranche(attach, detach, fair);
            attach = detach;
            t
        })
        .collect()
}
fn solve(tranches: &[CdoTranche]) -> Result<helixrs::CalibratedBaseCorrelation, CalibrationError> {
    calibrate_base_correlation(
        &discount(),
        &survival(),
        Some(RECOVERY),
        tranches,
        Tolerance::default(),
    )
}
/// What a solved correlation may leave of a tranche's value on this pool.
/// The solver resolves the correlation to its step tolerance, and at
/// ten million of pool a correlation step of 1e-14 is around 1e-7 of money,
/// so the honest bound is that granularity with headroom — the residual
/// tolerance asks for less money than the solve's unknown can express.
const POOL_FLOOR: f64 = 1e-6;

fn assert_recovers(out: &helixrs::CalibratedBaseCorrelation, tranches: &[CdoTranche]) {
    for (k, &(detach, rho)) in FIXTURE_SKEW.iter().enumerate() {
        let solved = out.curve.correlation(detach);
        assert!(
            (solved - rho).abs() < 1e-8,
            "tranche {k} detaching at {detach}: solved {solved} vs fixture {rho}"
        );
        assert!(out.solves[k].residual.abs() <= POOL_FLOOR);
    }
    let solved = market(out.curve.clone());
    for (k, t) in tranches.iter().enumerate() {
        let value = with_view(t, &solved, |v| t.npv(v).expect("prices"));
        assert!(value.abs() <= POOL_FLOOR, "tranche {k} reprices to {value}");
    }
}

#[test]
fn the_bootstrap_recovers_the_curve_its_quotes_came_from() {
    let tranches = structure();
    let out = solve(&tranches).expect("solves");
    assert_eq!(out.solves.len(), 3);
    // Bisection alone takes over forty iterations on this fixture.
    assert!(
        out.solves.iter().all(|s| s.iterations < 25),
        "{:?}",
        out.solves
    );
    assert_recovers(&out, &tranches);
}

#[test]
fn an_upfront_quoted_equity_tranche_solves_the_same_correlation() {
    let mut tranches = structure();
    // The equity piece at a 500bp running coupon: its fair upfront on the skew
    // is the buyer's value per unit tranche notional.
    let known = market(fixture_skew());
    let mut equity = tranche(0.0, 0.03, 0.05);
    let upfront =
        with_view(&equity, &known, |v| equity.npv(v).expect("prices")) / equity.tranche_notional();
    assert!(
        upfront.abs() > 1e-4,
        "the fixture's upfront is not trivial: {upfront}"
    );
    equity.upfront = upfront;
    tranches[0] = equity;
    let out = solve(&tranches).expect("solves");
    assert_recovers(&out, &tranches);
}

#[test]
fn a_mezzanine_upfront_uses_its_own_coupon_on_both_caps() {
    let mut tranches = structure();
    let mut mezz = tranche(0.03, 0.07, 0.05);
    let upfront = with_view(&mezz, &market(fixture_skew()), |v| mezz.npv(v).unwrap());
    mezz.upfront = upfront / mezz.tranche_notional();
    tranches[1] = mezz;
    assert_recovers(&solve(&tranches).unwrap(), &tranches);
}

#[test]
fn a_gap_in_the_structure_is_refused() {
    let tranches = vec![tranche(0.0, 0.03, 0.01), tranche(0.07, 0.15, 0.01)];
    let err = solve(&tranches).expect_err("refuses");
    assert!(matches!(err, CalibrationError::Malformed(_)), "{err}");
    assert!(err.to_string().contains("contiguous"), "{err}");
}

#[test]
fn a_structure_not_attaching_at_zero_is_refused() {
    let tranches = vec![tranche(0.03, 0.07, 0.01)];
    let err = solve(&tranches).expect_err("refuses");
    assert!(matches!(err, CalibrationError::Malformed(_)), "{err}");
}

#[test]
fn a_quote_no_correlation_reprices_is_refused_naming_the_tranche() {
    let mut tranches = structure();
    // Equity protection at one basis point: cheaper than any correlation
    // makes it.
    tranches[0] = tranche(0.0, 0.03, 0.0001);
    let err = solve(&tranches).expect_err("refuses");
    match err {
        CalibrationError::NoCorrelation { tranche, detach } => {
            assert_eq!(tranche, 0);
            assert!((detach - 0.03).abs() < 1e-15);
        }
        other => panic!("expected NoCorrelation, got {other}"),
    }
}

#[test]
fn a_tranche_needing_the_market_recovery_fails_without_one() {
    let tranches = structure();
    let err = calibrate_base_correlation(
        &discount(),
        &survival(),
        None,
        &tranches,
        Tolerance::default(),
    )
    .expect_err("refuses");
    assert!(err.to_string().contains("recovery"), "{err}");
}

#[test]
fn a_tranche_reading_a_market_floor_or_dof_is_refused_up_front() {
    for marked in [
        structure()[0].clone().on_market_recovery_floor(),
        structure()[0].clone().on_market_copula_dof(),
    ] {
        let mut tranches = structure();
        tranches[0] = marked;
        assert!(matches!(
            solve(&tranches),
            Err(CalibrationError::Malformed(_))
        ));
    }
}
