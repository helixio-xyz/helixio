//! The elementary functions on a [`MultiDirectionForward`].

use super::MultiDirectionForward;
use crate::qad::elementaries::{pow_d_base, pow_d_exp, powi_d};
use crate::qad::real::Primitive;

macro_rules! stamp_multi_direction_forward_unary {
    ($name:ident, $doc:literal, $val:expr, $d1:expr, $d2:expr) => {
        #[doc = $doc]
        #[inline]
        pub fn $name<T: Primitive, const K: usize>(
            x: &MultiDirectionForward<T, K>,
        ) -> MultiDirectionForward<T, K> {
            let v = x.value;
            let result = ($val)(v);
            let deriv = ($d1)(v, result);
            x.chain_carried(result, deriv)
        }
    };
}

crate::qad::elementaries::for_each_unary_elementary!(stamp_multi_direction_forward_unary);

/// `base` raised to `exponent`, differentiating through both in every direction.
#[inline]
pub fn raise_to<T: Primitive, const K: usize>(
    base: &MultiDirectionForward<T, K>,
    exponent: &MultiDirectionForward<T, K>,
) -> MultiDirectionForward<T, K> {
    let bv = base.value;
    let ev = exponent.value;
    let result = bv.powf(ev);
    let d_base = pow_d_base(bv, ev, result);

    let exp_passive = exponent
        .derivatives
        .iter()
        .fold(true, |acc, t| acc & t.is_zero());
    let d_exp = if exp_passive {
        T::zero()
    } else {
        pow_d_exp(bv, result)
    };
    base.chain2_carried(*exponent, result, d_base, d_exp)
}

/// `base` raised to the integer `exponent`.
#[inline]
pub fn raise_integer<T: Primitive, const K: usize>(
    base: &MultiDirectionForward<T, K>,
    exponent: i32,
) -> MultiDirectionForward<T, K> {
    let bv = base.value;
    let result = bv.powi(exponent);
    let deriv = powi_d(bv, exponent);
    base.chain_carried(result, deriv)
}

/// The larger of `a` and `b` by value, with that operand's derivatives.
pub fn max<T: Primitive, const K: usize>(
    a: &MultiDirectionForward<T, K>,
    b: &MultiDirectionForward<T, K>,
) -> MultiDirectionForward<T, K> {
    if a.value >= b.value { *a } else { *b }
}

/// The smaller of `a` and `b` by value, with that operand's derivatives.
pub fn min<T: Primitive, const K: usize>(
    a: &MultiDirectionForward<T, K>,
    b: &MultiDirectionForward<T, K>,
) -> MultiDirectionForward<T, K> {
    if a.value <= b.value { *a } else { *b }
}
