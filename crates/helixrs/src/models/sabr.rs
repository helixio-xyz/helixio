//! SABR implied volatilities and the at-the-money α solve that lets a surface be
//! parameterised by the ATM vol a desk quotes.
//!
//! The model is `dF = α̂(F + s)^β dW₁`, `dα̂ = να̂ dW₂`, `dW₁dW₂ = ρ dt`, under
//! the forward's own measure. Three readings of its implied vol:
//!
//! - [`SabrFormula::HaganLognormal`] — eq. 2.17a: a Black vol of `F + s`
//!   struck at `K + s`.
//! - [`SabrFormula::HaganNormal`] — eq. B.69a: a Bachelier vol, forward and
//!   strike shifted by `s`.
//! - [`SabrFormula::NormalBetaZero`] — eq. B.59a with a constant local vol:
//!   `α·ζ/x(ζ)·(1 + (2 − 3ρ²)ν²τ/24)`, `ζ = (ν/α)(F − K)`. Defined at any
//!   forward and strike, negative ones included; β and the shift are not read.
//!
//! **Stability.** Every expression is generic in the AD scalar and stays exact
//! where the closed form is 0/0 or cancels:
//!
//! - at the money `z/x(z)` is its Taylor series
//!   `1 − ρz/2 + (2 − 3ρ²)z²/12 + (5ρ − 6ρ³)z³/24` (from the Legendre series
//!   of `1/√(1 − 2ρu + u²)`, exact through third order, so `SecondOrderForward` is exact
//!   there), and `ln(F/K)` is `ln_1p((F − K)/K)`;
//! - `x(z)` is taken as `ln_1p` of its excess over one, with `√B − 1` written
//!   `(z² − 2ρz)/(√B + 1)`; for `z < 0`, where `√B + z − ρ` cancels, in its
//!   conjugate form `ln[(1 + ρ)/(√B − z + ρ)]` (the identity
//!   `B − (z − ρ)² = 1 − ρ²`), so no branch takes the log of a cancelled sum;
//! - a vol the expansion's correction takes to zero or below is refused, not
//!   floored: a floored branch is one an adjoint would differentiate silently.
//!
//! **Argument order** is (α, β, ρ, ν) throughout helixio; a fixture stated
//! in another order maps it explicitly.

use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;

/// Below this `|z|` the ratio `z/x(z)` is its Taylor series through `z³`. Its
/// truncation is `O(z⁴)` and the closed form's own round-off `O(ε/z)`; both
/// are under 1e-12 at the switch.
const SMALL_Z: f64 = 5e-4;

/// The largest `|ρ|` admitted: at `±1` the map `x(z)` is singular.
pub(crate) const RHO_BOUND: f64 = 0.9999;

/// Which expansion of the SABR implied vol is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SabrFormula {
    /// Hagan 2002 eq. 2.17a: a (shifted) Black vol.
    HaganLognormal,
    /// Hagan 2002 eq. B.69a: a (shifted) Bachelier vol.
    HaganNormal,
    /// Hagan 2002 eq. B.59a with a constant local vol — a Bachelier vol at any
    /// forward and strike.
    NormalBetaZero,
}

impl_vocabulary! {
    SabrFormula, "SABR formula";
    HaganLognormal => "hagan_lognormal";
    HaganNormal    => "hagan_normal";
    NormalBetaZero => "normal_beta_zero";
}

impl SabrFormula {
    /// Whether the formula's vol is a Bachelier (normal) vol.
    #[must_use]
    pub fn is_normal(self) -> bool {
        !matches!(self, SabrFormula::HaganLognormal)
    }
}

/// SABR inputs the formulas cannot evaluate.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum SabrError {
    /// A parameter outside the model's domain.
    Parameter {
        /// Which: `alpha`, `beta`, `rho`, `nu` or `shift`.
        name: &'static str,
        /// Its value.
        value: f64,
    },
    /// A shifted forward or strike at or below zero, which the lognormal and
    /// shifted normal expansions take a power or a log of.
    Domain {
        /// The shifted forward.
        forward: f64,
        /// The shifted strike.
        strike: f64,
    },
    /// The expansion's correction took the vol to zero or below.
    NonPositiveVol {
        /// The formula.
        formula: SabrFormula,
        /// The vol it produced.
        vol: f64,
    },
    /// No positive α reproduces the ATM vol.
    NoAlpha {
        /// The ATM vol asked for.
        atm_vol: f64,
    },
}

