//! The Student-t distribution scaled to unit variance, for the double-t
//! copula: `Z = s·T_ν`, `s = √((ν − 2)/ν)`, `ν > 2`.
//!
//! The CDF is evaluated passively through the regularised incomplete beta
//! function, `P(T > t) = ½·I_{ν/(ν+t²)}(ν/2, ½)` for `t > 0`, by its continued
//! fraction; the normalising constant uses a Stirling form of
//! `ln Γ(a + ½) − ln Γ(a)` that does not cancel at large `a`, so `ν = 10⁶`
//! reads as accurately as `ν = 4`. The CDF and the quantile then cross into
//! the AD mode by their Taylor series about the passive point, to third
//! order — the value is the passive one and every derivative up to the third
//! is the function's own (the density and its two derivatives are closed
//! form). The density is written in the mode directly.

use crate::core::scalar::Scalar;
use crate::qad::SecondOrderForward;

/// The smallest magnitude a Lentz denominator is allowed to reach.
const LENTZ_FLOOR: f64 = 1e-300;
/// The most partial numerators either incomplete-beta fraction evaluates.
const LENTZ_TERMS: u32 = 100_000;

/// The `k`-th partial numerator, `k ≥ 1`, of the incomplete beta function's
/// continued fraction (NIST DLMF 8.17.22), with `x` factored out:
///
/// ```text
/// d₂ₘ   = m(b − m) / ((a + 2m − 1)(a + 2m))
/// d₂ₘ₊₁ = −(a + m)(a + b + m) / ((a + 2m)(a + 2m + 1))
/// ```
fn beta_fraction_term(k: u32, a: f64, b: f64) -> f64 {
    let m = f64::from(k / 2);
    if k.is_multiple_of(2) {
        m * (b - m) / ((a + 2.0 * m - 1.0) * (a + 2.0 * m))
    } else {
        -(a + m) * (a + b + m) / ((a + 2.0 * m) * (a + 2.0 * m + 1.0))
    }
}

/// `1/(1 + d₁x/(1 + d₂x/(1 + …)))`, the continued fraction of NIST DLMF
/// 8.17.22, so that `I_x(a, b) = xᵃ(1 − x)ᵇ/(a·B(a, b))` times this. It
/// converges fast for `x < (a + 1)/(a + b + 2)`; the caller reflects by
/// `I_x(a, b) = 1 − I_{1−x}(b, a)` (DLMF 8.17.4) otherwise.
///
/// Evaluated forward by the modified Lentz algorithm (Thompson and Barnett,
/// *J. Comput. Phys.* 64, 1986): the ratios of successive numerators and of
/// successive denominators are advanced together and their product
/// multiplies the running value, a vanishing ratio replaced by a floor.
fn beta_continued_fraction(a: f64, b: f64, x: f64) -> f64 {
    let floored = |v: f64| {
        if v.abs() < LENTZ_FLOOR {
            LENTZ_FLOOR
        } else {
            v
        }
    };
    let mut value = 1.0_f64;
    let mut numerator_ratio = 1.0_f64;
    let mut denominator_ratio = 0.0_f64;
    // An even numerator vanishes where `b` is a whole number, so one step of
    // exactly one proves nothing: two in a row end the sum.
    let mut settled_before = false;
    for k in 1..=LENTZ_TERMS {
        let term = beta_fraction_term(k, a, b) * x;
        denominator_ratio = 1.0 / floored(1.0 + term * denominator_ratio);
        numerator_ratio = floored(1.0 + term / numerator_ratio);
        let step = numerator_ratio * denominator_ratio;
        value *= step;
        let settled = (step - 1.0).abs() < f64::EPSILON;
        if settled && settled_before {
            break;
        }
        settled_before = settled;
    }
    1.0 / value
}

/// A Student-t with `ν > 2` degrees of freedom, scaled to unit variance.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UnitStudentT {
    /// The degrees of freedom.
    nu: f64,
    /// `s = √((ν − 2)/ν)`: `Z = s·T`.
    scale: f64,
    /// `ln Γ((ν+1)/2) − ln Γ(ν/2)`.
    ln_gamma_ratio: f64,
    /// `ln` of the standard t density's constant, `Γ((ν+1)/2)/(Γ(ν/2)·√(νπ))`.
    ln_norm: f64,
}

