//! Shared Python argument extraction and spelling conversions.

use crate::stores::PyRateVolSurface;
use helixrs::Selector;
use helixrs::curves::interp::Interpolation;
use helixrs::market::context::CollateralSpec;
use helixrs::market::risk::RiskAxis;
use helixrs::statics::daycounts::DayCountFraction;
use helixrs::statics::money::Currency;
use helixrs::statics::time::period::Period;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::{PyMeasure, measures, sabr, value_err};

/// Spot FX quotes as `with_fx_rates` takes them: a mapping of pair to rate,
/// in the mapping's own order, or `(base, quote, rate)` triples.
pub(crate) enum FxQuotes {
    /// `{"EUR/USD": 1.0850}`, each pair as it is spelled.
    ByPair(Vec<(String, f64)>),
    /// `[("EUR", "USD", 1.0850)]`.
    Triples(Vec<(String, String, f64)>),
}

impl<'py> FromPyObject<'_, 'py> for FxQuotes {
    type Error = PyErr;

    fn extract(quotes: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        match quotes.cast::<pyo3::types::PyDict>() {
            Ok(by_pair) => by_pair
                .iter()
                .map(|(pair, rate)| Ok((pair.extract()?, rate.extract()?)))
                .collect::<PyResult<_>>()
                .map(Self::ByPair),
            Err(_) => quotes.extract().map(Self::Triples),
        }
    }
}

impl From<Vec<(String, String, f64)>> for FxQuotes {
    fn from(triples: Vec<(String, String, f64)>) -> Self {
        Self::Triples(triples)
    }
}

/// `surface` as the class `id`'s kind takes, or a `TypeError` naming that
/// class and the one given.
pub(crate) fn surface_taken<'py, T: pyo3::PyClass>(
    surface: &Bound<'py, PyAny>,
    id: &str,
    class: &str,
) -> PyResult<Bound<'py, T>> {
    surface.cast::<T>().cloned().map_err(|_| {
        let given = surface
            .get_type()
            .name()
            .map_or_else(|_| "object".to_owned(), |name| name.to_string());
        pyo3::exceptions::PyTypeError::new_err(format!("{id} takes {class}, not a {given}"))
    })
}

/// The requests a `measures` argument states: one measure alone, or any
/// iterable of them.
pub(crate) fn report_requests(
    measures: &Bound<'_, PyAny>,
) -> PyResult<Vec<helixrs::trading::Request>> {
    // One measure is a report of one: a string is itself iterable, so it
    // is read as a spelling before anything is iterated.
    let alone = measures.is_instance_of::<pyo3::types::PyString>()
        || measures.is_instance_of::<measures::PyPreset>()
        || measures.is_instance_of::<PyMeasure>();
    Ok(if alone {
        vec![measures::request_of(measures)?]
    } else if let Ok(several) = measures.try_iter() {
        several
            .map(|measure| measures::request_of(&measure?))
            .collect::<PyResult<Vec<_>>>()?
    } else {
        // Neither a measure nor a list of them: the refusal a list
        // holding it would have raised, naming what was given.
        vec![measures::request_of(measures)?]
    })
}

/// A rate smile as a binder takes it: a grid or a SABR surface.
pub(crate) struct RateSmileArg(pub(crate) helixrs::RateSmile);

impl From<&PyRateVolSurface> for RateSmileArg {
    fn from(grid: &PyRateVolSurface) -> Self {
        Self(grid.inner.clone().into())
    }
}

impl From<&sabr::PySabrVolSurface> for RateSmileArg {
    fn from(surface: &sabr::PySabrVolSurface) -> Self {
        Self(surface.inner.clone().into())
    }
}

impl<'py> FromPyObject<'_, 'py> for RateSmileArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(grid) = ob.cast::<PyRateVolSurface>() {
            return Ok(Self(grid.get().inner.clone().into()));
        }
        if let Ok(sabr) = ob.cast::<sabr::PySabrVolSurface>() {
            return Ok(Self(sabr.get().inner.clone().into()));
        }
        Err(PyValueError::new_err(
            "a rate smile is a RateVolSurface or a SabrVolSurface",
        ))
    }
}

pub(crate) fn currency(code: &str) -> PyResult<Currency> {
    code.parse().map_err(value_err)
}

/// The currency a `collateral=` argument names: collateral is always a
/// currency code, never an index or a discount key.
pub(crate) fn collateral(code: &str) -> PyResult<Currency> {
    helixrs::statics::collateral::collateral_currency(code).map_err(value_err)
}

/// The discount key for `currency` under `collateral`, the currency's own
/// where `collateral` is omitted.
pub(crate) fn discount_key(currency: &str, collateral: Option<&str>) -> PyResult<CollateralSpec> {
    let ccy = self::currency(currency)?;
    Ok(match collateral {
        Some(c) => CollateralSpec::under_csa(ccy, self::collateral(c)?),
        None => CollateralSpec::Currency(ccy),
    })
}

