//! Repack notes, valuation triggers and gap simulation.

use super::{arm, on_view, wrap};
use crate::vocab::Named;
use crate::{PyInstrument, PyMarket, err, value_err};
use helixrs::instruments::AnyInstrument;
use jiff::civil::Date;
use pyo3::prelude::*;

crate::vocab::simple_vocabulary! {
    /// Who holds a booked repack note: the bank's swap facing the SPV
    /// (`SwapCounterparty`), or the notes per unit notional (`Noteholder`).
    PyRepackRole, helixrs::RepackRole, "RepackRole", "helixio.products",
    "a repack role";
    SwapCounterparty,
    Noteholder,
}

crate::vocab::simple_vocabulary! {
    /// How a repack note's gap is priced: `Independent` of rates, or
    /// `Correlated` through the issuer's Gaussian intensity.
    PyRepackEngine, helixrs::RepackEngine, "RepackEngine", "helixio.products",
    "a repack engine";
    Independent,
    Correlated,
}

/// A repack note's valuation trigger: terminate when the collateral's market
/// value falls below `level` of notional on a monitoring date, selling it
/// `liquidation_lag_days` later.
#[pyclass(
    name = "ValuationTrigger",
    frozen,
    module = "helixio.products",
    from_py_object
)]
#[derive(Clone)]
pub(crate) struct PyValuationTrigger {
    inner: helixrs::ValuationTrigger,
}

#[pymethods]
impl PyValuationTrigger {
    #[new]
    fn new(
        level: f64,
        #[pyo3(from_py_with = crate::dates_arg::dates)] monitoring: Vec<Date>,
        liquidation_lag_days: u32,
    ) -> Self {
        Self {
            inner: helixrs::ValuationTrigger {
                level,
                monitoring,
                liquidation_lag_days,
            },
        }
    }
    /// The trigger level as a fraction of notional.
    #[getter]
    fn level(&self) -> f64 {
        self.inner.level
    }
    /// The monitoring dates.
    #[getter]
    fn monitoring(&self) -> Vec<Date> {
        self.inner.monitoring.clone()
    }
    /// Calendar days from a breach to the sale.
    #[getter]
    fn liquidation_lag_days(&self) -> u32 {
        self.inner.liquidation_lag_days
    }
    fn __repr__(&self) -> String {
        format!(
            "ValuationTrigger(level {}, {} monitoring dates, {} days to sale)",
            self.inner.level,
            self.inner.monitoring.len(),
            self.inner.liquidation_lag_days
        )
    }
}

/// A single-asset repack note on `asset_swap` — the SPV's, as its buyer — whose
/// collateral is issued by `issuer`, of `notional`, booked from `repack_role`, its gap
/// priced under `engine`, with an optional valuation `trigger`. On a
/// cross-currency asset swap the notes are in its floating currency and the
/// gap is `simulate_repack_gap`'s alone.
#[pyfunction]
#[pyo3(signature = (asset_swap, issuer, *, notional, repack_role=Named::parsed("swap_counterparty"), engine=Named::parsed("independent"), trigger=None))]
pub(crate) fn repack_note(
    asset_swap: &PyInstrument,
    issuer: &str,
    notional: f64,
    repack_role: Named<helixrs::RepackRole>,
    engine: Named<helixrs::RepackEngine>,
    trigger: Option<&PyValuationTrigger>,
) -> PyResult<PyInstrument> {
    let issuer = crate::credit_id(issuer)?;
    let note = if let AnyInstrument::CrossCurrencyAssetSwap(s) = &*asset_swap.inner {
        helixrs::RepackNote::cross_currency(s.as_ref().clone(), issuer, notional)
    } else {
        let swap = arm(asset_swap, "repack_note", "AssetSwap", |i| match i {
            AnyInstrument::AssetSwap(s) => Some(s.as_ref()),
            _ => None,
        })?;
        helixrs::RepackNote::new(swap.clone(), issuer, notional)
    };
    let mut note = note
        .map_err(value_err)?
        .with_role(repack_role.value())
        .with_engine(engine.value());
    if let Some(trigger) = trigger {
        note = note
            .with_trigger(trigger.inner.clone())
            .map_err(value_err)?;
    }
    Ok(wrap(AnyInstrument::RepackNote(Box::new(note))))
}

