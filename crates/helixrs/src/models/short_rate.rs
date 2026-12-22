//! The one-factor Hull-White short-rate engine.
//!
//! `dr = (theta(t) − a·r) dt + sigma dW`. The term structure enters through
//! `theta`, which is why nothing here re-derives it: the engine reads today's
//! discount curve live and the drift is implied by it.

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::curves::discount::{CurveError, YieldCurve};
use crate::models::analytic::OptionKind;
use crate::models::hull_white::{HullWhiteParameters, SigmaTerm};

/// A validated one-factor Hull-White model, passive.
///
/// The *stored* form of the parameters: what a calibration writes and a caller
/// pins. Pricing reads them in the mode — [`lift`](Self::lift) produces the
/// [`HullWhiteParameters`] the engines take, and when they come from the market
/// instead they arrive already lifted, carrying the sensitivities of the inputs
/// they were resolved from.
#[derive(Clone, Debug, PartialEq)]
pub struct HullWhite {
    /// Mean-reversion speed `a`. Strictly positive.
    pub mean_reversion: f64,
    /// Short-rate volatility: flat, or a piecewise-constant term.
    pub sigma: SigmaTerm<f64>,
}

impl HullWhite {
    /// A model with mean reversion `a` and a flat volatility `sigma`.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the mean reversion is not strictly positive
    /// or the volatility is negative.
    pub fn new(mean_reversion: f64, sigma: f64) -> Result<Self, CurveError> {
        if sigma < 0.0 {
            return Err(CurveError::Malformed(
                "Hull-White volatility must be non-negative",
            ));
        }
        Self::with_term(mean_reversion, SigmaTerm::Flat(sigma))
    }

    /// A model with mean reversion `a` and the volatility term `sigma` —
    /// built with [`SigmaTerm::pieces`], which validates its pieces.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the mean reversion is not strictly
    /// positive, or a flat volatility is negative.
    pub fn with_term(mean_reversion: f64, sigma: SigmaTerm<f64>) -> Result<Self, CurveError> {
        if mean_reversion <= 0.0 {
            return Err(CurveError::Malformed(
                "Hull-White mean reversion must be strictly positive",
            ));
        }
        if let SigmaTerm::Flat(flat) = sigma
            && (flat.is_nan() || flat < 0.0)
        {
            return Err(CurveError::Malformed(
                "Hull-White volatility must be non-negative",
            ));
        }
        Ok(Self {
            mean_reversion,
            sigma,
        })
    }

    /// The parameters in mode `R` — a passive lift, carrying no derivatives.
    #[must_use]
    pub fn lift<R: Scalar>(&self) -> HullWhiteParameters<R> {
        HullWhiteParameters {
            mean_reversion: R::from(self.mean_reversion),
            sigma: self.sigma.lift(),
        }
    }

    /// `B(t, T) = (1 − e^{−a(T−t)}) / a`, the model's duration factor.
    #[must_use]
    pub fn b(&self, t: f64, maturity: f64) -> f64 {
        self.lift::<f64>().b(t, maturity)
    }

    /// The volatility of the `S`-maturity discount bond seen from expiry `T`.
    #[must_use]
    pub fn bond_option_vol(&self, expiry: f64, bond_maturity: f64) -> f64 {
        self.lift::<f64>().bond_option_vol(expiry, bond_maturity)
    }

    /// `V(s, t)`, the conditional variance of the Gaussian factor over `[s, t]`.
    #[must_use]
    pub fn variance(&self, s: f64, t: f64) -> f64 {
        self.lift::<f64>().variance(s, t)
    }

    /// `C(t)`, the drift convexity `Cov(∫₀ᵗ x, x_t)`.
    #[must_use]
    pub fn drift_convexity(&self, t: f64) -> f64 {
        self.lift::<f64>().drift_convexity(t)
    }

    /// `I(s, t)`, the variance of `∫ₛᵗ x` given the state at `s`.
    #[must_use]
    pub fn integrated_variance(&self, s: f64, t: f64) -> f64 {
        self.lift::<f64>().integrated_variance(s, t)
    }

    /// The futures convexity exponent `Λ` of a term rate fixing at `t` and
    /// running to `maturity` (years).
    #[must_use]
    pub fn convexity_exponent(&self, t: f64, maturity: f64) -> f64 {
        self.lift::<f64>().convexity_exponent(t, maturity)
    }

    /// The compounded futures convexity exponent from `start` to `end`
    /// (years): the exponent `with_hull_white_convexity` applies to a
    /// compounded-in-arrears futures rate.
    #[must_use]
    pub fn compounded_convexity_exponent(&self, start: f64, end: f64) -> f64 {
        self.lift::<f64>().compounded_convexity_exponent(start, end)
    }
}

/// `φ(a, x) = (1 − e^{−a·x}) / a`, the duration factor over a span `x`,
/// summed as its series `x·Σ (−ax)^k/(k+1)!` where `|a·x| < 0.5` so it tends
/// to `x` as `a → 0` without cancellation. In the mode.
pub(crate) fn phi1<R: Scalar>(a: R, x: f64) -> R {
    let y = a * x;
    if y.value().abs() < 0.5 {
        let mut sum = R::additive_identity();
        for &coefficient in phi1_coefficients().iter().rev() {
            sum = sum * (-y) + coefficient;
        }
        return sum * x;
    }
    ((-y).exponential().neg() + 1.0) / a
}

/// `1/(k+1)!` for `k` in `0..=20`, [`phi1`]'s series coefficients — formed
/// once, by the expression a per-term evaluation would use, so every sum is
/// bit-identical to forming them per term per call.
fn phi1_coefficients() -> &'static [f64; 21] {
    static COEFFICIENTS: std::sync::OnceLock<[f64; 21]> = std::sync::OnceLock::new();
    COEFFICIENTS.get_or_init(|| {
        std::array::from_fn(|k| {
            let k = i32::try_from(k).expect("small");
            let factorial: f64 = (1..=k + 1).map(f64::from).product();
            1.0 / factorial
        })
    })
}

impl<R: Scalar> HullWhiteParameters<R> {
    /// `B(t, T) = (1 − e^{−a(T−t)}) / a`, the model's duration factor, in the
    /// mode — so a mean-reversion sensitivity flows through it.
    #[must_use]
    pub fn b(&self, t: f64, maturity: f64) -> R {
        let a = self.mean_reversion;
        ((-a * (maturity - t)).exponential().neg() + 1.0) / a
    }

    /// The volatility of the `S`-maturity discount bond seen from expiry `T`.
    ///
    /// `sigma_p = √V(0, T) · B(T, S)` — `sigma · sqrt((1 − e^{−2aT}) / 2a) ·
    /// B(T, S)` for a flat volatility. Zero when the option has no life or the
    /// bond matures at expiry, which is the degenerate case the option formula
    /// falls back to intrinsic on.
    #[must_use]
    pub fn bond_option_vol(&self, expiry: f64, bond_maturity: f64) -> R {
        if expiry <= 0.0 || bond_maturity <= expiry {
            return R::from(0.0);
        }
        match &self.sigma {
            SigmaTerm::Flat(sigma) => {
                let a = self.mean_reversion;
                let variance = ((-(a + a) * expiry).exponential().neg() + 1.0) / (a + a);
                *sigma * variance.sqrt() * self.b(expiry, bond_maturity)
            }
            SigmaTerm::Pieces { .. } => {
                let variance = self.variance(0.0, expiry);
                if variance.value() <= 0.0 {
                    return R::from(0.0);
                }
                variance.sqrt() * self.b(expiry, bond_maturity)
            }
        }
    }

