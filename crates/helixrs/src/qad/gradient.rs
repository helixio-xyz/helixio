//! Whole derivatives of a closure, one call per mode.

use crate::qad::tape::adjoint::Adjoint;
use crate::qad::tape::{Tape, Taped};

/// The value of `func` at `inputs` and its gradient with respect to every input, by one reverse sweep on a fresh tape.
pub fn gradient_reverse<T, F>(inputs: &[T], func: F) -> (T, Vec<T>)
where
    T: Taped,
    F: FnOnce(&[Adjoint<T>]) -> Adjoint<T>,
{
    let mut tape = Tape::<T>::empty();
    gradient_reverse_on(&mut tape, inputs, func)
}

fn gradient_reverse_on<T, F>(tape: &mut Tape<T>, inputs: &[T], func: F) -> (T, Vec<T>)
where
    T: Taped,
    F: FnOnce(&[Adjoint<T>]) -> Adjoint<T>,
{
    let _rec = tape.record();

    let mut ad_inputs: Vec<Adjoint<T>> = inputs.iter().map(|&v| Adjoint::constant(v)).collect();
    Adjoint::ensure_recorded_all(&mut ad_inputs, tape);

    let mut output = func(&ad_inputs);
    Adjoint::ensure_recorded_all(std::slice::from_mut(&mut output), tape);
    output.set_adjoint(tape, T::one());
    tape.sweep();

    let gradient = ad_inputs.iter().map(|x| x.adjoint(tape)).collect();
    (output.value(), gradient)
}
