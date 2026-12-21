//! Amraoui–Hitier stochastic recovery on a CDO tranche.
//!
//! Under `RecoveryModel::AmraouiHitier { floor }` the
//! pool's conditional loss at factor `m` is
//! `(1 − R̃)·Φ((Φ⁻¹(p·(1 − R̄)/(1 − R̃)) − √ρ·m)/√(1 − ρ))` (Amraoui & Hitier
//! 2008; Li 2009, eq. 29). It integrates to the index's `p·(1 − R̄)` at every
//! correlation and lets the pool lose up to `1 − R̃`. No outside figure
//! pins this model, so the properties are the checks:
//! the floor at the mean is constant recovery, the whole structure keeps the
//! index's loss, loss moves up the structure, AD is the bumps', a credit
//! event keeps the model, and the skew calibrates under it.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::templates::credit::cdx_na_ig;
use helixrs::{
    BaseCorrelation, CdoTranche, CollateralSpec, CreditError, CreditEvent, Curve, DayCountFraction,
    FlatHazard, MarketContext, PiecewiseDiscount, Priceable, PricingError, PricingRiskFactors,
    RecoveryModel, Survival, Tolerance, calibrate_base_correlation,
};
use jiff::civil::Date;

const POOL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";
const FIXTURE_SKEW: [(f64, f64); 3] = [(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)];
const FLOOR: f64 = 0.10;