impl UnitStudentT {
    pub(crate) fn degrees_of_freedom(&self) -> f64 {
        self.nu
    }

    /// The unit-variance t with `nu > 2` degrees of freedom.
    pub(crate) fn new(nu: f64) -> Self {
        debug_assert!(
            nu > 2.0 && nu.is_finite(),
            "unit-variance t needs 2 < ν < ∞"
        );
        let ln_gamma_ratio = ln_gamma_half_ratio_in(0.5 * nu);
        Self {
            nu,
            scale: ((nu - 2.0) / nu).sqrt(),
            ln_gamma_ratio,
            ln_norm: ln_gamma_ratio - 0.5 * (nu * std::f64::consts::PI).ln(),
        }
    }

    /// `P(T > t)` for the standard t and `t ≥ 0`.
    fn upper_tail(&self, t: f64) -> f64 {
        if t == 0.0 {
            return 0.5;
        }
        let (a, b) = (0.5 * self.nu, 0.5);
        // x = ν/(ν + t²), 1 − x = t²/(ν + t²), both without cancellation.
        let x = self.nu / (self.nu + t * t);
        let one_minus_x = t * t / (self.nu + t * t);
        // ln B(a, ½) = ln Γ(a) + ln Γ(½) − ln Γ(a + ½).
        let ln_beta = 0.5 * std::f64::consts::PI.ln() - self.ln_gamma_ratio;
        let ln_front = a * (-(t * t / self.nu).ln_1p()) + b * one_minus_x.ln() - ln_beta;
        let front = ln_front.exp();
        let incomplete = if x < (a + 1.0) / (a + b + 2.0) {
            front * beta_continued_fraction(a, b, x) / a
        } else {
            1.0 - front * beta_continued_fraction(b, a, one_minus_x) / b
        };
        0.5 * incomplete
    }

    /// The unit-variance CDF, passive.
    pub(crate) fn cdf_f64(&self, z: f64) -> f64 {
        let t = z / self.scale;
        if t >= 0.0 {
            1.0 - self.upper_tail(t)
        } else {
            self.upper_tail(-t)
        }
    }

    /// The unit-variance density, passive.
    pub(crate) fn pdf_f64(&self, z: f64) -> f64 {
        let t = z / self.scale;
        (self.ln_norm - f64::midpoint(self.nu, 1.0) * (t * t / self.nu).ln_1p()).exp() / self.scale
    }

    /// `(f′/f, f″/f)` of the unit-variance density at `z`.
    fn log_derivatives(&self, z: f64) -> (f64, f64) {
        let t = z / self.scale;
        let q = self.nu + t * t;
        let g = -(self.nu + 1.0) * t / q;
        let dg = -(self.nu + 1.0) * (self.nu - t * t) / (q * q);
        (g / self.scale, (g * g + dg) / (self.scale * self.scale))
    }

    /// The unit-variance density in the mode.
    pub(crate) fn pdf<R: Scalar>(&self, z: R) -> R {
        let t = z / self.scale;
        ((t * t / self.nu).ln_1p() * (-0.5 * (self.nu + 1.0)) + self.ln_norm).exponential()
            / self.scale
    }

    /// The unit-variance CDF in the mode: the passive value, then
    /// `f·Δ + f′/2·Δ² + f″/6·Δ³` in `Δ = z − z₀`.
    pub(crate) fn cdf<R: Scalar>(&self, z: R) -> R {
        let z0 = z.value();
        let value = self.cdf_f64(z0);
        if std::any::TypeId::of::<R>() == std::any::TypeId::of::<f64>() {
            return R::from(value);
        }
        let density = self.pdf_f64(z0);
        let (r1, r2) = self.log_derivatives(z0);
        let delta = z - z0;
        let curvature = delta * (density * r2 / 6.0) + density * r1 * 0.5;
        (delta * curvature + density) * delta + value
    }

