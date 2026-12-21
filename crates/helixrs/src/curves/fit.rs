//! Fitting a parametric discount curve to a bond universe.
//!
//! A **smoother**, not a repricer. Four parameters over fifty bonds cannot
//! reproduce fifty prices and is not meant to: what it produces is a shape, and
//! what makes the shape judgeable is the residual per bond. So the fit returns
//! both, from one call — a residuals accessor nobody reaches for is how a
//! smoother ships unjudged.
//!
//! Use the calibration ladder ([`calibrate_on`](crate::calibration::calibrate_on)) where exactness
//! matters; it fits one parameter per quote and reprices every one.
//!
//! # The Jacobian is seeded
//!
//! The curve seam substitutes a mode-generic parameter vector, so the
//! sensitivity of every bond's model price to every parameter comes from one
//! forward pass per bond — no bump size, no truncation error. Parameter counts
//! wider than one seeding block loop over blocks, which is what
//! `par_quote_jacobian` already does one layer up.

use crate::qad::MultiDirectionForward;
use jiff::civil::Date;

use super::family::Curve;
use super::parametric::{CubicBSplines, ExponentialSplines, NelsonSiegel, Svensson};
use crate::core::linear::{FIT_ITERATION_CAP, FitFailure, levenberg_marquardt};
use crate::core::solve::SolveTolerance;
use crate::core::vocabulary::impl_vocabulary;
use crate::curves::discount::CurveError;
use crate::instruments::bonds::{
    FixedRateBond, YieldSolveError, curve_npv, yield_from_dirty_price, yield_moments,
};
use crate::market::context::ResolvedCurve;
use crate::statics::conventions::YieldBasis;

/// Which functional shape a fit reaches for.
///
/// They differ in what they can express and in what they cost: four
/// parameters, six, or a basis or knot vector the caller sizes. They are separate members of
/// the curve set rather than one wrapper, so a risk row naming a parameter can
/// say which form it belongs to.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FittedForm {
    /// Level, slope and one hump. Four parameters.
    NelsonSiegel,
    /// Nelson-Siegel with a second hump. Six parameters, and it nests the
    /// four-parameter form.
    Svensson,
    /// A normalised basis of `basis` decaying exponentials, `basis + 1`
    /// parameters. Its fit is checked for validity before it is returned, as
    /// the cubic B-splines' is.
    ExponentialSplines {
        /// How many basis functions to carry.
        basis: usize,
    },
    /// Cubic B-splines on `knots` (in years, at least eight), `knots − 5`
    /// parameters once `DF(0) = 1` pins one coefficient. Checked for validity
    /// as the exponential splines are.
    CubicBSplines {
        /// The knot vector, in years.
        knots: Vec<f64>,
    },
}

/// A parametric form named without its basis count.
///
/// [`FittedForm::ExponentialSplines`] carries the number of basis functions, so
/// a caller naming a form by string names this and supplies the count
/// separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FittedFormKind {
    /// Nelson-Siegel.
    NelsonSiegel,
    /// Svensson.
    Svensson,
    /// Exponential splines.
    ExponentialSplines,
    /// Cubic B-splines on stated knots.
    CubicBSplines,
}

// The canonical spelling is the one both surfaces document. `normalize` folds
// case and `_`, so `"NelsonSiegel"` parses too; the canonical one is the
// spelling a rejection advertises, and that should be the documented one.
impl_vocabulary! {
    FittedFormKind, "fitted form";
    NelsonSiegel       => "nelson_siegel", ["ns"];
    Svensson           => "svensson", ["nss"];
    ExponentialSplines => "exponential_splines", ["splines"];
    CubicBSplines      => "cubic_b_splines", ["b_splines"];
}

impl FittedFormKind {
    /// The form of this kind, with `basis` basis functions where the form takes
    /// a count and ignored where it does not.
    #[must_use]
    pub fn with_basis(self, basis: usize) -> FittedForm {
        self.with_terms(basis, &[])
    }

    /// The form of this kind with `basis` functions (exponential splines) or
    /// on `knots` (cubic B-splines), each ignored where the form does not
    /// take it.
    #[must_use]
    pub fn with_terms(self, basis: usize, knots: &[f64]) -> FittedForm {
        match self {
            FittedFormKind::NelsonSiegel => FittedForm::NelsonSiegel,
            FittedFormKind::Svensson => FittedForm::Svensson,
            FittedFormKind::ExponentialSplines => FittedForm::ExponentialSplines { basis },
            FittedFormKind::CubicBSplines => FittedForm::CubicBSplines {
                knots: knots.to_vec(),
            },
        }
    }
}