    /// `V(s, t) = ∫ₛᵗ σ(u)² e^{−2a(t−u)} du`: the variance of the Gaussian
    /// factor `x_t` given `x_s`. A sum over the pieces overlapping `[s, t]`,
    /// each `σ_k² · e^{−2a(t−hi)} · φ(2a, hi − lo)`; zero for `t ≤ s`.
    #[must_use]
    pub fn variance(&self, s: f64, t: f64) -> R {
        let a = self.mean_reversion;
        let mut total = R::additive_identity();
        for (lo, hi, sigma) in self.sigma.overlapping(s, t) {
            total =
                total + sigma * sigma * (-(a + a) * (t - hi)).exponential() * phi1(a + a, hi - lo);
        }
        total
    }

    /// [`variance`](Self::variance) of the passive parameters — what
    /// `self.passive().variance(s, t)` answers, in the same operations —
    /// without copying the volatility term to ask it.
    #[must_use]
    pub(crate) fn passive_variance(&self, s: f64, t: f64) -> f64 {
        let a = self.mean_reversion.value();
        let mut total = 0.0;
        for (lo, hi, sigma) in self.sigma.overlapping(s, t) {
            let sigma = sigma.value();
            total += sigma * sigma * (-(a + a) * (t - hi)).exp() * phi1(a + a, hi - lo);
        }
        total
    }

    /// `C(t) = ∫₀ᵗ σ(u)² e^{−a(t−u)} B(u, t) du = Cov(∫₀ᵗ x, x_t)`: the drift
    /// convexity, `α(t) = f(0, t) + C(t)`. Per piece `σ_k²/2 · (φ(a, t−lo)² −
    /// φ(a, t−hi)²)`, since `d/dv φ(a, v)²/2 = e^{−av}φ(a, v)`.
    #[must_use]
    pub fn drift_convexity(&self, t: f64) -> R {
        let a = self.mean_reversion;
        let mut total = R::additive_identity();
        for (lo, hi, sigma) in self.sigma.overlapping(0.0, t) {
            let outer = phi1(a, t - lo);
            let inner = phi1(a, t - hi);
            total = total + sigma * sigma * (outer * outer - inner * inner) * 0.5;
        }
        total
    }

    /// `I(s, t) = ∫ₛᵗ σ(u)² B(u, t)² du`: the variance of `∫ₛᵗ x` given the
    /// state at `s` — the in-period variance an in-arrears period accrues.
    /// Per piece `σ_k² · (H(t−lo) − H(t−hi))`, `H(v) = ∫₀ᵛ B(θ)² dθ`.
    #[must_use]
    pub fn integrated_variance(&self, s: f64, t: f64) -> R {
        let a = self.mean_reversion;
        let mut total = R::additive_identity();
        for (lo, hi, sigma) in self.sigma.overlapping(s, t) {
            total = total
                + sigma * sigma * (in_period_variance(t - lo, a) - in_period_variance(t - hi, a));
        }
        total
    }

    /// The futures convexity exponent `Λ` of a term rate fixing at `t` and
    /// running to `maturity` (years): `B(t,T)²·V(0,t) + B(t,T)·C(t)` —
    /// [`hull_white_convexity_exponent`] itself for a flat volatility.
    #[must_use]
    pub fn convexity_exponent(&self, t: f64, maturity: f64) -> R {
        match &self.sigma {
            SigmaTerm::Flat(sigma) => {
                hull_white_convexity_exponent(t, maturity, *sigma, self.mean_reversion)
            }
            SigmaTerm::Pieces { .. } => {
                let b = phi1(self.mean_reversion, maturity - t);
                b * b * self.variance(0.0, t) + b * self.drift_convexity(t)
            }
        }
    }

    /// The compounded futures convexity exponent from `start` to `end`
    /// (years): the term exponent over the period plus the in-period variance
    /// `I(start, end)` — [`hull_white_compounded_convexity_exponent`] itself
    /// for a flat volatility.
    #[must_use]
    pub fn compounded_convexity_exponent(&self, start: f64, end: f64) -> R {
        match &self.sigma {
            SigmaTerm::Flat(sigma) => {
                hull_white_compounded_convexity_exponent(start, end, *sigma, self.mean_reversion)
            }
            SigmaTerm::Pieces { .. } => {
                self.convexity_exponent(start, end) + self.integrated_variance(start, end)
            }
        }
    }
}

/// The instantaneous forward `f(0, date)` off `curve`, in the mode: a
/// **forward** difference of `−ln P(0, ·)` over the one day from `date` — the
/// same stencil the lattice fit uses for its terminal displacement, so the two
/// agree on the number.
///
/// Forward, not centred: on a curve read log-linearly between dated pillars
/// the forward is flat on each segment and jumps at a pillar, and a model
/// state at `date` carries the rate of the segment it is entering. One day
/// never straddles a pillar, so this is that rate exactly; a centred week
/// blends two segments whenever a pillar falls within three days, which moves
/// every lattice exercise value near a pillar.
///
/// # Errors
/// Whatever the curve reports for the stencil's two dates.
pub fn instantaneous_forward<R: Scalar>(
    curve: &dyn YieldCurve<R>,
    date: Date,
) -> Result<R, CurveError> {
    let hi = date + jiff::Span::new().days(1);
    let tau = crate::curves::discount::year_fraction(date, hi)?;
    let p_lo = curve.discount(date)?.ln();
    let p_hi = curve.discount(hi)?.ln();
    Ok(-(p_hi - p_lo) / tau)
}

/// The affine factors of the model's discount bond seen from `t`:
/// `P(t, T; r) = A(t, T) · e^{−B(t, T)·r}`, with
/// `B = (1 − e^{−a(T−t)}) / a` and
/// `A = P(0,T)/P(0,t) · exp(B·f(0,t) − σ²(1 − e^{−2at}) B² / 4a)`.
///
/// Everything is in the mode — the curve ratio, the forward, the parameters
/// — so a bond price evaluated at a lattice node carries the curve's and the
/// parameters' sensitivities. Freezing the forward passively would drop the
/// `∂P/∂curve` term through it at every exercise node.
///
/// # Errors
/// Whatever the curve reports for `t`, `T` or the forward stencil.
pub fn discount_bond_affine<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    t: Date,
    maturity: Date,
) -> Result<(R, R), CurveError> {
    let reference = curve.reference_date();
    let t_years = crate::curves::discount::year_fraction(reference, t)?;
    let s_years = crate::curves::discount::year_fraction(reference, maturity)?;
    let b = params.b(t_years, s_years);
    let a = params.mean_reversion;
    let f0t = instantaneous_forward(curve, t)?;
    // ½V(0, t) — σ²(1 − e^{−2at}) / 4a for a flat volatility — in the mode.
    let conv = match &params.sigma {
        SigmaTerm::Flat(sigma) => {
            *sigma * *sigma * ((-(a + a) * t_years).exponential().neg() + 1.0) / (a * 4.0)
        }
        SigmaTerm::Pieces { .. } => params.variance(0.0, t_years) * 0.5,
    };
    let a_log = f0t * b - conv * b * b;
    let forward = curve.discount(maturity)? / curve.discount(t)?;
    Ok((forward * a_log.exponential(), b))
}

