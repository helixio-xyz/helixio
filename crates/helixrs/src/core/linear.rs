//! Dense linear algebra and the vector least-squares step.
//!
//! The scalar root-finders live in [`solve`](super::solve); this is what the
//! problems with more than one unknown need. Both are small and dense on
//! purpose: a calibration Jacobian is one pillar per calibration instrument and a parametric
//! curve fit is four to six parameters, so the matrices here are tens of
//! entries and the cost is not where anything is slow.

/// The inverse of a square matrix by Gauss-Jordan elimination with partial
/// pivoting, or `None` when it is singular to working precision.
///
/// Shared by the calibration ladder — which inverts `∂q/∂z` to state a curve's
/// par Jacobian — and by the least-squares step below, which inverts the
/// damped normal equations. One copy, because a pivot threshold that drifted
/// between two copies would be a difference nobody would look for.
pub(crate) fn inverse(matrix: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = matrix.len();
    // A NaN or infinity anywhere has no inverse. Refused up front: `total_cmp`
    // ranks NaN above every number, so a NaN would become the pivot, pass
    // the `< 1e-300` test and turn the whole inverse into NaN; an infinite
    // pivot would normalise to a finite matrix that inverts nothing.
    if matrix.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    // Both matrices row-major in one allocation each, row `i` at `i * n`.
    let mut a: Vec<f64> = matrix.iter().flatten().copied().collect();
    if a.len() != n * n {
        // Not square: no inverse, as indexing the ragged rows would panic.
        return None;
    }
    let mut inv: Vec<f64> = vec![0.0; n * n];
    let mut pivots = Vec::with_capacity(2 * n);
    if !invert_in_place(&mut a, &mut inv, n, &mut pivots) {
        return None;
    }
    Some(inv.chunks(n.max(1)).map(<[f64]>::to_vec).collect())
}

/// [`inverse`]'s elimination over row-major `n × n` buffers: `a`, finite,
/// is reduced in place and `inv` is overwritten with its inverse; `false`
/// where [`inverse`] answers `None`. `pivots` is scratch for the pivot rows,
/// so a caller inverting repeatedly allocates nothing per inversion.
fn invert_in_place(a: &mut [f64], inv: &mut [f64], n: usize, pivots: &mut Vec<f64>) -> bool {
    inv.fill(0.0);
    for i in 0..n {
        inv[i * n + i] = 1.0;
    }

    for col in 0..n {
        // Partial pivot: the largest magnitude at or below the diagonal.
        let Some(pivot) =
            (col..n).max_by(|&x, &y| a[x * n + col].abs().total_cmp(&a[y * n + col].abs()))
        else {
            return false;
        };
        // Written as a negated pass so a NaN produced by the elimination
        // itself is refused with the zero pivots rather than divided through.
        let usable = a[pivot * n + col].abs() >= 1e-300;
        if !usable {
            return false;
        }
        swap_rows(a, n, col, pivot);
        swap_rows(inv, n, col, pivot);

        // `a`'s columns left of `col` are never read again — each was
        // reduced to its unit column on its own pass — so its row operations
        // start at `col`. Every entry still read is computed exactly as the
        // full-width pass computed it.
        let scale = a[col * n + col];
        for entry in &mut a[col * n + col..(col + 1) * n] {
            *entry /= scale;
        }
        for entry in &mut inv[col * n..(col + 1) * n] {
            *entry /= scale;
        }
        // The pivot rows, copied once into the caller's scratch.
        pivots.clear();
        pivots.extend_from_slice(&a[col * n + col..(col + 1) * n]);
        let split = pivots.len();
        pivots.extend_from_slice(&inv[col * n..(col + 1) * n]);
        let (a_pivot, inv_pivot) = pivots.split_at(split);
        for row in 0..n {
            if row == col {
                continue;
            }
            let factor = a[row * n + col];
            if factor == 0.0 {
                continue;
            }
            for (entry, p) in a[row * n + col..(row + 1) * n].iter_mut().zip(a_pivot) {
                *entry -= factor * p;
            }
            for (entry, p) in inv[row * n..(row + 1) * n].iter_mut().zip(inv_pivot) {
                *entry -= factor * p;
            }
        }
    }
    // Elimination can overflow on its own. An inverse that is not finite is
    // no inverse.
    inv.iter().all(|v| v.is_finite())
}

