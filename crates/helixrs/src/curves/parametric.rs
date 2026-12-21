//! Parametric discount curves: a smooth shape with a handful of parameters.
//!
//! The pillar families elsewhere in this set fit **exactly** — one parameter
//! per quoted instrument, and every quote reprices. That is the right tool for
//! a handful of on-the-runs and the wrong one for a government curve, where
//! fifty bonds and four parameters wanted means an exact fit interpolates the
//! noise.
//!
//! These forms are the other tool. They are **smoothers**: they will not
//! reprice their inputs, and the fit that produces them reports by how much
//! (see [`curves::fit`](super::fit)). Reach for the calibration ladder when
//! exactness matters.
//!
//! Every parameter here is a free one, so a curve carrying one of these
//! families reports its sensitivities on that family's own axis, and a fit can
//! **seed** them through the substituted walk — which is why the fit's Jacobian
//! is taken rather than differenced.

use std::borrow::Cow;

use jiff::civil::Date;

use super::discount::{
    CurveError, Seedable, YieldCurve, lift_seeded, require_finite, take_params, take_seed,
    year_fraction,
};
use crate::core::scalar::Scalar;

/// The range a decay *time constant* is allowed to take, in years.
///
/// **A bound, not a preference.** As `λ → ∞` the slope loading tends to one and
/// the hump loading to zero, so `β₀`, `β₁` and `β₂` trade off along a direction
/// that barely moves the curve — the parameters stop being identified. A fit
/// then wanders up that ridge indefinitely: on a government universe an
/// unbounded fit reaches `β₀ = 921, β₁ = −921, λ = 1420 years` and is still
/// creeping at the iteration cap. A decay of fourteen centuries is not a yield-curve shape.
///
/// Bounding it makes the model identified. Storing the *unconstrained* variable
/// and squashing it here keeps the parameter free for the solver to step, and
/// the bound holds by construction rather than by a clamp the solver has to be
/// trusted to respect — the same argument as for keeping the decay in
/// logarithms, one step further.
const DECAY_MIN: f64 = 0.05;
/// See `DECAY_MIN`.
const DECAY_MAX: f64 = 30.0;

/// The decay a stored unconstrained parameter stands for, in mode `R`.
fn decay_of<R: Scalar>(u: R) -> R {
    R::from(DECAY_MIN)
        + (R::multiplicative_identity() + (-u).exponential()).raise_to(R::from(-1.0))
            * (DECAY_MAX - DECAY_MIN)
}

/// The unconstrained parameter a decay is stored as. The inverse of
/// [`decay_of`], and the reason a decay outside the range is refused rather
/// than silently clamped: a caller asking for one has said something this form
/// cannot represent.
fn decay_param(lambda: f64) -> Option<f64> {
    if lambda <= DECAY_MIN || lambda >= DECAY_MAX {
        return None;
    }
    Some(((lambda - DECAY_MIN) / (DECAY_MAX - lambda)).ln())
}

/// A Nelson-Siegel discount curve.
///
/// The zero rate is
///
/// ```text
/// z(τ) = β₀ + β₁·(1 − e^{−τ/λ})/(τ/λ) + β₂·[(1 − e^{−τ/λ})/(τ/λ) − e^{−τ/λ}]
/// ```
///
/// — a level, a slope decaying to nothing, and a hump peaking near `λ`. Four
/// parameters, stored `[β₀, β₁, β₂, u]`.
///
/// **The decay is stored squashed into a range.** A fit steps freely over the
/// parameter vector, and both `λ ≤ 0` and `λ → ∞` are unusable — the first is
/// not a curve, the second makes the three `β` unidentified. See
/// `DECAY_MIN`, which explains what a fit does when the bound is absent.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NelsonSiegel {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    /// `[β₀, β₁, β₂, u]`, `u` the unconstrained decay.
    params: Vec<f64>,
}

