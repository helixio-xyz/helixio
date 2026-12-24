//! P&L between two UTC times, and the perpetual contract it reads.

use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::records;

/// A linear perpetual future on any underlying, with no expiry.
///
/// `multiplier` is units of the underlying per contract. `quote` and
/// `settlement` name assets, such as `"USDC"`, and must match: inverse and
/// quanto contracts raise `ValueError`. `quantity_increment` is the smallest
/// step in size, where the venue states one.
#[pyclass(
    name = "LinearPerpetual",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyLinearPerpetual(helixrs::LinearPerpetual);

#[pymethods]
impl PyLinearPerpetual {
    #[new]
    #[pyo3(signature = (underlying, *, quote, settlement, multiplier = 1.0, quantity_increment = None))]
    fn new(
        underlying: String,
        quote: String,
        settlement: String,
        multiplier: f64,
        quantity_increment: Option<f64>,
    ) -> PyResult<Self> {
        helixrs::LinearPerpetual::new(helixrs::LinearPerpetualTerms {
            underlying,
            quote,
            settlement,
            multiplier,
            quantity_increment,
        })
        .map(Self)
        .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        let t = self.0.terms();
        format!(
            "LinearPerpetual({}, quote={}, settlement={}, multiplier={})",
            t.underlying, t.quote, t.settlement, t.multiplier
        )
    }

    /// What the contract is on.
    #[getter]
    fn underlying(&self) -> &str {
        &self.0.terms().underlying
    }

    /// The asset prices are quoted in.
    #[getter]
    fn quote(&self) -> &str {
        &self.0.terms().quote
    }

    /// The asset P&L, funding and fees are paid in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.terms().settlement
    }

    /// Units of the underlying per contract.
    #[getter]
    fn multiplier(&self) -> f64 {
        self.0.terms().multiplier
    }

    /// The smallest step in size, in contracts, or `None`.
    #[getter]
    fn quantity_increment(&self) -> Option<f64> {
        self.0.terms().quantity_increment
    }

    /// Raises `ValueError` unless `quantity` is finite and a whole number of
    /// quantity increments.
    fn check_quantity(&self, quantity: f64) -> PyResult<()> {
        self.0.check_quantity(quantity).map_err(value_err)
    }

    /// The signed notional of `quantity` contracts at `price`, in the
    /// settlement asset.
    fn notional(&self, quantity: f64, price: f64) -> f64 {
        self.0.notional(quantity, price)
    }
}

/// An asset owned outright and the asset it is priced in, such as `"ETH"` in
/// `"USDC"`. For currencies settled on a spot date, see the FX products.
#[pyclass(name = "SpotPair", module = "helixio.products", frozen, from_py_object)]
#[derive(Clone)]
pub struct PySpotPair(helixrs::SpotPair);

#[pymethods]
impl PySpotPair {
    #[new]
    fn new(base: String, quote: String) -> PyResult<Self> {
        helixrs::SpotPair::new(base, quote)
            .map(Self)
            .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        format!("SpotPair({}, {})", self.0.base(), self.0.quote())
    }

    /// The asset held.
    #[getter]
    fn base(&self) -> &str {
        self.0.base()
    }

    /// The asset it is priced in.
    #[getter]
    fn quote(&self) -> &str {
        self.0.quote()
    }
}

/// Either contract a position can hold.
#[derive(FromPyObject)]
pub(crate) enum ContractArg {
    Perpetual(PyLinearPerpetual),
    Spot(PySpotPair),
}

/// A price and the time it was observed. The time needs a time zone.
#[pyclass(name = "MarkPrice", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyMarkPrice(helixrs::MarkPrice);

#[pymethods]
impl PyMarkPrice {
    #[new]
    fn new(time: Timestamp, price: f64) -> Self {
        Self(helixrs::MarkPrice { time, price })
    }

    fn __repr__(&self) -> String {
        format!("MarkPrice({}, {})", self.0.time, self.0.price)
    }
}