impl std::fmt::Display for SabrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SabrError::Parameter { name, value } => write!(
                f,
                "SABR {name} = {value} is outside the model: alpha > 0, beta in [0, 1], \
                 |rho| < {RHO_BOUND}, nu >= 0"
            ),
            SabrError::Domain { forward, strike } => write!(
                f,
                "a shifted SABR expansion needs a positive shifted forward and strike; \
                 got {forward} and {strike}"
            ),
            SabrError::NonPositiveVol { formula, vol } => write!(
                f,
                "the {} expansion takes the vol to {vol} at these parameters",
                formula.code()
            ),
            SabrError::NoAlpha { atm_vol } => {
                write!(f, "no positive SABR alpha reproduces the ATM vol {atm_vol}")
            }
        }
    }
}

impl std::error::Error for SabrError {}

/// The SABR parameters a smile is read at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SabrParams<R> {
    /// The initial vol, in the formula's units.
    pub alpha: R,
    /// The CEV exponent — configuration, not risk.
    pub beta: f64,
    /// The correlation of the forward and its vol.
    pub rho: R,
    /// The vol of vol.
    pub nu: R,
    /// The displacement added to the forward and the strike.
    pub shift: f64,
}

fn check<R: Scalar>(formula: SabrFormula, p: &SabrParams<R>) -> Result<(), SabrError> {
    let bad = |name, value| Err(SabrError::Parameter { name, value });
    if !(p.alpha.value() > 0.0 && p.alpha.value().is_finite()) {
        return bad("alpha", p.alpha.value());
    }
    if !(p.nu.value() >= 0.0 && p.nu.value().is_finite()) {
        return bad("nu", p.nu.value());
    }
    if p.rho.value().is_nan() || p.rho.value().abs() >= RHO_BOUND {
        return bad("rho", p.rho.value());
    }
    if formula != SabrFormula::NormalBetaZero {
        if !(0.0..=1.0).contains(&p.beta) {
            return bad("beta", p.beta);
        }
        if !p.shift.is_finite() {
            return bad("shift", p.shift);
        }
    }
    Ok(())
}

/// `z / x(z)`, `x(z) = ln[(√(1 − 2ρz + z²) + z − ρ)/(1 − ρ)]`, stable at every
/// `z`: its Taylor series near zero, the conjugate form for `z < 0`.
fn z_over_x<R: Scalar>(z: R, rho: R) -> R {
    if z.value().abs() < SMALL_Z {
        let two = R::from(2.0);
        let rho2 = rho * rho;
        return R::multiplicative_identity() - rho * z * 0.5
            + (two - rho2 * 3.0) * z * z / 12.0
            + rho * (R::from(5.0) - rho2 * 6.0) * z * z * z / 24.0;
    }
    // B − 1 = (z² − 2ρz)/(B + 1), without the cancellation of B − 1 itself;
    // each branch is then ln_1p of a quantity that does not cancel.
    let b = (R::multiplicative_identity() - rho * z * 2.0 + z * z).sqrt();
    let b_less_one = (z * z - rho * z * 2.0) / (b + R::multiplicative_identity());
    let x = if z.value() < 0.0 {
        -((b_less_one - z) / (R::multiplicative_identity() + rho)).ln_1p()
    } else {
        ((b_less_one + z) / (R::multiplicative_identity() - rho)).ln_1p()
    };
    z / x
}

/// `ln(f/k)` for positive `f`, `k`, as `ln_1p((f − k)/k)`.
fn log_moneyness<R: Scalar>(f: R, k: R) -> R {
    ((f - k) / k).ln_1p()
}

/// `x^e` for positive `x`.
fn pow<R: Scalar>(x: R, e: f64) -> R {
    if e == 0.0 {
        return R::multiplicative_identity();
    }
    if e == 1.0 {
        return x;
    }
    if e == 0.5 {
        return x.sqrt();
    }
    if e == 0.25 {
        return x.sqrt().sqrt();
    }
    (x.ln() * e).exponential()
}