impl NelsonSiegel {
    /// A Nelson-Siegel curve from its natural parameters.
    ///
    /// # Errors
    /// [`CurveError::NonFinite`] for a non-finite parameter;
    /// [`CurveError::Malformed`] for a decay outside 0.05 … 30 years.
    pub fn new(
        reference_date: Date,
        beta0: f64,
        beta1: f64,
        beta2: f64,
        lambda: f64,
    ) -> Result<Self, CurveError> {
        for (v, what) in [
            (beta0, "Nelson-Siegel level"),
            (beta1, "Nelson-Siegel slope"),
            (beta2, "Nelson-Siegel curvature"),
            (lambda, "Nelson-Siegel decay"),
        ] {
            require_finite(v, what, None)?;
        }
        let Some(decay) = decay_param(lambda) else {
            return Err(CurveError::Malformed(
                "the Nelson-Siegel decay must lie strictly inside 0.05 … 30 years",
            ));
        };
        Ok(Self {
            reference_date,
            params: vec![beta0, beta1, beta2, decay],
        })
    }

    /// The curve's reference date.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference_date
    }

    /// The natural parameters `(β₀, β₁, β₂, λ)`, with the decay squashed back
    /// out of its stored unconstrained form.
    #[must_use]
    pub fn natural(&self) -> (f64, f64, f64, f64) {
        (
            self.params[0],
            self.params[1],
            self.params[2],
            decay_of(self.params[3]),
        )
    }

    /// The free parameters, `[β₀, β₁, β₂, u]` with `u` the unconstrained form
    /// of the decay — the vector a fit steps over and a risk lift attributes to.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.params
    }

    /// The number of parameters this form carries.
    pub const WIDTH: usize = 4;

    /// This form carrying `params` **verbatim** — the stored vector, decay
    /// included in its unconstrained form.
    ///
    /// What a fit hands back at its solution. Reconstructing through
    /// [`new`](Self::new) instead would squash a decay that is already
    /// squashed, and a parameter sitting near its bound would move.
    ///
    /// # Panics
    /// If `params` is not [`WIDTH`](Self::WIDTH) long.
    #[must_use]
    pub fn from_parameters(reference_date: Date, params: &[f64]) -> Self {
        assert_eq!(
            params.len(),
            Self::WIDTH,
            "a Nelson-Siegel curve has four parameters"
        );
        Self {
            reference_date,
            params: params.to_vec(),
        }
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> NelsonSiegelView<'_, R> {
        NelsonSiegelView {
            data: self,
            params: R::lift(&self.params),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> NelsonSiegelView<'a, R> {
        NelsonSiegelView {
            data: self,
            params: Cow::Borrowed(take_params(rest, self.params.len())),
        }
    }

    /// One step of a seeded walk. See [`take_seed`].
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> NelsonSiegelView<'_, R> {
        let local = take_seed(seed, self.params.len());
        NelsonSiegelView {
            data: self,
            params: lift_seeded(&self.params, local),
        }
    }
}

/// [`NelsonSiegel`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct NelsonSiegelView<'a, R: Scalar> {
    data: &'a NelsonSiegel,
    params: Cow<'a, [R]>,
}

impl<R: Scalar> NelsonSiegelView<'_, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The continuously-compounded zero rate at `tau` years.
    ///
    /// At `tau = 0` the two decaying terms are taken at their limits — the
    /// slope loading tends to one and the hump loading to zero — so the rate
    /// is `β₀ + β₁` and no division by zero happens.
    fn zero_rate(&self, tau: f64) -> R {
        let p = self.params.as_ref();
        let (b0, b1, b2, u) = (p[0], p[1], p[2], p[3]);
        if tau <= 0.0 {
            return b0 + b1;
        }
        // `x = τ/λ`, mode-valued because λ is a free parameter.
        let x = R::from(tau) / decay_of(u);
        let decay = (-x).exponential();
        // (1 − e^{−x})/x, the slope loading.
        let slope_loading = (R::multiplicative_identity() - decay) / x;
        b0 + b1 * slope_loading + b2 * (slope_loading - decay)
    }
}

impl<R: Scalar> YieldCurve<R> for NelsonSiegelView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }

    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_discount(date)?.exponential())
    }

    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction(self.data.reference_date, date)?;
        Ok(-self.zero_rate(tau) * tau)
    }
}

