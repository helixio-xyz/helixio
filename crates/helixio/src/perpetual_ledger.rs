//! A perpetual position's balances, replayed from its events.

use helixrs::LedgerEventKind;
use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::funding::{PyFundingAccrual, PyFundingIndex, PyFundingRate, with_source};
use crate::intraday::PyFundingPayment;
use crate::perpetual_contract::PerpetualArg;
use crate::records;

/// One event of a perpetual position, made by one of the static methods.
///
/// `id` is the caller's, unique within the position. Events at one time apply
/// in order of `sequence`, lowest first, then in the order given. With a
/// `settlement_price`, accrued funding and the P&L of the whole size held, up to
/// that price, are paid into cash before the event applies. Sizes are signed,
/// positive for a buy or a size received. Times need a time zone.
#[pyclass(name = "LedgerEvent", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyLedgerEvent(pub(crate) helixrs::LedgerEvent);

fn event(
    id: String,
    time: Timestamp,
    settlement_price: Option<f64>,
    sequence: i64,
    kind: LedgerEventKind,
) -> PyLedgerEvent {
    PyLedgerEvent(helixrs::LedgerEvent {
        id,
        time,
        sequence,
        settlement_price,
        kind,
    })
}

#[pymethods]
impl PyLedgerEvent {
    fn __repr__(&self) -> String {
        format!(
            "LedgerEvent({}, {}, {})",
            self.0.kind.name(),
            self.0.id,
            self.0.time
        )
    }

    /// A trade. It may increase, reduce or reverse the position. `fee` is
    /// positive when paid.
    #[staticmethod]
    #[pyo3(signature = (id, time, quantity, price, *, fee = 0.0, settlement_price = None, sequence = 0))]
    fn trade(
        id: String,
        time: Timestamp,
        quantity: f64,
        price: f64,
        fee: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Trade {
            quantity,
            price,
            fee,
        };
        event(id, time, settlement_price, sequence, kind)
    }

    /// A forced trade. It must reduce the position, and cannot reverse it.
    /// `fee` includes any penalty.
    #[staticmethod]
    #[pyo3(signature = (id, time, quantity, price, *, fee = 0.0, settlement_price = None, sequence = 0))]
    fn liquidation(
        id: String,
        time: Timestamp,
        quantity: f64,
        price: f64,
        fee: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Liquidation {
            quantity,
            price,
            fee,
        };
        event(id, time, settlement_price, sequence, kind)
    }

    /// A trade of the whole size held.
    #[staticmethod]
    #[pyo3(signature = (id, time, price, *, fee = 0.0, settlement_price = None, sequence = 0))]
    fn close(
        id: String,
        time: Timestamp,
        price: f64,
        fee: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Close { price, fee };
        event(id, time, settlement_price, sequence, kind)
    }

    /// A size moved in or out without a trade. It pays no cash, and what is
    /// unsettled on a size sent leaves with it. A size received needs the
    /// `average_entry` and `received_settlement_price` that come with it. Use
    /// one `price` in both accounts.
    #[staticmethod]
    #[pyo3(signature = (id, time, quantity, price, *, average_entry = None,
        received_settlement_price = None, settlement_price = None, sequence = 0))]
    #[allow(clippy::too_many_arguments)]
    fn transfer(
        id: String,
        time: Timestamp,
        quantity: f64,
        price: f64,
        average_entry: Option<f64>,
        received_settlement_price: Option<f64>,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Transfer {
            quantity,
            price,
            average_entry,
            received_settlement_price,
        };
        event(id, time, settlement_price, sequence, kind)
    }

    /// Accrued funding and P&L paid into cash with no other change.
    #[staticmethod]
    #[pyo3(signature = (id, time, settlement_price, *, sequence = 0))]
    fn settlement(id: String, time: Timestamp, settlement_price: f64, sequence: i64) -> Self {
        let kind = LedgerEventKind::Settlement;
        event(id, time, Some(settlement_price), sequence, kind)
    }

    /// Cash paid in, positive, or withdrawn, negative. It is not P&L.
    #[staticmethod]
    #[pyo3(signature = (id, time, amount, *, settlement_price = None, sequence = 0))]
    fn cash(
        id: String,
        time: Timestamp,
        amount: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Cash { amount };
        event(id, time, settlement_price, sequence, kind)
    }

    /// Funding paid as a stated amount, positive when received, where `replay`
    /// is given no rates or index. It is refused while no size is held.
    #[staticmethod]
    #[pyo3(signature = (id, time, amount, *, settlement_price = None, sequence = 0))]
    fn funding(
        id: String,
        time: Timestamp,
        amount: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Funding { amount };
        event(id, time, settlement_price, sequence, kind)
    }

    /// A fee apart from any trade, positive when paid.
    #[staticmethod]
    #[pyo3(signature = (id, time, amount, *, settlement_price = None, sequence = 0))]
    fn fee(
        id: String,
        time: Timestamp,
        amount: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Fee { amount };
        event(id, time, settlement_price, sequence, kind)
    }

    /// Interest on what was borrowed to hold the position, positive when paid.
    #[staticmethod]
    #[pyo3(signature = (id, time, amount, *, settlement_price = None, sequence = 0))]
    fn borrowing(
        id: String,
        time: Timestamp,
        amount: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Borrowing { amount };
        event(id, time, settlement_price, sequence, kind)
    }

    /// Collateral other than cash moved in, positive, or out, at its value in the
    /// settlement asset. It changes neither cash nor P&L.
    #[staticmethod]
    #[pyo3(signature = (id, time, amount, *, settlement_price = None, sequence = 0))]
    fn collateral(
        id: String,
        time: Timestamp,
        amount: f64,
        settlement_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        let kind = LedgerEventKind::Collateral { amount };
        event(id, time, settlement_price, sequence, kind)
    }
}

