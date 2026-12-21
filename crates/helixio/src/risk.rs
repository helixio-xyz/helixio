//! Risk frames, measures and the risk vocabularies.

use helixrs::market::risk::RiskAxis;
use helixrs::market::store::MarketContext as CoreMarket;
use helixrs::trading::Measure;
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::{calendars, err, measures, records, value_err};

/// One risk pass and the market it was taken against: what a measure
/// resolves against, read as many ways as a desk needs.
#[pyclass(name = "RiskFrame", frozen, module = "helixio")]
pub struct PyRiskFrame {
    pub(crate) npv: f64,
    pub(crate) risk: helixrs::RiskVector,
    pub(crate) market: CoreMarket,
    pub(crate) financing: std::sync::Arc<helixrs::trading::FinancingRisk>,
}

#[pymethods]
impl PyRiskFrame {
    /// The reading on `axis`: `label`, `curve`, `date`, `value` per
    /// row.
    /// `basis` is `zero` (the curve nodes' own quotes) or `par` (flipped
    /// through each curve's ladder); `aggregation` is `total`, `bucketed`,
    /// `by_curve` or `ladder`; `scale` is `unit`, `bp`, `pct`, `volpt` or
    /// `x<factor>`. Each takes its class or its spelling.
    ///
    /// `bucketed` reports on the market's own input buckets: one row per
    /// tenor the curves at risk were quoted at (`1Y`, `3Y`, `5Y`), each
    /// pillar's risk under the tenor that solved it and a zero row where
    /// there is none. Curves quoted at no tenor fall back to a fixed `1y`,
    /// `2y`, `5y`, `10y`, `30y`, `30y+` ladder.
    ///
    /// `buckets` buckets the reading on the caller's own edges (`["18M",
    /// "3Y"]`, each a tenor or a Period) instead: a
    /// bucket up to each edge, labelled by it, then one past the last
    /// (`3Y+`). It is the `bucketed` aggregation on those edges, so any other
    /// `aggregation` beside it is refused, as are no edges, or edges not
    /// positive and rising.
    #[pyo3(signature = (
        axis,
        basis = crate::vocab::Named::parsed("zero"),
        aggregation = crate::vocab::Named::parsed("total"),
        scale = crate::vocab::Named::parsed("unit"),
        *,
        buckets = None,
    ))]
    fn read(
        &self,
        axis: crate::vocab::Named<RiskAxis>,
        basis: crate::vocab::Named<helixrs::Basis>,
        aggregation: crate::vocab::Named<helixrs::Aggregation>,
        scale: crate::vocab::Named<helixrs::Scale>,
        buckets: Option<Vec<calendars::Tenor>>,
    ) -> PyResult<records::PyRecords> {
        let axis = axis.value();
        let basis = basis.value();
        let aggregation = aggregation.value();
        let scale = scale.value();
        let frame = helixrs::RiskFrame::new(&self.risk, self.npv, &self.market);
        let rows = match buckets {
            None => frame.read(axis, basis, aggregation, scale),
            Some(_)
                if !matches!(
                    aggregation,
                    helixrs::Aggregation::Total | helixrs::Aggregation::Bucketed
                ) =>
            {
                return Err(PyValueError::new_err(format!(
                    "read takes buckets as the bucketed aggregation, not beside aggregation={}",
                    aggregation.code()
                )));
            }
            Some(edges) => {
                let edges: Vec<helixrs::Period> = edges.into_iter().map(|t| t.0).collect();
                frame.read_buckets(axis, basis, &edges, scale)
            }
        }
        .map_err(err)?;
        Ok(records::PyRecords::new(helixrs::reading_records(&rows)))
    }

    /// USD financing balances and exposure on this frame's market, in booking
    /// order. Without an opening snapshot use zero initial MTM and current FX.
    /// Margin terms apply per position. Positive USD balances and calls are receipts.
    #[pyo3(signature = (*, opening=None, margin=None, trade_margin=None, variation_margin=None, pending_margin=None))]
    #[allow(clippy::too_many_arguments)]
    fn financing_risk(
        &self,
        py: Python<'_>,
        opening: Option<&crate::PyMarket>,
        margin: Option<&crate::exposure::PyMarginAgreement>,
        trade_margin: Option<crate::exposure::TradeMargins<'_>>,
        variation_margin: Option<crate::exposure::Balances>,
        pending_margin: Option<crate::exposure::Balances>,
    ) -> PyResult<records::PyRecords> {
        let terms = crate::exposure::financing_margin(
            margin,
            trade_margin,
            variation_margin,
            pending_margin,
        );
        let start = opening.map(|m| &m.inner);
        let rows = py
            .detach(|| self.financing.on_with_margin(&self.market, start, &terms))
            .map_err(err)?;
        Ok(records::PyRecords::new(rows))
    }

    /// The book's value in the pass this frame holds.
    pub(crate) fn npv(&self) -> f64 {
        self.npv
    }

    fn __repr__(&self) -> String {
        let as_of = helixrs::RiskFrame::new(&self.risk, self.npv, &self.market)
            .valuation_date()
            .map_or_else(|| "no valuation date".to_owned(), |d| format!("as of {d}"));
        format!("RiskFrame(npv={:.2}, {as_of})", self.npv)
    }

    /// The valuation date of the market the pass was taken against.
    fn valuation_date(&self) -> Option<Date> {
        helixrs::RiskFrame::new(&self.risk, self.npv, &self.market).valuation_date()
    }

    /// The raw input sensitivities the pass produced: `input`, `value`.
    pub(crate) fn risk(&self) -> records::PyRecords {
        let rows: Vec<(String, f64)> = self
            .risk
            .entries()
            .iter()
            .map(|e| (e.id.to_string(), e.value))
            .collect();
        records::PyRecords::new(records::labelled_records("input", "value", &rows))
    }
}