/// One execution. `quantity` is signed, positive for a buy. `fee` is the
/// amount paid, so a rebate is negative. `base_fee` is a fee taken out of the
/// asset traded, for spot: it reduces the holding and is charged at `price`.
/// `reference_price` is fair value when it traded; without it the fill's edge
/// is unavailable. `sequence`
/// is its place among fills and transfers at one time, the lower first; where
/// equal, fills come first.
#[pyclass(name = "PositionFill", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyPositionFill(helixrs::PositionFill);

#[pymethods]
impl PyPositionFill {
    #[new]
    #[pyo3(signature = (time, quantity, price, *, fee = 0.0, base_fee = 0.0, reference_price = None, sequence = 0))]
    fn new(
        time: Timestamp,
        quantity: f64,
        price: f64,
        fee: f64,
        base_fee: f64,
        reference_price: Option<f64>,
        sequence: i64,
    ) -> Self {
        Self(helixrs::PositionFill {
            time,
            quantity,
            price,
            fee,
            base_fee,
            reference_price,
            sequence,
        })
    }

    fn __repr__(&self) -> String {
        let f = &self.0;
        format!("PositionFill({}, {} @ {})", f.time, f.quantity, f.price)
    }
}

/// A position moved between accounts without a trade. `quantity` is signed,
/// positive when received. Give both accounts the same `price`.
/// `average_entry` comes with a size received; a size sent leaves at the
/// position's own average entry. `sequence`
/// is its place among fills and transfers at one time, the lower first; where
/// equal, fills come first.
#[pyclass(
    name = "PositionTransfer",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPositionTransfer(helixrs::PositionTransfer);

#[pymethods]
impl PyPositionTransfer {
    #[new]
    #[pyo3(signature = (time, quantity, price, *, average_entry = None, sequence = 0))]
    fn new(
        time: Timestamp,
        quantity: f64,
        price: f64,
        average_entry: Option<f64>,
        sequence: i64,
    ) -> Self {
        Self(helixrs::PositionTransfer {
            time,
            quantity,
            price,
            average_entry,
            sequence,
        })
    }

    fn __repr__(&self) -> String {
        let t = &self.0;
        format!("PositionTransfer({}, {} @ {})", t.time, t.quantity, t.price)
    }
}

/// Funding in the settlement asset, positive when received.
#[pyclass(
    name = "FundingPayment",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyFundingPayment(helixrs::FundingPayment);

#[pymethods]
impl PyFundingPayment {
    #[new]
    fn new(time: Timestamp, amount: f64) -> Self {
        Self(helixrs::FundingPayment { time, amount })
    }

    fn __repr__(&self) -> String {
        format!("FundingPayment({}, {})", self.0.time, self.0.amount)
    }
}

/// A fee charged on a position apart from any fill, such as a liquidation
/// penalty, in the settlement asset. `amount` is positive when paid.
#[pyclass(name = "FeePayment", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyFeePayment(helixrs::FeePayment);

#[pymethods]
impl PyFeePayment {
    #[new]
    fn new(time: Timestamp, amount: f64) -> Self {
        Self(helixrs::FeePayment { time, amount })
    }

    fn __repr__(&self) -> String {
        format!("FeePayment({}, {})", self.0.time, self.0.amount)
    }
}

/// One position over a window: the signed size and mark at each end, and the
/// fills, transfers, funding and other fees in between.
///
/// `contract` is a `LinearPerpetual` or a `SpotPair`. A spot holding takes no
/// funding. It may be negative, and interest on an asset borrowed is then given
/// in `fees`. A mark is needed where the size beside it is not zero.
/// `opening_average_entry` is needed for realised and unrealised P&L unless
/// the position opened flat. Cash from a venue settling a perpetual's
/// unrealised P&L is not P&L and is left out.
#[pyclass(
    name = "PositionActivity",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPositionActivity(helixrs::PositionActivity);

