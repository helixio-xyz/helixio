//! A survival curve calibrates from a ladder of CDS calibration instruments.
//!
//! The fixture is the ISDA model's: trade date 2026-05-21, a flat 3% discount,
//! 40% recovery, standard CDS2015 contracts. A known rising `IsdaSurvival` is
//! the answer; its own fair spreads and fair upfront are the quotes; the ladder
//! must find it back.
//!
//! # Oracle
//!
//! The calibration tests are round trips. The figures
//! `a_weekend_maturity_meets_the_recorded_figures` holds are Helixio's own
//! values, pinned to detect regressions.

use crate::common::credit::{cid, discount, trade_date};
use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};
use helixrs::curves::survival::IsdaSurvival;
use helixrs::statics::templates::credit::cds_standard;
use jiff::civil::Date;

use helixrs::{
    AnyInstrument, CalibrationError, CalibrationInstrument, CollateralSpec, CreditDefaultSwap,
    Curve, DayCountFraction, Direction, MarketContext, PiecewiseDiscount, Priceable,
    PricingRiskFactors, Schedule, Survival, Tolerance, VanillaSwap, calibrate_survival_on,
};

const NOTIONAL: f64 = 10_000_000.0;
const ENTITY: &str = "ACME";
const RECOVERY: f64 = 0.40;
const HAZARDS: [f64; 8] = [0.008, 0.010, 0.013, 0.017, 0.022, 0.028, 0.030, 0.030];

