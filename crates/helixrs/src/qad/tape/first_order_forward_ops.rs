//! `+ - * /`, negation and comparison for [`FirstOrderForward`].

use super::FirstOrderForward;
use crate::qad::real::Primitive;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

macro_rules! impl_first_order_forward_binop {
    ($trait:ident, $method:ident, ($a:ident, $b:ident) => $body:expr) => {
        impl<T: Primitive> $trait<FirstOrderForward<T>> for FirstOrderForward<T> {
            type Output = FirstOrderForward<T>;
            #[inline]
            fn $method(self, rhs: FirstOrderForward<T>) -> FirstOrderForward<T> {
                let ($a, $b) = (self, rhs);
                $body
            }
        }
        impl<T: Primitive> $trait<&FirstOrderForward<T>> for FirstOrderForward<T> {
            type Output = FirstOrderForward<T>;
            #[inline]
            fn $method(self, rhs: &FirstOrderForward<T>) -> FirstOrderForward<T> {
                $trait::$method(self, *rhs)
            }
        }
        impl<T: Primitive> $trait<FirstOrderForward<T>> for &FirstOrderForward<T> {
            type Output = FirstOrderForward<T>;
            #[inline]
            fn $method(self, rhs: FirstOrderForward<T>) -> FirstOrderForward<T> {
                $trait::$method(*self, rhs)
            }
        }
        impl<T: Primitive> $trait<&FirstOrderForward<T>> for &FirstOrderForward<T> {
            type Output = FirstOrderForward<T>;
            #[inline]
            fn $method(self, rhs: &FirstOrderForward<T>) -> FirstOrderForward<T> {
                $trait::$method(*self, *rhs)
            }
        }
    };
}

macro_rules! impl_first_order_forward_binop_scalar_rhs {
    ($trait:ident, $method:ident, ($a:ident, $r:ident) => $body:expr) => {
        impl<T: Primitive> $trait<T> for FirstOrderForward<T> {
            type Output = FirstOrderForward<T>;
            #[inline]
            fn $method(self, rhs: T) -> FirstOrderForward<T> {
                let ($a, $r) = (self, rhs);
                $body
            }
        }
        impl<T: Primitive> $trait<T> for &FirstOrderForward<T> {
            type Output = FirstOrderForward<T>;
            #[inline]
            fn $method(self, rhs: T) -> FirstOrderForward<T> {
                $trait::$method(*self, rhs)
            }
        }
    };
}

macro_rules! impl_scalar_lhs_first_order_forward_binop {
    ($trait:ident, $method:ident, ($l:ident, $r:ident) => $body:expr) => {
        impl_scalar_lhs_first_order_forward_binop!(@one f64, $trait, $method, ($l, $r) => $body);
    };
    (@one $t:ty, $trait:ident, $method:ident, ($l:ident, $r:ident) => $body:expr) => {
        impl $trait<FirstOrderForward<$t>> for $t {
            type Output = FirstOrderForward<$t>;
            #[inline]
            fn $method(self, rhs: FirstOrderForward<$t>) -> FirstOrderForward<$t> {
                let ($l, $r) = (self, rhs);
                $body
            }
        }
        impl $trait<&FirstOrderForward<$t>> for $t {
            type Output = FirstOrderForward<$t>;
            #[inline]
            fn $method(self, rhs: &FirstOrderForward<$t>) -> FirstOrderForward<$t> {
                $trait::$method(self, *rhs)
            }
        }
    };
}

macro_rules! impl_first_order_forward_assign {
    ($trait:ident, $method:ident, $bin:ident, $bin_method:ident) => {
        impl<T: Primitive> $trait for FirstOrderForward<T> {
            #[inline]
            fn $method(&mut self, rhs: FirstOrderForward<T>) {
                *self = $bin::$bin_method(*self, rhs);
            }
        }
        impl<T: Primitive> $trait<&FirstOrderForward<T>> for FirstOrderForward<T> {
            #[inline]
            fn $method(&mut self, rhs: &FirstOrderForward<T>) {
                *self = $bin::$bin_method(*self, *rhs);
            }
        }
        impl<T: Primitive> $trait<T> for FirstOrderForward<T> {
            #[inline]
            fn $method(&mut self, rhs: T) {
                *self = $bin::$bin_method(*self, rhs);
            }
        }
    };
}

