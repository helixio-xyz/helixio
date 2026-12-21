//! A survival curve: the probability an issuer has not defaulted by a date, in
//! six steps — the Rust twin of `examples/python/curves/survival_curves.py`,
//! step for step on the same verbs.
//!
//! What it is: the curve a credit desk keeps for each name it trades: survival
//! probabilities by date, which a CDS, a risky bond or a counterparty exposure
//! discounts its contingent cashflows with. This example states one three ways,
//! reads default probabilities off it, and files it in a market under a full
//! credit identity with the recovery its quotes assume.
//!
//! Convention: survival S(t) runs from one today and falls with time. A hazard
//! rate h is the instantaneous default intensity, so a flat hazard gives
//! S(t) = exp(-h t), with t on ACT/365F. Between dated pillars the curve is
//! log-linear in survival, which is a flat hazard on each segment. CDS
//! maturities fall on the 20th of March, June, September and December, so the
//! pillars here do too. A credit identity is spelled ENTITY/SENIORITY/DOCCLAUSE/CCY:
//! the same issuer's senior and subordinated debt, or its USD and EUR
//! contracts, are different curves.
//!
//! What it shows:
//!  1. dated survival probabilities are returned exactly, with a flat hazard between them;
//!  2. one hazard rate is exp(-h t), and the credit triangle reads a spread off it;
//!  3. a default density is the other way in: survival is one less its integral;
//!  4. default probabilities over windows add up to the probability of default by the end;
//!  5. a risky zero coupon is the riskless factor times survival;
//!  6. a market files the curve under a credit identity, recovery beside it.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs` for discounting. The survival marks, hazards and recovery are
//! made up here.
//!
//! Python's `curves.SurvivalCurve(...)` is Rust's `Survival::Piecewise`,
//! `SurvivalCurve.flat_hazard(...)` is `Survival::FlatHazard`,
//! `SurvivalCurve.default_density(...)` is `Survival::Density`, and its
//! `survival` read is `survival_probability` on the curve's view.
//!
//! Run:  cargo run -p helixio-examples --example curves-survival_curves

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::{
    CollateralSpec, CreditCurveId, Currency, DayCountFraction, DensitySurvival, FlatHazard,
    MarketContext, PiecewiseSurvival, Survival, SurvivalProbability, YieldCurve,
};

// Made-up data for illustration, not a market record: a fictional issuer's
// survival to three, five and seven years (CDS dates), a flat 1.8% hazard, a
// default density rising from 1.5% to 2.6% a year over five years, and the
// 40% recovery a senior unsecured CDS is quoted on.
const THREE: Date = date(2029, 12, 20);
const FIVE: Date = date(2031, 12, 20);
const SEVEN: Date = date(2033, 12, 20);
const PILLARS: [(Date, f64); 3] = [(THREE, 0.9550), (FIVE, 0.9060), (SEVEN, 0.8510)];
const HAZARD: f64 = 0.018;
const DENSITY: [(Date, f64); 2] = [(MARKET_DATE, 0.015), (FIVE, 0.026)];
const RECOVERY: f64 = 0.40;
const CREDIT: &str = "NORTHWIND/SeniorUnSec/XR14/USD";

/// ACT/365F from the close, the clock survival is read on.
fn years(d: Date) -> f64 {
    f64::from((d - MARKET_DATE).get_days()) / 365.0
}

/// Survival on `curve` at `at`.
fn survival(curve: &Survival, at: Date) -> Result<f64> {
    Ok(curve.view::<f64>().survival_probability(at)?)
}

// --- 1. Survival at dated pillars ---------------------------------------------
// A curve solved from CDS quotes, or handed over by a risk system, is a list of
// dated survival probabilities. It returns each one exactly at its pillar.
// Between pillars it reads log-linearly, which is the same as one constant
// hazard per segment: h = -ln(S2 / S1) / (t2 - t1).
fn at_pillars() -> Result<Survival> {
    let today = MARKET_DATE;
    let marks: Vec<(Date, f64)> = PILLARS.iter().map(|(d, s)| (*d, *s)).collect();
    let pillars = Survival::Piecewise(PiecewiseSurvival::new(
        today,
        &marks,
        DayCountFraction::Act365Fixed,
    )?);
    let between = date(2030, 12, 20);
    let ((t1, s1), (t2, s2)) = (marks[0], marks[1]);
    let segment_hazard = -(s2 / s1).ln() / (years(t2) - years(t1));
    let by_hazard = s1 * (-segment_hazard * (years(between) - years(t1))).exp();
    println!(
        "survival {between}  curve {:.10}  by the segment's hazard {by_hazard:.10}",
        survival(&pillars, between)?
    );
    println!("segment hazard 3Y-5Y {:.6}%", segment_hazard * 100.0);
    for &(pillar, s) in &marks {
        assert_eq!(
            survival(&pillars, pillar)?,
            s,
            "a pillar returns its probability exactly"
        );
    }
    assert_eq!(survival(&pillars, today)?, 1.0);
    assert!((survival(&pillars, between)? - by_hazard).abs() < 1e-14);
    let reads = marks
        .iter()
        .map(|(d, _)| survival(&pillars, *d))
        .collect::<Result<Vec<_>>>()?;
    assert!(
        reads.windows(2).all(|w| w[0] > w[1]),
        "survival falls with time"
    );
    Ok(pillars)
}

