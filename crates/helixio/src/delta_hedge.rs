//! Option packages, and their delta hedges replayed through expiry.

use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::funding::{PyFundingIndex, PyFundingRate, with_source};
use crate::intraday::{
    ContractArg, PyFundingPayment, PyLinearPerpetual, PyListedOption, PyMarkPrice, PyOptionMarket,
};
use crate::perpetual_ledger::{PyLedgerEvent, PyPerpetualLedger};
use crate::records;

/// One contract in a package and how much of it is held. `contract` is a
/// `ListedOption`, a `SpotPair` or a perpetual (`LinearPerpetual`, `InversePerpetual` or
/// `QuantoPerpetual`), and `quantity` is signed,
/// in contracts, positive when bought.
#[pyclass(
    name = "PackageLeg",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPackageLeg(helixrs::PackageLeg);

#[pymethods]
impl PyPackageLeg {
    #[new]
    fn new(contract: ContractArg, quantity: f64) -> Self {
        Self(helixrs::PackageLeg::new(
            helixrs::PositionContract::from(contract),
            quantity,
        ))
    }

    fn __repr__(&self) -> String {
        let contract = match &self.0.contract {
            helixrs::PositionContract::Perpetual(c) => {
                let kind = match c {
                    helixrs::PerpetualContract::Linear(_) => "LinearPerpetual",
                    helixrs::PerpetualContract::Inverse(_) => "InversePerpetual",
                    helixrs::PerpetualContract::Quanto(_) => "QuantoPerpetual",
                    other => return format!("{other:?}"),
                };
                format!("{kind}({})", c.underlying())
            }
            helixrs::PositionContract::Spot(c) => format!("SpotPair({}, {})", c.base(), c.quote()),
            helixrs::PositionContract::Option(c) => {
                let t = c.terms();
                format!("ListedOption({} {} {})", t.underlying, t.strike, t.kind)
            }
            other => format!("{other:?}"),
        };
        format!("PackageLeg({contract}, {})", self.0.quantity)
    }

    /// The contract, to price or replay on its own.
    #[getter]
    fn contract(&self) -> PyResult<ContractArg> {
        ContractArg::try_from(&self.0.contract)
    }

    /// The signed quantity held, in contracts.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.quantity
    }

    /// The leg's signed value at `price` per unit of the underlying, in the
    /// settlement asset. A perpetual is worth its notional.
    fn value(&self, price: f64) -> f64 {
        self.0.value(price)
    }
}

/// Options, with any underlying held beside them, traded together.
///
/// The package is worth the sum of its `legs`, and each leg keeps its own
/// contract. The static methods build common strategies on a signed `quantity`: a
/// negative one is the same strategy sold. The constructor takes any legs with
/// at least one option and one settlement asset, on several underlyings too.
///
/// Raises `ValueError` for contracts that do not make the strategy, for a
/// quantity that is refused, for legs that settle in different assets, and for an
/// inverse or quanto perpetual leg, which a package cannot value as size times price.
#[pyclass(
    name = "OptionPackage",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyOptionPackage(helixrs::OptionPackage);

fn package(
    built: Result<helixrs::OptionPackage, helixrs::OptionPackageError>,
) -> PyResult<PyOptionPackage> {
    built.map(PyOptionPackage).map_err(value_err)
}

#[pymethods]
impl PyOptionPackage {
    #[new]
    fn new(legs: Vec<PyPackageLeg>) -> PyResult<Self> {
        package(helixrs::OptionPackage::new(
            legs.into_iter().map(|leg| leg.0).collect(),
        ))
    }

    fn __repr__(&self) -> String {
        format!(
            "OptionPackage({}, legs={})",
            self.0.underlyings().join(", "),
            self.0.legs().len()
        )
    }

    /// A call and a put at one strike and expiry, both bought.
    #[staticmethod]
    fn straddle(call: PyListedOption, put: PyListedOption, quantity: f64) -> PyResult<Self> {
        package(helixrs::OptionPackage::straddle(call.0, put.0, quantity))
    }

    /// A put and a call at a higher strike, both bought, with one expiry.
    #[staticmethod]
    fn strangle(put: PyListedOption, call: PyListedOption, quantity: f64) -> PyResult<Self> {
        package(helixrs::OptionPackage::strangle(put.0, call.0, quantity))
    }