impl_first_order_forward_binop!(Add, add, (a, b) => FirstOrderForward {
    value: a.value + b.value,
    derivative: a.derivative + b.derivative,
});
impl_first_order_forward_binop!(Sub, sub, (a, b) => FirstOrderForward {
    value: a.value - b.value,
    derivative: a.derivative - b.derivative,
});
impl_first_order_forward_binop!(Mul, mul, (a, b) => FirstOrderForward {

    value: a.value * b.value,
    derivative: a.derivative * b.value + a.value * b.derivative,
});
impl_first_order_forward_binop!(Div, div, (a, b) => {

    let inv_b = T::one() / b.value;
    FirstOrderForward {
        value: a.value / b.value,
        derivative: (a.derivative * b.value - a.value * b.derivative) * inv_b * inv_b,
    }
});

impl_first_order_forward_binop_scalar_rhs!(Add, add, (a, r) => FirstOrderForward {
    value: a.value + r,
    derivative: a.derivative,
});
impl_first_order_forward_binop_scalar_rhs!(Sub, sub, (a, r) => FirstOrderForward {
    value: a.value - r,
    derivative: a.derivative,
});
impl_first_order_forward_binop_scalar_rhs!(Mul, mul, (a, r) => FirstOrderForward {
    value: a.value * r,
    derivative: a.derivative * r,
});
impl_first_order_forward_binop_scalar_rhs!(Div, div, (a, r) => {

    let inv = T::one() / r;
    FirstOrderForward {
        value: a.value / r,
        derivative: a.derivative * inv,
    }
});

impl_scalar_lhs_first_order_forward_binop!(Add, add, (l, r) => FirstOrderForward {
    value: l + r.value,
    derivative: r.derivative,
});
impl_scalar_lhs_first_order_forward_binop!(Sub, sub, (l, r) => FirstOrderForward {
    value: l - r.value,
    derivative: -r.derivative,
});
impl_scalar_lhs_first_order_forward_binop!(Mul, mul, (l, r) => FirstOrderForward {
    value: l * r.value,
    derivative: l * r.derivative,
});
impl_scalar_lhs_first_order_forward_binop!(Div, div, (l, r) => {

    let inv = 1.0 / r.value;
    FirstOrderForward {
        value: l / r.value,
        derivative: -l * r.derivative * inv * inv,
    }
});

impl_first_order_forward_assign!(AddAssign, add_assign, Add, add);
impl_first_order_forward_assign!(SubAssign, sub_assign, Sub, sub);
impl_first_order_forward_assign!(MulAssign, mul_assign, Mul, mul);
impl_first_order_forward_assign!(DivAssign, div_assign, Div, div);

impl<T: Primitive> Neg for FirstOrderForward<T> {
    type Output = FirstOrderForward<T>;
    #[inline]
    fn neg(self) -> FirstOrderForward<T> {
        FirstOrderForward {
            value: -self.value,
            derivative: -self.derivative,
        }
    }
}

impl<T: Primitive> Neg for &FirstOrderForward<T> {
    type Output = FirstOrderForward<T>;
    #[inline]
    fn neg(self) -> FirstOrderForward<T> {
        -*self
    }
}

// Equality and order are the value's alone, and deliberately so: a pricing
// body branches on them, and a branch that also read the derivative would
// take a different path in a differentiating mode than it does in `f64`,
// which is the one thing the cross-mode value identity forbids. Two numbers
// that compare equal here may carry different derivatives; a test that means
// to compare those reads them.
impl<T: Primitive> PartialEq for FirstOrderForward<T> {
    fn eq(&self, other: &Self) -> bool {
        crate::qad::same_primal(self.value, other.value)
    }
}

impl<T: Primitive> PartialEq<T> for FirstOrderForward<T> {
    fn eq(&self, other: &T) -> bool {
        crate::qad::same_primal(self.value, *other)
    }
}

impl<T: Primitive> PartialOrd for FirstOrderForward<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        crate::qad::compare_primal(self.value, other.value)
    }
}

impl<T: Primitive> PartialOrd<T> for FirstOrderForward<T> {
    fn partial_cmp(&self, other: &T) -> Option<std::cmp::Ordering> {
        crate::qad::compare_primal(self.value, *other)
    }
}