/// One Levenberg-Marquardt trial's damped system, its inverse and its step,
/// flat and kept across the trials: [`inverse`]'s own elimination, without a
/// list per row per trial.
struct Damping {
    p: usize,
    diag: Vec<f64>,
    damped: Vec<f64>,
    inv: Vec<f64>,
    pivots: Vec<f64>,
    step: Vec<f64>,
}

impl Damping {
    fn new(p: usize) -> Self {
        Self {
            p,
            diag: vec![0.0; p],
            damped: vec![0.0; p * p],
            inv: vec![0.0; p * p],
            pivots: Vec::with_capacity(2 * p),
            step: vec![0.0; p],
        }
    }

    /// The step `−(JᵀJ + λ·D)⁻¹g` under Marquardt's scaling — each parameter
    /// damped in proportion to its own curvature, so one measured in years
    /// and one in rates are damped comparably — into `step`, with `D` in
    /// `diag`; `false` where the damped system has no inverse.
    fn step(&mut self, jtj: &[Vec<f64>], gradient: &[f64], lambda: f64) -> bool {
        let p = self.p;
        for (a, d) in self.diag.iter_mut().enumerate() {
            *d = lambda * (1.0 + jtj[a][a].abs());
        }
        for (a, row) in jtj.iter().enumerate() {
            self.damped[a * p..(a + 1) * p].copy_from_slice(row);
            self.damped[a * p + a] += self.diag[a];
        }
        // `inverse` refuses a non-finite matrix before eliminating.
        if self.damped.iter().any(|v| !v.is_finite())
            || !invert_in_place(&mut self.damped, &mut self.inv, p, &mut self.pivots)
        {
            return false;
        }
        for (a, s) in self.step.iter_mut().enumerate() {
            *s = -(0..p)
                .map(|b| self.inv[a * p + b] * gradient[b])
                .sum::<f64>();
        }
        true
    }
}

/// Rows `i` and `j` of the row-major `n`-wide `m` exchanged.
fn swap_rows(m: &mut [f64], n: usize, i: usize, j: usize) {
    if i == j {
        return;
    }
    let (lo, hi) = (i.min(j), i.max(j));
    let (head, tail) = m.split_at_mut(hi * n);
    head[lo * n..(lo + 1) * n].swap_with_slice(&mut tail[..n]);
}

/// Why a least-squares fit produced no parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FitFailure {
    /// The iteration cap was reached with this weighted residual norm still
    /// outstanding.
    Unconverged {
        /// `‖r‖₂` at the last iterate.
        residual: f64,
        /// The iterations spent.
        iterations: usize,
    },
    /// No damping produced either an improving step or one small enough to
    /// count as converged — the normal equations were singular throughout, or
    /// the residual surface is not one this method can descend.
    Singular,
}

/// A converged fit: the parameters, the residual norm, and the work it took.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fitted {
    /// The fitted parameter vector.
    pub(crate) params: Vec<f64>,
    /// `‖r‖₂` at those parameters.
    pub(crate) residual: f64,
    /// Iterations that proposed an accepted step.
    pub(crate) iterations: usize,
}

/// The Levenberg-Marquardt cap. A four-to-six parameter fit from a sensible
/// start converges in tens of steps; reaching this is a reported failure, not a
/// silently returned iterate.
pub(crate) const FIT_ITERATION_CAP: usize = 200;

/// First-order optimality: the fit has converged — after one final step — when
/// the residual is this close to orthogonal to **every** Jacobian column — the largest
/// `|Jₐᵀr| / (‖Jₐ‖·‖r‖)`, the cosine MINPACK calls `gtol`.
///
/// Scale-free in both the parameters and the residuals, and it has a reading:
/// under the local linear model, no single parameter can reduce `‖r‖` by more
/// than `cos²/2` of itself — 5e-9 here. The relative-improvement test cannot
/// say that. An ill-conditioned form creeps along a curved valley, each
/// accepted step improving by more than it and none by anything that matters:
/// nine exponential splines on sixty-five government bonds reach this bound at
/// step 16 and, without it, are still creeping at the 200-step cap, 0.05%
/// lower, and reported as a failure.
const GRADIENT_TOLERANCE: f64 = 1e-4;

