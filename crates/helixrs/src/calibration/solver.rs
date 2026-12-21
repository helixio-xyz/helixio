//! Calibration options, damped Newton iteration and convergence diagnostics.

use super::{CalibrationError, CalibrationInstrument};
use crate::curves::interp::Interpolation;
use crate::qad::FirstOrderForward;
use jiff::civil::Date;

/// How a par curve is solved: the calibration instrument notional, the interpolation scheme and
/// the tolerance — every knob of [`calibrate_on`](crate::calibration::calibrate_on), gathered so the one-step verb
/// and a caller who wants the defaults name none of them.
///
/// The default notional is one: the residual tolerance is read per unit of
/// money, so one unit pins a par rate well past double precision.
#[derive(Clone, Copy, Debug)]
pub struct CalibrationOptions {
    /// The notional each calibration instrument's swap is built on.
    pub notional: f64,
    /// The interpolation scheme the curve is solved under.
    pub scheme: Interpolation,
    /// How hard the solver tries.
    pub tolerance: Tolerance,
}

impl Default for CalibrationOptions {
    fn default() -> Self {
        CalibrationOptions {
            notional: 1.0,
            scheme: Interpolation::LogLinear,
            tolerance: Tolerance::default(),
        }
    }
}

/// How hard the solver tries.
///
/// **Two criteria, because a residual alone is not scale-free.** A residual is
/// in the instrument's own money, so the pillar solve reads it against the
/// calibration instrument's [`money_scale`](CalibrationInstrument::money_scale) — the notional a CDS upfront calibration instrument
/// carries in `money_per_quote`, one for the unit-notional par calibration instruments the
/// templates build — and `residual` is a tolerance **per unit of that scale**.
/// Even so scaled it can be asked below what the pricing arithmetic can
/// express, so the step criterion is the backstop: it is on the unknown
/// itself, a log discount factor (or hazard, or index level) of order one,
/// and is meaningful whatever the notional.
///
/// A pillar is solved when **either** holds: the residual is small against
/// the calibration instrument's money scale, or the Newton step has stopped moving the
/// parameter.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Tolerance {
    /// Residual below which a pillar is solved, per unit of the calibration instrument's
    /// [`money_scale`](CalibrationInstrument::money_scale). The default, `1e-12`, leaves a
    /// template ladder's par quote reading back to about the quote's own
    /// last digit, where `1e-8` leaves par rates off by `1e-10` — visible in
    /// any P&L explain that reprices the calibration instruments.
    pub residual: f64,
    /// Newton step below which the parameter is taken as converged, in
    /// log-discount-factor space.
    pub step: f64,
    /// Iterations allowed per pillar before reporting no convergence.
    pub max_iterations: usize,
    /// How many times a single Newton step may be halved when the full step
    /// would make the residual worse.
    ///
    /// The pillar solve has no bracket to fall back into, so this is its only
    /// defence against a step that lands where the objective is exponentially
    /// wrong — the failure a curve with a bending short end produces.
    pub max_backtracks: usize,
    /// How many full-curve sweeps the fit may take before giving up.
    ///
    /// Separate from `max_iterations`, which bounds a *single pillar's* Newton
    /// solve, because under a global scheme these are different budgets: the
    /// sweeps are the fit, and a fit needing more passes says nothing about
    /// any one pillar needing more steps. Conflating them would mean a caller
    /// who wants to bound the fit starves the Newton solves first.
    pub max_sweeps: usize,
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            residual: 1e-12,
            step: 1e-12,
            max_iterations: 50,
            max_backtracks: 30,
            max_sweeps: 50,
        }
    }
}

/// The result of one pillar's solve, for a caller that wants to see the work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PillarSolve {
    /// Which pillar, counting from the short end.
    pub pillar: usize,
    /// How many Newton steps it took.
    pub iterations: usize,
    /// How many times a step was halved because the full one would have made
    /// the residual worse.
    ///
    /// Counted apart from `iterations` on purpose: they are different costs,
    /// and folding them together would quietly change what an iteration count
    /// means to everything that reads one. Zero on a well-conditioned ladder.
    pub backtracks: usize,
    /// The residual it finished at.
    pub residual: f64,
}

