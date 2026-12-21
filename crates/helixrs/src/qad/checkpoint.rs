//! First-order reverse differentiation of deterministic fixed-width recurrences.
//! The tape limit covers reserved statement, operand and adjoint buffers, with
//! two operand slots per statement. Checkpoint bytes cover saved boundaries,
//! both passive and active working states and active parameters. The returned
//! gradient vectors double as cotangents and are also charged. Segment indices
//! are computed on the stack. Caller inputs, callback allocations, fixed object
//! headers and allocator overhead are excluded. Neither limit bounds process RSS.
//!
//! ```
//! use helixrs::qad::{Real,Recurrence,ReplayBudget,checkpointed_gradient};
//! struct Model;
//! impl Recurrence for Model {
//!     fn step<R:Real<Value=f64>+Copy>(&self, _:usize, s:&[R], p:&[R], emit:&mut dyn FnMut(R))->Result<(),&'static str> {
//!         emit(s[0]*2.0+p[0]);
//!         Ok(())
//!     }
//!     fn terminal<R:Real<Value=f64>+Copy>(&self,s:&[R],_:&[R])->Result<R,&'static str>{Ok(s[0])}
//! }
//! let budget=ReplayBudget{segment_len:2,tape_bytes:1024,checkpoint_bytes:512};
//! let r=checkpointed_gradient(&Model,5,&[1.],&[3.],budget).unwrap();
//! assert_eq!((r.value,r.initial_gradient[0],r.parameter_gradient[0]),(125.,32.,31.));
//! ```
use super::{Adjoint, Real, Tape};

/// Use identical arithmetic and immutable external data on both passes.
/// Emit exactly one value per state component in order. Boundary checks
/// detect bitwise drift, but cannot verify purity or equal derivatives.
pub trait Recurrence {
    /// Emit the next state for zero-based transition index.
    fn step<R: Real<Value = f64> + Copy>(
        &self,
        index: usize,
        state: &[R],
        parameters: &[R],
        emit: &mut dyn FnMut(R),
    ) -> Result<(), &'static str>;
    /// Evaluate the scalar objective on the final state.
    fn terminal<R: Real<Value = f64> + Copy>(
        &self,
        state: &[R],
        parameters: &[R],
    ) -> Result<R, &'static str>;
}
/// Storage limits for one first-order replay.
#[derive(Clone, Copy, Debug)]
pub struct ReplayBudget {
    /// Maximum transitions per recording, at least one.
    pub segment_len: usize,
    /// Maximum reserved tape buffer bytes.
    pub tape_bytes: usize,
    /// Maximum saved state and working buffer bytes.
    pub checkpoint_bytes: usize,
}
/// Objective, gradients and measured replay workload.
#[derive(Debug, PartialEq)]
pub struct ReplayResult {
    /// Terminal objective value.
    pub value: f64,
    /// Gradient in initial state order.
    pub initial_gradient: Vec<f64>,
    /// Gradient in shared parameter order.
    pub parameter_gradient: Vec<f64>,
    /// Reserved tape buffer bytes including the sentinel.
    pub peak_tape_bytes: usize,
    /// Total reserved checkpoint and work buffer bytes.
    pub peak_checkpoint_bytes: usize,
    /// Transitions evaluated again during the reverse pass.
    pub replayed_steps: usize,
}
/// Failure before a complete gradient was available.
#[derive(Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// Another tape owns the calling thread.
    ActiveTape,
    /// The segment length must be positive.
    ZeroSegment,
    /// The checkpoint plan exceeds addressable storage.
    SizeOverflow,
    /// The allocator rejected a reservation.
    Allocation,
    /// The tape could not accommodate the next operation.
    TapeBudget {
        /// Bytes needed for this reservation.
        required: usize,
        /// Caller limit in bytes.
        allowed: usize,
    },
    /// The planned state storage exceeds its limit.
    CheckpointBudget {
        /// Bytes needed for this reservation.
        required: usize,
        /// Caller limit in bytes.
        allowed: usize,
    },
    /// The transition or terminal objective failed.
    Callback {
        /// Transition index or step count for the terminal objective.
        step: usize,
        /// Callback diagnostic.
        message: &'static str,
    },
    /// The transition changed state dimension.
    Width {
        /// Zero-based segment index.
        segment: usize,
        /// Transition index or step count for the terminal objective.
        step: usize,
        /// Initial state width.
        expected: usize,
        /// Number of values emitted.
        actual: usize,
    },
    /// The replayed endpoint differs from its passive snapshot.
    Drift {
        /// Zero-based segment index.
        segment: usize,
    },
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "QAD checkpoint replay failed: {self:?}")
    }
}

impl std::error::Error for ReplayError {}

use ReplayError::*;

fn buffer<T: Copy>(n: usize, value: T) -> Result<Vec<T>, ReplayError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Allocation)?;
    v.resize(n, value);
    Ok(v)
}

