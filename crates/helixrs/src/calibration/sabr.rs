//! SABR calibration from a grid rate smile: one slice per smiled
//! (expiry, tenor) node, and the record each fit keeps so its parameter risk
//! can be read back onto the quotes that built it.
//!
//! **Per slice.** The quoted vols at the node's strikes (absolute, or the
//! forward plus each spread on a spread cube) are restated in the formula's
//! convention where the grid's differs, by repricing at the slice forward.
//! Where the grid quotes the forward itself (a zero spread, or an absolute
//! strike at the forward) that quote **is** σ_ATM and only ρ and ν are
//! fitted; otherwise σ_ATM is fitted with them. Levenberg–Marquardt runs over
//! smooth bijections — `ρ = 0.9999·tanh(x)`, `ν = softplus(y)`,
//! `σ_ATM = softplus(w)` — on weighted vol residuals (vega by default), its Jacobian seeded
//! through `MultiDirectionForward`. It starts from a three-point explicit guess read off
//! Hagan's small-moneyness expansion (a quadratic in log-moneyness through the
//! three strikes nearest the forward, solved for ρ and ν), and restarts from a
//! deterministic Halton sequence until a fit is accepted or the restart budget
//! is spent.
//!
//! **The quote Jacobian** is the implicit function theorem on the converged
//! slice's first-order condition — never a derivative of the optimiser. It
//! keeps the residual-curvature term and the weights' own dependence on the
//! quotes, so it is exact off a perfect fit.

use std::sync::Arc;

use jiff::civil::Date;

use crate::qad::{FirstOrderForward, MultiDirectionForward, Real, SecondOrderForward};

use crate::core::convert::count_to_f64;
use crate::core::linear::{FIT_ITERATION_CAP, inverse, levenberg_marquardt};
use crate::core::scalar::Scalar;
use crate::core::solve::SolveTolerance;
use crate::curves::discount::CurveError;
use crate::instruments::cap_floor::{CapFloorKind, InterestRateCapFloor};
use crate::market::context::{PricingError, RiskFactors};
use crate::market::frame::{Column, Records};
use crate::market::store::MarketContext;
use crate::marketdata::rate_vol::{RateVolSurface, StrikeAxis, VolConvention};
use crate::marketdata::sabr::SabrVolSurface;
use crate::models::analytic::{OptionKind, bachelier, black76, black76_implied_vol};
use crate::models::sabr::{
    SabrError, SabrFormula, SabrParams, StrikeTerms, alpha_from_atm, sabr_implied_vol, smile_into,
};
use crate::products::{swap_builder_on_tenor, swap_index_code};
use crate::statics::indices::IborIndex;
use crate::statics::templates::AnyTemplate;
use crate::statics::time::period::{ForwardTenor, Period};

/// How a grid smile is fitted to SABR.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SabrSpec {
    /// The formula the fitted smile is read under.
    pub formula: SabrFormula,
    /// The CEV exponent — configuration, stated by the caller.
    pub beta: f64,
    /// The displacement — stated by the caller.
    pub shift: f64,
    /// A slice is accepted when its weighted RMS vol error is at most
    /// this fraction of its mean quoted vol.
    pub accept: f64,
    /// How many Halton restarts a slice may spend after its explicit guess.
    pub max_restarts: usize,
    /// Weight residuals by normalized quote vegas. False gives each strike equal weight.
    pub vega_weighted: bool,
    /// Interpolate fitted alphas at fixed calibration forwards instead of ATM vols.
    pub interpolate_alpha: bool,
}

impl SabrSpec {
    /// A spec reading `formula` with CEV exponent `beta` and displacement
    /// `shift` — both stated, never defaulted — accepting a slice at a
    /// relative RMS error of 2e-3 (a fifth of a basis point on a 100bp normal
    /// vol) within 20 restarts.
    ///
    /// # Errors
    /// [`SabrCalibrationError::Spec`] for a β outside [0, 1] or a non-finite
    /// shift.
    pub fn new(formula: SabrFormula, beta: f64, shift: f64) -> Result<Self, SabrCalibrationError> {
        if !(0.0..=1.0).contains(&beta) {
            return Err(SabrCalibrationError::Spec(format!(
                "SABR beta {beta} is outside [0, 1]"
            )));
        }
        if !shift.is_finite() {
            return Err(SabrCalibrationError::Spec(format!(
                "a SABR shift must be finite; got {shift}"
            )));
        }
        Ok(Self {
            formula,
            beta,
            shift,
            accept: 2e-3,
            max_restarts: 20,
            vega_weighted: true,
            interpolate_alpha: false,
        })
    }

    /// This spec accepting a slice at most `accept` relative RMS error.
    #[must_use]
    pub fn with_accept(mut self, accept: f64) -> Self {
        self.accept = accept;
        self
    }

    /// This spec spending at most `restarts` Halton restarts per slice.
    #[must_use]
    pub fn with_max_restarts(mut self, restarts: usize) -> Self {
        self.max_restarts = restarts;
        self
    }

    /// The convention the formula's vols are quoted in.
    #[must_use]
    pub fn convention(&self) -> VolConvention {
        if self.formula.is_normal() {
            VolConvention::Normal
        } else {
            VolConvention::Lognormal
        }
    }
}

/// A grid that could not be fitted.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SabrCalibrationError {
    /// The spec is not a SABR configuration.
    Spec(String),
    /// The grid or the forwards cannot be fitted.
    Grid(String),
    /// A slice could not be fitted.
    Slice {
        /// The node's expiry, in years.
        expiry: f64,
        /// The node's tenor, in years.
        tenor: f64,
        /// Why.
        detail: String,
    },
}

impl std::fmt::Display for SabrCalibrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SabrCalibrationError::Spec(s) | SabrCalibrationError::Grid(s) => write!(f, "{s}"),
            SabrCalibrationError::Slice {
                expiry,
                tenor,
                detail,
            } => write!(
                f,
                "the SABR slice {expiry}y x {tenor}y did not fit: {detail}"
            ),
        }
    }
}

impl std::error::Error for SabrCalibrationError {}

/// One fitted slice's parameters and quality.
#[derive(Clone, Debug, PartialEq)]
pub struct SabrSliceFit {
    /// The node's expiry, in years.
    pub expiry: f64,
    /// The node's tenor, in years.
    pub tenor: f64,
    /// The forward the slice was fitted at.
    pub forward: f64,
    /// The fitted (or held) ATM vol.
    pub atm_vol: f64,
    /// The fitted ρ.
    pub rho: f64,
    /// The fitted ν.
    pub nu: f64,
    /// α implied from the ATM vol at the forward.
    pub alpha: f64,
    /// Whether the grid quoted the ATM vol (held) or it was fitted.
    pub atm_quoted: bool,
    /// The weighted RMS vol error.
    pub rms_error: f64,
    /// The largest absolute vol error at a quoted strike.
    pub max_error: f64,
    /// Restarts spent beyond the explicit guess.
    pub restarts: usize,
    /// Whether the fit met the spec's acceptance bound.
    pub accepted: bool,
    /// Whether the smile's density is non-negative on the check grid.
    pub butterfly_ok: bool,
}

/// A fitted surface and its slices.
#[derive(Clone, Debug, PartialEq)]
pub struct SabrFit {
    /// The SABR surface, carrying its fit record.
    pub surface: SabrVolSurface,
    /// Each slice's fit, node order (expiry-major).
    pub slices: Vec<SabrSliceFit>,
}

impl SabrFit {
    /// One row per fitted slice, node order: the slice's node and forward,
    /// its parameters, its fit quality, and its checks — `atm` reading
    /// `held` or `fitted`, `accepted` and `butterfly` reading `true` or
    /// `false`.
    #[must_use]
    pub fn diagnostics(&self) -> Records {
        let number =
            |f: fn(&SabrSliceFit) -> f64| Column::Number(self.slices.iter().map(f).collect());
        let flag = |f: fn(&SabrSliceFit) -> bool| {
            Column::Text(self.slices.iter().map(|s| f(s).to_string()).collect())
        };
        Records::new(vec![
            ("expiry", number(|s| s.expiry)),
            ("tenor", number(|s| s.tenor)),
            ("forward", number(|s| s.forward)),
            ("atm_vol", number(|s| s.atm_vol)),
            ("rho", number(|s| s.rho)),
            ("nu", number(|s| s.nu)),
            ("alpha", number(|s| s.alpha)),
            (
                "atm",
                Column::Text(
                    self.slices
                        .iter()
                        .map(|s| if s.atm_quoted { "held" } else { "fitted" }.to_owned())
                        .collect(),
                ),
            ),
            ("rms_error", number(|s| s.rms_error)),
            ("max_error", number(|s| s.max_error)),
            ("restarts", number(|s| count_to_f64(s.restarts))),
            ("accepted", flag(|s| s.accepted)),
            ("butterfly", flag(|s| s.butterfly_ok)),
        ])
    }
}