    /// `bought` less `sold`: two calls or two puts with one expiry and different
    /// strikes.
    #[staticmethod]
    fn vertical(bought: PyListedOption, sold: PyListedOption, quantity: f64) -> PyResult<Self> {
        package(helixrs::OptionPackage::vertical(bought.0, sold.0, quantity))
    }

    /// `far` less `near`: two calls or two puts at one strike, `near` expiring
    /// first.
    #[staticmethod]
    fn calendar(near: PyListedOption, far: PyListedOption, quantity: f64) -> PyResult<Self> {
        package(helixrs::OptionPackage::calendar(near.0, far.0, quantity))
    }

    /// `lower` and `upper` less twice `middle`: three calls or three puts with one
    /// expiry and rising strikes. The wings may be of different widths.
    #[staticmethod]
    fn butterfly(
        lower: PyListedOption,
        middle: PyListedOption,
        upper: PyListedOption,
        quantity: f64,
    ) -> PyResult<Self> {
        package(helixrs::OptionPackage::butterfly(
            lower.0, middle.0, upper.0, quantity,
        ))
    }

    /// The outer strikes less the inner ones, with one expiry and rising strikes:
    /// four calls, four puts, or two puts below two calls (an iron condor).
    #[staticmethod]
    fn condor(
        lowest: PyListedOption,
        lower: PyListedOption,
        upper: PyListedOption,
        highest: PyListedOption,
        quantity: f64,
    ) -> PyResult<Self> {
        package(helixrs::OptionPackage::condor(
            lowest.0, lower.0, upper.0, highest.0, quantity,
        ))
    }

    /// `call` less `put`, the call at the higher strike, with one expiry.
    #[staticmethod]
    fn risk_reversal(put: PyListedOption, call: PyListedOption, quantity: f64) -> PyResult<Self> {
        package(helixrs::OptionPackage::risk_reversal(
            put.0, call.0, quantity,
        ))
    }

    /// `quantity` of `call` sold against the same number of units of `underlying`,
    /// a `SpotPair` or a `LinearPerpetual`, bought.
    #[staticmethod]
    fn covered_call(
        underlying: ContractArg,
        call: PyListedOption,
        quantity: f64,
    ) -> PyResult<Self> {
        package(helixrs::OptionPackage::covered_call(
            helixrs::PositionContract::from(underlying),
            call.0,
            quantity,
        ))
    }

    /// `quantity` of `put` and the same number of units of `underlying`, a
    /// `SpotPair` or a `LinearPerpetual`, both bought.
    #[staticmethod]
    fn protective_put(
        underlying: ContractArg,
        put: PyListedOption,
        quantity: f64,
    ) -> PyResult<Self> {
        package(helixrs::OptionPackage::protective_put(
            helixrs::PositionContract::from(underlying),
            put.0,
            quantity,
        ))
    }

    /// `call` less `put` at one strike and expiry, which pays the underlying less
    /// the strike.
    #[staticmethod]
    fn synthetic_future(
        call: PyListedOption,
        put: PyListedOption,
        quantity: f64,
    ) -> PyResult<Self> {
        package(helixrs::OptionPackage::synthetic_future(
            call.0, put.0, quantity,
        ))
    }

    /// The legs, in order.
    #[getter]
    fn legs(&self) -> Vec<PyPackageLeg> {
        self.0.legs().iter().cloned().map(PyPackageLeg).collect()
    }

    /// The asset every leg settles in.
    #[getter]
    fn settlement(&self) -> &str {
        self.0.settlement()
    }

    /// What the legs are on, each once, in the order they first appear.
    #[getter]
    fn underlyings(&self) -> Vec<&str> {
        self.0.underlyings()
    }

    /// The sum of the legs' values at `prices`, one per leg in order, each per
    /// unit of the underlying. Raises `ValueError` for another number of prices.
    fn value(&self, prices: Vec<f64>) -> PyResult<f64> {
        self.0.value(&prices).map_err(value_err)
    }
}

