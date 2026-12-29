//! P&L between two UTC times, and the contracts it reads.

use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::perpetual_contract::{PyInversePerpetual, PyQuantoPerpetual};
use crate::records;
use crate::vocab::Named;

/// A linear perpetual future on any underlying, with no expiry.
///
/// `multiplier` is units of the underlying per contract. `quote` and
/// `settlement` name assets, such as `"USDC"`, and must match: see
/// `InversePerpetual` and `QuantoPerpetual` for others. `quantity_increment` is the smallest
/// step in size, where the venue states one. Keep other venue data, such as
/// price ticks, trading hours and funding schedules, with the caller.
#[pyclass(
    name = "LinearPerpetual",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyLinearPerpetual(pub(crate) helixrs::LinearPerpetual);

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

/// The market an option's model value is read from, observed at `time`.
///
/// `forward` is the underlying's forward price for the option's expiry, and at
/// expiry the price it settles against. `vol` is lognormal, a decimal per year
/// of 365 days, and is not read at expiry. `discount` is the factor to the
/// option's payment. The time needs a time zone.
#[pyclass(name = "OptionMarket", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyOptionMarket(pub(crate) helixrs::OptionMarket);

#[pymethods]
impl PyOptionMarket {
    #[new]
    #[pyo3(signature = (time, forward, vol, *, discount = 1.0))]
    fn new(time: Timestamp, forward: f64, vol: f64, discount: f64) -> Self {
        Self(helixrs::OptionMarket {
            time,
            forward,
            vol,
            discount,
        })
    }

    fn __repr__(&self) -> String {
        let m = &self.0;
        format!(
            "OptionMarket({}, forward={}, vol={}, discount={})",
            m.time, m.forward, m.vol, m.discount
        )
    }
}

/// A cash-settled `kind` (`call` or `put`) that expires at an instant.
///
/// `expiry` is a time with a time zone, as the venue states it, so the option
/// keeps its value through its last day. `strike`, premiums and settlement are
/// in `quote`, per unit of the underlying, and `multiplier` is units of the
/// underlying per contract. For an option that expires on a date, see
/// `equity_option`.
#[pyclass(
    name = "ListedOption",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyListedOption(pub(crate) helixrs::ListedOption);

#[pymethods]
impl PyListedOption {
    #[new]
    #[pyo3(signature = (underlying, *, quote, strike, expiry, kind, multiplier = 1.0))]
    fn new(
        underlying: String,
        quote: String,
        strike: f64,
        expiry: Timestamp,
        kind: Named<helixrs::OptionKind>,
        multiplier: f64,
    ) -> PyResult<Self> {
        helixrs::ListedOption::new(helixrs::ListedOptionTerms {
            underlying,
            quote,
            strike,
            expiry,
            kind: kind.0,
            multiplier,
        })
        .map(Self)
        .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        let t = self.0.terms();
        format!(
            "ListedOption({} {} {}, expiry={}, quote={}, multiplier={})",
            t.underlying, t.strike, t.kind, t.expiry, t.quote, t.multiplier
        )
    }

    /// What the option is on.
    #[getter]
    fn underlying(&self) -> &str {
        &self.0.terms().underlying
    }

    /// The asset the strike, premiums and settlement are in.
    #[getter]
    fn quote(&self) -> &str {
        &self.0.terms().quote
    }

    /// The strike, per unit of the underlying.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.terms().strike
    }

    /// The instant it expires, in UTC.
    #[getter]
    fn expiry(&self) -> Timestamp {
        self.0.terms().expiry
    }

    /// Call or put.
    #[getter]
    fn kind(&self) -> crate::products::PyOptionKind {
        self.0.terms().kind.into()
    }

    /// Units of the underlying per contract.
    #[getter]
    fn multiplier(&self) -> f64 {
        self.0.terms().multiplier
    }

    /// Years of 365 days from `at` to expiry: zero at expiry, negative after.
    fn expiry_years(&self, at: Timestamp) -> f64 {
        self.0.expiry_years(at)
    }

    /// The Black-76 value of a European option at `at`, per unit of the
    /// underlying: the intrinsic value at expiry. Raises `ValueError` after
    /// expiry.
    fn model_price(&self, market: &PyOptionMarket, at: Timestamp) -> PyResult<f64> {
        self.0.model_price(&market.0, at).map_err(value_err)
    }

    /// The change in `model_price` per unit change in the forward. At expiry it is
    /// the payoff's slope on the side the forward is on. Raises `ValueError` after
    /// expiry.
    fn delta(&self, market: &PyOptionMarket, at: Timestamp) -> PyResult<f64> {
        self.0.delta(&market.0, at).map_err(value_err)
    }

    /// The signed value of `quantity` contracts at `price`, in the quote asset.
    fn notional(&self, quantity: f64, price: f64) -> f64 {
        self.0.notional(quantity, price)
    }
}

/// Any contract a position can hold.
#[derive(FromPyObject, IntoPyObject)]
pub(crate) enum ContractArg {
    Perpetual(PyLinearPerpetual),
    InversePerpetual(PyInversePerpetual),
    QuantoPerpetual(PyQuantoPerpetual),
    Spot(PySpotPair),
    Option(PyListedOption),
}

impl From<ContractArg> for helixrs::PositionContract {
    fn from(contract: ContractArg) -> Self {
        match contract {
            ContractArg::Perpetual(c) => c.0.into(),
            ContractArg::InversePerpetual(c) => c.0.into(),
            ContractArg::QuantoPerpetual(c) => c.0.into(),
            ContractArg::Spot(c) => c.0.into(),
            ContractArg::Option(c) => c.0.into(),
        }
    }
}

