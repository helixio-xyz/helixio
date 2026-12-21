//! The repack gap by Monte Carlo, verified: reproducibility, the reduction to
//! the correlated closed form without crises or a trigger, the first-crisis
//! truncation, the trigger, the legs and profiles, the settings refusals, the
//! crisis labels, and risk on common random numbers against the analytic AD
//! risk.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::curves::survival::PiecewiseSurvival;
use helixrs::{
    AssetSwap, CallableBond, CollateralSpec, Curve, DayCountFraction, FixedRateBond, Frequency,
    MarketContext, Period, PeriodUnit, PiecewiseDiscount, PricingError, PricingRiskFactors,
    RepackEngine, RepackNote, SimulatedGap, SimulationSettings, Survival, ValuationTrigger,
    credit_crisis_default_label, credit_crisis_jump_mean_label, credit_crisis_rate_label,
    repack_gap, simulate_repack_gap, simulate_repack_gap_risk,
};

const FACE: f64 = 1_000_000.0;
const INDEX: &str = "USD-SOFR-TERM-3M";

fn issuer() -> helixrs::CreditCurveId {
    "ACME/SeniorUnSec/XR14/USD"
        .parse()
        .expect("a credit identity")
}

fn valuation() -> Date {
    d(2026, 1, 1)
}

fn curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (d(2027, 1, 1), 0.030),
        (d(2031, 1, 1), 0.033),
        (d(2036, 1, 1), 0.036),
        (d(2041, 1, 1), 0.037),
    ]
    .into_iter()
    .map(|(date, z)| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
        (date, (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
    )
}

fn survival(hazard: f64) -> Survival {
    let pillars: Vec<(Date, f64)> = (1..=15)
        .map(|i| (d(2026 + i, 1, 1), (-hazard * f64::from(i)).exp()))
        .collect();
    Survival::Piecewise(
        PiecewiseSurvival::new(valuation(), &pillars, DayCountFraction::Act365Fixed)
            .expect("survival"),
    )
}

/// A 6-year 6% bullet repacked par/par, a month forward. At the fixture's
/// low recovery the claim's excess over the strike is not remote, so the gap
/// is a few thousand on a million.
fn note() -> RepackNote {
    let bond = FixedRateBond::bullet(
        usd(),
        d(2026, 2, 2),
        d(2032, 2, 2),
        0.06,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        FACE,
    )
    .expect("well formed");
    let swap = AssetSwap::new(
        CallableBond::new(bond, Vec::new()),
        d(2026, 2, 2),
        INDEX,
        Period::new(3, PeriodUnit::Month),
        FACE,
        100.0,
        0.0080,
    )
    .expect("well formed");
    RepackNote::new(swap, issuer(), FACE).expect("well formed")
}

fn market(rho: f64, crisis: (f64, f64, f64), recovery: f64) -> MarketContext {
    let c = Arc::new(curve());
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection(INDEX, c)
        .with_credit_curve(issuer(), Arc::new(survival(0.03)), Some(recovery))
        .with_hull_white(usd(), 0.03, 0.010)
        .with_credit_intensity(&issuer(), usd(), 0.20, 0.010, rho)
        .with_credit_crisis(&issuer(), crisis.0, crisis.1, crisis.2)
}

/// The issuer's recovery: low, as for a structurally subordinated issuer.
const RECOVERY: f64 = 0.05;
const NO_CRISIS: (f64, f64, f64) = (0.0, 0.0, 0.0);
const CRISIS: (f64, f64, f64) = (0.05, 0.02, 0.3);

fn settings(paths: usize) -> SimulationSettings {
    SimulationSettings {
        paths,
        ..SimulationSettings::default()
    }
}

fn simulate(
    n: &RepackNote,
    m: &MarketContext,
    s: &SimulationSettings,
) -> Result<SimulatedGap, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&n.simulation_factors()?)?;
    simulate_repack_gap(n, &resolved, s)
}

fn analytic(n: &RepackNote, m: &MarketContext) -> f64 {
    let n = n.clone().with_engine(RepackEngine::Correlated);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");
    repack_gap(&n, &resolved).expect("charges").charge
}

fn trigger(level: f64) -> ValuationTrigger {
    let monitoring: Vec<Date> = (0..72)
        .map(|k| d(2026, 2, 1) + jiff::Span::new().days(30 * k))
        .collect();
    ValuationTrigger {
        level,
        monitoring,
        liquidation_lag_days: 10,
    }
}

// --- reproducibility ---------------------------------------------------------

#[test]
fn the_same_seed_gives_the_same_numbers() {
    let m = market(-0.3, CRISIS, RECOVERY);
    let a = simulate(&note(), &m, &settings(2000)).expect("simulates");
    let b = simulate(&note(), &m, &settings(2000)).expect("simulates");
    assert_eq!(a, b);
    let other = simulate(
        &note(),
        &m,
        &SimulationSettings {
            seed: 99,
            ..settings(2000)
        },
    )
    .expect("simulates");
    assert_ne!(a.charge, other.charge);
    let spread = 4.0 * (a.standard_error.powi(2) + other.standard_error.powi(2)).sqrt();
    assert!(
        (a.charge - other.charge).abs() <= spread,
        "{} vs {}",
        a.charge,
        other.charge
    );
}