/// What a fitted SABR surface keeps of its calibration: per node, the quotes
/// it was fitted to and the Jacobian of its parameters with respect to them.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SabrFitRecord {
    pub(crate) slices: Vec<SabrSliceRecord>,
}

/// One node's fit: which grid quotes its parameters depend on, and
/// `d(σ_ATM, ρ, ν)/d(quote)` for each.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct SabrSliceRecord {
    /// The node's position, expiry-major.
    pub(crate) node: usize,
    /// Per quote, `d(σ_ATM, ρ, ν)/d(quote)`, against the grid's own quote in
    /// its own convention.
    pub(crate) quotes: Vec<(QuoteRef, [f64; 3])>,
}

/// One grid quote a fit read: its node, and its strike coordinate on the
/// grid's own axis — none for an ATM matrix, which quotes no smile.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct QuoteRef {
    /// The quote's expiry, in years.
    pub(crate) expiry: f64,
    /// The quote's tenor, in years.
    pub(crate) tenor: f64,
    /// The strike or spread column, where the grid carries a smile.
    pub(crate) coordinate: Option<f64>,
}

impl SabrSliceRecord {
    /// Adds `row` to the quote `quote`'s entry.
    fn add(&mut self, quote: QuoteRef, row: [f64; 3]) {
        let at = if let Some(i) = self.quotes.iter().position(|(q, _)| *q == quote) {
            i
        } else {
            self.quotes.push((quote, [0.0; 3]));
            self.quotes.len() - 1
        };
        let slot = &mut self.quotes[at].1;
        for (s, r) in slot.iter_mut().zip(row) {
            *s += r;
        }
    }
}

impl SabrFitRecord {
    /// The slice that fitted node `node`, if any.
    pub(crate) fn slice(&self, node: usize) -> Option<&SabrSliceRecord> {
        self.slices.iter().find(|s| s.node == node)
    }
}

// --- one slice -----------------------------------------------------------------

/// `ρ = RHO_SCALE·tanh(x)` keeps ρ inside the formulas' bound.
const RHO_SCALE: f64 = 0.9999;

/// Halton restarts start this far into the sequence — the conventional seed.
const HALTON_SEED: usize = 42;

/// Strikes on the butterfly check grid.
const BUTTERFLY_STRIKES: usize = 41;

/// Where a slice's σ_ATM comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Atm {
    /// The slice's own quote at the forward, by index.
    Quoted(usize),
    /// An ATM matrix's quote at the node, restated.
    Held(f64),
    /// Nowhere: fitted with ρ and ν.
    Fitted,
}

/// Keep the final Newton system with the iterate that produced it. The
/// implicit quote sensitivities use the same curvature and factorization.
struct Condition {
    gradient: Vec<f64>,
    inverse: Option<Vec<Vec<f64>>>,
    through_atm: Vec<f64>,
    residual: Vec<f64>,
    first: Vec<[f64; 3]>,
}

struct Optimum {
    theta: [f64; 3],
    condition: Option<Condition>,
    rms: f64,
    max: f64,
}

/// One slice's market data in the formula's convention.
struct Slice {
    expiry: f64,
    forward: f64,
    strikes: Vec<f64>,
    terms: Vec<StrikeTerms<f64>>,
    quotes: Vec<f64>,
    /// `d(restated quote)/d(grid quote)`: one where the conventions agree.
    slopes: Vec<f64>,
    weights: Vec<f64>,
    total_weight: f64,
    atm: Atm,
}

fn softplus(x: f64) -> f64 {
    if x > 30.0 { x } else { x.exp().ln_1p() }
}

fn softplus_inverse(y: f64) -> f64 {
    if y > 30.0 { y } else { y.exp_m1().ln() }
}

fn softplus_forward_value(x: MultiDirectionForward<f64, 3>) -> MultiDirectionForward<f64, 3> {
    if x.value() > 30.0 {
        x
    } else {
        x.exponential().ln_1p()
    }
}

/// The radical inverse of `index` in `base` — one Halton coordinate.
fn radical_inverse(mut index: usize, base: usize) -> f64 {
    let mut result = 0.0;
    let mut digit_weight = 1.0 / count_to_f64(base);
    while index > 0 {
        result += digit_weight * count_to_f64(index % base);
        index /= base;
        digit_weight /= count_to_f64(base);
    }
    result
}

impl Slice {
    /// The slice at grid node `node`: its strikes, its quotes restated in the
    /// spec's convention, the ATM quote where the grid has one, and the
    /// normalised strike weights.
    fn read(
        grid: &RateVolSurface,
        node: usize,
        expiry: f64,
        tenor: f64,
        forward: f64,
        held: Option<f64>,
        spec: &SabrSpec,
    ) -> Result<Self, SabrCalibrationError> {
        let coordinates = grid.strikes().unwrap_or_default();
        let axis = grid.strike_axis();
        let width = coordinates.len();
        let vols = grid.parameters();
        let slice_error = |detail: String| SabrCalibrationError::Slice {
            expiry,
            tenor,
            detail,
        };
        let strikes: Vec<f64> = coordinates
            .iter()
            .map(|&k| match axis {
                StrikeAxis::SpreadToAtm => forward + k,
                StrikeAxis::Absolute => k,
            })
            .collect();
        let restated = strikes
            .iter()
            .enumerate()
            .map(|(s, &k)| {
                restate(
                    vols[node * width + s],
                    grid.convention(),
                    spec,
                    forward,
                    k,
                    expiry,
                )
            })
            .collect::<Option<Vec<(f64, f64)>>>()
            .ok_or_else(|| {
                SabrCalibrationError::Grid(format!(
                    "a quote at {expiry}y x {tenor}y cannot be restated in the {} convention",
                    spec.formula.code()
                ))
            })?;
        let at_forward = coordinates.iter().position(|&k| match axis {
            StrikeAxis::SpreadToAtm => k == 0.0,
            StrikeAxis::Absolute => (k - forward).abs() <= 1e-12,
        });
        let atm = match (held, at_forward) {
            (Some(v), _) => Atm::Held(v),
            (None, Some(i)) => Atm::Quoted(i),
            (None, None) => Atm::Fitted,
        };
        let mut slice = Slice {
            expiry,
            forward,
            terms: strikes
                .iter()
                .map(|&k| {
                    StrikeTerms::new(spec.formula, forward, k, spec.beta, spec.shift)
                        .map_err(|e| slice_error(e.to_string()))
                })
                .collect::<Result<_, _>>()?,
            strikes,
            quotes: restated.iter().map(|r| r.0).collect(),
            slopes: restated.iter().map(|r| r.1).collect(),
            weights: Vec::new(),
            total_weight: 0.,
            atm,
        };
        let free = slice.free().len();
        if width < free {
            return Err(slice_error(format!(
                "{width} quotes cannot fix {free} free parameters"
            )));
        }
        let raw: Vec<f64> = (0..width)
            .map(|i| slice.raw_weight(i, slice.quotes[i], spec))
            .collect();
        let total: f64 = raw.iter().sum();
        if total.is_nan() || total <= 0.0 {
            return Err(slice_error("its quotes carry no vega".to_owned()));
        }
        slice.total_weight = total;
        slice.weights = raw.iter().map(|v| v / total).collect();
        Ok(slice)
    }

    /// Unit weight or the undiscounted vega of quote `i` read at vol `vol` — the weight a
    /// vol error carries in price terms — in mode `R`, so the fit's quote
    /// Jacobian can see the weights move with the quotes.
    fn raw_weight<R: Scalar>(&self, i: usize, vol: R, spec: &SabrSpec) -> R {
        if !spec.vega_weighted {
            return R::multiplicative_identity();
        }
        vega_of(
            spec.convention(),
            self.forward,
            self.strikes[i],
            vol,
            self.expiry,
            spec.shift,
        )
    }

    /// σ_ATM where it is held rather than fitted.
    fn held(&self) -> Option<f64> {
        match self.atm {
            Atm::Quoted(i) => Some(self.quotes[i]),
            Atm::Held(v) => Some(v),
            Atm::Fitted => None,
        }
    }

    /// The SABR vols at the slice's strikes for natural parameters
    /// `(σ_ATM, ρ, ν)` in mode `R`.
    fn vols<R: Scalar>(&self, spec: &SabrSpec, theta: [R; 3]) -> Result<Vec<R>, SabrError> {
        let mut out = Vec::with_capacity(self.strikes.len());
        self.vols_into(spec, theta, &mut out, &mut None)?;
        Ok(out)
    }

