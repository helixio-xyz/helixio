//! The reverse sweep and the tape's lifecycle.

use super::close;
use crate::qad::{Adjoint, Real, Tape, gradient_reverse};

/// A composite with a shared sub-expression: `f = x·y + sin(x)/y`.
#[test]
fn a_reverse_sweep_returns_the_whole_gradient() {
    let (x, y) = (0.7_f64, 1.3_f64);
    let (value, gradient) = gradient_reverse(&[x, y], |v: &[Adjoint<f64>]| {
        v[0] * v[1] + Real::sin(&v[0]) / v[1]
    });
    assert_eq!(value.to_bits(), (x * y + x.sin() / y).to_bits());
    close("df/dx", gradient[0], y + x.cos() / y, 1e-15);
    close("df/dy", gradient[1], x - x.sin() / (y * y), 1e-15);
}

/// Two outputs read back in one vector sweep, one direction each.
#[test]
fn a_vector_sweep_reads_several_outputs_off_one_recording() {
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let x = Adjoint::independent(0.7, &mut tape);
    let y = Adjoint::independent(1.3, &mut tape);
    let product = x * y;
    let sum = x + y;
    let slot = |v: &Adjoint<f64>| usize::try_from(v.slot()).expect("a slot");
    let variables = usize::try_from(tape.variable_count()).expect("fits");
    let mut adjoints = vec![0.0; variables * 2];
    adjoints[slot(&product) * 2] = 1.0;
    adjoints[slot(&sum) * 2 + 1] = 1.0;
    tape.sweep_directions(2, &mut adjoints);
    assert_eq!(adjoints[slot(&x) * 2], 1.3, "d(xy)/dx");
    assert_eq!(adjoints[slot(&y) * 2], 0.7, "d(xy)/dy");
    assert_eq!(adjoints[slot(&x) * 2 + 1], 1.0, "d(x+y)/dx");
    assert_eq!(adjoints[slot(&y) * 2 + 1], 1.0, "d(x+y)/dy");
}

#[test]
fn nothing_records_once_the_recording_is_closed() {
    let mut tape = Tape::<f64>::empty();
    let rec = tape.record();
    let x = Adjoint::independent(2.0, &mut tape);
    assert!((x * x).is_recorded());
    let before = tape.variable_count();
    drop(rec);
    let after_close = x * x;
    assert_eq!(after_close.value(), 4.0);
    assert!(!after_close.is_recorded(), "recorded with no tape active");
    assert_eq!(tape.variable_count(), before);
}

#[test]
fn a_constant_never_reaches_the_tape() {
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let before = tape.variable_count();
    let constant = Adjoint::<f64>::constant(3.0) * Adjoint::constant(4.0) + 1.0;
    assert_eq!(constant.value(), 13.0);
    assert!(!constant.is_recorded());
    assert_eq!(tape.variable_count(), before);
    assert_eq!(constant.adjoint(&tape), 0.0);
}

#[test]
#[should_panic(expected = "already active")]
fn a_second_tape_cannot_be_activated_beside_the_first() {
    let mut first = Tape::<f64>::empty();
    let mut second = Tape::<f64>::empty();
    let _one = first.record();
    let _two = second.record();
}

/// A guard that is leaked does not leave the thread pointing at a freed tape.
#[test]
fn dropping_an_active_tape_frees_the_thread_for_the_next() {
    let mut first = Tape::<f64>::empty();
    std::mem::forget(first.record());
    drop(first);
    let mut second = Tape::<f64>::empty();
    let _rec = second.record();
    let x = Adjoint::independent(2.0, &mut second);
    assert!((x * x).is_recorded());
}

