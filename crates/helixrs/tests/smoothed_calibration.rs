//! A smoothed global fit trades repricing error for
//! forward smoothness, and reports both.
//!
//! The fixture is the EUR ESTR OIS ladder — 1Y, 2Y, 5Y, 10Y at the
//! fixture quotes, valuation 2026-01-02 — solved sequentially for the seed and
//! then fitted across a sweep of smoothness values.

use crate::common::valuation;
use helixrs::curves::discount::year_fraction;
use helixrs::statics::templates::registry;
use helixrs::{
    AnyTemplate, CalibrationError, CalibrationInstrument, Interpolation, Period, PeriodUnit,
    Tolerance, calibrate_on, calibrate_smoothed_on, spot_effective_date, swap_builder_on_index,
};
use jiff::civil::Date;

const NOTIONAL: f64 = 10_000_000.0;
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const TENORS: [i32; 4] = [1, 2, 5, 10];

fn ladder() -> Vec<CalibrationInstrument> {
    let Some(AnyTemplate::Ois(t)) = registry::lookup("EUR-ESTR-OIS") else {
        panic!("a registered OIS template")
    };
    let (spot_lag, calendar, bdc) = (t.spot_lag, t.calendar, t.business_day_convention);
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    TENORS
        .iter()
        .zip(ESTR.iter())
        .map(|(years, quote)| {
            let termination =
                calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
            let swap = swap_builder_on_index(spot, termination, "EUR-ESTR")
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            let pillar = swap.final_payment_date().expect("a dated swap");
            CalibrationInstrument::par(pillar, swap, *quote)
        })
        .collect()
}
fn smoothed(
    calibration_instruments: &[CalibrationInstrument],
    smoothness: f64,
) -> Result<helixrs::SmoothedCalibration, CalibrationError> {
    smoothed_under(
        calibration_instruments,
        Interpolation::LogLinear,
        smoothness,
    )
}
fn smoothed_under(
    calibration_instruments: &[CalibrationInstrument],
    scheme: Interpolation,
    smoothness: f64,
) -> Result<helixrs::SmoothedCalibration, CalibrationError> {
    calibrate_smoothed_on(
        &helixrs::MarketContext::new(valuation()),
        calibration_instruments,
        None,
        smoothness,
        &helixrs::CalibrationOptions {
            scheme,
            ..Default::default()
        },
    )
}
/// The sum of squared second divided differences of the log discount factor
/// at the interior pillars — the segment-forward jumps under log-linear — read
/// off any curve's parameters the same way the fit defines it.
fn roughness_of(params: &[f64], pillars: &[Date]) -> f64 {
    let tau = |date: Date| year_fraction(valuation(), date).expect("after the reference");
    let mut forwards = Vec::with_capacity(params.len());
    let mut prev_z = 0.0;
    let mut prev_t = 0.0;
    for (z, date) in params.iter().zip(pillars) {
        let t = tau(*date);
        forwards.push(-(z - prev_z) / (t - prev_t));
        prev_z = *z;
        prev_t = t;
    }
    forwards.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum()
}

#[test]
fn zero_smoothness_is_the_exact_solve() {
    let calibration_instruments = ladder();
    let exact = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let fit = smoothed(&calibration_instruments, 0.0).expect("fits");
    assert_eq!(fit.curve.pillar_dates(), exact.curve.pillar_dates());
    for (a, b) in fit.curve.parameters().iter().zip(exact.curve.parameters()) {
        assert!(
            (a - b).abs() <= Tolerance::default().step.max(1e-12),
            "{a} vs {b}"
        );
    }
    for r in &fit.residuals {
        assert!(
            r.abs() <= Tolerance::default().residual.sqrt(),
            "residual {r}"
        );
    }
    assert_eq!(fit.smoothness, 0.0);
    let expected = roughness_of(exact.curve.parameters(), exact.curve.pillar_dates());
    assert!((fit.roughness - expected).abs() < 1e-12 * expected.max(1.0));
}

#[test]
fn smoothing_is_a_monotone_trade() {
    let calibration_instruments = ladder();
    let exact = smoothed(&calibration_instruments, 0.0).expect("fits");
    let mut last_roughness = exact.roughness;
    let mut last_norm = 0.0_f64;
    for smoothness in [1e-3, 1e-1, 10.0, 1e3, 1e5] {
        let fit = smoothed(&calibration_instruments, smoothness).expect("fits");
        let norm: f64 = fit.residuals.iter().map(|r| r * r).sum::<f64>().sqrt();
        assert!(
            fit.roughness <= last_roughness * (1.0 + 1e-9),
            "smoothness {smoothness}: roughness {} rose above {last_roughness}",
            fit.roughness
        );
        assert!(
            norm + 1e-15 >= last_norm,
            "smoothness {smoothness}: residual norm {norm} fell below {last_norm}"
        );
        last_roughness = fit.roughness;
        last_norm = norm;
    }
    assert!(
        last_roughness < exact.roughness,
        "the largest smoothness flattens the forward: {last_roughness} vs {}",
        exact.roughness
    );
    assert!(last_norm > 0.0, "a smoothed curve does not reprice exactly");
}

/// The penalty is on the pillar ordinates, so any scheme that reports
/// adjoints fits: at zero smoothness it is that scheme's exact solve, and
/// smoothing lowers the roughness under it. The limiters report adjoints —
/// their shape is solved in the mode — so they fit too. A negative
/// smoothness is malformed.
#[test]
fn a_scheme_with_adjoints_fits_and_so_does_a_limiter() {
    let calibration_instruments = ladder();
    let pillars: Vec<Date> = calibration_instruments.iter().map(|r| r.pillar).collect();
    for scheme in [
        Interpolation::BackwardFlat,
        Interpolation::LinearZero,
        Interpolation::NaturalCubic,
        Interpolation::NotAKnotCubic,
        Interpolation::MonotoneConvex,
        Interpolation::MonotoneCubic,
        Interpolation::Akima,
        Interpolation::Kruger,
    ] {
        let exact = smoothed_under(&calibration_instruments, scheme, 0.0).expect("fits");
        assert_eq!(exact.curve.interpolation(), scheme);
        assert!(
            exact.residuals.iter().all(|r| r.abs() < 1e-6),
            "{scheme}: {:?}",
            exact.residuals
        );
        let smooth = smoothed_under(&calibration_instruments, scheme, 1e3).expect("fits");
        assert_eq!(smooth.curve.interpolation(), scheme);
        assert!(
            smooth.roughness < exact.roughness,
            "{scheme}: smoothing did not lower the roughness ({} vs {})",
            smooth.roughness,
            exact.roughness
        );
        assert!(
            (smooth.roughness - roughness_of(smooth.curve.parameters(), &pillars)).abs() < 1e-12,
            "{scheme}: the reported roughness is the parameters' own"
        );
    }
    let err = smoothed(&calibration_instruments, -1.0).expect_err("refuses");
    assert!(matches!(err, CalibrationError::Malformed(_)), "{err}");
}