impl PillarSolve {
    /// Pillar `pillar`, before any step.
    pub(super) fn at(pillar: usize) -> Self {
        Self {
            pillar,
            iterations: 0,
            backtracks: 0,
            residual: 0.0,
        }
    }

    /// Adds a re-solve's steps, so the report says what the whole solve
    /// cost, not what its last sweep did; the residual is the latest.
    pub(super) fn absorb(&mut self, solved: &SolvedPillar) {
        self.iterations += solved.iterations;
        self.backtracks += solved.backtracks;
        self.residual = solved.residual;
    }
}

/// One pillar's Newton solve: `x`, the steps it took, and the residual it left.
pub(super) struct SolvedPillar {
    pub(super) x: f64,
    pub(super) iterations: usize,
    pub(super) backtracks: usize,
    pub(super) residual: f64,
}

/// The damped Newton solve itself, over **whatever** one pillar substitutes
/// into a view.
///
/// Shared by the rate and the inflation ladders. A second copy of this body —
/// the seeding, the refusal-driven slope, the finiteness-first backtrack, the
/// two convergence tests — would be exactly the drift `products!` warns about in
/// its own domain, and every one of those decisions is documented here once.
/// What differs between a rate ladder and an inflation one is which curve the
/// closure substitutes and which role the view gives it; nothing else.
///
/// `residual_at` returns the **residual**, not the price: value less what the
/// calibration instrument must be worth. Subtracting the target inside the closure leaves the
/// seeded derivative untouched, so the Newton slope is unchanged, and the three
/// readers downstream — the convergence test, the difference quotient and the
/// backtracking guard — each get the quantity they want without their own
/// subtraction.
///
/// `residual_scale` is the calibration instrument's [`money_scale`](CalibrationInstrument::money_scale): the
/// residual criterion is `tolerance.residual` **per unit of it**, so a calibration instrument
/// whose money is its notional converges to the same relative accuracy as a
/// unit-notional one.
#[allow(clippy::too_many_arguments)]
pub(super) fn newton_on_pillar(
    j: usize,
    pillar_date: Date,
    start: f64,
    adjoint_refusal: Option<&'static str>,
    tolerance: Tolerance,
    residual_scale: f64,
    seeded: &mut Vec<FirstOrderForward<f64>>,
    mut residual_at: impl FnMut(
        f64,
        &mut Vec<FirstOrderForward<f64>>,
    ) -> Result<FirstOrderForward<f64>, CalibrationError>,
) -> Result<SolvedPillar, CalibrationError> {
    // One forward pass, seeded at the pillar being solved. The value and its
    // derivative arrive together; nothing is recorded, because a forward mode
    // has nothing to record onto.
    let mut x = start;
    let mut priced = residual_at(x, seeded)?;
    let mut backtracks = 0;
    let mut residual = f64::INFINITY;
    for step in 0..=tolerance.max_iterations {
        residual = priced.value();
        if residual.abs() <= tolerance.residual * residual_scale {
            // One polishing step from inside the tolerance, kept only where it
            // improves. The criterion is in the calibration instrument's own units, and a par
            // calibration instrument valued in a currency other than its notional's has them
            // scaled by the FX rate: a won NDS calibration instrument stopping just under 1e-12
            // in dollars per won reprices to ~5e-10 in rate where its siblings
            // overshoot to ~1e-16. Quadratic convergence takes it to machine
            // precision for one pricing, and the reported iterations stay the
            // steps the criterion asked for.
            if residual != 0.0 {
                let slope = if adjoint_refusal.is_some() {
                    let bump = (x.abs() * 1e-7).max(1e-10);
                    (residual_at(x + bump, seeded)?.value() - residual) / bump
                } else {
                    priced.first_derivative()
                };
                if slope.is_finite() && slope.abs() >= f64::EPSILON {
                    let polished_x = x - residual / slope;
                    let polished = residual_at(polished_x, seeded)?.value();
                    if polished.is_finite() && polished.abs() < residual.abs() {
                        x = polished_x;
                        residual = polished;
                    }
                }
            }
            // `step` Newton steps were taken before this evaluation.
            return Ok(SolvedPillar {
                x,
                iterations: step,
                backtracks,
                residual,
            });
        }
        if step == tolerance.max_iterations {
            break;
        }
        // Whose derivative to step from.
        //
        // A scheme that declares an adjoint refusal has frozen coefficients,
        // so `priced.first_derivative()` is the exact slope of a shape that was held
        // still — a number the scheme has already said not to trust. The
        // *values* are not frozen, though: the residual at any pillar value is
        // exactly what the curve says. So a difference quotient over the
        // residual estimates the true slope, where the analytic pass answers
        // the wrong question exactly.
        //
        // The choice is made by asking the declaration, never by naming the
        // schemes that make it: a scheme that starts or stops refusing gets
        // the right behaviour with no list to keep in step.
        let slope = if adjoint_refusal.is_some() {
            // Relative to the parameter with an absolute floor: a log discount
            // factor runs from about -0.04 at the short end to -0.4 at the
            // long, and one absolute bump would be coarse at one end and lost
            // in rounding at the other.
            let bump = (x.abs() * 1e-7).max(1e-10);
            let bumped = residual_at(x + bump, seeded)?.value();
            (bumped - residual) / bump
        } else {
            priced.first_derivative()
        };
        if slope.abs() < f64::EPSILON {
            return Err(CalibrationError::Insensitive {
                pillar: j,
                date: pillar_date,
            });
        }
        // The damped step. The **full** step is tried first and taken whenever
        // it does not worsen the residual, so a solve that never needed
        // damping follows the identical path and costs the identical number of
        // pricings — the candidate's evaluation is the one the next iteration
        // would have made anyway, moved earlier.
        //
        // Only where the full step would be regretted is anything extra paid,
        // and there the alternative is a pillar landing where `exp(x)` is
        // exponentially wrong and the next residual is unrecoverable.
        let mut dx = residual / slope;
        let mut next = residual_at(x - dx, seeded)?;
        // `!(NaN > x)` is true, so a step that priced to `NaN` would pass a
        // bare decrease test and be accepted as "not worse". Finiteness is
        // checked first: a step off the end of the number line is the single
        // worst outcome this guard exists to prevent.
        while !next.value().is_finite() || next.value().abs() > residual.abs() {
            if backtracks == tolerance.max_backtracks {
                return Err(CalibrationError::StepNotImproving {
                    pillar: j,
                    date: pillar_date,
                    residual,
                });
            }
            backtracks += 1;
            dx /= 2.0;
            next = residual_at(x - dx, seeded)?;
        }
        x -= dx;
        priced = next;
        // Converged in the unknown: the residual is as small as this
        // instrument's units can express — a ten-million-notional calibration instrument's
        // floor sits around `1e-9` in money whatever the tolerance asks —
        // and further steps would move the parameter by less than the step
        // tolerance. The residual reported is the one the accepted step
        // left, not the one that prompted it.
        if dx.abs() <= tolerance.step {
            return Ok(SolvedPillar {
                x,
                iterations: step + 1,
                backtracks,
                residual: priced.value(),
            });
        }
    }
    Err(CalibrationError::NoConvergence {
        pillar: j,
        date: pillar_date,
        residual,
    })
}

/// A fit still moving when its sweeps ran out, named by the calibration instrument left worst
/// off (or `fallback`, for a ladder with no solves to name).
pub(super) fn sweeps_exhausted(
    scheme: Interpolation,
    sweeps: usize,
    solves: &[PillarSolve],
    calibration_instruments: &[CalibrationInstrument],
    fallback: Date,
) -> CalibrationError {
    let (date, residual) = solves
        .iter()
        .max_by(|a, b| a.residual.abs().total_cmp(&b.residual.abs()))
        .map_or((fallback, 0.0), |w| {
            (calibration_instruments[w.pillar].pillar, w.residual)
        });
    CalibrationError::SweepsExhausted {
        scheme,
        sweeps,
        date,
        residual,
    }
}