#[test]
fn a_new_recording_starts_from_an_empty_tape() {
    let mut tape = Tape::<f64>::empty();
    {
        let _rec = tape.record();
        let x = Adjoint::independent(2.0, &mut tape);
        let _ = x * x * x;
    }
    assert!(tape.variable_count() > 1);
    let _rec = tape.record();
    assert_eq!(tape.variable_count(), 0);
    let y = Adjoint::independent(3.0, &mut tape);
    let mut out = y * y;
    Adjoint::ensure_recorded_all(std::slice::from_mut(&mut out), &mut tape);
    out.set_adjoint(&mut tape, 1.0);
    tape.sweep();
    assert_eq!(y.adjoint(&tape), 6.0);
}

/// Debug builds only: release carries no recording number to check.
#[test]
#[should_panic(expected = "belongs to recording")]
fn a_value_from_an_earlier_recording_is_refused() {
    let mut tape = Tape::<f64>::empty();
    let stale = {
        let _rec = tape.record();
        Adjoint::independent(2.0, &mut tape)
    };
    let _rec = tape.record();
    // In range on the new recording, so the sweep's own check would not see it.
    let _fresh = Adjoint::independent(5.0, &mut tape);
    let _ = stale * stale;
}

#[test]
#[should_panic(expected = "belongs to recording")]
fn an_adjoint_is_not_read_off_a_later_recording() {
    let mut tape = Tape::<f64>::empty();
    let stale = {
        let _rec = tape.record();
        Adjoint::independent(2.0, &mut tape)
    };
    let _rec = tape.record();
    let _ = stale.adjoint(&tape);
}

#[test]
#[should_panic(expected = "more than n_max operands")]
fn an_operand_list_longer_than_its_bound_is_refused_in_every_profile() {
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let x = Adjoint::independent(2.0, &mut tape);
    let slot = x.slot();
    tape.push_operands_bounded(1, [(1.0, slot), (1.0, slot)]);
}

/// `exponential_interpolate` records two statements where the chain it replaces records
/// four, and changes nothing a sweep reads: the value and every adjoint are
/// the chain's bit for bit, through the scalar sweep and the vector sweep,
/// with either ordinate a constant, and with the ordinates also reached by
/// other statements so the order of accumulation is exercised.
#[test]
fn exponential_interpolate_is_the_chain_bit_for_bit_in_fewer_statements() {
    type Build = fn(Adjoint<f64>, Adjoint<f64>, f64) -> Adjoint<f64>;
    let chained: Build = |y0, y1, w| (y0 + (y1 - y0) * w).exponential();
    let fused: Build = |y0, y1, w| Real::exponential_interpolate(y0, y1, w);

    // (value, adjoints of y0 and y1 under the scalar sweep, the same under a
    // two-direction vector sweep, statements recorded by the read itself).
    let run = |build: Build, v0: f64, v1: f64, w: f64, live: (bool, bool)| {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let input = |v: f64, on: bool, tape: &mut Tape<f64>| {
            if on {
                Adjoint::independent(v, tape)
            } else {
                Adjoint::constant(v)
            }
        };
        let y0 = input(v0, live.0, &mut tape);
        let y1 = input(v1, live.1, &mut tape);
        let before = tape.variable_count();
        let read = build(y0, y1, w);
        let statements = tape.variable_count() - before;
        // A seed that is not 1, and the ordinates reached a second way.
        let mut out = read * 0.37 + y0 * 1.9 - y1 * 0.6;
        Adjoint::ensure_recorded_all(std::slice::from_mut(&mut out), &mut tape);
        let slot = |v: &Adjoint<f64>| usize::try_from(v.slot()).expect("a slot");
        let variables = usize::try_from(tape.variable_count()).expect("fits");
        let mut directions = vec![0.0; variables * 2];
        directions[slot(&out) * 2] = 1.3;
        directions[slot(&out) * 2 + 1] = -0.71;
        tape.sweep_directions(2, &mut directions);
        let direction = |v: &Adjoint<f64>, d: usize| {
            if v.is_recorded() {
                directions[slot(v) * 2 + d].to_bits()
            } else {
                0
            }
        };
        let vector = [
            direction(&y0, 0),
            direction(&y0, 1),
            direction(&y1, 0),
            direction(&y1, 1),
        ];
        out.set_adjoint(&mut tape, 1.3);
        tape.sweep();
        let scalar = |v: &Adjoint<f64>| {
            if v.is_recorded() {
                v.adjoint(&tape).to_bits()
            } else {
                0
            }
        };
        (
            read.value().to_bits(),
            [scalar(&y0), scalar(&y1)],
            vector,
            statements,
        )
    };

    let cases = [
        (-0.0123, -0.0871, 0.25),
        (-0.4417, -0.9032, 0.6180339887),
        (-1.1e-3, -2.7e-1, 0.999_999_7),
        (-0.7, -0.7, 1.0 / 3.0),
        (0.0, -0.05, 0.123_456_789),
    ];
    for (v0, v1, w) in cases {
        for live in [(true, true), (false, true), (true, false)] {
            let a = run(chained, v0, v1, w, live);
            let b = run(fused, v0, v1, w, live);
            assert_eq!(a.0, b.0, "value at {v0} {v1} {w} {live:?}");
            assert_eq!(a.1, b.1, "scalar-sweep adjoints at {v0} {v1} {w} {live:?}");
            assert_eq!(a.2, b.2, "vector-sweep adjoints at {v0} {v1} {w} {live:?}");
            if live == (true, true) {
                assert_eq!((a.3, b.3), (4, 2), "statements per read");
            }
        }
    }
}

