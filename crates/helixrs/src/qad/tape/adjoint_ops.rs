//! `+ - * /`, negation and comparison for [`Adjoint`], each recorded on the
//! active tape.

use super::*;
use std::ops::{AddAssign, DivAssign, MulAssign, Neg, SubAssign};

macro_rules! impl_adjoint_binop {
    ($trait:ident, $method:ident, ($a:ident, $b:ident, $a_slot:ident, $b_slot:ident) => $body:block) => {
        impl<T: Taped> ::core::ops::$trait<Adjoint<T>> for Adjoint<T> {
            type Output = Adjoint<T>;
            #[inline]
            fn $method(self, rhs: Adjoint<T>) -> Adjoint<T> {
                let $a = self.value;
                let $b = rhs.value;
                let $a_slot = self.slot();
                let $b_slot = rhs.slot();
                $body
            }
        }
        impl<T: Taped> ::core::ops::$trait<&Adjoint<T>> for &Adjoint<T> {
            type Output = Adjoint<T>;
            #[inline]
            fn $method(self, rhs: &Adjoint<T>) -> Adjoint<T> {
                let $a = self.value;
                let $b = rhs.value;
                let $a_slot = self.slot();
                let $b_slot = rhs.slot();
                $body
            }
        }
        impl<T: Taped> ::core::ops::$trait<&Adjoint<T>> for Adjoint<T> {
            type Output = Adjoint<T>;
            #[inline]
            fn $method(self, rhs: &Adjoint<T>) -> Adjoint<T> {
                let $a = self.value;
                let $b = rhs.value;
                let $a_slot = self.slot();
                let $b_slot = rhs.slot();
                $body
            }
        }
        impl<T: Taped> ::core::ops::$trait<Adjoint<T>> for &Adjoint<T> {
            type Output = Adjoint<T>;
            #[inline]
            fn $method(self, rhs: Adjoint<T>) -> Adjoint<T> {
                let $a = self.value;
                let $b = rhs.value;
                let $a_slot = self.slot();
                let $b_slot = rhs.slot();
                $body
            }
        }
    };
}

macro_rules! impl_adjoint_binop_scalar_rhs {
    ($trait:ident, $method:ident, ($a:ident, $r:ident, $a_slot:ident) => $body:block) => {
        impl<T: Taped> ::core::ops::$trait<T> for Adjoint<T> {
            type Output = Adjoint<T>;
            #[inline]
            fn $method(self, rhs: T) -> Adjoint<T> {
                let $a = self.value;
                let $r = rhs;
                let $a_slot = self.slot();
                $body
            }
        }
        impl<T: Taped> ::core::ops::$trait<T> for &Adjoint<T> {
            type Output = Adjoint<T>;
            #[inline]
            fn $method(self, rhs: T) -> Adjoint<T> {
                let $a = self.value;
                let $r = rhs;
                let $a_slot = self.slot();
                $body
            }
        }
    };
}

macro_rules! impl_scalar_lhs_adjoint_binop {
    ($trait:ident, $method:ident, ($l:ident, $r:ident, $r_slot:ident) => $body:block) => {
        impl ::core::ops::$trait<Adjoint<f64>> for f64 {
            type Output = Adjoint<f64>;
            #[inline]
            fn $method(self, rhs: Adjoint<f64>) -> Adjoint<f64> {
                let $l = self;
                let $r = rhs.value;
                let $r_slot = rhs.slot();
                $body
            }
        }
        impl ::core::ops::$trait<&Adjoint<f64>> for f64 {
            type Output = Adjoint<f64>;
            #[inline]
            fn $method(self, rhs: &Adjoint<f64>) -> Adjoint<f64> {
                let $l = self;
                let $r = rhs.value;
                let $r_slot = rhs.slot();
                $body
            }
        }
    };
}

impl_adjoint_binop!(Add, add, (a, b, a_s, b_s) => {
    record_binary_unit(a + b, a_s, false, b_s, false)
});
impl_adjoint_binop!(Sub, sub, (a, b, a_s, b_s) => {
    record_binary_unit(a - b, a_s, false, b_s, true)
});
impl_adjoint_binop!(Mul, mul, (a, b, a_s, b_s) => {

    record_binary(a * b, a_s, b, b_s, a)
});
impl_adjoint_binop!(Div, div, (a, b, a_s, b_s) => {

    let inv_b = T::one() / b;
    record_binary(a / b, a_s, inv_b, b_s, -a * inv_b * inv_b)
});