/// A Svensson discount curve — Nelson-Siegel with a second hump.
///
/// ```text
/// z(τ) = β₀ + β₁·L(τ/λ₁) + β₂·[L(τ/λ₁) − e^{−τ/λ₁}] + β₃·[L(τ/λ₂) − e^{−τ/λ₂}]
/// ```
///
/// with `L(x) = (1 − e^{−x})/x`. Six parameters, stored
/// `[β₀, β₁, β₂, β₃, u₁, u₂]`; both decays are squashed into a range, for the
/// reason `DECAY_MIN` gives.
///
/// It **nests** Nelson-Siegel: at `β₃ = 0` the second hump contributes nothing
/// and the shape is the four-parameter one. That is what makes the extra pair
/// worth carrying — a Svensson fit can be no worse than a Nelson-Siegel fit of
/// the same universe.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Svensson {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    /// `[β₀, β₁, β₂, β₃, u₁, u₂]`, the `u` unconstrained decays.
    params: Vec<f64>,
}

impl Svensson {
    /// A Svensson curve from its natural parameters.
    ///
    /// # Errors
    /// [`CurveError::NonFinite`] for a non-finite parameter;
    /// [`CurveError::Malformed`] for a decay outside 0.05 … 30 years.
    pub fn new(
        reference_date: Date,
        beta0: f64,
        beta1: f64,
        beta2: f64,
        beta3: f64,
        lambda1: f64,
        lambda2: f64,
    ) -> Result<Self, CurveError> {
        for (v, what) in [
            (beta0, "Svensson level"),
            (beta1, "Svensson slope"),
            (beta2, "Svensson first curvature"),
            (beta3, "Svensson second curvature"),
            (lambda1, "Svensson first decay"),
            (lambda2, "Svensson second decay"),
        ] {
            require_finite(v, what, None)?;
        }
        let (Some(u1), Some(u2)) = (decay_param(lambda1), decay_param(lambda2)) else {
            return Err(CurveError::Malformed(
                "a Svensson decay must lie strictly inside 0.05 … 30 years",
            ));
        };
        Ok(Self {
            reference_date,
            params: vec![beta0, beta1, beta2, beta3, u1, u2],
        })
    }

    /// The curve's reference date.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference_date
    }

    /// The natural parameters `(β₀, β₁, β₂, β₃, λ₁, λ₂)`, decays squashed back.
    #[must_use]
    pub fn natural(&self) -> (f64, f64, f64, f64, f64, f64) {
        let p = &self.params;
        (p[0], p[1], p[2], p[3], decay_of(p[4]), decay_of(p[5]))
    }

    /// The free parameters, `[β₀, β₁, β₂, β₃, u₁, u₂]`.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.params
    }

    /// The number of parameters this form carries.
    pub const WIDTH: usize = 6;

    /// This form carrying `params` verbatim. See
    /// [`NelsonSiegel::from_parameters`].
    ///
    /// # Panics
    /// If `params` is not [`WIDTH`](Self::WIDTH) long.
    #[must_use]
    pub fn from_parameters(reference_date: Date, params: &[f64]) -> Self {
        assert_eq!(
            params.len(),
            Self::WIDTH,
            "a Svensson curve has six parameters"
        );
        Self {
            reference_date,
            params: params.to_vec(),
        }
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> SvenssonView<'_, R> {
        SvenssonView {
            data: self,
            params: R::lift(&self.params),
        }
    }

    /// One step of a substituted walk.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> SvenssonView<'a, R> {
        SvenssonView {
            data: self,
            params: Cow::Borrowed(take_params(rest, self.params.len())),
        }
    }

    /// One step of a seeded walk.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> SvenssonView<'_, R> {
        let local = take_seed(seed, self.params.len());
        SvenssonView {
            data: self,
            params: lift_seeded(&self.params, local),
        }
    }
}

/// [`Svensson`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct SvenssonView<'a, R: Scalar> {
    data: &'a Svensson,
    params: Cow<'a, [R]>,
}