/// The SABR implied vol of `strike` at `forward` and `expiry_years` under
/// `formula`.
///
/// # Errors
/// [`SabrError::Parameter`] for α ≤ 0, ν < 0, |ρ| ≥ `RHO_BOUND` or β outside
/// [0, 1]; [`SabrError::Domain`] for a shifted forward or strike ≤ 0 under the
/// shifted formulas; [`SabrError::NonPositiveVol`] where the expansion's
/// correction takes the vol to zero or below.
pub fn sabr_implied_vol<R: Scalar>(
    formula: SabrFormula,
    forward: R,
    strike: R,
    expiry_years: f64,
    p: &SabrParams<R>,
) -> Result<R, SabrError> {
    check(formula, p)?;
    StrikeTerms::new(formula, forward, strike, p.beta, p.shift)?.vol(
        formula,
        expiry_years.max(0.),
        p,
        |x| x,
    )
}

/// Strike terms independent of alpha, rho and nu. A calibration slice can
/// retain these in f64 while the public pricer keeps forward and strike active.
#[derive(Clone, Copy)]
pub(crate) enum StrikeTerms<R> {
    NormalZero(R),
    Hagan {
        log: R,
        half: R,
        full: R,
        denominator: R,
        normal: Option<(R, R)>,
    },
}

impl<R: Scalar> StrikeTerms<R> {
    pub(crate) fn new(
        formula: SabrFormula,
        forward: R,
        strike: R,
        beta: f64,
        shift: f64,
    ) -> Result<Self, SabrError> {
        if formula == SabrFormula::NormalBetaZero {
            return Ok(Self::NormalZero(forward - strike));
        }
        let (f, k) = (forward + shift, strike + shift);
        if !(f.value() > 0. && k.value() > 0.) {
            return Err(SabrError::Domain {
                forward: f.value(),
                strike: k.value(),
            });
        }
        let b = 1. - beta;
        let log = log_moneyness(f, k);
        let square = log * log;
        let series =
            |c2: f64, c4: f64| R::multiplicative_identity() + square * c2 + square * square * c4;
        let fk = f * k;
        Ok(Self::Hagan {
            log,
            half: pow(fk, b / 2.),
            full: pow(fk, b),
            denominator: series(b * b / 24., b.powi(4) / 1920.),
            normal: (formula == SabrFormula::HaganNormal)
                .then(|| (pow(fk, beta / 2.), series(1. / 24., 1. / 1920.))),
        })
    }

    // Lift cached constants only when entering a derivative mode.
    #[inline]
    fn vol<T: Scalar>(
        &self,
        formula: SabrFormula,
        t: f64,
        p: &SabrParams<T>,
        lift: impl Fn(R) -> T,
    ) -> Result<T, SabrError> {
        let (alpha, rho, nu, beta) = (p.alpha, p.rho, p.nu, p.beta);
        let rho_term = (T::from(2.) - rho * rho * 3.) * nu * nu / 24.;
        let vol = match *self {
            Self::NormalZero(diff) => {
                alpha
                    * z_over_x(nu / alpha * lift(diff), rho)
                    * (T::multiplicative_identity() + rho_term * t)
            }
            Self::Hagan {
                log,
                half,
                full,
                denominator,
                normal,
            } => {
                let half = lift(half);
                let zx = z_over_x(nu / alpha * half * lift(log), rho);
                let skew = rho * nu * alpha * beta / (half * 4.);
                let (factor, lead) = if let Some((power, series)) = normal {
                    (
                        -beta * (2. - beta) / 24.,
                        alpha * lift(power) * lift(series) / lift(denominator),
                    )
                } else {
                    let b = 1. - beta;
                    (b * b / 24., alpha / (half * lift(denominator)))
                };
                let curvature = alpha * alpha * factor / lift(full);
                lead * zx * (T::multiplicative_identity() + (curvature + skew + rho_term) * t)
            }
        };
        if vol.value() > 0. && vol.value().is_finite() {
            Ok(vol)
        } else {
            Err(SabrError::NonPositiveVol {
                formula,
                vol: vol.value(),
            })
        }
    }
}