impl_adjoint_binop_scalar_rhs!(Add, add, (a, r, a_s) => {
    record_unary_unit(a + r, a_s, false)
});
impl_adjoint_binop_scalar_rhs!(Sub, sub, (a, r, a_s) => {
    record_unary_unit(a - r, a_s, false)
});
impl_adjoint_binop_scalar_rhs!(Mul, mul, (a, r, a_s) => {
    record_unary(a * r, a_s, r)
});
impl_adjoint_binop_scalar_rhs!(Div, div, (a, r, a_s) => {

    let inv = T::one() / r;
    record_unary(a / r, a_s, inv)
});

impl_scalar_lhs_adjoint_binop!(Add, add, (l, r, r_s) => {
    record_unary_unit(l + r, r_s, false)
});
impl_scalar_lhs_adjoint_binop!(Sub, sub, (l, r, r_s) => {
    record_unary_unit(l - r, r_s, true)
});
impl_scalar_lhs_adjoint_binop!(Mul, mul, (l, r, r_s) => {
    record_unary(l * r, r_s, l)
});
impl_scalar_lhs_adjoint_binop!(Div, div, (l, r, r_s) => {

    let inv = 1.0 / r;
    record_unary(l / r, r_s, -l * inv * inv)
});

impl<T: Taped> Neg for Adjoint<T> {
    type Output = Adjoint<T>;
    #[inline]
    fn neg(self) -> Adjoint<T> {
        record_unary_unit(-self.value, self.slot(), true)
    }
}

impl<T: Taped> Neg for &Adjoint<T> {
    type Output = Adjoint<T>;
    #[inline]
    fn neg(self) -> Adjoint<T> {
        record_unary_unit(-self.value, self.slot(), true)
    }
}

impl<T: Taped> AddAssign for Adjoint<T> {
    fn add_assign(&mut self, rhs: Adjoint<T>) {
        *self = *self + rhs;
    }
}

impl<T: Taped> AddAssign<&Adjoint<T>> for Adjoint<T> {
    fn add_assign(&mut self, rhs: &Adjoint<T>) {
        *self = *self + rhs;
    }
}

impl<T: Taped> AddAssign<T> for Adjoint<T> {
    fn add_assign(&mut self, rhs: T) {
        *self = *self + rhs;
    }
}

impl<T: Taped> SubAssign for Adjoint<T> {
    fn sub_assign(&mut self, rhs: Adjoint<T>) {
        *self = *self - rhs;
    }
}

impl<T: Taped> SubAssign<&Adjoint<T>> for Adjoint<T> {
    fn sub_assign(&mut self, rhs: &Adjoint<T>) {
        *self = *self - rhs;
    }
}

impl<T: Taped> SubAssign<T> for Adjoint<T> {
    fn sub_assign(&mut self, rhs: T) {
        *self = *self - rhs;
    }
}

impl<T: Taped> MulAssign for Adjoint<T> {
    fn mul_assign(&mut self, rhs: Adjoint<T>) {
        *self = *self * rhs;
    }
}

impl<T: Taped> MulAssign<&Adjoint<T>> for Adjoint<T> {
    fn mul_assign(&mut self, rhs: &Adjoint<T>) {
        *self = *self * rhs;
    }
}

impl<T: Taped> MulAssign<T> for Adjoint<T> {
    fn mul_assign(&mut self, rhs: T) {
        *self = *self * rhs;
    }
}

impl<T: Taped> DivAssign for Adjoint<T> {
    fn div_assign(&mut self, rhs: Adjoint<T>) {
        *self = *self / rhs;
    }
}

impl<T: Taped> DivAssign<&Adjoint<T>> for Adjoint<T> {
    fn div_assign(&mut self, rhs: &Adjoint<T>) {
        *self = *self / rhs;
    }
}

impl<T: Taped> DivAssign<T> for Adjoint<T> {
    fn div_assign(&mut self, rhs: T) {
        *self = *self / rhs;
    }
}

// Equality and order are the value's alone, and deliberately so: a pricing
// body branches on them, and a branch that also read the derivative would
// take a different path in a differentiating mode than it does in `f64`,
// which is the one thing the cross-mode value identity forbids. Two numbers
// that compare equal here may carry different derivatives; a test that means
// to compare those reads them.
impl<T: Taped> PartialEq for Adjoint<T> {
    fn eq(&self, other: &Self) -> bool {
        crate::qad::same_primal(self.value, other.value)
    }
}

impl<T: Taped> PartialEq<T> for Adjoint<T> {
    fn eq(&self, other: &T) -> bool {
        crate::qad::same_primal(self.value, *other)
    }
}

impl<T: Taped> PartialOrd for Adjoint<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        crate::qad::compare_primal(self.value, other.value)
    }
}

impl<T: Taped> PartialOrd<T> for Adjoint<T> {
    fn partial_cmp(&self, other: &T) -> Option<std::cmp::Ordering> {
        crate::qad::compare_primal(self.value, *other)
    }
}