// --- the risk vocabularies and the measure as values -------------------------------

crate::vocab::simple_vocabulary! {
    /// A credit sensitivity `Book.credit_bumps` takes: each index's base
    /// `Correlation`, each entity's market `Recovery` with its survival curve
    /// held, or `RecoveryQuoteHeld` with its CDS quotes held.
    PySensitivity, helixrs::Sensitivity, "Sensitivity", "helixio.risk", "a sensitivity";
    Correlation,
    Recovery,
    RecoveryQuoteHeld,
}

crate::vocab::simple_vocabulary! {
    /// What a sensitivity is to: the risk axes a report and a frame read.
    PyRiskAxis, helixrs::market::risk::RiskAxis, "Axis", "helixio.risk", "a risk axis";
    Rate,
    Credit,
    Fx,
    Inflation,
    SecuritySpread,
    Repo,
    FxVol,
    RateVol,
    Correlation,
    Recovery,
    CreditVol,
    InflationVol,
    FuturePrice,
    Equity,
    EquityVol,
}

crate::vocab::simple_vocabulary! {
    /// Whether a scenario leg moves its inputs relatively, `x·(1 + s)`, or
    /// absolutely, `x + s`. Unset, each input keeps its
    /// own convention: curves absolute, FX spots and vols relative.
    PyShiftType, helixrs::ShiftType, "ShiftType", "helixio.risk", "a shift type";
    Relative,
    Absolute,
}

crate::vocab::simple_vocabulary! {
    /// Whose quote a sensitivity is expressed against: the curve nodes' own
    /// (`Zero`) or the calibrating instruments' (`Par`).
    PyBasis, helixrs::Basis, "Basis", "helixio.risk", "a risk basis";
    Zero,
    Par,
}

crate::vocab::simple_vocabulary! {
    /// How a sensitivity is collapsed for reporting: one row (`Total`), a row
    /// per tenor bucket, per curve, or per contribution (`Ladder`).
    /// `Bucketed` reports on the tenors the curves at risk were quoted at.
    PyAggregation, helixrs::Aggregation, "Aggregation", "helixio.risk", "an aggregation";
    Total,
    Bucketed,
    ByCurve,
    Ladder,
}