/// Validate the parameters once for the entire slice.
pub(crate) fn smile_into<R: Scalar>(
    formula: SabrFormula,
    terms: &[StrikeTerms<f64>],
    expiry: f64,
    params: &SabrParams<R>,
    out: &mut Vec<R>,
) -> Result<(), SabrError> {
    check(formula, params)?;
    for point in terms {
        out.push(point.vol(formula, expiry.max(0.), params, R::from)?);
    }
    Ok(())
}

/// The ATM cubic `c₁α³ + c₂α² + c₃α + c₄` (West 2005) whose root is the α that
/// reproduces `atm_vol` at `forward` — `σ_ATM(α)` multiplied through by the
/// ATM factor. Coefficients in the mode.
#[allow(clippy::too_many_arguments)]
pub(crate) fn atm_cubic<R: Scalar>(
    formula: SabrFormula,
    forward: R,
    atm_vol: R,
    expiry_years: f64,
    beta: f64,
    rho: R,
    nu: R,
    shift: f64,
) -> [R; 4] {
    let t = expiry_years.max(0.0);
    let c3 = R::multiplicative_identity() + (R::from(2.0) - rho * rho * 3.0) * nu * nu * (t / 24.0);
    match formula {
        SabrFormula::NormalBetaZero => {
            [R::additive_identity(), R::additive_identity(), c3, -atm_vol]
        }
        SabrFormula::HaganLognormal | SabrFormula::HaganNormal => {
            let f = forward + shift;
            let b1 = 1.0 - beta;
            let f_b1 = pow(f, b1);
            let c2 = rho * nu * (beta * t / 4.0) / f_b1;
            if formula == SabrFormula::HaganLognormal {
                let c1 = R::from(b1 * b1 * t / 24.0) / (f_b1 * f_b1);
                [c1, c2, c3, -(atm_vol * f_b1)]
            } else {
                let c1 = R::from((beta * beta - 2.0 * beta) * t / 24.0) / (f_b1 * f_b1);
                [c1, c2, c3, -(atm_vol / pow(f, beta))]
            }
        }
    }
}

fn cubic_at<R: Scalar>(c: &[R; 4], a: R) -> (R, R) {
    let value = ((c[0] * a + c[1]) * a + c[2]) * a + c[3];
    let slope = (c[0] * a * 3.0 + c[1] * 2.0) * a + c[2];
    (value, slope)
}

/// The real roots of `a x³ + b x² + c x + d`, degenerating to the quadratic and
/// linear cases when the leading coefficients vanish.
fn real_roots(a: f64, b: f64, c: f64, d: f64) -> Vec<f64> {
    let scale = a.abs().max(b.abs()).max(c.abs()).max(d.abs());
    if a.abs() <= 1e-14 * scale {
        if b.abs() <= 1e-14 * scale {
            return if c == 0.0 { Vec::new() } else { vec![-d / c] };
        }
        let disc = c * c - 4.0 * b * d;
        if disc < 0.0 {
            return Vec::new();
        }
        let q = -0.5 * (c + c.signum() * disc.sqrt());
        let mut roots = vec![q / b];
        if q != 0.0 {
            roots.push(d / q);
        }
        return roots;
    }
    // Depressed cubic t³ + pt + q by x = t − b/3a.
    let (b, c, d) = (b / a, c / a, d / a);
    let p = c - b * b / 3.0;
    let q = 2.0 * b * b * b / 27.0 - b * c / 3.0 + d;
    let shift = -b / 3.0;
    let disc = q * q / 4.0 + p * p * p / 27.0;
    if disc > 0.0 {
        let s = disc.sqrt();
        vec![(-q / 2.0 + s).cbrt() + (-q / 2.0 - s).cbrt() + shift]
    } else {
        let r = (-p / 3.0).max(0.0).sqrt();
        if r == 0.0 {
            return vec![shift];
        }
        let phi = (-q / (2.0 * r * r * r)).clamp(-1.0, 1.0).acos();
        (0..3)
            .map(|k| {
                2.0 * r * ((phi + 2.0 * std::f64::consts::PI * f64::from(k)) / 3.0).cos() + shift
            })
            .collect()
    }
}