/// What one leg of a package traded at, per unit of the underlying.
///
/// `entry_price` is paid at the first observation. `exit_price` closes a spot or
/// perpetual leg at the last expiry on its underlying; an option takes none,
/// because it settles. Fees are positive when paid, and `exit_fee` is paid at
/// the exit or, for an option, at its settlement. `funding` holds the payments
/// on a perpetual leg.
#[pyclass(name = "LegExecution", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyLegExecution(helixrs::LegExecution);

#[pymethods]
impl PyLegExecution {
    #[new]
    #[pyo3(signature = (entry_price, *, entry_fee = 0.0, exit_price = None, exit_fee = 0.0, funding = None))]
    fn new(
        entry_price: f64,
        entry_fee: f64,
        exit_price: Option<f64>,
        exit_fee: f64,
        funding: Option<Vec<PyFundingPayment>>,
    ) -> Self {
        Self(helixrs::LegExecution {
            entry_price,
            entry_fee,
            exit_price,
            exit_fee,
            funding: funding
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.0)
                .collect(),
        })
    }

    fn __repr__(&self) -> String {
        format!("LegExecution(entry_price={})", self.0.entry_price)
    }
}

/// One leg as observed at one time: its `mark` and, for an option, the `market`
/// that explains its moves. The mark of an option at its expiry is the cash per
/// unit of the underlying it settles for, which may be zero.
#[pyclass(
    name = "LegObservation",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyLegObservation(helixrs::LegObservation);

#[pymethods]
impl PyLegObservation {
    #[new]
    #[pyo3(signature = (mark, market = None))]
    fn new(mark: PyMarkPrice, market: Option<PyOptionMarket>) -> Self {
        Self(helixrs::LegObservation {
            mark: mark.0,
            market: market.map(|m| m.0),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "LegObservation({} @ {})",
            self.0.mark.time, self.0.mark.price
        )
    }
}

/// A package and its hedges as observed at one time.
///
/// `legs` has one entry per leg in the package's order, `None` once a leg has
/// expired. `hedge_marks` has one per hedge in the order the hedges are given,
/// needed where a hedge is held or trades. `financing_rate` is the simple rate
/// per year of 365 days that cash earns, or owed cash pays, until the next
/// observation. The time needs a time zone.
#[pyclass(
    name = "PackageObservation",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPackageObservation(helixrs::PackageObservation);

#[pymethods]
impl PyPackageObservation {
    #[new]
    #[pyo3(signature = (time, legs, hedge_marks, *, financing_rate = 0.0))]
    fn new(
        time: Timestamp,
        legs: Vec<Option<PyLegObservation>>,
        hedge_marks: Vec<Option<PyMarkPrice>>,
        financing_rate: f64,
    ) -> Self {
        Self(helixrs::PackageObservation {
            time,
            legs: legs.into_iter().map(|leg| leg.map(|l| l.0)).collect(),
            hedge_marks: hedge_marks.into_iter().map(|m| m.map(|m| m.0)).collect(),
            financing_rate,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "PackageObservation({}, legs={}, hedge_marks={})",
            self.0.time,
            self.0.legs.len(),
            self.0.hedge_marks.len()
        )
    }
}

/// The perpetual that hedges one underlying of a package. It starts flat.
///
/// `events` may come in any order, and one given twice applies once. Each trade
/// needs an observation at its time. One `LedgerEvent.close` at the last expiry
/// on the underlying closes the hedge. Margin rates are decimals of the hedge's
/// notional at its mark, and are the caller's.
///
/// Funding accrues from `rates`, each in force until the next and for at most
/// `max_rate_age`, or from `index`, with a level at every observation where a
/// size is held. Without either, state funding as events.
#[pyclass(
    name = "PerpetualHedge",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPerpetualHedge {
    contract: helixrs::LinearPerpetual,
    events: Vec<helixrs::LedgerEvent>,
    funding: Option<Funding>,
    initial_margin_rate: f64,
    maintenance_margin_rate: f64,
}

/// A source of funding, held until the replay reads it.
#[derive(Clone)]
enum Funding {
    Rates(Vec<helixrs::FundingRate>, SignedDuration),
    Index(Vec<helixrs::FundingIndex>),
}

impl PyPerpetualHedge {
    fn borrowed(&self) -> helixrs::PerpetualHedge<'_> {
        helixrs::PerpetualHedge {
            contract: &self.contract,
            events: &self.events,
            funding: self.funding.as_ref().map(|funding| match funding {
                Funding::Rates(rates, max_age) => helixrs::FundingSource::Rates {
                    rates,
                    max_age: *max_age,
                },
                Funding::Index(index) => helixrs::FundingSource::Index(index),
            }),
            initial_margin_rate: self.initial_margin_rate,
            maintenance_margin_rate: self.maintenance_margin_rate,
        }
    }
}

#[pymethods]
impl PyPerpetualHedge {
    #[new]
    #[pyo3(signature = (contract, events, *, initial_margin_rate, maintenance_margin_rate,
        rates = None, max_rate_age = None, index = None))]
    fn new(
        contract: PyLinearPerpetual,
        events: Vec<PyLedgerEvent>,
        initial_margin_rate: f64,
        maintenance_margin_rate: f64,
        rates: Option<Vec<PyFundingRate>>,
        max_rate_age: Option<SignedDuration>,
        index: Option<Vec<PyFundingIndex>>,
    ) -> PyResult<Self> {
        let funding = if rates.is_none() && max_rate_age.is_none() && index.is_none() {
            None
        } else {
            Some(with_source(rates, max_rate_age, index, |source| {
                Ok(match source {
                    helixrs::FundingSource::Rates { rates, max_age } => {
                        Funding::Rates(rates.to_vec(), max_age)
                    }
                    helixrs::FundingSource::Index(index) => Funding::Index(index.to_vec()),
                })
            })?)
        };
        Ok(Self {
            contract: contract.0,
            events: events.into_iter().map(|e| e.0).collect(),
            funding,
            initial_margin_rate,
            maintenance_margin_rate,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "PerpetualHedge({}, events={})",
            self.contract.terms().underlying,
            self.events.len()
        )
    }
}

