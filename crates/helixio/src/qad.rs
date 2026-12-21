//! Capture one Python execution, then replay owned numeric expressions in Rust.
//! The thread-local builder is never borrowed across a Python call. Handles
//! retain only a unique identity and node index, never the graph or the tape.
mod graph;
mod vector;
use crate::to_python;
use graph::{Binary, Builder, Graph, Node, Unary};
use helixrs::qad::{Evaluator, FirstOrderForward, SecondOrderForward};
use pyo3::{
    basic::CompareOp,
    exceptions::{PyRuntimeError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyFloat, PyInt, PyList, PyTuple},
};
use std::{cell::RefCell, sync::Arc};

thread_local! {
    static ACTIVE: RefCell<Option<(Arc<()>,Builder)>> = const {RefCell::new(None)};
}
struct Scope(Arc<()>);
impl Scope {
    fn start(x: &[f64]) -> PyResult<Self> {
        ACTIVE.with_borrow_mut(|slot| {
            if slot.is_some() {
                return Err(PyRuntimeError::new_err(
                    "Nested QAD evaluation is unsupported",
                ));
            }
            let id = Arc::new(());
            *slot = Some((id.clone(), Builder::new(x)));
            Ok(Self(id))
        })
    }
    fn operand(&self, index: usize) -> QadScalar {
        QadScalar {
            id: self.0.clone(),
            index,
        }
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with_borrow_mut(|s| *s = None);
    }
}

fn finite(x: f64, name: &str) -> PyResult<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(PyValueError::new_err(format!("{name} must be finite")))
    }
}
fn number(x: &Bound<'_, PyAny>, name: &str) -> PyResult<f64> {
    if !x.is_exact_instance_of::<PyFloat>() && !x.is_exact_instance_of::<PyInt>() {
        return Err(PyTypeError::new_err(format!(
            "{name} must be an int or float"
        )));
    }
    finite(
        x.extract::<f64>()
            .map_err(|_| PyValueError::new_err(format!("{name} exceeds float range")))?,
        name,
    )
}
fn domain(name: &str) -> PyErr {
    PyValueError::new_err(format!("{name} is outside its finite real domain"))
}