/// Levenberg-Marquardt over a parameter vector.
///
/// Converged by any of four tests: the residual norm below the tolerance, the
/// gradient orthogonal to the residual ([`GRADIENT_TOLERANCE`]), a step below
/// the parameters' last digit, or an accepted step that stopped improving.
///
/// `evaluate` returns the residual vector and its Jacobian at one parameter
/// point — **together**, because the caller obtains both from one seeded pass
/// and splitting them would double the work. `jacobian[i][j]` is
/// `∂rᵢ/∂paramⱼ`.
///
/// The step solves the damped normal equations `(JᵀJ + λI)δ = −Jᵀr`. Damping
/// falls when a step improves the residual norm and rises when it does not,
/// which is what makes the method fall back toward gradient descent where
/// Gauss-Newton would overshoot.
///
/// # Errors
/// [`FitFailure::Unconverged`] at the cap, [`FitFailure::Singular`] when no
/// damping makes the normal equations invertible.
pub(crate) fn levenberg_marquardt<F, Row: AsRef<[f64]>>(
    start: &[f64],
    mut evaluate: F,
    tolerance: super::solve::SolveTolerance,
    cap: usize,
) -> Result<Fitted, FitFailure>
where
    F: FnMut(&[f64]) -> (Vec<f64>, Vec<Row>),
{
    let p = start.len();
    let mut params = start.to_vec();
    let (mut residuals, mut jacobian) = evaluate(&params);
    let mut norm = norm2(&residuals);
    let mut lambda = 1e-3;
    // Marquardt's damping is raised and lowered by the **gain ratio** — how
    // much of the reduction the local model predicted was actually delivered —
    // and not merely by whether a step improved anything.
    //
    // The difference is not academic. Accepting any improvement and shrinking
    // `λ` each time drives it toward pure Gauss-Newton, which in a curved
    // valley proposes ever larger steps that buy ever less: on a
    // government-bond universe, `λ` falls to 1e-9 while steps grow an order of
    // magnitude and the residual creeps, so three fixtures in four exhaust the
    // iteration cap while genuinely converging. The gain ratio is what stops
    // that, because a step the model mispredicts *raises* the damping however
    // much it improved.
    let mut nu = 2.0_f64;

    // These dimensions stay fixed even when a rejected step changes damping.
    let mut damping = Damping::new(p);
    let mut jtj = vec![vec![0.; p]; p];
    let mut gradient = vec![0.; p];
    let mut candidate = vec![0.; p];
    for iteration in 1..=cap {
        if norm <= tolerance.residual {
            return Ok(Fitted {
                params,
                residual: norm,
                iterations: iteration - 1,
            });
        }

        normal_equations(&jacobian, &residuals, &mut jtj, &mut gradient);
        // Stationary: this iteration's step is the last. It is still taken —
        // near a minimum it is the Gauss-Newton step that lands on it, and
        // stopping before it would leave the parameters `gtol` short of where
        // one more evaluation puts them — but whatever it does, the fit ends.
        let last = stationary(&jtj, &gradient, norm);

        let mut accepted = false;
        for _ in 0..60 {
            if !damping.step(&jtj, &gradient, lambda) {
                lambda *= nu;
                nu *= 2.0;
                continue;
            }
            let (diag, step) = (&damping.diag, &damping.step);
            // `f64::max` drops a NaN, so a non-finite step would read as no
            // move at all and pass for convergence: damp harder instead.
            if !step.iter().all(|dv| dv.is_finite()) {
                lambda *= nu;
                nu *= 2.0;
                continue;
            }
            let moved = step.iter().fold(0.0_f64, |m, dv| m.max(dv.abs()));
            let scale = params.iter().fold(1.0_f64, |m, v| m.max(v.abs()));

            // Converged in the parameters: the step is below their own last
            // digit. Tested before the step is taken, and regardless of whether
            // it would improve — at a minimum with a non-zero residual, which
            // is every overdetermined fit, nothing improves.
            if moved <= tolerance.step * scale {
                return Ok(Fitted {
                    params,
                    residual: norm,
                    iterations: iteration,
                });
            }

            for ((x, v), dv) in candidate.iter_mut().zip(&params).zip(step) {
                *x = v + dv;
            }
            let (r_next, j_next) = evaluate(&candidate);
            let next_norm = norm2(&r_next);

            // The reduction the local model promised: ½·δᵀ(diag·δ − g).
            let predicted: f64 = (0..p)
                .map(|a| step[a] * (diag[a] * step[a] - gradient[a]))
                .sum::<f64>()
                * 0.5;
            // …against the reduction in ½‖r‖² actually delivered.
            let actual = 0.5 * (norm * norm - next_norm * next_norm);
            let rho = if predicted > 0.0 {
                actual / predicted
            } else {
                -1.0
            };

            // `!(NaN > 0)` is true, so finiteness is checked first: a step off
            // the end of the number line must not read as a gain.
            if next_norm.is_finite() && rho > 0.0 {
                let previous = norm;
                std::mem::swap(&mut params, &mut candidate);
                residuals = r_next;
                jacobian = j_next;
                norm = next_norm;
                // Nielsen's update: trust the model more the better it
                // predicted, and never by more than a factor of three at once.
                let factor = 1.0 - (2.0 * rho - 1.0).powi(3);
                lambda = (lambda * factor.max(1.0 / 3.0)).max(1e-14);
                nu = 2.0;
                accepted = true;

                // Converged in the residual, **relatively**. The tolerance is
                // absolute and a least-squares minimum is not zero — an
                // overdetermined universe bottoms out wherever it bottoms out —
                // so an absolute test never fires and what has converged is the
                // improvement.
                if last || previous - norm <= tolerance.residual * previous.max(1.0) {
                    return Ok(Fitted {
                        params,
                        residual: norm,
                        iterations: iteration,
                    });
                }
                break;
            }
            lambda *= nu;
            nu *= 2.0;
        }
        if !accepted {
            // A stationary point no step improves on is the minimum itself.
            if last {
                return Ok(Fitted {
                    params,
                    residual: norm,
                    iterations: iteration - 1,
                });
            }
            return Err(FitFailure::Singular);
        }
    }
    Err(FitFailure::Unconverged {
        residual: norm,
        iterations: cap,
    })
}