#[pymethods]
impl PyPositionActivity {
    #[new]
    #[pyo3(signature = (label, contract, *, opening_quantity = 0.0, closing_quantity = 0.0,
        opening_mark = None, closing_mark = None, opening_average_entry = None, fills = None,
        transfers = None, funding = None, fees = None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        label: String,
        contract: ContractArg,
        opening_quantity: f64,
        closing_quantity: f64,
        opening_mark: Option<PyMarkPrice>,
        closing_mark: Option<PyMarkPrice>,
        opening_average_entry: Option<f64>,
        fills: Option<Vec<PyPositionFill>>,
        transfers: Option<Vec<PyPositionTransfer>>,
        funding: Option<Vec<PyFundingPayment>>,
        fees: Option<Vec<PyFeePayment>>,
    ) -> Self {
        Self(helixrs::PositionActivity {
            label,
            contract: match contract {
                ContractArg::Perpetual(c) => c.0.into(),
                ContractArg::Spot(c) => c.0.into(),
            },
            opening_quantity,
            closing_quantity,
            opening_mark: opening_mark.map(|m| m.0),
            closing_mark: closing_mark.map(|m| m.0),
            opening_average_entry,
            fills: fills.unwrap_or_default().into_iter().map(|f| f.0).collect(),
            transfers: transfers
                .unwrap_or_default()
                .into_iter()
                .map(|t| t.0)
                .collect(),
            funding: funding
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.0)
                .collect(),
            fees: fees.unwrap_or_default().into_iter().map(|p| p.0).collect(),
        })
    }

    fn __repr__(&self) -> String {
        let a = &self.0;
        format!(
            "PositionActivity({}, {} to {}, fills={})",
            a.label,
            a.opening_quantity,
            a.closing_quantity,
            a.fills.len()
        )
    }
}

/// P&L between two UTC times: a row per position and a row per fill.
#[pyclass(name = "IntradayPnl", module = "helixio.risk", frozen)]
pub struct PyIntradayPnl(helixrs::IntradayPnl);

#[pymethods]
impl PyIntradayPnl {
    fn __repr__(&self) -> String {
        format!(
            "IntradayPnl({} to {}, positions={}, total={:.2})",
            self.0.start,
            self.0.end,
            self.0.positions.len(),
            self.0.total()
        )
    }

    /// The asset every amount is in, or `None` without positions.
    #[getter]
    fn settlement(&self) -> Option<&str> {
        self.0.settlement.as_deref()
    }

    /// One row per position. `opening_move`, `fills`, `transfers`, `funding`,
    /// `fees` and `residual` sum to `total`, and so do `realised`,
    /// `unrealised_change`, `unrealised_transferred`, `funding` and `fees`.
    /// Fees are negative when paid. A figure whose input is unknown is `nan`.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// One row per fill, before its fee: `edge` against fair value and
    /// `market_move` since, which sum to `pnl`. `fee` is the amount paid, any
    /// `base_fee` included, and `time` is RFC 3339 text in UTC.
    fn fill_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.fill_records())
    }

    /// The positions' totals summed.
    fn total(&self) -> f64 {
        self.0.total()
    }

    /// The positions' residuals summed: round-off, for linear contracts.
    fn residual(&self) -> f64 {
        self.0.residual()
    }
}

/// Explains the P&L of `positions` from `start`, included, to `end`,
/// excluded: closing value less opening value plus net cash from fills, fees
/// and funding.
///
/// A mark may be up to `max_mark_age` old at the time it is used and may not
/// come after it. A position that ends flat needs no closing mark. A transfer
/// adds no P&L when it happens.
///
/// Raises `ValueError` for an invalid input, for sizes that do not reconcile
/// and for marks that cannot be used, naming each. Times need a time zone.
#[pyfunction]
#[pyo3(signature = (positions, start, end, *, max_mark_age))]
pub(crate) fn explain_intraday_pnl(
    positions: Vec<PyPositionActivity>,
    start: Timestamp,
    end: Timestamp,
    max_mark_age: SignedDuration,
) -> PyResult<PyIntradayPnl> {
    let positions: Vec<_> = positions.into_iter().map(|p| p.0).collect();
    helixrs::explain_intraday_pnl(&positions, start, end, max_mark_age)
        .map(PyIntradayPnl)
        .map_err(value_err)
}