/// The price of a European option on a zero-coupon bond, in mode `R`.
///
/// `omega·[P(0,S)·N(omega·h) − K·P(0,T)·N(omega·(h − sigma_p))]`, with
/// `h = ln(P(0,S) / (K·P(0,T))) / sigma_p + sigma_p/2`.
///
/// Both discount factors are read **live** off the curve, so the option's rate
/// sensitivity flows from the same curve the underlying bond is priced on rather
/// than from a snapshot taken when the model was calibrated; and the parameters
/// are in the mode too, so a volatility or mean-reversion sensitivity flows
/// through `sigma_p` when they came from the market.
///
/// # Errors
/// Whatever the curve reports for either date.
pub fn zero_bond_option<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    expiry: Date,
    bond_maturity: Date,
    strike: f64,
    kind: OptionKind,
) -> Result<R, CurveError> {
    let reference = curve.reference_date();
    let t = crate::curves::discount::year_fraction(reference, expiry)?;
    let s = crate::curves::discount::year_fraction(reference, bond_maturity)?;
    let p_t = curve.discount(expiry)?;
    let p_s = curve.discount(bond_maturity)?;
    Ok(zero_bond_option_at(params, t, s, p_t, p_s, strike, kind))
}

/// [`zero_bond_option`] over curve values already read — the half that
/// depends on the model parameters, so a solver over `σ` reads the curve
/// once and evaluates only this per iterate.
fn zero_bond_option_at<R: Scalar>(
    params: &HullWhiteParameters<R>,
    t: f64,
    s: f64,
    p_t: R,
    p_s: R,
    strike: f64,
    kind: OptionKind,
) -> R {
    let omega = kind.sign();
    let sigma_p = params.bond_option_vol(t, s);
    if sigma_p.value() <= 0.0 || strike <= 0.0 {
        // Intrinsic: no optionality left, so the payoff is what it is worth.
        let intrinsic = (p_s - p_t * strike) * omega;
        return intrinsic.max(&R::additive_identity());
    }

    let h = (p_s / (p_t * strike)).ln() / sigma_p + sigma_p * 0.5;
    let h2 = h - sigma_p;
    (p_s * (h * omega).normal_cdf() - p_t * strike * (h2 * omega).normal_cdf()) * omega
}

/// The price of a European option on a coupon bond, by Jamshidian's
/// decomposition, in mode `R`, with the strike paid on the expiry itself.
///
/// At expiry `T` the bond is `Σ c_i P(T, t_i; r)`, monotone in the short rate,
/// so the option exercises on one side of the `r*` at which the bond is worth
/// `strike`, and is the sum of zero-bond options struck at
/// `K_i = P(T, t_i; r*)`. The same kernel with the strike paid later — a
/// swaption whose swap starts a spot lag after expiry — prices the options
/// on the forward bonds instead.
///
/// # Errors
/// Whatever the curve reports; [`CurveError::Malformed`] for an empty or
/// mismatched schedule, or a critical-rate solve that does not converge.
pub fn coupon_bond_option<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    expiry: Date,
    pay_dates: &[Date],
    coupons: &[f64],
    strike: f64,
    kind: OptionKind,
) -> Result<R, CurveError> {
    let coupons: Vec<R> = coupons.iter().map(|c| R::from(*c)).collect();
    coupon_bond_option_from(
        params, curve, expiry, expiry, pay_dates, &coupons, strike, kind,
    )
}