/// A differentiable operand supplied by QAD, valid only during this callback.
#[pyclass(frozen, module = "helixio.qad")]
struct QadScalar {
    id: Arc<()>,
    index: usize,
}
impl QadScalar {
    fn access<T>(&self, f: impl FnOnce(&mut Builder) -> PyResult<T>) -> PyResult<T> {
        ACTIVE.with_borrow_mut(|s| {
            let (_, b) = s
                .as_mut()
                .filter(|(id, _)| Arc::ptr_eq(id, &self.id))
                .ok_or_else(|| {
                    PyRuntimeError::new_err(
                        "QAD operand is expired or belongs to another evaluation or thread",
                    )
                })?;
            f(b)
        })
    }
    fn value(&self) -> PyResult<f64> {
        self.access(|b| Ok(b.value(self.index)))
    }
    fn record(&self, node: Node, name: &str) -> PyResult<Self> {
        let index = self.access(|b| b.append(node).ok_or_else(|| domain(name)))?;
        Ok(Self {
            id: self.id.clone(),
            index,
        })
    }
    fn index_of(&self, x: &Bound<'_, PyAny>, name: &str) -> PyResult<usize> {
        if let Ok(active) = x.cast::<Self>() {
            let item = active.get();
            item.value()?;
            Ok(item.index)
        } else {
            Ok(self.record(Node::Constant(number(x, name)?), name)?.index)
        }
    }
    fn unary(&self, op: Unary, name: &str) -> PyResult<Self> {
        check_domain(op, self.value()?, name)?;
        self.record(Node::Unary(op, self.index), name)
    }
    fn binary(&self, x: &Bound<'_, PyAny>, op: Binary, reverse: bool) -> PyResult<Self> {
        self.value()?;
        let other = self.index_of(x, "operand")?;
        let (a, b) = if reverse {
            (other, self.index)
        } else {
            (self.index, other)
        };
        if matches!(op, Binary::Power) && self.access(|g| Ok(g.value(a)))? <= 0. {
            return Err(domain("real power requires a positive base"));
        }
        let name = match op {
            Binary::Add => "addition",
            Binary::Sub => "subtraction",
            Binary::Mul => "multiplication",
            Binary::Div => "division",
            Binary::Power => "power",
        };
        self.record(Node::Binary(op, a, b), name)
    }
}
#[pymethods]
impl QadScalar {
    fn __repr__(&self) -> String {
        self.value().map_or_else(
            |_| "QadScalar(expired)".to_owned(),
            |v| format!("QadScalar({v:?})"),
        )
    }
    fn __pos__(&self) -> PyResult<Self> {
        self.value()?;
        Ok(Self {
            id: self.id.clone(),
            index: self.index,
        })
    }
    fn __neg__(&self) -> PyResult<Self> {
        self.unary(Unary::Neg, "negation")
    }
    fn __abs__(&self) -> PyResult<Self> {
        self.unary(Unary::Abs, "abs")
    }
    fn __float__(&self) -> PyResult<f64> {
        self.value()?;
        Err(PyTypeError::new_err(
            "float would discard derivatives. Use helixio.qad math functions",
        ))
    }
    fn __bool__(&self) -> PyResult<bool> {
        Ok(self.value()? != 0.)
    }
    fn __richcmp__(&self, other: &Bound<'_, PyAny>, op: CompareOp) -> PyResult<bool> {
        let a = self.value()?;
        let b = if let Ok(x) = other.cast::<Self>() {
            x.get().value()?
        } else {
            number(other, "comparison operand")?
        };
        Ok(match op {
            CompareOp::Lt => a < b,
            CompareOp::Le => a <= b,
            CompareOp::Eq => a == b,
            CompareOp::Ne => a != b,
            CompareOp::Ge => a >= b,
            CompareOp::Gt => a > b,
        })
    }
    fn __add__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Add, false)
    }
    fn __radd__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Add, true)
    }
    fn __sub__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Sub, false)
    }
    fn __rsub__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Sub, true)
    }
    fn __mul__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Mul, false)
    }
    fn __rmul__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Mul, true)
    }
    fn __truediv__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Div, false)
    }
    fn __rtruediv__(&self, x: &Bound<'_, PyAny>) -> PyResult<Self> {
        self.binary(x, Binary::Div, true)
    }
    fn __pow__(&self, x: &Bound<'_, PyAny>, modulo: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        if modulo.is_some() {
            return Err(PyTypeError::new_err("modular power is unsupported"));
        }
        if x.is_exact_instance_of::<PyInt>() {
            let k = x
                .extract::<i32>()
                .map_err(|_| PyValueError::new_err("integer exponent exceeds i32 range"))?;
            // Native derivative formulas use k-1 and k-2.
            if k < i32::MIN + 2 {
                let half = self.unary(Unary::Power(k / 2), "integer power")?;
                let rest = self.unary(Unary::Power(k - k / 2), "integer power")?;
                return self.record(
                    Node::Binary(Binary::Mul, half.index, rest.index),
                    "integer power",
                );
            }
            self.unary(Unary::Power(k), "integer power")
        } else {
            self.binary(x, Binary::Power, false)
        }
    }
    fn __rpow__(&self, x: &Bound<'_, PyAny>, modulo: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        if modulo.is_some() {
            return Err(PyTypeError::new_err("modular power is unsupported"));
        }
        self.binary(x, Binary::Power, true)
    }
}
fn check_domain(op: Unary, x: f64, name: &str) -> PyResult<()> {
    match op {
        Unary::Ln if x <= 0. => Err(domain("ln requires x > 0")),
        Unary::Sqrt if x < 0. => Err(domain("sqrt requires x >= 0")),
        Unary::Quantile if x <= 0. || x >= 1. => Err(domain(name)),
        _ => Ok(()),
    }
}
fn math(x: &Bound<'_, PyAny>, op: Unary, name: &str) -> PyResult<Py<PyAny>> {
    if let Ok(a) = x.cast::<QadScalar>() {
        return to_python(x.py(), a.get().unary(op, name)?);
    }
    let v = number(x, name)?;
    check_domain(op, v, name)?;
    to_python(x.py(), finite(op.apply(v), name)?)
}