// --- 2. One hazard rate ---------------------------------------------------------
// The simplest credit curve: one intensity for every date, S(t) = exp(-h t).
// The credit triangle is the desk's mental arithmetic: a CDS spread is roughly
// the hazard times the loss given default, s ~ h (1 - R), so 1.8% hazard at 40%
// recovery is about 108bp of running spread.
fn one_hazard() -> Result<()> {
    let five = FIVE;
    let hazard = Survival::FlatHazard(FlatHazard::new(
        MARKET_DATE,
        HAZARD,
        DayCountFraction::Act365Fixed,
    )?);
    println!(
        "flat hazard 1.8%: survival 5Y {:.10}  exp(-h t) {:.10}",
        survival(&hazard, five)?,
        (-HAZARD * years(five)).exp()
    );
    println!(
        "credit triangle: spread ~ h (1 - R) = {:.1}bp",
        HAZARD * (1.0 - RECOVERY) * 1e4
    );
    assert!((survival(&hazard, five)? - (-HAZARD * years(five)).exp()).abs() < 1e-15);
    Ok(())
}

// --- 3. A default density ----------------------------------------------------
// The density f(t) is the probability of default per unit time at t, seen from
// today. Stated linear between nodes, it integrates to the average of its ends
// times the span, and survival is one less that integral. It is how a
// structurer writes a view on when defaults land rather than on spreads.
fn default_density() -> Result<()> {
    let five = FIVE;
    let nodes: Vec<(Date, f64)> = DENSITY.iter().map(|(d, f)| (*d, *f)).collect();
    let density = Survival::Density(DensitySurvival::new(
        MARKET_DATE,
        &nodes,
        DayCountFraction::Act365Fixed,
    )?);
    let expected = 1.0 - f64::midpoint(DENSITY[0].1, DENSITY[1].1) * years(five);
    println!(
        "density: survival 5Y {:.10}  one less the integral {expected:.10}",
        survival(&density, five)?
    );
    assert!((survival(&density, five)? - expected).abs() < 1e-14);
    Ok(())
}

// --- 4. Default probabilities over windows -------------------------------------
// The probability of default between two dates is the survival lost over them,
// S(a) - S(b). Over consecutive windows those add up to the probability of
// default by the last date, 1 - S(end). The conditional probability, given
// survival to the start, is 1 - S(b) / S(a): what a counterparty-risk desk
// uses for the chance of default in the next year of a trade still alive.
fn windows(pillars: &Survival) -> Result<()> {
    let edges = [MARKET_DATE, THREE, FIVE, SEVEN];
    let mut lost = Vec::new();
    for pair in edges.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let p = survival(pillars, a)? - survival(pillars, b)?;
        let conditional = 1.0 - survival(pillars, b)? / survival(pillars, a)?;
        println!("  default {a} -> {b}: {p:.6}  given survival to {a}: {conditional:.6}");
        lost.push(p);
    }
    assert!(lost.iter().all(|p| *p > 0.0));
    assert!((lost.iter().sum::<f64>() - (1.0 - survival(pillars, SEVEN)?)).abs() < 1e-15);
    Ok(())
}

// --- 5. A risky zero coupon -----------------------------------------------------
// A unit the issuer pays at t, with nothing back on default, is worth the
// riskless factor times survival, P(t) S(t). With recovery R paid at t on
// default it is P(t) [S(t) + R (1 - S(t))]. Either way it is worth less than
// the riskless unit, and recovery claws part of the gap back.
fn risky_zero(pillars: &Survival) -> Result<MarketContext> {
    let five = FIVE;
    let usd = CollateralSpec::from(Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (curve, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let riskless = curve.view::<f64>().discount(five)?;
    let s = survival(pillars, five)?;
    let (no_recovery, with_recovery) = (riskless * s, riskless * (s + RECOVERY * (1.0 - s)));
    println!(
        "5Y unit: riskless {riskless:.10}  with 40% recovery {with_recovery:.10}  without {no_recovery:.10}"
    );
    assert!(no_recovery < with_recovery && with_recovery < riskless);
    Ok(market)
}

// --- 6. Filed under a credit identity ------------------------------------------
// A market files a survival curve under the full identity (entity, seniority,
// documentation clause, currency) and keeps the recovery beside it, because a
// curve solved from CDS quotes is only meaningful at the recovery those quotes
// assumed. Reading it back returns the same curve and the same recovery.
fn filed(market: MarketContext, pillars: &Survival) -> Result<()> {
    let credit: CreditCurveId = CREDIT.parse()?;
    let market =
        market.with_credit_curve(credit.clone(), Arc::new(pillars.clone()), Some(RECOVERY));
    for (role, key) in market.contents() {
        println!("  {role:<11} {key}");
    }
    let (curve, recovery) = market.credit_curve(&credit)?;
    let recovery = recovery.expect("stated when filed");
    let view = curve.view::<f64>();
    println!(
        "filed {CREDIT}: survival 5Y {:.4}, recovery {:.0}%",
        view.survival_probability(FIVE)?,
        recovery * 100.0
    );
    assert_eq!(recovery, RECOVERY);
    for (d, s) in PILLARS {
        assert_eq!(view.survival_probability(d)?, s);
    }
    Ok(())
}

fn main() -> Result<()> {
    let pillars = at_pillars()?;
    one_hazard()?;
    default_density()?;
    windows(&pillars)?;
    let market = risky_zero(&pillars)?;
    filed(market, &pillars)
}