impl<R: Scalar> SvenssonView<'_, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    fn zero_rate(&self, tau: f64) -> R {
        let p = self.params.as_ref();
        let (b0, b1, b2, b3) = (p[0], p[1], p[2], p[3]);
        if tau <= 0.0 {
            // Both hump loadings vanish at the origin; the slope loading is one.
            return b0 + b1;
        }
        let hump = |u: R| -> (R, R) {
            let x = R::from(tau) / decay_of(u);
            let decay = (-x).exponential();
            let loading = (R::multiplicative_identity() - decay) / x;
            (loading, loading - decay)
        };
        let (slope_loading, hump1) = hump(p[4]);
        let (_, hump2) = hump(p[5]);
        b0 + b1 * slope_loading + b2 * hump1 + b3 * hump2
    }
}

impl<R: Scalar> YieldCurve<R> for SvenssonView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_discount(date)?.exponential())
    }
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction(self.data.reference_date, date)?;
        Ok(-self.zero_rate(tau) * tau)
    }
}

/// An exponential-splines discount curve (the Vasicek-Fong family).
///
/// ```text
/// DF(τ) = Σₖ βₖ·e^{−k·α·τ} / Σₖ βₖ,   k = 1 … N
/// ```
///
/// A basis of decaying exponentials at multiples of one decay rate. `N + 1`
/// parameters, stored `[β₁ … β_N, ln α]`.
///
/// **`DF(0) = 1` by construction**, and by *normalisation* rather than by
/// constraint: every basis function is one at the origin, so dividing by the
/// coefficient sum makes the value there exactly one whatever the coefficients
/// are. No parameter is privileged and the solver steps all of them freely.
///
/// Unlike the two shapes above, this one does **not** guarantee positive,
/// decreasing discount factors — so a fit of it is checked afterwards. See
/// [`validity`](Self::validity).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExponentialSplines {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    /// `[β₁ … β_N, ln α]`.
    params: Vec<f64>,
}

impl ExponentialSplines {
    /// An exponential-splines curve from coefficients and a decay.
    ///
    /// # Errors
    /// [`CurveError::NonFinite`] for a non-finite parameter;
    /// [`CurveError::Malformed`] for a decay that is not strictly positive, an
    /// empty basis, or coefficients summing to zero — which the normalisation
    /// would divide by.
    pub fn new(reference_date: Date, betas: &[f64], alpha: f64) -> Result<Self, CurveError> {
        if betas.is_empty() {
            return Err(CurveError::Malformed(
                "an exponential-splines basis must not be empty",
            ));
        }
        for b in betas {
            require_finite(*b, "exponential-splines coefficient", None)?;
        }
        require_finite(alpha, "exponential-splines decay", None)?;
        if alpha <= 0.0 {
            return Err(CurveError::Malformed(
                "the exponential-splines decay must be strictly positive",
            ));
        }
        if betas.iter().sum::<f64>().abs() < 1e-12 {
            return Err(CurveError::Malformed(
                "the exponential-splines coefficients must not sum to zero",
            ));
        }
        let mut params = betas.to_vec();
        params.push(alpha.ln());
        Ok(Self {
            reference_date,
            params,
        })
    }

    /// The curve's reference date.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference_date
    }

    /// The free parameters, `[β₁ … β_N, ln α]`.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.params
    }

    /// Whether the curve's discount factors are positive and decreasing across
    /// `horizon`, sampled monthly.
    ///
    /// The form gives no such guarantee, so a fit of it is checked here rather
    /// than trusted. Sampling the **horizon** and not the fitted points is the
    /// point: a curve invalid only between its inputs prices most of them
    /// acceptably, which is exactly how the failure hides.
    ///
    /// # Errors
    /// The first date at which the curve is not a discount curve — where a
    /// factor is non-positive, non-finite, or larger than the one before it.
    pub fn validity(&self, horizon: Date) -> Result<(), Date> {
        decreasing_to(&self.view::<f64>(), self.reference_date, horizon)
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> ExponentialSplinesView<'_, R> {
        ExponentialSplinesView {
            data: self,
            params: R::lift(&self.params),
        }
    }

    /// One step of a substituted walk.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> ExponentialSplinesView<'a, R> {
        ExponentialSplinesView {
            data: self,
            params: Cow::Borrowed(take_params(rest, self.params.len())),
        }
    }

    /// One step of a seeded walk.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> ExponentialSplinesView<'_, R> {
        let local = take_seed(seed, self.params.len());
        ExponentialSplinesView {
            data: self,
            params: lift_seeded(&self.params, local),
        }
    }
}

