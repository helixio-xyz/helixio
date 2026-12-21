//! The single-asset repack note and its gap charge, verified: the declaration
//! and its refusals, the market inputs each engine reads, the independent
//! engine against an explicit strip of Jamshidian calls and its zero-vol limit,
//! the correlated engine's reduction at zero correlation and its direction in
//! correlation, conservation between the two roles, and the refusals.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::curves::survival::{PiecewiseSurvival, SurvivalProbability};
use helixrs::models::analytic::OptionKind;
use helixrs::{
    AnyInstrument, AssetSwap, Book, CallableBond, CollateralSpec, Curve, DayCountFraction,
    FixedRateBond, Frequency, HullWhite, MarketContext, Period, PeriodUnit, PiecewiseDiscount,
    Priceable, PricingError, PricingRiskFactors, RepackEngine, RepackError, RepackNote, RepackRole,
    Survival, Trade, ValuationTrigger, YieldCurve, coupon_bond_option,
    credit_intensity_mean_reversion_label, credit_intensity_vol_label,
    credit_rate_correlation_label, repack_gap,
};

const FACE: f64 = 1_000_000.0;
const INDEX: &str = "USD-SOFR-TERM-3M";
/// An index the registry does not hold, which projects over the accrual
/// period: on one curve its claim carries no basis.
const ACCRUAL: &str = "USD-ACCRUAL";
const A: f64 = 0.03;
const SIGMA: f64 = 0.010;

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

/// A 10-year 5% bullet, repacked par/par starting a month out — so no
/// floating reset is already due.
fn swap() -> AssetSwap {
    swap_on(INDEX)
}

fn swap_on(index: &str) -> AssetSwap {
    let bond = FixedRateBond::bullet(
        usd(),
        d(2026, 2, 2),
        d(2036, 2, 2),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        FACE,
    )
    .expect("well formed");
    AssetSwap::new(
        CallableBond::new(bond, Vec::new()),
        d(2026, 2, 2),
        index,
        Period::new(3, PeriodUnit::Month),
        FACE,
        100.0,
        0.0080,
    )
    .expect("well formed")
}

fn note() -> RepackNote {
    RepackNote::new(swap(), issuer(), FACE).expect("well formed")
}

fn market_with(sigma: f64, hazard: f64, recovery: f64) -> MarketContext {
    market_on(INDEX, sigma, hazard, recovery)
}

fn market_on(index: &str, sigma: f64, hazard: f64, recovery: f64) -> MarketContext {
    let c = Arc::new(curve());
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection(index, c)
        .with_credit_curve(issuer(), Arc::new(survival(hazard)), Some(recovery))
        .with_hull_white(usd(), A, sigma)
}

fn market() -> MarketContext {
    market_with(SIGMA, 0.03, 0.40)
}

fn correlated(m: MarketContext, rho: f64) -> MarketContext {
    m.with_credit_intensity(&issuer(), usd(), 0.20, 0.010, rho)
}

fn gap(note: &RepackNote, m: &MarketContext) -> Result<helixrs::GapCharge<f64>, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&note.risk_factors()?)?;
    repack_gap(note, &resolved)
}

fn npv(note: &RepackNote, m: &MarketContext) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&note.risk_factors()?)?;
    note.npv(&resolved)
}

// --- the declaration ---------------------------------------------------------

#[test]
fn a_par_par_repack_is_declared() {
    let n = note();
    assert_eq!(n.issuer, issuer());
    assert_eq!(n.notional, FACE);
    assert_eq!(n.role, RepackRole::SwapCounterparty);
    assert_eq!(n.engine, RepackEngine::Independent);
    assert!(n.trigger.is_none());
    assert_eq!(n.maturity(), d(2036, 2, 2));
    let wrapped = AnyInstrument::RepackNote(Box::new(n));
    assert_eq!(wrapped.product_name(), "RepackNote");
    assert_eq!(wrapped.currency(), usd());
}

#[test]
fn malformed_notes_are_refused() {
    assert!(matches!(
        RepackNote::new(swap(), issuer(), 2.0 * FACE),
        Err(RepackError::NotionalMismatch { .. })
    ));
    assert!(matches!(
        RepackNote::new(
            swap().with_position(helixrs::Position::Short),
            issuer(),
            FACE
        ),
        Err(RepackError::SwapNotBought)
    ));
    let trigger = |level: f64, monitoring: Vec<Date>| ValuationTrigger {
        level,
        monitoring,
        liquidation_lag_days: 10,
    };
    assert!(matches!(
        note().with_trigger(trigger(1.2, vec![d(2027, 1, 1)])),
        Err(RepackError::TriggerLevel(_))
    ));
    assert!(matches!(
        note().with_trigger(trigger(0.6, vec![])),
        Err(RepackError::TriggerMonitoring)
    ));
    assert!(matches!(
        note().with_trigger(trigger(0.6, vec![d(2028, 1, 1), d(2027, 1, 1)])),
        Err(RepackError::TriggerMonitoring)
    ));
}