fn trade() -> Date {
    d(2026, 5, 21)
}
fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(trade(), &pillars).expect("curve"))
}
fn survival(hazard: f64) -> Survival {
    Survival::FlatHazard(
        FlatHazard::new(trade(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
    )
}
fn market_on(hazard: f64, recovery: f64, correlation: BaseCorrelation) -> MarketContext {
    MarketContext::new(trade())
        .with_discount(
            CollateralSpec::Currency("USD".parse().expect("a currency")),
            Arc::new(discount()),
        )
        .with_credit_curve(
            INDEX_ID.parse().unwrap(),
            Arc::new(survival(hazard)),
            Some(recovery),
        )
        .with_base_correlation(INDEX_ID.parse().unwrap(), Arc::new(correlation))
}
fn skew(shift: f64) -> BaseCorrelation {
    BaseCorrelation::new(&[
        (0.03, 0.28 + shift),
        (0.07, 0.42 + shift),
        (0.15, 0.55 + shift),
    ])
    .expect("a curve")
}
fn market(hazard: f64, recovery: f64, shift: f64) -> MarketContext {
    market_on(hazard, recovery, skew(shift))
}
fn tranche(attach: f64, detach: f64) -> CdoTranche {
    CdoTranche::standard(
        &cdx_na_ig(),
        trade(),
        46,
        5,
        POOL,
        attach,
        detach,
        0.01,
        true,
    )
    .expect("well formed")
}
fn floored(attach: f64, detach: f64, floor: f64) -> CdoTranche {
    tranche(attach, detach)
        .with_recovery_floor(floor)
        .expect("a floor in [0, 1)")
}
fn priced<T>(
    product: &CdoTranche,
    market: &MarketContext,
    read: impl FnOnce(&CdoTranche, &helixrs::PricingView<'_, f64>) -> Result<T, PricingError>,
) -> Result<T, PricingError> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    read(product, &resolved)
}
fn npv(product: &CdoTranche, market: &MarketContext) -> f64 {
    priced(product, market, Priceable::npv).expect("prices")
}
fn par(product: &CdoTranche, market: &MarketContext) -> f64 {
    priced(product, market, Priceable::par_rate).expect("prices")
}
const STRUCTURE: [(f64, f64); 6] = [
    (0.0, 0.03),
    (0.03, 0.07),
    (0.07, 0.15),
    (0.15, 0.30),
    (0.30, 1.0),
    (0.60, 1.0),
];

/// Constant recovery is the default and the tranche it always was; a floor
/// at the mean recovery reproduces it to rounding.
#[test]
fn a_floor_at_the_mean_is_constant_recovery() {
    assert_eq!(
        tranche(0.0, 0.03).recovery_model,
        RecoveryModel::Constant.into()
    );
    let m = market(0.012, 0.40, 0.0);
    for (a, dt) in STRUCTURE {
        let constant = tranche(a, dt);
        let at_mean = floored(a, dt, 0.40);
        let (v0, v1) = (npv(&constant, &m), npv(&at_mean, &m));
        assert!(
            (v1 - v0).abs() <= 1e-12 * v0.abs().max(1.0),
            "[{a}, {dt}]: {v1} vs {v0}"
        );
        let (p0, p1) = (par(&constant, &m), par(&at_mean, &m));
        assert!(
            (p1 - p0).abs() <= 1e-12 * p0.abs().max(1e-6),
            "[{a}, {dt}] par"
        );
    }
}

/// The 0-100% tranche is the index's expected loss: equal under the floor
/// and without it, at every correlation.
#[test]
fn the_whole_structure_keeps_the_index_loss_at_every_correlation() {
    for rho in [0.05, 0.3, 0.6, 0.9] {
        let flat = BaseCorrelation::new(&[(0.03, rho), (0.15, rho)]).expect("a curve");
        let m = market_on(0.012, 0.40, flat);
        let (with, without) = (
            npv(&floored(0.0, 1.0, FLOOR), &m),
            npv(&tranche(0.0, 1.0), &m),
        );
        assert!(
            (with - without).abs() <= 1e-9 * without.abs(),
            "ρ {rho}: {with} vs {without}"
        );
    }
}

/// At the same skew the floor takes spread from the junior tranches and
/// gives it to the seniors; the 60-100% super senior, above the constant model's
/// maximum loss of 60%, carries loss only under the floor.
#[test]
fn the_floor_moves_loss_up_the_structure() {
    let m = market(0.012, 0.40, 0.0);
    let spread = |t: &CdoTranche| par(t, &m);
    // At the fixture skew: 18.0% → 16.6% equity, 2.70% → 2.29% and 1.07% →
    // 0.91% on the mezzanines, 0.70% → 0.78% and 4.0 → 8.9 bp above.
    for (a, dt) in [(0.0, 0.03), (0.03, 0.07), (0.07, 0.15)] {
        assert!(
            spread(&floored(a, dt, FLOOR)) < spread(&tranche(a, dt)),
            "[{a}, {dt}]"
        );
    }
    for (a, dt) in [(0.15, 0.30), (0.30, 1.0)] {
        assert!(
            spread(&floored(a, dt, FLOOR)) > spread(&tranche(a, dt)),
            "[{a}, {dt}]"
        );
    }
    assert_eq!(spread(&tranche(0.60, 1.0)), 0.0);
    assert!(spread(&floored(0.60, 1.0, FLOOR)) > 1e-6);
    // A lower floor moves more.
    assert!(spread(&floored(0.60, 1.0, 0.0)) > spread(&floored(0.60, 1.0, FLOOR)));
}

/// First and second order in each lifted input — the hazard, the market
/// recovery (which moves the default threshold under the floor) and the
/// skew — are the central bumps', floored and constant.
#[test]
fn a_floored_tranche_differentiates_as_it_bumps() {
    let (hazard, recovery) = (0.012, 0.40);
    let base = market(hazard, recovery, 0.0);
    let ids: Vec<String> = {
        let lifted = base.lift::<f64>();
        base.view(&lifted)
            .expect("layout")
            .input_ids()
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    for t in [
        floored(0.03, 0.07, FLOOR),
        floored(0.15, 0.30, FLOOR),
        floored(0.60, 1.0, FLOOR),
        tranche(0.03, 0.07),
    ] {
        let forward_value = |label: &str| -> helixrs::qad::SecondOrderForward<f64> {
            let index = ids
                .iter()
                .position(|id| id.contains(label))
                .unwrap_or_else(|| panic!("{label} in {ids:?}"));
            let lifted = base
                .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
                .expect("its own length");
            let view = base.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&t.risk_factors().expect("declares"))
                .expect("resolves");
            t.npv(&resolved).expect("a value")
        };
        let value = npv(&t, &base);
        // A flat-hazard curve lifts its hazard; its label names the entity.
        for (label, bumped, h) in [
            (
                "recovery",
                &(|x: f64| market(hazard, recovery + x, 0.0)) as &dyn Fn(f64) -> MarketContext,
                1e-4,
            ),
            (
                "base correlation CDX.NA.IG.46v1 3%",
                &|x: f64| {
                    market_on(
                        hazard,
                        recovery,
                        BaseCorrelation::new(&[(0.03, 0.28 + x), (0.07, 0.42), (0.15, 0.55)])
                            .expect("a curve"),
                    )
                },
                1e-4,
            ),
            (
                "credit(CDX.NA.IG.46v1) level 0",
                &|x: f64| market(hazard + x, recovery, 0.0),
                1e-5,
            ),
        ] {
            assert!(
                ids.iter().any(|id| id.contains(label)),
                "{label} not lifted in {ids:?}"
            );
            let j = forward_value(label);
            assert!((j.value() - value).abs() <= 1e-9 * value.abs().max(1.0));
            let (up, down) = (npv(&t, &bumped(h)), npv(&t, &bumped(-h)));
            let first = (up - down) / (2.0 * h);
            let second = (up - 2.0 * value + down) / (h * h);
            assert!(
                (j.first_derivative() - first).abs() < 1e-6 * first.abs().max(1.0),
                "[{}, {}] {label}: {} vs {first}",
                t.attach,
                t.detach,
                j.first_derivative()
            );
            assert!(
                (j.second_derivative() - second).abs() < 1e-3 * second.abs().max(10.0),
                "[{}, {}] {label}: {} vs {second}",
                t.attach,
                t.detach,
                j.second_derivative()
            );
        }
    }
}

/// A credit event settles at its auction recovery whatever the model; the
/// eroded tranche keeps its floor and prices as a fresh floored tranche at
/// the adjusted points and factor.
#[test]
fn an_eroded_tranche_keeps_its_model() {
    let event = CreditEvent {
        entity: "ACME".to_owned(),
        weight: 1.0 / 125.0,
        auction_recovery: 0.40,
        event_date: d(2026, 7, 10),
    };
    let m = market(0.012, 0.40, 0.0);
    for (a, dt) in [(0.0, 0.03), (0.03, 0.07), (0.30, 1.0)] {
        let (after, settled) = floored(a, dt, FLOOR)
            .after_credit_event(&event)
            .expect("an event");
        let (_, constant) = tranche(a, dt).after_credit_event(&event).expect("an event");
        assert_eq!(settled, constant, "[{a}, {dt}]");
        assert_eq!(
            after.recovery_model,
            RecoveryModel::AmraouiHitier { floor: FLOOR }.into()
        );
        let fresh = floored(settled.attach, settled.detach, FLOOR)
            .with_index_factor(after.index_factor)
            .expect("a factor");
        assert_eq!(npv(&after, &m), npv(&fresh, &m), "[{a}, {dt}]");
    }
}

/// A floor outside `[0, 1)` is refused at booking; one above the mean
/// recovery the tranche prices at is refused at pricing, contract or market.
#[test]
fn a_floor_the_pool_cannot_carry_is_refused() {
    for bad in [1.0, -0.1, f64::NAN] {
        assert!(matches!(
            tranche(0.0, 0.03).with_recovery_floor(bad),
            Err(CreditError::RecoveryFloor(_))
        ));
    }
    let m = market(0.012, 0.40, 0.0);
    let refused = |t: &CdoTranche| {
        matches!(
            priced(t, &m, Priceable::npv),
            Err(PricingError::UnsupportedForProduct { .. })
        )
    };
    assert!(refused(&floored(0.0, 0.03, 0.45)));
    assert!(refused(&floored(0.0, 0.03, 0.35).with_fixed_recovery(0.30)));
    assert!(!refused(
        &floored(0.0, 0.03, 0.30).with_fixed_recovery(0.30)
    ));
}

/// Quotes struck under the floor calibrate back to the skew they came from:
/// the bootstrap prices each tranche through its own model.
#[test]
fn the_skew_calibrates_under_the_floor() {
    let known = market(0.012, 0.40, 0.0);
    let mut attach = 0.0;
    let quotes: Vec<CdoTranche> = FIXTURE_SKEW
        .iter()
        .map(|&(detach, _)| {
            let fair = par(&floored(attach, detach, FLOOR), &known);
            let t = CdoTranche::standard(
                &cdx_na_ig(),
                trade(),
                46,
                5,
                POOL,
                attach,
                detach,
                fair,
                true,
            )
            .expect("well formed")
            .with_recovery_floor(FLOOR)
            .expect("a floor");
            attach = detach;
            t
        })
        .collect();
    let out = calibrate_base_correlation(
        &discount(),
        &survival(0.012),
        Some(0.40),
        &quotes,
        Tolerance::default(),
    )
    .expect("solves");
    for &(detach, rho) in &FIXTURE_SKEW {
        let solved = out.curve.correlation(detach);
        assert!((solved - rho).abs() < 1e-8, "{detach}: {solved} vs {rho}");
    }
}

/// The recovery model is set by a setter, and the floor's setter is that
/// model stated.
#[test]
fn the_recovery_model_setter_states_the_model() {
    let market = tranche(0.0, 0.03).with_recovery_model(helixrs::TrancheRecovery::Market);
    assert_eq!(market.recovery_model, helixrs::TrancheRecovery::Market);
    assert_eq!(market, tranche(0.0, 0.03).on_market_recovery_floor());
    let floor = tranche(0.0, 0.03).with_recovery_model(RecoveryModel::AmraouiHitier { floor: 0.1 });
    assert_eq!(floor, floored(0.0, 0.03, 0.1));
}