/// A European option, exercised at `expiry`, to exchange `strike` paid on
/// `start` for the coupon bond `Σ c_i` paid on `pay_dates` — Jamshidian's
/// decomposition in mode `R`, with the strike leg forward-starting as a
/// swaption's is: the swap delivered at expiry starts a spot lag later.
///
/// At expiry the exchange is worth `P(T,S)·(Σ c_i X_i − K)` with
/// `X_i = P(T, t_i)/P(T, S)`, each `X_i` monotone in the short rate, so the
/// option exercises on one side of the `r*` that solves `Σ c_i X_i(r*) = K`
/// and is the sum of options on the forward bonds `X_i` struck at
/// `K_i = X_i(r*)`. Under the `S`-forward measure each `X_i` is lognormal
/// with volatility `σ_p(T, t_i) − σ_p(T, S)`, so each piece is the zero-bond
/// formula with `P(0, S)` in place of `P(0, T)` — which it is exactly when
/// `S = T`, the bond options running from the swap's first reset.
///
/// **`r*` is solved passively** — on the projection — and the strikes enter
/// as constants: by the envelope argument, the decomposition is exact at the
/// solved `r*`, so its own derivative is not needed and a Newton recorded in
/// the mode would only put statements on the tape for a term that is
/// identically zero. A test pins that claim against a full bump.
///
/// `coupons` are per unit face and include the redemption on the last date;
/// `strike` is in the same units. The coupons are in the mode — a swaption's
/// carry its basis spread, which reads the curve — and by the same envelope
/// argument only the final sum needs them active.
///
/// # Errors
/// Whatever the curve reports; [`CurveError::Malformed`] for an empty or
/// mismatched schedule, a start before the expiry or after the first payment,
/// or a critical-rate solve that does not converge.
#[allow(clippy::too_many_arguments)]
pub(crate) fn coupon_bond_option_from<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    expiry: Date,
    start: Date,
    pay_dates: &[Date],
    coupons: &[R],
    strike: f64,
    kind: OptionKind,
) -> Result<R, CurveError> {
    if pay_dates.is_empty() || pay_dates.len() != coupons.len() {
        return Err(CurveError::Malformed(
            "a coupon-bond option needs one coupon per payment date",
        ));
    }
    if start < expiry || pay_dates.iter().any(|d| *d <= start) {
        return Err(CurveError::Malformed(
            "a coupon-bond option's strike is paid on or after expiry and before every coupon",
        ));
    }
    let reference = curve.reference_date();
    let t = crate::curves::discount::year_fraction(reference, expiry)?;
    // Everything the critical-rate solve reads is passive: the model's
    // affine bond price at T as a function of r,
    //   P(T, u; r) = A(u) · e^{−B(u) r},
    //   A(u) = P(0,u)/P(0,T) · exp(B(u) f(0,T) − σ²(1−e^{−2aT}) B(u)² / 4a),
    // and each flow's ratio to the strike date's bond, `A_i/A_S · e^{−(B_i−B_S) r}`.
    let a = params.mean_reversion.value();
    let p_t = curve.discount(expiry)?.value();
    // The forward stencil of `instantaneous_forward`, read passively.
    let f0 = {
        let hi = expiry + jiff::Span::new().days(1);
        let tau = crate::curves::discount::year_fraction(expiry, hi)?;
        -(curve.discount(hi)?.value().ln() - curve.discount(expiry)?.value().ln()) / tau
    };
    // ½V(0, T), passive: σ²(1 − e^{−2aT}) / 4a for a flat volatility.
    let conv = match &params.sigma {
        SigmaTerm::Flat(sigma) => {
            let sigma = sigma.value();
            sigma * sigma * (1.0 - (-2.0 * a * t).exp()) / (4.0 * a)
        }
        SigmaTerm::Pieces { .. } => params.passive_variance(0.0, t) * 0.5,
    };
    let affine_at = |date: Date| -> Result<(f64, f64), CurveError> {
        let s = crate::curves::discount::year_fraction(reference, date)?;
        let b = (1.0 - (-a * (s - t)).exp()) / a;
        Ok((
            curve.discount(date)?.value() / p_t * (b * f0 - conv * b * b).exp(),
            b,
        ))
    };
    let (a_s, b_s) = affine_at(start)?;
    let mut ratios: Vec<(f64, f64)> = Vec::with_capacity(pay_dates.len());
    for date in pay_dates {
        let (a_i, b_i) = affine_at(*date)?;
        ratios.push((a_i / a_s, b_i - b_s));
    }
    let bond_at = |r: f64| -> (f64, f64) {
        let mut price = 0.0;
        let mut slope = 0.0;
        for ((x, b), c) in ratios.iter().zip(coupons) {
            let p = x * (-b * r).exp();
            price += c.value() * p;
            slope -= c.value() * b * p;
        }
        (price, slope)
    };
    // Newton on the monotone bond price, from the forward short rate.
    let mut r_star = f0;
    let mut converged = false;
    for _ in 0..100 {
        let (price, slope) = bond_at(r_star);
        let step = (price - strike) / slope;
        r_star -= step;
        if step.abs() < 1e-14 {
            converged = true;
            break;
        }
    }
    if !converged {
        return Err(CurveError::Malformed(
            "the critical-rate solve of a coupon-bond option did not converge",
        ));
    }
    // The decomposition: each flow is an option on its forward bond struck
    // at its own value in the critical state, and the strikes are constants.
    let s_years = crate::curves::discount::year_fraction(reference, start)?;
    let p_start = curve.discount(start)?;
    let mut total = R::from(0.0);
    for (((x, b), c), date) in ratios.iter().zip(coupons).zip(pay_dates) {
        let k_i = x * (-b * r_star).exp();
        let u = crate::curves::discount::year_fraction(reference, *date)?;
        let piece = forward_bond_option_at(
            params,
            t,
            s_years,
            u,
            p_start,
            curve.discount(*date)?,
            k_i,
            kind,
        );
        total = total + piece * *c;
    }
    Ok(total)
}

/// An option at `t` on the forward bond `P(·, u)/P(·, s)`, struck at `strike`
/// and paid in units of the bond maturing at `s`: the zero-bond formula with
/// `P(0, s)` for `P(0, t)` and volatility `σ_p(t, u) − σ_p(t, s)`. At `s = t`
/// it is [`zero_bond_option_at`], term for term.
#[allow(clippy::too_many_arguments)]
fn forward_bond_option_at<R: Scalar>(
    params: &HullWhiteParameters<R>,
    t: f64,
    s: f64,
    u: f64,
    p_s: R,
    p_u: R,
    strike: f64,
    kind: OptionKind,
) -> R {
    if s <= t {
        return zero_bond_option_at(params, t, u, p_s, p_u, strike, kind);
    }
    let omega = kind.sign();
    let sigma_p = params.bond_option_vol(t, u) - params.bond_option_vol(t, s);
    if sigma_p.value() <= 0.0 || strike <= 0.0 {
        let intrinsic = (p_u - p_s * strike) * omega;
        return intrinsic.max(&R::additive_identity());
    }
    let h = (p_u / (p_s * strike)).ln() / sigma_p + sigma_p * 0.5;
    let h2 = h - sigma_p;
    (p_u * (h * omega).normal_cdf() - p_s * strike * (h2 * omega).normal_cdf()) * omega
}

/// A European payer swaption under Hull-White: the par-struck **put** on the
/// coupon bond paying `fixed_rate·τ_i` on `pay_dates` plus redemption, per
/// unit notional. `accruals` are the fixed-period year fractions.
///
/// # Errors
/// As [`coupon_bond_option`].
pub fn payer_swaption<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    expiry: Date,
    pay_dates: &[Date],
    accruals: &[f64],
    fixed_rate: f64,
) -> Result<R, CurveError> {
    let coupons = swap_coupons(accruals, fixed_rate);
    coupon_bond_option(
        params,
        curve,
        expiry,
        pay_dates,
        &coupons,
        1.0,
        OptionKind::Put,
    )
}

/// A European receiver swaption under Hull-White: the par-struck **call** on
/// the same coupon bond as [`payer_swaption`].
///
/// # Errors
/// As [`coupon_bond_option`].
pub fn receiver_swaption<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    expiry: Date,
    pay_dates: &[Date],
    accruals: &[f64],
    fixed_rate: f64,
) -> Result<R, CurveError> {
    let coupons = swap_coupons(accruals, fixed_rate);
    coupon_bond_option(
        params,
        curve,
        expiry,
        pay_dates,
        &coupons,
        1.0,
        OptionKind::Call,
    )
}

/// A European swaption under Hull-White whose swap starts on `start`, on or
/// after `expiry`: [`coupon_bond_option_from`] on the fixed leg's flows,
/// struck at par on the start — a payer is the put, a receiver the call.
/// [`payer_swaption`] and [`receiver_swaption`] are this with the swap
/// starting on the expiry.
///
/// # Errors
/// As [`coupon_bond_option_from`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn swaption_from<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    expiry: Date,
    start: Date,
    pay_dates: &[Date],
    accruals: &[f64],
    fixed_rate: R,
    payer: bool,
) -> Result<R, CurveError> {
    let mut coupons: Vec<R> = accruals.iter().map(|tau| fixed_rate * *tau).collect();
    if let Some(last) = coupons.last_mut() {
        *last = *last + 1.0;
    }
    let kind = if payer {
        OptionKind::Put
    } else {
        OptionKind::Call
    };
    coupon_bond_option_from(params, curve, expiry, start, pay_dates, &coupons, 1.0, kind)
}

/// The fixed leg's flows per unit notional with the redemption on the last.
fn swap_coupons(accruals: &[f64], fixed_rate: f64) -> Vec<f64> {
    let mut coupons: Vec<f64> = accruals.iter().map(|tau| fixed_rate * tau).collect();
    if let Some(last) = coupons.last_mut() {
        *last += 1.0;
    }
    coupons
}