    /// The unit-variance quantile, passive: Newton from the normal's,
    /// safeguarded by a bracket and bisection.
    pub(crate) fn quantile_f64(&self, p: f64) -> f64 {
        debug_assert!(p > 0.0 && p < 1.0, "quantile domain: 0 < p < 1");
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        let mut z = crate::models::credit::inv_norm_cdf(p);
        for _ in 0..200 {
            let residual = self.cdf_f64(z) - p;
            if residual == 0.0 {
                return z;
            }
            if residual < 0.0 {
                lo = z;
            } else {
                hi = z;
            }
            let mut next = z - residual / self.pdf_f64(z);
            if next <= lo || next >= hi || !next.is_finite() {
                next = if lo.is_finite() && hi.is_finite() {
                    f64::midpoint(lo, hi)
                } else if lo.is_finite() {
                    lo + 2.0 * (1.0 + lo.abs())
                } else {
                    hi - 2.0 * (1.0 + hi.abs())
                };
            }
            let step = next - z;
            z = next;
            if step.abs() <= 1e-15 * (1.0 + z.abs()) {
                break;
            }
        }
        z
    }

    /// The unit-variance quantile in the mode: the passive root, then the
    /// inverse series `Δ = u − a·u² + (2a² − b)·u³` in
    /// `u = (p − F(z₀))/f(z₀)`, `a = f′/(2f)`, `b = f″/(6f)`.
    pub(crate) fn quantile<R: Scalar>(&self, p: R) -> R {
        let z0 = self.quantile_f64(p.value());
        let density = self.pdf_f64(z0);
        let (r1, r2) = self.log_derivatives(z0);
        let (a, b) = (0.5 * r1, r2 / 6.0);
        let u = (p - self.cdf_f64(z0)) / density;
        let curvature = u * (2.0 * a * a - b) - a;
        (u * curvature) * u + u + z0
    }
}

/// `ln Γ(x)` for `x ≥ ½` by Lanczos' approximation (`g = 7`, nine terms),
/// written once against the mode: passively accurate to ~1e-15, and its
/// derivatives are the approximant's, digamma and trigamma to ~1e-13.
fn ln_gamma_in<R: Scalar>(x: R) -> R {
    const G: f64 = 7.0;
    const C: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let z = x - 1.0;
    let mut sum = R::from(C[0]);
    for (k, c) in C.iter().enumerate().skip(1) {
        // The index widens exactly (k < 9); `unwrap_or(0)` here would turn a
        // table grown past `u8` into a silently wrong sum instead of a lint.
        sum = sum + R::from(*c) / (z + crate::core::convert::count_to_f64(k));
    }
    // `z + G + 0.5` and the constant first: the summation order the passive
    // path's pinned bits depend on.
    let t = z + G + 0.5;
    R::from(0.5 * (2.0 * std::f64::consts::PI).ln()) + (z + 0.5) * t.ln() - t + sum.ln()
}

/// `ln Γ(a + ½) − ln Γ(a)`, stable at every `a ≥ ½`: a Lanczos difference
/// below 20, above it the Stirling series written so the leading terms do
/// not cancel, `½·ln a + a·ln(1 + 1/(2a)) − ½ + S(a + ½) − S(a)`,
/// `S(z) = 1/(12z) − 1/(360z³) + 1/(1260z⁵) − 1/(1680z⁷)`. Written once
/// against the mode: one Lanczos table and one summation order to maintain.
fn ln_gamma_half_ratio_in<R: Scalar>(a: R) -> R {
    if a.value() < 20.0 {
        return ln_gamma_in(a + 0.5) - ln_gamma_in(a);
    }
    let s = |z: R| {
        let z2 = z * z;
        let inner = -(R::from(1.0) / (z2 * 1680.0)) + 1.0 / 1260.0;
        let inner = -(inner / z2) + 1.0 / 360.0;
        (-(inner / z2) + 1.0 / 12.0) / z
    };
    a.ln() * 0.5 + (a * (R::from(0.5) / a).ln_1p() - 0.5) + (s(a + 0.5) - s(a))
}