/// `affine` records one statement where `x * scale + shift` records two, and
/// the value and the adjoint are the chain's bit for bit, through both sweeps
/// and with the input reached a second way.
#[test]
fn affine_is_the_chain_bit_for_bit_in_one_statement() {
    type Build = fn(Adjoint<f64>, f64, f64) -> Adjoint<f64>;
    let chained: Build = |x, a, b| x * a + b;
    let fused: Build = |x, a, b| x.affine(a, b);
    let run = |build: Build, v: f64, a: f64, b: f64| {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let x = Adjoint::independent(v, &mut tape);
        let before = tape.variable_count();
        let start = tape.statement_count();
        let y = build(x, a, b);
        assert_eq!(
            tape.statement_count() - start,
            (tape.variable_count() - before) as usize
        );
        let statements = tape.variable_count() - before;
        let mut out = y * 1.7 + x * 0.3;
        Adjoint::ensure_recorded_all(std::slice::from_mut(&mut out), &mut tape);
        let slot = |v: &Adjoint<f64>| usize::try_from(v.slot()).expect("a slot");
        let variables = usize::try_from(tape.variable_count()).expect("fits");
        let mut directions = vec![0.0; variables * 2];
        directions[slot(&out) * 2] = 1.3;
        directions[slot(&out) * 2 + 1] = -0.71;
        tape.sweep_directions(2, &mut directions);
        let vector = [
            directions[slot(&x) * 2].to_bits(),
            directions[slot(&x) * 2 + 1].to_bits(),
        ];
        out.set_adjoint(&mut tape, 1.3);
        tape.sweep();
        (
            y.value().to_bits(),
            x.adjoint(&tape).to_bits(),
            vector,
            statements,
        )
    };
    for (v, a, b) in [
        (0.0431, 1.0 / 360.0, 1.0),
        (0.0517, 3.0 / 360.0, 1.0),
        (-0.0012, 0.123_456_789, 0.5),
        (0., 0.25, 1.),
        (-0., 3., -0.),
        (-2., 0., -0.),
        (1. + 2f64.powi(-27), 1. - 2f64.powi(-27), -1.),
    ] {
        let (c, f) = (run(chained, v, a, b), run(fused, v, a, b));
        assert_eq!((c.0, c.1, c.2), (f.0, f.1, f.2), "at {v} {a} {b}");
        assert_eq!((c.3, f.3), (2, 1), "statements");
    }
}