impl TryFrom<&helixrs::PositionContract> for ContractArg {
    type Error = PyErr;

    fn try_from(contract: &helixrs::PositionContract) -> PyResult<Self> {
        match contract {
            helixrs::PositionContract::Perpetual(c) => match c {
                helixrs::PerpetualContract::Linear(c) => {
                    Ok(Self::Perpetual(PyLinearPerpetual(c.clone())))
                }
                helixrs::PerpetualContract::Inverse(c) => {
                    Ok(Self::InversePerpetual(PyInversePerpetual(c.clone())))
                }
                helixrs::PerpetualContract::Quanto(c) => {
                    Ok(Self::QuantoPerpetual(PyQuantoPerpetual(c.clone())))
                }
                other => Err(value_err(format!("{other:?} has no Python class"))),
            },
            helixrs::PositionContract::Spot(c) => Ok(Self::Spot(PySpotPair(c.clone()))),
            helixrs::PositionContract::Option(c) => Ok(Self::Option(PyListedOption(c.clone()))),
            other => Err(value_err(format!("{other:?} has no Python class"))),
        }
    }
}

/// A price and the time it was observed. The time needs a time zone.
#[pyclass(name = "MarkPrice", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyMarkPrice(pub(crate) helixrs::MarkPrice);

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

/// An expired option paid out. `quantity` is the signed change in size, the
/// opposite of the size held, which must all settle. `price` is the cash per
/// unit of the underlying, zero for an option that ends worthless. `time` is at
/// expiry or after.
#[pyclass(
    name = "OptionSettlement",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyOptionSettlement(helixrs::OptionSettlement);

#[pymethods]
impl PyOptionSettlement {
    #[new]
    fn new(time: Timestamp, quantity: f64, price: f64) -> Self {
        Self(helixrs::OptionSettlement {
            time,
            quantity,
            price,
        })
    }

    fn __repr__(&self) -> String {
        let s = &self.0;
        format!("OptionSettlement({}, {} @ {})", s.time, s.quantity, s.price)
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
pub struct PyFundingPayment(pub(crate) helixrs::FundingPayment);

#[pymethods]
impl PyFundingPayment {
    #[new]
    fn new(time: Timestamp, amount: f64) -> Self {
        Self(helixrs::FundingPayment { time, amount })
    }

    fn __repr__(&self) -> String {
        format!("FundingPayment({}, {})", self.0.time, self.0.amount)
    }

    /// When it was paid, in UTC.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time
    }

    /// The amount, positive when received.
    #[getter]
    fn amount(&self) -> f64 {
        self.0.amount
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
/// `contract` is a `LinearPerpetual`, an `InversePerpetual`, a `QuantoPerpetual`, a `SpotPair` or a
/// `ListedOption`. An inverse perpetual is valued at minus its notional, so its P&L is the fall in
/// that notional. A spot holding takes no
/// funding. It may be negative, and interest on an asset borrowed is then given
/// in `fees`. A mark is needed where the size beside it is not zero.
/// `opening_average_entry` is needed for realised and unrealised P&L unless
/// the position opened flat. Cash from a venue settling a perpetual's
/// unrealised P&L is not P&L and is left out.
///
/// An option held to expiry needs its `settlement`: after it expires it has no
/// mark. `opening_market` and `closing_market` explain why an option's opening
/// size moved, given together; the closing one is read at the end, or when the
/// position went flat or the option expired, whichever is first.
#[pyclass(
    name = "PositionActivity",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPositionActivity(pub(crate) helixrs::PositionActivity);

#[pymethods]
impl PyPositionActivity {
    #[new]
    #[pyo3(signature = (label, contract, *, opening_quantity = 0.0, closing_quantity = 0.0,
        opening_mark = None, closing_mark = None, opening_average_entry = None, fills = None,
        transfers = None, funding = None, fees = None, settlement = None,
        opening_market = None, closing_market = None))]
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
        settlement: Option<PyOptionSettlement>,
        opening_market: Option<PyOptionMarket>,
        closing_market: Option<PyOptionMarket>,
    ) -> Self {
        Self(helixrs::PositionActivity {
            label,
            contract: contract.into(),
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
            settlement: settlement.map(|s| s.0),
            opening_market: opening_market.map(|m| m.0),
            closing_market: closing_market.map(|m| m.0),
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
    /// Fees are negative when paid. `settlement_cash` is what an option paid at
    /// expiry, already in the lines. A figure whose input is unknown is `nan`.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// One row per option whose markets were given: why its `opening_move`
    /// happened.
    ///
    /// `model_move`, from a European Black-76 value, and `basis_move`, the
    /// change in mark less model, sum to `opening_move`. `theta` is time passing
    /// alone. `delta`, `gamma`, `vega` and `volga` are the moves in forward and
    /// volatility, `cross` their second-order effects together and with time,
    /// and `discounting` the discount factor's. With `higher_order`, what these
    /// leave, they sum to `model_move`. The two model prices are per unit of
    /// the underlying.
    fn option_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.option_records())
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

    /// The positions' residuals summed, which is round-off. What a model leaves
    /// of an option's move is `higher_order` in `option_records`.
    fn residual(&self) -> f64 {
        self.0.residual()
    }
}

/// Explains the P&L of `positions` from `start`, included, to `end`,
/// excluded: closing value less opening value plus net cash from fills, fees,
/// funding and option settlements.
///
/// A mark may be up to `max_mark_age` old at the time it is used and may not
/// come after it, and so may an option market. A position that ends flat needs no closing mark. A transfer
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