/// [`beta_continued_fraction`] in `SecondOrderForward` on its parameters: the termwise
/// derivative of the fraction converges to the incomplete beta's (Boik &
/// Robison-Cox 1998), so the same forward recurrence runs until the value
/// and both derivative components of a step have settled.
fn beta_continued_fraction_forward_value(
    a: SecondOrderForward<f64>,
    b: SecondOrderForward<f64>,
    x: SecondOrderForward<f64>,
) -> SecondOrderForward<f64> {
    let floored = |v: SecondOrderForward<f64>| {
        if v.value().abs() < LENTZ_FLOOR {
            SecondOrderForward::from(LENTZ_FLOOR)
        } else {
            v
        }
    };
    let one = SecondOrderForward::from(1.0);
    let mut value = one;
    let mut numerator_ratio = one;
    let mut denominator_ratio = SecondOrderForward::from(0.0);
    let mut settled_before = false;
    for k in 1..=LENTZ_TERMS {
        let m = f64::from(k / 2);
        let term = if k % 2 == 0 {
            (b - m) * m / ((a + (2.0 * m - 1.0)) * (a + 2.0 * m))
        } else {
            -((a + m) * (a + b + m) / ((a + 2.0 * m) * (a + (2.0 * m + 1.0))))
        } * x;
        denominator_ratio = one / floored(term * denominator_ratio + 1.0);
        numerator_ratio = floored(term / numerator_ratio + 1.0);
        let step = numerator_ratio * denominator_ratio;
        value *= step;
        let settled = (step.value() - 1.0).abs() < f64::EPSILON
            && step.first_derivative().abs() < 1e-16
            && step.second_derivative().abs() < 1e-16;
        if settled && settled_before {
            break;
        }
        settled_before = settled;
    }
    one / value
}

/// `P(T > t)` for the standard t with `ν` degrees of freedom, in `SecondOrderForward` on
/// both, the same branches as [`UnitStudentT::upper_tail`].
fn upper_tail_forward_value(
    nu: SecondOrderForward<f64>,
    t: SecondOrderForward<f64>,
) -> SecondOrderForward<f64> {
    if t.value() == 0.0 {
        return SecondOrderForward::from(0.5);
    }
    let a = nu * 0.5;
    let b = 0.5;
    let t2 = t * t;
    let x = nu / (nu + t2);
    let one_minus_x = t2 / (nu + t2);
    let ln_beta = -ln_gamma_half_ratio_in(a) + 0.5 * std::f64::consts::PI.ln();
    let ln_front = a * (-(t2 / nu).ln_1p()) + one_minus_x.ln() * b - ln_beta;
    let front = ln_front.exponential();
    let incomplete = if x.value() < (a.value() + 1.0) / (a.value() + b + 2.0) {
        front * beta_continued_fraction_forward_value(a, SecondOrderForward::from(b), x) / a
    } else {
        -(front
            * beta_continued_fraction_forward_value(SecondOrderForward::from(b), a, one_minus_x)
            / b)
            + 1.0
    };
    incomplete * 0.5
}

/// The ν-derivatives of a unit-variance t at its passive point, for lifting
/// its CDF, density and quantile jointly in `(z, ν)`.
///
/// The log-density is `g = c(ν) − (ν+1)/2·(ln q − ln(ν−2))`,
/// `q = ν − 2 + z²`, `c(ν) = ln Γ((ν+1)/2) − ln Γ(ν/2) − ½·ln(π(ν−2))`; so
/// `g_ν = c′ − ½(ln q − ln(ν−2)) − (ν+1)/2·(1/q − 1/(ν−2))` and
/// `g_νν = c″ − (1/q − 1/(ν−2)) + (ν+1)/2·(1/q² − 1/(ν−2)²)`, `c′`, `c″`
/// read off the gamma ratio in `SecondOrderForward`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NuLift {
    /// `c′(ν)`.
    c1: f64,
    /// `c″(ν)`.
    c2: f64,
}