/// [`ExponentialSplines`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct ExponentialSplinesView<'a, R: Scalar> {
    data: &'a ExponentialSplines,
    params: Cow<'a, [R]>,
}

impl<R: Scalar> ExponentialSplinesView<'_, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }
}

impl<R: Scalar> YieldCurve<R> for ExponentialSplinesView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }

    fn discount(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction(self.data.reference_date, date)?;
        let p = self.params.as_ref();
        let n = p.len() - 1;
        let alpha = p[n].exponential();
        let mut numerator = R::additive_identity();
        let mut denominator = R::additive_identity();
        for (k, beta) in p[..n].iter().enumerate() {
            // Basis `k` decays at `(k+1)·α`, and is exactly one at τ = 0 — so
            // the ratio below is exactly one there, whatever the coefficients.
            // A basis index is small, so this is exact; written out rather
            // than cast so the pedantic precision lint stays on.
            let multiple = f64::from(u32::try_from(k + 1).expect("a small basis"));
            let rate = alpha * R::from(multiple);
            numerator = numerator + *beta * (-rate * tau).exponential();
            denominator = denominator + *beta;
        }
        Ok(numerator / denominator)
    }

    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.discount(date)?.ln())
    }
}

/// A cubic B-spline discount function on caller-stated knots:
///
/// ```text
/// DF(τ) = Σᵢ cᵢ·Bᵢ(τ),   i = 0 … K − 5
/// ```
///
/// `Bᵢ` the cubic B-splines on the knot vector (in years, ascending, at least
/// eight), so `K − 4` basis functions. **`DF(0) = 1` by construction**: the
/// coefficient of `B₁` is not free but solved from the others so the sum is
/// one at the origin, leaving `K − 5` parameters — the knot vector must put
/// the origin inside `B₁`'s support. Like the exponential splines it does not
/// guarantee positive, decreasing factors, and a fit of it is checked across
/// its horizon.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CubicBSplines {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    knots: Vec<f64>,
    /// The free coefficients, `B₁`'s left out.
    params: Vec<f64>,
}

/// The basis function whose coefficient makes `DF(0) = 1`.
const PINNED: usize = 1;

impl CubicBSplines {
    /// A cubic B-spline curve from its knots and its `knots.len() − 5` free
    /// coefficients.
    ///
    /// # Errors
    /// [`CurveError::NonFinite`] for a non-finite coefficient;
    /// [`CurveError::Malformed`] for fewer than eight knots, knots that are
    /// not finite and non-decreasing, a coefficient count that is not
    /// `knots.len() − 5`, or a knot vector that puts the origin outside the
    /// pinned basis function's support.
    pub fn new(
        reference_date: Date,
        knots: &[f64],
        coefficients: &[f64],
    ) -> Result<Self, CurveError> {
        let bad = |why| Err(CurveError::Malformed(why));
        if knots.len() < 8 {
            return bad("a cubic B-spline knot vector needs at least eight knots");
        }
        if knots.iter().any(|k| !k.is_finite()) || knots.windows(2).any(|w| w[1] < w[0]) {
            return bad("a cubic B-spline knot vector must be finite and non-decreasing");
        }
        if coefficients.len() != knots.len() - 5 {
            return bad("the cubic B-spline coefficients must number five fewer than the knots");
        }
        for c in coefficients {
            require_finite(*c, "cubic B-spline coefficient", None)?;
        }
        if basis_value(knots, PINNED, 0.0).abs() < 1e-12 {
            return bad(
                "a cubic B-spline knot vector must put the origin inside its second basis \
                 function's support",
            );
        }
        Ok(Self {
            reference_date,
            knots: knots.to_vec(),
            params: coefficients.to_vec(),
        })
    }

