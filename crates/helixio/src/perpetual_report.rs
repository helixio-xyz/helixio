//! A perpetual position's valuation, its P&L by trade and its venue statement.

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::perpetual_ledger::PyPerpetualLedger;
use crate::records;

/// Prices of one perpetual at one time, by kind, in its quote asset.
///
/// `index` is what funding and basis are measured from and `spot` the
/// underlying's spot price. `last`, `mid`, `impact_bid` and `impact_ask` are the
/// contract's. `mark` is the venue's, `settlement` is what a settlement under
/// the contract pays up to, and `theoretical` is the caller's fair price. None is
/// ever read in place of another. `time` needs a time zone.
#[pyclass(
    name = "PerpetualPrices",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPerpetualPrices(helixrs::PerpetualPrices);

#[pymethods]
impl PyPerpetualPrices {
    #[new]
    #[pyo3(signature = (time, *, index = None, spot = None, last = None, mid = None,
        impact_bid = None, impact_ask = None, mark = None, settlement = None,
        theoretical = None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        time: Timestamp,
        index: Option<f64>,
        spot: Option<f64>,
        last: Option<f64>,
        mid: Option<f64>,
        impact_bid: Option<f64>,
        impact_ask: Option<f64>,
        mark: Option<f64>,
        settlement: Option<f64>,
        theoretical: Option<f64>,
    ) -> Self {
        Self(helixrs::PerpetualPrices {
            time,
            index,
            spot,
            last,
            mid,
            impact_bid,
            impact_ask,
            mark,
            settlement,
            theoretical,
        })
    }

    fn __repr__(&self) -> String {
        format!("PerpetualPrices({})", self.0.time)
    }
}

/// A perpetual position at one set of prices. Amounts are in the settlement
/// asset. A figure whose price was not given is `None`.
#[pyclass(name = "PerpetualValuation", module = "helixio.risk", frozen)]
pub struct PyPerpetualValuation(helixrs::PerpetualValuation);

#[pymethods]
impl PyPerpetualValuation {
    fn __repr__(&self) -> String {
        format!(
            "PerpetualValuation(quantity={}, unrealised={:.2}, equity={:.2})",
            self.0.quantity, self.0.unrealised, self.0.equity
        )
    }

    /// The signed size held.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.quantity
    }

    /// The signed notional at the mark.
    #[getter]
    fn notional(&self) -> f64 {
        self.0.notional
    }

    /// The mark-to-market P&L from the average entry to the mark. Part of it may
    /// be settled already.
    #[getter]
    fn unrealised(&self) -> f64 {
        self.0.unrealised
    }

    /// The P&L from the last settlement price to the mark.
    #[getter]
    fn unsettled(&self) -> f64 {
        self.0.unsettled
    }

    /// Cash, accrued funding and unsettled P&L together.
    #[getter]
    fn equity(&self) -> f64 {
        self.0.equity
    }

    /// The mark less the index.
    #[getter]
    fn mark_basis(&self) -> Option<f64> {
        self.0.mark_basis
    }

    /// The theoretical price less the index.
    #[getter]
    fn fair_basis(&self) -> Option<f64> {
        self.0.fair_basis
    }

    /// The premium of the impact prices to spot, a decimal of spot.
    #[getter]
    fn premium(&self) -> Option<f64> {
        self.0.premium
    }

    /// The change in funding received over `funding_hours` if the hourly rate
    /// were one basis point higher, on the notional at the index. It is negative
    /// for a long position.
    #[getter]
    fn funding_sensitivity(&self) -> Option<f64> {
        self.0.funding_sensitivity
    }

    /// What a settlement at the settlement price would pay, accrued funding
    /// included.
    #[getter]
    fn settlement_amount(&self) -> Option<f64> {
        self.0.settlement_amount
    }

    /// One row per price given: its `kind`, the `price`, its `basis` to the index
    /// and the `unrealised` P&L it gives. The basis is `nan` without an index.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}

/// Values the position in `ledger` at `prices`, which may be up to
/// `max_price_age` old at the ledger's time. `funding_hours` is how long the
/// size is held for in `funding_sensitivity`.
///
/// Raises `ValueError` for a price that is not positive, too old or later than
/// the ledger, and for a size held without a mark.
#[pyfunction]
#[pyo3(signature = (ledger, prices, *, funding_hours, max_price_age))]
pub(crate) fn value_perpetual(
    ledger: &PyPerpetualLedger,
    prices: &PyPerpetualPrices,
    funding_hours: f64,
    max_price_age: SignedDuration,
) -> PyResult<PyPerpetualValuation> {
    helixrs::value_perpetual(&ledger.0, &prices.0, funding_hours, max_price_age)
        .map(PyPerpetualValuation)
        .map_err(value_err)
}

