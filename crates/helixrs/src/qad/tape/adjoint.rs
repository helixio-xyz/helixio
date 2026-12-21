//! [`Adjoint`]: a value and its slot on the active tape.

// Reaches the active tape through the thread-local raw pointer.
#![allow(unsafe_code)]

#[path = "adjoint_functions.rs"]
pub mod functions;
#[path = "adjoint_ops.rs"]
mod ops;

use crate::qad::tape::{Tape, TapeData, Taped};
use std::fmt;

/// A reverse-mode number: a value and the slot that identifies it on the active tape.
#[derive(Clone, Copy)]
pub struct Adjoint<T: Taped> {
    value: T,
    pub(crate) slot: u32,
    // Copying a handle preserves its origin even when two tapes reuse a slot.
    epoch: u64,
}

const INVALID_SLOT: u32 = u32::MAX;

impl<T: Taped> Adjoint<T> {
    /// A constant: `value` with no slot, so nothing is recorded for it.
    pub fn constant(value: T) -> Self {
        Adjoint {
            value,
            slot: INVALID_SLOT,
            epoch: 0,
        }
    }

    /// A value recorded on `tape` under `slot`.
    #[inline]
    pub(super) fn recorded(value: T, slot: u32, tape: &TapeData<T>) -> Self {
        if slot == INVALID_SLOT {
            return Self::constant(value);
        }
        Adjoint {
            value,
            slot,
            epoch: tape.generation(slot),
        }
    }

    #[inline]
    pub(super) fn is_live(&self, tape: &TapeData<T>) -> bool {
        self.slot < tape.variable_count() && self.epoch == tape.generation(self.slot)
    }

    /// A recorded value is used only with the recording it was
    /// recorded on.
    #[inline]
    #[track_caller]
    fn check_recording(&self, tape: &TapeData<T>) {
        assert!(
            self.slot == INVALID_SLOT || (self.is_live(tape)),
            "Adjoint: slot {} belongs to recording {}, and the tape is on recording {} \
             (a value from an earlier recording was reused)",
            self.slot,
            self.epoch,
            tape.epoch()
        );
    }

    /// The value, without its derivative.
    #[inline]
    pub fn value(&self) -> T {
        self.value
    }

    /// Slot local to the current recording. Never retain raw indices across clears or rewinds.
    #[inline]
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn slot(&self) -> u32 {
        if let Some(ptr) = Tape::<T>::get_active() {
            // SAFETY: the active pointer is live for as long as it is set, and
            // this shared read ends before anything records.
            self.check_recording(unsafe { &*ptr });
        }
        self.slot
    }

    /// Whether this number holds a slot on a tape, rather than being a constant.
    #[inline]
    pub fn is_recorded(&self) -> bool {
        self.slot != INVALID_SLOT
    }

    /// The derivative of the swept output with respect to this number, zero for a constant.
    #[inline]
    pub fn adjoint(&self, tape: &Tape<T>) -> T {
        self.check_recording(tape);
        if self.slot == INVALID_SLOT {
            T::zero()
        } else {
            tape.adjoint(self.slot)
        }
    }

    /// Seeds this number's adjoint on `tape` before a sweep; does nothing for a constant.
    #[inline]
    pub fn set_adjoint(&self, tape: &mut Tape<T>, value: T) {
        self.check_recording(tape);
        if self.slot != INVALID_SLOT {
            tape.set_adjoint(self.slot, value);
        }
    }

    /// A new input on `tape`: `value` registered under a fresh slot.
    #[inline]
    pub fn independent(value: T, tape: &mut Tape<T>) -> Adjoint<T> {
        let slot = tape.register_variable();
        Adjoint::recorded(value, slot, tape)
    }

    /// Gives this number a slot on `tape` if it has none.
    #[inline]
    pub fn ensure_recorded(&mut self, tape: &mut Tape<T>) {
        self.check_recording(tape);
        if !self.is_recorded() {
            let slot = tape.register_variable();
            *self = Adjoint::recorded(self.value, slot, tape);
        }
    }

    /// Registers every number in `vars` on `tape`.
    pub fn ensure_recorded_all(vars: &mut [Adjoint<T>], tape: &mut Tape<T>) {
        for v in vars.iter() {
            v.check_recording(tape);
        }
        for v in vars.iter_mut() {
            v.ensure_recorded(tape);
        }
    }
}

#[inline]
fn record_binary<T: Taped>(
    result_value: T,
    lhs_slot: u32,
    lhs_mul: T,
    rhs_slot: u32,
    rhs_mul: T,
) -> Adjoint<T> {
    if lhs_slot == INVALID_SLOT && rhs_slot == INVALID_SLOT {
        return Adjoint::constant(result_value);
    }
    let tape_ptr = Tape::<T>::get_active();
    if let Some(ptr) = tape_ptr {
        let tape = unsafe { &mut *ptr };
        let slot = tape.push_binary(lhs_mul, lhs_slot, rhs_mul, rhs_slot);
        Adjoint::recorded(result_value, slot, tape)
    } else {
        Adjoint::constant(result_value)
    }
}

#[inline]
fn record_unary<T: Taped>(result_value: T, input_slot: u32, multiplier: T) -> Adjoint<T> {
    if input_slot == INVALID_SLOT {
        return Adjoint::constant(result_value);
    }
    let tape_ptr = Tape::<T>::get_active();
    if let Some(ptr) = tape_ptr {
        let tape = unsafe { &mut *ptr };
        let slot = tape.push_unary(multiplier, input_slot);
        Adjoint::recorded(result_value, slot, tape)
    } else {
        Adjoint::constant(result_value)
    }
}