/// A recording of segments, each ending at its output — as a calibration
/// records its calibration instruments — read back from each output with the segments jumped
/// where no adjoint reached them, and without: the same adjoints, bit for
/// bit. Among them a segment that reads only the inputs, one that reads an
/// earlier segment's statements (as a value cached on first use would), and
/// one that reads an earlier segment's output.
#[test]
fn a_segmented_sweep_is_the_plain_sweep_bit_for_bit() {
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let x = Adjoint::independent(0.7, &mut tape);
    let y = Adjoint::independent(1.3, &mut tape);
    let shared = Real::sin(&x) * y;
    let mut outputs = Vec::new();
    // Inputs only.
    let cached = Real::exponential(&(x * 0.3));
    outputs.push(cached * y + shared);
    // Inputs only.
    outputs.push(Real::ln(&y) * x - shared * 0.5);
    // An earlier segment's inner statement.
    outputs.push(cached * cached + y);
    // Inputs only, again.
    outputs.push(x * y * 2.0);
    // An earlier segment's output.
    let earlier = outputs[1];
    outputs.push(earlier * x + 1.0);
    let slot = |v: &Adjoint<f64>| usize::try_from(v.slot()).expect("a slot");
    let tops: Vec<usize> = outputs.iter().map(slot).collect();
    assert!(tops.windows(2).all(|w| w[0] < w[1]), "recorded in order");
    let variables = usize::try_from(tape.variable_count()).expect("fits");
    for (i, out) in outputs.iter().enumerate() {
        let top = slot(out);
        let mut plain = vec![0.0; variables];
        plain[top] = 0.83;
        tape.sweep_from(top, &mut plain);
        let mut segmented = vec![0.0; variables];
        segmented[top] = 0.83;
        let untouched = tape.sweep_from_segments(top, &mut segmented, &tops[..i]);
        let bits = |d: &[f64]| d[..=top].iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&segmented), bits(&plain), "output {i}");
        // What it reports untouched is: zero after the sweep, so a caller
        // zeroing only the rest leaves the whole buffer zero.
        assert!(untouched.end <= top + 1, "output {i}: {untouched:?}");
        assert!(
            segmented[untouched.clone()].iter().all(|v| *v == 0.0),
            "output {i}: {untouched:?} was written"
        );
        assert_ne!(plain[slot(&x)], 0.0, "output {i} reaches an input");
    }
}

/// The same recording read back walking only the segments an adjoint was
/// written into: the plain sweep's adjoints, bit for bit, and everything
/// written lies in the seed's segment, a reached one, or at or below the
/// floor — so a caller zeroing those leaves the whole buffer zero.
#[test]
fn a_reached_sweep_is_the_plain_sweep_bit_for_bit() {
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let x = Adjoint::independent(0.7, &mut tape);
    let y = Adjoint::independent(1.3, &mut tape);
    // The floor: above the inputs, below every segment.
    let floor = Adjoint::independent(0.0, &mut tape);
    let mut outputs = Vec::new();
    let cached = Real::exponential(&(x * 0.3));
    outputs.push(cached * y + Real::sin(&x));
    // Inputs only: reaches no earlier segment.
    outputs.push(Real::ln(&y) * x - y * 0.5);
    // The first segment's inner statement, past a segment it does not read.
    outputs.push(cached * cached + y);
    // Inputs only, again.
    outputs.push(x * y * 2.0);
    // Two earlier segments' outputs, one of which reads the first.
    let (second, third) = (outputs[1], outputs[2]);
    outputs.push(second * x + third);
    let slot = |v: &Adjoint<f64>| usize::try_from(v.slot()).expect("a slot");
    let mut tops = vec![slot(&floor)];
    tops.extend(outputs.iter().map(slot));
    assert!(tops.windows(2).all(|w| w[0] < w[1]), "recorded in order");
    let variables = usize::try_from(tape.variable_count()).expect("fits");
    let expected: [&[usize]; 5] = [&[], &[], &[1], &[], &[3, 2, 1]];
    let mut reached = Vec::new();
    for (i, out) in outputs.iter().enumerate() {
        let top = slot(out);
        let mut plain = vec![0.0; variables];
        plain[top] = 0.83;
        tape.sweep_from(top, &mut plain);
        let mut walked = vec![0.0; variables];
        walked[top] = 0.83;
        tape.sweep_from_reached(top, &mut walked, &tops[..=i], &mut reached);
        let bits = |d: &[f64]| d[..=top].iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&walked), bits(&plain), "output {i}");
        assert_eq!(reached, expected[i], "output {i}");
        walked[..=tops[0]].fill(0.0);
        walked[tops[i] + 1..=top].fill(0.0);
        for k in &reached {
            walked[tops[k - 1] + 1..=tops[*k]].fill(0.0);
        }
        assert!(
            walked.iter().all(|v| *v == 0.0),
            "output {i} wrote elsewhere"
        );
    }
}

