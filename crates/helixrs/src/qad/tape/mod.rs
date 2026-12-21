//! The differentiating numbers and the tape.
//!
//! Forward mode carries the derivative along with the value:
//!
//! - [`first_order_forward::FirstOrderForward`]: one first derivative.
//! - [`second_order_forward::SecondOrderForward`]: a first and a second derivative.
//! - [`multi_direction_forward::MultiDirectionForward`]: `K` first derivatives in one pass.
//!
//! Reverse mode records and sweeps back: an [`adjoint::Adjoint`] writes what
//! it does on a [`Tape`], and one sweep gives every derivative of one output.

pub mod adjoint;
pub mod first_order_forward;
pub mod multi_direction_forward;
pub mod second_order_forward;
mod tape;

pub use tape::{Position, PositionError, Recording, Tape, TapeData, Taped};

use crate::qad::real::Primitive;

/// A local derivative times the derivative it carries forward.
///
/// At the edge of an elementary's domain the local derivative is infinite:
/// `sqrt` and `ln` at zero, a fractional power of zero. Carried into a zero
/// derivative that is `inf * 0`, a NaN, on a value that does not depend on the
/// seeded input at all. The reverse sweep never forms that product, because
/// it skips a zero adjoint, so the forward modes would disagree with it. A
/// zero derivative stays zero; anything else is the plain product, bit for bit.
#[inline]
pub(crate) fn carried<T: Primitive>(local: T, derivative: T) -> T {
    if derivative.is_zero() && !local.is_finite() {
        T::zero()
    } else {
        local * derivative
    }
}