#[inline]
fn record_unary_unit<T: Taped>(result_value: T, input_slot: u32, neg: bool) -> Adjoint<T> {
    if input_slot == INVALID_SLOT {
        return Adjoint::constant(result_value);
    }
    if let Some(ptr) = Tape::<T>::get_active() {
        let tape = unsafe { &mut *ptr };
        let slot = tape.push_unary_unit(input_slot, neg);
        Adjoint::recorded(result_value, slot, tape)
    } else {
        Adjoint::constant(result_value)
    }
}

#[inline]
fn record_binary_unit<T: Taped>(
    result_value: T,
    lhs_slot: u32,
    lhs_neg: bool,
    rhs_slot: u32,
    rhs_neg: bool,
) -> Adjoint<T> {
    if lhs_slot == INVALID_SLOT && rhs_slot == INVALID_SLOT {
        return Adjoint::constant(result_value);
    }
    if let Some(ptr) = Tape::<T>::get_active() {
        let tape = unsafe { &mut *ptr };
        let slot = tape.push_binary_unit(lhs_slot, lhs_neg, rhs_slot, rhs_neg);
        Adjoint::recorded(result_value, slot, tape)
    } else {
        Adjoint::constant(result_value)
    }
}

pub(crate) fn record_nary_unit_op_bounded<T: Taped>(
    result_value: T,
    n_max: usize,
    operands: impl IntoIterator<Item = (u32, bool)>,
) -> Adjoint<T> {
    if let Some(ptr) = Tape::<T>::get_active() {
        let tape = unsafe { &mut *ptr };
        tape.push_operands_unit_bounded(n_max, operands);
        let slot = tape.end_statement();
        Adjoint::recorded(result_value, slot, tape)
    } else {
        Adjoint::constant(result_value)
    }
}

pub(crate) fn record_nary_op_bounded<T: Taped>(
    result_value: T,
    n_max: usize,
    operands: impl IntoIterator<Item = (T, u32)>,
) -> Adjoint<T> {
    if let Some(ptr) = Tape::<T>::get_active() {
        let tape = unsafe { &mut *ptr };
        tape.push_operands_bounded(n_max, operands);
        let slot = tape.end_statement();
        Adjoint::recorded(result_value, slot, tape)
    } else {
        Adjoint::constant(result_value)
    }
}

impl<T: Taped> From<T> for Adjoint<T> {
    fn from(value: T) -> Self {
        Adjoint::constant(value)
    }
}

impl From<i32> for Adjoint<f64> {
    fn from(value: i32) -> Self {
        Adjoint::constant(value as f64)
    }
}

impl<T: Taped> fmt::Display for Adjoint<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.value)
    }
}

impl<T: Taped> fmt::Debug for Adjoint<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Adjoint({}, slot={})", self.value, self.slot)
    }
}

impl<T: Taped> Default for Adjoint<T> {
    fn default() -> Self {
        Adjoint::constant(T::zero())
    }
}

macro_rules! impl_real_adjoint_unary {
    ($name:ident, $doc:literal, $v:expr, $d1:expr, $d2:expr) => {
        #[inline]
        fn $name(&self) -> Self {
            functions::$name(self)
        }
    };
}

impl crate::qad::real::Real for Adjoint<f64> {
    type Value = f64;

    #[inline]
    fn value(&self) -> f64 {
        self.value
    }

    #[inline]
    fn additive_identity() -> Self {
        Adjoint::constant(0.0)
    }

    #[inline]
    fn multiplicative_identity() -> Self {
        Adjoint::constant(1.0)
    }
    #[inline]
    fn raise_to(&self, exponent: Self) -> Self {
        functions::raise_to(self, &exponent)
    }
    #[inline]
    fn raise_integer(&self, exponent: i32) -> Self {
        functions::raise_integer(self, exponent)
    }

    #[inline]
    fn accumulate(xs: &[Self]) -> Self {
        functions::accumulate(xs)
    }
    #[inline]
    fn inner_product(xs: &[Self], ys: &[Self]) -> Self {
        functions::inner_product(xs, ys)
    }
    #[inline]
    fn weighted_accumulate(ws: &[Self::Value], xs: &[Self]) -> Self {
        functions::weighted_accumulate(ws, xs)
    }
    #[inline]
    fn weighted_inner_product(ws: &[Self::Value], xs: &[Self], ys: &[Self]) -> Self {
        functions::weighted_inner_product(ws, xs, ys)
    }
    #[inline]
    fn affine(&self, scale: Self::Value, shift: Self::Value) -> Self {
        functions::affine(self, scale, shift)
    }
    #[inline]
    fn exponential_interpolate(y0: Self, y1: Self, w: Self::Value) -> Self {
        functions::exponential_interpolate(&y0, &y1, w)
    }
    #[inline]
    fn max(&self, other: &Self) -> Self {
        functions::max(self, other)
    }
    #[inline]
    fn min(&self, other: &Self) -> Self {
        functions::min(self, other)
    }

    crate::qad::elementaries::for_each_unary_elementary!(impl_real_adjoint_unary);
}

/// Accumulate a single-use product, retaining its separately rounded primal.
/// The sweep visits the old total first, then the two factors in multiplication
/// order. Even when slots coincide this preserves the original additions.
#[inline]
pub(crate) fn accumulate_product(
    total: &mut Adjoint<f64>,
    left: Adjoint<f64>,
    right: Adjoint<f64>,
) -> f64 {
    let product = left.value() * right.value();
    let sum = total.value() + product;
    if total.is_recorded() && left.is_recorded() && right.is_recorded() && sum.is_finite() {
        // Validate all three slots before the recorder can mutate the tape.
        let operands = [
            (1., total.slot()),
            (right.value(), left.slot()),
            (left.value(), right.slot()),
        ];
        *total = record_nary_op_bounded(sum, 3, operands);
    } else {
        *total += left * right;
    }
    product
}