/// The Hull-White `sigma` implying `target_price` for a zero-bond option.
///
/// **A passive kernel, reattached analytically.** The solve runs on plain `f64`
/// through a derivative-free view of the curve, so nothing is recorded for the
/// iteration — a bisection over two hundred steps would otherwise put two
/// hundred repricings on the tape to recover one number.
///
/// What comes back is the fitted volatility together with `∂sigma/∂P`, the
/// implicit-function derivative of the calibration condition. A caller
/// reattaches by the first-order expansion
/// `value + (price − price₀)·∂value/∂price` in the pricing mode: the
/// sensitivity a calibrated parameter carries is the one the calibration
/// condition implies, and expressing it as arithmetic in the pricing mode is
/// what stands in for splicing a solved value onto a tape.
///
/// Returns `None` when the target is outside the range the formula can produce.
#[must_use]
pub fn sigma_from_price(
    model: &HullWhite,
    passive_curve: &dyn YieldCurve<f64>,
    expiry: Date,
    bond_maturity: Date,
    strike: f64,
    kind: OptionKind,
    target_price: f64,
) -> Option<SolvedParameter> {
    // Everything the curve contributes is independent of σ: read it once,
    // and iterate only the model half of the formula.
    let reference = passive_curve.reference_date();
    let t = crate::curves::discount::year_fraction(reference, expiry).ok()?;
    let s = crate::curves::discount::year_fraction(reference, bond_maturity).ok()?;
    let p_t = passive_curve.discount(expiry).ok()?;
    let p_s = passive_curve.discount(bond_maturity).ok()?;
    let price_at = |sigma: f64| -> f64 {
        match HullWhite::new(model.mean_reversion, sigma) {
            Ok(trial) => zero_bond_option_at(&trial.lift(), t, s, p_t, p_s, strike, kind),
            Err(_) => f64::NAN,
        }
    };

    // The price is monotone increasing in σ; bisect, and stop when the
    // bracket has closed to the double's own resolution. A calibrated
    // parameter is reattached and finite-differenced by its callers, so it is
    // solved to the last digit rather than to a price tolerance — about fifty
    // halvings of this bracket, and then no more.
    let (lo, hi) = (1e-10_f64, 2.0_f64);
    // The floor is a fit, and it has no slope. An option whose zero-volatility
    // price is the target is priced there by every volatility too small to
    // lift it off the floor, so the bisection below would stop wherever the
    // price last rounds to it and report a slope that is rounding. The answer
    // is the bracket's own floor, and a price that sits on it moves no
    // volatility to first order.
    if target_price == price_at(lo) {
        return Some(SolvedParameter {
            value: lo,
            d_value_d_price: 0.0,
            price: target_price,
        });
    }
    let to_resolution = crate::core::solve::SolveTolerance {
        residual: 0.0,
        step: f64::EPSILON,
    };
    let sigma =
        crate::core::solve::bisect_monotone(price_at, lo, hi, target_price, to_resolution, 200)
            .ok()?
            .value;

    // dPrice/dSigma at the solution, by a central difference on the passive
    // formula — the derivative the implicit-function theorem inverts.
    let h = 1e-6 * sigma.max(1e-4);
    let vega = (price_at(sigma + h) - price_at(sigma - h)) / (2.0 * h);
    if vega.abs() < 1e-14 {
        return None;
    }
    Some(SolvedParameter {
        value: sigma,
        d_value_d_price: 1.0 / vega,
        price: target_price,
    })
}

/// A parameter recovered by a passive solve, with the derivative its
/// calibration condition implies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolvedParameter {
    /// The fitted value.
    pub value: f64,
    /// `∂value/∂price` at the solution — the implicit-function derivative.
    pub d_value_d_price: f64,
    /// The price the fit was solved against.
    pub price: f64,
}

/// The exponent `Λ` of the Hull–White futures convexity for a term rate
/// fixing at `t` and running to `maturity` (years from today): under the
/// model `E[1/P(t, T)] = P(0, t)/P(0, T) · e^Λ`, with
///
/// ```text
/// Λ = σ²B²(1 − e^{−2at})/(2a) + σ²·B·B(0, t)²/2,   B = B(t, T) = (1 − e^{−a(T−t)})/a
/// ```
///
/// — `P(t, T) = A·e^{−B·r(t)}` with `r(t)` Gaussian: `−ln A` and the variance
/// of `B·r` each give half the first term, the drift the second. Its
/// continuous-rate analogue, without the variance, is Hull's textbook
/// formula. Below a mean reversion of 1e-10 the limit `a → 0` is taken.
/// In the mode, so `σ` and `a` differentiate.
pub fn hull_white_convexity_exponent<R: Scalar>(
    t: f64,
    maturity: f64,
    sigma: R,
    mean_reversion: R,
) -> R {
    let (a, tau) = (mean_reversion, maturity - t);
    let variance = sigma * sigma;
    if a.value().abs() < 1e-10 {
        // B(t, T) → T − t, (1 − e^{−2at})/(2a) → t, B(0, t) → t.
        return variance * (tau * tau * t) + variance * (tau * t * t * 0.5);
    }
    let one_minus = |x: R| -x + 1.0;
    let b = one_minus((-(a * tau)).exponential()) / a;
    let b0 = one_minus((-(a * t)).exponential()) / a;
    let decay = one_minus((-(a * (2.0 * t))).exponential()) / (a * 2.0);
    variance * b * b * decay + variance * b * b0 * b0 * 0.5
}

/// The exponent `Λ` of the Hull–White futures convexity for an overnight rate
/// compounded in arrears from `start` to `end` (years from today, `start` the
/// first instant not yet fixed): under the model `E[exp ∫ₛᴱ r] = P(0, s)/P(0,
/// E) · e^Λ` (Mercurio 2018), with
///
/// ```text
/// Λ = Λ_term(s, E) + σ² ∫₀^τ B(θ)² dθ
///   = Λ_term(s, E) + σ²/a² · (τ − 2(1 − e^{−aτ})/a + (1 − e^{−2aτ})/(2a)),   τ = E − s
/// ```
///
/// — `Λ = Var ∫ₛᴱ x + Cov(∫₀ˢ x, ∫ₛᴱ x)` for the model's Gaussian factor `x`.
/// The part of the variance and the covariance carried from before `s` are
/// exactly the term contract's exponent [`hull_white_convexity_exponent`]
/// over `[s, E]`; what the term rate lacks is the variance accrued while the
/// period fixes. For `|aτ| < 0.5` the in-period part is summed as its series
/// `σ²τ³ Σ_{k≥3} (−1)^{k+1}(2^{k−1} − 2)(aτ)^{k−3}/k!`, so it tends to the
/// Ho–Lee `σ²τ³/3` without cancellation. In the mode, so `σ` and `a`
/// differentiate.
pub fn hull_white_compounded_convexity_exponent<R: Scalar>(
    start: f64,
    end: f64,
    sigma: R,
    mean_reversion: R,
) -> R {
    let term = hull_white_convexity_exponent(start, end, sigma, mean_reversion);
    term + sigma * sigma * in_period_variance(end - start, mean_reversion)
}