#[test]
fn different_tapes_never_share_an_input() {
    let mut t = Tape::<f64>::empty();
    let x = {
        let _r = t.record();
        Adjoint::independent(2., &mut t)
    };
    let mut other = Tape::<f64>::empty();
    let _r = other.record();
    let y = Adjoint::independent(2., &mut other);
    assert!(std::panic::catch_unwind(|| x * y).is_err());
}

#[test]
fn independent_sweeps_on_a_resumed_recording() {
    let mut t = Tape::<f64>::empty();
    t.clear_adjoints();
    t.clear_adjoints();
    let (x, y, u) = {
        let _g = t.record();
        let x = Adjoint::independent(2., &mut t);
        let y = Adjoint::independent(3., &mut t);
        (x, y, y * y)
    };
    let _g = t.resume();
    let mut outputs = [x * y, x + y, y * y + y, Adjoint::constant(7.), u + y];
    let mut copies = [outputs[0], outputs[0]];
    Adjoint::ensure_recorded_all(&mut copies, &mut t);
    assert_eq!(copies[0].slot(), copies[1].slot());
    Adjoint::ensure_recorded_all(&mut outputs, &mut t);
    let n = t.variable_count();
    for (i, expected) in [
        (0, [3., 2.]),
        (1, [1., 1.]),
        (3, [0., 0.]),
        (4, [0., 7.]),
        (1, [1., 1.]),
        (0, [3., 2.]),
    ] {
        t.clear_adjoints();
        t.clear_adjoints();
        assert_eq!(x.adjoint(&t), 0.);
        outputs[i].set_adjoint(&mut t, 1.);
        t.sweep();
        assert_eq!([x.adjoint(&t), y.adjoint(&t)], expected);
        assert_eq!(t.variable_count(), n);
    }
}

#[test]
fn invalid_operations_are_atomic() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let stale = std::thread::spawn(|| {
        let mut other = Tape::empty();
        Adjoint::independent(9., &mut other)
    })
    .join()
    .unwrap();
    let mut t = Tape::<f64>::empty();
    let expired = Adjoint::independent(2., &mut t);
    t.clear();
    let _g = t.record();
    let a = Adjoint::independent(3., &mut t);
    let out = a * a;
    out.set_adjoint(&mut t, 1.);
    let mut mixed = [Adjoint::constant(4.), stale];
    assert!(
        catch_unwind(AssertUnwindSafe(|| Adjoint::ensure_recorded_all(
            &mut mixed, &mut t
        )))
        .is_err()
    );
    assert!(!mixed[0].is_recorded());
    assert!(catch_unwind(|| Adjoint::accumulate(&[a, stale])).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| stale.set_adjoint(&mut t, 2.))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| expired.adjoint(&t))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| t.set_adjoint(u32::MAX, 2.))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| t.record())).is_err());
    assert_eq!(t.statement_count(), 2);
    t.sweep();
    assert_eq!(a.adjoint(&t), 6.);
}
#[test]
fn delayed_guard_and_unwind_leave_activation_intact() {
    let old = Tape::<f64>::empty().record();
    let mut tape = Tape::<f64>::empty();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _g = tape.record();
        panic!("abort recording")
    }));
    let _g = tape.record();
    drop(old);
    let a = Adjoint::independent(3., &mut tape);
    assert!((a * a).is_recorded());
}