/// A package and its hedges replayed. Amounts are in `settlement`.
#[pyclass(name = "DeltaHedgeReport", module = "helixio.risk", frozen)]
pub struct PyDeltaHedgeReport(helixrs::DeltaHedgeReport);

#[pymethods]
impl PyDeltaHedgeReport {
    fn __repr__(&self) -> String {
        format!(
            "DeltaHedgeReport(legs={}, hedges={}, rebalances={}, total={:.2})",
            self.0.legs.len(),
            self.0.hedges.len(),
            self.0.rebalances.len(),
            self.0.total()
        )
    }

    /// The asset every amount is in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }

    /// Interest on the cash of the legs and hedges.
    #[getter]
    fn interest(&self) -> f64 {
        self.0.interest
    }

    /// The P&L of the package and its hedges, interest included. It is the
    /// periods' P&L summed, and the legs', the hedges' and `interest` summed.
    fn total(&self) -> f64 {
        self.0.total()
    }

    /// The whole P&L by cause: `delta`, `gamma`, `theta`, `volatility`,
    /// `financing`, `funding`, `execution` and `residual`, which sum to `total`.
    fn attribution(&self) -> PyHedgeAttribution {
        PyHedgeAttribution(self.0.attribution())
    }

    /// The hedge on `underlying`, or `None` where there is none.
    fn hedge(&self, underlying: &str) -> Option<PyHedgePnl> {
        self.0.hedge(underlying).cloned().map(PyHedgePnl)
    }

    /// One row per period and underlying, in order of time: the `hedge_quantity`
    /// held, the `pnl` from marks and cash, and the eight causes that sum to it.
    /// A trade belongs to the period that starts at its observation. Times are
    /// RFC 3339 text in UTC.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// One row per leg: `entry_cash`, `exit_cash`, `funding` and `closing_value`
    /// less `fees` give its `pnl`. Cash is positive when received, and a perpetual
    /// pays none on entry.
    fn leg_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.leg_records())
    }

    /// One row per hedge trade: the size before and after, the `package_delta` and
    /// the `net_delta` it leaves, in units of the underlying, and the initial and
    /// maintenance margin before and after it, with their change. `time` is
    /// RFC 3339 text in UTC.
    fn rebalance_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.rebalance_records())
    }
}

/// A P&L by cause. The eight amounts sum to `total`.
#[pyclass(name = "HedgeAttribution", module = "helixio.risk", frozen)]
pub struct PyHedgeAttribution(helixrs::HedgeAttribution);

