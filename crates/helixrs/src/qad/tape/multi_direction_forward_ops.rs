//! `+ - * /`, negation and comparison for [`MultiDirectionForward`].

use super::MultiDirectionForward;
use crate::qad::real::Primitive;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

// Equality and order are the value's alone, and deliberately so: a pricing
// body branches on them, and a branch that also read the derivative would
// take a different path in a differentiating mode than it does in `f64`,
// which is the one thing the cross-mode value identity forbids. Two numbers
// that compare equal here may carry different derivatives; a test that means
// to compare those reads them.
impl<T: Primitive, const K: usize> PartialEq for MultiDirectionForward<T, K> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        crate::qad::same_primal(self.value, other.value)
    }
}

impl<T: Primitive, const K: usize> PartialOrd for MultiDirectionForward<T, K> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        crate::qad::compare_primal(self.value, other.value)
    }
}

impl<T: Primitive, const K: usize> Add for MultiDirectionForward<T, K> {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        self.chain2(rhs, self.value + rhs.value, T::one(), T::one())
    }
}

impl<T: Primitive, const K: usize> Sub for MultiDirectionForward<T, K> {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        self.chain2(rhs, self.value - rhs.value, T::one(), -T::one())
    }
}

impl<T: Primitive, const K: usize> Mul for MultiDirectionForward<T, K> {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        self.chain2(rhs, self.value * rhs.value, rhs.value, self.value)
    }
}

impl<T: Primitive, const K: usize> Div for MultiDirectionForward<T, K> {
    type Output = Self;
    #[inline]
    fn div(self, rhs: Self) -> Self {
        let inv = T::one() / rhs.value;
        let q_recip = self.value * inv;
        self.chain2(rhs, self.value / rhs.value, inv, -q_recip * inv)
    }
}

impl<T: Primitive, const K: usize> Neg for MultiDirectionForward<T, K> {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        self.chain(-self.value, -T::one())
    }
}

macro_rules! multi_direction_forward_assign {
    ($trait:ident, $method:ident, $op:tt) => {
        impl<T: Primitive, const K: usize> $trait for MultiDirectionForward<T, K> {
            #[inline]
            fn $method(&mut self, rhs: Self) {
                *self = *self $op rhs;
            }
        }
    };
}
multi_direction_forward_assign!(AddAssign, add_assign, +);
multi_direction_forward_assign!(SubAssign, sub_assign, -);
multi_direction_forward_assign!(MulAssign, mul_assign, *);
multi_direction_forward_assign!(DivAssign, div_assign, /);

macro_rules! multi_direction_forward_binop_refs {
    ($trait:ident, $method:ident) => {
        impl<T: Primitive, const K: usize> $trait<&MultiDirectionForward<T, K>>
            for MultiDirectionForward<T, K>
        {
            type Output = MultiDirectionForward<T, K>;
            #[inline]
            fn $method(self, rhs: &MultiDirectionForward<T, K>) -> MultiDirectionForward<T, K> {
                $trait::$method(self, *rhs)
            }
        }
        impl<T: Primitive, const K: usize> $trait<MultiDirectionForward<T, K>>
            for &MultiDirectionForward<T, K>
        {
            type Output = MultiDirectionForward<T, K>;
            #[inline]
            fn $method(self, rhs: MultiDirectionForward<T, K>) -> MultiDirectionForward<T, K> {
                $trait::$method(*self, rhs)
            }
        }
        impl<T: Primitive, const K: usize> $trait<&MultiDirectionForward<T, K>>
            for &MultiDirectionForward<T, K>
        {
            type Output = MultiDirectionForward<T, K>;
            #[inline]
            fn $method(self, rhs: &MultiDirectionForward<T, K>) -> MultiDirectionForward<T, K> {
                $trait::$method(*self, *rhs)
            }
        }
    };
}
multi_direction_forward_binop_refs!(Add, add);
multi_direction_forward_binop_refs!(Sub, sub);
multi_direction_forward_binop_refs!(Mul, mul);
multi_direction_forward_binop_refs!(Div, div);

macro_rules! impl_multi_direction_forward_binop_scalar_rhs {
    ($trait:ident, $method:ident, ($a:ident, $r:ident) => $body:expr) => {
        impl<T: Primitive, const K: usize> $trait<T> for MultiDirectionForward<T, K> {
            type Output = MultiDirectionForward<T, K>;
            #[inline]
            fn $method(self, rhs: T) -> MultiDirectionForward<T, K> {
                let ($a, $r) = (self, rhs);
                $body
            }
        }
        impl<T: Primitive, const K: usize> $trait<T> for &MultiDirectionForward<T, K> {
            type Output = MultiDirectionForward<T, K>;
            #[inline]
            fn $method(self, rhs: T) -> MultiDirectionForward<T, K> {
                $trait::$method(*self, rhs)
            }
        }
    };
}

impl_multi_direction_forward_binop_scalar_rhs!(Add, add, (a, r) => MultiDirectionForward { value: a.value + r, derivatives: a.derivatives });
impl_multi_direction_forward_binop_scalar_rhs!(Sub, sub, (a, r) => MultiDirectionForward { value: a.value - r, derivatives: a.derivatives });
impl_multi_direction_forward_binop_scalar_rhs!(Mul, mul, (a, r) => a.chain(a.value * r, r));
impl_multi_direction_forward_binop_scalar_rhs!(Div, div, (a, r) => {

    let inv = T::one() / r;
    a.chain(a.value / r, inv)
});

macro_rules! multi_direction_forward_scalar_assign {
    ($trait:ident, $method:ident, $op:tt) => {
        impl<T: Primitive, const K: usize> $trait<T> for MultiDirectionForward<T, K> {
            #[inline]
            fn $method(&mut self, rhs: T) {
                *self = *self $op rhs;
            }
        }
    };
}
multi_direction_forward_scalar_assign!(AddAssign, add_assign, +);
multi_direction_forward_scalar_assign!(SubAssign, sub_assign, -);
multi_direction_forward_scalar_assign!(MulAssign, mul_assign, *);
multi_direction_forward_scalar_assign!(DivAssign, div_assign, /);

macro_rules! impl_scalar_lhs_multi_direction_forward_binop {
    ($trait:ident, $method:ident, ($l:ident, $r:ident) => $body:expr) => {
        impl<const K: usize> $trait<MultiDirectionForward<f64, K>> for f64 {
            type Output = MultiDirectionForward<f64, K>;
            #[inline]
            fn $method(self, rhs: MultiDirectionForward<f64, K>) -> MultiDirectionForward<f64, K> {
                let ($l, $r) = (self, rhs);
                $body
            }
        }
        impl<const K: usize> $trait<&MultiDirectionForward<f64, K>> for f64 {
            type Output = MultiDirectionForward<f64, K>;
            #[inline]
            fn $method(self, rhs: &MultiDirectionForward<f64, K>) -> MultiDirectionForward<f64, K> {
                $trait::$method(self, *rhs)
            }
        }
    };
}

impl_scalar_lhs_multi_direction_forward_binop!(Add, add, (l, r) => MultiDirectionForward { value: l + r.value, derivatives: r.derivatives });
impl_scalar_lhs_multi_direction_forward_binop!(Sub, sub, (l, r) => r.chain(l - r.value, -1.0));
impl_scalar_lhs_multi_direction_forward_binop!(Mul, mul, (l, r) => r.chain(l * r.value, l));
impl_scalar_lhs_multi_direction_forward_binop!(Div, div, (l, r) => {

    let inv = 1.0 / r.value;
    r.chain(l / r.value, -l * inv * inv)
});