/// A quantity a report asks for: `Measure.Npv`, or a first-order sensitivity
/// on an axis against a basis, collapsed by an aggregation, in a scale — what
/// the grammar spells `delta:<axis>[:<basis>[:<aggregation>]][:<scale>]`.
///
/// A value beside the string, never instead of it: `code()` prints the
/// grammar, `Measure(spelling)` parses it, and `Book.report` takes either.
#[pyclass(
    name = "Measure",
    frozen,
    eq,
    hash,
    module = "helixio.risk",
    from_py_object
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PyMeasure {
    pub(crate) inner: Measure,
}

#[pymethods]
impl PyMeasure {
    /// A measure from its grammar spelling.
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        Ok(Self {
            inner: spelling.parse::<Measure>().map_err(value_err)?,
        })
    }

    /// Present value.
    #[classattr]
    #[pyo3(name = "Npv")]
    fn npv() -> Self {
        Self {
            inner: Measure::Npv,
        }
    }

    /// Every named member. A sensitivity is built by `delta` or parsed from
    /// its grammar spelling, so `Npv` is the one member.
    #[staticmethod]
    fn members() -> Vec<Self> {
        vec![Self::npv()]
    }

    /// The measure a grammar spelling names, or `ValueError`.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::new(spelling)
    }

    /// The grammar spelling, as a report row prints it.
    fn code(&self) -> String {
        self.inner.to_string()
    }

    fn __str__(&self) -> String {
        self.inner.to_string()
    }

    fn __repr__(&self) -> String {
        match self.inner {
            Measure::Npv => "Measure.Npv".to_owned(),
            _ => format!("Measure({:?})", self.inner.to_string()),
        }
    }

    /// The axis, or `None` for `Npv`.
    fn axis(&self) -> Option<PyRiskAxis> {
        match self.inner {
            Measure::Delta { axis, .. } => Some(axis.into()),
            _ => None,
        }
    }

    /// The basis, or `None` for `Npv`.
    fn basis(&self) -> Option<PyBasis> {
        match self.inner {
            Measure::Delta { basis, .. } => Some(basis.into()),
            _ => None,
        }
    }

    /// The aggregation, or `None` for `Npv`.
    fn aggregation(&self) -> Option<PyAggregation> {
        match self.inner {
            Measure::Delta { aggregation, .. } => Some(aggregation.into()),
            _ => None,
        }
    }

    /// The scale the measure states, or `None` where it states none — a
    /// value, or a delta left to the book's and the preset's defaults.
    fn scale(&self) -> Option<measures::PyScale> {
        self.inner.scale().map(measures::PyScale::from)
    }
}

impl crate::vocab::Crossing for Measure {
    type Py = PyMeasure;
    const LABEL: &'static str = "a measure";
    const CLASS: &'static str = "Measure";
    fn from_class(value: PyMeasure) -> PyResult<Self> {
        Ok(value.inner)
    }
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        spelling.parse().map_err(value_err)
    }
}

/// The typed spelling of `delta:<axis>[:<basis>[:<aggregation>]][:<scale>]`:
/// a first-order sensitivity on `axis`, against `basis`, collapsed by
/// `aggregation`, in `scale` where one is stated. Each part takes its class or
/// its string.
#[pyfunction]
#[pyo3(signature = (axis, basis = crate::vocab::Named::parsed("zero"), aggregation = crate::vocab::Named::parsed("total"), scale = None))]
pub(crate) fn delta(
    axis: crate::vocab::Named<helixrs::market::risk::RiskAxis>,
    basis: crate::vocab::Named<helixrs::Basis>,
    aggregation: crate::vocab::Named<helixrs::Aggregation>,
    scale: Option<crate::vocab::Named<helixrs::Scale>>,
) -> PyMeasure {
    PyMeasure {
        inner: Measure::sensitivity(
            axis.value(),
            basis.value(),
            aggregation.value(),
            scale.map(crate::vocab::Named::value),
        ),
    }
}
