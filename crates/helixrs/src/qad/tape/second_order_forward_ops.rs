//! `+ - * /`, negation and comparison for [`SecondOrderForward`].

use super::SecondOrderForward;
use crate::qad::real::Primitive;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

macro_rules! impl_scalar_lhs_second_order_forward_binop {
    ($trait:ident, $method:ident, ($l:ident, $r:ident) => $body:expr) => {
        impl_scalar_lhs_second_order_forward_binop!(@one f64, $trait, $method, ($l, $r) => $body);
    };
    (@one $t:ty, $trait:ident, $method:ident, ($l:ident, $r:ident) => $body:expr) => {
        impl $trait<SecondOrderForward<$t>> for $t {
            type Output = SecondOrderForward<$t>;
            #[inline]
            fn $method(self, rhs: SecondOrderForward<$t>) -> SecondOrderForward<$t> {
                let ($l, $r) = (self, rhs);
                $body
            }
        }
    };
}

impl<T: Primitive> Add for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        SecondOrderForward {
            value: self.value + rhs.value,
            d1: self.d1 + rhs.d1,
            d2: self.d2 + rhs.d2,
        }
    }
}

impl<T: Primitive> Add<T> for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn add(self, rhs: T) -> Self {
        SecondOrderForward {
            value: self.value + rhs,
            d1: self.d1,
            d2: self.d2,
        }
    }
}

impl_scalar_lhs_second_order_forward_binop!(Add, add, (l, r) => SecondOrderForward {
    value: l + r.value,
    d1: r.d1,
    d2: r.d2,
});

impl<T: Primitive> Sub for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        SecondOrderForward {
            value: self.value - rhs.value,
            d1: self.d1 - rhs.d1,
            d2: self.d2 - rhs.d2,
        }
    }
}

impl<T: Primitive> Sub<T> for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn sub(self, rhs: T) -> Self {
        SecondOrderForward {
            value: self.value - rhs,
            d1: self.d1,
            d2: self.d2,
        }
    }
}

impl_scalar_lhs_second_order_forward_binop!(Sub, sub, (l, r) => SecondOrderForward {
    value: l - r.value,
    d1: -r.d1,
    d2: -r.d2,
});

impl<T: Primitive> Mul for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        let two = T::from(2.0).unwrap();
        SecondOrderForward {
            value: self.value * rhs.value,
            d1: self.d1 * rhs.value + self.value * rhs.d1,
            d2: self.d2 * rhs.value + two * self.d1 * rhs.d1 + self.value * rhs.d2,
        }
    }
}

impl<T: Primitive> Mul<T> for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn mul(self, rhs: T) -> Self {
        SecondOrderForward {
            value: self.value * rhs,
            d1: self.d1 * rhs,
            d2: self.d2 * rhs,
        }
    }
}

impl_scalar_lhs_second_order_forward_binop!(Mul, mul, (l, r) => SecondOrderForward {
    value: l * r.value,
    d1: l * r.d1,
    d2: l * r.d2,
});

impl<T: Primitive> Div for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn div(self, rhs: Self) -> Self {
        let two = T::from(2.0).unwrap();
        let inv_b = T::one() / rhs.value;
        let inv_b2 = inv_b * inv_b;
        let inv_b3 = inv_b2 * inv_b;
        let recip = SecondOrderForward {
            value: inv_b,
            d1: -rhs.d1 * inv_b2,
            d2: two * rhs.d1 * rhs.d1 * inv_b3 - rhs.d2 * inv_b2,
        };
        let quotient = self.value / rhs.value;
        let mut out = self * recip;
        out.value = quotient;
        out
    }
}

impl<T: Primitive> Div<T> for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn div(self, rhs: T) -> Self {
        let inv = T::one() / rhs;
        SecondOrderForward {
            value: self.value / rhs,
            d1: self.d1 * inv,
            d2: self.d2 * inv,
        }
    }
}

impl_scalar_lhs_second_order_forward_binop!(Div, div, (l, r) => SecondOrderForward::constant(l) / r);

impl<T: Primitive> Neg for SecondOrderForward<T> {
    type Output = SecondOrderForward<T>;
    #[inline]
    fn neg(self) -> Self {
        SecondOrderForward {
            value: -self.value,
            d1: -self.d1,
            d2: -self.d2,
        }
    }
}

macro_rules! impl_second_order_forward_assign {
    ($trait:ident, $method:ident, $bin:ident, $bin_method:ident) => {
        impl<T: Primitive> $trait for SecondOrderForward<T> {
            #[inline]
            fn $method(&mut self, rhs: SecondOrderForward<T>) {
                *self = $bin::$bin_method(*self, rhs);
            }
        }
        impl<T: Primitive> $trait<T> for SecondOrderForward<T> {
            #[inline]
            fn $method(&mut self, rhs: T) {
                *self = $bin::$bin_method(*self, rhs);
            }
        }
    };
}

impl_second_order_forward_assign!(AddAssign, add_assign, Add, add);
impl_second_order_forward_assign!(SubAssign, sub_assign, Sub, sub);
impl_second_order_forward_assign!(MulAssign, mul_assign, Mul, mul);
impl_second_order_forward_assign!(DivAssign, div_assign, Div, div);

// Equality and order are the value's alone, and deliberately so: a pricing
// body branches on them, and a branch that also read the derivative would
// take a different path in a differentiating mode than it does in `f64`,
// which is the one thing the cross-mode value identity forbids. Two numbers
// that compare equal here may carry different derivatives; a test that means
// to compare those reads them.
impl<T: Primitive> PartialEq for SecondOrderForward<T> {
    fn eq(&self, other: &Self) -> bool {
        crate::qad::same_primal(self.value, other.value)
    }
}

impl<T: Primitive> PartialOrd for SecondOrderForward<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        crate::qad::compare_primal(self.value, other.value)
    }
}