fn advance<'a, R: Real<Value = f64> + Copy>(
    model: &impl Recurrence,
    segment: usize,
    steps: std::ops::Range<usize>,
    mut state: &'a mut [R],
    mut next: &'a mut [R],
    params: &[R],
) -> Result<&'a [R], ReplayError> {
    for step in steps {
        let mut actual = 0usize;
        model
            .step(step, state, params, &mut |v| {
                if let Some(dest) = next.get_mut(actual) {
                    *dest = v
                }
                actual = actual.saturating_add(1);
            })
            .map_err(|message| Callback { step, message })?;
        if actual != state.len() {
            return Err(Width {
                segment,
                step,
                expected: state.len(),
                actual,
            });
        }
        std::mem::swap(&mut state, &mut next);
    }
    Ok(state)
}

/// Save passive boundaries, differentiate the terminal objective once, then
/// replay each segment exactly once from its saved initial state.
/// A callback error at index `steps` identifies the terminal objective.
pub fn checkpointed_gradient(
    model: &impl Recurrence,
    steps: usize,
    initial: &[f64],
    parameters: &[f64],
    budget: ReplayBudget,
) -> Result<ReplayResult, ReplayError> {
    if Tape::<f64>::get_active().is_some() {
        return Err(ActiveTape);
    }
    let ReplayBudget {
        segment_len,
        tape_bytes,
        checkpoint_bytes,
    } = budget;
    if segment_len == 0 {
        return Err(ZeroSegment);
    }
    let n = initial.len();
    let m = parameters.len();
    let segments = steps.div_ceil(segment_len);
    let saved_len = segments
        .checked_add(1)
        .and_then(|k| k.checked_mul(n))
        .ok_or(SizeOverflow)?;
    let work = n.checked_mul(2).ok_or(SizeOverflow)?;
    let active_len = work.checked_add(m).ok_or(SizeOverflow)?;
    let passive_len = saved_len.checked_add(work).ok_or(SizeOverflow)?;
    let required = passive_len
        .checked_add(n)
        .and_then(|k| k.checked_add(m))
        .and_then(|k| k.checked_mul(size_of::<f64>()))
        .and_then(|bytes| bytes.checked_add(active_len.checked_mul(size_of::<Adjoint<f64>>())?))
        .ok_or(SizeOverflow)?;
    if required > checkpoint_bytes {
        return Err(CheckpointBudget {
            required,
            allowed: checkpoint_bytes,
        });
    }
    let limit = |required| TapeBudget {
        required,
        allowed: tape_bytes,
    };
    let mut tape = Tape::fixed(tape_bytes).map_err(|k| {
        if k == usize::MAX {
            Allocation
        } else {
            limit(k)
        }
    })?;
    let mut passive = buffer(passive_len, 0.)?;
    let mut active = buffer(active_len, Adjoint::constant(0.))?;
    let mut initial_gradient = buffer(n, 0.)?;
    let mut parameter_gradient = buffer(m, 0.)?;
    let (saved, scratch) = passive.split_at_mut(saved_len);
    saved[..n].copy_from_slice(initial);
    let (left, right) = scratch.split_at_mut(n);
    let range = |k: usize| {
        let start = k * segment_len;
        start..steps.min(start.saturating_add(segment_len))
    };
    for k in 0..segments {
        left.copy_from_slice(&saved[k * n..(k + 1) * n]);
        let end = advance(model, k, range(k), left, right, parameters)?;
        saved[(k + 1) * n..(k + 2) * n].copy_from_slice(end);
    }

    let (states, params) = active.split_at_mut(work);
    let (state, next) = states.split_at_mut(n);
    let mut value = 0.;
    let mut replayed_steps = 0;
    // The terminal pass uses the final boundary as its independent inputs.
    for k in (0..=segments).rev() {
        let _recording = tape.record();
        for (v, &x) in state
            .iter_mut()
            .zip(&saved[k * n..])
            .chain(params.iter_mut().zip(parameters))
        {
            *v = Adjoint::independent(x, &mut tape);
        }
        if let Some(bytes) = tape.shortfall() {
            return Err(limit(bytes));
        }
        if k == segments {
            let y = model.terminal(state, params).map_err(|message| Callback {
                step: steps,
                message,
            })?;
            if let Some(bytes) = tape.shortfall() {
                return Err(limit(bytes));
            }
            value = y.value();
            y.set_adjoint(&mut tape, 1.);
        } else {
            let end = advance(model, k, range(k), state, next, params)?;
            if let Some(bytes) = tape.shortfall() {
                return Err(limit(bytes));
            }
            replayed_steps += range(k).len();
            if end
                .iter()
                .zip(&saved[(k + 1) * n..])
                .any(|(v, x)| v.value().to_bits() != x.to_bits())
            {
                return Err(Drift { segment: k });
            }
            for (v, &weight) in end.iter().zip(&initial_gradient) {
                let seed = v.adjoint(&tape) + weight;
                v.set_adjoint(&mut tape, seed);
            }
        }
        tape.sweep();
        // Fresh registration puts independent state slots first on every pass.
        for (i, g) in initial_gradient.iter_mut().enumerate() {
            *g = tape.adjoint(i as u32)
        }
        for (g, p) in parameter_gradient.iter_mut().zip(params.iter()) {
            *g += p.adjoint(&tape)
        }
    }
    Ok(ReplayResult {
        value,
        initial_gradient,
        parameter_gradient,
        peak_tape_bytes: tape.memory_bytes(),
        peak_checkpoint_bytes: required,
        replayed_steps,
    })
}