fn standard(tenor: u32, coupon: f64) -> CreditDefaultSwap {
    CreditDefaultSwap::standard(
        &cds_standard(),
        trade_date(),
        ENTITY,
        usd(),
        tenor,
        NOTIONAL,
    )
    .with_coupon(coupon)
    .build()
    .expect("a standard contract")
}
/// The answer: one segment per standard maturity, 1Y to 8Y.
fn known() -> IsdaSurvival {
    let segments: Vec<(Date, f64)> = (1..=8)
        .map(|t| (standard(t, 0.01).maturity(), HAZARDS[t as usize - 1]))
        .collect();
    IsdaSurvival::new(trade_date(), &segments, DayCountFraction::Act365Fixed).expect("curve")
}
fn market(survival: Survival) -> MarketContext {
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(cid(ENTITY), Arc::new(survival), Some(RECOVERY))
}
fn priced<T>(product: &CreditDefaultSwap, market: &MarketContext, read: T) -> f64
where
    T: Fn(&CreditDefaultSwap, &helixrs::PricingView<'_, f64>) -> f64,
{
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    read(product, &resolved)
}
fn npv(product: &CreditDefaultSwap, market: &MarketContext) -> f64 {
    priced(product, market, |p, v| p.npv(v).expect("prices"))
}
fn par(product: &CreditDefaultSwap, market: &MarketContext) -> f64 {
    priced(product, market, |p, v| p.par_rate(v).expect("prices"))
}
/// The spread-quoted ladder: each contract rebuilt at its own fair spread.
fn spread_ladder() -> Vec<CalibrationInstrument> {
    let m = market(Survival::Isda(known()));
    (1..=8)
        .map(|t| {
            let fair = par(&standard(t, 0.01), &m);
            let cds = standard(t, fair);
            CalibrationInstrument::par(cds.maturity(), AnyInstrument::Cds(cds), fair)
        })
        .collect()
}
fn solve(
    calibration_instruments: &[CalibrationInstrument],
    recovery: Option<f64>,
) -> Result<helixrs::CalibratedSurvival, CalibrationError> {
    calibrate_survival_on(
        &helixrs::MarketContext::new(trade_date()),
        calibration_instruments,
        &discount(),
        recovery,
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )
}

#[test]
fn the_ladder_recovers_the_curve_its_quotes_came_from() {
    let calibration_instruments = spread_ladder();
    let out = solve(&calibration_instruments, Some(RECOVERY)).expect("solves");
    assert_eq!(out.solves.len(), 8);
    for (i, (solved, expected)) in out.curve.parameters().iter().zip(HAZARDS).enumerate() {
        assert!(
            (solved - expected).abs() < 1e-9,
            "pillar {i}: solved hazard {solved} vs known {expected}"
        );
        // The ladder's contracts carry `NOTIONAL`, whose f64 money has a last
        // representable digit around 1e-9: the solve runs to that floor — the
        // default residual tolerance asks for less than the arithmetic can
        // express — and the honest bound is the floor with headroom.
        assert!(out.solves[i].residual.abs() <= 1e-8);
    }
    // And the returned curve reprices every calibration instrument, read back through a market.
    let m = market(Survival::Isda(out.curve));
    for calibration_instrument in &calibration_instruments {
        let AnyInstrument::Cds(cds) = &*calibration_instrument.instrument else {
            panic!("a CDS calibration instrument")
        };
        let value = npv(cds, &m);
        assert!(
            value.abs() < 1e-6,
            "calibration instrument {} reprices to {value}",
            calibration_instrument.pillar
        );
    }
}

/// The sweeps stop when the hazards stop moving, not when Newton stops
/// stepping: at this notional a calibration instrument's residual floor sits above the
/// default tolerance, so every re-solve takes a microscopic step, and
/// counting those as movement ran all fifty sweeps on a settled curve.
#[test]
fn the_sweeps_stop_when_the_hazards_do() {
    let out = solve(&spread_ladder(), Some(RECOVERY)).expect("solves");
    let iterations: usize = out.solves.iter().map(|s| s.iterations).sum();
    assert!(
        iterations <= 8 * 12,
        "{iterations} Newton steps over 8 pillars: {:?}",
        out.solves
    );
}

/// A ladder that has not settled when the sweeps run out is refused, as a
/// rate ladder is, rather than returned as solved.
#[test]
fn a_ladder_still_moving_when_the_sweeps_run_out_is_refused() {
    let calibration_instruments = weekend_ladder();
    let tight = Tolerance {
        max_sweeps: 0,
        ..Tolerance::default()
    };
    let refused = calibrate_survival_on(
        &helixrs::MarketContext::new(october()),
        &calibration_instruments,
        &flat_discount(october()),
        Some(RECOVERY),
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions {
            tolerance: tight,
            ..Default::default()
        },
    );
    assert!(
        matches!(refused, Err(CalibrationError::SweepsExhausted { .. })),
        "{refused:?}"
    );
}

/// Only re-sweeps count against the budget, as on a rate ladder: a ladder no
/// later pillar can move settles on its first re-sweep and needs none.
#[test]
fn a_settled_ladder_needs_no_sweep_budget() {
    let calibration_instruments = spread_ladder()[..1].to_vec();
    let no_sweeps = Tolerance {
        max_sweeps: 0,
        ..Tolerance::default()
    };
    let out = calibrate_survival_on(
        &helixrs::MarketContext::new(trade_date()),
        &calibration_instruments,
        &discount(),
        Some(RECOVERY),
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions {
            tolerance: no_sweeps,
            ..Default::default()
        },
    )
    .expect("one pillar settles on its first re-sweep");
    assert_eq!(out.solves.len(), 1);
}

#[test]
fn an_upfront_quoted_calibration_instrument_solves_the_same_curve() {
    let mut calibration_instruments = spread_ladder();
    // The 5Y contract at the standard 100bp coupon: its fair upfront on the
    // known curve is the one at which the contract carrying it is worth
    // nothing. The upfront is paid at cash settlement and discounted from
    // there, so it is the buyer's value over the settlement discount factor —
    // which the value's own slope in the upfront gives without naming either.
    let m = market(Survival::Isda(known()));
    let contract = standard(5, 0.01);
    let bare = npv(&contract, &m);
    let per_unit = bare - npv(&contract.clone().with_upfront(1.0), &m);
    let upfront = bare / per_unit;
    assert!(
        upfront.abs() > 1e-4,
        "the fixture's upfront is not trivial: {upfront}"
    );
    assert!(
        (upfront - bare / NOTIONAL).abs() > 1e-8,
        "the settlement discount is not visible in the fixture: {upfront}"
    );
    // The constructor strips the upfront the contract carries and prices the
    // rest for its cash settlement.
    let carrying = contract.clone().with_upfront(upfront);
    assert!(
        npv(&carrying, &m).abs() < 1e-6,
        "the quote is not the fair upfront"
    );
    calibration_instruments[4] = CalibrationInstrument::upfront(
        contract.maturity(),
        AnyInstrument::Cds(carrying.clone()),
        upfront,
    );
    let out = solve(&calibration_instruments, Some(RECOVERY)).expect("solves");
    for (i, (solved, expected)) in out.curve.parameters().iter().zip(HAZARDS).enumerate() {
        assert!(
            (solved - expected).abs() < 1e-9,
            "pillar {i}: solved hazard {solved} vs known {expected}"
        );
    }
    // What the quote means: the contract as traded, upfront included, is worth
    // nothing on the curve its quote solved.
    let solved = market(Survival::Isda(out.curve.clone()));
    let value = npv(&carrying, &solved);
    assert!(
        value.abs() < 1e-6,
        "the quoted contract is worth {value} on its own curve"
    );
}

#[test]
fn a_quote_no_non_negative_hazard_reprices_fails_naming_its_pillar() {
    let mut calibration_instruments = spread_ladder();
    // A 2Y spread far below the 1Y one: the second segment would have to
    // un-default the name to reprice it.
    let cds = standard(2, 0.0001);
    calibration_instruments[1] =
        CalibrationInstrument::par(cds.maturity(), AnyInstrument::Cds(cds), 0.0001);
    let err = solve(&calibration_instruments, Some(RECOVERY)).expect_err("refuses");
    match err {
        CalibrationError::NegativeHazard { pillar, hazard, .. } => {
            assert_eq!(pillar, 1);
            assert!(hazard < 0.0);
        }
        other => panic!("expected NegativeHazard, got {other}"),
    }
    assert!(err.to_string().contains("negative hazard"), "{err}");
}

#[test]
fn a_contract_needing_the_market_recovery_fails_without_one() {
    let calibration_instruments = spread_ladder();
    let err = solve(&calibration_instruments, None).expect_err("refuses");
    assert!(
        matches!(err, CalibrationError::Malformed(_)),
        "expected the ladder to refuse by name, got {err}"
    );
    assert!(err.to_string().to_lowercase().contains("recovery"), "{err}");
}

#[test]
fn a_contract_fixing_its_recovery_needs_none_from_the_ladder() {
    let m = market(Survival::Isda(known()));
    let calibration_instruments: Vec<CalibrationInstrument> = (1..=8)
        .map(|t| {
            let fair = par(&standard(t, 0.01), &m);
            let cds = standard(t, fair).with_fixed_recovery(RECOVERY);
            CalibrationInstrument::par(cds.maturity(), AnyInstrument::Cds(cds), fair)
        })
        .collect();
    let out = solve(&calibration_instruments, None).expect("solves on the contracts' own recovery");
    for (solved, expected) in out.curve.parameters().iter().zip(HAZARDS) {
        assert!((solved - expected).abs() < 1e-9);
    }
}

#[test]
fn pillars_must_increase() {
    let mut calibration_instruments = spread_ladder();
    calibration_instruments.swap(0, 1);
    let err = solve(&calibration_instruments, Some(RECOVERY)).expect_err("refuses");
    assert!(matches!(err, CalibrationError::Malformed(_)), "{err}");
}

#[test]
fn a_calibration_instrument_that_reads_no_credit_is_insensitive() {
    // A swap whose float leg has zero gearing pays a fixed spread against a
    // fixed rate: its value depends on the discount curve only, and the
    // survival curve under solve cannot move it. It starts after the trade
    // date so its one period projects rather than asking for a fixing.
    let sched = Schedule {
        dates: vec![d(2026, 5, 26), d(2027, 6, 20)],
    };
    let terms = |direction| LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    };
    let swap = VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), 0.02),
        ibor_leg(&sched, &terms(Direction::Pay), "USD-SOFR", 0.0, 0.03),
        usd(),
        "USD-SOFR",
        CollateralSpec::Currency(usd()),
    );
    let calibration_instruments = [CalibrationInstrument::par(
        d(2027, 6, 20),
        AnyInstrument::Vanilla(swap),
        0.03,
    )];
    let err = solve(&calibration_instruments, Some(RECOVERY)).expect_err("refuses");
    assert!(
        matches!(err, CalibrationError::Insensitive { pillar: 0, .. }),
        "expected Insensitive, got {err}"
    );
}