/// `∫₀^τ B(θ)² dθ`, `B(θ) = (1 − e^{−aθ})/a`: the variance per unit `σ²` an
/// in-arrears period accrues while it fixes.
pub(crate) fn in_period_variance<R: Scalar>(tau: f64, a: R) -> R {
    let x = a * tau;
    if x.value().abs() < 0.5 {
        // Horner over (−1)^{k+1}(2^{k−1} − 2)/k!, k = 20 down to 3.
        let mut sum = R::additive_identity();
        for &coefficient in in_period_coefficients().iter().rev() {
            sum = sum * x + coefficient;
        }
        return sum * (tau * tau * tau);
    }
    let one_minus = |y: R| -y + 1.0;
    let b = one_minus((-x).exponential()) / a;
    let b2 = one_minus((-(x * 2.0)).exponential()) / (a * 2.0);
    (-(b * 2.0) + b2 + tau) / (a * a)
}

/// `(−1)^{k+1}(2^{k−1} − 2)/k!` for `k` in `3..=20`, [`in_period_variance`]'s
/// series coefficients — formed once, by the expression a per-term
/// evaluation would use, so every sum is bit-identical to forming them per
/// term per call.
fn in_period_coefficients() -> &'static [f64; 18] {
    static COEFFICIENTS: std::sync::OnceLock<[f64; 18]> = std::sync::OnceLock::new();
    COEFFICIENTS.get_or_init(|| {
        std::array::from_fn(|i| {
            let k = i32::try_from(i).expect("small") + 3;
            let factorial: f64 = (1..=k).map(f64::from).product();
            let sign = if k % 2 == 1 { 1.0 } else { -1.0 };
            sign * (2.0_f64.powi(k - 1) - 2.0) / factorial
        })
    })
}

/// The Hull–White convexity bias of a futures quote: the futures rate less
/// the forward rate for a contract whose term rate fixes at `t` and runs to
/// `maturity` (years from today), at `futures_price` (`100 − 100 · rate`) —
/// the Hull-White convexity bias, the rates simple over `T − t`:
/// `1 + τF_fut = (1 + τF_fwd)·e^Λ`, `Λ` by
/// [`hull_white_convexity_exponent`].
#[must_use]
pub fn hull_white_convexity_bias(
    futures_price: f64,
    t: f64,
    maturity: f64,
    sigma: f64,
    mean_reversion: f64,
) -> f64 {
    let tau = maturity - t;
    let futures = (100.0 - futures_price) / 100.0;
    let growth = hull_white_convexity_exponent(t, maturity, sigma, mean_reversion).exp();
    let forward = ((1.0 + tau * futures) / growth - 1.0) / tau;
    futures - forward
}

