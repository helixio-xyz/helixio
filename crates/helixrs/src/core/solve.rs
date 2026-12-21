//! Bracketed scalar root-finders for the passive kernels.
//!
//! Every iterative solve on the pricing surface — an OAS from a clean price, a
//! yield from a dirty price, a volatility from an option price — is a passive
//! `f64` problem with one unknown and a monotone objective. The two shapes
//! here cover them: bisection when only values are available, and a
//! bracket-safeguarded Newton when the derivative is already in hand from a
//! forward-mode pass — and, where only values are available but the
//! objective is smooth, Brent's method: bisection's bracket kept at every
//! step, with a secant or inverse-quadratic step taken whenever one would
//! land inside the bracket and shrink it fast enough.
//!
//! All three terminate on a **scale-free** tolerance rather than a fixed iteration
//! count: a residual small in the target's own units, or a step that has
//! stopped moving the unknown. A fixed count is either wasteful (two hundred
//! halvings of a bracket that reached `f64` resolution at fifty) or, at large
//! notionals, unreachable (chasing the last representable digit of a
//! ten-million-notional price). The cap is a backstop, and reaching it is a
//! reported failure, not a silently returned midpoint.

/// The convergence criteria, relative to the magnitude of what they measure.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SolveTolerance {
    /// Converged when `|f(x) − target| ≤ residual · max(1, |target|)`.
    pub(crate) residual: f64,
    /// Converged when the step (or half-bracket) `≤ step · max(1, |x|)`.
    pub(crate) step: f64,
}

impl Default for SolveTolerance {
    fn default() -> Self {
        SolveTolerance {
            residual: 1e-10,
            step: 1e-12,
        }
    }
}

impl SolveTolerance {
    /// A zero residual tolerance switches the residual criterion off — a
    /// solve to the double's resolution keeps halving through an exact zero
    /// rather than stopping at the first iterate that underflows to it.
    fn residual_met(self, residual: f64, target: f64) -> bool {
        self.residual > 0.0 && residual.abs() <= self.residual * target.abs().max(1.0)
    }
    fn step_met(self, step: f64, x: f64) -> bool {
        step.abs() <= self.step * x.abs().max(1.0)
    }
}

/// A converged solve: the root and the iterations it took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Solved {
    pub(crate) value: f64,
    pub(crate) iterations: usize,
}

/// Why a solve did not produce a root.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SolveFailure {
    /// `f(lo)` and `f(hi)` sit on the same side of the target.
    Unbracketed { lo: f64, hi: f64 },
    /// The iteration cap was reached with this residual outstanding.
    Unconverged { residual: f64, iterations: usize },
}