/// A construction refusal from a product-level core error: the input never
/// reached a valuation, so it is the caller's `ValueError`, as a bad
/// currency code is.
/// A credit curve identity from its printed spelling — `ACME/SeniorUnSec/XR14/USD`
/// or `CDX.NA.IG.45v1`. A refusal is the core's, raised as `ValueError` as
/// every malformed caller input is.
pub(crate) fn credit_id(spelling: &str) -> PyResult<helixrs::CreditCurveId> {
    spelling.parse().map_err(value_err)
}

/// A credit index identity from its printed spelling — `CDX.NA.IG.45v1`.
pub(crate) fn credit_index_id(spelling: &str) -> PyResult<helixrs::CreditIndexId> {
    spelling.parse().map_err(value_err)
}

/// A selector by the core's own spellings: an axis name, a curve, or
/// `fx(BASE/QUOTE)` — parsed by the core, which owns the vocabulary.
pub(crate) fn selector(name: &str) -> PyResult<Selector> {
    name.parse::<Selector>().map_err(value_err)
}

pub(crate) fn axis_name(axis: Option<RiskAxis>) -> Option<String> {
    axis.map(|a| a.to_string())
}

pub(crate) fn parse_day_count(name: &str) -> PyResult<DayCountFraction> {
    name.parse().map_err(value_err)
}

impl crate::vocab::Crossing for Interpolation {
    type Py = PyInterpolation;
    const LABEL: &'static str = "an interpolation scheme";
    const CLASS: &'static str = "Interpolation";
    fn from_class(value: PyInterpolation) -> PyResult<Self> {
        Ok(value.inner)
    }
    /// A parameter-free scheme by its code. A scheme that carries values is
    /// refused naming the constructor that takes them: a spelling has nowhere
    /// to state a tension.
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        let inner = Interpolation::from_code(spelling).map_err(value_err)?;
        match inner {
            Interpolation::TensionSpline { .. } => Err(PyValueError::new_err(
                "tension_spline carries a tension; build it as Interpolation.tension_spline(sigma)",
            )),
            Interpolation::ClampedCubic { .. } => Err(PyValueError::new_err(
                "clamped_cubic carries end slopes; build it as Interpolation.clamped_cubic(left, right)",
            )),
            Interpolation::AnchoredLinearZero { .. } => Err(PyValueError::new_err(
                "anchored_linear_zero carries an anchor rate; build it as \
                 Interpolation.anchored_linear_zero(anchor)",
            )),
            _ => Ok(inner),
        }
    }
}

/// The scheme a discount curve reads between its pillars, as a value that
/// carries its parameters: one member per parameter-free scheme, and
/// `tension_spline(sigma)` / `clamped_cubic(left, right)` for the two that
/// take them. A string code is accepted beside it wherever a scheme is named.
#[pyclass(
    name = "Interpolation",
    frozen,
    eq,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PyInterpolation {
    inner: Interpolation,
}

impl From<Interpolation> for PyInterpolation {
    fn from(inner: Interpolation) -> Self {
        Self { inner }
    }
}

/// A scheme prints as its code, as `str()` does in Python.
impl std::fmt::Display for PyInterpolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.inner.code())
    }
}

impl PyInterpolation {
    /// The member's spelling, for a scheme a member names.
    fn member(self) -> Option<&'static str> {
        Some(match self.inner {
            Interpolation::LogLinear => "LogLinear",
            Interpolation::BackwardFlat => "BackwardFlat",
            Interpolation::ForwardFlat => "ForwardFlat",
            Interpolation::LinearZero => "LinearZero",
            Interpolation::NaturalCubic => "NaturalCubic",
            Interpolation::NotAKnotCubic => "NotAKnotCubic",
            Interpolation::MonotoneConvex => "MonotoneConvex",
            Interpolation::MonotoneCubic => "MonotoneCubic",
            Interpolation::Akima => "Akima",
            Interpolation::Kruger => "Kruger",
            Interpolation::MonotonicNaturalCubic => "MonotonicNaturalCubic",
            Interpolation::KrugerZero => "KrugerZero",
            _ => return None,
        })
    }
}

