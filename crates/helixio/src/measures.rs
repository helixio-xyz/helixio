//! The core's named risk measures, and the scales a book reports them in.
//!
//! Every preset object is built here from the core's table, once per module
//! load, and filed into one native submodule per asset class. The Python
//! `helixio.risk` module re-exports those submodules; nothing on the Python
//! side names a preset of its own.

use pyo3::prelude::*;
use pyo3::types::{PyDict, PyModule};

use helixrs::{AssetClass, Preset, QuantityKind, Request, Scale, Scales};

use crate::records::PyRecords;
use crate::value_err;
use crate::vocab::{Crossing, Named};

/// A named risk measure — `DV01`, `PAR_LADDER`, `CS01` — as a report is asked
/// for it: the point it names and the scale it reports in.
#[pyclass(
    name = "Preset",
    frozen,
    eq,
    hash,
    module = "helixio.risk",
    from_py_object
)]
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PyPreset {
    pub(crate) preset: Preset,
    pub(crate) request: Request,
}

impl From<Preset> for PyPreset {
    fn from(preset: Preset) -> Self {
        Self {
            preset,
            request: preset.into(),
        }
    }
}

#[pymethods]
impl PyPreset {
    /// The name a report row is keyed by.
    #[getter]
    fn name(&self) -> &'static str {
        self.preset.name()
    }

    /// The asset class it is filed under — `rates`, `credit`, `fx`,
    /// `inflation` — or `None` for `NPV`.
    #[getter]
    fn asset_class(&self) -> Option<crate::products::PyAssetClass> {
        self.preset.asset_class().map(Into::into)
    }

    /// The measure's spelling, with its stated scale where one was stated.
    #[getter]
    fn measure(&self) -> String {
        self.request.measure.to_string()
    }

    /// The scale it reports in by default, when nothing else states one.
    #[getter]
    fn default_scale(&self) -> PyScale {
        self.preset.default_scale().into()
    }

    /// `report`, or the method that computes it outside a report.
    #[getter]
    fn how(&self) -> String {
        self.preset.how().to_string()
    }

    /// What the market must hold beyond the trades' own curves.
    #[getter]
    fn requires(&self) -> &'static str {
        self.preset.requires()
    }

    /// This preset restated at `scale` — a `Scale`, or `unit`, `bp`, `pct`,
    /// `volpt` or `x<factor>`. It keeps its name; the report's `scale` column
    /// says which.
    fn per(&self, scale: Named<Scale>) -> Self {
        Self {
            preset: self.preset,
            request: self.preset.per(scale.value()),
        }
    }

    fn __str__(&self) -> &'static str {
        self.preset.name()
    }

    fn __repr__(&self) -> String {
        match self.request.measure.scale() {
            Some(scale) => format!("Preset({}, scale={scale})", self.preset.name()),
            None => format!("Preset({})", self.preset.name()),
        }
    }
}

/// The unit a sensitivity is reported in: `Scale.Unit` (per unit move of the
/// quote), `Scale.Bp`, `Scale.Percent`, `Scale.VolPoint`, or
/// `Scale.custom(factor)`.
///
/// Written by hand rather than generated, because a custom scale carries its
/// factor and a simple vocabulary carries nothing.
#[pyclass(
    name = "Scale",
    frozen,
    eq,
    hash,
    module = "helixio.risk",
    from_py_object
)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PyScale {
    inner: Scale,
}

impl From<Scale> for PyScale {
    fn from(inner: Scale) -> Self {
        Self { inner }
    }
}

#[pymethods]
impl PyScale {
    /// A scale from its spelling: `unit`, `bp`, `pct`, `volpt` or `x<factor>`.
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        Self::parse(spelling)
    }

    /// Per unit move of the quote, as differentiated.
    #[classattr]
    #[pyo3(name = "Unit")]
    fn unit() -> Self {
        Scale::Unit.into()
    }

    /// Per basis point: × 1e-4.
    #[classattr]
    #[pyo3(name = "Bp")]
    fn bp() -> Self {
        Scale::Bp.into()
    }

    /// Per point of a quote read in percent: × 1e-2.
    #[classattr]
    #[pyo3(name = "Percent")]
    fn percent() -> Self {
        Scale::Percent.into()
    }

    /// Per vol point of a lognormal vol: × 1e-2.
    #[classattr]
    #[pyo3(name = "VolPoint")]
    fn vol_point() -> Self {
        Scale::VolPoint.into()
    }

    /// Per `factor` of the quote, for any other multiple.
    #[staticmethod]
    fn custom(factor: f64) -> PyResult<Self> {
        Scale::custom(factor)
            .map(Self::from)
            .ok_or_else(|| value_err(format!("{factor} is not a scale: zero or not finite")))
    }

    /// The multiplier a per-unit reading is taken by.
    fn factor(&self) -> f64 {
        self.inner.factor()
    }

    /// The spelling the grammar and every `scale=` argument take.
    fn code(&self) -> String {
        self.inner.to_string()
    }

    /// Every named member, in the core's declaration order.
    #[staticmethod]
    fn members() -> Vec<Self> {
        [Scale::Unit, Scale::Bp, Scale::Percent, Scale::VolPoint]
            .into_iter()
            .map(|inner| Self { inner })
            .collect()
    }

    /// The scale a spelling names — any string the core's parser takes —
    /// or `ValueError` listing the accepted spellings.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        <Scale as crate::vocab::Crossing>::from_spelling(spelling).map(Self::from)
    }

    fn __str__(&self) -> String {
        self.inner.to_string()
    }

    /// Formats as its spelling does, so an f-string can pad it.
    fn __format__(&self, py: Python<'_>, spec: &str) -> PyResult<String> {
        crate::vocab::format_spelling(py, &self.__str__(), spec)
    }

    fn __repr__(&self) -> String {
        match self.inner {
            Scale::Unit => "Scale.Unit".to_owned(),
            Scale::Bp => "Scale.Bp".to_owned(),
            Scale::Percent => "Scale.Percent".to_owned(),
            Scale::VolPoint => "Scale.VolPoint".to_owned(),
            other => format!("Scale.custom({})", other.factor()),
        }
    }
}

