//! Replay of versioned market observations.
use crate::exceptions::value_err;
use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

/// One version of an intraday observation. Both times require a time zone.
#[pyclass(name = "IntradayFixing", module = "helixio", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyIntradayFixing(helixrs::IntradayFixing);

#[pymethods]
impl PyIntradayFixing {
    #[new]
    #[pyo3(signature=(series, *, source, effective_at, published_at, revision, value, confidence=None))]
    fn new(
        series: String,
        source: String,
        effective_at: Timestamp,
        published_at: Timestamp,
        revision: u64,
        value: f64,
        confidence: Option<f64>,
    ) -> Self {
        Self(helixrs::IntradayFixing {
            series,
            source,
            effective_at,
            published_at,
            revision,
            value,
            confidence,
        })
    }

    fn __repr__(&self) -> String {
        let row = &self.0;
        format!(
            "IntradayFixing({:?}, source={:?}, effective_at={}, published_at={}, revision={}, value={})",
            row.series, row.source, row.effective_at, row.published_at, row.revision, row.value
        )
    }

    /// Instrument and measure.
    #[getter]
    fn series(&self) -> &str {
        &self.0.series
    }

    /// Publisher of this series.
    #[getter]
    fn source(&self) -> &str {
        &self.0.source
    }

    /// Instant the value describes, in UTC.
    #[getter]
    fn effective_at(&self) -> Timestamp {
        self.0.effective_at
    }

    /// First public instant of this version, in UTC.
    #[getter]
    fn published_at(&self) -> Timestamp {
        self.0.published_at
    }

    /// Version number for this effective time.
    #[getter]
    fn revision(&self) -> u64 {
        self.0.revision
    }

    /// Observation in series units.
    #[getter]
    fn value(&self) -> f64 {
        self.0.value
    }

    /// Optional confidence in source units.
    #[getter]
    fn confidence(&self) -> Option<f64> {
        self.0.confidence
    }
}

/// Immutable history of one series and source. Fixings precede fills at the same instant, then option settlement.
#[pyclass(name = "IntradayFixings", module = "helixio", frozen)]
pub struct PyIntradayFixings(pub(crate) helixrs::IntradayFixings);

#[pymethods]
impl PyIntradayFixings {
    #[new]
    fn new(observations: Vec<PyIntradayFixing>) -> PyResult<Self> {
        helixrs::IntradayFixings::new(observations.into_iter().map(|row| row.0).collect())
            .map(Self)
            .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        self.0.to_string()
    }

    /// Return the latest sample visible at cutoff. Both times are inclusive. Age is measured at sample, continuously through weekends. With allow_missing, missing or stale values return None instead of raising ValueError.
    #[pyo3(signature=(sample, *, cutoff, max_age=None, allow_missing=false))]
    fn at(
        &self,
        sample: Timestamp,
        cutoff: Timestamp,
        max_age: Option<SignedDuration>,
        allow_missing: bool,
    ) -> PyResult<Option<PyIntradayFixing>> {
        self.0
            .at(sample, cutoff, max_age, allow_missing)
            .map(|row| row.cloned().map(PyIntradayFixing))
            .map_err(value_err)
    }
}
