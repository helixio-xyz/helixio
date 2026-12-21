use crate::qad::*;
use std::panic::{AssertUnwindSafe, catch_unwind};
#[test]
fn replace_suffix() {
    let mut t = Tape::empty();
    let _r = t.record();
    let empty = t.position();
    let x = Adjoint::independent(2., &mut t);
    let p = t.position();
    let old = x * x;
    let discarded = t.position();
    old.set_adjoint(&mut t, 1.);
    t.sweep();
    t.rewind_to(p).unwrap();
    assert_eq!(x.adjoint(&t), 0.);
    let u = x * x;
    assert!(catch_unwind(|| old.adjoint(&t)).is_err());
    assert!(catch_unwind(|| Adjoint::accumulate(&[x, old])).is_err());
    assert_eq!(
        t.sweep_to(p, &[(old, 1.)]),
        Err(PositionError::InvalidSuffixSeed)
    );
    let y = u * x;
    y.set_adjoint(&mut t, 1.);
    let end = t.position();
    for bad in [discarded, Tape::empty().position()] {
        assert!(t.rewind_to(bad).is_err());
        assert!(t.sweep_to(bad, &[]).is_err());
        assert_eq!(t.position(), end);
        assert_eq!(y.adjoint(&t), 1.);
    }
    t.sweep();
    assert_eq!(x.adjoint(&t), 12.);
    t.rewind_to(p).unwrap();
    t.rewind_to(empty).unwrap();
    let _replacement = Adjoint::independent(7., &mut t);
    assert!(catch_unwind(|| x.adjoint(&t)).is_err());
    t.clear();
    assert!(t.rewind_to(empty).is_err());
    assert!(t.sweep_to(empty, &[]).is_err());
}
#[test]
fn bypass() {
    let mut t = Tape::empty();
    let _r = t.record();
    let x = Adjoint::independent(2., &mut t);
    let u = x * x;
    let p = t.position();
    let y = u * x + x;
    y.set_adjoint(&mut t, 1.);
    t.sweep();
    let full = x.adjoint(&t);
    assert_eq!(full, 13.);
    for _ in 0..2 {
        assert_eq!(t.sweep_to(p, &[(y, 0.5), (y, 0.5)]).unwrap(), [5., 2.]);
    }
    assert_eq!(x.adjoint(&t), full);
    let bars = t.sweep_to(p, &[(y, 1.)]).unwrap();
    t.rewind_to(p).unwrap();
    for (i, b) in bars.into_iter().enumerate() {
        t.set_adjoint(i as u32, b)
    }
    t.sweep();
    assert_eq!(x.adjoint(&t), full);
}