/// The α that reproduces `atm_vol` at `forward`: the smallest positive real
/// root of the ATM cubic, polished by Newton on passive values, then carried
/// into the mode by two Newton steps on the cubic with its coefficients in the
/// mode — exact derivatives to second order (the implicit function theorem,
/// without differentiating a root search).
///
/// # Errors
/// [`SabrError::NoAlpha`] where no positive root exists; [`SabrError::Domain`]
/// for a shifted forward ≤ 0 under a shifted formula.
#[allow(clippy::too_many_arguments)]
pub fn alpha_from_atm<R: Scalar>(
    formula: SabrFormula,
    forward: R,
    atm_vol: R,
    expiry_years: f64,
    beta: f64,
    rho: R,
    nu: R,
    shift: f64,
) -> Result<R, SabrError> {
    if formula != SabrFormula::NormalBetaZero && forward.value() + shift <= 0.0 {
        return Err(SabrError::Domain {
            forward: forward.value() + shift,
            strike: forward.value() + shift,
        });
    }
    let c = atm_cubic(
        formula,
        forward,
        atm_vol,
        expiry_years,
        beta,
        rho,
        nu,
        shift,
    );
    let root = alpha_root(c.map(|x| x.value()), atm_vol.value())?;
    Ok(lift_alpha(&c, root))
}

/// Select the same positive root for all derivative directions at a point.
pub(crate) fn alpha_root(cv: [f64; 4], atm_vol: f64) -> Result<f64, SabrError> {
    // On [0,2x] the nonlinear terms in the slope are bounded by
    // 4x|b|+12x²|a|. A bound below c/2 proves a unique first root
    // in this interval. Fall back to all real roots for other cubics.
    let [a, b, c, d] = cv;
    let x = -d / c;
    if c > 0. && x > 0. && x * (4. * b.abs() + 12. * x * a.abs()) < 0.5 * c {
        let mut y = x;
        for _ in 0..5 {
            let (v, slope) = cubic_at(&cv, y);
            let next = y - v / slope;
            if next <= 0. || next > 2. * x {
                break;
            }
            if (next - y).abs() <= 2. * f64::EPSILON * y {
                return Ok(next);
            }
            y = next;
        }
    }
    let mut root = real_roots(cv[0], cv[1], cv[2], cv[3])
        .into_iter()
        .filter(|x| x.is_finite() && *x > 0.0)
        .fold(f64::INFINITY, f64::min);
    if !root.is_finite() {
        return Err(SabrError::NoAlpha { atm_vol });
    }
    for _ in 0..8 {
        let (v, s) = cubic_at(&cv, root);
        if s == 0.0 {
            break;
        }
        let step = v / s;
        root -= step;
        if step.abs() <= 1e-16 * root.abs() {
            break;
        }
    }
    Ok(root)
}

