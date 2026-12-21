//! Standalone reports and curve models. All calculations live in the core.
use super::arm;
use crate::{PyInstrument, curves::PyDiscountCurve, err, records::PyRecords, value_err};
use helixrs::{AnyInstrument, analytics::fx_paths};
use pyo3::prelude::*;

/// Reprice across grids using booked terms for omitted inputs. Spreads are (end year, forward spread). Trigger is a share price and protection a fraction.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature=(instrument,curve,spot,volatility,*,spreads=None,trigger=None,protection=None,grids=None,spot_bump=0.01))]
pub(crate) fn convertible_risk(
    py: Python<'_>,
    instrument: &PyInstrument,
    curve: &PyDiscountCurve,
    spot: f64,
    volatility: f64,
    spreads: Option<Vec<(f64, f64)>>,
    trigger: Option<f64>,
    protection: Option<f64>,
    grids: Option<Vec<u32>>,
    spot_bump: f64,
) -> PyResult<PyRecords> {
    let note = arm(instrument, "convertible_risk", "LatticeConvertible", |x| {
        if let AnyInstrument::LatticeConvertible(c) = x {
            Some(c.as_ref())
        } else {
            None
        }
    })?;
    let c = &curve.inner;
    py.detach(|| {
        note.convertible_risk_with_overrides(
            &c.view(),
            spot,
            volatility,
            spreads.as_deref(),
            trigger,
            protection,
            grids.as_deref().unwrap_or_default(),
            spot_bump,
        )
    })
    .map(PyRecords::new)
    .map_err(err)
}

/// Discrete FX price and Greeks with paired standard errors. Times are future year fractions. History holds realized fixings.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature=(kind,spot,strike,times,domestic,foreign,volatility,*,put=false,history=None,barrier=None,second=None,quanto=None,correlation=0.0,paths=32768,seed=42,bump=0.01))]
pub(crate) fn fx_path_risk(
    py: Python<'_>,
    kind: &str,
    spot: f64,
    strike: f64,
    times: Vec<f64>,
    domestic: f64,
    foreign: f64,
    volatility: f64,
    put: bool,
    history: Option<Vec<f64>>,
    barrier: Option<(f64, bool, bool)>,
    second: Option<(f64, f64, f64)>,
    quanto: Option<(f64, f64, f64)>,
    correlation: f64,
    paths: u32,
    seed: u64,
    bump: f64,
) -> PyResult<PyRecords> {
    py.detach(|| {
        fx_paths::fx_path_risk(
            kind,
            spot,
            strike,
            &times,
            domestic,
            foreign,
            volatility,
            put,
            history.as_deref().unwrap_or_default(),
            barrier,
            second,
            quanto,
            correlation,
            paths,
            seed,
            bump,
        )
    })
    .map(PyRecords::new)
    .map_err(value_err)
}