fn capture(f: &Bound<'_, PyAny>, x: &[f64], scalar: bool, vector: bool) -> PyResult<(Graph, bool)> {
    let scope = Scope::start(x)?;
    let py = f.py();
    let result = if scalar {
        f.call1((scope.operand(0),))?
    } else {
        f.call1((PyTuple::new(py, (0..x.len()).map(|i| scope.operand(i)))?,))?
    };
    let sequence = result.is_instance_of::<PyTuple>() || result.is_instance_of::<PyList>();
    let owner = scope.operand(0);
    let outputs = if sequence {
        if !vector {
            return Err(PyTypeError::new_err("expected a scalar callback result"));
        }
        result
            .try_iter()?
            .enumerate()
            .map(|(i, y)| owner.index_of(&y?, &format!("output[{i}]")))
            .collect::<PyResult<Vec<_>>>()?
    } else {
        vec![owner.index_of(&result, "scalar output")?]
    };
    let graph = owner.access(|b| Ok(std::mem::take(b).freeze(outputs)))?;
    Ok((graph, sequence))
}

/// Return the first derivative of a scalar formula at x.
#[pyfunction]
fn derivative(f: &Bound<'_, PyAny>, x: &Bound<'_, PyAny>) -> PyResult<f64> {
    let a = number(x, "x")?;
    let (g, _) = capture(f, &[a], true, false)?;
    finite(
        g.evaluate(&[FirstOrderForward::variable(a)])[0].first_derivative(),
        "derivative",
    )
}
/// Return the unscaled second derivative of a smooth scalar formula at x.
#[pyfunction]
fn second_derivative(f: &Bound<'_, PyAny>, x: &Bound<'_, PyAny>) -> PyResult<f64> {
    let a = number(x, "x")?;
    let (g, _) = capture(f, &[a], true, false)?;
    finite(
        g.evaluate(&[SecondOrderForward::variable(a)])[0].second_derivative(),
        "second_derivative",
    )
}
/// Return the exponential, preserving active derivatives.
#[pyfunction]
fn exponential(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Exponential, "exponential")
}
/// Return the natural logarithm for positive inputs, preserving active derivatives.
#[pyfunction]
fn ln(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Ln, "ln")
}
/// Return the square root for nonnegative inputs, preserving active derivatives.
#[pyfunction]
fn sqrt(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Sqrt, "sqrt")
}
/// Return the sine in radians, preserving active derivatives.
#[pyfunction]
fn sin(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Sin, "sin")
}
/// Return the cosine in radians, preserving active derivatives.
#[pyfunction]
fn cos(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Cos, "cos")
}
/// Return the standard normal density, preserving active derivatives.
#[pyfunction]
fn normal_density(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Density, "normal_density")
}
/// Return the standard normal cumulative probability, preserving active derivatives.
#[pyfunction]
fn normal_cdf(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Cdf, "normal_cdf")
}
/// Return the standard normal quantile for a probability strictly between zero and one, preserving active derivatives.
#[pyfunction]
fn normal_quantile(x: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    math(x, Unary::Quantile, "normal_quantile")
}
pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<QadScalar>()?;
    vector::register(m)?;
    m.add_function(wrap_pyfunction!(derivative, m)?)?;
    m.add_function(wrap_pyfunction!(second_derivative, m)?)?;
    m.add_function(wrap_pyfunction!(exponential, m)?)?;
    m.add_function(wrap_pyfunction!(ln, m)?)?;
    m.add_function(wrap_pyfunction!(sqrt, m)?)?;
    m.add_function(wrap_pyfunction!(sin, m)?)?;
    m.add_function(wrap_pyfunction!(cos, m)?)?;
    m.add_function(wrap_pyfunction!(normal_density, m)?)?;
    m.add_function(wrap_pyfunction!(normal_cdf, m)?)?;
    m.add_function(wrap_pyfunction!(normal_quantile, m)?)?;
    Ok(())
}