/// One perpetual trade's P&L and movements between two times, in the settlement
/// asset. `fees` and `borrowing` are positive when paid, and the rest when
/// received.
///
/// `closing_cash` is `opening_cash` plus `trading_settled`, `funding_settled` and
/// `cash_moved` less `fees` and `borrowing`.
#[pyclass(
    name = "TradeAttribution",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyTradeAttribution(helixrs::TradeAttribution);

#[pymethods]
impl PyTradeAttribution {
    fn __repr__(&self) -> String {
        format!(
            "TradeAttribution({}, {}, total={:.2})",
            self.0.trade,
            self.0.instrument,
            self.0.total()
        )
    }

    /// The caller's name for the trade.
    #[getter]
    fn trade(&self) -> &str {
        &self.0.trade
    }

    /// The instrument, as the venue's statement names it.
    #[getter]
    fn instrument(&self) -> &str {
        &self.0.instrument
    }

    /// The asset every amount is in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }

    /// The time it opens at.
    #[getter]
    fn start(&self) -> Timestamp {
        self.0.start
    }

    /// The time it closes at.
    #[getter]
    fn end(&self) -> Timestamp {
        self.0.end
    }

    /// The signed size at the end.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.quantity
    }

    /// Trading P&L paid into cash.
    #[getter]
    fn trading_settled(&self) -> f64 {
        self.0.trading_settled
    }

    /// Trading P&L earned and not paid: the change in unsettled P&L, with what
    /// left in transfers added back.
    #[getter]
    fn trading_unsettled(&self) -> f64 {
        self.0.trading_unsettled
    }

    /// Funding paid into cash.
    #[getter]
    fn funding_settled(&self) -> f64 {
        self.0.funding_settled
    }

    /// The change in funding accrued and not paid.
    #[getter]
    fn funding_unsettled(&self) -> f64 {
        self.0.funding_unsettled
    }

    /// Funding accrued and not paid at the end.
    #[getter]
    fn pending_funding(&self) -> f64 {
        self.0.pending_funding
    }

    /// Fees paid.
    #[getter]
    fn fees(&self) -> f64 {
        self.0.fees
    }

    /// Interest paid on borrowing.
    #[getter]
    fn borrowing(&self) -> f64 {
        self.0.borrowing
    }

    /// Cash paid in less cash withdrawn. It is not P&L.
    #[getter]
    fn cash_moved(&self) -> f64 {
        self.0.cash_moved
    }

    /// Collateral other than cash moved in less that moved out. It is neither
    /// P&L nor cash.
    #[getter]
    fn collateral_moved(&self) -> f64 {
        self.0.collateral_moved
    }

    /// The settled cash at the start.
    #[getter]
    fn opening_cash(&self) -> f64 {
        self.0.opening_cash
    }

    /// The settled cash at the end.
    #[getter]
    fn closing_cash(&self) -> f64 {
        self.0.closing_cash
    }

    /// Trading P&L, settled or not, before fees.
    fn trading(&self) -> f64 {
        self.0.trading()
    }

    /// Funding, settled or not.
    fn funding(&self) -> f64 {
        self.0.funding()
    }

    /// The P&L: trading and funding less fees and borrowing.
    fn total(&self) -> f64 {
        self.0.total()
    }
}

/// Splits what `trade` earned between two of its ledgers. `closing` is `opening`
/// replayed further, and a mark is needed at an end where a size is held.
///
/// Raises `ValueError` where the ledgers are not one trade's or a mark is
/// missing.
#[pyfunction]
#[pyo3(signature = (trade, instrument, opening, closing, *, opening_mark = None, closing_mark = None))]
pub(crate) fn attribute_perpetual(
    trade: &str,
    instrument: &str,
    opening: &PyPerpetualLedger,
    closing: &PyPerpetualLedger,
    opening_mark: Option<f64>,
    closing_mark: Option<f64>,
) -> PyResult<PyTradeAttribution> {
    helixrs::attribute_perpetual(
        trade,
        instrument,
        &opening.0,
        &closing.0,
        opening_mark,
        closing_mark,
    )
    .map(PyTradeAttribution)
    .map_err(value_err)
}

/// A venue's statement of one subaccount from `start` to `end`.
///
/// `positions` gives the signed size of every instrument held at the end, and one
/// left out is taken as flat. An amount left as `None` is one the venue does not
/// state, and is not compared. Names and signs are as in `TradeAttribution`.
/// Times need a time zone.
#[pyclass(name = "SubaccountStatement", module = "helixio.risk", frozen)]
pub struct PySubaccountStatement(helixrs::SubaccountStatement);