// --- default density -------------------------------------------------------------

/// A ladder calibrated in default density reprices every
/// calibration instrument, the reference node shares the first pillar's density, and the
/// curve's rows attribute to its densities.
#[test]
fn a_density_ladder_reprices_and_risks_by_node() {
    use helixrs::{Book, MarketInputId, Trade, calibrate_survival_density_on};
    let calibration_instruments = spread_ladder();
    let solved = calibrate_survival_density_on(
        &helixrs::MarketContext::new(trade_date()),
        &calibration_instruments,
        &discount(),
        Some(RECOVERY),
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("a density curve");
    let densities = solved.curve.parameters().to_vec();
    assert_eq!(
        densities.len(),
        calibration_instruments.len(),
        "one density per calibration instrument"
    );
    {
        use helixrs::SurvivalProbability;
        let view = solved.curve.view::<f64>();
        assert_eq!(
            view.default_density(trade_date()).expect("f"),
            densities[0],
            "the first segment is flat"
        );
    }
    assert_eq!(
        solved.curve.parameter_dates(),
        calibration_instruments
            .iter()
            .map(|r| r.pillar)
            .collect::<Vec<_>>()
    );
    assert!(densities.iter().all(|f| *f > 0.0));
    let m = market(Survival::Density(solved.curve.clone()));
    for calibration_instrument in &calibration_instruments {
        let AnyInstrument::Cds(cds) = &*calibration_instrument.instrument else {
            panic!("a CDS calibration instrument")
        };
        let value = npv(cds, &m);
        assert!(value.abs() < 1e-6 * NOTIONAL, "{value}");
    }
    let (_, risk) = Book::new()
        .with(Trade::new(
            "C",
            calibration_instruments[4].instrument.as_ref().clone(),
            1.0,
        ))
        .risk_on(&m)
        .expect("values and risks");
    let credit_rows = risk
        .entries()
        .iter()
        .filter(|e| {
            matches!(e.id, MarketInputId::CurveNode { .. }) && e.id.to_string().contains(ENTITY)
        })
        .count();
    assert!(credit_rows >= 2, "{credit_rows} credit rows");
}

/// A density curve on hand-picked nodes is exact: survival is one less the
/// trapezoid of the density, and the hazard is the density over survival.
#[test]
fn a_density_curve_is_exact_on_its_nodes() {
    use helixrs::{DensitySurvival, SurvivalProbability};
    let nodes = [
        (trade_date(), 0.01),
        (d(2027, 5, 21), 0.02),
        (d(2029, 5, 21), 0.02),
    ];
    let curve =
        DensitySurvival::new(trade_date(), &nodes, DayCountFraction::Act365Fixed).expect("a curve");
    let view = curve.view::<f64>();
    let t1 = DayCountFraction::Act365Fixed.year_fraction(trade_date(), d(2027, 5, 21));
    let s1 = 1.0 - 0.015 * t1;
    assert!((view.survival_probability(d(2027, 5, 21)).expect("S") - s1).abs() < 1e-15);
    assert!((view.hazard_rate(d(2027, 5, 21)).expect("h") - 0.02 / s1).abs() < 1e-15);
    assert!(
        DensitySurvival::new(
            trade_date(),
            &[(trade_date(), 1.0), (d(2028, 5, 21), 1.0)],
            DayCountFraction::Act365Fixed
        )
        .is_err(),
        "densities that exhaust survival are refused"
    );
}

// --- a weekend maturity ------------------------------------------------------

/// Trade date 1 October 2026: the 5Y and 10Y standard maturities, 20 December
/// 2031 and 2036, are Saturdays, paid the Monday after.
fn october() -> Date {
    d(2026, 10, 1)
}
fn october_standard(tenor: u32, coupon: f64) -> CreditDefaultSwap {
    CreditDefaultSwap::standard(&cds_standard(), october(), ENTITY, usd(), tenor, 1.0)
        .with_coupon(coupon)
        .build()
        .expect("a standard contract")
}
/// A flat 4% continuously compounded discount on Act/365F.
fn flat_discount(from: Date) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2040, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(from, date);
            (date, (-0.04 * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(from, &pillars).expect("curve"))
}
fn october_market(survival: IsdaSurvival) -> MarketContext {
    MarketContext::new(october())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(flat_discount(october())),
        )
        .with_credit_curve(
            cid(ENTITY),
            Arc::new(Survival::Isda(survival)),
            Some(RECOVERY),
        )
}