#[test]
fn affine_shares_inputs_but_never_revives_a_discarded_slot() {
    let mut other = Tape::empty();
    let foreign = Adjoint::independent(2., &mut other);
    let mut tape = Tape::empty();
    let _rec = tape.record();
    let passive = Adjoint::constant(2.).affine(3., 4.);
    assert_eq!(passive.value(), 10.);
    assert!(!passive.is_recorded());
    assert_eq!(tape.statement_count(), 0);
    let mark = tape.position();
    let stale = Adjoint::independent(2., &mut tape);
    tape.rewind_to(mark).unwrap();
    let x = Adjoint::independent(2., &mut tape);
    let y = x.affine(3., 4.);
    assert_eq!(
        (y.value(), tape.variable_count(), tape.statement_count()),
        (10., 2, 2)
    );
    let z = y + x;
    assert_eq!(z.value(), 12.);
    let end = tape.position();
    for seed in [1., -2.] {
        tape.clear_adjoints();
        z.set_adjoint(&mut tape, seed);
        for bad in [foreign, stale] {
            assert!(std::panic::catch_unwind(|| bad.affine(3., 4.)).is_err());
            assert_eq!(tape.position(), end);
            assert_eq!(z.adjoint(&tape), seed);
        }
        tape.sweep();
        assert_eq!(x.adjoint(&tape), seed * 4.);
    }
}

#[test]
fn aggregate_product_preserves_rounding_and_reverse_order() {
    use crate::qad::tape::adjoint::accumulate_product;
    for (a, b, c) in [
        (-1., 1. + f64::EPSILON, 1. - f64::EPSILON),
        (-0., -0., 2.),
        (1., 0., -3.),
        (1., 1e16, -1e16),
    ] {
        let mut t = Tape::empty();
        let _rec = t.record();
        let x = Adjoint::independent(a, &mut t);
        let y = Adjoint::independent(b, &mut t);
        let z = Adjoint::independent(c, &mut t);
        for (l, r) in [
            (y, z),
            (x, z),
            (y, x),
            (x, x),
            (y, y),
            (y, Adjoint::constant(c)),
        ] {
            let p = l * r;
            let expected = x + p;
            let mut actual = x;
            let n = t.statement_count();
            assert_eq!(
                accumulate_product(&mut actual, l, r).to_bits(),
                p.value().to_bits()
            );
            assert_eq!(t.statement_count() - n, if r.is_recorded() { 1 } else { 2 });
            assert_eq!(expected.value().to_bits(), actual.value().to_bits());
            for seed in [1., -2., 0.25, 1.] {
                let mut sweep = |out: Adjoint<f64>| {
                    t.clear_adjoints();
                    out.set_adjoint(&mut t, seed);
                    t.sweep();
                    [x, y, z].map(|v| v.adjoint(&t).to_bits())
                };
                assert_eq!(sweep(expected), sweep(actual));
            }
        }
    }
}

#[test]
fn aggregate_product_checks_every_handle_before_recording() {
    use crate::qad::tape::adjoint::accumulate_product;
    let mut other = Tape::empty();
    let foreign = Adjoint::independent(2., &mut other);
    let mut t = Tape::empty();
    let _rec = t.record();
    let mark = t.position();
    let stale = Adjoint::independent(2., &mut t);
    t.rewind_to(mark).unwrap();
    let x = Adjoint::independent(2., &mut t);
    let end = t.position();
    for bad in [foreign, stale] {
        for (a, b, c) in [(bad, x, x), (x, bad, x), (x, x, bad)] {
            assert!(
                std::panic::catch_unwind(|| {
                    let mut sum = a;
                    accumulate_product(&mut sum, b, c)
                })
                .is_err()
            );
            assert_eq!(t.position(), end);
        }
    }
}