/// Two active Newton updates carry the implicit first and second derivatives.
pub(crate) fn lift_alpha<R: Scalar>(c: &[R; 4], root: f64) -> R {
    let mut alpha = R::from(root);
    for _ in 0..2 {
        let (v, s) = cubic_at(c, alpha);
        alpha = alpha - v / s;
    }
    alpha
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qad::{FirstOrderForward, SecondOrderForward};

    fn params(alpha: f64, beta: f64, rho: f64, nu: f64, shift: f64) -> SabrParams<f64> {
        SabrParams {
            alpha,
            beta,
            rho,
            nu,
            shift,
        }
    }

    const FORMULAS: [SabrFormula; 3] = [
        SabrFormula::HaganLognormal,
        SabrFormula::HaganNormal,
        SabrFormula::NormalBetaZero,
    ];

    fn base(formula: SabrFormula) -> SabrParams<f64> {
        match formula {
            SabrFormula::HaganLognormal => params(0.3, 0.6, 0.01, 0.02, 0.0),
            SabrFormula::HaganNormal => params(0.04, 0.5, -0.3, 0.4, 0.01),
            SabrFormula::NormalBetaZero => params(0.0065, 0.0, 0.2, 0.35, 0.0),
        }
    }

    /// Synthetic wings from Hagan's lognormal formula, evaluated
    /// independently in 50-digit decimal arithmetic.
    #[test]
    fn synthetic_lognormal_wings() {
        let p = base(SabrFormula::HaganLognormal);
        for (strike, expected) in [
            (0.025, 1.203_952_506_725_613_7),
            (0.085, 0.937_100_049_219_866_6),
        ] {
            let vol = sabr_implied_vol(SabrFormula::HaganLognormal, 0.04, strike, 1.0, &p).unwrap();
            assert!(
                (vol - expected).abs() < 1e-12,
                "K {strike}: {vol} vs {expected}"
            );
        }
    }

    /// At the money the value and first and second strike derivatives are
    /// finite and agree with central differences of the neighbours.
    #[test]
    fn at_the_money_is_smooth_to_second_order() {
        for formula in FORMULAS {
            let p = base(formula);
            let f = if formula == SabrFormula::NormalBetaZero {
                -0.002
            } else {
                0.03
            };
            let v = |k: f64| sabr_implied_vol(formula, f, k, 2.0, &p).unwrap();
            let lift = SabrParams {
                alpha: SecondOrderForward::constant(p.alpha),
                beta: p.beta,
                rho: SecondOrderForward::constant(p.rho),
                nu: SecondOrderForward::constant(p.nu),
                shift: p.shift,
            };
            let forward_value = sabr_implied_vol(
                formula,
                SecondOrderForward::constant(f),
                SecondOrderForward::variable(f),
                2.0,
                &lift,
            )
            .unwrap();
            assert!((forward_value.value() - v(f)).abs() < 1e-15);
            let h = 1e-5;
            let d1 = (v(f + h) - v(f - h)) / (2.0 * h);
            let d2 = (v(f + h) - 2.0 * v(f) + v(f - h)) / (h * h);
            assert!(
                (forward_value.first_derivative() - d1).abs() < 1e-6 * d1.abs().max(1.0),
                "{formula:?}"
            );
            assert!(
                (forward_value.second_derivative() - d2).abs() < 1e-4 * d2.abs().max(1.0),
                "{formula:?}: {} vs {d2}",
                forward_value.second_derivative()
            );
        }
    }

    /// Across the switch to the Taylor branch `z/x(z)` is continuous: the two
    /// branches agree at the threshold to the series' truncation.
    #[test]
    fn the_taylor_branch_meets_the_closed_form() {
        for rho in [-0.9, -0.3, 0.0, 0.4, 0.95] {
            for z in [SMALL_Z, -SMALL_Z] {
                let series = z_over_x(z * (1.0 - 1e-9), rho);
                let closed = z_over_x(z * (1.0 + 1e-9), rho);
                assert!(
                    (series - closed).abs() < 1e-12,
                    "rho {rho} z {z}: {series} vs {closed}"
                );
            }
        }
    }

    #[test]
    fn the_deep_wing_does_not_cancel() {
        // A strongly negative z: the direct form would lose every digit.
        let p = params(0.02, 0.5, 0.95, 1.2, 0.0);
        let near = sabr_implied_vol(SabrFormula::HaganLognormal, 0.03, 1.5, 5.0, &p).unwrap();
        let nearer =
            sabr_implied_vol(SabrFormula::HaganLognormal, 0.03, 1.5000001, 5.0, &p).unwrap();
        assert!(near.is_finite() && near > 0.0);
        assert!((near - nearer).abs() < 1e-6 * near);
    }

    #[test]
    fn bad_inputs_are_refused() {
        let ok = base(SabrFormula::HaganLognormal);
        let refused =
            |p: SabrParams<f64>| sabr_implied_vol(SabrFormula::HaganLognormal, 0.03, 0.03, 1.0, &p);
        for p in [
            SabrParams { alpha: 0.0, ..ok },
            SabrParams { nu: -0.1, ..ok },
            SabrParams { rho: 0.99995, ..ok },
            SabrParams { beta: 1.2, ..ok },
        ] {
            assert!(matches!(refused(p), Err(SabrError::Parameter { .. })));
        }
        assert!(matches!(
            sabr_implied_vol(SabrFormula::HaganLognormal, -0.01, 0.03, 1.0, &ok),
            Err(SabrError::Domain { .. })
        ));
        // Shifted, the same negative forward prices.
        let shifted = SabrParams { shift: 0.02, ..ok };
        assert!(sabr_implied_vol(SabrFormula::HaganLognormal, -0.01, 0.03, 1.0, &shifted).is_ok());
        // Normal β = 0 prices at a negative forward and strike, unshifted.
        let n = base(SabrFormula::NormalBetaZero);
        assert!(sabr_implied_vol(SabrFormula::NormalBetaZero, -0.005, -0.01, 1.0, &n).is_ok());
        // A correction below −1: a huge positive skew term against a negative ρ.
        let wild = params(0.5, 1.0, -0.95, 4.0, 0.0);
        assert!(matches!(
            sabr_implied_vol(SabrFormula::HaganLognormal, 0.03, 0.03, 30.0, &wild),
            Err(SabrError::NonPositiveVol { .. })
        ));
    }

    #[test]
    fn alpha_round_trips_through_the_atm_vol() {
        for formula in FORMULAS {
            let p = base(formula);
            let f = if formula == SabrFormula::NormalBetaZero {
                -0.002
            } else {
                0.035
            };
            for t in [0.25, 2.0, 10.0] {
                let atm = sabr_implied_vol(formula, f, f, t, &p).unwrap();
                let alpha =
                    alpha_from_atm(formula, f, atm, t, p.beta, p.rho, p.nu, p.shift).unwrap();
                assert!(
                    (alpha - p.alpha).abs() < 1e-14 * p.alpha.max(1.0) * 10.0,
                    "{formula:?} {t}"
                );
                let back = sabr_implied_vol(formula, f, f, t, &SabrParams { alpha, ..p }).unwrap();
                assert!((back - atm).abs() < 1e-14, "{formula:?} {t}");
            }
        }
    }

    /// dα/d(σ_ATM, ρ, ν, F) through the mode agree with bumps, first and
    /// second order.
    #[test]
    fn alphas_derivatives_agree_with_bumps() {
        for formula in FORMULAS {
            let p = base(formula);
            let f = if formula == SabrFormula::NormalBetaZero {
                -0.002
            } else {
                0.035
            };
            let t = 5.0;
            let atm = sabr_implied_vol(formula, f, f, t, &p).unwrap();
            let x0 = [atm, p.rho, p.nu, f];
            let solve = |x: [f64; 4]| {
                alpha_from_atm(formula, x[3], x[0], t, p.beta, x[1], x[2], p.shift).unwrap()
            };
            for i in 0..4 {
                let lift = |j: usize| {
                    if j == i {
                        SecondOrderForward::variable(x0[j])
                    } else {
                        SecondOrderForward::constant(x0[j])
                    }
                };
                let forward_value = alpha_from_atm(
                    formula,
                    lift(3),
                    lift(0),
                    t,
                    p.beta,
                    lift(1),
                    lift(2),
                    p.shift,
                )
                .unwrap();
                let bumped = |d: f64| {
                    let mut x = x0;
                    x[i] += d;
                    solve(x)
                };
                let h = 1e-5 * x0[i].abs().max(1e-2);
                let d1 = (bumped(h) - bumped(-h)) / (2.0 * h);
                // The second derivative against a central difference of the
                // exact first derivative, which carries no bump round-off.
                let slope = |d: f64| {
                    let mut x = x0;
                    x[i] += d;
                    let lift = |j: usize| {
                        FirstOrderForward::with_derivative(x[j], f64::from(u8::from(j == i)))
                    };
                    alpha_from_atm(
                        formula,
                        lift(3),
                        lift(0),
                        t,
                        p.beta,
                        lift(1),
                        lift(2),
                        p.shift,
                    )
                    .unwrap()
                    .first_derivative()
                };
                let h2 = 1e-4 * x0[i].abs().max(1e-2);
                let d2 = (slope(h2) - slope(-h2)) / (2.0 * h2);
                assert!(
                    (forward_value.first_derivative() - d1).abs() <= 1e-6 * d1.abs().max(1e-9),
                    "{formula:?} input {i}: {} vs {d1}",
                    forward_value.first_derivative()
                );
                assert!(
                    (forward_value.second_derivative() - d2).abs() <= 1e-5 * d2.abs().max(1e-9),
                    "{formula:?} input {i}: {} vs {d2}",
                    forward_value.second_derivative()
                );
                let one = alpha_from_atm(
                    formula,
                    FirstOrderForward::with_derivative(x0[3], f64::from(u8::from(i == 3))),
                    FirstOrderForward::with_derivative(x0[0], f64::from(u8::from(i == 0))),
                    t,
                    p.beta,
                    FirstOrderForward::with_derivative(x0[1], f64::from(u8::from(i == 1))),
                    FirstOrderForward::with_derivative(x0[2], f64::from(u8::from(i == 2))),
                    p.shift,
                )
                .unwrap();
                assert_eq!(one.value(), forward_value.value());
            }
        }
    }

    /// Synthetic forwards on either side of zero. Hagan B.59a, evaluated
    /// with 50-digit decimal arithmetic using x(z) = asinh((z-ρ)/s) +
    /// asinh(ρ/s), s = sqrt(1-ρ²), with z/x = 1 at the money. The expected
    /// values were computed outside this library from that formula and
    /// recorded here; their generator is not part of the repository.
    /// Round to 0.01 bp before comparison.
    type SyntheticSmile = (f64, f64, f64, f64, f64, [(f64, f64); 6]);

    #[test]
    fn synthetic_normal_beta_zero_smiles() {
        let sets: [SyntheticSmile; 2] = [
            (
                0.009,
                10.0,
                0.0062,
                0.52,
                0.28,
                [
                    (0.0, 58.99),
                    (0.005, 61.62),
                    (0.009, 64.41),
                    (0.01, 65.18),
                    (0.015, 69.33),
                    (0.02, 73.82),
                ],
            ),
            (
                -0.0025,
                1.0,
                0.004,
                0.8,
                1.2,
                [
                    (-0.0025, 40.19),
                    (0.0, 52.05),
                    (0.005, 73.52),
                    (0.01, 92.76),
                    (0.015, 110.60),
                    (0.02, 127.46),
                ],
            ),
        ];
        for (forward, t, alpha, rho, nu, quotes) in sets {
            let p = SabrParams {
                alpha,
                beta: 0.0,
                rho,
                nu,
                shift: 0.0,
            };
            for (strike, bp) in quotes {
                let vol =
                    sabr_implied_vol(SabrFormula::NormalBetaZero, forward, strike, t, &p).unwrap();
                assert!(
                    (vol - bp * 1e-4).abs() <= 3e-6,
                    "F {forward} K {strike}: {} bp vs {bp}",
                    vol * 1e4
                );
            }
        }
    }

    #[test]
    fn alpha_chooses_the_first_positive_root_on_both_solver_paths() {
        // The small first root admits the monotone bracket. The second
        // polynomial requires finding all three roots.
        for first in [0.001, 1.] {
            let coefficients = [1., -(5. + first), 6. + 5. * first, -6. * first];
            let alpha = alpha_root(coefficients, 0.2).unwrap();
            assert!((alpha - first).abs() < 1e-14);
        }
        assert!(alpha_root([1., 0., 1., 1.], 0.2).is_err());
    }

    #[test]
    fn the_cubic_finds_its_real_roots() {
        // (x − 1)(x − 2)(x − 3) = x³ − 6x² + 11x − 6.
        let mut r = real_roots(1.0, -6.0, 11.0, -6.0);
        r.sort_by(f64::total_cmp);
        assert_eq!(r.len(), 3, "{r:?}");
        for (got, want) in r.iter().zip([1.0, 2.0, 3.0]) {
            assert!((got - want).abs() < 1e-12);
        }
        assert_eq!(real_roots(0.0, 0.0, 2.0, -4.0), vec![2.0]);
        let mut q = real_roots(0.0, 1.0, -3.0, 2.0);
        q.sort_by(f64::total_cmp);
        assert!((q[0] - 1.0).abs() < 1e-15 && (q[1] - 2.0).abs() < 1e-15);
    }
}