#[test]
fn roles_and_engines_parse() {
    assert_eq!(
        "noteholder".parse::<RepackRole>().ok(),
        Some(RepackRole::Noteholder)
    );
    assert_eq!(
        "correlated".parse::<RepackEngine>().ok(),
        Some(RepackEngine::Correlated)
    );
    let err = "issuer".parse::<RepackRole>().expect_err("refused");
    assert!(err.to_string().contains("swap_counterparty"), "{err}");
}

// --- market inputs -------------------------------------------------------------

#[test]
fn a_correlated_note_names_its_missing_label() {
    let n = note().with_engine(RepackEngine::Correlated);
    match npv(&n, &market()) {
        Err(PricingError::MissingExogenous { label }) => {
            assert_eq!(label, credit_intensity_mean_reversion_label(&issuer()));
        }
        other => panic!("expected the missing label, got {other:?}"),
    }
}

#[test]
fn the_intensity_labels_list_and_an_impossible_correlation_is_refused() {
    let m = correlated(market(), 0.3);
    let labels = m.watched_labels();
    for label in [
        credit_intensity_mean_reversion_label(&issuer()),
        credit_intensity_vol_label(&issuer()),
        credit_rate_correlation_label(usd(), &issuer()),
    ] {
        assert!(labels.contains(&label.as_str()), "{label} not listed");
    }
    let n = note().with_engine(RepackEngine::Correlated);
    match npv(&n, &correlated(market(), 1.5)) {
        Err(PricingError::MalformedDeclaration { detail, .. }) => {
            assert!(
                detail.contains(&credit_rate_correlation_label(usd(), &issuer())),
                "{detail}"
            );
        }
        other => panic!("expected the correlation refused, got {other:?}"),
    }
}

// --- the `Independent` engine ----------------------------------------------------

/// The claim bond at `t`, per unit face, as the explicit strip builds it:
/// coupons and redemption after `t`, less the spread on each later quarter.
/// On a note whose index projects over its accrual period, on one curve, so
/// no basis.
fn claim_flows(n: &RepackNote, t: Date) -> Vec<(Date, f64)> {
    let mut flows: Vec<(Date, f64)> = n
        .swap
        .bond
        .bond
        .dated_flows_per_100(valuation())
        .into_iter()
        .filter(|(date, _)| *date > t)
        .map(|(date, amount)| (date, amount / 100.0))
        .collect();
    for w in n.swap.float_schedule.windows(2) {
        if w[0] >= t {
            let tau = n.swap.float_day_count.year_fraction(w[0], w[1]);
            flows.push((w[1], -n.swap.spread * tau));
        }
    }
    flows.sort_by_key(|(date, _)| *date);
    let mut merged: Vec<(Date, f64)> = Vec::new();
    for (date, amount) in flows {
        match merged.last_mut() {
            Some(last) if last.0 == date => last.1 += amount,
            _ => merged.push((date, amount)),
        }
    }
    merged
}

#[test]
fn the_independent_engine_is_the_explicit_strip() {
    // At zero recovery the strike is the floating notional, par.
    let n = RepackNote::new(swap_on(ACCRUAL), issuer(), FACE).expect("well formed");
    let m = market_on(ACCRUAL, SIGMA, 0.03, 0.0);
    let charge = gap(&n, &m).expect("charges");
    let c = curve();
    let view = c.view::<f64>();
    let s = survival(0.03);
    let model = HullWhite::new(A, SIGMA).expect("model").lift::<f64>();
    let mut strip = 0.0;
    let mut prev = 1.0;
    for row in &charge.rows {
        let surv: f64 = s
            .view::<f64>()
            .survival_probability(row.date)
            .expect("survival");
        let flows = claim_flows(&n, row.date);
        if !flows.is_empty() {
            let (dates, coupons): (Vec<Date>, Vec<f64>) = flows.into_iter().unzip();
            let call = coupon_bond_option(
                &model,
                &view,
                row.date,
                &dates,
                &coupons,
                1.0,
                OptionKind::Call,
            )
            .expect("prices");
            strip += (prev - surv) * call * FACE;
        }
        prev = surv;
    }
    assert!(
        (charge.charge - strip).abs() <= 1e-13 * strip.abs().max(1.0),
        "engine {} vs strip {strip}",
        charge.charge
    );
    assert!(charge.charge > 0.0);
}

