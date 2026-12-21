//! Comparisons only inspect the passive value. They never record tape operations.
use super::real::Primitive;
use std::cmp::Ordering;
/// Partial order of the two primals. Signed zeros tie and NaNs are unordered.
#[inline]
pub fn compare_primal<T: Primitive>(left: T, right: T) -> Option<Ordering> {
    if left < right {
        Some(Ordering::Less)
    } else if left > right {
        Some(Ordering::Greater)
    } else if left == right {
        Some(Ordering::Equal)
    } else {
        None
    }
}
/// True for equal primal values, regardless of their derivative seeds.
#[inline]
pub fn same_primal<T: Primitive>(left: T, right: T) -> bool {
    compare_primal(left, right) == Some(Ordering::Equal)
}