/// Bisection for `f(x) = target` on a monotone `f` over `[lo, hi]`.
///
/// The bracket endpoints are evaluated **once**; each iteration evaluates `f`
/// exactly once, so a converged solve costs `iterations + 2` evaluations.
pub(crate) fn bisect_monotone(
    mut f: impl FnMut(f64) -> f64,
    lo: f64,
    hi: f64,
    target: f64,
    tol: SolveTolerance,
    cap: usize,
) -> Result<Solved, SolveFailure> {
    let (mut lo, mut hi) = (lo, hi);
    let r_lo = f(lo) - target;
    let r_hi = f(hi) - target;
    // A NaN end brackets nothing, though `NaN > 0.0` is false.
    if r_lo.is_nan() || r_hi.is_nan() || r_lo * r_hi > 0.0 {
        return Err(SolveFailure::Unbracketed { lo, hi });
    }
    // The bracket halves by the sign of the residual against the direction
    // of `f`. A residual of exactly zero counts as "not above", so the
    // iterate moves the lower end up through a flat run — a solve resolving
    // the edge of an underflowed region lands on the edge, not inside it.
    let increasing = r_hi > r_lo;
    let mut residual = r_lo;
    for iterations in 1..=cap {
        let mid = f64::midpoint(lo, hi);
        residual = f(mid) - target;
        if tol.residual_met(residual, target) || tol.step_met(0.5 * (hi - lo), mid) {
            return Ok(Solved {
                value: mid,
                iterations,
            });
        }
        if (residual > 0.0) == increasing {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Err(SolveFailure::Unconverged {
        residual,
        iterations: cap,
    })
}

/// Brent's method for `f(x) = target` on a monotone `f` over `[lo, hi]`.
///
/// The bracket never opens: every iterate stays between the two points that
/// straddle the target, so the solve is never worse than bisection. Within
/// it, a step by the secant through the last two iterates — or by inverse
/// quadratic interpolation through the last three — is taken whenever it
/// lands inside the bracket and shrinks it at least as fast as the step
/// before last, and a bisection step is taken otherwise. On a smooth
/// objective that is a handful of evaluations where bisection takes tens,
/// which matters when each evaluation is a lattice rollback.
///
/// Same contract as [`bisect_monotone`]: the endpoints are evaluated
/// **once**, each iteration evaluates `f` exactly once, and a converged
/// solve costs `iterations + 2` evaluations.
pub(crate) fn brent_monotone(
    mut f: impl FnMut(f64) -> f64,
    lo: f64,
    hi: f64,
    target: f64,
    tol: SolveTolerance,
    cap: usize,
) -> Result<Solved, SolveFailure> {
    let (mut a, mut b) = (lo, hi);
    let (mut fa, mut fb) = (f(a) - target, f(b) - target);
    // A NaN end brackets nothing, though `NaN > 0.0` is false.
    if fa.is_nan() || fb.is_nan() || fa * fb > 0.0 {
        return Err(SolveFailure::Unbracketed { lo, hi });
    }
    // `b` is the best iterate, `c` the contrapoint straddling the target
    // with it, `a` the previous iterate; `d` the last step, `e` the one
    // before it, which gates whether interpolation is still paying.
    let (mut c, mut fc) = (a, fa);
    let (mut d, mut e) = (b - a, b - a);
    for iterations in 0..cap {
        if (fb > 0.0) == (fc > 0.0) {
            c = a;
            fc = fa;
            d = b - a;
            e = d;
        }
        if fc.abs() < fb.abs() {
            a = b;
            b = c;
            c = a;
            fa = fb;
            fb = fc;
            fc = fa;
        }
        let half = 0.5 * (c - b);
        if tol.residual_met(fb, target) || tol.step_met(half, b) {
            return Ok(Solved {
                value: b,
                iterations,
            });
        }
        let floor = tol.step * b.abs().max(1.0);
        if e.abs() >= floor && fa.abs() > fb.abs() {
            let s = fb / fa;
            let (mut p, mut q) = if a == c {
                // Secant through the last two iterates.
                (2.0 * half * s, 1.0 - s)
            } else {
                // Inverse quadratic through the last three.
                let (q0, r) = (fa / fc, fb / fc);
                (
                    s * (2.0 * half * q0 * (q0 - r) - (b - a) * (r - 1.0)),
                    (q0 - 1.0) * (r - 1.0) * (s - 1.0),
                )
            };
            if p > 0.0 {
                q = -q;
            } else {
                p = -p;
            }
            let within = 3.0 * half * q - (floor * q).abs();
            let shrinking = (e * q).abs();
            if 2.0 * p < within.min(shrinking) {
                e = d;
                d = p / q;
            } else {
                d = half;
                e = half;
            }
        } else {
            d = half;
            e = half;
        }
        a = b;
        fa = fb;
        b += if d.abs() > floor {
            d
        } else {
            floor.copysign(half)
        };
        fb = f(b) - target;
    }
    Err(SolveFailure::Unconverged {
        residual: fb,
        iterations: cap,
    })
}

/// Newton for `f(x) = target` from `x0`, safeguarded by the bracket `[lo, hi]`.
///
/// `g` returns `(f(x), f′(x))` — the pair a forward-mode evaluation hands back
/// for free. A Newton step that leaves the bracket, or a zero slope, falls
/// back to the bracket midpoint; the bracket itself tightens at every
/// iterate, so the fallback is always a bisection step and convergence is
/// never worse than bisection's. Each iteration evaluates `g` exactly once.
///
/// **The endpoints are evaluated only when the bracket is leaned on**: the
/// direction of `f` is read off the slope at the first iterate, and the ends
/// are evaluated to confirm the bracket the first time a step falls back to
/// it, and before any result other than a residual-converged root is
/// returned. A solve whose Newton steps converge inside the bracket — the
/// common case — skips both. On a monotone objective that is the same
/// iterates and the same outcome as confirming the bracket up front; where
/// the ends disagree with the slope about the direction, the solve is run
/// again with the ends evaluated first, so the answer is the eager one. The
/// one outcome that differs is a root found inside a bracket whose far end
/// evaluates to NaN: it is returned, where the eager solve refuses the
/// bracket without looking inside it.
pub(crate) fn newton_bracketed(
    mut g: impl FnMut(f64) -> (f64, f64),
    lo: f64,
    hi: f64,
    x0: f64,
    target: f64,
    tol: SolveTolerance,
    cap: usize,
) -> Result<Solved, SolveFailure> {
    if cap == 0 {
        return newton_bracketed_eagerly(g, lo, hi, x0, target, tol, cap);
    }
    let (lo0, hi0) = (lo, hi);
    let (mut lo, mut hi) = (lo, hi);
    let mut x = x0.clamp(lo, hi);
    let (mut fx, mut dfx) = g(x);
    // The ends, evaluated: whether they bracket the target, and if so
    // whether `f` decreases between them.
    let ends = |g: &mut dyn FnMut(f64) -> (f64, f64)| -> Result<bool, SolveFailure> {
        let (f_lo, _) = g(lo0);
        let (f_hi, _) = g(hi0);
        if f_lo.is_nan() || f_hi.is_nan() || (f_lo - target) * (f_hi - target) > 0.0 {
            return Err(SolveFailure::Unbracketed { lo: lo0, hi: hi0 });
        }
        Ok(f_lo > f_hi)
    };
    // Whether the ends have been evaluated and agree with `decreasing`.
    let mut confirmed = false;
    let mut decreasing = dfx < 0.0;
    if dfx == 0.0 || !dfx.is_finite() {
        // No direction to read: evaluate the ends now, as the eager solve
        // would have, and take theirs.
        decreasing = ends(&mut g)?;
        confirmed = true;
    }
    for iterations in 1..=cap {
        if iterations > 1 {
            (fx, dfx) = g(x);
        }
        let residual = fx - target;
        if tol.residual_met(residual, target) {
            return Ok(Solved {
                value: x,
                iterations,
            });
        }
        // The root lies on the side of `x` the residual's sign points to.
        if (residual > 0.0) == decreasing {
            lo = x;
        } else {
            hi = x;
        }
        let newton = x - residual / dfx;
        let next = if dfx != 0.0 && newton > lo && newton < hi {
            newton
        } else {
            if !confirmed {
                if ends(&mut g)? != decreasing {
                    return newton_bracketed_eagerly(g, lo0, hi0, x0, target, tol, cap);
                }
                confirmed = true;
            }
            f64::midpoint(lo, hi)
        };
        let step = next - x;
        x = next;
        if tol.step_met(step, x) {
            if !confirmed && ends(&mut g)? != decreasing {
                return newton_bracketed_eagerly(g, lo0, hi0, x0, target, tol, cap);
            }
            return Ok(Solved {
                value: x,
                iterations,
            });
        }
    }
    if !confirmed && ends(&mut g)? != decreasing {
        return newton_bracketed_eagerly(g, lo0, hi0, x0, target, tol, cap);
    }
    Err(SolveFailure::Unconverged {
        residual: fx - target,
        iterations: cap,
    })
}

/// [`newton_bracketed`] with the bracket confirmed before the first step:
/// the solve it falls back to where deferring the confirmation would change
/// the answer.
fn newton_bracketed_eagerly(
    mut g: impl FnMut(f64) -> (f64, f64),
    lo: f64,
    hi: f64,
    x0: f64,
    target: f64,
    tol: SolveTolerance,
    cap: usize,
) -> Result<Solved, SolveFailure> {
    let (mut lo, mut hi) = (lo, hi);
    let (f_lo, _) = g(lo);
    let (f_hi, _) = g(hi);
    // A NaN end brackets nothing, though `NaN > 0.0` is false.
    if f_lo.is_nan() || f_hi.is_nan() || (f_lo - target) * (f_hi - target) > 0.0 {
        return Err(SolveFailure::Unbracketed { lo, hi });
    }
    let decreasing = f_lo > f_hi;
    let mut x = x0.clamp(lo, hi);
    let mut residual = f_lo - target;
    for iterations in 1..=cap {
        let (fx, dfx) = g(x);
        residual = fx - target;
        if tol.residual_met(residual, target) {
            return Ok(Solved {
                value: x,
                iterations,
            });
        }
        // The root lies on the side of `x` the residual's sign points to.
        if (residual > 0.0) == decreasing {
            lo = x;
        } else {
            hi = x;
        }
        let newton = x - residual / dfx;
        let next = if dfx != 0.0 && newton > lo && newton < hi {
            newton
        } else {
            f64::midpoint(lo, hi)
        };
        let step = next - x;
        x = next;
        if tol.step_met(step, x) {
            return Ok(Solved {
                value: x,
                iterations,
            });
        }
    }
    Err(SolveFailure::Unconverged {
        residual,
        iterations: cap,
    })
}

#[cfg(test)]
mod tests {
    use super::{SolveFailure, SolveTolerance, bisect_monotone, brent_monotone, newton_bracketed};

    /// A smooth monotone objective with a known root: `e^{-x} = target`.
    fn objective(x: f64) -> f64 {
        (-x).exp()
    }

    #[test]
    fn bisection_converges_well_under_its_cap_and_counts_its_evaluations() {
        let mut evaluations = 0;
        let out = bisect_monotone(
            |x| {
                evaluations += 1;
                objective(x)
            },
            -1.0,
            5.0,
            0.25,
            SolveTolerance::default(),
            200,
        )
        .expect("bracketed");
        assert!(
            (objective(out.value) - 0.25).abs() <= 1e-10,
            "residual at {}",
            out.value
        );
        assert!(out.iterations < 50, "{} iterations", out.iterations);
        assert_eq!(
            evaluations,
            out.iterations + 2,
            "the endpoints are evaluated once"
        );
    }

    #[test]
    fn brent_reaches_the_bisection_root_in_a_fraction_of_the_evaluations() {
        let mut evaluations = 0;
        let brent = brent_monotone(
            |x| {
                evaluations += 1;
                objective(x)
            },
            -1.0,
            5.0,
            0.25,
            SolveTolerance::default(),
            200,
        )
        .expect("bracketed");
        let bisection = bisect_monotone(objective, -1.0, 5.0, 0.25, SolveTolerance::default(), 200)
            .expect("bracketed");
        assert!(
            (objective(brent.value) - 0.25).abs() <= 1e-10,
            "residual at {}",
            brent.value
        );
        assert!(
            (brent.value - bisection.value).abs() < 1e-9,
            "brent {} vs bisection {}",
            brent.value,
            bisection.value
        );
        assert!(
            brent.iterations * 3 < bisection.iterations,
            "brent {} vs bisection {} iterations",
            brent.iterations,
            bisection.iterations
        );
        assert_eq!(
            evaluations,
            brent.iterations + 2,
            "the endpoints are evaluated once"
        );
    }

    #[test]
    fn brent_keeps_its_bracket_on_a_stiff_objective() {
        // A step function's edge is where interpolation is useless: every
        // secant lands outside or fails to shrink, and the fallback carries
        // the solve home as bisection would.
        let stiff = |x: f64| {
            if x < 1.0 {
                2.0
            } else {
                -1.0 + (x - 1.0) * 1e-6
            }
        };
        // The target sits inside the jump, so the edge is the only root.
        let out = brent_monotone(stiff, -3.0, 4.0, -0.5, SolveTolerance::default(), 200)
            .expect("bracketed");
        assert!((out.value - 1.0).abs() < 1e-6, "edge at {}", out.value);
        assert!(out.iterations < 60);
    }

    #[test]
    fn brent_reports_the_same_failures_as_bisection() {
        let out = brent_monotone(objective, 0.0, 1.0, 5.0, SolveTolerance::default(), 200);
        assert_eq!(out, Err(SolveFailure::Unbracketed { lo: 0.0, hi: 1.0 }));
        let tight = SolveTolerance {
            residual: 0.0,
            step: 0.0,
        };
        match brent_monotone(objective, -1.0, 5.0, 0.25, tight, 3) {
            Err(SolveFailure::Unconverged { iterations, .. }) => assert_eq!(iterations, 3),
            other => panic!("expected the cap to be reported, got {other:?}"),
        }
    }

    #[test]
    fn an_unbracketed_target_is_reported_not_guessed() {
        let out = bisect_monotone(objective, 0.0, 1.0, 5.0, SolveTolerance::default(), 200);
        assert_eq!(out, Err(SolveFailure::Unbracketed { lo: 0.0, hi: 1.0 }));
    }

    #[test]
    fn reaching_the_cap_is_a_failure_carrying_the_residual() {
        let tight = SolveTolerance {
            residual: 0.0,
            step: 0.0,
        };
        match bisect_monotone(objective, -1.0, 5.0, 0.25, tight, 3) {
            Err(SolveFailure::Unconverged { iterations, .. }) => assert_eq!(iterations, 3),
            other => panic!("expected the cap to be reported, got {other:?}"),
        }
    }

    #[test]
    fn newton_takes_a_handful_of_steps_on_a_smooth_objective() {
        let mut evaluations = 0;
        let out = newton_bracketed(
            |x| {
                evaluations += 1;
                (objective(x), -objective(x))
            },
            -1.0,
            5.0,
            0.0,
            0.25,
            SolveTolerance::default(),
            100,
        )
        .expect("bracketed");
        assert!(
            (out.value - 4.0_f64.ln()).abs() < 1e-9,
            "root {}",
            out.value
        );
        assert!(out.iterations <= 10, "{} Newton steps", out.iterations);
        assert_eq!(
            evaluations, out.iterations,
            "steps that converge inside the bracket never evaluate its ends"
        );
    }

    /// Deferring the bracket check changes neither the iterates nor the
    /// outcome on a monotone objective: the same root, step for step, and the
    /// same refusals, over targets inside, at the edge of and outside the
    /// bracket, and seeds on either side of the root.
    #[test]
    fn newton_answers_as_it_did_with_the_ends_evaluated_first() {
        let tol = SolveTolerance::default();
        let falling = |x: f64| (objective(x), -objective(x));
        let rising = |x: f64| (x * x * x + x, 3.0 * x * x + 1.0);
        for target in [
            0.25,
            0.9,
            2.0,
            std::f64::consts::E,
            3.0,
            0.006_737_946_999_085_467,
        ] {
            for seed in [-1.0, 0.0, 1.3, 4.0, 5.0] {
                assert_eq!(
                    newton_bracketed(falling, -1.0, 5.0, seed, target, tol, 100),
                    super::newton_bracketed_eagerly(falling, -1.0, 5.0, seed, target, tol, 100),
                    "e^-x = {target} from {seed}"
                );
            }
        }
        for target in [-200.0, -3.0, 0.0, 1.5, 130.0, 131.0] {
            for seed in [-5.0, -1.0, 0.5, 5.0] {
                assert_eq!(
                    newton_bracketed(rising, -5.0, 5.0, seed, target, tol, 100),
                    super::newton_bracketed_eagerly(rising, -5.0, 5.0, seed, target, tol, 100),
                    "x^3 + x = {target} from {seed}"
                );
            }
        }
        // A cap reached: the residual and the count agree too.
        let tight = SolveTolerance {
            residual: 0.0,
            step: 0.0,
        };
        assert_eq!(
            newton_bracketed(falling, -1.0, 5.0, 0.0, 0.25, tight, 3),
            super::newton_bracketed_eagerly(falling, -1.0, 5.0, 0.0, 0.25, tight, 3),
        );
    }

    #[test]
    fn newton_falls_back_to_the_bracket_when_a_step_would_leave_it() {
        // A slope reported as zero forces the midpoint fallback every time;
        // the solve then proceeds as bisection and still converges.
        let out = newton_bracketed(
            |x| (objective(x), 0.0),
            -1.0,
            5.0,
            0.0,
            0.25,
            SolveTolerance::default(),
            200,
        )
        .expect("bracketed");
        assert!((objective(out.value) - 0.25).abs() <= 1e-10);
    }

    #[test]
    fn the_tolerance_is_scale_free() {
        // The same objective scaled by 1e7: the residual criterion scales with
        // the target, so convergence takes the same number of steps.
        let small = bisect_monotone(objective, -1.0, 5.0, 0.25, SolveTolerance::default(), 200)
            .expect("bracketed");
        let large = bisect_monotone(
            |x| 1e7 * objective(x),
            -1.0,
            5.0,
            1e7 * 0.25,
            SolveTolerance::default(),
            200,
        )
        .expect("bracketed");
        assert_eq!(small.iterations, large.iterations);
        assert!((small.value - large.value).abs() < 1e-12);
    }

    /// A NaN at either end brackets nothing: `e^{-x}` never reaches 5 on
    /// [0, 5], and a NaN upper end must not hide that.
    #[test]
    fn a_nan_end_is_unbracketed() {
        let f = |x: f64| if x > 4.9 { f64::NAN } else { objective(x) };
        let tol = SolveTolerance::default();
        let refused =
            |r: Result<_, SolveFailure>| matches!(r, Err(SolveFailure::Unbracketed { .. }));
        assert!(refused(bisect_monotone(f, 0.0, 5.0, 5.0, tol, 200)));
        assert!(refused(brent_monotone(f, 0.0, 5.0, 5.0, tol, 200)));
        assert!(refused(newton_bracketed(
            |x| (f(x), -f(x)),
            0.0,
            5.0,
            1.0,
            5.0,
            tol,
            200
        )));
    }
}
