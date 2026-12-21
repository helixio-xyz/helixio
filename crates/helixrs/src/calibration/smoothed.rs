//! Smoothed least-squares calibration.

use super::bootstrap::{curve_from, solve_ladder};
use super::pricing::Form;
use super::sensitivity::quote_block;
use super::{CalibrationError, CalibrationInstrument, Tolerance};
use crate::core::linear::{FIT_ITERATION_CAP, FitFailure, levenberg_marquardt};
use crate::core::solve::SolveTolerance;
use crate::curves::discount::{PiecewiseDiscount, year_fraction};
use crate::curves::family::Curve;
use crate::curves::interp::Interpolation;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use jiff::civil::Date;

/// A discount curve fitted globally, trading repricing error for smoothness
/// of the pillar log discount factors — and saying so: it carries no
/// provenance, because it reprices no calibration instrument exactly.
#[derive(Clone, Debug)]
pub struct SmoothedCalibration {
    /// The fitted curve, under the scheme the fit was asked for.
    pub curve: PiecewiseDiscount,
    /// Each calibration instrument's repriced quote less its declared quote, in the quote's own
    /// units, in calibration instrument order.
    pub residuals: Vec<f64>,
    /// The sum of squared second divided differences of the log discount
    /// factor at the interior pillars — what the fit was asked to keep small.
    /// Under log-linear interpolation this is exactly the sum of squared
    /// jumps in the segment forward rate.
    pub roughness: f64,
    /// Levenberg–Marquardt iterations that proposed an accepted step.
    pub iterations: usize,
    /// The smoothness the curve was fitted at.
    pub smoothness: f64,
}