/// One perpetual position's size, prices and cash at one time.
///
/// It opens flat, or with `quantity` and its `average_entry` and
/// `settlement_price`. The average entry is what the size was traded at; the
/// settlement price is what its P&L was last paid up to. `replay` gives the
/// ledger at a later time and leaves this one as it is.
///
/// `contract` is linear, inverse or quanto. An inverse contract's average entry
/// and settlement price are harmonic averages, which keep its P&L.
///
/// Amounts are in the contract's settlement asset. Raises `ValueError` for an
/// invalid opening balance. `time` needs a time zone.
#[pyclass(name = "PerpetualLedger", module = "helixio.risk", frozen)]
pub struct PyPerpetualLedger(pub(crate) helixrs::PerpetualLedger);

#[pymethods]
impl PyPerpetualLedger {
    #[new]
    #[pyo3(signature = (contract, time, *, quantity = 0.0, average_entry = None,
        settlement_price = None, pending_funding = 0.0, cash = 0.0))]
    fn new(
        contract: PerpetualArg,
        time: Timestamp,
        quantity: f64,
        average_entry: Option<f64>,
        settlement_price: Option<f64>,
        pending_funding: f64,
        cash: f64,
    ) -> PyResult<Self> {
        let opening = helixrs::LedgerBalance {
            quantity,
            average_entry,
            settlement_price,
            pending_funding,
            cash,
            ..helixrs::LedgerBalance::default()
        };
        helixrs::PerpetualLedger::new(contract, time, opening)
            .map(Self)
            .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        let balance = self.0.balance();
        format!(
            "PerpetualLedger({}, quantity={}, cash={:.2}, pending_funding={:.2})",
            self.0.time(),
            balance.quantity,
            balance.cash,
            balance.pending_funding
        )
    }

    /// The ledger at `end`, excluded, after `events` in any order.
    ///
    /// An event already applied, here or in an earlier replay, is ignored. A
    /// different event with its `id` is refused, and so is a new event before
    /// this ledger's time.
    ///
    /// Funding accrues on the size held from `rates`, each in force until the
    /// next and for at most `max_rate_age`, or from `index`, with a level at each
    /// end and at each event that settles or changes a held size. Without
    /// either, state funding as events. Raises `ValueError` for an input it
    /// refuses.
    #[pyo3(signature = (events, end, *, rates = None, max_rate_age = None, index = None))]
    fn replay(
        &self,
        events: Vec<PyLedgerEvent>,
        end: Timestamp,
        rates: Option<Vec<PyFundingRate>>,
        max_rate_age: Option<SignedDuration>,
        index: Option<Vec<PyFundingIndex>>,
    ) -> PyResult<Self> {
        let events: Vec<_> = events.into_iter().map(|e| e.0).collect();
        let replay = |source: Option<helixrs::FundingSource<'_>>| {
            self.0
                .replay(&events, source, end)
                .map(Self)
                .map_err(value_err)
        };
        if rates.is_none() && max_rate_age.is_none() && index.is_none() {
            return replay(None);
        }
        with_source(rates, max_rate_age, index, |source| replay(Some(source)))
    }

    /// The time the balances are at.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time()
    }

    /// The signed size held, positive for long.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.balance().quantity
    }

    /// The average price the size held was traded at. `None` when flat.
    #[getter]
    fn average_entry(&self) -> Option<f64> {
        self.0.balance().average_entry
    }

    /// The price the P&L of the size held was last paid up to, averaged where
    /// parts of the size differ. `None` when flat.
    #[getter]
    fn settlement_price(&self) -> Option<f64> {
        self.0.balance().settlement_price
    }

    /// Funding accrued and not yet settled, positive when owed to the position.
    #[getter]
    fn pending_funding(&self) -> f64 {
        self.0.balance().pending_funding
    }

    /// The settled cash.
    #[getter]
    fn cash(&self) -> f64 {
        self.0.balance().cash
    }

    /// Trading P&L paid into cash since the opening, before fees.
    #[getter]
    fn trading_settled(&self) -> f64 {
        self.0.balance().trading_settled
    }

    /// Funding paid into cash since the opening, positive when received.
    #[getter]
    fn funding_settled(&self) -> f64 {
        self.0.balance().funding_settled
    }

    /// Fees since the opening, positive when paid.
    #[getter]
    fn fees(&self) -> f64 {
        self.0.balance().fees
    }

    /// Cash paid in less cash withdrawn since the opening.
    #[getter]
    fn cash_moved(&self) -> f64 {
        self.0.balance().cash_moved
    }

    /// Interest paid on borrowing since the opening, positive when paid.
    #[getter]
    fn borrowing(&self) -> f64 {
        self.0.balance().borrowing
    }

    /// The value of collateral other than cash moved in less that moved out since
    /// the opening. It is no part of `cash`.
    #[getter]
    fn collateral_moved(&self) -> f64 {
        self.0.balance().collateral_moved
    }

    /// Unsettled P&L that left with transfers since the opening, less what
    /// arrived with them.
    #[getter]
    fn unsettled_transferred(&self) -> f64 {
        self.0.balance().unsettled_transferred
    }

    /// P&L since the opening on sizes closed by trades, from the average entry
    /// and before fees. `trading_settled` also counts P&L settled on a size
    /// still held.
    #[getter]
    fn realised(&self) -> f64 {
        self.0.balance().realised
    }

    /// The funding paid by the events in `records`, one payment per event that
    /// paid any, in the order they applied.
    fn funding_history(&self) -> Vec<PyFundingPayment> {
        let history = self.0.funding_history();
        history.into_iter().map(PyFundingPayment).collect()
    }

    /// Funding settled and pending together, positive when received.
    fn cumulative_funding(&self) -> f64 {
        self.0.cumulative_funding()
    }

    /// What the size held would accrue from the ledger's time to `end`, paid at
    /// each of `payments`, if the size never changed.
    ///
    /// The rates or index are the caller's assumption, given as in `replay`. It
    /// opens at zero: what is pending now is not in it, and it is in no balance.
    /// A flat position projects nothing.
    #[pyo3(signature = (end, *, rates = None, max_rate_age = None, index = None, payments = None))]
    fn project_funding(
        &self,
        end: Timestamp,
        rates: Option<Vec<PyFundingRate>>,
        max_rate_age: Option<SignedDuration>,
        index: Option<Vec<PyFundingIndex>>,
        payments: Option<Vec<Timestamp>>,
    ) -> PyResult<PyFundingAccrual> {
        let payments = payments.unwrap_or_default();
        with_source(rates, max_rate_age, index, |source| {
            self.0
                .project_funding(source, &payments, end)
                .map(PyFundingAccrual)
                .map_err(value_err)
        })
    }

    /// The P&L of the size held from its settlement price to `mark`: what a
    /// settlement there would pay, funding apart.
    fn unsettled(&self, mark: f64) -> f64 {
        self.0.unsettled(mark)
    }

    /// The P&L of the size held from its average entry to `mark`. Part of it may
    /// be settled already.
    fn unrealised(&self, mark: f64) -> f64 {
        self.0.unrealised(mark)
    }

    /// Cash, accrued funding and unsettled P&L at `mark` together.
    fn equity(&self, mark: f64) -> f64 {
        self.0.equity(mark)
    }

    /// One row per event applied, in the order applied. `trading`, `funding` and
    /// `cash_moved` are paid into cash and `fee` and `borrowing` out of it. `quantity`, the
    /// prices and `cash` are after the event. `time` is RFC 3339 text in UTC,
    /// and a price is `nan` when flat.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}