#[pymethods]
impl PyInterpolation {
    /// A parameter-free scheme from its code. The two schemes that carry
    /// parameters are built by `tension_spline` and `clamped_cubic`.
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        <Interpolation as crate::vocab::Crossing>::from_spelling(spelling)
            .map(|inner| Self { inner })
    }

    /// Every parameter-free scheme, in the core's declaration order. The
    /// schemes that carry values are built by their constructors.
    #[staticmethod]
    fn members() -> Vec<Self> {
        Interpolation::ALL
            .iter()
            .copied()
            .map(|inner| Self { inner })
            .filter(|scheme| scheme.member().is_some())
            .collect()
    }

    /// The scheme a spelling names — any code the core's parser takes — or
    /// `ValueError` listing the accepted spellings.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::new(spelling)
    }

    /// A tension spline with tension `sigma`.
    #[staticmethod]
    fn tension_spline(sigma: f64) -> Self {
        Self {
            inner: Interpolation::TensionSpline { sigma },
        }
    }

    /// A clamped cubic with the end slopes `left` and `right`.
    #[staticmethod]
    fn clamped_cubic(left: f64, right: f64) -> Self {
        Self {
            inner: Interpolation::ClampedCubic { left, right },
        }
    }

    /// Linear in the zero rate, from the continuously compounded rate `anchor`
    /// at the reference date (on ACT/365 fixed time).
    #[staticmethod]
    fn anchored_linear_zero(anchor: f64) -> Self {
        Self {
            inner: Interpolation::AnchoredLinearZero { anchor },
        }
    }

    /// Equal schemes hash alike: the code, and the bits of any value carried.
    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.inner.code().hash(&mut hasher);
        // `+ 0.0` folds a negative zero onto zero, which compare equal.
        let mut carry = |x: f64| (x + 0.0).to_bits().hash(&mut hasher);
        match self.inner {
            Interpolation::TensionSpline { sigma } => carry(sigma),
            Interpolation::ClampedCubic { left, right } => {
                carry(left);
                carry(right);
            }
            Interpolation::AnchoredLinearZero { anchor } => carry(anchor),
            _ => {}
        }
        hasher.finish()
    }

    /// The scheme's code, as `DiscountCurve.interpolation()` reads it back.
    fn code(&self) -> &'static str {
        self.inner.code()
    }

    /// The log discount factor this scheme reads at `tau` from knots at
    /// `taus` (year fractions, positive and strictly increasing) with log
    /// discount factors `ys`, the anchor `(0, 0)` implicit and the forward
    /// held flat past the last knot — what a `DiscountCurve` under this
    /// scheme reads. Malformed knots raise `ValueError` naming the defect.
    fn read_log_df(&self, taus: Vec<f64>, ys: Vec<f64>, tau: f64) -> PyResult<f64> {
        self.inner.read_log_df(&taus, &ys, tau).map_err(value_err)
    }

    fn __str__(&self) -> &'static str {
        self.inner.code()
    }

    /// Formats as its spelling does, so an f-string can pad it.
    fn __format__(&self, py: Python<'_>, spec: &str) -> PyResult<String> {
        crate::vocab::format_spelling(py, self.__str__(), spec)
    }

    fn __repr__(&self) -> String {
        match (self.member(), self.inner) {
            (Some(name), _) => format!("Interpolation.{name}"),
            (None, Interpolation::TensionSpline { sigma }) => {
                format!("Interpolation.tension_spline({sigma:?})")
            }
            (None, Interpolation::ClampedCubic { left, right }) => {
                format!("Interpolation.clamped_cubic({left:?}, {right:?})")
            }
            (None, Interpolation::AnchoredLinearZero { anchor }) => {
                format!("Interpolation.anchored_linear_zero({anchor:?})")
            }
            (None, other) => format!("Interpolation({:?})", other.code()),
        }
    }

    #[classattr]
    #[pyo3(name = "LogLinear")]
    fn log_linear() -> Self {
        Self {
            inner: Interpolation::LogLinear,
        }
    }
    #[classattr]
    #[pyo3(name = "BackwardFlat")]
    fn backward_flat() -> Self {
        Self {
            inner: Interpolation::BackwardFlat,
        }
    }
    #[classattr]
    #[pyo3(name = "ForwardFlat")]
    fn forward_flat() -> Self {
        Self {
            inner: Interpolation::ForwardFlat,
        }
    }
    #[classattr]
    #[pyo3(name = "LinearZero")]
    fn linear_zero() -> Self {
        Self {
            inner: Interpolation::LinearZero,
        }
    }
    #[classattr]
    #[pyo3(name = "NaturalCubic")]
    fn natural_cubic() -> Self {
        Self {
            inner: Interpolation::NaturalCubic,
        }
    }
    #[classattr]
    #[pyo3(name = "NotAKnotCubic")]
    fn not_a_knot_cubic() -> Self {
        Self {
            inner: Interpolation::NotAKnotCubic,
        }
    }
    #[classattr]
    #[pyo3(name = "MonotoneConvex")]
    fn monotone_convex() -> Self {
        Self {
            inner: Interpolation::MonotoneConvex,
        }
    }
    #[classattr]
    #[pyo3(name = "MonotoneCubic")]
    fn monotone_cubic() -> Self {
        Self {
            inner: Interpolation::MonotoneCubic,
        }
    }
    #[classattr]
    #[pyo3(name = "Akima")]
    fn akima() -> Self {
        Self {
            inner: Interpolation::Akima,
        }
    }
    #[classattr]
    #[pyo3(name = "MonotonicNaturalCubic")]
    fn monotonic_natural_cubic() -> Self {
        Self {
            inner: Interpolation::MonotonicNaturalCubic,
        }
    }
    #[classattr]
    #[pyo3(name = "KrugerZero")]
    fn kruger_zero() -> Self {
        Self {
            inner: Interpolation::KrugerZero,
        }
    }
    #[classattr]
    #[pyo3(name = "Kruger")]
    fn kruger() -> Self {
        Self {
            inner: Interpolation::Kruger,
        }
    }
}

pub(crate) fn parse_period(name: &str) -> PyResult<Period> {
    name.parse().map_err(value_err)
}