#[pymethods]
impl PyHedgeAttribution {
    fn __repr__(&self) -> String {
        format!(
            "HedgeAttribution(total={:.2}, residual={:.2})",
            self.0.total(),
            self.0.residual
        )
    }

    /// The options' first-order move with their forwards, and the whole price move
    /// of the hedge and of any spot or perpetual leg.
    #[getter]
    fn delta(&self) -> f64 {
        self.0.delta
    }

    /// The options' second-order move with their forwards.
    #[getter]
    fn gamma(&self) -> f64 {
        self.0.gamma
    }

    /// Time passing, with the forwards and volatilities held.
    #[getter]
    fn theta(&self) -> f64 {
        self.0.theta
    }

    /// The options' move with their volatilities, to second order.
    #[getter]
    fn volatility(&self) -> f64 {
        self.0.volatility
    }

    /// Interest on cash, and the change in the options' discount factors.
    #[getter]
    fn financing(&self) -> f64 {
        self.0.financing
    }

    /// Funding of the hedge and of any perpetual leg, positive when received.
    #[getter]
    fn funding(&self) -> f64 {
        self.0.funding
    }

    /// What trades cost against the mark at their time, and every fee. Negative
    /// when it costs.
    #[getter]
    fn execution(&self) -> f64 {
        self.0.execution
    }

    /// The rest: cross effects, terms beyond second order, and what option marks
    /// did beyond the model.
    #[getter]
    fn residual(&self) -> f64 {
        self.0.residual
    }

    /// The eight amounts summed.
    fn total(&self) -> f64 {
        self.0.total()
    }
}

/// One hedge over the whole replay.
#[pyclass(name = "HedgePnl", module = "helixio.risk", frozen)]
pub struct PyHedgePnl(helixrs::HedgePnl);

#[pymethods]
impl PyHedgePnl {
    fn __repr__(&self) -> String {
        format!("HedgePnl({}, pnl={:.2})", self.0.underlying, self.0.pnl)
    }

    /// The underlying.
    #[getter]
    fn underlying(&self) -> &str {
        &self.0.underlying
    }

    /// Its balances at the end, and every event applied.
    #[getter]
    fn ledger(&self) -> PyPerpetualLedger {
        PyPerpetualLedger(self.0.ledger.clone())
    }

    /// When it was closed at expiry. `None` if it was flat by then, or the replay
    /// ended before.
    #[getter]
    fn closed_at(&self) -> Option<Timestamp> {
        self.0.closed_at
    }

    /// Its P&L, without cash paid in or withdrawn.
    #[getter]
    fn pnl(&self) -> f64 {
        self.0.pnl
    }
}

/// Replays `package` and its perpetual `hedges` from the first of `observations`,
/// included, to `end`, excluded, and splits the P&L by cause.
///
/// `executions` has one entry per leg, in the package's order. Each hedge is on
/// a different underlying that the package holds. An option settles at the mark
/// observed at its expiry, so every expiry and every hedge trade needs an
/// observation at its time. End the replay after the last expiry for the hedge
/// to be closed, or at the last observation while legs are held. A mark or
/// option market may be up to `max_mark_age` old and may not come after its
/// observation.
///
/// Raises `ValueError` for an input that is invalid or missing, and for a hedge
/// that is not closed once at expiry. Times need a time zone.
#[pyfunction]
#[pyo3(signature = (package, executions, hedges, observations, end, *, max_mark_age))]
pub(crate) fn replay_delta_hedge(
    package: &PyOptionPackage,
    executions: Vec<PyLegExecution>,
    hedges: Vec<PyPerpetualHedge>,
    observations: Vec<PyPackageObservation>,
    end: Timestamp,
    max_mark_age: SignedDuration,
) -> PyResult<PyDeltaHedgeReport> {
    let executions: Vec<_> = executions.into_iter().map(|e| e.0).collect();
    let observations: Vec<_> = observations.into_iter().map(|o| o.0).collect();
    let hedges: Vec<_> = hedges.iter().map(PyPerpetualHedge::borrowed).collect();
    helixrs::replay_delta_hedge(
        &package.0,
        &executions,
        &hedges,
        &observations,
        end,
        max_mark_age,
    )
    .map(PyDeltaHedgeReport)
    .map_err(value_err)
}