// --- the reduction to the closed form --------------------------------------------

/// Without crises or a trigger the simulation is the correlated closed form,
/// within three standard errors.
fn meets_the_closed_form(rho: f64) {
    let m = market(rho, NO_CRISIS, RECOVERY);
    let sim = simulate(&note(), &m, &settings(40_000)).expect("simulates");
    let closed = analytic(&note(), &m);
    assert!(
        (sim.charge - closed).abs() <= 3.0 * sim.standard_error,
        "rho {rho}: simulated {} ± {} vs closed form {closed}",
        sim.charge,
        sim.standard_error
    );
    assert_eq!(sim.legs.crisis_default, 0.0);
    assert_eq!(sim.legs.trigger_gapped + sim.legs.trigger_slow, 0.0);
}

#[test]
fn without_crises_the_simulation_is_the_closed_form_at_wrong_way_correlation() {
    meets_the_closed_form(-0.5);
}

#[test]
fn without_crises_the_simulation_is_the_closed_form_at_independence() {
    meets_the_closed_form(0.0);
}

#[test]
fn without_crises_the_simulation_is_the_closed_form_at_right_way_correlation() {
    meets_the_closed_form(0.5);
}

// --- crises -------------------------------------------------------------------------

#[test]
fn the_first_crisis_truncation_is_small() {
    let m = market(-0.3, CRISIS, RECOVERY);
    let first = simulate(&note(), &m, &settings(20_000)).expect("simulates");
    let all = simulate(
        &note(),
        &m,
        &SimulationSettings {
            repeat_crises: true,
            ..settings(20_000)
        },
    )
    .expect("simulates");
    let band = 3.0 * (first.standard_error.powi(2) + all.standard_error.powi(2)).sqrt();
    assert!(
        (first.charge - all.charge).abs() <= band,
        "first crisis {} vs every crisis {} (band {band})",
        first.charge,
        all.charge
    );
    assert!(first.legs.crisis_default > 0.0);
}

// --- the trigger ---------------------------------------------------------------------

#[test]
fn a_trigger_at_zero_is_no_trigger() {
    let m = market(-0.3, CRISIS, RECOVERY);
    let untriggered = simulate(&note(), &m, &settings(4000)).expect("simulates");
    let triggered = simulate(
        &note().with_trigger(trigger(1e-6)).expect("well formed"),
        &m,
        &settings(4000),
    )
    .expect("simulates");
    assert_eq!(
        triggered.legs.trigger_gapped + triggered.legs.trigger_slow,
        0.0
    );
    // The monitoring dates step the paths through more points, so they draw
    // more numbers: the same law, other draws.
    let band = 3.0 * (triggered.standard_error.powi(2) + untriggered.standard_error.powi(2)).sqrt();
    assert!(
        (triggered.charge - untriggered.charge).abs() <= band,
        "{} vs {} (band {band})",
        triggered.charge,
        untriggered.charge
    );
}

#[test]
fn a_trigger_sheds_slow_defaults_but_not_crises() {
    // A volatile intensity: the collateral drifts through a high trigger
    // before default on many paths, and the defaults it sheds are the gap's.
    let calm =
        market(-0.3, NO_CRISIS, RECOVERY).with_credit_intensity(&issuer(), usd(), 0.20, 0.03, -0.3);
    let held = simulate(
        &note().with_trigger(trigger(0.97)).expect("well formed"),
        &calm,
        &settings(8000),
    )
    .expect("simulates");
    let plain = simulate(&note(), &calm, &settings(8000)).expect("simulates");
    assert!(held.legs.trigger_slow >= 0.0);
    assert!(
        held.legs.diffusive_default < plain.legs.diffusive_default,
        "{:?} vs {:?}",
        held.legs,
        plain.legs
    );
    // A rare distressed crisis — a 20,000bp jump that never defaults at
    // once — gaps the collateral straight through the trigger and below what
    // the swap is worth. Rare enough that the market's 3% hazard pays for it:
    // a crisis rate times its default effect above the hazard would ask the
    // diffusive intensity to be negative on average.
    let stormy = market(-0.3, (0.02, 2.0, 0.0), RECOVERY);
    let jumped = simulate(
        &note().with_trigger(trigger(0.80)).expect("well formed"),
        &stormy,
        &settings(8000),
    )
    .expect("simulates");
    assert!(jumped.legs.trigger_gapped > 0.0, "{:?}", jumped.legs);
}

// --- outputs --------------------------------------------------------------------------