impl UnitStudentT {
    /// The ν-lift of this distribution.
    pub(crate) fn nu_lift(&self) -> NuLift {
        let ratio = ln_gamma_half_ratio_in(SecondOrderForward::with_derivatives(
            0.5 * self.nu,
            1.0,
            0.0,
        ));
        let nm2 = self.nu - 2.0;
        NuLift {
            c1: 0.5 * ratio.first_derivative() - 0.5 / nm2,
            c2: 0.25 * ratio.second_derivative() + 0.5 / (nm2 * nm2),
        }
    }

    /// `(g_ν, g_νν)` of the log-density at `z`, in the mode.
    fn log_nu_derivatives<R: Scalar>(&self, lift: NuLift, z: R) -> (R, R) {
        let nm2 = self.nu - 2.0;
        let q = z * z + nm2;
        let half_nu1 = f64::midpoint(self.nu, 1.0);
        let inv = R::from(1.0) / q;
        let d1 = inv - 1.0 / nm2;
        let d2 = inv * inv - 1.0 / (nm2 * nm2);
        let g1 = -((q.ln() - nm2.ln()) * 0.5) - d1 * half_nu1 + lift.c1;
        let g2 = -d1 + d2 * half_nu1 + lift.c2;
        (g1, g2)
    }

    /// `(F_ν, F_νν)` of the unit-variance CDF at `z`, passive: the
    /// incomplete beta in `SecondOrderForward` on ν, the scale `√((ν−2)/ν)` with it.
    pub(crate) fn cdf_nu_partials(&self, z: f64) -> (f64, f64) {
        let nu = SecondOrderForward::with_derivatives(self.nu, 1.0, 0.0);
        let scale = ((nu - 2.0) / nu).sqrt();
        let t = SecondOrderForward::from(z) / scale;
        let cdf = if z >= 0.0 {
            -upper_tail_forward_value(nu, t) + 1.0
        } else {
            upper_tail_forward_value(nu, -t)
        };
        (cdf.first_derivative(), cdf.second_derivative())
    }

    /// The relative change of the density at a passive `z` for a ν move
    /// `dnu` (zero-valued, carrying the derivatives): `g_ν·Δν + ½(g_νν +
    /// g_ν²)·Δν²`.
    pub(crate) fn pdf_nu_correction<R: Scalar>(&self, lift: NuLift, z: f64, dnu: R) -> R {
        let (g1, g2) = self.log_nu_derivatives(lift, z);
        dnu * g1 + dnu * dnu * f64::midpoint(g2, g1 * g1)
    }

    /// The density in the mode, lifted in ν by `dnu`: the value is
    /// [`pdf`](Self::pdf)'s, the ν-derivatives the log-density's to second
    /// order.
    pub(crate) fn pdf_marked<R: Scalar>(&self, lift: NuLift, z: R, dnu: R) -> R {
        let f = self.pdf(z);
        let (g1, g2) = self.log_nu_derivatives(lift, z);
        f + f * (dnu * g1 + dnu * dnu * ((g2 + g1 * g1) * 0.5))
    }

    /// The CDF in the mode, lifted in ν by `dnu`: [`cdf`](Self::cdf) plus
    /// `F_ν·Δν + f_ν·Δz·Δν + ½F_νν·Δν²` about the passive point — exact to
    /// second order jointly, every added term zero-valued.
    pub(crate) fn cdf_marked<R: Scalar>(&self, lift: NuLift, z: R, dnu: R) -> R {
        let z0 = z.value();
        let (f_nu, f_nunu) = self.cdf_nu_partials(z0);
        let (g1, _) = self.log_nu_derivatives(lift, z0);
        let density_nu = self.pdf_f64(z0) * g1;
        let delta = z - z0;
        self.cdf(z) + dnu * (delta * density_nu + dnu * (0.5 * f_nunu) + f_nu)
    }

    /// The quantile in the mode, lifted in ν by `dnu`: [`quantile`](Self::quantile)
    /// then two Newton steps on the lifted CDF, each residual less its
    /// passive value so the root does not move and the ν-derivatives are
    /// carried to second order.
    pub(crate) fn quantile_marked<R: Scalar>(&self, lift: NuLift, p: R, dnu: R) -> R {
        let mut z = self.quantile(p);
        for _ in 0..2 {
            let residual = self.cdf_marked(lift, z, dnu) - p;
            let residual = residual - residual.value();
            z = z - residual / self.pdf_marked(lift, z, dnu);
        }
        z
    }
}