#[test]
fn at_zero_volatility_the_charge_is_the_intrinsic_sum() {
    let n = RepackNote::new(swap_on(ACCRUAL), issuer(), FACE).expect("well formed");
    let charge = gap(&n, &market_on(ACCRUAL, 0.0, 0.03, 0.0)).expect("charges");
    let c = curve();
    let view = c.view::<f64>();
    let s = survival(0.03);
    let mut intrinsic = 0.0;
    let mut prev = 1.0;
    for row in &charge.rows {
        let surv: f64 = s
            .view::<f64>()
            .survival_probability(row.date)
            .expect("survival");
        let p_t = view.discount(row.date).expect("df");
        let claim: f64 = claim_flows(&n, row.date)
            .iter()
            .map(|(date, c)| c * view.discount(*date).expect("df") / p_t)
            .sum();
        intrinsic += (prev - surv) * p_t * (claim - 1.0).max(0.0) * FACE;
        prev = surv;
    }
    assert!(
        (charge.charge - intrinsic).abs() <= 1e-12 * intrinsic.abs().max(1.0),
        "engine {} vs intrinsic {intrinsic}",
        charge.charge
    );
    assert!(intrinsic > 0.0, "a premium bond's claim is in the money");
}

/// The claim bond is the swap: at zero volatility and zero recovery the
/// expected gap at the first default date is the value to the bank of the
/// same asset swap starting there, by the swap's own pricer, over its
/// discount factor. A claim bond that counted a principal the bank does not
/// receive overstated every gap; this ties the two by independent code.
#[test]
fn the_claim_bond_is_the_swap() {
    let n = note();
    let m = market_with(0.0, 0.03, 0.0);
    let charge = gap(&n, &m).expect("charges");
    let first = charge.rows[0].date;
    let forward = AssetSwap::new(
        n.swap.bond.clone(),
        first,
        INDEX,
        Period::new(3, PeriodUnit::Month),
        FACE,
        100.0,
        n.swap.spread,
    )
    .expect("well formed");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&forward.risk_factors().expect("declares"))
        .expect("resolves");
    let to_bank: f64 = -forward.npv(&resolved).expect("prices");
    let df = curve().view::<f64>().discount(first).expect("df");
    let want = (to_bank / df).max(0.0);
    assert!(
        want > 0.0,
        "a premium bond's swap is worth something to the bank"
    );
    assert!(
        (charge.rows[0].expected_gap - want).abs() <= 1e-9 * want,
        "claim bond {} vs swap {want}",
        charge.rows[0].expected_gap
    );
}

#[test]
fn recovery_is_the_first_order_lever() {
    let n = note();
    let forty = gap(&n, &market_with(SIGMA, 0.03, 0.40))
        .expect("charges")
        .charge;
    let zero = gap(&n, &market_with(SIGMA, 0.03, 0.0))
        .expect("charges")
        .charge;
    assert!(
        zero > forty,
        "zero recovery {zero} vs forty percent {forty}"
    );
}

// --- the correlated engine ---------------------------------------------------------

#[test]
fn zero_correlation_is_the_independent_engine() {
    let independent = gap(&note(), &market()).expect("charges");
    let correlated_charge = gap(
        &note().with_engine(RepackEngine::Correlated),
        &correlated(market(), 0.0),
    )
    .expect("charges");
    assert_eq!(independent.rows.len(), correlated_charge.rows.len());
    for (i, c) in independent.rows.iter().zip(&correlated_charge.rows) {
        assert!(
            (i.contribution - c.contribution).abs() <= 1e-12 * i.contribution.abs().max(1e-9),
            "{}: {} vs {}",
            i.date,
            i.contribution,
            c.contribution
        );
    }
}

#[test]
fn wrong_way_correlation_raises_the_gap_for_a_fixed_receiving_bank() {
    let n = note().with_engine(RepackEngine::Correlated);
    let at = |rho: f64| gap(&n, &correlated(market(), rho)).expect("charges").charge;
    let (neg, zero, pos) = (at(-0.5), at(0.0), at(0.5));
    assert!(neg > zero && zero > pos, "{neg} {zero} {pos}");
}

// --- roles, conservation, rows ---------------------------------------------------