/// Fits a discount curve to a ladder **globally** under `scheme`, minimising
/// the calibration instrument quote residuals together with `smoothness` times the squared
/// second divided difference of the log discount factor at each interior
/// pillar.
///
/// The sequential solve reprices every calibration instrument exactly and lets the pillar
/// ordinates carry whatever the quotes imply, noise included — under
/// log-linear interpolation that noise is a jump in the piecewise-flat
/// forward at every pillar, and the penalty is exactly that jump; under a
/// spline the curve is already smooth *between* pillars and the penalty
/// keeps the pillars themselves from zig-zagging. This fit trades a little
/// repricing for less roughness, and reports both. Each calibration instrument contributes
/// its repriced quote less its declared quote — a par rate, a spread, a price
/// per unit — so the residuals are in quote units and `smoothness` compares a
/// squared rate jump against a squared quote error; a priced calibration instrument's units are
/// its price's.
///
/// Seeded from the sequential solve, which is the `smoothness = 0` answer,
/// and solved by Levenberg–Marquardt from the core; the calibration instrument block of the
/// Jacobian is the same quote block the provenance Jacobian
/// uses, and the penalty rows are linear in the log discount factors. The
/// `discount` argument selects the form as [`calibrate_on`](crate::calibration::calibrate_on) and
/// [`calibrate_with_on`](crate::calibration::calibrate_with_on) do.
///
/// Any scheme that reports adjoints is accepted, because the calibration instrument block is
/// the seeded forward-mode Jacobian under that scheme; a scheme declaring an
/// [adjoint refusal](Interpolation::adjoint_refusal) is refused with its own
/// reason, since a fit through a frozen Jacobian would converge on nothing.
///
/// # Errors
/// [`CalibrationError::SmoothingScheme`] for a scheme that refuses adjoints;
/// [`CalibrationError::Malformed`] for a negative or non-finite smoothness;
/// the sequential solve's errors from the seed;
/// [`CalibrationError::FitNotConverged`] or
/// [`CalibrationError::SingularJacobian`] from the fit.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) fn calibrate_smoothed(
    reference: Date,
    discount: Option<&Curve>,
    calibration_instruments: &[CalibrationInstrument],
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    scheme: Interpolation,
    smoothness: f64,
) -> Result<SmoothedCalibration, CalibrationError> {
    // A quote settles on its spot date whether it came off a market or a bare
    // store, so a solve converts as the market that priced its calibration instruments does.
    let dated = fx.clone().dated(reference);
    let fx = &dated;
    if let Some(reason) = scheme.adjoint_refusal() {
        return Err(CalibrationError::SmoothingScheme { scheme, reason });
    }
    if !smoothness.is_finite() || smoothness < 0.0 {
        return Err(CalibrationError::Malformed(
            "smoothness is a finite, non-negative weight",
        ));
    }
    let form = discount.map_or(Form::SelfDiscounting, |d| Form::ProjectionOver(d.into()));
    let seed = solve_ladder(
        reference,
        calibration_instruments,
        fixings,
        fx,
        tolerance,
        form,
        scheme,
    )?;
    let dates: Vec<Date> = calibration_instruments.iter().map(|r| r.pillar).collect();
    let taus: Vec<f64> = dates
        .iter()
        .map(|d| year_fraction(reference, *d))
        .collect::<Result<_, _>>()?;
    let quotes: Vec<f64> = calibration_instruments.iter().map(|r| r.quote).collect();
    let start = seed.curve.parameters().to_vec();
    let n = start.len();
    let root = smoothness.sqrt();
    // Segment k runs from pillar k−1 (the reference for k = 0) to pillar k;
    // its chord slope −Δz/Δτ is the segment forward under log-linear
    // interpolation, and the pillar-to-pillar secant of the log discount
    // factor under any other. A jump at interior pillar j is f_j − f_{j−1}:
    // the second divided difference of z, whichever scheme draws the curve
    // between the pillars.
    let widths: Vec<f64> = (0..n)
        .map(|k| {
            if k == 0 {
                taus[0]
            } else {
                taus[k] - taus[k - 1]
            }
        })
        .collect();
    let forwards = |z: &[f64]| -> Vec<f64> {
        (0..n)
            .map(|k| {
                let dz = if k == 0 { z[0] } else { z[k] - z[k - 1] };
                -dz / widths[k]
            })
            .collect()
    };
    let jumps = |z: &[f64]| -> Vec<f64> {
        let f = forwards(z);
        (1..n).map(|j| f[j] - f[j - 1]).collect()
    };
    let mut failure: Option<CalibrationError> = None;
    let evaluate = |z: &[f64]| -> (Vec<f64>, Vec<Vec<f64>>) {
        let m = n + n.saturating_sub(1);
        let (read_back, dq) = match quote_block(
            reference,
            &dates,
            z,
            calibration_instruments,
            fixings,
            fx,
            form,
            scheme,
        ) {
            Ok((read_back, dq, _)) => (read_back, dq),
            Err(e) => {
                failure = Some(e);
                return (vec![f64::NAN; m], vec![vec![0.0; n]; m]);
            }
        };
        let mut residuals: Vec<f64> = read_back
            .iter()
            .zip(&quotes)
            .map(|(q, quote)| q - quote)
            .collect();
        let mut jacobian = dq;
        // ∂f_k/∂z_k = −1/Δτ_k, ∂f_k/∂z_{k−1} = +1/Δτ_k; a jump row is the
        // difference of two forward rows, scaled by √smoothness.
        for (j, jump) in jumps(z).into_iter().enumerate() {
            let j = j + 1;
            residuals.push(root * jump);
            let mut row = vec![0.0; n];
            row[j] -= root / widths[j];
            row[j - 1] += root / widths[j];
            row[j - 1] += root / widths[j - 1];
            if j >= 2 {
                row[j - 2] -= root / widths[j - 1];
            }
            jacobian.push(row);
        }
        (residuals, jacobian)
    };
    let fitted = levenberg_marquardt(
        &start,
        evaluate,
        SolveTolerance {
            residual: tolerance.residual,
            step: tolerance.step,
        },
        FIT_ITERATION_CAP,
    );
    if let Some(e) = failure {
        return Err(e);
    }
    let fitted = fitted.map_err(|e| match e {
        FitFailure::Unconverged {
            residual,
            iterations,
        } => CalibrationError::FitNotConverged {
            residual,
            iterations,
        },
        FitFailure::Singular => CalibrationError::SingularJacobian,
    })?;
    let (read_back, _, _) = quote_block(
        reference,
        &dates,
        &fitted.params,
        calibration_instruments,
        fixings,
        fx,
        form,
        scheme,
    )?;
    let residuals: Vec<f64> = read_back
        .iter()
        .zip(&quotes)
        .map(|(q, quote)| q - quote)
        .collect();
    let roughness = jumps(&fitted.params).iter().map(|j| j * j).sum();
    let curve = curve_from(reference, &dates, &fitted.params, scheme)?;
    let Curve::Piecewise(curve) = curve else {
        unreachable!("built as a piecewise curve")
    };
    Ok(SmoothedCalibration {
        curve,
        residuals,
        roughness,
        iterations: fitted.iterations,
        smoothness,
    })
}

/// Fits a smoothed curve to `calibration_instruments` on `market`: the roughness penalty
/// weighted by `smoothness` against the calibration instruments' repricing error, discounted
/// on `discount` where one is given and self-discounting otherwise.
///
/// The market supplies the reference date, the fixings and the FX rates;
/// `options` the scheme and the tolerance.
///
/// # Errors
/// [`CalibrationError`] if the ladder is malformed, the fit does not
/// converge, or a valuation fails.
pub fn calibrate_smoothed_on(
    market: &crate::market::store::MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    discount: Option<&Curve>,
    smoothness: f64,
    options: &super::solver::CalibrationOptions,
) -> Result<SmoothedCalibration, CalibrationError> {
    calibrate_smoothed(
        market.reference_date(),
        discount,
        calibration_instruments,
        market.fixings(),
        market.fx(),
        options.tolerance,
        options.scheme,
        smoothness,
    )
}
