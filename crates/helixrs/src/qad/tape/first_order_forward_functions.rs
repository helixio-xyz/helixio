//! The elementary functions on a [`FirstOrderForward`].

use super::FirstOrderForward;
use crate::qad::elementaries::{pow_d_base, pow_d_exp, powi_d};
use crate::qad::real::Primitive;
use crate::qad::tape::carried;

macro_rules! stamp_first_order_forward_unary {
    ($name:ident, $doc:literal, $val:expr, $d1:expr, $d2:expr) => {
        #[doc = $doc]
        #[inline]
        pub fn $name<T: Primitive>(x: &FirstOrderForward<T>) -> FirstOrderForward<T> {
            let v = x.value();
            let result = ($val)(v);
            let deriv = ($d1)(v, result);
            FirstOrderForward::with_derivative(result, carried(deriv, x.first_derivative()))
        }
    };
}

crate::qad::elementaries::for_each_unary_elementary!(stamp_first_order_forward_unary);

/// `base` raised to `exponent`, differentiating through both.
#[inline]
pub fn raise_to<T: Primitive>(
    base: &FirstOrderForward<T>,
    exponent: &FirstOrderForward<T>,
) -> FirstOrderForward<T> {
    let bv = base.value();
    let ev = exponent.value();
    let result = bv.powf(ev);
    let d_base = pow_d_base(bv, ev, result);
    if exponent.first_derivative().is_zero() {
        return FirstOrderForward::with_derivative(
            result,
            carried(d_base, base.first_derivative()),
        );
    }
    let d_exp = pow_d_exp(bv, result);
    FirstOrderForward::with_derivative(
        result,
        carried(d_base, base.first_derivative()) + carried(d_exp, exponent.first_derivative()),
    )
}

/// `base` raised to the integer `exponent`.
#[inline]
pub fn raise_integer<T: Primitive>(
    base: &FirstOrderForward<T>,
    exponent: i32,
) -> FirstOrderForward<T> {
    let bv = base.value();
    let result = bv.powi(exponent);
    let deriv = powi_d(bv, exponent);
    FirstOrderForward::with_derivative(result, carried(deriv, base.first_derivative()))
}

/// The larger of `a` and `b` by value, with that operand's derivative.
pub fn max<T: Primitive>(
    a: &FirstOrderForward<T>,
    b: &FirstOrderForward<T>,
) -> FirstOrderForward<T> {
    if a.value() >= b.value() { *a } else { *b }
}

/// The smaller of `a` and `b` by value, with that operand's derivative.
pub fn min<T: Primitive>(
    a: &FirstOrderForward<T>,
    b: &FirstOrderForward<T>,
) -> FirstOrderForward<T> {
    if a.value() <= b.value() { *a } else { *b }
}