#[test]
fn legs_sum_to_the_charge_and_the_pfe_rises_with_its_quantile() {
    let n = note().with_trigger(trigger(0.75)).expect("well formed");
    let m = market(-0.3, CRISIS, RECOVERY);
    let sim = simulate(&n, &m, &settings(8000)).expect("simulates");
    assert!((sim.legs.total() - sim.charge).abs() <= 1e-12 * sim.charge.abs().max(1.0));
    assert_eq!(sim.profile.len(), 24, "quarterly over six years");
    // A quantile of the gap given default, not a bound on its mean: where
    // most defaults carry no gap the 95% point can sit below the mean. On
    // the same paths a higher quantile reads no lower.
    let high = simulate(
        &n,
        &m,
        &SimulationSettings {
            pfe_quantile: 0.99,
            ..settings(8000)
        },
    )
    .expect("simulates");
    for (row, upper) in sim.profile.iter().zip(&high.profile) {
        assert!(row.default_weight >= 0.0, "{row:?}");
        assert!(
            row.pfe >= 0.0 && upper.pfe >= row.pfe,
            "{row:?} vs {upper:?}"
        );
        assert_eq!(row.expected_gap, upper.expected_gap);
    }
    assert!(sim.profile.iter().any(|r| r.pfe > 0.0));
}

#[test]
fn refused_settings() {
    let m = market(0.0, NO_CRISIS, RECOVERY);
    for s in [
        settings(1),
        settings(3),
        SimulationSettings {
            pfe_quantile: 1.0,
            ..settings(10)
        },
    ] {
        assert!(matches!(
            simulate(&note(), &m, &s),
            Err(PricingError::MalformedDeclaration { .. })
        ));
    }
}

// --- the crisis labels ------------------------------------------------------------------

#[test]
fn the_crisis_labels_list_and_an_impossible_probability_is_refused() {
    let m = market(0.0, CRISIS, RECOVERY);
    let labels = m.watched_labels();
    for label in [
        credit_crisis_rate_label(&issuer()),
        credit_crisis_jump_mean_label(&issuer()),
        credit_crisis_default_label(&issuer()),
    ] {
        assert!(labels.contains(&label.as_str()), "{label}");
    }
    match simulate(
        &note(),
        &market(0.0, (0.05, 0.02, 1.2), RECOVERY),
        &settings(10),
    ) {
        Err(PricingError::MalformedDeclaration { detail, .. }) => {
            assert!(
                detail.contains(&credit_crisis_default_label(&issuer())),
                "{detail}"
            );
        }
        other => panic!("expected the probability refused, got {other:?}"),
    }
    let bare = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve()))
        .with_projection(INDEX, Arc::new(curve()))
        .with_credit_curve(issuer(), Arc::new(survival(0.03)), Some(RECOVERY))
        .with_hull_white(usd(), 0.03, 0.010)
        .with_credit_intensity(&issuer(), usd(), 0.20, 0.010, 0.0);
    match simulate(&note(), &bare, &settings(10)) {
        Err(PricingError::MissingExogenous { label }) => {
            assert_eq!(label, credit_crisis_rate_label(&issuer()));
        }
        other => panic!("expected the missing rate, got {other:?}"),
    }
}

// --- risk on common random numbers ---------------------------------------------------------

#[test]
fn common_random_number_risk_meets_the_analytic_risk() {
    let n = note();
    let m = market(-0.4, NO_CRISIS, RECOVERY);
    let s = settings(8000);
    let simulated = simulate_repack_gap_risk(&n, &m, &s).expect("risks");
    let charge_error = simulate(&n, &m, &s).expect("simulates").standard_error;
    // The correlated closed form's sensitivities, by central difference
    // through the same lift.
    let closed_bump = |index: usize, h: f64| {
        let n = n.clone().with_engine(RepackEngine::Correlated);
        let mut lifted = m.lift::<f64>();
        lifted.parameters_mut()[index] += h;
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&n.risk_factors().expect("declares"))
            .expect("resolves");
        repack_gap(&n, &resolved).expect("charges").charge
    };
    let mut checked = Vec::new();
    for (index, (id, sens)) in simulated.iter().enumerate() {
        // The closed form reads no crisis: compare every input both read.
        if id.to_string().contains("-CRISIS-") {
            assert_eq!(*sens, 0.0, "{id}: no crisis, no crisis risk");
            continue;
        }
        let closed = (closed_bump(index, 1e-6) - closed_bump(index, -1e-6)) / 2e-6;
        // Curve and recovery risk on common numbers is tight; the
        // intensity's vol and mean reversion carry the most noise. A sensitivity near zero is held to three of the
        // charge's own standard errors per unit.
        let tolerance = 0.10 * closed.abs() + 3.0 * charge_error;
        assert!(
            (sens - closed).abs() <= tolerance,
            "{id}: simulated {sens} vs closed form {closed} (tolerance {tolerance})"
        );
        if closed != 0.0 {
            checked.push(id.clone());
        }
    }
    let named = |needle: &str| checked.iter().any(|id| format!("{id:?}").contains(needle));
    for needle in ["Discount", "Credit", "Recovery", "HW-USD-SIGMA", "CORR-IR"] {
        assert!(named(needle), "{needle} not compared");
    }
}
