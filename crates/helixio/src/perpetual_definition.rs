//! Dated definitions of perpetual contracts.

use jiff::Timestamp;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::funding::PyFundingPolicy;
use crate::perpetual_contract::PerpetualArg;

/// What one source said a term was, and when it was read. `term` is an argument
/// name of `PerpetualDefinition`, and `value` is as the source wrote it, with its
/// units. `read_at` needs a time zone.
#[pyclass(
    name = "TermEvidence",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyTermEvidence(helixrs::TermEvidence);

#[pymethods]
impl PyTermEvidence {
    #[new]
    fn new(term: String, value: String, source: String, read_at: Timestamp) -> Self {
        Self(helixrs::TermEvidence {
            term,
            value,
            source,
            read_at,
        })
    }

    fn __repr__(&self) -> String {
        let e = &self.0;
        format!("TermEvidence({}, {}, {})", e.term, e.value, e.source)
    }

    /// The term's name.
    #[getter]
    fn term(&self) -> &str {
        &self.0.term
    }

    /// The value as the source wrote it.
    #[getter]
    fn value(&self) -> &str {
        &self.0.value
    }

    /// Where it was read.
    #[getter]
    fn source(&self) -> &str {
        &self.0.source
    }

    /// When it was read.
    #[getter]
    fn read_at(&self) -> Timestamp {
        self.0.read_at
    }
}

/// What a venue stated about one perpetual, in one risk universe, from
/// `effective_from` until a later version or `effective_to`, excluded.
///
/// A term left out, or named in `unresolved` because its sources disagree, is
/// refused when it is read: the methods raise `ValueError` and quote the
/// `evidence`. No other value is used in its place.
///
/// The contract is linear where it settles in the quote asset, inverse where in
/// the underlying, and otherwise a quanto, which needs its `conversion_rate`.
/// `multiplier` is units of the underlying per contract, or of the quote asset for
/// an inverse one.
///
/// Rates are decimals per hour. `quantity_increment` is zero where there is no
/// step, `funding_interval_hours` is zero where funding accrues continuously, and
/// `min_rate` and `max_rate` are infinite where there is no cap.
/// `trading_calendar` is kept and not interpreted. Times need a time zone.
#[pyclass(
    name = "PerpetualDefinition",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPerpetualDefinition(helixrs::PerpetualDefinition);