/// `JᵀJ` and `Jᵀr`, both p-sized — the matrices this method inverts are the
/// parameter count square, never the bond count. `JᵀJ` is symmetric, so one
/// triangle is accumulated and mirrored.
fn normal_equations(
    jacobian: &[impl AsRef<[f64]>],
    residuals: &[f64],
    jtj: &mut [Vec<f64>],
    gradient: &mut [f64],
) {
    gradient.fill(0.);
    for line in jtj.iter_mut() {
        line.fill(0.);
    }
    for (row, r) in jacobian.iter().zip(residuals) {
        let row = row.as_ref();
        for (a, (g, line)) in gradient.iter_mut().zip(jtj.iter_mut()).enumerate() {
            *g += row[a] * r;
            for (entry, x) in line[a..].iter_mut().zip(&row[a..]) {
                *entry += row[a] * x;
            }
        }
    }
    for a in 1..jtj.len() {
        let (above, rest) = jtj.split_at_mut(a);
        for (entry, row) in rest[0].iter_mut().zip(above) {
            *entry = row[a];
        }
    }
}

/// Converged in the gradient ([`GRADIENT_TOLERANCE`]): at a minimum with a
/// non-zero residual — every overdetermined fit — the residual is orthogonal
/// to the Jacobian's columns. A column that does not move the residual at all
/// has nothing to say and is skipped rather than divided by.
fn stationary(jtj: &[Vec<f64>], gradient: &[f64], norm: f64) -> bool {
    gradient.iter().enumerate().all(|(a, g)| {
        let column = jtj[a][a].sqrt();
        column == 0.0 || g.abs() <= GRADIENT_TOLERANCE * column * norm
    })
}