#[test]
fn the_banks_value_is_the_swap_less_the_gap() {
    let n = note();
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");
    let swap: f64 = n.swap_value(&resolved).expect("swap");
    let g = repack_gap(&n, &resolved).expect("charges").charge;
    let bank: f64 = n.npv(&resolved).expect("prices");
    assert!((bank - (swap - g)).abs() <= 1e-12 * swap.abs().max(1.0));
}

#[test]
fn the_two_roles_conserve_the_collateral() {
    for (engine, m) in [
        (RepackEngine::Independent, market()),
        (RepackEngine::Correlated, correlated(market(), -0.4)),
    ] {
        let bank = note().with_engine(engine);
        let notes = note().with_engine(engine).with_role(RepackRole::Noteholder);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&bank.risk_factors().expect("declares"))
            .expect("resolves");
        let collateral: f64 = bank.collateral_value(&resolved).expect("collateral");
        let total = npv(&bank, &m).expect("bank") + FACE * npv(&notes, &m).expect("notes");
        assert!(
            (total - collateral).abs() <= 1e-10 * collateral,
            "{engine:?}: {total} vs {collateral}"
        );
    }
}

#[test]
fn arranger_inventory_nets() {
    let m = market();
    let book = Book::new()
        .with(Trade::new(
            "SWAP",
            AnyInstrument::RepackNote(Box::new(note())),
            1.0,
        ))
        .with(Trade::new(
            "NOTES",
            AnyInstrument::RepackNote(Box::new(note().with_role(RepackRole::Noteholder))),
            0.25 * FACE,
        ));
    let bank = note();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bank.risk_factors().expect("declares"))
        .expect("resolves");
    let swap: f64 = bank.swap_value(&resolved).expect("swap");
    let g = repack_gap(&bank, &resolved).expect("charges").charge;
    let collateral: f64 = bank.collateral_value(&resolved).expect("collateral");
    let value = book.npv_on(&m).expect("values");
    // (1 − f)·(V − G) + f·A: the arranger keeps (1 − f) of the gap.
    let expected = 0.75 * (swap - g) + 0.25 * collateral;
    assert!(
        (value - expected).abs() <= 1e-10 * collateral,
        "{value} vs {expected}"
    );
}

#[test]
fn rows_sum_to_the_charge() {
    for (n, m) in [
        (note(), market()),
        (
            note().with_engine(RepackEngine::Correlated),
            correlated(market(), -0.3),
        ),
    ] {
        let charge = gap(&n, &m).expect("charges");
        let summed: f64 = charge.rows.iter().map(|r| r.contribution).sum();
        assert!((summed - charge.charge).abs() <= 1e-12 * charge.charge.abs().max(1.0));
        assert_eq!(charge.rows.len(), 40, "quarterly over ten years");
    }
}

// --- refusals --------------------------------------------------------------------

#[test]
fn a_trigger_needs_the_simulation() {
    let n = note()
        .with_trigger(ValuationTrigger {
            level: 0.6,
            monitoring: vec![d(2027, 1, 1), d(2028, 1, 1)],
            liquidation_lag_days: 10,
        })
        .expect("well formed");
    for engine in [RepackEngine::Independent, RepackEngine::Correlated] {
        let n = n.clone().with_engine(engine);
        let m = correlated(market(), 0.2);
        for result in [npv(&n, &m).map(|_| ()), gap(&n, &m).map(|_| ())] {
            match result {
                Err(PricingError::UnsupportedForProduct { entry_point, .. }) => {
                    assert!(entry_point.contains("simulate_repack_gap"), "{entry_point}");
                }
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
    }
}

#[test]
fn a_matured_note_has_no_gap() {
    let n = note();
    let later = {
        let pillars: Vec<(Date, f64)> = vec![(d(2037, 1, 1), 0.97)];
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(d(2036, 6, 1), &pillars).expect("curve"),
        )
    };
    let s = Survival::Piecewise(
        PiecewiseSurvival::new(
            d(2036, 6, 1),
            &[(d(2037, 1, 1), 0.97)],
            DayCountFraction::Act365Fixed,
        )
        .expect("survival"),
    );
    let c = Arc::new(later);
    let m = MarketContext::new(d(2036, 6, 1))
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection(INDEX, c)
        .with_credit_curve(issuer(), Arc::new(s), Some(0.4))
        .with_hull_white(usd(), A, SIGMA);
    let charge = gap(&n, &m).expect("charges");
    assert_eq!(charge.charge, 0.0);
    assert!(charge.rows.is_empty());
    assert_eq!(npv(&n, &m).expect("zero"), 0.0);
}