/// The final coupon observes survival the day before its payment, as the
/// ISDA model does, so a contract paid the Monday
/// after a Saturday maturity reads one day of hazard past it.
#[test]
fn a_weekend_maturity_reads_the_day_before_its_payment() {
    let cds = october_standard(5, 0.01);
    assert_eq!(cds.maturity(), d(2031, 12, 20));
    let curve = |after: f64| {
        IsdaSurvival::new(
            october(),
            &[(cds.maturity(), 0.02), (d(2036, 12, 20), after)],
            DayCountFraction::Act365Fixed,
        )
        .expect("curve")
    };
    let calm = npv(&cds, &october_market(curve(0.02)));
    let stressed = npv(&cds, &october_market(curve(0.50)));
    assert!(
        calm != stressed && (calm - stressed).abs() < 1e-6,
        "{calm} vs {stressed}"
    );
}

/// The recorded figures on the same flat curves (2% hazard, 4%
/// discount, unit notional, 100bp, CDS2015 from 1 October 2026), a Friday and
/// a Saturday maturity alike, to round-off.
#[test]
fn a_weekend_maturity_meets_the_recorded_figures() {
    let flat = IsdaSurvival::new(
        october(),
        &[(d(2040, 12, 20), 0.02)],
        DayCountFraction::Act365Fixed,
    )
    .expect("curve");
    let m = october_market(flat);
    let friday = npv(&october_standard(4, 0.01), &m);
    assert!(
        (friday - 0.007_133_957_086_705_011).abs() < 1e-14,
        "{friday}"
    );
    let saturday = npv(&october_standard(5, 0.01), &m);
    assert!(
        (saturday - 0.008_575_251_705_956_962).abs() < 1e-14,
        "{saturday}"
    );
}