    /// [`vols`](Self::vols) into `out`, cleared first: what a caller asking
    /// once per direction reuses rather than allocating per direction.
    fn vols_into<R: Scalar>(
        &self,
        spec: &SabrSpec,
        theta: [R; 3],
        out: &mut Vec<R>,
        seed: &mut Option<f64>,
    ) -> Result<(), SabrError> {
        use crate::models::sabr::{alpha_root, atm_cubic, lift_alpha};
        out.clear();
        let cubic = atm_cubic(
            spec.formula,
            R::from(self.forward),
            theta[0],
            self.expiry,
            spec.beta,
            theta[1],
            theta[2],
            spec.shift,
        );
        // The passive coefficients are identical for all six Hessian passes.
        let root = match *seed {
            Some(root) => root,
            None => *seed.insert(alpha_root(cubic.map(|x| x.value()), theta[0].value())?),
        };
        let alpha = lift_alpha(&cubic, root);
        let params = SabrParams {
            alpha,
            beta: spec.beta,
            rho: theta[1],
            nu: theta[2],
            shift: spec.shift,
        };
        smile_into(spec.formula, &self.terms, self.expiry, &params, out)
    }

    /// Natural parameters from the unconstrained vector over the free set.
    fn natural(&self, u: &[f64], atm: f64) -> [f64; 3] {
        match self.atm {
            Atm::Quoted(_) | Atm::Held(_) => [atm, RHO_SCALE * u[0].tanh(), softplus(u[1])],
            Atm::Fitted => [softplus(u[0]), RHO_SCALE * u[1].tanh(), softplus(u[2])],
        }
    }

    /// The unconstrained vector over the free set at natural `theta`.
    fn unconstrained(&self, theta: [f64; 3]) -> Vec<f64> {
        let rho = (theta[1] / RHO_SCALE).clamp(-0.999_999, 0.999_999).atanh();
        let nu = softplus_inverse(theta[2].max(1e-8));
        match self.atm {
            Atm::Quoted(_) | Atm::Held(_) => vec![rho, nu],
            Atm::Fitted => vec![softplus_inverse(theta[0].max(1e-12)), rho, nu],
        }
    }

    /// Weighted residuals and their Jacobian in the unconstrained parameters.
    fn evaluate(&self, spec: &SabrSpec, u: &[f64], atm: f64) -> (Vec<f64>, Vec<[f64; 3]>) {
        let n = self.strikes.len();
        let mut residuals = vec![0.0; n];
        let mut jacobian = vec![[0.; 3]; n];
        // Both the fitted and held ATM cases fit in one three-lane sweep.
        let x = |j: usize| MultiDirectionForward::variable(u[j], j);
        let theta = match self.atm {
            Atm::Quoted(_) | Atm::Held(_) => [
                MultiDirectionForward::constant(atm),
                x(0).tanh() * RHO_SCALE,
                softplus_forward_value(x(1)),
            ],
            Atm::Fitted => [
                softplus_forward_value(x(0)),
                x(1).tanh() * RHO_SCALE,
                softplus_forward_value(x(2)),
            ],
        };
        let vols = self.vols(spec, theta).ok();
        for (i, (residual, row)) in residuals.iter_mut().zip(&mut jacobian).enumerate() {
            let w = self.weights[i].sqrt();
            if let Some(v) = &vols {
                *residual = w * (v[i].value() - self.quotes[i]);
                for (d, &slope) in row.iter_mut().zip(v[i].first_derivatives()) {
                    *d = w * slope;
                }
            } else {
                // A rejected expansion has a large residual and no slope.
                *residual = 10. * w * self.quotes[i];
            }
        }
        (residuals, jacobian)
    }

    fn residual(&self, spec: &SabrSpec, theta: [f64; 3]) -> Option<Vec<f64>> {
        let mut residual = self.vols::<f64>(spec, theta).ok()?;
        for (v, q) in residual.iter_mut().zip(&self.quotes) {
            *v -= q;
        }
        Some(residual)
    }

    /// The weighted RMS error and the largest absolute error at `theta`.
    /// Reprice only if the derivative pass could not supply residuals.
    fn errors(
        &self,
        spec: &SabrSpec,
        theta: [f64; 3],
        condition: Option<&Condition>,
    ) -> Option<(f64, f64)> {
        let fallback;
        let residual = if let Some(system) = condition {
            &system.residual
        } else {
            fallback = self.residual(spec, theta)?;
            &fallback
        };
        let mut weighted = 0.;
        let mut max = 0.0_f64;
        for (&e, w) in residual.iter().zip(&self.weights) {
            weighted += w * e * e;
            max = max.max(e.abs());
        }
        Some((weighted.sqrt(), max))
    }

    /// The three-point explicit guess off Hagan's small-moneyness expansion
    /// of the Black vol, `σ(K) ≈ σ₀(1 + s₁x + s₂x²)` at `x = ln(K/F)` with
    /// `s₁ = −½(1 − β − ρλ)` and `s₂ = [(1 − β)² + (2 − 3ρ²)λ²]/12`: a
    /// quadratic through the three strikes nearest the forward, solved for
    /// `ρλ` and `λ²`, and `ν = λσ₀`. A slice the expansion cannot read (a
    /// non-positive shifted forward, fewer than three strikes) starts flat.
    fn guess(&self, spec: &SabrSpec) -> [f64; 3] {
        let f = self.forward + spec.shift;
        let mut nearest: Vec<usize> = (0..self.strikes.len()).collect();
        nearest.sort_by(|&a, &b| {
            (self.strikes[a] - self.forward)
                .abs()
                .total_cmp(&(self.strikes[b] - self.forward).abs())
        });
        let flat_atm = self.held().unwrap_or(self.quotes[nearest[0]]);
        let flat = [flat_atm, 0.0, 0.3];
        nearest.truncate(3);
        nearest.sort_by(|&a, &b| self.strikes[a].total_cmp(&self.strikes[b]));
        let shifted = |i: usize| self.strikes[i] + spec.shift;
        if nearest.len() < 3 || f <= 0.0 || nearest.iter().any(|&i| shifted(i) <= 0.0) {
            return flat;
        }
        // The Black-equivalent vol at each strike: a normal vol over the
        // geometric mean of the shifted forward and strike.
        let black = |i: usize| {
            if spec.formula.is_normal() {
                self.quotes[i] / (f * shifted(i)).sqrt()
            } else {
                self.quotes[i]
            }
        };
        let xs: Vec<f64> = nearest.iter().map(|&i| (shifted(i) / f).ln()).collect();
        let ys: Vec<f64> = nearest.iter().map(|&i| black(i)).collect();
        // Newton's divided differences of the quadratic through the three.
        let d01 = (ys[1] - ys[0]) / (xs[1] - xs[0]);
        let d12 = (ys[2] - ys[1]) / (xs[2] - xs[1]);
        let c2 = (d12 - d01) / (xs[2] - xs[0]);
        let c1 = d01 - c2 * (xs[0] + xs[1]);
        let c0 = ys[0] - c1 * xs[0] - c2 * xs[0] * xs[0];
        if c0.is_nan() || c0 <= 0.0 {
            return flat;
        }
        let (s1, s2) = (c1 / c0, c2 / c0);
        let b1 = 1.0 - spec.beta;
        let rho_lambda = 2.0 * s1 + b1;
        let lambda2 = f64::midpoint(12.0 * s2 - b1 * b1, 3.0 * rho_lambda * rho_lambda).max(1e-4);
        let lambda = lambda2.sqrt();
        let rho = (rho_lambda / lambda).clamp(-0.9, 0.9);
        let nu = (lambda * c0).clamp(1e-3, 3.0);
        let atm = if spec.formula.is_normal() { c0 * f } else { c0 };
        [self.held().unwrap_or(atm), rho, nu]
    }