const B: ReplayBudget = ReplayBudget {
    segment_len: 2,
    tape_bytes: 4096,
    checkpoint_bytes: 4096,
};
struct Linear;
impl Recurrence for Linear {
    fn step<R: Real<Value = f64> + Copy>(
        &self,
        _: usize,
        s: &[R],
        p: &[R],
        emit: &mut dyn FnMut(R),
    ) -> Result<(), &'static str> {
        emit(s[0] * 2. + p[0]);
        Ok(())
    }
    fn terminal<R: Real<Value = f64> + Copy>(&self, s: &[R], _: &[R]) -> Result<R, &'static str> {
        Ok(s[0])
    }
}
fn run(b: ReplayBudget) -> Result<ReplayResult, ReplayError> {
    checkpointed_gradient(&Linear, 5, &[1.], &[3.], b)
}
#[test]
fn limits() {
    use ReplayError::*;
    let r = run(B).unwrap();
    assert_eq!(
        (
            r.value,
            r.initial_gradient[0],
            r.parameter_gradient[0],
            r.replayed_steps
        ),
        (125., 32., 31., 5)
    );
    let min = ReplayBudget {
        segment_len: 2,
        tape_bytes: 4 + 6 * (12 + 2 * 16),
        checkpoint_bytes: 8 * 8 + 3 * size_of::<Adjoint<f64>>(),
    };
    let exact = run(min).unwrap();
    assert_eq!(exact.peak_tape_bytes, min.tape_bytes);
    assert_eq!(exact.peak_checkpoint_bytes, min.checkpoint_bytes);
    assert!(
        matches!(run(ReplayBudget{tape_bytes:min.tape_bytes-1,..min}),Err(TapeBudget{required,..}) if required==min.tape_bytes)
    );
    assert!(
        matches!(run(ReplayBudget{checkpoint_bytes:min.checkpoint_bytes-1,..min}),Err(CheckpointBudget{required,..}) if required==min.checkpoint_bytes)
    );
    assert_eq!(
        run(ReplayBudget {
            segment_len: 0,
            ..B
        }),
        Err(ZeroSegment)
    );
    assert_eq!(
        checkpointed_gradient(
            &Linear,
            usize::MAX,
            &[1.],
            &[3.],
            ReplayBudget {
                segment_len: 1,
                ..B
            }
        ),
        Err(SizeOverflow)
    );
    let r = checkpointed_gradient(&Linear, 0, &[1.], &[3.], B).unwrap();
    assert_eq!(
        (
            r.value,
            r.initial_gradient[0],
            r.parameter_gradient[0],
            r.replayed_steps
        ),
        (1., 1., 0., 0)
    );
    let mut t = Tape::fixed(4 + 2 * 44).unwrap();
    let _r = t.record();
    let x = Adjoint::independent(1., &mut t);
    let _ = Adjoint::accumulate(&[x; 10]);
    assert!(t.shortfall().is_some());
    assert_eq!(t.memory_bytes(), 92);
    assert_eq!(t.statement_count(), 1);
}
struct Pair;
impl Recurrence for Pair {
    fn step<R: Real<Value = f64> + Copy>(
        &self,
        i: usize,
        s: &[R],
        p: &[R],
        emit: &mut dyn FnMut(R),
    ) -> Result<(), &'static str> {
        let y = (s[0] + s[1]) * 0.49 + p[0] / ((i + 1) as f64);
        emit(y);
        emit(y);
        Ok(())
    }
    fn terminal<R: Real<Value = f64> + Copy>(&self, s: &[R], p: &[R]) -> Result<R, &'static str> {
        Ok(s[0] + s[1] * 2. + p[0])
    }
}
fn direct<R: Real<Value = f64> + Copy>(x: &[R], steps: usize) -> R {
    let mut s = [x[0], x[1]];
    for i in 0..steps {
        let mut next = [x[0]; 2];
        let mut dest = next.iter_mut();
        Pair.step(i, &s, &x[2..], &mut |v| *dest.next().unwrap() = v)
            .unwrap();
        s = next;
    }
    Pair.terminal(&s, &x[2..]).unwrap()
}
#[test]
fn repeated_outputs() {
    let x = [1., 2., 3.];
    for segment_len in [1, 2, 9] {
        let (v, g) = gradient_reverse(&x, |a| direct(a, 5));
        let r = checkpointed_gradient(
            &Pair,
            5,
            &x[..2],
            &x[2..],
            ReplayBudget { segment_len, ..B },
        )
        .unwrap();
        assert_eq!(r.value, v);
        for (i, &d) in r
            .initial_gradient
            .iter()
            .chain(&r.parameter_gradient)
            .enumerate()
        {
            super::close("reverse", d, g[i], 1e-13);
            let mut z = x;
            z[i] += 1e-5;
            let hi = direct(&z, 5);
            z[i] -= 2e-5;
            super::close("central", d, (hi - direct(&z, 5)) / 2e-5, 1e-8);
        }
    }
}
struct Broken(u8);
impl Recurrence for Broken {
    fn step<R: Real<Value = f64> + Copy>(
        &self,
        _: usize,
        s: &[R],
        _: &[R],
        emit: &mut dyn FnMut(R),
    ) -> Result<(), &'static str> {
        if std::any::TypeId::of::<R>() == std::any::TypeId::of::<f64>() {
            emit(s[0]);
            return Ok(());
        }
        match self.0 {
            0 => emit(s[0] + 1.),
            1 => (),
            2 => return Err("callback"),
            _ => panic!("unwind"),
        }
        Ok(())
    }
    fn terminal<R: Real<Value = f64> + Copy>(&self, s: &[R], _: &[R]) -> Result<R, &'static str> {
        Ok(s[0])
    }
}
#[test]
fn failures() {
    let bad = |k| checkpointed_gradient(&Broken(k), 3, &[1.], &[], B);
    assert_eq!(bad(0), Err(ReplayError::Drift { segment: 1 }));
    assert!(matches!(bad(1), Err(ReplayError::Width { segment: 1, .. })));
    assert!(matches!(bad(2), Err(ReplayError::Callback { step: 2, .. })));
    assert!(catch_unwind(AssertUnwindSafe(|| bad(3))).is_err());
    run(B).unwrap();
}
#[test]
fn storage() {
    let mut previous = 0;
    for steps in [128, 1024, 4096] {
        let x = [1., 2., 3.];
        let mut t = Tape::empty();
        let recording = t.record();
        let inputs = x.map(|a| Adjoint::independent(a, &mut t));
        let y = direct(&inputs, steps);
        y.set_adjoint(&mut t, 1.);
        t.sweep();
        drop(recording);
        let r = checkpointed_gradient(
            &Pair,
            steps,
            &x[..2],
            &x[2..],
            ReplayBudget {
                segment_len: 16,
                checkpoint_bytes: 8192,
                ..B
            },
        )
        .unwrap();
        assert_eq!(r.replayed_steps, steps);
        assert!(
            r.peak_tape_bytes <= B.tape_bytes
                && r.peak_checkpoint_bytes > previous
                && r.peak_checkpoint_bytes <= 8192
        );
        previous = r.peak_checkpoint_bytes;
        assert_eq!(r.value, y.value());
        super::close(
            "parameter",
            r.parameter_gradient[0],
            inputs[2].adjoint(&t),
            1e-12,
        );
    }
}

#[test]
fn affine_fits_one_input_and_one_statement() {
    struct Step;
    impl Recurrence for Step {
        fn step<R: Real<Value = f64> + Copy>(
            &self,
            _: usize,
            state: &[R],
            _: &[R],
            emit: &mut dyn FnMut(R),
        ) -> Result<(), &'static str> {
            emit(state[0].affine(3., 4.));
            Ok(())
        }
        fn terminal<R: Real<Value = f64> + Copy>(
            &self,
            state: &[R],
            _: &[R],
        ) -> Result<R, &'static str> {
            Ok(state[0])
        }
    }
    let minimum = Tape::<f64>::with_capacity(2, 4).memory_bytes();
    let evaluate =
        |tape_bytes| checkpointed_gradient(&Step, 1, &[2.], &[], ReplayBudget { tape_bytes, ..B });
    assert_eq!(
        evaluate(minimum - 1),
        Err(ReplayError::TapeBudget {
            required: minimum,
            allowed: minimum - 1
        })
    );
    let result = evaluate(minimum).unwrap();
    assert_eq!(result.peak_tape_bytes, minimum);
    assert_eq!(
        (
            result.value,
            result.initial_gradient[0],
            result.replayed_steps
        ),
        (10., 3., 1)
    );
}