#[cfg(test)]
mod tests {
    use super::UnitStudentT;
    use crate::qad::SecondOrderForward;

    /// The standard t CDF at integer ν, unscaled: `F_Z(s·t) = T(t)`. The
    /// expected values were computed outside this library in extended
    /// precision; `scipy.stats.t.cdf` (SciPy 1.18) reproduces each to 1e-12.
    #[test]
    fn the_cdf_matches_independent_student_values() {
        let cases = [
            (3.0, -3.0, 0.028_834_442_811_217_553),
            (3.0, 0.4, 0.642_032_423_012_809_5),
            (5.0, -0.7, 0.257_574_474_157_418_6),
            (5.0, 2.5, 0.972_754_950_328_813_1),
            (12.0, -3.0, 0.005_533_347_843_016_623),
            (12.0, 0.4, 0.651_907_347_303_661_2),
        ];
        for (nu, t, expected) in cases {
            let dist = UnitStudentT::new(nu);
            let got = dist.cdf_f64(t * dist.scale);
            assert!(
                (got - expected).abs() < 2e-14,
                "ν={nu} t={t}: {got} vs {expected}"
            );
        }
    }

    /// At ν = 10⁶ the unit t is the normal to O(1/ν).
    #[test]
    fn many_degrees_of_freedom_are_the_normal() {
        let dist = UnitStudentT::new(1e6);
        for z in [-5.0, -2.3, -0.4, 0.0, 1.1, 3.7] {
            let normal: f64 = crate::models::credit::norm_cdf(z);
            assert!((dist.cdf_f64(z) - normal).abs() < 1e-6, "z={z}");
            let density = (-(0.5 * z * z)).exp() / (2.0 * std::f64::consts::PI).sqrt();
            assert!((dist.pdf_f64(z) - density).abs() < 1e-6, "z={z}");
        }
    }

    /// The density integrates the CDF: a central difference of the CDF.
    #[test]
    fn the_density_is_the_cdf_slope() {
        for nu in [2.5, 4.0, 30.0] {
            let dist = UnitStudentT::new(nu);
            for z in [-6.0, -1.3, 0.2, 2.9] {
                let h = 1e-5;
                let fd = (dist.cdf_f64(z + h) - dist.cdf_f64(z - h)) / (2.0 * h);
                assert!((fd - dist.pdf_f64(z)).abs() < 1e-9, "ν={nu} z={z}");
            }
        }
    }

    /// The quantile inverts the CDF from deep tails to the centre.
    #[test]
    fn the_quantile_inverts_the_cdf() {
        for nu in [2.5, 3.0, 4.0, 12.0, 1e6] {
            let dist = UnitStudentT::new(nu);
            for p in [1e-10, 1e-4, 0.03, 0.5, 0.77, 0.999_9] {
                let z = dist.quantile_f64(p);
                let back = dist.cdf_f64(z);
                assert!(((back - p) / p).abs() < 1e-12, "ν={nu} p={p}: {back}");
            }
        }
    }

    /// The lifted CDF and quantile carry the closed-form first and second
    /// derivatives: `F′ = f`, `F″ = f′`, `Q′ = 1/f(Q)`, `Q″ = −f′/f³`.
    #[test]
    fn the_lifts_carry_exact_derivatives() {
        for nu in [3.0, 7.5] {
            let dist = UnitStudentT::new(nu);
            for z in [-2.2, 0.3, 1.7] {
                let forward_value: SecondOrderForward<f64> =
                    dist.cdf(SecondOrderForward::with_derivatives(z, 1.0, 0.0));
                let (r1, _) = dist.log_derivatives(z);
                let f = dist.pdf_f64(z);
                assert!((forward_value.first_derivative() - f).abs() < 1e-15);
                assert!((forward_value.second_derivative() - f * r1).abs() < 1e-14);
                let jd: SecondOrderForward<f64> =
                    dist.pdf(SecondOrderForward::with_derivatives(z, 1.0, 0.0));
                assert!((jd.value() - f).abs() < 1e-15);
                assert!((jd.first_derivative() - f * r1).abs() < 1e-14);
            }
            for p in [0.01, 0.4, 0.93] {
                let q: SecondOrderForward<f64> =
                    dist.quantile(SecondOrderForward::with_derivatives(p, 1.0, 0.0));
                let z = q.value();
                let f = dist.pdf_f64(z);
                let (r1, _) = dist.log_derivatives(z);
                assert!((q.first_derivative() - 1.0 / f).abs() < 1e-12 / f);
                assert!((q.second_derivative() + r1 / (f * f)).abs() < 1e-10 / (f * f));
            }
        }
    }