    /// The curve's reference date.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference_date
    }

    /// The free coefficients.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.params
    }

    /// The Greville abscissae of the free basis functions: where each one's
    /// coefficient is read off a smooth function, the fit's seed.
    #[must_use]
    pub fn greville(knots: &[f64]) -> Vec<f64> {
        (0..knots.len() - 4)
            .filter(|i| *i != PINNED)
            .map(|i| (knots[i + 1] + knots[i + 2] + knots[i + 3]) / 3.0)
            .collect()
    }

    /// As [`ExponentialSplines::validity`].
    ///
    /// # Errors
    /// The first date at which the curve is not a discount curve.
    pub fn validity(&self, horizon: Date) -> Result<(), Date> {
        decreasing_to(&self.view::<f64>(), self.reference_date, horizon)
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> CubicBSplinesView<'_, R> {
        CubicBSplinesView {
            data: self,
            params: R::lift(&self.params),
        }
    }

    /// One step of a substituted walk.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> CubicBSplinesView<'a, R> {
        CubicBSplinesView {
            data: self,
            params: Cow::Borrowed(take_params(rest, self.params.len())),
        }
    }

    /// One step of a seeded walk.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> CubicBSplinesView<'_, R> {
        let local = take_seed(seed, self.params.len());
        CubicBSplinesView {
            data: self,
            params: lift_seeded(&self.params, local),
        }
    }
}

/// The cubic B-spline `i` on `knots` at `t`, by Cox–de Boor; zero outside
/// `[knots[i], knots[i + 4])`.
fn basis_value(knots: &[f64], i: usize, t: f64) -> f64 {
    let mut n: Vec<f64> = (i..i + 4)
        .map(|j| f64::from(u8::from(knots[j] <= t && t < knots[j + 1])))
        .collect();
    for p in 1..=3 {
        for j in 0..=3 - p {
            let k = i + j;
            let left = knots[k + p] - knots[k];
            let right = knots[k + p + 1] - knots[k + 1];
            let a = if left > 0.0 {
                (t - knots[k]) / left * n[j]
            } else {
                0.0
            };
            let b = if right > 0.0 {
                (knots[k + p + 1] - t) / right * n[j + 1]
            } else {
                0.0
            };
            n[j] = a + b;
        }
    }
    n[0]
}

/// Whether `view`'s factors are positive and decreasing from `reference` to
/// `horizon`, sampled monthly; the first date they are not otherwise.
fn decreasing_to<C: YieldCurve<f64>>(view: &C, reference: Date, horizon: Date) -> Result<(), Date> {
    let mut previous = 1.0_f64;
    let mut date = reference;
    while date < horizon {
        date = date
            .checked_add(jiff::Span::new().months(1))
            .ok()
            .unwrap_or(horizon)
            .min(horizon);
        let Ok(df) = view.discount(date) else {
            return Err(date);
        };
        if !(df.is_finite() && df > 0.0 && df <= previous) {
            return Err(date);
        }
        previous = df;
    }
    Ok(())
}

/// [`CubicBSplines`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct CubicBSplinesView<'a, R: Scalar> {
    data: &'a CubicBSplines,
    params: Cow<'a, [R]>,
}

impl<R: Scalar> CubicBSplinesView<'_, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }
}

impl<R: Scalar> YieldCurve<R> for CubicBSplinesView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }

    fn discount(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction(self.data.reference_date, date)?;
        let knots = &self.data.knots;
        let free = (0..knots.len() - 4).filter(|i| *i != PINNED);
        let mut value = R::additive_identity();
        let mut at_zero = R::additive_identity();
        for (c, i) in self.params.iter().zip(free) {
            value = value + *c * basis_value(knots, i, tau);
            at_zero = at_zero + *c * basis_value(knots, i, 0.0);
        }
        let pinned = (R::multiplicative_identity() - at_zero) / basis_value(knots, PINNED, 0.0);
        Ok(value + pinned * basis_value(knots, PINNED, tau))
    }

    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.discount(date)?.ln())
    }
}
