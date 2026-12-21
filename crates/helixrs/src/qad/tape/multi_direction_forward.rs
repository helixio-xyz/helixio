//! [`MultiDirectionForward`]: a value and `K` first derivatives, one per direction.

#[path = "multi_direction_forward_functions.rs"]
pub mod functions;
#[path = "multi_direction_forward_ops.rs"]
mod ops;

use crate::qad::real::Primitive;
use crate::qad::tape::carried;
use std::fmt;

/// A forward-mode number: a value and `K` first derivatives, one per direction.
#[derive(Clone, Copy, Debug)]
pub struct MultiDirectionForward<T: Primitive, const K: usize> {
    pub(crate) value: T,
    pub(crate) derivatives: [T; K],
}

impl<T: Primitive, const K: usize> MultiDirectionForward<T, K> {
    /// A number with the given value and one derivative per direction.
    #[inline]
    #[must_use]
    pub fn with_derivatives(value: T, derivatives: [T; K]) -> Self {
        MultiDirectionForward { value, derivatives }
    }

    /// A constant: `value` with a zero derivative in every direction.
    #[inline]
    pub fn constant(value: T) -> Self {
        MultiDirectionForward {
            value,
            derivatives: [T::zero(); K],
        }
    }

    /// The value, without its derivatives.
    #[inline]
    pub fn value(&self) -> T {
        self.value
    }

    /// The derivative in each direction.
    #[inline]
    pub fn first_derivatives(&self) -> &[T; K] {
        &self.derivatives
    }

    /// An input being differentiated in `direction`: `value` with a unit derivative
    /// there and zero in every other direction.
    ///
    /// # Panics
    /// If `direction` is not below `K`.
    #[inline]
    pub fn variable(value: T, direction: usize) -> Self {
        let mut derivatives = [T::zero(); K];
        derivatives[direction] = T::one();
        MultiDirectionForward { value, derivatives }
    }

    #[inline]
    pub(crate) fn chain(self, r: T, d: T) -> Self {
        let mut t = self.derivatives;
        for x in t.iter_mut() {
            *x *= d;
        }
        MultiDirectionForward {
            value: r,
            derivatives: t,
        }
    }

    /// [`chain`](Self::chain) where the local derivative may be infinite: a
    /// direction with a zero derivative stays zero. See [`carried`].
    #[inline]
    pub(crate) fn chain_carried(self, r: T, d: T) -> Self {
        if d.is_finite() {
            return self.chain(r, d);
        }
        let mut t = self.derivatives;
        for x in t.iter_mut() {
            *x = carried(d, *x);
        }
        MultiDirectionForward {
            value: r,
            derivatives: t,
        }
    }

    /// [`chain2`](Self::chain2) under the same rule.
    #[inline]
    pub(crate) fn chain2_carried(self, rhs: Self, r: T, da: T, db: T) -> Self {
        if da.is_finite() && db.is_finite() {
            return self.chain2(rhs, r, da, db);
        }
        let mut t = self.derivatives;
        for (x, &tb) in t.iter_mut().zip(rhs.derivatives.iter()) {
            *x = carried(da, *x) + carried(db, tb);
        }
        MultiDirectionForward {
            value: r,
            derivatives: t,
        }
    }

    #[inline]
    pub(crate) fn chain2(self, rhs: Self, r: T, da: T, db: T) -> Self {
        let mut t = self.derivatives;
        for (x, &tb) in t.iter_mut().zip(rhs.derivatives.iter()) {
            *x = *x * da + tb * db;
        }
        MultiDirectionForward {
            value: r,
            derivatives: t,
        }
    }
}

impl<T: Primitive, const K: usize> Default for MultiDirectionForward<T, K> {
    #[inline]
    fn default() -> Self {
        Self::constant(T::zero())
    }
}

impl<T: Primitive, const K: usize> From<T> for MultiDirectionForward<T, K> {
    #[inline]
    fn from(value: T) -> Self {
        Self::constant(value)
    }
}

impl<const K: usize> From<i32> for MultiDirectionForward<f64, K> {
    #[inline]
    fn from(value: i32) -> Self {
        Self::constant(value as f64)
    }
}

impl<T: Primitive, const K: usize> fmt::Display for MultiDirectionForward<T, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.value)
    }
}

macro_rules! impl_real_multi_direction_forward_unary {
    ($name:ident, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn $name(&self) -> Self {
            functions::$name(self)
        }
    };
}

impl<const K: usize> crate::qad::real::Real for MultiDirectionForward<f64, K> {
    type Value = f64;

    #[inline]
    fn value(&self) -> f64 {
        self.value
    }

    #[inline]
    fn additive_identity() -> Self {
        Self::constant(0.0)
    }

    #[inline]
    fn multiplicative_identity() -> Self {
        Self::constant(1.0)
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

    crate::qad::elementaries::for_each_unary_elementary!(impl_real_multi_direction_forward_unary);
}