impl FittedForm {
    /// How many free parameters this form carries.
    #[must_use]
    pub fn width(&self) -> usize {
        match self {
            FittedForm::NelsonSiegel => NelsonSiegel::WIDTH,
            FittedForm::Svensson => Svensson::WIDTH,
            FittedForm::ExponentialSplines { basis } => basis + 1,
            FittedForm::CubicBSplines { knots } => knots.len().saturating_sub(5),
        }
    }

    /// This form's name, for an error a caller has to act on.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            FittedForm::NelsonSiegel => "Nelson-Siegel",
            FittedForm::Svensson => "Svensson",
            FittedForm::ExponentialSplines { .. } => "exponential splines",
            FittedForm::CubicBSplines { .. } => "cubic B-splines",
        }
    }

    /// A starting shape: the level at `mean_yield`, no slope or hump, and a
    /// decay in the middle of a government curve's range.
    ///
    /// # Errors
    /// [`CurveError`] if the start is not a well-formed curve.
    fn start(&self, reference: Date, mean_yield: f64) -> Result<Curve, CurveError> {
        match self {
            FittedForm::NelsonSiegel => {
                NelsonSiegel::new(reference, mean_yield, 0.0, 0.0, 2.0).map(Curve::NelsonSiegel)
            }
            FittedForm::Svensson => {
                Svensson::new(reference, mean_yield, 0.0, 0.0, 0.0, 2.0, 6.0).map(Curve::Svensson)
            }
            FittedForm::ExponentialSplines { basis } => {
                // Coefficients that start as a plain decaying exponential: the
                // first basis function carries everything.
                let mut betas = vec![0.0; *basis];
                if let Some(first) = betas.first_mut() {
                    *first = 1.0;
                }
                ExponentialSplines::new(reference, &betas, mean_yield.max(1e-4))
                    .map(Curve::ExponentialSplines)
            }
            FittedForm::CubicBSplines { knots } => {
                // A B-spline's coefficients read a smooth function off at their
                // Greville abscissae: the flat curve at the mean yield.
                if knots.len() < 8 {
                    return CubicBSplines::new(reference, knots, &[]).map(Curve::CubicBSplines);
                }
                let seed: Vec<f64> = CubicBSplines::greville(knots)
                    .into_iter()
                    .map(|t| (-mean_yield * t.max(0.0)).exp())
                    .collect();
                CubicBSplines::new(reference, knots, &seed).map(Curve::CubicBSplines)
            }
        }
    }

    /// This form rebuilt at `reference` with `params` written into it verbatim.
    ///
    /// The stored vector is the fit's own — decays included, in whatever
    /// unconstrained form the family keeps them — so nothing round-trips
    /// through a natural value on the way back.
    fn rebuild(&self, reference: Date, params: &[f64]) -> Result<Curve, CurveError> {
        match self {
            // The decays are stored squashed, so a rebuilt curve takes the
            // parameter vector verbatim rather than reconstructing from natural
            // values and squashing again — a round trip through the bound would
            // move a parameter sitting near its edge.
            FittedForm::NelsonSiegel => Ok(Curve::NelsonSiegel(NelsonSiegel::from_parameters(
                reference, params,
            ))),
            FittedForm::Svensson => Ok(Curve::Svensson(Svensson::from_parameters(
                reference, params,
            ))),
            FittedForm::ExponentialSplines { basis } => {
                let alpha = params[*basis].exp();
                ExponentialSplines::new(reference, &params[..*basis], alpha)
                    .map(Curve::ExponentialSplines)
            }
            FittedForm::CubicBSplines { knots } => {
                CubicBSplines::new(reference, knots, params).map(Curve::CubicBSplines)
            }
        }
    }
}

/// How price residuals are weighted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FitWeights {
    /// Each bond's price residual divided by its modified duration.
    ///
    /// The default, and a **modelling choice rather than a numerical one**: a
    /// penny of price error on a thirty-year bond and a penny on a two-year are
    /// not the same miss, and dividing by duration puts them on a yield-like
    /// footing — which is what a desk means by "it fits well". Changing this
    /// changes the answer.
    #[default]
    InverseDuration,
    /// Every bond's price residual weighted alike — the raw price fit.
    Equal,
}

