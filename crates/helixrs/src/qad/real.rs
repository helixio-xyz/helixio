//! What a number has to be: [`Primitive`] is a plain float the arithmetic is
//! built on, [`Real`] is anything a pricing body can compute with, whether a
//! bare `f64` or one of the differentiating types.

use num_traits::{Float, FromPrimitive, NumAssign};
use std::fmt::{Debug, Display};
use std::ops::{Add, Div, Mul, Neg, Sub};

/// A plain floating-point type the differentiating numbers are built on; implemented for `f64`.
pub trait Primitive:
    Float + NumAssign + FromPrimitive + Debug + Display + Default + Send + Sync + 'static
{
    /// The error function of this value.
    #[inline]
    fn erf_value(self) -> Self {
        crate::qad::special::erf_impl(self)
    }

    /// The inverse standard normal distribution function of this probability.
    #[inline]
    fn normal_quantile_value(self) -> Self {
        crate::qad::special::inv_norm_cdf_poly(self)
    }
}

impl Primitive for f64 {}

macro_rules! declare_real_unary {
    ($name:ident, $doc:literal, $val:expr, $d1:expr, $d2:expr) => {
        #[doc = $doc]
        fn $name(&self) -> Self;
    };
}

/// The four folds of [`Real`] for a forward mode, where a fold is the plain
/// loop over the mode's own arithmetic. Stamped into each forward mode's
/// `impl Real` so the three cannot drift apart; the order of operations is
/// part of the contract, since values are bit-identical across modes.
macro_rules! forward_folds {
    () => {
        const DOT_FOLDS: bool = true;
        #[inline]
        fn accumulate(xs: &[Self]) -> Self {
            let mut acc = Self::constant(0.0);
            for x in xs {
                acc += *x;
            }
            acc
        }
        #[inline]
        fn inner_product(xs: &[Self], ys: &[Self]) -> Self {
            assert_eq!(xs.len(), ys.len(), "inner_product: slice length mismatch");
            let mut acc = Self::constant(0.0);
            for (x, y) in xs.iter().zip(ys) {
                acc += *x * *y;
            }
            acc
        }
        #[inline]
        fn weighted_accumulate(ws: &[Self::Value], xs: &[Self]) -> Self {
            assert_eq!(
                ws.len(),
                xs.len(),
                "weighted_accumulate: slice length mismatch"
            );
            let mut acc = Self::constant(0.0);
            for (&w, x) in ws.iter().zip(xs) {
                acc += *x * w;
            }
            acc
        }
        #[inline]
        fn weighted_inner_product(ws: &[Self::Value], xs: &[Self], ys: &[Self]) -> Self {
            assert_eq!(
                ws.len(),
                xs.len(),
                "weighted_inner_product: slice length mismatch"
            );
            assert_eq!(
                xs.len(),
                ys.len(),
                "weighted_inner_product: slice length mismatch"
            );
            let mut acc = Self::constant(0.0);
            for ((&w, x), y) in ws.iter().zip(xs).zip(ys) {
                acc += *x * w * *y;
            }
            acc
        }
    };
}
pub(crate) use forward_folds;

/// A number a pricing function can compute with: `f64` or one of the differentiating types.
pub trait Real:
    Clone
    + Debug
    + Display
    + PartialEq
    + PartialOrd
    + From<f64>
    + From<i32>
    + Send
    + Sync
    + 'static
    + Neg<Output = Self>
    + Add<Self, Output = Self>
    + Sub<Self, Output = Self>
    + Mul<Self, Output = Self>
    + Div<Self, Output = Self>
    + Add<Self::Value, Output = Self>
    + Sub<Self::Value, Output = Self>
    + Mul<Self::Value, Output = Self>
    + Div<Self::Value, Output = Self>
{
    /// The plain float this number carries its value in.
    type Value: Primitive
        + Add<Self, Output = Self>
        + Sub<Self, Output = Self>
        + Mul<Self, Output = Self>
        + Div<Self, Output = Self>;

    /// The value, without any derivative.
    fn value(&self) -> Self::Value;

    /// The constant zero.
    fn additive_identity() -> Self;

    /// The constant one.
    fn multiplicative_identity() -> Self;

    /// This number raised to `exponent`.
    fn raise_to(&self, exponent: Self) -> Self;

    /// This number raised to the integer `exponent`.
    fn raise_integer(&self, exponent: i32) -> Self;

    crate::qad::elementaries::for_each_unary_elementary!(declare_real_unary);

    /// The sum of `xs`.
    fn accumulate(xs: &[Self]) -> Self;

    /// The dot product of `xs` and `ys`, which must have equal length.
    fn inner_product(xs: &[Self], ys: &[Self]) -> Self;

    /// Whether [`inner_product`](Self::inner_product) is the plain fold `acc = acc + x·y` from
    /// [`additive_identity`](Self::additive_identity), in order — so a caller may accumulate it as the
    /// pairs arrive instead of collecting them, to the same bits. True for
    /// `f64` and the forward modes; a recording mode records the dot as one
    /// statement and keeps the default.
    const DOT_FOLDS: bool = false;

    /// The sum of `ws[i]·xs[i]` for constant weights `ws`.
    fn weighted_accumulate(ws: &[Self::Value], xs: &[Self]) -> Self;

    /// The sum of `ws[i]·xs[i]·ys[i]` for constant weights `ws`.
    fn weighted_inner_product(ws: &[Self::Value], xs: &[Self], ys: &[Self]) -> Self;

    /// `self·scale + shift` for constants `scale` and `shift`. The value is
    /// this expression evaluated as written in every mode; a recording mode
    /// may record it as one statement rather than two, which keeps every
    /// adjoint, since adding a constant passes the adjoint through unscaled.
    #[inline]
    #[must_use]
    fn affine(&self, scale: Self::Value, shift: Self::Value) -> Self {
        self.clone() * scale + shift
    }

    /// `exp(y0 + (y1 − y0)·w)`: the exponential of a straight line between
    /// two ordinates, as a log-linear discount read takes it. The value is
    /// this expression evaluated as written in every mode; a recording mode
    /// may record it as one statement rather than four.
    #[inline]
    fn exponential_interpolate(y0: Self, y1: Self, w: Self::Value) -> Self {
        (y0.clone() + (y1 - y0) * w).exponential()
    }

    /// The larger of the two by value, carrying that operand's derivative.
    fn max(&self, other: &Self) -> Self;

    /// The smaller of the two by value, carrying that operand's derivative.
    fn min(&self, other: &Self) -> Self;
}

