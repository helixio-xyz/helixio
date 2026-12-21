//! Inflation index calibration.

use super::pricing::{Stores, view_over};
use super::provenance::ladder_provenance;
use super::sensitivity::{check_quotes, inflation_quote_block, inflation_upstream_block};
use super::solver::{SolvedPillar, newton_on_pillar, sweeps_exhausted};
use super::{
    CalibrationError, CalibrationInstrument, PillarSolve, Provenance, Tolerance, Upstream,
};
use crate::curves::discount::Seedable;
use crate::curves::family::Family;
use crate::curves::inflation::{Inflation, LevelInterpolation, PiecewiseInflation};
use crate::curves::interp::Interpolation;
use crate::market::context::{ResolvedCurve, ResolvedInflation};
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::qad::FirstOrderForward;
use crate::statics::daycounts::DayCountFraction;
use jiff::civil::Date;

/// The index level a pillar starts its Newton solve from, before the previous
/// pillar's answer is available to re-seed it. Arbitrary but strictly positive,
/// which is all a level has to be for the curve to build.
const SEED_LEVEL: f64 = 100.0;

/// A calibrated inflation curve, and what each pillar's solve cost.
///
/// The twin of [`Calibrated`](super::Calibrated) on the index side: the curve, the
/// per-pillar solve reports, and the ladder's provenance on the index-level axis.
#[derive(Clone, Debug)]
pub struct CalibratedInflation {
    /// The solved curve: one index-level node per calibration instrument, in solve order.
    pub curve: PiecewiseInflation,
    /// One entry per pillar, in solve order.
    pub solves: Vec<PillarSolve>,
    /// The ladder: the calibration instruments and `∂level/∂q`, index level per unit quote —
    /// what a par-basis reading on the inflation axis flips through. Always a
    /// ladder: both level interpolations record exact adjoints.
    pub provenance: Provenance,
}