/// A repack note's gap charge and its rows.
#[pyclass(name = "GapCharge", frozen, module = "helixio.credit")]
pub(crate) struct PyGapCharge {
    inner: helixrs::GapCharge<f64>,
}

#[pymethods]
impl PyGapCharge {
    /// The charge: the sum of the rows' contributions, in currency.
    fn charge(&self) -> f64 {
        self.inner.charge
    }
    /// One row per default date: `date`, `default_probability`,
    /// `expected_gap` (given default there, undiscounted, at the date) and
    /// `contribution` (this date's part of the charge, discounted to today).
    fn records(&self) -> crate::records::PyRecords {
        crate::records::PyRecords::new(self.inner.records())
    }
    fn __repr__(&self) -> String {
        format!(
            "GapCharge({:.2}, {} default dates)",
            self.inner.charge,
            self.inner.rows.len()
        )
    }
}

/// The repack gap charge of `note` against `market`, under the note's engine.
#[pyfunction]
pub(crate) fn repack_gap(
    py: Python<'_>,
    note: &PyInstrument,
    market: &PyMarket,
) -> PyResult<PyGapCharge> {
    let repack = arm(note, "repack_gap", "RepackNote", |i| match i {
        AnyInstrument::RepackNote(n) => Some(n.as_ref()),
        _ => None,
    })?;
    on_view(py, note, market, |v| helixrs::repack_gap(repack, v)).map(|inner| PyGapCharge { inner })
}

/// A repack note's simulated gap: the charge, its standard error, its legs
/// and its profile.
#[pyclass(name = "SimulatedGap", frozen, module = "helixio.credit")]
pub(crate) struct PySimulatedGap {
    inner: helixrs::SimulatedGap,
}

#[pymethods]
impl PySimulatedGap {
    /// The charge: the mean of the paths' discounted gaps, in currency.
    fn charge(&self) -> f64 {
        self.inner.charge
    }
    /// The charge's standard error, over antithetic pair means when paired.
    fn standard_error(&self) -> f64 {
        self.inner.standard_error
    }
    /// The charge split by what ended the note: `leg` (`diffusive_default`,
    /// `crisis_default`, `trigger_gapped`, `trigger_slow`) and `charge`.
    fn legs(&self) -> crate::records::PyRecords {
        let legs = &self.inner.legs;
        let rows: Vec<(String, f64)> = [
            ("diffusive_default", legs.diffusive_default),
            ("crisis_default", legs.crisis_default),
            ("trigger_gapped", legs.trigger_gapped),
            ("trigger_slow", legs.trigger_slow),
        ]
        .into_iter()
        .map(|(leg, charge)| (leg.to_owned(), charge))
        .collect();
        crate::records::PyRecords::new(crate::records::labelled_records("leg", "charge", &rows))
    }
    /// One row per default date: `date`, `default_weight` (the discounted
    /// default weight over the interval), `expected_gap` (given default
    /// there) and `pfe` (the gap at the settings' quantile).
    fn profile(&self) -> crate::records::PyRecords {
        use helixrs::market::frame::Column;
        let rows = &self.inner.profile;
        crate::records::PyRecords::new(vec![
            (
                "date",
                Column::Date(rows.iter().map(|r| Some(r.date)).collect()),
            ),
            (
                "default_weight",
                Column::Number(rows.iter().map(|r| r.default_weight).collect()),
            ),
            (
                "expected_gap",
                Column::Number(rows.iter().map(|r| r.expected_gap).collect()),
            ),
            ("pfe", Column::Number(rows.iter().map(|r| r.pfe).collect())),
        ])
    }
    fn __repr__(&self) -> String {
        format!(
            "SimulatedGap({:.2} ± {:.2}, {} paths)",
            self.inner.charge, self.inner.standard_error, self.inner.paths
        )
    }
}