macro_rules! impl_real_f64_unary {
    (exponential, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn exponential(&self) -> Self {
            f64::exp(*self)
        }
    };
    (magnitude, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn magnitude(&self) -> Self {
            f64::abs(*self)
        }
    };
    (erf, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn erf(&self) -> Self {
            crate::qad::special::erf(*self)
        }
    };
    (erfc, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn erfc(&self) -> Self {
            crate::qad::special::erfc(*self)
        }
    };
    (normal_density, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn normal_density(&self) -> Self {
            crate::qad::special::normal_density(*self)
        }
    };
    (normal_cdf, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn normal_cdf(&self) -> Self {
            crate::qad::special::normal_cdf(*self)
        }
    };
    (normal_quantile, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn normal_quantile(&self) -> Self {
            crate::qad::special::normal_quantile(*self)
        }
    };
    ($name:ident, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn $name(&self) -> Self {
            f64::$name(*self)
        }
    };
}

impl Real for f64 {
    const DOT_FOLDS: bool = true;
    type Value = f64;

    #[inline]
    fn value(&self) -> f64 {
        *self
    }
    #[inline]
    fn additive_identity() -> Self {
        0.0
    }
    #[inline]
    fn multiplicative_identity() -> Self {
        1.0
    }
    #[inline]
    fn raise_to(&self, exponent: Self) -> Self {
        f64::powf(*self, exponent)
    }
    #[inline]
    fn raise_integer(&self, exponent: i32) -> Self {
        f64::powi(*self, exponent)
    }

    #[inline]
    fn accumulate(xs: &[Self]) -> Self {
        let mut acc = 0.0;
        for &x in xs {
            acc += x;
        }
        acc
    }
    #[inline]
    fn inner_product(xs: &[Self], ys: &[Self]) -> Self {
        assert_eq!(xs.len(), ys.len(), "inner_product: slice length mismatch");
        let mut acc = 0.0;
        for (&x, &y) in xs.iter().zip(ys) {
            acc += x * y;
        }
        acc
    }
    #[inline]
    fn weighted_accumulate(ws: &[Self::Value], xs: &[Self]) -> Self {
        assert_eq!(
            ws.len(),
            xs.len(),
            "weighted_accumulate: slice length mismatch"
        );
        let mut acc = 0.0;
        for (&w, &x) in ws.iter().zip(xs) {
            acc += w * x;
        }
        acc
    }
    #[inline]
    fn weighted_inner_product(ws: &[Self::Value], xs: &[Self], ys: &[Self]) -> Self {
        assert_eq!(
            ws.len(),
            xs.len(),
            "weighted_inner_product: slice length mismatch"
        );
        assert_eq!(
            xs.len(),
            ys.len(),
            "weighted_inner_product: slice length mismatch"
        );
        let mut acc = 0.0;
        for ((&w, &x), &y) in ws.iter().zip(xs).zip(ys) {
            acc += w * x * y;
        }
        acc
    }
    #[inline]
    fn max(&self, other: &Self) -> Self {
        if *self >= *other { *self } else { *other }
    }
    #[inline]
    fn min(&self, other: &Self) -> Self {
        if *self <= *other { *self } else { *other }
    }

    crate::qad::elementaries::for_each_unary_elementary!(impl_real_f64_unary);
}