/// Calibrates an inflation curve to a ladder of index-quoted instruments,
/// discounted on a curve already known.
///
/// **The pillar date is the observation date, and it is the caller's.** A
/// zero-coupon inflation swap maturing in five years reads the index at its
/// *lagged* observation, three months earlier; noding the curve at the maturity
/// would put every calibration instrument's own pillar beyond the level it actually reads, and the
/// solve would be neither triangular nor, under a flat scheme, convergent.
/// [`lagged_observation`](crate::curves::inflation::lagged_observation) is what
/// a caller computes the pillar with.
///
/// Each pillar is solved by the same damped Newton step a rate ladder uses —
/// `newton_on_pillar` is one body — seeded on the index **level** rather than
/// on a log discount factor. The discount curve is lifted passive, so the step
/// is exactly the residual's sensitivity through the index path and a calibration instrument the
/// pillar cannot move reports [`CalibrationError::Insensitive`] rather than
/// stepping on nothing.
///
/// # Errors
/// [`CalibrationError`] if the ladder is malformed, a pillar does not converge,
/// a pillar has no effect on its own instrument, or a valuation fails.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) fn calibrate_inflation<'a>(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    interp: LevelInterpolation,
    day_count: DayCountFraction,
) -> Result<CalibratedInflation, CalibrationError> {
    // A quote settles on its spot date whether it came off a market or a bare
    // store, so a solve converts as the market that priced its calibration instruments does.
    let dated = fx.clone().dated(reference);
    let fx = &dated;
    if calibration_instruments.is_empty() {
        return Err(CalibrationError::Malformed(
            "a ladder needs a calibration instrument",
        ));
    }
    let mut prev = reference;
    for calibration_instrument in calibration_instruments {
        if calibration_instrument.pillar <= prev {
            return Err(CalibrationError::Malformed(
                "pillar dates must strictly increase from the reference date",
            ));
        }
        prev = calibration_instrument.pillar;
    }

    let dates: Vec<Date> = calibration_instruments.iter().map(|r| r.pillar).collect();
    let fixing_params: Vec<FirstOrderForward<f64>> = fixings
        .parameters()
        .iter()
        .copied()
        .map(FirstOrderForward::from)
        .collect();
    let fx_params: Vec<FirstOrderForward<f64>> = fx
        .parameters()
        .iter()
        .copied()
        .map(FirstOrderForward::from)
        .collect();
    let discount = discount.into();
    let fixed_discount = ResolvedCurve::<FirstOrderForward<f64>>::lift(discount.curve);

    // Every node starts at the seed level, which is arbitrary but positive: a
    // level is strictly positive by construction, and a ladder that has not yet
    // solved a pillar must still build a curve to price the pillar before it.
    // The solved value replaces it, and a later pillar is re-seeded from the
    // last one solved so a long ladder does not start each calibration instrument from the short
    // end's level.
    let mut levels: Vec<f64> = vec![SEED_LEVEL; calibration_instruments.len()];
    let mut solves = Vec::with_capacity(calibration_instruments.len());

    // All Newton steps and sweeps share the same dates, year fractions and
    // passive discount view. Refresh both passive and differentiated levels.
    let mut storage = inflation_from(reference, &dates, &levels, interp, day_count)?;
    let mut seeded = Vec::with_capacity(levels.len());
    let mut solve_calibration_instrument =
        |j: usize, levels: &[f64]| -> Result<SolvedPillar, CalibrationError> {
            let calibration_instrument = &calibration_instruments[j];
            let Inflation::Piecewise(grid) = &mut storage else {
                unreachable!()
            };
            grid.replace_levels(levels)?;
            seeded.clear();
            seeded.extend(levels.iter().copied().map(FirstOrderForward::<f64>::from));
            let target = calibration_instrument.target();
            newton_on_pillar(
                j,
                calibration_instrument.pillar,
                levels[j],
                // Both level interpolations are linear in the stored levels, and
                // the family says so itself rather than this naming them.
                storage.own_refusal(),
                tolerance,
                calibration_instrument.money_scale(),
                &mut seeded,
                |xv, seeded| {
                    seeded[j] = <FirstOrderForward<f64> as Seedable>::seed(xv);
                    let under_solve = ResolvedInflation::substituted(&storage, seeded)?;
                    let stores = Stores {
                        fixings,
                        fixing_params: &fixing_params,
                        fx,
                        fx_params: &fx_params,
                        fixed_discount: None,
                        fixed_foreign: None,
                        inflation: Some(under_solve),
                        credit: None,
                        collateral: None,
                        base_correlation: None,
                    };
                    // The discount curve fills the rate role in both directions: an
                    // inflation calibration instrument projects no rate index, so nothing is under
                    // solve on that side.
                    let view = view_over(fixed_discount.clone(), &stores)?;
                    Ok(calibration_instrument.value(&view)? - target)
                },
            )
        };

    for j in 0..calibration_instruments.len() {
        if j > 0 {
            levels[j] = levels[j - 1];
        }
        let solved = solve_calibration_instrument(j, &levels)?;
        levels[j] = solved.x;
        solves.push(PillarSolve {
            pillar: j,
            iterations: solved.iterations,
            backtracks: solved.backtracks,
            residual: solved.residual,
        });
    }

    // The sweeps, as a rate ladder takes them: a calibration instrument noded at its lagged
    // fixing period's first day under an interpolating index reads the next
    // month too, past its own node, which the sequential pass priced on the
    // prefix curve and the next node then replaced. Re-solve every calibration instrument on
    // the finished curve until a sweep moves no level beyond the step
    // tolerance, relative to the level. A ladder reading only to its nodes
    // settles in the first sweep.
    let mut sweeps = 0;
    loop {
        let mut moved = false;
        for j in 0..calibration_instruments.len() {
            let solved = match solve_calibration_instrument(j, &levels) {
                Ok(solved) => solved,
                // Re-solved from its own solution, a calibration instrument sitting at its
                // residual floor — a real-notional par calibration instrument's money has a
                // last digit around 1e-9 — can only step into noise. Within
                // the ladder's own repricing acceptance it is settled.
                Err(CalibrationError::StepNotImproving { residual, .. })
                    if residual.abs()
                        <= tolerance.residual.sqrt() * calibration_instruments[j].money_scale() =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            };
            if (solved.x - levels[j]).abs() > tolerance.step * levels[j].abs().max(1.0) {
                moved = true;
            }
            levels[j] = solved.x;
            solves[j].absorb(&solved);
        }
        if !moved {
            break;
        }
        sweeps += 1;
        if sweeps >= tolerance.max_sweeps {
            return Err(sweeps_exhausted(
                Interpolation::default(),
                sweeps,
                &solves,
                calibration_instruments,
                reference,
            ));
        }
    }

    // The ladder: read back and differentiated at the solution in the view
    // the solve used, checked as a rate ladder is, inverted into level per
    // unit quote.
    let Inflation::Piecewise(grid) = &mut storage else {
        unreachable!()
    };
    grid.replace_levels(&levels)?;
    let (read_back, dq, engine) = inflation_quote_block(
        discount.curve,
        &storage,
        &levels,
        calibration_instruments,
        fixings,
        fx,
    )?;
    check_quotes(&read_back, &dq, calibration_instruments, tolerance)?;
    let dq_dz_up = if discount.ladder.is_some() {
        inflation_upstream_block(
            discount.curve,
            &storage,
            calibration_instruments,
            fixings,
            fx,
        )?
    } else {
        Vec::new()
    };
    let provenance =
        ladder_provenance(&dq, calibration_instruments, engine)?.with_upstream(discount, &dq_dz_up);
    let Inflation::Piecewise(curve) = storage else {
        unreachable!()
    };
    Ok(CalibratedInflation {
        curve,
        solves,
        provenance,
    })
}

/// The inflation curve `levels` describes, in the shape the solve substitutes
/// parameters into.
fn inflation_from(
    reference: Date,
    dates: &[Date],
    levels: &[f64],
    interp: LevelInterpolation,
    day_count: DayCountFraction,
) -> Result<Inflation, CalibrationError> {
    let nodes: Vec<(Date, f64)> = dates.iter().copied().zip(levels.iter().copied()).collect();
    Ok(Inflation::Piecewise(PiecewiseInflation::new(
        reference, &nodes, interp, day_count,
    )?))
}

/// Calibrates an inflation curve on `market` so that every calibration instrument prices to
/// zero against `discount`, its index levels interpolated under `interp` on
/// `day_count`.
///
/// The market supplies the reference date, the fixings and the FX rates;
/// `options` the tolerance. The options' discount-curve scheme is not read:
/// an inflation curve interpolates under `interp`.
///
/// # Errors
/// [`CalibrationError`] if the ladder is malformed, a pillar does not
/// converge, or a valuation fails.
pub fn calibrate_inflation_on<'a>(
    market: &crate::market::store::MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    interp: LevelInterpolation,
    day_count: DayCountFraction,
    options: &super::solver::CalibrationOptions,
) -> Result<CalibratedInflation, CalibrationError> {
    calibrate_inflation(
        market.reference_date(),
        calibration_instruments,
        discount,
        market.fixings(),
        market.fx(),
        options.tolerance,
        interp,
        day_count,
    )
}