/// The settings, a refused one a `ValueError` like any malformed argument.
fn simulation_settings(
    paths: usize,
    seed: u64,
    antithetic: bool,
    pfe_quantile: f64,
    repeat_crises: bool,
    recovery_volatility: f64,
) -> PyResult<helixrs::SimulationSettings> {
    let settings = helixrs::SimulationSettings {
        paths,
        seed,
        antithetic,
        pfe_quantile,
        repeat_crises,
        recovery_volatility,
    };
    settings.check().map_err(value_err)?;
    Ok(settings)
}

fn repack_arm<'a>(note: &'a PyInstrument, name: &str) -> PyResult<&'a helixrs::RepackNote> {
    arm(note, name, "RepackNote", |i| match i {
        AnyInstrument::RepackNote(n) => Some(n.as_ref()),
        _ => None,
    })
}

/// The repack gap of `note` against `market` by Monte Carlo: crises, the
/// valuation trigger and its liquidation lag included.
#[pyfunction]
#[pyo3(signature = (note, market, *, paths = 20_000, seed = 0x5EED, antithetic = true, pfe_quantile = 0.95, repeat_crises = false, recovery_volatility = 0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn simulate_repack_gap(
    py: Python<'_>,
    note: &PyInstrument,
    market: &PyMarket,
    paths: usize,
    seed: u64,
    antithetic: bool,
    pfe_quantile: f64,
    repeat_crises: bool,
    recovery_volatility: f64,
) -> PyResult<PySimulatedGap> {
    let repack = repack_arm(note, "simulate_repack_gap")?;
    let settings = simulation_settings(
        paths,
        seed,
        antithetic,
        pfe_quantile,
        repeat_crises,
        recovery_volatility,
    )?;
    let core = &market.inner;
    py.detach(|| {
        let lifted = core.lift::<f64>();
        let view = core.view(&lifted)?;
        let resolved = view.resolve(&repack.simulation_factors()?)?;
        helixrs::simulate_repack_gap(repack, &resolved, &settings)
    })
    .map(|inner| PySimulatedGap { inner })
    .map_err(err)
}

/// The simulated gap's sensitivity to every lifted input of `market`, by a
/// central difference on common random numbers: `input` and `value`.
#[pyfunction]
#[pyo3(signature = (note, market, *, paths = 20_000, seed = 0x5EED, antithetic = true, pfe_quantile = 0.95, repeat_crises = false, recovery_volatility = 0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn simulate_repack_gap_risk(
    py: Python<'_>,
    note: &PyInstrument,
    market: &PyMarket,
    paths: usize,
    seed: u64,
    antithetic: bool,
    pfe_quantile: f64,
    repeat_crises: bool,
    recovery_volatility: f64,
) -> PyResult<crate::records::PyRecords> {
    let repack = repack_arm(note, "simulate_repack_gap_risk")?;
    let settings = simulation_settings(
        paths,
        seed,
        antithetic,
        pfe_quantile,
        repeat_crises,
        recovery_volatility,
    )?;
    let core = &market.inner;
    let rows = py
        .detach(|| helixrs::simulate_repack_gap_risk(repack, core, &settings))
        .map_err(err)?;
    let rows: Vec<(String, f64)> = rows
        .into_iter()
        .map(|(id, v)| (id.to_string(), v))
        .collect();
    Ok(crate::records::PyRecords::new(
        crate::records::labelled_records("input", "value", &rows),
    ))
}

pub(super) fn register_repack(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyRepackRole>()?;
    m.add_class::<PyRepackEngine>()?;
    m.add_class::<PyValuationTrigger>()?;
    m.add_class::<PyGapCharge>()?;
    m.add_class::<PySimulatedGap>()?;
    m.add_function(wrap_pyfunction!(repack_note, m)?)?;
    m.add_function(wrap_pyfunction!(repack_gap, m)?)?;
    m.add_function(wrap_pyfunction!(simulate_repack_gap, m)?)?;
    m.add_function(wrap_pyfunction!(simulate_repack_gap_risk, m)?)?;
    Ok(())
}
