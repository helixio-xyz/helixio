//! Evaluate captured expressions with the core's matrix and curvature kernels.
use super::{capture, finite, number, to_python};
use helixrs::qad::{self, DerivativeError, DerivativeMatrix, Evaluator};
use pyo3::{
    exceptions::{PyRuntimeError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyList, PyTuple},
};

fn vector(arg: &Bound<'_, PyAny>, name: &str) -> PyResult<Vec<f64>> {
    if !arg.is_instance_of::<PyTuple>() && !arg.is_instance_of::<PyList>() {
        return Err(PyTypeError::new_err(format!(
            "{name} must be a list or tuple"
        )));
    }
    arg.try_iter()?
        .enumerate()
        .map(|(i, item)| number(&item?, &format!("{name}[{i}]")))
        .collect()
}
fn inputs(x: &Bound<'_, PyAny>, v: &Bound<'_, PyAny>) -> PyResult<(Vec<f64>, Vec<f64>)> {
    let x = vector(x, "x")?;
    let v = vector(v, "direction")?;
    if v.len() != x.len() {
        return Err(PyValueError::new_err(format!(
            "direction expected length {}, got {}",
            x.len(),
            v.len()
        )));
    }
    Ok((x, v))
}
fn error(err: DerivativeError) -> PyErr {
    match err {
        DerivativeError::Occupied => {
            PyRuntimeError::new_err("A reverse recording is already active on this thread")
        }
        _ => PyValueError::new_err(err.to_string()),
    }
}
fn check(values: &[f64], name: &str) -> PyResult<()> {
    if let Some(i) = values.iter().position(|x| !x.is_finite()) {
        return Err(PyValueError::new_err(format!(
            "{name} entry {i} is not finite"
        )));
    }
    Ok(())
}
fn rows(matrix: DerivativeMatrix, name: &str) -> PyResult<Vec<Vec<f64>>> {
    check(matrix.entries(), name)?;
    let (m, n) = matrix.shape();
    Ok((0..m)
        .map(|i| matrix.entries()[i * n..(i + 1) * n].to_vec())
        .collect())
}
/// Return the scalar value and gradient in input order from one callback on a tuple.
#[pyfunction]
fn value_and_gradient(f: &Bound<'_, PyAny>, x: &Bound<'_, PyAny>) -> PyResult<(f64, Vec<f64>)> {
    let x = vector(x, "x")?;
    let (g, _) = capture(f, &x, false, false)?;
    let (y, grad) = f
        .py()
        .detach(|| qad::pullback(&x, 1, &[1.], |a| g.evaluate(a)))
        .map_err(error)?;
    check(&grad, "gradient")?;
    Ok((finite(y[0], "value")?, grad))
}
/// Return the gradient of scalar f in the order of x. The callback receives a tuple.
#[pyfunction]
fn gradient(f: &Bound<'_, PyAny>, x: &Bound<'_, PyAny>) -> PyResult<Vec<f64>> {
    Ok(value_and_gradient(f, x)?.1)
}
/// Return the Jacobian of a list or tuple of outputs. Each row follows input order.
#[pyfunction]
fn jacobian(f: &Bound<'_, PyAny>, x: &Bound<'_, PyAny>) -> PyResult<Vec<Vec<f64>>> {
    let x = vector(x, "x")?;
    let (g, sequence) = capture(f, &x, false, true)?;
    if !sequence {
        return Err(PyTypeError::new_err(
            "jacobian expects a list or tuple of outputs",
        ));
    }
    let (_, matrix) = f
        .py()
        .detach(|| qad::jacobian(&x, g.outputs.len(), &g))
        .map_err(error)?;
    rows(matrix, "jacobian")
}
/// Return Jv directly, as a float for scalar output or a list for vector output.
#[pyfunction]
fn directional_derivative(
    f: &Bound<'_, PyAny>,
    x: &Bound<'_, PyAny>,
    v: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let (x, v) = inputs(x, v)?;
    let (g, sequence) = capture(f, &x, false, true)?;
    let (_, d) = f
        .py()
        .detach(|| qad::directional_derivative(&x, &v, |a| g.evaluate(a)))
        .map_err(error)?;
    check(&d, "directional_derivative")?;
    if sequence {
        to_python(f.py(), d)
    } else {
        to_python(f.py(), d[0])
    }
}
/// Return unscaled second derivatives of a twice differentiable scalar formula in input order.
#[pyfunction]
fn hessian(f: &Bound<'_, PyAny>, x: &Bound<'_, PyAny>) -> PyResult<Vec<Vec<f64>>> {
    let x = vector(x, "x")?;
    let (g, _) = capture(f, &x, false, false)?;
    let result = f
        .py()
        .detach(|| qad::hessian(&x, |a| g.evaluate(a)[0]))
        .map_err(error)?;
    rows(result.second, "hessian")
}
/// Return the Hessian times v without allocating the dense Hessian.
#[pyfunction]
fn hessian_vector_product(
    f: &Bound<'_, PyAny>,
    x: &Bound<'_, PyAny>,
    v: &Bound<'_, PyAny>,
) -> PyResult<Vec<f64>> {
    let (x, v) = inputs(x, v)?;
    let (g, _) = capture(f, &x, false, false)?;
    let result = f
        .py()
        .detach(|| qad::hessian_vector_product(&x, &v, |a| g.evaluate(a)[0]))
        .map_err(error)?;
    check(&result.second, "hessian_vector_product")?;
    Ok(result.second)
}
pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(gradient, m)?)?;
    m.add_function(wrap_pyfunction!(value_and_gradient, m)?)?;
    m.add_function(wrap_pyfunction!(jacobian, m)?)?;
    m.add_function(wrap_pyfunction!(directional_derivative, m)?)?;
    m.add_function(wrap_pyfunction!(hessian, m)?)?;
    m.add_function(wrap_pyfunction!(hessian_vector_product, m)?)?;
    Ok(())
}