    /// The ν-lift against Richardson-extrapolated central differences of
    /// the passive distribution in ν: the CDF's `F_ν`, `F_νν` (incomplete
    /// beta in `SecondOrderForward`), the density's ν-derivatives (log-density closed
    /// form), and the quantile's. The values are the passive ones exactly.
    #[test]
    fn the_nu_lift_is_the_nu_difference() {
        fn first(g: &dyn Fn(f64) -> f64, h: f64) -> f64 {
            let c = |h: f64| (g(h) - g(-h)) / (2.0 * h);
            (4.0 * c(h) - c(2.0 * h)) / 3.0
        }
        fn second(g: &dyn Fn(f64) -> f64, h: f64) -> f64 {
            let c = |h: f64| (g(h) - 2.0 * g(0.0) + g(-h)) / (h * h);
            (4.0 * c(h) - c(2.0 * h)) / 3.0
        }
        let close =
            |got: f64, want: f64, tol: f64| (got - want).abs() <= tol * want.abs().max(1e-4);
        let seeded = SecondOrderForward::with_derivatives(0.0, 1.0, 0.0);
        for nu in [2.5, 3.0, 4.0, 7.5, 30.0] {
            let dist = UnitStudentT::new(nu);
            let lift = dist.nu_lift();
            let at = |dn: f64| UnitStudentT::new(nu + dn);
            let (h1, h2) = (1e-4 * (nu - 2.0), 2e-3 * (nu - 2.0));
            for z in [-6.0, -2.2, -0.3, 0.0, 0.8, 3.1] {
                let (f1, f2) = dist.cdf_nu_partials(z);
                let cdf_at = |dn: f64| at(dn).cdf_f64(z);
                assert!(close(f1, first(&cdf_at, h1), 1e-8), "ν={nu} z={z}");
                assert!(close(f2, second(&cdf_at, h2), 1e-5), "ν={nu} z={z}");
                let pdf: SecondOrderForward<f64> =
                    dist.pdf_marked(lift, SecondOrderForward::from(z), seeded);
                let pdf_at = |dn: f64| at(dn).pdf_f64(z);
                assert_eq!(pdf.value(), dist.pdf_f64(z));
                assert!(
                    close(pdf.first_derivative(), first(&pdf_at, h1), 1e-8),
                    "ν={nu} z={z}"
                );
                assert!(
                    close(pdf.second_derivative(), second(&pdf_at, h2), 1e-5),
                    "ν={nu} z={z}"
                );
                let cdf: SecondOrderForward<f64> =
                    dist.cdf_marked(lift, SecondOrderForward::from(z), seeded);
                assert_eq!(cdf.value(), dist.cdf_f64(z));
                assert_eq!(cdf.first_derivative(), f1);
                assert_eq!(cdf.second_derivative(), f2);
            }
            for p in [1e-4, 0.03, 0.5, 0.93] {
                let q: SecondOrderForward<f64> =
                    dist.quantile_marked(lift, SecondOrderForward::from(p), seeded);
                let q_at = |dn: f64| at(dn).quantile_f64(p);
                assert_eq!(q.value(), dist.quantile::<f64>(p));
                assert!(
                    close(q.first_derivative(), first(&q_at, h1), 1e-7),
                    "ν={nu} p={p}"
                );
                assert!(
                    close(q.second_derivative(), second(&q_at, h2), 1e-4),
                    "ν={nu} p={p}"
                );
            }
        }
    }
}