impl_vocabulary! {
    FitWeights, "fit weighting";
    InverseDuration => "inverse_duration", ["duration"];
    Equal           => "equal";
}

/// One bond's place in a fit.
#[derive(Clone, Debug, PartialEq)]
pub struct BondFitRow {
    /// The bond's maturity, as its identity in the report.
    pub maturity: Date,
    /// The clean price the bond was quoted at.
    pub market_clean: f64,
    /// The clean price the fitted curve gives it.
    pub model_clean: f64,
    /// The misfit as a street yield: model yield less market yield. A price
    /// error means little without the bond's own duration beside it; this is
    /// that division already done.
    pub yield_misfit: f64,
}

/// A fitted curve and the residuals that say how well it fits.
#[derive(Clone, Debug, PartialEq)]
pub struct FittedBondCurve {
    /// The fitted curve.
    pub curve: Curve,
    /// One row per input bond, in input order.
    pub rows: Vec<BondFitRow>,
    /// The weighted residual norm at the solution.
    pub residual: f64,
    /// Levenberg-Marquardt steps accepted.
    pub iterations: usize,
}

/// Why a fit produced no curve.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FitError {
    /// Fewer bonds than parameters: the problem is underdetermined and a fit
    /// would be arbitrary rather than smooth.
    Underdetermined {
        /// Bonds supplied.
        bonds: usize,
        /// Parameters the form carries.
        parameters: usize,
    },
    /// The solve did not converge.
    NoConvergence {
        /// The weighted residual norm still outstanding.
        residual: f64,
        /// Iterations spent.
        iterations: usize,
    },
    /// No damping made the normal equations invertible.
    Singular,
    /// A curve query failed during the fit.
    Curve(CurveError),
    /// A bond's own street yield could not be taken, so its weight or its
    /// misfit could not be computed.
    Yield(YieldSolveError),
    /// The fitted curve's discount factors are not positive and decreasing
    /// across the horizon.
    ///
    /// Raised for the exponential-splines form; a cubic B-spline fit reports
    /// [`FitError::InvalidKnots`] instead, and the Nelson-Siegel and Svensson
    /// forms are positive decreasing by construction. The date is where the
    /// curve first misbehaves, which is what a caller needs to judge the remedy.
    Invalid {
        /// The first date at which the fitted curve is not a discount curve.
        at: Date,
        /// How many basis functions were asked for.
        basis: usize,
    },
    /// The cubic B-spline fit is not a discount curve across the bonds'
    /// horizon: its knots let it turn up or below zero.
    InvalidKnots {
        /// The first date at which the fitted curve is not a discount curve.
        at: Date,
    },
}

impl std::fmt::Display for FitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FitError::Underdetermined { bonds, parameters } => write!(
                f,
                "{bonds} bonds cannot determine {parameters} parameters; a fit needs more quotes than it has shape"
            ),
            FitError::NoConvergence {
                residual,
                iterations,
            } => write!(
                f,
                "the fit did not converge in {iterations} iterations (residual norm {residual:e})"
            ),
            FitError::Singular => {
                write!(
                    f,
                    "the fit's normal equations were singular at every damping"
                )
            }
            FitError::Curve(e) => write!(f, "{e}"),
            FitError::Yield(e) => write!(f, "{e}"),
            FitError::InvalidKnots { at } => write!(
                f,
                "the cubic B-spline fit is not a discount curve at {at}: its factors \
                 stop being positive and decreasing there. Try fewer or wider-spaced \
                 knots, or a form that is decreasing by construction"
            ),
            FitError::Invalid { at, basis } => write!(
                f,
                "the exponential-splines fit is not a discount curve at {at}: \
                 its factors stop being positive and decreasing there. Try fewer \
                 than {basis} basis functions, or a form that is decreasing by \
                 construction"
            ),
        }
    }
}

impl std::error::Error for FitError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Curve(error) => Some(error),
            Self::Yield(error) => Some(error),
            _ => None,
        }
    }
}

impl FitError {
    /// Whether the fit ran out of iterations, as
    /// [`CalibrationError::is_unconverged`](crate::calibration::CalibrationError::is_unconverged)
    /// asks of a ladder. Exhaustive.
    #[must_use]
    pub fn is_unconverged(&self) -> bool {
        match self {
            FitError::NoConvergence { .. } => true,
            FitError::Underdetermined { .. }
            | FitError::Singular
            | FitError::Curve(_)
            | FitError::Yield(_)
            | FitError::Invalid { .. }
            | FitError::InvalidKnots { .. } => false,
        }
    }
}