impl Crossing for Scale {
    type Py = PyScale;
    const LABEL: &'static str = "a scale";
    const CLASS: &'static str = "Scale";
    fn from_class(value: PyScale) -> PyResult<Self> {
        Ok(value.inner)
    }
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        spelling.parse().map_err(value_err)
    }
}

/// A book's default scale per quantity kind: `rate`, `spread`, `vol`,
/// `recovery`, `correlation`, `fx`, `price`, each mapped to a scale spelling.
#[pyclass(name = "Scales", frozen, module = "helixio.risk", from_py_object)]
#[derive(Clone)]
pub struct PyScales {
    pub(crate) inner: Scales,
}

#[pymethods]
impl PyScales {
    #[new]
    #[pyo3(signature = (**kinds))]
    fn new(kinds: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let mut inner = Scales::new();
        if let Some(kinds) = kinds {
            for (kind, scale) in kinds.iter() {
                let kind: QuantityKind = kind.extract::<String>()?.parse().map_err(value_err)?;
                let scale = scale.extract::<Named<Scale>>()?.value();
                inner = inner.with(kind, scale);
            }
        }
        Ok(Self { inner })
    }

    /// The scale stated for `kind`, or `None`.
    fn get(&self, kind: Named<QuantityKind>) -> Option<String> {
        self.inner.get(kind.value()).map(|s| s.to_string())
    }

    fn __repr__(&self) -> String {
        let stated: Vec<String> = QuantityKind::ALL
            .iter()
            .filter_map(|k| {
                self.inner
                    .get(*k)
                    .map(|s| format!("{k}={s:?}", s = s.to_string()))
            })
            .collect();
        format!("Scales({})", stated.join(", "))
    }
}

/// Every preset the library names, as records: `name`, `class`, `measure`,
/// `scale`, `how`, `requires`.
#[pyfunction]
fn catalogue() -> PyRecords {
    let all: Vec<&Preset> = Preset::ALL.iter().collect();
    PyRecords::new(helixrs::trading::presets::catalogue_records(&all))
}

/// One element of a report's measure list: a preset, or a spelling — which may
/// itself be a preset's name.
pub(crate) fn request_of(item: &Bound<'_, PyAny>) -> PyResult<Request> {
    if let Ok(preset) = item.cast::<PyPreset>() {
        return Ok(preset.get().request);
    }
    if let Ok(measure) = item.cast::<crate::PyMeasure>() {
        return Ok(measure.get().inner.into());
    }
    let Ok(spelled) = item.extract::<String>() else {
        let got = item
            .get_type()
            .name()
            .map_or_else(|_| "an object".to_owned(), |n| n.to_string());
        return Err(value_err(format!(
            "a measure is a Preset, a Measure or its spelling as a string; got {got}"
        )));
    };
    spelled.parse().map_err(value_err)
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add_class::<PyPreset>()?;
    m.add_class::<PyScales>()?;
    m.add_class::<PyScale>()?;
    m.add_function(wrap_pyfunction!(catalogue, m)?)?;
    m.add("NPV", PyPreset::from(helixrs::trading::presets::NPV))?;
    for class in AssetClass::ALL {
        let sub = PyModule::new(py, &class.to_string())?;
        let mut names = Vec::new();
        for preset in Preset::of_class(class) {
            sub.add(preset.name(), PyPreset::from(*preset))?;
            names.push(preset.name());
        }
        sub.add("__all__", names)?;
        m.add(format!("{class}_measures").as_str(), sub)?;
    }
    Ok(())
}