/// 3/5/7/10Y par contracts, two maturing on a Saturday whose last coupon reads
/// a day into the next segment: the bootstrap sweeps until each reprices to its
/// quote once pinned.
/// Contracts whose last payment rolls past a weekend maturity read a day into
/// the next segment, so this ladder moves on its first re-sweep.
fn weekend_ladder() -> Vec<CalibrationInstrument> {
    [(3, 0.008), (5, 0.0105), (7, 0.0122), (10, 0.0135)]
        .into_iter()
        .map(|(tenor, spread)| {
            let cds = october_standard(tenor, spread);
            CalibrationInstrument::par(cds.maturity(), AnyInstrument::Cds(cds), spread)
        })
        .collect()
}

#[test]
fn a_ladder_with_weekend_maturities_reprices_every_calibration_instrument() {
    let calibration_instruments = weekend_ladder();
    let out = calibrate_survival_on(
        &helixrs::MarketContext::new(october()),
        &calibration_instruments,
        &flat_discount(october()),
        Some(RECOVERY),
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let m = october_market(out.curve);
    for calibration_instrument in &calibration_instruments {
        let AnyInstrument::Cds(cds) = &*calibration_instrument.instrument else {
            panic!("a CDS calibration instrument")
        };
        let value = npv(cds, &m);
        assert!(
            value.abs() < 1e-14,
            "calibration instrument {} reprices to {value}",
            calibration_instrument.pillar
        );
    }
}