#[pymethods]
impl PySubaccountStatement {
    #[new]
    #[pyo3(signature = (subaccount, settlement, start, end, *, positions, opening_cash = None,
        trading_settled = None, funding_settled = None, fees = None, borrowing = None,
        cash_moved = None, collateral_moved = None, closing_cash = None,
        pending_funding = None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        subaccount: String,
        settlement: String,
        start: Timestamp,
        end: Timestamp,
        positions: HashMap<String, f64>,
        opening_cash: Option<f64>,
        trading_settled: Option<f64>,
        funding_settled: Option<f64>,
        fees: Option<f64>,
        borrowing: Option<f64>,
        cash_moved: Option<f64>,
        collateral_moved: Option<f64>,
        closing_cash: Option<f64>,
        pending_funding: Option<f64>,
    ) -> Self {
        Self(helixrs::SubaccountStatement {
            subaccount,
            settlement,
            start,
            end,
            positions: positions
                .into_iter()
                .map(|(instrument, quantity)| helixrs::StatementPosition {
                    instrument,
                    quantity,
                })
                .collect(),
            opening_cash,
            trading_settled,
            funding_settled,
            fees,
            borrowing,
            cash_moved,
            collateral_moved,
            closing_cash,
            pending_funding,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "SubaccountStatement({}, {}, {} to {})",
            self.0.subaccount, self.0.settlement, self.0.start, self.0.end
        )
    }
}

/// One figure of a subaccount beside its statement's.
#[pyclass(name = "StatementLine", module = "helixio.risk", frozen)]
pub struct PyStatementLine(helixrs::StatementLine);

#[pymethods]
impl PyStatementLine {
    fn __repr__(&self) -> String {
        format!(
            "StatementLine({}, trades={}, statement={})",
            self.0.instrument.as_deref().unwrap_or(self.0.item),
            self.0.trades,
            self.0
                .statement
                .map_or_else(|| "None".to_owned(), |s| s.to_string())
        )
    }

    /// `quantity`, or the name of an amount in `SubaccountStatement`.
    #[getter]
    fn item(&self) -> &'static str {
        self.0.item
    }

    /// The instrument, for a quantity.
    #[getter]
    fn instrument(&self) -> Option<&str> {
        self.0.instrument.as_deref()
    }

    /// The trades summed.
    #[getter]
    fn trades(&self) -> f64 {
        self.0.trades
    }

    /// The statement's figure, or `None` where it states none.
    #[getter]
    fn statement(&self) -> Option<f64> {
        self.0.statement
    }

    /// The statement less the trades. `None` where the statement is silent.
    fn difference(&self) -> Option<f64> {
        self.0.difference()
    }
}

/// A subaccount's trades beside its statement, with the trades kept.
#[pyclass(name = "SubaccountReconciliation", module = "helixio.risk", frozen)]
pub struct PySubaccountReconciliation(helixrs::SubaccountReconciliation);

#[pymethods]
impl PySubaccountReconciliation {
    fn __repr__(&self) -> String {
        format!(
            "SubaccountReconciliation({}, {}, trades={})",
            self.0.subaccount,
            self.0.settlement,
            self.0.trades.len()
        )
    }

    /// The subaccount.
    #[getter]
    fn subaccount(&self) -> &str {
        &self.0.subaccount
    }

    /// The asset every amount is in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }

    /// The trades, as given.
    #[getter]
    fn trades(&self) -> Vec<PyTradeAttribution> {
        self.0
            .trades
            .iter()
            .cloned()
            .map(PyTradeAttribution)
            .collect()
    }

    /// The lines that differ from the statement by more than `tolerance`, either
    /// way. A line the statement is silent on is not among them.
    fn differences(&self, tolerance: f64) -> Vec<PyStatementLine> {
        self.0
            .differences(tolerance)
            .into_iter()
            .cloned()
            .map(PyStatementLine)
            .collect()
    }

    /// One row per line. `difference` is the statement less the trades. It and
    /// `statement` are `nan` where the statement is silent, and `instrument` is
    /// empty for an amount.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// One row per trade, its P&L in `total` and the parts of it beside the cash
    /// and collateral moved.
    fn trade_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.trade_records())
    }
}

/// Compares the `trades` of one subaccount with its `statement`. Cash that
/// belongs to no trade can be held in a ledger that never trades and given as a
/// trade of its own.
///
/// Raises `ValueError` for a repeated trade, or one in another asset or over
/// another window than the statement.
#[pyfunction]
pub(crate) fn reconcile_subaccount(
    trades: Vec<PyTradeAttribution>,
    statement: &PySubaccountStatement,
) -> PyResult<PySubaccountReconciliation> {
    let trades: Vec<_> = trades.into_iter().map(|t| t.0).collect();
    helixrs::reconcile_subaccount(&trades, &statement.0)
        .map(PySubaccountReconciliation)
        .map_err(value_err)
}
