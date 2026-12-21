//! [`SecondOrderForward`]: a value, a first and a second derivative.

#[path = "second_order_forward_ops.rs"]
mod ops;

use crate::qad::real::Primitive;
use crate::qad::tape::carried;
use num_traits::Zero;
use std::fmt;

/// A forward-mode number: a value with its first and second derivatives.
#[derive(Clone, Copy)]
pub struct SecondOrderForward<T: Primitive> {
    value: T,
    d1: T,
    d2: T,
}

impl<T: Primitive> SecondOrderForward<T> {
    /// A number with the given value, first derivative and second derivative.
    #[inline]
    #[must_use]
    pub fn with_derivatives(value: T, first: T, second: T) -> Self {
        SecondOrderForward {
            value,
            d1: first,
            d2: second,
        }
    }

    /// A constant: `value` with zero derivatives.
    #[inline]
    pub fn constant(value: T) -> Self {
        SecondOrderForward {
            value,
            d1: T::zero(),
            d2: T::zero(),
        }
    }

    /// The input being differentiated: `value` with a unit first derivative and a zero second.
    #[inline]
    pub fn variable(value: T) -> Self {
        SecondOrderForward {
            value,
            d1: T::one(),
            d2: T::zero(),
        }
    }

    /// The value, without its derivatives.
    #[inline]
    pub fn value(&self) -> T {
        self.value
    }

    /// The first derivative with respect to the seeded input.
    #[inline]
    pub fn first_derivative(&self) -> T {
        self.d1
    }

    /// The second derivative with respect to the seeded input.
    #[inline]
    pub fn second_derivative(&self) -> T {
        self.d2
    }

    /// This number raised to the constant power `n`.
    pub fn raise_to(self, n: T) -> SecondOrderForward<T> {
        let v = self.value;
        let two = T::from(2.0).unwrap();
        let vn = v.powf(n);

        let gp = if n.is_zero() {
            T::zero()
        } else {
            n * v.powf(n - T::one())
        };
        let gpp = if n.is_zero() || n == T::one() {
            T::zero()
        } else {
            n * (n - T::one()) * v.powf(n - two)
        };
        SecondOrderForward {
            value: vn,
            d1: carried(gp, self.d1),
            d2: carried(gpp, self.d1) * self.d1 + carried(gp, self.d2),
        }
    }
}

macro_rules! stamp_second_order_forward_unary {
    ($name:ident, $doc:literal, $val:expr, $d1:expr, $d2:expr) => {
        impl<T: Primitive> SecondOrderForward<T> {
            #[doc = $doc]
            #[inline]
            pub fn $name(self) -> SecondOrderForward<T> {
                let v = self.value;
                let r = ($val)(v);
                let gp = ($d1)(v, r);
                let gpp = ($d2)(v, r, gp);
                SecondOrderForward {
                    value: r,
                    d1: carried(gp, self.d1),
                    d2: carried(gpp, self.d1) * self.d1 + carried(gp, self.d2),
                }
            }
        }
    };
}
crate::qad::elementaries::for_each_unary_elementary!(stamp_second_order_forward_unary);

impl<T: Primitive> From<T> for SecondOrderForward<T> {
    fn from(value: T) -> Self {
        SecondOrderForward::constant(value)
    }
}

impl From<i32> for SecondOrderForward<f64> {
    fn from(value: i32) -> Self {
        SecondOrderForward::constant(value as f64)
    }
}

impl<T: Primitive> fmt::Display for SecondOrderForward<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.value)
    }
}

impl<T: Primitive> fmt::Debug for SecondOrderForward<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "SecondOrderForward(v={}, d1={}, d2={})",
            self.value, self.d1, self.d2
        )
    }
}

impl<T: Primitive> Default for SecondOrderForward<T> {
    fn default() -> Self {
        SecondOrderForward::constant(T::zero())
    }
}

macro_rules! impl_real_second_order_forward_unary {
    ($name:ident, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn $name(&self) -> Self {
            SecondOrderForward::$name(*self)
        }
    };
}

impl crate::qad::real::Real for SecondOrderForward<f64> {
    type Value = f64;

    #[inline]
    fn value(&self) -> f64 {
        self.value
    }

    #[inline]
    fn additive_identity() -> Self {
        SecondOrderForward::constant(0.0)
    }

    #[inline]
    fn multiplicative_identity() -> Self {
        SecondOrderForward::constant(1.0)
    }
    #[inline]
    fn raise_to(&self, exponent: Self) -> Self {
        if exponent.d1.is_zero() && exponent.d2.is_zero() {
            return SecondOrderForward::raise_to(*self, exponent.value);
        }

        if self.value == 0.0 && exponent.value > 0.0 {
            let mut out = SecondOrderForward::raise_to(*self, exponent.value);
            let ue = self.d1 * exponent.d1;
            if exponent.value <= 1.0 && ue != 0.0 {
                out.d2 += 2.0 * f64::NEG_INFINITY * ue;
            }
            return out;
        }
        let mut out = SecondOrderForward::exponential(exponent * SecondOrderForward::ln(*self));
        out.value = self.value.powf(exponent.value);
        out
    }
    #[inline]
    fn raise_integer(&self, exponent: i32) -> Self {
        let v = self.value;
        let n = f64::from(exponent);

        let gp = if exponent == 0 {
            0.0
        } else {
            n * v.powi(exponent - 1)
        };
        let gpp = if exponent == 0 || exponent == 1 {
            0.0
        } else {
            n * (n - 1.0) * v.powi(exponent - 2)
        };
        SecondOrderForward {
            value: v.powi(exponent),
            d1: carried(gp, self.d1),
            d2: carried(gpp, self.d1) * self.d1 + carried(gp, self.d2),
        }
    }

    crate::qad::real::forward_folds!();
    #[inline]
    fn max(&self, other: &Self) -> Self {
        if self.value >= other.value {
            *self
        } else {
            *other
        }
    }
    #[inline]
    fn min(&self, other: &Self) -> Self {
        if self.value <= other.value {
            *self
        } else {
            *other
        }
    }

    crate::qad::elementaries::for_each_unary_elementary!(impl_real_second_order_forward_unary);
}