/// Whether a splines fit is a discount curve to `horizon`; the other forms
/// are by construction.
fn valid_to(solved: &Curve, form: &FittedForm, horizon: Date) -> Result<(), FitError> {
    match (solved, form) {
        (Curve::ExponentialSplines(c), FittedForm::ExponentialSplines { basis }) => c
            .validity(horizon)
            .map_err(|at| FitError::Invalid { at, basis: *basis }),
        (Curve::CubicBSplines(c), FittedForm::CubicBSplines { .. }) => c
            .validity(horizon)
            .map_err(|at| FitError::InvalidKnots { at }),
        _ => Ok(()),
    }
}

/// The seeding width one pass covers. Matches the calibration Jacobian's, for
/// the same reason: it is the direction count `MultiDirectionForward` carries.
const LANES: usize = 8;

/// A bond's street basis — compounded at the bond's own coupon frequency,
/// the compounding a fitted government curve's inputs are quoted on.
fn basis(bond: &FixedRateBond) -> YieldBasis {
    YieldBasis::compounded(bond.frequency)
}

/// The clean price `bond` takes on `curve`, per 100 face, in mode `R`, where
/// it settles from `reference`: the flows after settlement carried there.
fn model_clean<R: crate::core::scalar::Scalar, C: crate::curves::discount::YieldCurve<R>>(
    bond: &FixedRateBond,
    curve: &C,
    reference: Date,
) -> Result<R, CurveError> {
    let settles = bond.settlement_date(reference);
    let mut money: R = curve_npv(bond, curve, settles)?;
    // Only a lagged bond is carried, so one without a lag fits bit-identically.
    if settles != reference {
        money = money / curve.discount(settles)?;
    }
    Ok(money / R::from(bond.face / 100.0) - R::from(bond.accrued(settles)))
}

