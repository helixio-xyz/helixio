//! [`FirstOrderForward`]: a value and one first derivative.

#[path = "first_order_forward_functions.rs"]
pub mod functions;
#[path = "first_order_forward_ops.rs"]
mod ops;

use crate::qad::real::Primitive;
use std::fmt;

/// A forward-mode number: a value and one first derivative.
#[derive(Clone, Copy)]
pub struct FirstOrderForward<T: Primitive> {
    value: T,
    derivative: T,
}

impl<T: Primitive> FirstOrderForward<T> {
    /// A number with the given value and first derivative.
    #[must_use]
    pub fn with_derivative(value: T, derivative: T) -> Self {
        FirstOrderForward { value, derivative }
    }

    /// A constant: `value` with a zero derivative.
    pub fn constant(value: T) -> Self {
        FirstOrderForward {
            value,
            derivative: T::zero(),
        }
    }

    /// The input being differentiated: `value` with a unit derivative.
    pub fn variable(value: T) -> Self {
        FirstOrderForward {
            value,
            derivative: T::one(),
        }
    }

    /// The value, without its derivative.
    #[inline]
    pub fn value(&self) -> T {
        self.value
    }

    /// The first derivative with respect to the seeded input.
    #[inline]
    pub fn first_derivative(&self) -> T {
        self.derivative
    }
}

impl<T: Primitive> From<T> for FirstOrderForward<T> {
    fn from(value: T) -> Self {
        FirstOrderForward::constant(value)
    }
}

impl From<i32> for FirstOrderForward<f64> {
    fn from(value: i32) -> Self {
        FirstOrderForward::constant(value as f64)
    }
}

impl<T: Primitive> fmt::Display for FirstOrderForward<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.value)
    }
}

impl<T: Primitive> fmt::Debug for FirstOrderForward<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FirstOrderForward({}, deriv={})",
            self.value, self.derivative
        )
    }
}

impl<T: Primitive> Default for FirstOrderForward<T> {
    fn default() -> Self {
        FirstOrderForward::constant(T::zero())
    }
}

macro_rules! impl_real_first_order_forward_unary {
    ($name:ident, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn $name(&self) -> Self {
            functions::$name(self)
        }
    };
}

impl crate::qad::real::Real for FirstOrderForward<f64> {
    type Value = f64;

    #[inline]
    fn value(&self) -> f64 {
        self.value
    }

    #[inline]
    fn additive_identity() -> Self {
        FirstOrderForward::constant(0.0)
    }

    #[inline]
    fn multiplicative_identity() -> Self {
        FirstOrderForward::constant(1.0)
    }
    #[inline]
    fn raise_to(&self, exponent: Self) -> Self {
        functions::raise_to(self, &exponent)
    }
    #[inline]
    fn raise_integer(&self, exponent: i32) -> Self {
        functions::raise_integer(self, exponent)
    }

    crate::qad::real::forward_folds!();
    #[inline]
    fn max(&self, other: &Self) -> Self {
        functions::max(self, other)
    }
    #[inline]
    fn min(&self, other: &Self) -> Self {
        functions::min(self, other)
    }

    crate::qad::elementaries::for_each_unary_elementary!(impl_real_first_order_forward_unary);
}