/// The Euclidean norm of a residual vector.
fn norm2(v: &[f64]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::solve::SolveTolerance;

    /// The inverse is an inverse.
    #[test]
    fn the_inverse_multiplies_to_the_identity() {
        let a = vec![
            vec![4.0, 7.0, 2.0],
            vec![3.0, 6.0, 1.0],
            vec![2.0, 5.0, 3.0],
        ];
        let inv = inverse(&a).expect("non-singular");
        #[allow(
            clippy::needless_range_loop,
            reason = "A·A\u{207b}\u{b9} = I read index by index; iterators would hide which \
                      entry is being checked, which is the whole assertion"
        )]
        for i in 0..3 {
            for j in 0..3 {
                let entry: f64 = (0..3).map(|k| a[i][k] * inv[k][j]).sum();
                let expected = f64::from(u8::from(i == j));
                assert!((entry - expected).abs() < 1e-12, "({i},{j}) = {entry}");
            }
        }
    }

    /// Row-based Gauss-Jordan reference for the flat elimination algorithm.
    fn inverse_by_rows(matrix: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
        let n = matrix.len();
        if matrix.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        let mut a: Vec<Vec<f64>> = matrix.to_vec();
        let mut inv: Vec<Vec<f64>> = (0..n)
            .map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect())
            .collect();
        for col in 0..n {
            let pivot = (col..n).max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))?;
            if a[pivot][col].abs() < 1e-300 {
                return None;
            }
            a.swap(col, pivot);
            inv.swap(col, pivot);
            let scale = a[col][col];
            for k in 0..n {
                a[col][k] /= scale;
                inv[col][k] /= scale;
            }
            for row in 0..n {
                if row == col {
                    continue;
                }
                let factor = a[row][col];
                if factor == 0.0 {
                    continue;
                }
                for k in 0..n {
                    a[row][k] -= factor * a[col][k];
                    inv[row][k] -= factor * inv[col][k];
                }
            }
        }
        if inv.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        Some(inv)
    }

    /// The flat elimination, which skips the columns already reduced, gives
    /// the full-width one's inverse bit for bit: on dense matrices of every
    /// size up to fifty, on a calibration-shaped lower-triangular one, and on
    /// matrices that need a row exchange at every column.
    #[test]
    fn the_flat_inverse_is_the_row_by_row_one() {
        // A fixed linear congruential stream: no dependency, same every run.
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            f64::from(u32::try_from(state >> 40).expect("24 bits")) / f64::from(1_u32 << 24) - 0.5
        };
        let mut cases: Vec<Vec<Vec<f64>>> = Vec::new();
        for n in 0..=50 {
            cases.push((0..n).map(|_| (0..n).map(|_| next()).collect()).collect());
        }
        cases.push(
            (0..40)
                .map(|i| {
                    (0..40)
                        .map(|j| if j <= i { 1.0 + next() } else { 0.0 })
                        .collect()
                })
                .collect(),
        );
        cases.push(
            (0..12)
                .map(|i| {
                    (0..12)
                        .map(|j| {
                            if i + j == 11 {
                                3.0 + next()
                            } else {
                                0.01 * next()
                            }
                        })
                        .collect()
                })
                .collect(),
        );
        for matrix in &cases {
            let flat = inverse(matrix);
            let rows = inverse_by_rows(matrix);
            let bits = |m: &Option<Vec<Vec<f64>>>| {
                m.as_ref()
                    .map(|m| m.iter().flatten().map(|v| v.to_bits()).collect::<Vec<_>>())
            };
            assert_eq!(bits(&flat), bits(&rows), "{} square", matrix.len());
        }
    }

    /// A singular matrix has no inverse, and that is reported rather than
    /// producing infinities.
    #[test]
    fn a_singular_matrix_is_refused() {
        let a = vec![vec![1.0, 2.0], vec![2.0, 4.0]];
        assert!(inverse(&a).is_none());
    }

    /// Reject non-finite entries before pivot selection. A NaN can pass the
    /// small-pivot check and propagate through the inverse.
    #[test]
    fn a_matrix_with_a_nan_is_refused() {
        let on_the_diagonal = vec![vec![f64::NAN, 0.0], vec![0.0, 1.0]];
        assert!(inverse(&on_the_diagonal).is_none());
        let off_the_pivot_column = vec![vec![1.0, f64::NAN], vec![0.0, 1.0]];
        assert!(inverse(&off_the_pivot_column).is_none());
        let infinite = vec![vec![f64::INFINITY, 0.0], vec![0.0, 1.0]];
        assert!(inverse(&infinite).is_none());
    }

    /// A linear least-squares problem is solved in one step, exactly: with a
    /// constant Jacobian, Gauss-Newton is the normal-equations solution and
    /// the damping only slows it.
    #[test]
    fn a_linear_problem_converges_to_its_least_squares_solution() {
        // Fit `y = a + b·x` to four points on an exact line.
        let xs = [0.0_f64, 1.0, 2.0, 3.0];
        let ys = [1.0_f64, 3.0, 5.0, 7.0]; // a = 1, b = 2
        let fit = levenberg_marquardt(
            &[0.0, 0.0],
            |p| {
                let r: Vec<f64> = xs
                    .iter()
                    .zip(&ys)
                    .map(|(x, y)| p[0] + p[1] * x - y)
                    .collect();
                let j: Vec<Vec<f64>> = xs.iter().map(|x| vec![1.0, *x]).collect();
                (r, j)
            },
            SolveTolerance::default(),
            FIT_ITERATION_CAP,
        )
        .expect("a line fits a line");
        assert!((fit.params[0] - 1.0).abs() < 1e-8, "{:?}", fit.params);
        assert!((fit.params[1] - 2.0).abs() < 1e-8, "{:?}", fit.params);
        assert!(fit.residual < 1e-8);
    }

    /// A non-linear problem from a poor start still converges — the damping is
    /// what makes that true, and a bare Gauss-Newton here would diverge.
    #[test]
    fn a_nonlinear_problem_converges_from_a_poor_start() {
        // Fit `y = exp(a·x)` at a = 0.7, starting far away.
        let xs = [0.0_f64, 0.5, 1.0, 1.5, 2.0];
        let target: Vec<f64> = xs.iter().map(|x| (0.7 * x).exp()).collect();
        let fit = levenberg_marquardt(
            &[-2.0],
            |p| {
                let r: Vec<f64> = xs
                    .iter()
                    .zip(&target)
                    .map(|(x, t)| (p[0] * x).exp() - t)
                    .collect();
                let j: Vec<Vec<f64>> = xs.iter().map(|x| vec![x * (p[0] * x).exp()]).collect();
                (r, j)
            },
            SolveTolerance::default(),
            FIT_ITERATION_CAP,
        )
        .expect("converges");
        assert!((fit.params[0] - 0.7).abs() < 1e-6, "{:?}", fit.params);
    }

    /// **A non-linear fit with a genuine non-zero minimum still terminates.**
    ///
    /// This is the case that stalls if convergence is only tested after a step
    /// that *improves*: at the minimum nothing improves, so the loop keeps
    /// raising its damping until the iteration cap and reports a converged fit
    /// as a failure. The linear test above does not catch it — a linear
    /// problem lands on its optimum in one step, so the improvement test
    /// happens to pass on the way there.
    #[test]
    fn a_nonlinear_fit_terminates_at_a_non_zero_minimum() {
        // `y = a·exp(b·x)` against points no such curve passes through.
        let xs = [0.0_f64, 0.5, 1.0, 1.5, 2.0, 2.5];
        let ys = [1.0_f64, 1.6, 2.1, 3.4, 4.2, 6.8];
        let fit = levenberg_marquardt(
            &[1.0, 0.5],
            |p| {
                let r: Vec<f64> = xs
                    .iter()
                    .zip(&ys)
                    .map(|(x, y)| p[0] * (p[1] * x).exp() - y)
                    .collect();
                let j: Vec<Vec<f64>> = xs
                    .iter()
                    .map(|x| vec![(p[1] * x).exp(), p[0] * x * (p[1] * x).exp()])
                    .collect();
                (r, j)
            },
            SolveTolerance::default(),
            FIT_ITERATION_CAP,
        )
        .expect("a non-zero minimum is still a converged fit");
        assert!(
            fit.residual > 1e-3,
            "these points are not on any such curve"
        );
        assert!(
            fit.residual < 1.0,
            "but the fit should be a good one: {}",
            fit.residual
        );
        assert!(fit.params.iter().all(|v| v.is_finite()));
    }

    /// An overdetermined problem with no exact solution converges to the least
    /// squares one, with a non-zero residual that is reported.
    #[test]
    fn an_overdetermined_problem_reports_its_residual() {
        // Three points not on any line.
        let xs = [0.0_f64, 1.0, 2.0];
        let ys = [0.0_f64, 1.0, 3.0];
        let fit = levenberg_marquardt(
            &[0.0, 0.0],
            |p| {
                let r: Vec<f64> = xs
                    .iter()
                    .zip(&ys)
                    .map(|(x, y)| p[0] + p[1] * x - y)
                    .collect();
                let j: Vec<Vec<f64>> = xs.iter().map(|x| vec![1.0, *x]).collect();
                (r, j)
            },
            SolveTolerance::default(),
            FIT_ITERATION_CAP,
        )
        .expect("converges");
        // The least-squares line through (0,0),(1,1),(2,3): slope 1.5,
        // intercept −1/6.
        assert!((fit.params[1] - 1.5).abs() < 1e-6, "{:?}", fit.params);
        assert!((fit.params[0] + 1.0 / 6.0).abs() < 1e-6, "{:?}", fit.params);
        assert!(fit.residual > 0.0, "an inexact fit has a residual");
    }

    /// A NaN Jacobian makes every step NaN; that is a failed fit, never a
    /// converged one at the starting parameters.
    #[test]
    fn a_nan_step_is_never_convergence() {
        let out = levenberg_marquardt(
            &[5.0],
            |p| (vec![p[0] - 1.0], vec![vec![f64::NAN]]),
            SolveTolerance::default(),
            50,
        );
        assert!(out.is_err(), "{out:?}");
        let out = levenberg_marquardt(
            &[5.0],
            |_| (vec![f64::NAN], vec![vec![1.0]]),
            SolveTolerance::default(),
            50,
        );
        assert!(out.is_err(), "{out:?}");
    }
}