/// Fit a parametric discount curve to `quotes` — `(bond, clean price)` pairs —
/// as of `reference`.
///
/// A **smoother**: it will not reprice its inputs, and the rows it returns say
/// by how much it misses. Reach for [`calibrate_on`](crate::calibration::calibrate_on) when
/// exactness matters.
///
/// # Errors
/// [`FitError`] for an underdetermined universe, a solve that did not converge,
/// a curve or yield query that failed, or — for the exponential-splines and
/// cubic B-spline forms — a fitted curve that is not a discount curve across
/// the horizon.
// Taken by value so a caller passes a literal form; a B-spline form carries
// its knots, which the fit reads and does not keep.
#[allow(clippy::needless_pass_by_value)]
pub fn fit_bond_curve(
    reference: Date,
    quotes: &[(FixedRateBond, f64)],
    form: FittedForm,
    weights: FitWeights,
) -> Result<FittedBondCurve, FitError> {
    if quotes.len() < form.width() {
        return Err(FitError::Underdetermined {
            bonds: quotes.len(),
            parameters: form.width(),
        });
    }

    // Weights and market yields come from the quotes alone, so they are taken
    // once rather than per iteration.
    let mut market_yields = Vec::with_capacity(quotes.len());
    let mut scale = Vec::with_capacity(quotes.len());
    for (bond, clean) in quotes {
        let settles = bond.settlement_date(reference);
        let dirty = clean + bond.accrued(settles);
        let y =
            yield_from_dirty_price(bond, dirty, settles, basis(bond)).map_err(FitError::Yield)?;
        market_yields.push(y);
        scale.push(match weights {
            FitWeights::Equal => 1.0,
            FitWeights::InverseDuration => {
                let duration = yield_moments(bond, y, settles, basis(bond)).modified_duration();
                // A duration at or below zero is not a weight; fall back to
                // equal rather than dividing by it.
                if duration > 1e-6 { 1.0 / duration } else { 1.0 }
            }
        });
    }

    // A defensible start: the level at the mean market yield, no slope, no
    // hump, and a decay in the middle of a government curve's range.
    let mean_yield = market_yields.iter().sum::<f64>()
        / crate::core::convert::days_to_f64(i64::try_from(market_yields.len()).unwrap_or(1));
    let shape = form.start(reference, mean_yield).map_err(FitError::Curve)?;
    let start: Vec<f64> = shape.parameters().to_vec();

    let mut failure: Option<FitError> = None;
    let evaluate = |params: &[f64]| -> (Vec<f64>, Vec<Vec<f64>>) {
        match residuals_and_jacobian(&shape, quotes, params, &scale, reference) {
            Ok(pair) => pair,
            Err(e) => {
                // A curve query that fails mid-solve is reported after the
                // solver unwinds; the iterate is made unusable so no step is
                // taken on it.
                failure.get_or_insert(FitError::Curve(e));
                (
                    vec![f64::NAN; quotes.len()],
                    vec![vec![0.0; params.len()]; quotes.len()],
                )
            }
        }
    };

    let fitted = {
        let mut evaluate = evaluate;
        levenberg_marquardt(
            &start,
            &mut evaluate,
            SolveTolerance::default(),
            FIT_ITERATION_CAP,
        )
    };
    if let Some(e) = failure {
        return Err(e);
    }
    let fitted = fitted.map_err(|e| match e {
        FitFailure::Unconverged {
            residual,
            iterations,
        } => FitError::NoConvergence {
            residual,
            iterations,
        },
        FitFailure::Singular => FitError::Singular,
    })?;

    // The curve at the solution, and the report beside it.
    let solved = form
        .rebuild(reference, &fitted.params)
        .map_err(FitError::Curve)?;

    // The spline forms carry no guarantee of their own. Checked across the horizon
    // rather than at the fitted points: a curve invalid only between its
    // inputs prices most of them acceptably, which is how it hides.
    let horizon = quotes
        .iter()
        .map(|(b, _)| b.maturity())
        .max()
        .unwrap_or(reference);
    valid_to(&solved, &form, horizon)?;
    // The solved curve carries its own parameters, so it is *viewed*, not
    // substituted — substituting an empty slice into a family that owns four
    // is a different thing entirely, and asking for it would read a
    // converged fit as a singular solve.
    let view = solved.view::<f64>();
    let mut rows = Vec::with_capacity(quotes.len());
    for ((bond, clean), market_y) in quotes.iter().zip(&market_yields) {
        let settles = bond.settlement_date(reference);
        let model = model_clean(bond, &view, reference).map_err(FitError::Curve)?;
        let model_dirty = model + bond.accrued(settles);
        let model_y = yield_from_dirty_price(bond, model_dirty, settles, basis(bond))
            .map_err(FitError::Yield)?;
        rows.push(BondFitRow {
            maturity: bond.maturity(),
            market_clean: *clean,
            model_clean: model,
            yield_misfit: model_y - market_y,
        });
    }

    Ok(FittedBondCurve {
        curve: solved,
        rows,
        residual: fitted.residual,
        iterations: fitted.iterations,
    })
}

/// The weighted residual vector and its Jacobian at one parameter point.
///
/// One seeded pass per direction block, so a form no wider than [`LANES`] costs one
/// valuation per bond and nothing is differenced. A wider form blocks, and
/// every parameter gets a column — a Jacobian silently missing one converges
/// to the wrong place.
fn residuals_and_jacobian(
    shape: &Curve,
    quotes: &[(FixedRateBond, f64)],
    params: &[f64],
    scale: &[f64],
    reference: Date,
) -> Result<(Vec<f64>, Vec<Vec<f64>>), CurveError> {
    let p = params.len();
    let mut residuals = vec![0.0; quotes.len()];
    let mut jacobian = vec![vec![0.0; p]; quotes.len()];

    let mut block = 0;
    while block < p {
        let width = LANES.min(p - block);
        let seeded: Vec<MultiDirectionForward<f64, LANES>> = params
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let mut derivatives = [0.0; LANES];
                if i >= block && i < block + width {
                    derivatives[i - block] = 1.0;
                }
                MultiDirectionForward::with_derivatives(*v, derivatives)
            })
            .collect();
        let resolved =
            ResolvedCurve::<MultiDirectionForward<f64, LANES>>::substituted(shape, &seeded)
                .map_err(|_| CurveError::NonFinite {
                    what: "fitted curve's parameter vector",
                    at: None,
                })?;
        for (i, ((bond, clean), w)) in quotes.iter().zip(scale).enumerate() {
            let model = model_clean(bond, &resolved, reference)?;
            if block == 0 {
                residuals[i] = (model.value - clean) * w;
            }
            for direction in 0..width {
                jacobian[i][block + direction] = model.first_derivatives()[direction] * w;
            }
        }
        block += width;
    }
    Ok((residuals, jacobian))
}