#[pymethods]
impl PyPerpetualDefinition {
    #[new]
    #[pyo3(signature = (venue, risk_universe, instrument, effective_from, *, underlying, quote,
        settlement = None, multiplier = None, conversion_rate = None, quantity_increment = None,
        index_source = None, mark_source = None, collateral = None, trading_calendar = None,
        funding_interval_hours = None, convergence_hours = None, interest_rate = None,
        interest_bound = None, min_rate = None, max_rate = None, effective_to = None,
        unresolved = None, evidence = None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        venue: String,
        risk_universe: String,
        instrument: String,
        effective_from: Timestamp,
        underlying: String,
        quote: String,
        settlement: Option<String>,
        multiplier: Option<f64>,
        conversion_rate: Option<f64>,
        quantity_increment: Option<f64>,
        index_source: Option<String>,
        mark_source: Option<String>,
        collateral: Option<Vec<String>>,
        trading_calendar: Option<String>,
        funding_interval_hours: Option<f64>,
        convergence_hours: Option<f64>,
        interest_rate: Option<f64>,
        interest_bound: Option<f64>,
        min_rate: Option<f64>,
        max_rate: Option<f64>,
        effective_to: Option<Timestamp>,
        unresolved: Option<Vec<String>>,
        evidence: Option<Vec<PyTermEvidence>>,
    ) -> PyResult<Self> {
        helixrs::PerpetualDefinition::new(helixrs::PerpetualDefinitionTerms {
            venue,
            risk_universe,
            instrument,
            effective_from,
            effective_to,
            underlying,
            quote,
            settlement,
            multiplier,
            conversion_rate,
            quantity_increment,
            index_source,
            mark_source,
            collateral,
            trading_calendar,
            funding_interval_hours,
            convergence_hours,
            interest_rate,
            interest_bound,
            min_rate,
            max_rate,
            unresolved: unresolved.unwrap_or_default(),
            evidence: evidence
                .unwrap_or_default()
                .into_iter()
                .map(|e| e.0)
                .collect(),
        })
        .map(Self)
        .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        let t = self.0.terms();
        format!(
            "PerpetualDefinition({}, {}, {}, from {})",
            t.venue, t.risk_universe, t.instrument, t.effective_from
        )
    }

    /// The venue.
    #[getter]
    fn venue(&self) -> &str {
        &self.0.terms().venue
    }

    /// The venue's risk universe.
    #[getter]
    fn risk_universe(&self) -> &str {
        &self.0.terms().risk_universe
    }

    /// The venue's name for the instrument.
    #[getter]
    fn instrument(&self) -> &str {
        &self.0.terms().instrument
    }

    /// When it takes effect.
    #[getter]
    fn effective_from(&self) -> Timestamp {
        self.0.terms().effective_from
    }

    /// When it stops, excluded, or `None`.
    #[getter]
    fn effective_to(&self) -> Option<Timestamp> {
        self.0.terms().effective_to
    }

    /// The terms its sources do not settle.
    #[getter]
    fn unresolved(&self) -> Vec<String> {
        self.0.terms().unresolved.clone()
    }

    /// What each source said.
    #[getter]
    fn evidence(&self) -> Vec<PyTermEvidence> {
        let evidence = self.0.terms().evidence.iter();
        evidence.cloned().map(PyTermEvidence).collect()
    }

    /// The contract, ready for a position.
    fn contract(&self) -> PyResult<PerpetualArg> {
        PerpetualArg::of(self.0.contract().map_err(value_err)?)
    }

    /// The rule that turns a premium into a funding rate.
    fn funding_policy(&self) -> PyResult<PyFundingPolicy> {
        self.0
            .funding_policy()
            .map(PyFundingPolicy)
            .map_err(value_err)
    }

    /// Hours between funding payments, zero where funding accrues continuously.
    fn funding_interval_hours(&self) -> PyResult<f64> {
        self.0.funding_interval_hours().map_err(value_err)
    }

    /// Where the index price comes from.
    fn index_source(&self) -> PyResult<String> {
        self.0.index_source().map_err(value_err)
    }

    /// Where the mark price comes from.
    fn mark_source(&self) -> PyResult<String> {
        self.0.mark_source().map_err(value_err)
    }

    /// The assets accepted as collateral.
    fn collateral(&self) -> PyResult<Vec<String>> {
        self.0.collateral().map_err(value_err)
    }

    /// The hours it trades, as written.
    fn trading_calendar(&self) -> PyResult<String> {
        self.0.trading_calendar().map_err(value_err)
    }
}

/// Every version of a set of perpetual definitions, in any order. Raises
/// `ValueError` where two versions of one take effect together.
#[pyclass(name = "PerpetualDefinitions", module = "helixio.products", frozen)]
pub struct PyPerpetualDefinitions {
    book: helixrs::PerpetualDefinitions,
    versions: usize,
}

#[pymethods]
impl PyPerpetualDefinitions {
    #[new]
    fn new(definitions: Vec<PyPerpetualDefinition>) -> PyResult<Self> {
        let versions = definitions.len();
        helixrs::PerpetualDefinitions::new(definitions.into_iter().map(|d| d.0))
            .map(|book| Self { book, versions })
            .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        format!("PerpetualDefinitions(versions={})", self.versions)
    }

    /// The version in force at `at`: the latest to have taken effect, unless it
    /// has ended. Raises `ValueError` where there is none, and never gives a
    /// later one.
    fn in_force(
        &self,
        venue: &str,
        risk_universe: &str,
        instrument: &str,
        at: Timestamp,
    ) -> PyResult<PyPerpetualDefinition> {
        self.book
            .in_force(venue, risk_universe, instrument, at)
            .cloned()
            .map(PyPerpetualDefinition)
            .map_err(value_err)
    }
}