    /// The butterfly check: undiscounted calls on 41 strikes over ±4 ATM
    /// standard deviations, their second strike differences non-negative. The
    /// strikes are spaced in the formula's own domain — arithmetically where
    /// it reads any strike (β = 0), geometrically in the shifted strike
    /// otherwise, at the ATM vol's Black equivalent — so none falls where the
    /// formula is undefined.
    fn butterfly_ok(&self, spec: &SabrSpec, theta: [f64; 3]) -> bool {
        let t = self.expiry.max(1e-12);
        let shifted_forward = self.forward + spec.shift;
        let strikes: [f64; BUTTERFLY_STRIKES] = std::array::from_fn(|i| {
            let z = -4.0 + 0.2 * count_to_f64(i);
            match spec.formula {
                SabrFormula::NormalBetaZero => self.forward + z * theta[0] * t.sqrt(),
                SabrFormula::HaganNormal => {
                    let black = theta[0] / shifted_forward;
                    shifted_forward * (z * black * t.sqrt()).exp() - spec.shift
                }
                SabrFormula::HaganLognormal => {
                    shifted_forward * (z * theta[0] * t.sqrt()).exp() - spec.shift
                }
            }
        });
        let Ok(alpha) = alpha_from_atm(
            spec.formula,
            self.forward,
            theta[0],
            self.expiry,
            spec.beta,
            theta[1],
            theta[2],
            spec.shift,
        ) else {
            return false;
        };
        let params = SabrParams {
            alpha,
            beta: spec.beta,
            rho: theta[1],
            nu: theta[2],
            shift: spec.shift,
        };
        let mut calls = [0.; BUTTERFLY_STRIKES];
        for (slot, &k) in calls.iter_mut().zip(&strikes) {
            let Ok(vol) = sabr_implied_vol(spec.formula, self.forward, k, self.expiry, &params)
            else {
                return false;
            };
            let call = if spec.formula.is_normal() {
                bachelier(self.forward, k, vol, t, OptionKind::Call)
            } else {
                let Ok(c) = black76(
                    self.forward + spec.shift,
                    k + spec.shift,
                    vol,
                    t,
                    OptionKind::Call,
                ) else {
                    return false;
                };
                c
            };
            *slot = call;
        }
        calls.windows(3).zip(strikes.windows(3)).all(|(c, k)| {
            let (h0, h1) = (k[1] - k[0], k[2] - k[1]);
            let second = 2.0 * (c[0] * h1 - c[1] * (h0 + h1) + c[2] * h0) / (h0 * h1 * (h0 + h1));
            second >= -1e-10
        })
    }

    /// The fit: natural parameters, restarts spent, RMS and largest error,
    /// and whether the acceptance bound was met. `None` when no start
    /// converged to a point the expansion reads.
    fn fit(&self, spec: &SabrSpec) -> Option<(Optimum, usize, bool)> {
        let mean_quote = self.quotes.iter().sum::<f64>() / count_to_f64(self.quotes.len());
        let bound = spec.accept * mean_quote;
        let guess = self.guess(spec);
        let atm_held = self.held().unwrap_or(guess[0]);
        let tolerance = SolveTolerance {
            residual: 1e-15 * mean_quote,
            step: 1e-14,
        };
        let mut best: Option<Optimum> = None;
        let mut spent = 0;
        for attempt in 0..=spec.max_restarts {
            let start = if attempt == 0 {
                guess
            } else {
                let h = [2, 3, 5].map(|b| radical_inverse(HALTON_SEED + attempt, b));
                [guess[0] * (0.5 + h[0]), 1.8 * h[1] - 0.9, 0.05 + 1.5 * h[2]]
            };
            spent = attempt;
            let Ok(fitted) = levenberg_marquardt(
                &self.unconstrained(start),
                |u| self.evaluate(spec, u, atm_held),
                tolerance,
                FIT_ITERATION_CAP,
            ) else {
                continue;
            };
            let (theta, condition) = self.polish(spec, self.natural(&fitted.params, atm_held));
            let Some((rms, max)) = self.errors(spec, theta, condition.as_ref()) else {
                continue;
            };
            if best.as_ref().is_none_or(|b| rms < b.rms) {
                best = Some(Optimum {
                    theta,
                    condition,
                    rms,
                    max,
                });
            }
            if rms <= bound {
                break;
            }
        }
        best.map(|fit| {
            let accepted = fit.rms <= bound;
            (fit, spent, accepted)
        })
    }

    /// The free parameters' indices into `(σ_ATM, ρ, ν)`.
    fn free(&self) -> &'static [usize] {
        if self.held().is_some() {
            &[1, 2]
        } else {
            &[0, 1, 2]
        }
    }

    /// Newton on the first-order condition `g = 0` from a converged
    /// Levenberg–Marquardt point: LM stops on a gradient test, a few exact
    /// steps finish what it leaves, so the implicit-function Jacobian reads
    /// a point that is stationary to the last digit. A step that leaves the
    /// parameters' domain or does not shrink the gradient is not taken.
    fn polish(&self, spec: &SabrSpec, mut theta: [f64; 3]) -> ([f64; 3], Option<Condition>) {
        let free = self.free();
        let size = |g: &[f64]| g.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
        let Some(mut here) = self.condition(spec, theta, f64::INFINITY) else {
            return (theta, None);
        };
        for _ in 0..4 {
            let gradient = &here.gradient;
            let Some(inv) = &here.inverse else { break };
            let mut next = theta;
            for (slot, &a) in free.iter().enumerate() {
                next[a] -= inv[slot]
                    .iter()
                    .zip(gradient)
                    .map(|(h, g)| h * g)
                    .sum::<f64>();
            }
            if next == theta || next[0] <= 0.0 || next[1].abs() >= RHO_SCALE || next[2] <= 0.0 {
                break;
            }
            // Judged by the gradient, not the error: this close to the
            // minimum the error's change is below its own rounding.
            match self.condition(spec, next, size(gradient)) {
                Some(there) => {
                    theta = next;
                    here = there;
                }
                _ => break,
            }
        }
        (theta, Some(here))
    }

    /// The first-order condition over the free parameters at `theta`:
    /// `gₐ = Σᵢ wᵢ(σᵢ − qᵢ)∂ₐσᵢ` and its exact slope
    /// `Aₐ_b = Σᵢ wᵢ(∂ₐσᵢ∂_bσᵢ + (σᵢ − qᵢ)∂ₐ∂_bσᵢ)`.
    fn condition(&self, spec: &SabrSpec, theta: [f64; 3], limit: f64) -> Option<Condition> {
        let n = self.strikes.len();
        // All six directions share one output buffer and one passive root.
        let mut seed = None;
        let mut along =
            |direction: [f64; 3], out: &mut Vec<SecondOrderForward<f64>>| -> Option<()> {
                self.vols_into(
                    spec,
                    [0, 1, 2]
                        .map(|j| SecondOrderForward::with_derivatives(theta[j], direction[j], 0.0)),
                    out,
                    &mut seed,
                )
                .ok()
            };
        let unit = |a: usize| [0, 1, 2].map(|j| f64::from(u8::from(j == a)));
        let mut first = vec![[0.; 3]; n];
        let mut second = vec![[[0.; 3]; 3]; n];
        let mut pass = Vec::with_capacity(n);
        for a in 0..3 {
            along(unit(a), &mut pass)?;
            for (i, v) in pass.iter().enumerate() {
                first[i][a] = v.first_derivative();
                second[i][a][a] = v.second_derivative();
            }
        }
        // Every direction carries the same primal, including the final
        // diagonal. Reject a non-improving polish step before paying for
        // three mixed directions or inverting its Hessian.
        let residual: Vec<_> = pass
            .iter()
            .zip(&self.quotes)
            .map(|(v, q)| v.value() - q)
            .collect();
        let free = self.free();
        let gradient: Vec<f64> = free
            .iter()
            .map(|&a| {
                (0..n)
                    .map(|i| self.weights[i] * residual[i] * first[i][a])
                    .sum()
            })
            .collect();
        if gradient.iter().any(|g| !g.is_finite() || g.abs() >= limit) {
            return None;
        }
        for a in 0..3 {
            for b in a + 1..3 {
                along([0, 1, 2].map(|j| unit(a)[j] + unit(b)[j]), &mut pass)?;
                for i in 0..n {
                    let mixed =
                        0.5 * (pass[i].second_derivative() - second[i][a][a] - second[i][b][b]);
                    second[i][a][b] = mixed;
                    second[i][b][a] = mixed;
                }
            }
        }
        let slope = |a: usize, b: usize| {
            (0..n)
                .map(|i| {
                    self.weights[i] * (first[i][a] * first[i][b] + residual[i] * second[i][a][b])
                })
                .sum()
        };
        let hessian: Vec<Vec<f64>> = free
            .iter()
            .map(|&a| free.iter().map(|&b| slope(a, b)).collect())
            .collect();
        let through_atm = if self.held().is_some() {
            free.iter().map(|&a| slope(a, 0)).collect()
        } else {
            Vec::new()
        };
        Some(Condition {
            gradient,
            inverse: inverse(&hessian),
            through_atm,
            residual,
            first,
        })
    }

    /// `d(σ_ATM, ρ, ν)/d(quote)` on the converged slice, by the implicit
    /// function theorem on the first-order condition over the free
    /// parameters, the weights held.
    ///
    /// With `gₐ = Σᵢ wᵢ(σᵢ − qᵢ)∂ₐσᵢ = 0` over the free `a`, and
    /// `Aₐ_b = Σᵢ wᵢ(∂ₐσᵢ∂_bσᵢ + (σᵢ − qᵢ)∂ₐ∂_bσᵢ)` its slope in every `θ_b`:
    /// a quote moves `g` by `−w_q∂ₐσ_q` directly and, where it is the held
    /// ATM vol, by `Aₐ₀` through σ_ATM; the free parameters answer with
    /// `−A_ff⁻¹` of that. A quote also moves the weights, its own vega being
    /// read at it, which moves `g` by `Σᵢ ∂wᵢ/∂q·(σᵢ − qᵢ)∂ₐσᵢ`. With that and
    /// the residual-curvature term kept the result is exact off a perfect
    /// fit — it is what bumping a quote and refitting converges to.
    ///
    /// Each row is against the grid's own quote: the restatement's slope is
    /// applied last. Beside the rows comes the response to a σ_ATM held from
    /// an ATM matrix, `d(σ_ATM, ρ, ν)/dσ_ATM`, zero where σ_ATM is fitted.
    fn quote_jacobian(
        &self,
        spec: &SabrSpec,
        condition: Option<&Condition>,
    ) -> (Vec<[f64; 3]>, [f64; 3]) {
        let n = self.strikes.len();
        let Some(Condition {
            gradient,
            inverse: Some(inv),
            through_atm,
            residual,
            first: d1,
        }) = condition
        else {
            return (vec![[0.; 3]; n], [0.; 3]);
        };
        let free = self.free();
        let answer = |moved: &[f64], out: &mut [f64; 3]| {
            for (slot, &a) in free.iter().enumerate() {
                out[a] = -inv[slot].iter().zip(moved).map(|(h, m)| h * m).sum::<f64>();
            }
        };
        let mut held = [0.0; 3];
        if self.held().is_some() {
            held[0] = 1.0;
            answer(through_atm, &mut held);
        }
        // Unit weights have zero slope. Normalized vegas vary with their quotes:
        // `∂wᵢ/∂q = (δᵢ_q − wᵢ)·v′_q / V`.
        let weight_slope = |q: usize| {
            self.raw_weight(
                q,
                FirstOrderForward::with_derivative(self.quotes[q], 1.0),
                spec,
            )
            .first_derivative()
        };
        let rows = (0..n)
            .map(|q| {
                let dv = weight_slope(q) / self.total_weight;
                let mut moved = [0.; 3];
                for (slot, &a) in free.iter().enumerate() {
                    let held = if self.atm == Atm::Quoted(q) {
                        through_atm[slot]
                    } else {
                        0.0
                    };
                    // The normalized-weight sum is the gradient already
                    // computed at this iterate. Only quote q contributes
                    // the Kronecker delta term.
                    let reweighted = dv * (residual[q] * d1[q][a] - gradient[slot]);
                    moved[slot] = held + reweighted - self.weights[q] * d1[q][a];
                }
                let mut out = [0.0; 3];
                if self.atm == Atm::Quoted(q) {
                    out[0] = 1.0;
                }
                answer(&moved, &mut out);
                out.map(|v| v * self.slopes[q])
            })
            .collect();
        (rows, held)
    }
}

