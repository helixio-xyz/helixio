//! Derivatives of deterministic functions. Rows are outputs, columns are inputs.
//! Choose explicit closures for a single mode, or implement [Evaluator] for dispatch.
//!
//! ```
//! use helixrs::qad::jacobian_reverse;
//! let (values, j) = jacobian_reverse(&[2.,3.],2,|x|vec![x[0]*x[1],x[0]])?;
//! assert_eq!(values,[6.,2.]);
//! assert_eq!(j.entries(),[3.,2.,1.,0.]);
//! # Ok::<(),helixrs::qad::DerivativeError>(())
//! ```
use super::{Adjoint, FirstOrderForward, MultiDirectionForward, Real, Tape};
use std::fmt;

const WIDTH: usize = 8;
/// Invalid requests are rejected before publishing any derivative.
#[derive(Debug, PartialEq, Eq)]
pub enum DerivativeError {
    /// Wrong input seed, output weight or evaluation width.
    Dimension {
        /// Quantity whose length was checked.
        what: &'static str,
        /// Required width.
        expected: usize,
        /// Supplied width.
        actual: usize,
    },
    /// Requested storage exceeds representable or available capacity.
    Capacity,
    /// A second recording cannot be opened on this thread.
    Occupied,
}
impl fmt::Display for DerivativeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "QAD derivative request failed: {self:?}")
    }
}
impl std::error::Error for DerivativeError {}
use DerivativeError as Error;
pub(super) fn width(what: &'static str, expected: usize, actual: usize) -> Result<(), Error> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::Dimension {
            what,
            expected,
            actual,
        })
    }
}
/// Dense row-major derivative matrix retaining the shape of empty axes.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivativeMatrix {
    rows: usize,
    cols: usize,
    data: Vec<f64>,
}
impl DerivativeMatrix {
    pub(super) fn zeros(rows: usize, cols: usize) -> Result<Self, Error> {
        let len = rows.checked_mul(cols).ok_or(Error::Capacity)?;
        let mut data = Vec::new();
        data.try_reserve_exact(len).map_err(|_| Error::Capacity)?;
        data.resize(len, 0.);
        Ok(Self { rows, cols, data })
    }
    /// Number of outputs and number of inputs.
    pub fn shape(&self) -> (usize, usize) {
        (self.rows, self.cols)
    }
    /// Entries in row order.
    pub fn entries(&self) -> &[f64] {
        &self.data
    }
    pub(super) fn put(&mut self, i: usize, j: usize, x: f64) {
        self.data[i * self.cols + j] = x;
    }
}
/// A repeatable vector function with the same output order in all modes.
pub trait Evaluator {
    /// Compute the outputs from an immutable slice of independent inputs.
    fn evaluate<R: Real<Value = f64> + Copy>(&self, x: &[R]) -> Vec<R>;
}
/// Evaluate f and its directional derivative Jv in one forward pass.
pub fn directional_derivative(
    x: &[f64],
    v: &[f64],
    f: impl FnOnce(&[FirstOrderForward<f64>]) -> Vec<FirstOrderForward<f64>>,
) -> Result<(Vec<f64>, Vec<f64>), Error> {
    width("direction", x.len(), v.len())?;
    let inputs: Vec<_> = x
        .iter()
        .zip(v)
        .map(|(&a, &b)| FirstOrderForward::with_derivative(a, b))
        .collect();
    Ok(f(&inputs)
        .iter()
        .map(|a| (a.value(), a.first_derivative()))
        .unzip())
}
/// Evaluate f and its Jacobian, batching eight input columns per pass.
/// Even an empty axis runs once to verify the output width.
pub fn jacobian_forward(
    x: &[f64],
    m: usize,
    f: impl Fn(&[MultiDirectionForward<f64, WIDTH>]) -> Vec<MultiDirectionForward<f64, WIDTH>>,
) -> Result<(Vec<f64>, DerivativeMatrix), Error> {
    let n = x.len();
    let mut matrix = DerivativeMatrix::zeros(m, n)?;
    let mut values = Vec::new();
    for start in (0..if m == 0 { 1 } else { n.max(1) }).step_by(WIDTH) {
        let inputs: Vec<_> = x
            .iter()
            .enumerate()
            .map(|(i, &a)| {
                if (start..start + WIDTH).contains(&i) {
                    MultiDirectionForward::variable(a, i - start)
                } else {
                    MultiDirectionForward::constant(a)
                }
            })
            .collect();
        let y = f(&inputs);
        width("outputs", m, y.len())?;
        if start == 0 {
            values.extend(y.iter().map(MultiDirectionForward::value));
        }
        for (i, z) in y.iter().enumerate() {
            for j in start..n.min(start + WIDTH) {
                matrix.put(i, j, z.first_derivatives()[j - start]);
            }
        }
    }
    Ok((values, matrix))
}
type A = Adjoint<f64>;
fn reverse<R>(
    x: &[f64],
    m: usize,
    f: impl FnOnce(&[A]) -> Vec<A>,
    read: impl FnOnce(&mut Tape<f64>, &[A], &[A]) -> R,
) -> Result<(Vec<f64>, R), Error> {
    if Tape::<f64>::get_active().is_some() {
        return Err(Error::Occupied);
    }
    let mut tape = Tape::empty();
    let _guard = tape.record();
    let inputs: Vec<_> = x
        .iter()
        .map(|&a| Adjoint::independent(a, &mut tape))
        .collect();
    let mut y = f(&inputs);
    width("outputs", m, y.len())?;
    Adjoint::ensure_recorded_all(&mut y, &mut tape);
    Ok((
        y.iter().map(Adjoint::value).collect(),
        read(&mut tape, &inputs, &y),
    ))
}
/// Evaluate f and J-transpose times w, summing weights on duplicate outputs.
pub fn pullback(
    x: &[f64],
    m: usize,
    w: &[f64],
    f: impl FnOnce(&[A]) -> Vec<A>,
) -> Result<(Vec<f64>, Vec<f64>), Error> {
    width("weights", m, w.len())?;
    reverse(x, m, f, |t, inputs, y| {
        for (out, &weight) in y.iter().zip(w) {
            out.set_adjoint(t, out.adjoint(t) + weight);
        }
        t.sweep();
        inputs.iter().map(|a| a.adjoint(t)).collect()
    })
}
/// Record once and sweep independently for each output.
pub fn jacobian_reverse(
    x: &[f64],
    m: usize,
    f: impl FnOnce(&[A]) -> Vec<A>,
) -> Result<(Vec<f64>, DerivativeMatrix), Error> {
    let mut matrix = DerivativeMatrix::zeros(m, x.len())?;
    reverse(x, m, f, |t, inputs, y| {
        for (i, out) in y.iter().enumerate() {
            t.clear_adjoints();
            out.set_adjoint(t, 1.);
            t.sweep();
            for (j, a) in inputs.iter().enumerate() {
                matrix.put(i, j, a.adjoint(t));
            }
        }
        matrix
    })
}
/// Use forward batches when their count fits the number of rows or a tape is busy.
pub fn jacobian(
    x: &[f64],
    m: usize,
    f: &impl Evaluator,
) -> Result<(Vec<f64>, DerivativeMatrix), Error> {
    if Tape::<f64>::get_active().is_some() || x.len().div_ceil(WIDTH) <= m {
        jacobian_forward(x, m, |a| f.evaluate(a))
    } else {
        jacobian_reverse(x, m, |a| f.evaluate(a))
    }
}
