//! The one table of elementary functions: each row is a value `f`, its first
//! derivative `f'` and its second `f''`. Every mode stamps its functions from
//! this table, so no mode can disagree with another about a rule.

use crate::qad::real::Primitive;

macro_rules! for_each_unary_elementary {
    ($stamp:ident) => {
        $stamp!(
            sin,
            "Sine.",
            |x: T| x.sin(),
            |x: T, _r: T| x.cos(),
            |_x: T, r: T, _d: T| -r
        );
        $stamp!(
            cos,
            "Cosine.",
            |x: T| x.cos(),
            |x: T, _r: T| -x.sin(),
            |_x: T, r: T, _d: T| -r
        );
        $stamp!(
            tan,
            "Tangent. `f' = 1 + tan²`, `f'' = 2·tan·f'`.",
            |x: T| x.tan(),
            |_x: T, r: T| T::one() + r * r,
            |_x: T, r: T, d: T| T::from(2.0).unwrap() * r * d
        );
        $stamp!(
            asin,
            "Inverse sine. `f' = 1/√(1-x²)`, `f'' = x·f'³`.",
            |x: T| x.asin(),
            |x: T, _r: T| T::one() / (T::one() - x * x).sqrt(),
            |x: T, _r: T, d: T| x * d * d * d
        );
        $stamp!(
            acos,
            "Inverse cosine. `f' = -1/√(1-x²)`, `f'' = x·f'³`.",
            |x: T| x.acos(),
            |x: T, _r: T| -T::one() / (T::one() - x * x).sqrt(),
            |x: T, _r: T, d: T| x * d * d * d
        );
        $stamp!(
            atan,
            "Inverse derivative. `f' = 1/(1+x²)`, `f'' = -2x·f'²`.",
            |x: T| x.atan(),
            |x: T, _r: T| T::one() / (T::one() + x * x),
            |x: T, _r: T, d: T| -T::from(2.0).unwrap() * x * d * d
        );

        $stamp!(
            sinh,
            "Hyperbolic sine.",
            |x: T| x.sinh(),
            |x: T, _r: T| x.cosh(),
            |_x: T, r: T, _d: T| r
        );
        $stamp!(
            cosh,
            "Hyperbolic cosine.",
            |x: T| x.cosh(),
            |x: T, _r: T| x.sinh(),
            |_x: T, r: T, _d: T| r
        );
        $stamp!(
            tanh,
            "Hyperbolic derivative. `f' = 1 - tanh²`, `f'' = -2·tanh·f'`.",
            |x: T| x.tanh(),
            |_x: T, r: T| T::one() - r * r,
            |_x: T, r: T, d: T| -T::from(2.0).unwrap() * r * d
        );
        $stamp!(
            asinh,
            "Inverse hyperbolic sine. `f' = 1/√(x²+1)`, `f'' = -x·f'³`.",
            |x: T| x.asinh(),
            |x: T, _r: T| T::one() / (x * x + T::one()).sqrt(),
            |x: T, _r: T, d: T| -x * d * d * d
        );
        $stamp!(
            acosh,
            "Inverse hyperbolic cosine. `f' = 1/√(x²-1)`, `f'' = -x·f'³`.",
            |x: T| x.acosh(),
            |x: T, _r: T| T::one() / (x * x - T::one()).sqrt(),
            |x: T, _r: T, d: T| -x * d * d * d
        );
        $stamp!(
            atanh,
            "Inverse hyperbolic derivative. `f' = 1/(1-x²)`, `f'' = 2x·f'²`.",
            |x: T| x.atanh(),
            |x: T, _r: T| T::one() / (T::one() - x * x),
            |x: T, _r: T, d: T| T::from(2.0).unwrap() * x * d * d
        );

        $stamp!(
            exponential,
            "Exponential. `f = f' = f''`.",
            |x: T| x.exp(),
            |_x: T, r: T| r,
            |_x: T, r: T, _d: T| r
        );
        $stamp!(
            exp2,
            "Base-2 exponential. `f' = f·ln 2`, `f'' = f·(ln 2)²`.",
            |x: T| x.exp2(),
            |_x: T, r: T| r * T::from(std::f64::consts::LN_2).unwrap(),
            |_x: T, r: T, _d: T| {
                let ln2 = T::from(std::f64::consts::LN_2).unwrap();
                r * ln2 * ln2
            }
        );
        $stamp!(
            ln,
            "Natural logarithm. `f' = 1/x`, `f'' = -1/x²`.",
            |x: T| x.ln(),
            |x: T, _r: T| T::one() / x,
            |_x: T, _r: T, d: T| -d * d
        );
        $stamp!(
            log2,
            "Base-2 logarithm. `f' = 1/(x·ln 2)`, `f'' = -f'/x`.",
            |x: T| x.log2(),
            |x: T, _r: T| T::one() / (x * T::from(std::f64::consts::LN_2).unwrap()),
            |x: T, _r: T, d: T| -d / x
        );
        $stamp!(
            log10,
            "Base-10 logarithm. `f' = 1/(x·ln 10)`, `f'' = -f'/x`.",
            |x: T| x.log10(),
            |x: T, _r: T| T::one() / (x * T::from(std::f64::consts::LN_10).unwrap()),
            |x: T, _r: T, d: T| -d / x
        );
        $stamp!(
            ln_1p,
            "`ln(1 + x)`. `f' = 1/(1+x)`, `f'' = -f'²`.",
            |x: T| x.ln_1p(),
            |x: T, _r: T| T::one() / (T::one() + x),
            |_x: T, _r: T, d: T| -d * d
        );
        $stamp!(
            exp_m1,
            "`exp(x) - 1`. `f' = f'' = exp(x) = f + 1`.",
            |x: T| x.exp_m1(),
            |_x: T, r: T| r + T::one(),
            |_x: T, r: T, _d: T| r + T::one()
        );

        $stamp!(
            sqrt,
            "Square root. `f' = 1/(2√x)`, `f'' = -1/(4·x·√x)`.",
            |x: T| x.sqrt(),
            |_x: T, r: T| T::from(0.5).unwrap() / r,
            |x: T, r: T, _d: T| -T::from(0.25).unwrap() / (r * x)
        );
        $stamp!(
            cbrt,
            "Cube root. `f' = 1/(3·f²)`, `f'' = -2/(9·x·f²)`.",
            |x: T| x.cbrt(),
            |_x: T, r: T| T::one() / (T::from(3.0).unwrap() * r * r),
            |x: T, r: T, _d: T| -T::from(2.0).unwrap() / (T::from(9.0).unwrap() * x * r * r)
        );
        $stamp!(
            magnitude,
            "Absolute value. `f' = sign(x)`, `f'' = 0` (away from 0). \
             At `x = 0` the derivative is not defined; every surface takes \
             the sub-gradient `f'(0) = +1` (the `x >= 0` branch), matching \
             the winning-branch convention `max`/`min` use for payoffs.",
            |x: T| x.abs(),
            |x: T, _r: T| if x >= T::zero() { T::one() } else { -T::one() },
            |_x: T, _r: T, _d: T| T::zero()
        );

        $stamp!(
            erf,
            "Gaussian error function. `f' = (2/√π)·e^{-x²}`, `f'' = -2x·f'`.",
            |x: T| x.erf_value(),
            |x: T, _r: T| T::from(std::f64::consts::FRAC_2_SQRT_PI).unwrap() * (-x * x).exp(),
            |x: T, _r: T, d: T| -T::from(2.0).unwrap() * x * d
        );
        $stamp!(
            erfc,
            "Complementary error function `1 - erf(x)`. `f' = -(2/√π)·e^{-x²}`.",
            |x: T| crate::qad::special::erfc(x),
            |x: T, _r: T| -T::from(std::f64::consts::FRAC_2_SQRT_PI).unwrap() * (-x * x).exp(),
            |x: T, _r: T, d: T| -T::from(2.0).unwrap() * x * d
        );
        $stamp!(
            normal_cdf,
            "Standard normal CDF `Φ(x)`. `f' = φ(x)`, `f'' = -x·φ(x)`.",
            |x: T| crate::qad::special::normal_cdf(x),
            |x: T, _r: T| crate::qad::special::normal_density(x),
            |x: T, _r: T, d: T| -x * d
        );
        $stamp!(
            normal_density,
            "Standard normal density `φ(x)`. `f' = -x·φ(x)`, `f'' = (x² − 1)·φ(x)`.",
            |x: T| crate::qad::special::normal_density(x),
            |x: T, r: T| -x * r,
            |x: T, r: T, _d: T| (x * x - T::one()) * r
        );
        $stamp!(
            normal_quantile,
            "Inverse standard normal CDF `Φ⁻¹(p)`. `f' = 1/φ(f)`, `f'' = f·f'²`.",
            |x: T| x.normal_quantile_value(),
            |_x: T, r: T| T::one() / crate::qad::special::normal_density(r),
            |_x: T, r: T, d: T| r * d * d
        );
    };
}
pub(crate) use for_each_unary_elementary;

// The derivatives of `pow`, which takes two arguments and so has no row above.
#[inline]
pub(crate) fn pow_d_base<T: Primitive>(b: T, e: T, result: T) -> T {
    if b == T::zero() {
        if e.is_zero() {
            return T::zero();
        }
        e * b.powf(e - T::one())
    } else {
        e * result / b
    }
}

#[inline]
pub(crate) fn powi_d<T: Primitive>(b: T, n: i32) -> T {
    if n == 0 {
        return T::zero();
    }
    T::from(n).unwrap() * b.powi(n - 1)
}

#[inline]
pub(crate) fn pow_d_exp<T: Primitive>(b: T, result: T) -> T {
    if result.is_zero() {
        return T::zero();
    }
    result * b.ln()
}