/// A Bachelier vol implying the undiscounted Bachelier call `price`, by
/// bisection on its monotone vega.
fn bachelier_implied_vol(price: f64, forward: f64, strike: f64, t: f64) -> Option<f64> {
    let intrinsic = (forward - strike).max(0.0);
    if price.is_nan() || price <= intrinsic || t <= 0.0 {
        return None;
    }
    let call = |v: f64| bachelier(forward, strike, v, t, OptionKind::Call);
    let (mut lo, mut hi) = (0.0, 0.01);
    while call(hi) < price {
        hi *= 2.0;
        if hi > 1e3 {
            return None;
        }
    }
    for _ in 0..200 {
        let mid = f64::midpoint(lo, hi);
        if call(mid) < price {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(f64::midpoint(lo, hi))
}

/// The undiscounted vega of a call at `vol` quoted in `convention` — the
/// lognormal side read at `shift` — in mode `R`.
fn vega_of<R: Scalar>(
    convention: VolConvention,
    forward: f64,
    strike: f64,
    vol: R,
    t: f64,
    shift: f64,
) -> R {
    let t = t.max(1e-12);
    let sd = vol * t.sqrt();
    let root_t = t.sqrt() / (2.0 * std::f64::consts::PI).sqrt();
    match convention {
        VolConvention::Normal => {
            let d = R::from(forward - strike) / sd;
            (d * d * -0.5).exponential() * root_t
        }
        VolConvention::Lognormal => {
            let (f, k) = (forward + shift, strike + shift);
            let d1 = (R::from((f / k).ln()) + sd * sd * 0.5) / sd;
            (d1 * d1 * -0.5).exponential() * (f * root_t)
        }
    }
}

/// A quote in convention `from` restated in the spec's, by repricing a call
/// at the slice forward — the lognormal side read at the spec's shift — and
/// the restatement's slope in the quote: the ratio of the two vegas, since the
/// price is held.
fn restate(
    vol: f64,
    from: VolConvention,
    spec: &SabrSpec,
    forward: f64,
    strike: f64,
    t: f64,
) -> Option<(f64, f64)> {
    let to = spec.convention();
    if from == to {
        return Some((vol, 1.0));
    }
    let (f, k) = (forward + spec.shift, strike + spec.shift);
    let restated = match from {
        VolConvention::Normal => {
            let price = bachelier(forward, strike, vol, t, OptionKind::Call);
            black76_implied_vol(price, f, k, t, OptionKind::Call)
        }
        VolConvention::Lognormal => {
            let price = black76(f, k, vol, t, OptionKind::Call).ok()?;
            bachelier_implied_vol(price, forward, strike, t)
        }
    }?;
    let slope = vega_of(from, forward, strike, vol, t, spec.shift)
        / vega_of(to, forward, strike, restated, t, spec.shift);
    slope.is_finite().then_some((restated, slope))
}

/// One fitted cube node: its diagnostics, its parameters, its rows against
/// the cube's quotes, and its response to a σ_ATM held from an ATM matrix.
struct FittedNode {
    fit: SabrSliceFit,
    theta: [f64; 3],
    rows: Vec<(QuoteRef, [f64; 3])>,
    held: [f64; 3],
}

/// Checks `forwards` has one row per expiry and one value per tenor.
fn check_shape(
    forwards: &[Vec<f64>],
    grid: &RateVolSurface,
    what: &str,
) -> Result<(), SabrCalibrationError> {
    if forwards.len() != grid.expiries().len()
        || forwards.iter().any(|r| r.len() != grid.tenors().len())
    {
        return Err(SabrCalibrationError::Grid(format!(
            "the {what} forwards need one row per grid expiry and one value per grid tenor"
        )));
    }
    Ok(())
}

/// Fits every node of the smiled `cube`, σ_ATM held where `held` gives one.
fn fit_cube(
    cube: &RateVolSurface,
    forwards: &[Vec<f64>],
    spec: &SabrSpec,
    held: impl Fn(usize, usize) -> Option<f64>,
) -> Result<Vec<FittedNode>, SabrCalibrationError> {
    let Some(coordinates) = cube.strikes() else {
        return Err(SabrCalibrationError::Grid(
            "a SABR fit needs a grid that quotes a smile".to_owned(),
        ));
    };
    check_shape(forwards, cube, "cube")?;
    let (expiries, tenors) = (cube.expiries(), cube.tenors());
    let mut fitted = Vec::with_capacity(expiries.len() * tenors.len());
    for (e, &expiry) in expiries.iter().enumerate() {
        for (j, &tenor) in tenors.iter().enumerate() {
            let node = e * tenors.len() + j;
            let forward = forwards[e][j];
            let slice_error = |detail: String| SabrCalibrationError::Slice {
                expiry,
                tenor,
                detail,
            };
            let slice = Slice::read(cube, node, expiry, tenor, forward, held(e, j), spec)?;
            let (
                Optimum {
                    theta,
                    condition,
                    rms: rms_error,
                    max: max_error,
                },
                restarts,
                accepted,
            ) = slice.fit(spec).ok_or_else(|| {
                slice_error("no start converged where the formula reads".to_owned())
            })?;
            let alpha = alpha_from_atm(
                spec.formula,
                forward,
                theta[0],
                expiry,
                spec.beta,
                theta[1],
                theta[2],
                spec.shift,
            )
            .map_err(|e| slice_error(e.to_string()))?;
            let (jacobian, held_response) = slice.quote_jacobian(spec, condition.as_ref());
            let rows = coordinates
                .iter()
                .zip(jacobian)
                .map(|(&k, row)| {
                    let quote = QuoteRef {
                        expiry,
                        tenor,
                        coordinate: Some(k),
                    };
                    (quote, row)
                })
                .collect();
            fitted.push(FittedNode {
                fit: SabrSliceFit {
                    expiry,
                    tenor,
                    forward,
                    atm_vol: theta[0],
                    rho: theta[1],
                    nu: theta[2],
                    alpha,
                    atm_quoted: slice.held().is_some(),
                    rms_error,
                    max_error,
                    restarts,
                    accepted,
                    butterfly_ok: slice.butterfly_ok(spec, theta),
                },
                theta,
                rows,
                held: held_response,
            });
        }
    }
    Ok(fitted)
}

/// Fits SABR to every (expiry, tenor) node of the smiled `grid`, each slice at
/// its forward — `forwards[expiry][tenor]`, one row per grid expiry and one
/// value per grid tenor. A slice whose grid quotes the forward itself holds
/// σ_ATM at that quote; any other fits it with ρ and ν.
///
/// A slice that meets no acceptance bound within its restarts is still
/// returned, at its best fit, with [`SabrSliceFit::accepted`] false: the
/// caller reads the diagnostics and decides.
///
/// # Errors
/// [`SabrCalibrationError::Grid`] for a grid without a strike axis, forwards
/// not shaped like the grid, or a quote that cannot be restated in the spec's
/// convention; [`SabrCalibrationError::Slice`] for a slice with fewer quotes
/// than free parameters, or one with no start the expansion reads.
pub fn calibrate_sabr(
    grid: &RateVolSurface,
    forwards: &[Vec<f64>],
    spec: &SabrSpec,
) -> Result<SabrFit, SabrCalibrationError> {
    let fitted = fit_cube(grid, forwards, spec, |_, _| None)?;
    let (expiries, tenors) = (grid.expiries(), grid.tenors());
    let block = |k: usize| -> Vec<Vec<f64>> {
        fitted
            .chunks(tenors.len())
            .map(|row| row.iter().map(|n| n.theta[k]).collect())
            .collect()
    };
    let records = fitted
        .iter()
        .enumerate()
        .map(|(node, n)| SabrSliceRecord {
            node,
            quotes: n.rows.clone(),
        })
        .collect();
    let surface = SabrVolSurface::new(crate::SabrVolSurfaceTerms {
        expiries: expiries.to_vec(),
        tenors: tenors.to_vec(),
        formula: spec.formula,
        beta: spec.beta,
        shift: spec.shift,
        atm_vols: &block(0),
        rhos: &block(1),
        nus: &block(2),
    })
    .map_err(|e| SabrCalibrationError::Grid(e.to_string()))?
    .with_fit(Arc::new(SabrFitRecord { slices: records }));
    let surface = if spec.interpolate_alpha {
        surface
            .with_alpha_interpolation(forwards)
            .map_err(|e| SabrCalibrationError::Grid(e.to_string()))?
    } else {
        surface
    };
    Ok(SabrFit {
        surface,
        slices: fitted.into_iter().map(|n| n.fit).collect(),
    })
}

/// An ATM matrix's quotes restated in the spec's convention at their
/// forwards, node order, each with its restatement's slope.
fn restate_matrix(
    atm: &RateVolSurface,
    forwards: &[Vec<f64>],
    spec: &SabrSpec,
) -> Result<Vec<(f64, f64)>, SabrCalibrationError> {
    let (expiries, tenors) = (atm.expiries(), atm.tenors());
    let mut restated = Vec::with_capacity(expiries.len() * tenors.len());
    for (e, &expiry) in expiries.iter().enumerate() {
        for (j, &tenor) in tenors.iter().enumerate() {
            let f = forwards[e][j];
            let quote = atm.parameters()[e * tenors.len() + j];
            restated.push(restate(quote, atm.convention(), spec, f, f, expiry).ok_or_else(|| {
                SabrCalibrationError::Grid(format!(
                    "the ATM quote at {expiry}y x {tenor}y cannot be restated in the {} convention",
                    spec.formula.code()
                ))
            })?);
        }
    }
    Ok(restated)
}

/// Fits SABR on a dense ATM matrix with a sparse smile cube. σ_ATM comes from `atm` at every one of its nodes; ρ
/// and ν are fitted at the cube's nodes with σ_ATM held at the matrix's quote
/// there, and read onto the matrix's nodes bilinearly, flat beyond the cube's
/// edges — the surface's own read rule. The surface lives on the matrix's
/// nodes; its fit record maps each node onto the matrix quotes and the cube
/// quotes its parameters depend on.
///
/// Every cube node must be a matrix node, so σ_ATM at a cube node is a quote
/// rather than an interpolation of quotes.
///
/// # Errors
/// [`SabrCalibrationError::Grid`] for a matrix carrying a smile, a cube node
/// the matrix does not quote, or forwards not shaped like their grid;
/// otherwise as [`calibrate_sabr`].
pub fn calibrate_sabr_with_atm(
    atm: &RateVolSurface,
    atm_forwards: &[Vec<f64>],
    cube: &RateVolSurface,
    cube_forwards: &[Vec<f64>],
    spec: &SabrSpec,
) -> Result<SabrFit, SabrCalibrationError> {
    use crate::marketdata::rate_vol::years_basis_points;
    use crate::marketdata::sabr::bracket;
    if atm.strikes().is_some() {
        return Err(SabrCalibrationError::Grid(
            "the ATM matrix of a SABR fit quotes no smile".to_owned(),
        ));
    }
    check_shape(atm_forwards, atm, "ATM")?;
    let (expiries, tenors) = (atm.expiries(), atm.tenors());
    let restated = restate_matrix(atm, atm_forwards, spec)?;
    let on_matrix = |axis: &[f64], x: f64| {
        axis.iter()
            .position(|&a| years_basis_points(a) == years_basis_points(x))
    };
    let mut node_of = Vec::new();
    for &expiry in cube.expiries() {
        for &tenor in cube.tenors() {
            let (Some(e), Some(j)) = (on_matrix(expiries, expiry), on_matrix(tenors, tenor)) else {
                return Err(SabrCalibrationError::Grid(format!(
                    "the cube node {expiry}y x {tenor}y is not a node of the ATM matrix"
                )));
            };
            node_of.push(e * tenors.len() + j);
        }
    }
    let width = cube.tenors().len();
    let fitted = fit_cube(cube, cube_forwards, spec, |e, j| {
        Some(restated[node_of[e * width + j]].0)
    })?;

    let mut blocks = [(); 3].map(|()| vec![vec![0.0; tenors.len()]; expiries.len()]);
    let mut records = Vec::with_capacity(expiries.len() * tenors.len());
    for (e, &expiry) in expiries.iter().enumerate() {
        for (j, &tenor) in tenors.iter().enumerate() {
            let node = e * tenors.len() + j;
            let mut record = SabrSliceRecord {
                node,
                quotes: Vec::new(),
            };
            let own = QuoteRef {
                expiry,
                tenor,
                coordinate: None,
            };
            blocks[0][e][j] = restated[node].0;
            record.add(own, [restated[node].1, 0.0, 0.0]);
            let (el, eh, ew) = bracket(cube.expiries(), expiry);
            let (tl, th, tw) = bracket(cube.tenors(), tenor);
            for (ce, we) in [(el, 1.0 - ew), (eh, ew)] {
                for (ct, wt) in [(tl, 1.0 - tw), (th, tw)] {
                    let w = we * wt;
                    if w == 0.0 {
                        continue;
                    }
                    let corner = &fitted[ce * width + ct];
                    blocks[1][e][j] += w * corner.theta[1];
                    blocks[2][e][j] += w * corner.theta[2];
                    for (quote, row) in &corner.rows {
                        record.add(*quote, [0.0, w * row[1], w * row[2]]);
                    }
                    let held_at = node_of[ce * width + ct];
                    let matrix_quote = QuoteRef {
                        expiry: expiries[held_at / tenors.len()],
                        tenor: tenors[held_at % tenors.len()],
                        coordinate: None,
                    };
                    let slope = restated[held_at].1;
                    record.add(
                        matrix_quote,
                        [0.0, w * corner.held[1] * slope, w * corner.held[2] * slope],
                    );
                }
            }
            records.push(record);
        }
    }
    let [atm_block, rho_block, nu_block] = blocks;
    let surface = SabrVolSurface::new(crate::SabrVolSurfaceTerms {
        expiries: expiries.to_vec(),
        tenors: tenors.to_vec(),
        formula: spec.formula,
        beta: spec.beta,
        shift: spec.shift,
        atm_vols: &atm_block,
        rhos: &rho_block,
        nus: &nu_block,
    })
    .map_err(|e| SabrCalibrationError::Grid(e.to_string()))?
    .with_fit(Arc::new(SabrFitRecord { slices: records }));
    let surface = if spec.interpolate_alpha {
        surface
            .with_alpha_interpolation(atm_forwards)
            .map_err(|e| SabrCalibrationError::Grid(e.to_string()))?
    } else {
        surface
    };
    Ok(SabrFit {
        surface,
        slices: fitted.into_iter().map(|n| n.fit).collect(),
    })
}

// --- forwards ------------------------------------------------------------------

/// The forward swap rate at each (expiry, tenor): the par rate on `market` of
/// the swap `template` drafts starting `expiry` after spot and running
/// `tenor` — the underlying a European swaption on that node exercises into.
/// One row per expiry, one value per tenor: the shape [`calibrate_sabr`]
/// reads.
///
/// # Errors
/// [`PricingError::Curve`] for a template that builds no swap or a swap that
/// cannot be dated; otherwise what the par-rate reading refuses with.
pub fn swaption_forwards(
    market: &MarketContext,
    template: &AnyTemplate,
    expiries: &[Period],
    tenors: &[Period],
) -> Result<Vec<Vec<f64>>, PricingError> {
    let index = swap_index_code(template).ok_or(CurveError::NotASwapTemplate {
        family: template.family(),
    })?;
    let as_of = market.reference_date();
    expiries
        .iter()
        .map(|&expiry| {
            tenors
                .iter()
                .map(|&tenor| {
                    let forward = ForwardTenor::forward(expiry, tenor);
                    swap_builder_on_tenor(as_of, forward, template, &index)?
                        .with_fixed_rate(0.0)
                        .build()?
                        .par_rate(market)
                })
                .collect()
        })
        .collect()
}

/// The caplet expiries and forwards on `market` of the cap on `index` from
/// `effective` to `termination` — the caplets [`strip_caplet_vols`] strips,
/// filtered as its nodes are (one per caplet still to fix, a repeated expiry
/// dropped), so the rows line up with the surface it strips. The forwards
/// come one per row, the shape [`calibrate_sabr`] reads off a one-tenor cap
/// surface.
///
/// [`strip_caplet_vols`]: crate::calibration::strip_caplet_vols
///
/// # Errors
/// [`PricingError::UnsupportedForProduct`] for a cap that cannot be built
/// (or, excluding its first caplet, has none left); otherwise what resolving
/// its curves refuses with.
pub fn caplet_forwards(
    market: &MarketContext,
    index: &IborIndex,
    effective: Date,
    termination: Date,
    first_caplet_excluded: bool,
) -> Result<(Vec<f64>, Vec<Vec<f64>>), PricingError> {
    let refusal = || PricingError::UnsupportedForProduct {
        entry_point: "caplet_forwards over a cap that cannot be built",
        product: "InterestRateCapFloor",
    };
    let mut cap =
        InterestRateCapFloor::new(index, effective, termination, 1.0, 0.0, CapFloorKind::Cap)
            .map_err(|_| refusal())?;
    if first_caplet_excluded {
        cap = cap.without_first_caplet().map_err(|_| refusal())?;
    }
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let factors = RiskFactors::discounted_by(&cap.collateral).projecting(&cap.index);
    let resolved = view.resolve(&factors)?;
    let mut expiries: Vec<f64> = Vec::new();
    let mut forwards = Vec::new();
    for c in cap.caplets(&resolved)? {
        if c.expiry_years <= 0.0 || expiries.last().is_some_and(|last| c.expiry_years <= *last) {
            continue;
        }
        expiries.push(c.expiry_years);
        forwards.push(vec![c.forward]);
    }
    Ok((expiries, forwards))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reference smile: F 0.039, T 1, α 0.3, β 0.6,
    /// ρ 0.01, ν 0.02, at 31 strikes from 0.03 to 0.09.
    fn exact_smile(vols: impl Fn(usize, f64) -> f64) -> (RateVolSurface, f64) {
        let f = 0.039;
        let p = SabrParams {
            alpha: 0.3,
            beta: 0.6,
            rho: 0.01,
            nu: 0.02,
            shift: 0.0,
        };
        let strikes: Vec<f64> = (0..31).map(|i| 0.03 + 0.002 * count_to_f64(i)).collect();
        let quotes: Vec<f64> = strikes
            .iter()
            .enumerate()
            .map(|(i, &k)| {
                vols(
                    i,
                    sabr_implied_vol(SabrFormula::HaganLognormal, f, k, 1.0, &p).unwrap(),
                )
            })
            .collect();
        let grid = RateVolSurface::cube(
            vec![1.0],
            vec![1.0],
            strikes,
            &[vec![quotes]],
            VolConvention::Lognormal,
        )
        .unwrap();
        (grid, f)
    }

    #[test]
    fn cached_strikes_and_forward_jacobians_match_independent_repricing() {
        for (formula, f, shift, beta, atm) in [
            (SabrFormula::HaganLognormal, -0.005, 0.04, 0.6, 0.21),
            (SabrFormula::HaganNormal, 0.025, 0.01, 0.5, 0.008),
            (SabrFormula::NormalBetaZero, -0.005, 0., 0., 0.008),
        ] {
            let spec = SabrSpec::new(formula, beta, shift).unwrap();
            for held in [None, Some(atm)] {
                let strikes = vec![f - 0.01, f - 0.003, f + 0.002, f + 0.012];
                let grid = RateVolSurface::smile(
                    vec![2.],
                    0.5,
                    strikes,
                    &[vec![atm; 4]],
                    spec.convention(),
                )
                .unwrap();
                let slice = Slice::read(&grid, 0, 2., 0.5, f, held, &spec).unwrap();
                let u = slice.unconstrained([atm, -0.25, 0.4]);
                let (residuals, jacobian) = slice.evaluate(&spec, &u, atm);
                for (i, &strike) in slice.strikes.iter().enumerate() {
                    let value = |x: &[f64]| {
                        let [level, rho, nu] = slice.natural(x, atm);
                        let alpha =
                            alpha_from_atm(formula, f, level, 2., beta, rho, nu, shift).unwrap();
                        let p = SabrParams {
                            alpha,
                            beta,
                            rho,
                            nu,
                            shift,
                        };
                        let v = sabr_implied_vol(formula, f, strike, 2., &p).unwrap();
                        (v - atm) * slice.weights[i].sqrt()
                    };
                    assert!((residuals[i] - value(&u)).abs() < 1e-14);
                    for j in 0..u.len() {
                        let mut bumped = u.clone();
                        bumped[j] += 1e-5;
                        let up = value(&bumped);
                        bumped[j] -= 2e-5;
                        let derivative = (up - value(&bumped)) / 2e-5;
                        assert!((jacobian[i][j] - derivative).abs() < 1e-9);
                    }
                }
            }
        }
    }

    #[test]
    fn an_exact_smile_round_trips() {
        let (grid, f) = exact_smile(|_, v| v);
        let spec = SabrSpec::new(SabrFormula::HaganLognormal, 0.6, 0.0).unwrap();
        let fit = calibrate_sabr(&grid, &[vec![f]], &spec).unwrap();
        let s = &fit.slices[0];
        assert!(!s.atm_quoted, "0.039 is not a quoted strike");
        assert!(s.accepted && s.butterfly_ok, "{s:?}");
        assert!((s.rho - 0.01).abs() < 1e-7, "rho {}", s.rho);
        assert!((s.nu - 0.02).abs() < 1e-7, "nu {}", s.nu);
        assert!((s.alpha - 0.3).abs() < 1e-8, "alpha {}", s.alpha);
        assert!(s.rms_error < 1e-12, "{s:?}");
    }

    #[test]
    fn beta_is_checked() {
        assert!(matches!(
            SabrSpec::new(SabrFormula::HaganLognormal, 1.2, 0.0),
            Err(SabrCalibrationError::Spec(_))
        ));
        assert!(matches!(
            SabrSpec::new(SabrFormula::HaganNormal, 0.5, f64::NAN),
            Err(SabrCalibrationError::Spec(_))
        ));
    }

    #[test]
    fn a_flat_grid_is_refused() {
        let grid =
            RateVolSurface::new(vec![1.0], vec![1.0], &[vec![0.2]], VolConvention::Lognormal);
        let spec = SabrSpec::new(SabrFormula::HaganLognormal, 0.5, 0.0).unwrap();
        assert!(matches!(
            calibrate_sabr(&grid.unwrap(), &[vec![0.03]], &spec),
            Err(SabrCalibrationError::Grid(_))
        ));
    }

    /// A normal spread cube quoting the forward, at a shift: the ATM quote is
    /// held and ρ, ν are fitted.
    fn spread_cube() -> (RateVolSurface, f64, f64, Vec<f64>) {
        let f = 0.025;
        let atm = 0.0085;
        let (rho, nu) = (-0.3, 0.45);
        let alpha =
            alpha_from_atm(SabrFormula::HaganNormal, f, atm, 2.0, 0.5, rho, nu, 0.01).unwrap();
        let p = SabrParams {
            alpha,
            beta: 0.5,
            rho,
            nu,
            shift: 0.01,
        };
        let spreads = vec![-0.01, -0.005, 0.0, 0.005, 0.01, 0.02];
        let vols: Vec<f64> = spreads
            .iter()
            .map(|&s| sabr_implied_vol(SabrFormula::HaganNormal, f, f + s, 2.0, &p).unwrap())
            .collect();
        let grid = RateVolSurface::cube(
            vec![2.0],
            vec![5.0],
            spreads.clone(),
            &[vec![vols.clone()]],
            VolConvention::Normal,
        )
        .unwrap()
        .over_the_forward();
        (grid, f, atm, vols)
    }

    #[test]
    fn a_quoted_atm_is_held() {
        let (grid, f, _, vols) = spread_cube();
        let spec = SabrSpec::new(SabrFormula::HaganNormal, 0.5, 0.01).unwrap();
        let fit = calibrate_sabr(&grid, &[vec![f]], &spec).unwrap();
        let s = &fit.slices[0];
        assert!(s.atm_quoted && s.accepted, "{s:?}");
        assert_eq!(s.atm_vol, vols[2], "the zero-spread quote is held exactly");
        assert!(
            (s.rho + 0.3).abs() < 1e-7 && (s.nu - 0.45).abs() < 1e-7,
            "{s:?}"
        );
        let record = fit.surface.fit().unwrap().slice(0).unwrap();
        assert_eq!(
            record.quotes[2].1[0], 1.0,
            "σ_ATM moves one-for-one with its quote"
        );
        assert_eq!(record.quotes[0].1[0], 0.0, "and with no other");
    }

    /// The same smile read in the lognormal convention is restated, by
    /// repricing, before it is fitted.
    #[test]
    fn a_lognormal_grid_restates_into_a_normal_fit() {
        let (grid, f, atm, normal) = spread_cube();
        let t = 2.0;
        let shift = 0.01;
        let lognormal: Vec<f64> = grid
            .strikes()
            .unwrap()
            .iter()
            .zip(&normal)
            .map(|(&s, &v)| {
                let price = bachelier(f, f + s, v, t, OptionKind::Call);
                black76_implied_vol(price, f + shift, f + s + shift, t, OptionKind::Call).unwrap()
            })
            .collect();
        let lognormal_grid = RateVolSurface::cube(
            vec![2.0],
            vec![5.0],
            grid.strikes().unwrap().to_vec(),
            &[vec![lognormal]],
            VolConvention::Lognormal,
        )
        .unwrap()
        .over_the_forward();
        let spec = SabrSpec::new(SabrFormula::HaganNormal, 0.5, shift).unwrap();
        let s = calibrate_sabr(&lognormal_grid, &[vec![f]], &spec)
            .unwrap()
            .slices[0]
            .clone();
        assert!((s.atm_vol - atm).abs() < 1e-10, "{s:?}");
        assert!(
            (s.rho + 0.3).abs() < 1e-6 && (s.nu - 0.45).abs() < 1e-6,
            "{s:?}"
        );
    }

    /// On a grid quoted in the other convention the Jacobian is against the
    /// grid's own quotes, not their restatements.
    #[test]
    fn the_quote_jacobian_reads_through_a_restatement() {
        let (normal, f, _, _) = spread_cube();
        let (t, shift) = (2.0, 0.01);
        let lognormal = |bump: Option<(usize, f64)>| {
            let mut vols: Vec<f64> = normal
                .strikes()
                .unwrap()
                .iter()
                .zip(normal.parameters())
                .map(|(&s, &v)| {
                    let price = bachelier(f, f + s, v, t, OptionKind::Call);
                    black76_implied_vol(price, f + shift, f + s + shift, t, OptionKind::Call)
                        .unwrap()
                })
                .collect();
            if let Some((q, h)) = bump {
                vols[q] += h;
            }
            RateVolSurface::cube(
                vec![2.0],
                vec![5.0],
                normal.strikes().unwrap().to_vec(),
                &[vec![vols]],
                VolConvention::Lognormal,
            )
            .unwrap()
            .over_the_forward()
        };
        let spec = SabrSpec::new(SabrFormula::HaganNormal, 0.5, shift)
            .unwrap()
            .with_accept(0.0)
            .with_max_restarts(0);
        let fit = calibrate_sabr(&lognormal(None), &[vec![f]], &spec).unwrap();
        let record = fit.surface.fit().unwrap().slice(0).unwrap().clone();
        let theta = |bump| {
            let s = calibrate_sabr(&lognormal(Some(bump)), &[vec![f]], &spec)
                .unwrap()
                .slices[0]
                .clone();
            [s.atm_vol, s.rho, s.nu]
        };
        let h = 1e-6;
        for q in [0, 2, 5] {
            let (up, down) = (theta((q, h)), theta((q, -h)));
            for k in 0..3 {
                let fd = (up[k] - down[k]) / (2.0 * h);
                let ift = record.quotes[q].1[k];
                assert!(
                    (ift - fd).abs() <= 1e-5 * fd.abs().max(1e-3),
                    "quote {q}, parameter {k}: IFT {ift} vs refit {fd}"
                );
            }
        }
    }

    /// The implicit-function quote Jacobian agrees with bumping one quote and
    /// refitting, on a smile SABR does not fit exactly.
    #[test]
    fn the_quote_jacobian_agrees_with_refitting() {
        let noise = |i: usize, v: f64| v * (1.0 + 2e-3 * (count_to_f64(i) * 0.7).sin());
        let (grid, f) = exact_smile(noise);
        let spec = SabrSpec::new(SabrFormula::HaganLognormal, 0.6, 0.0)
            .unwrap()
            .with_accept(0.0)
            .with_max_restarts(0);
        let fit = calibrate_sabr(&grid, &[vec![f]], &spec).unwrap();
        let record = fit.surface.fit().unwrap().slice(0).unwrap().clone();
        let quotes = grid.parameters().to_vec();
        let refit = |q: usize, d: f64| {
            let mut v = quotes.clone();
            v[q] += d;
            let g = RateVolSurface::cube(
                vec![1.0],
                vec![1.0],
                grid.strikes().unwrap().to_vec(),
                &[vec![v]],
                VolConvention::Lognormal,
            )
            .unwrap();
            let s = calibrate_sabr(&g, &[vec![f]], &spec).unwrap().slices[0].clone();
            [s.atm_vol, s.rho, s.nu]
        };
        // Truncation falls as h², the refit's last-digit noise rises as 1/h.
        let h = 1e-6;
        for q in [3, 15, 27] {
            let (up, down) = (refit(q, h), refit(q, -h));
            for k in 0..3 {
                let fd = (up[k] - down[k]) / (2.0 * h);
                let ift = record.quotes[q].1[k];
                assert!(
                    (ift - fd).abs() <= 1e-6 * fd.abs().max(1e-3),
                    "quote {q}, parameter {k}: IFT {ift} vs refit {fd}"
                );
            }
        }
    }

    /// Hagan's expansion is known to imply a negative density at low strikes
    /// for a long expiry and a large vol of vol; the check sees it.
    #[test]
    fn the_butterfly_check_sees_a_negative_density() {
        let slice = |expiry: f64| Slice {
            expiry,
            forward: 0.02,
            strikes: vec![0.02],
            terms: Vec::new(),
            quotes: vec![0.3],
            weights: vec![1.0],
            total_weight: 1.,
            slopes: vec![1.0],
            atm: Atm::Fitted,
        };
        let spec = SabrSpec::new(SabrFormula::HaganLognormal, 0.5, 0.0).unwrap();
        let theta = [0.3, -0.6, 1.0];
        assert!(slice(0.5).butterfly_ok(&spec, theta));
        assert!(!slice(20.0).butterfly_ok(&spec, theta));
    }

    #[test]
    fn the_guess_is_close_on_an_exact_smile() {
        let (grid, f) = exact_smile(|_, v| v);
        let spec = SabrSpec::new(SabrFormula::HaganLognormal, 0.6, 0.0).unwrap();
        let fit = calibrate_sabr(&grid, &[vec![f]], &spec).unwrap();
        assert_eq!(
            fit.slices[0].restarts, 0,
            "the explicit guess converges unaided"
        );
    }
}