#[cfg(test)]
mod series_tests {
    /// The tables hold the series coefficients, checked against values
    /// worked by hand: `1/(k+1)!` and `(−1)^{k+1}(2^{k−1} − 2)/k!`.
    #[test]
    fn the_series_tables_are_the_per_term_coefficients() {
        let close = |got: f64, want: f64, what: &str| {
            assert!(
                (got - want).abs() <= 4.0 * f64::EPSILON * want.abs(),
                "{what}: {got} vs {want}"
            );
        };
        let phi1 = super::phi1_coefficients();
        // 1/1!, 1/2!, 1/3!, 1/4!, 1/5! and 1/21!.
        close(phi1[0], 1.0, "phi1 k=0");
        close(phi1[1], 0.5, "phi1 k=1");
        close(phi1[2], 1.0 / 6.0, "phi1 k=2");
        close(phi1[3], 1.0 / 24.0, "phi1 k=3");
        close(phi1[4], 1.0 / 120.0, "phi1 k=4");
        close(phi1[20], 1.0 / 51_090_942_171_709_440_000.0, "phi1 k=20");
        let in_period = super::in_period_coefficients();
        // k=3: 2/6; k=4: −6/24; k=5: 14/120; k=6: −30/720; k=20: −524286/20!.
        close(in_period[0], 1.0 / 3.0, "in-period k=3");
        close(in_period[1], -0.25, "in-period k=4");
        close(in_period[2], 7.0 / 60.0, "in-period k=5");
        close(in_period[3], -1.0 / 24.0, "in-period k=6");
        close(
            in_period[17],
            -524_286.0 / 2_432_902_008_176_640_000.0,
            "in-period k=20",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HullWhite, coupon_bond_option, payer_swaption, receiver_swaption, sigma_from_price,
        zero_bond_option,
    };
    use crate::curves::discount::{PiecewiseDiscount, YieldCurve};
    use crate::curves::family::Curve;
    use crate::models::analytic::OptionKind;
    use crate::qad::{Adjoint, FirstOrderForward, Tape};
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }
    fn curve() -> Curve {
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                r(),
                &[
                    (d(2027, 1, 1), 0.9700),
                    (d(2029, 1, 1), 0.9000),
                    (d(2031, 1, 1), 0.8400),
                    (d(2036, 1, 1), 0.7000),
                ],
            )
            .expect("well formed"),
        )
    }
    fn model() -> HullWhite {
        HullWhite::new(0.03, 0.010).expect("well formed")
    }
    const EXPIRY: (i32, u32, u32) = (2029, 1, 1);
    const MATURITY: (i32, u32, u32) = (2036, 1, 1);

    fn expiry() -> Date {
        d(EXPIRY.0, EXPIRY.1, EXPIRY.2)
    }
    fn maturity() -> Date {
        d(MATURITY.0, MATURITY.1, MATURITY.2)
    }

    #[test]
    fn a_degenerate_model_is_refused() {
        assert!(HullWhite::new(0.0, 0.01).is_err());
        assert!(HullWhite::new(-0.01, 0.01).is_err());
        assert!(HullWhite::new(0.03, -0.01).is_err());
    }

    /// Put-call parity for a bond option: `C − P = P(0,S) − K·P(0,T)`.
    #[test]
    fn the_bond_option_satisfies_put_call_parity() {
        let c = curve();
        let v = c.view::<f64>();
        let strike = 0.80;
        let call: f64 = zero_bond_option(
            &model().lift(),
            &v,
            expiry(),
            maturity(),
            strike,
            OptionKind::Call,
        )
        .expect("prices");
        let put: f64 = zero_bond_option(
            &model().lift(),
            &v,
            expiry(),
            maturity(),
            strike,
            OptionKind::Put,
        )
        .expect("prices");
        let forward_value = v.discount(maturity()).expect("prices")
            - strike * v.discount(expiry()).expect("prices");
        assert!(
            (call - put - forward_value).abs() < 1e-12,
            "{call} − {put} != {forward_value}"
        );
    }

    /// Zero volatility leaves no optionality: the option is worth its forward
    /// value when in the money and nothing when out.
    #[test]
    fn a_zero_volatility_option_is_intrinsic() {
        let c = curve();
        let v = c.view::<f64>();
        let flat = HullWhite::new(0.03, 0.0).expect("well formed");
        let deep_itm: f64 = zero_bond_option(
            &flat.lift(),
            &v,
            expiry(),
            maturity(),
            0.10,
            OptionKind::Call,
        )
        .expect("prices");
        let expected =
            v.discount(maturity()).expect("prices") - 0.10 * v.discount(expiry()).expect("prices");
        assert!(
            (deep_itm - expected).abs() < 1e-12,
            "{deep_itm} vs {expected}"
        );

        let deep_otm: f64 = zero_bond_option(
            &flat.lift(),
            &v,
            expiry(),
            maturity(),
            5.0,
            OptionKind::Call,
        )
        .expect("prices");
        assert_eq!(deep_otm, 0.0);
    }

    /// More volatility is worth more — monotone in the parameter the
    /// calibration solves for, which is what makes the solve well posed.
    #[test]
    fn the_option_is_monotone_in_volatility() {
        let c = curve();
        let v = c.view::<f64>();
        let mut last = -1.0_f64;
        for sigma in [0.0, 0.004, 0.008, 0.012, 0.020] {
            let m = HullWhite::new(0.03, sigma).expect("well formed");
            let price: f64 =
                zero_bond_option(&m.lift(), &v, expiry(), maturity(), 0.80, OptionKind::Call)
                    .expect("prices");
            assert!(price > last, "{sigma}: {price} did not exceed {last}");
            last = price;
        }
    }

    #[test]
    fn one_engine_serves_every_mode() {
        let c = curve();
        let passive: f64 = zero_bond_option(
            &model().lift(),
            &c.view::<f64>(),
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
        )
        .expect("prices");
        let mut tape = Tape::<f64>::empty();
        let reverse = {
            let _rec = tape.record();
            zero_bond_option(
                &model().lift(),
                &c.view::<Adjoint<f64>>(),
                expiry(),
                maturity(),
                0.80,
                OptionKind::Call,
            )
            .expect("prices")
            .value()
        };
        let forward = zero_bond_option(
            &model().lift(),
            &c.view::<FirstOrderForward<f64>>(),
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
        )
        .expect("prices")
        .value();
        assert_eq!(passive, reverse);
        assert_eq!(passive, forward);
    }

    /// The curve's sensitivity flows through the option, because both discount
    /// factors are read live rather than snapshotted at calibration.
    #[test]
    fn the_option_carries_the_curves_sensitivity() {
        let c = curve();
        for i in 0..c.parameter_count() {
            let seeded = c
                .view_seeded::<FirstOrderForward<f64>>(i)
                .expect("a pillar");
            let priced = zero_bond_option(
                &model().lift(),
                &seeded,
                expiry(),
                maturity(),
                0.80,
                OptionKind::Call,
            )
            .expect("prices");

            let h = 1e-7;
            let moved = |sign: f64| -> f64 {
                let mut p = c.parameters().to_vec();
                p[i] += sign * h;
                let Curve::Piecewise(pw) = &c else {
                    unreachable!()
                };
                let bumped = Curve::Piecewise(pw.with_parameters(&p).expect("same shape"));
                zero_bond_option(
                    &model().lift(),
                    &bumped.view::<f64>(),
                    expiry(),
                    maturity(),
                    0.80,
                    OptionKind::Call,
                )
                .expect("prices")
            };
            let fd = (moved(1.0) - moved(-1.0)) / (2.0 * h);
            let rel = (priced.first_derivative() - fd).abs() / fd.abs().max(1e-8);
            assert!(
                rel < 1e-5,
                "pillar {i}: {} vs {fd}",
                priced.first_derivative()
            );
        }
    }

    /// The calibration solve records nothing.
    ///
    /// Two hundred bisection steps, each a full repricing, evaluated through a
    /// derivative-free view while a recording is open. The statement count is
    /// unchanged, which is the property that stands in for switching the tape off.
    #[test]
    fn the_calibration_solve_records_nothing() {
        let c = curve();
        let target = 0.0125_f64;

        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut params: Vec<Adjoint<f64>> =
            c.parameters().iter().copied().map(Adjoint::from).collect();
        Adjoint::ensure_recorded_all(&mut params, &mut tape);
        let active = c.view_with(&params).expect("the curve's own count");
        // Prime the tape so the count is not trivially zero either side.
        let _ = active.discount(maturity()).expect("prices");

        let before = tape.statement_count();
        let solved = sigma_from_price(
            &model(),
            &c.view::<f64>(),
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
            target,
        )
        .expect("within range");
        let after = tape.statement_count();

        assert_eq!(
            before,
            after,
            "the solve recorded {} statements",
            after - before
        );
        assert!(solved.value > 0.0 && solved.value < 2.0, "{}", solved.value);
    }

    /// The solve round-trips: the sigma it returns reprices the target.
    #[test]
    fn the_calibration_solve_round_trips() {
        let c = curve();
        let v = c.view::<f64>();
        let target: f64 = zero_bond_option(
            &model().lift(),
            &v,
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
        )
        .expect("prices");
        let solved = sigma_from_price(
            &model(),
            &v,
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
            target,
        )
        .expect("within range");
        assert!(
            (solved.value - model().sigma.value_at(0.0)).abs() < 1e-8,
            "{} vs {}",
            solved.value,
            model().sigma.value_at(0.0)
        );
    }

    /// The solved parameter carries the sensitivity its calibration
    /// condition implies.
    ///
    /// Checked against the thing a tape splice would have produced: the total
    /// derivative `dSigma/dPrice` of the same implicit relationship, obtained by
    /// re-solving at a bumped target. If the two agree, the implicit-function
    /// derivative is carrying what splicing would have carried.
    #[test]
    fn the_solved_derivative_matches_a_resolved_derivative() {
        let c = curve();
        let v = c.view::<f64>();
        let target: f64 = zero_bond_option(
            &model().lift(),
            &v,
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
        )
        .expect("prices");
        let solved = sigma_from_price(
            &model(),
            &v,
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
            target,
        )
        .expect("within range");

        // The same derivative, obtained by re-solving at a bumped target — what
        // a tape-spliced value would have had to agree with.
        let h = 1e-8 * target.max(1e-6);
        let up = sigma_from_price(
            &model(),
            &v,
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
            target + h,
        )
        .expect("within range")
        .value;
        let down = sigma_from_price(
            &model(),
            &v,
            expiry(),
            maturity(),
            0.80,
            OptionKind::Call,
            target - h,
        )
        .expect("within range")
        .value;
        let resolved = (up - down) / (2.0 * h);

        let rel = (solved.d_value_d_price - resolved).abs() / resolved.abs();
        assert!(
            rel < 1e-3,
            "solved {} vs re-solved {resolved}",
            solved.d_value_d_price
        );
    }

    /// A target no volatility can produce is reported, not fitted to.
    ///
    /// Note what is *not* unreachable: zero. This option is out of the money, so
    /// zero volatility genuinely prices it at zero, and the solve says so rather
    /// than refusing a fit it can make.
    #[test]
    fn an_unreachable_target_has_no_calibration() {
        let c = curve();
        let v = c.view::<f64>();
        let solve = |target: f64| {
            sigma_from_price(
                &model(),
                &v,
                expiry(),
                maturity(),
                0.80,
                OptionKind::Call,
                target,
            )
        };
        // Below the zero-volatility price: no volatility makes an option cheaper.
        assert!(solve(-0.001).is_none());
        // Above anything two hundred percent volatility can reach.
        assert!(solve(10.0).is_none());
        // And the boundary itself is a fit, not a refusal.
        let floor = solve(0.0).expect("zero is reachable for an OTM option");
        assert!(floor.value >= 0.0);
        assert_eq!(floor.d_value_d_price, 0.0, "the floor has no slope");
    }

    // --- Jamshidian -----------------------------------------------------------

    /// The annual fixed schedule from expiry to maturity: dates and accruals.
    fn schedule() -> (Vec<Date>, Vec<f64>) {
        let dates = vec![d(2030, 1, 1), d(2031, 1, 1), d(2032, 1, 1), d(2033, 1, 1)];
        let mut taus = Vec::new();
        let mut prev = expiry();
        for date in &dates {
            taus.push(crate::curves::discount::year_fraction(prev, *date).expect("ordered"));
            prev = *date;
        }
        (dates, taus)
    }

    /// A single-flow coupon bond IS a zero-coupon bond: the decomposition has
    /// one term and must reduce to the zero-bond option exactly.
    #[test]
    fn a_single_flow_bond_option_is_the_zero_bond_option() {
        let c = curve();
        let v = c.view::<f64>();
        let via_jamshidian: f64 = coupon_bond_option(
            &model().lift(),
            &v,
            expiry(),
            &[maturity()],
            &[1.0],
            0.80,
            OptionKind::Put,
        )
        .expect("prices");
        let direct: f64 = zero_bond_option(
            &model().lift(),
            &v,
            expiry(),
            maturity(),
            0.80,
            OptionKind::Put,
        )
        .expect("prices");
        assert!(
            (via_jamshidian - direct).abs() < 1e-13,
            "{via_jamshidian} vs {direct}"
        );
    }

    /// Receiver − payer is the forward swap: `Σ c_i P(0,t_i) − P(0,T)` at par.
    #[test]
    fn swaptions_satisfy_put_call_parity() {
        let c = curve();
        let v = c.view::<f64>();
        let (dates, taus) = schedule();
        let k = 0.04;
        let payer: f64 =
            payer_swaption(&model().lift(), &v, expiry(), &dates, &taus, k).expect("prices");
        let receiver: f64 =
            receiver_swaption(&model().lift(), &v, expiry(), &dates, &taus, k).expect("prices");
        let mut forward_swap = -v.discount(expiry()).expect("prices");
        for (date, tau) in dates.iter().zip(&taus) {
            forward_swap += k * tau * v.discount(*date).expect("prices");
        }
        forward_swap += v
            .discount(*dates.last().expect("non-empty"))
            .expect("prices");
        assert!(
            (receiver - payer - forward_swap).abs() < 1e-12,
            "{receiver} − {payer} != {forward_swap}"
        );
    }

    /// The envelope check: the strikes are constants in the mode, and the
    /// curve sensitivity still matches a full bump — which fails if the
    /// decomposition were not exact at the solved critical rate.
    #[test]
    fn the_constant_strikes_lose_nothing_at_the_critical_rate() {
        let c = curve();
        let (dates, taus) = schedule();
        for i in 0..c.parameter_count() {
            let seeded = c
                .view_seeded::<FirstOrderForward<f64>>(i)
                .expect("a pillar");
            let priced = payer_swaption(&model().lift(), &seeded, expiry(), &dates, &taus, 0.04)
                .expect("prices");
            let h = 1e-6;
            let moved = |sign: f64| -> f64 {
                let mut p = c.parameters().to_vec();
                p[i] += sign * h;
                let Curve::Piecewise(pw) = &c else {
                    unreachable!()
                };
                let bumped = Curve::Piecewise(pw.with_parameters(&p).expect("same shape"));
                payer_swaption(
                    &model().lift(),
                    &bumped.view::<f64>(),
                    expiry(),
                    &dates,
                    &taus,
                    0.04,
                )
                .expect("prices")
            };
            let fd = (moved(1.0) - moved(-1.0)) / (2.0 * h);
            // A pillar before expiry has no effect on the swaption: both sides
            // are zero to round-off, and the floor keeps that from dividing.
            let rel = (priced.first_derivative() - fd).abs() / fd.abs().max(1e-6);
            assert!(
                rel < 1e-4,
                "pillar {i}: {} vs {fd}",
                priced.first_derivative()
            );
        }
    }

    /// And volatility sensitivity flows through the parameters in the mode.
    #[test]
    fn the_swaption_carries_sigma_sensitivity() {
        let c = curve();
        let (dates, taus) = schedule();
        let seeded = crate::models::hull_white::HullWhiteParameters::flat(
            FirstOrderForward::from(0.03),
            FirstOrderForward::with_derivative(0.010, 1.0),
        );
        let priced = payer_swaption(
            &seeded,
            &c.view::<FirstOrderForward<f64>>(),
            expiry(),
            &dates,
            &taus,
            0.04,
        )
        .expect("prices");
        let at = |sigma: f64| -> f64 {
            let m = HullWhite::new(0.03, sigma).expect("well formed");
            payer_swaption(&m.lift(), &c.view::<f64>(), expiry(), &dates, &taus, 0.04)
                .expect("prices")
        };
        let h = 1e-6;
        let fd = (at(0.010 + h) - at(0.010 - h)) / (2.0 * h);
        assert!(
            (priced.first_derivative() - fd).abs() < 1e-6 * fd.abs().max(1.0),
            "dV/dσ {} vs {fd}",
            priced.first_derivative()
        );
        assert!(fd > 0.0, "a swaption is long volatility");
    }

    /// The in-period variance's series and closed form meet at the switch,
    /// and both tend to Ho–Lee's `τ³/3`.
    #[test]
    fn the_in_period_variance_is_continuous_across_its_series() {
        let tau = 0.25;
        let closed = |a: f64| {
            let b = (1.0 - (-a * tau).exp()) / a;
            let b2 = (1.0 - (-2.0 * a * tau).exp()) / (2.0 * a);
            (tau - 2.0 * b + b2) / (a * a)
        };
        for a in [
            0.5 / tau - 1e-9,
            0.5 / tau + 1e-9,
            -0.5 / tau + 1e-9,
            1.5,
            0.8,
        ] {
            let v: f64 = super::in_period_variance(tau, a);
            assert!((v - closed(a)).abs() < 1e-13 * v, "{a}: {v} {}", closed(a));
        }
        let near: f64 = super::in_period_variance(tau, 1e-12);
        assert!((near - tau * tau * tau / 3.0).abs() < 1e-14, "{near}");
        let at_zero: f64 = super::in_period_variance(tau, 0.0);
        assert!((at_zero - tau * tau * tau / 3.0).abs() < 1e-18, "{at_zero}");
    }
}
