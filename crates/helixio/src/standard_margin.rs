//! Standard margin under a caller's risk universes.

use jiff::Timestamp;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::portfolio_margin::{
    PyAccountMarginRules, PyMarginOption, PyMarginPerpetual, PyMarginRate,
};
use crate::records;

/// The charge on a short option, before its value.
///
/// With `otm` how far the option is out of the money, a call's initial charge is
/// `max(call_spot * spot - otm, call_floor * spot)` and a put's is
/// `max(put_spot * spot - otm, put_strike * strike)`. The maintenance charge is
/// `call_spot * spot` for a call, and the lower of `put_spot * spot` and
/// `put_strike * strike` for a put. `uncovered_call` is charged on the forward,
/// for each call sold beyond those bought in one expiry, where the expiry is
/// margined on its payoff.
#[pyclass(
    name = "ShortOptionRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyShortOptionRules(helixrs::ShortOptionRules);

#[pymethods]
impl PyShortOptionRules {
    #[new]
    #[pyo3(signature = (*, call_spot, call_floor, put_spot, put_strike, uncovered_call))]
    fn new(
        call_spot: PyMarginRate,
        call_floor: f64,
        put_spot: PyMarginRate,
        put_strike: PyMarginRate,
        uncovered_call: PyMarginRate,
    ) -> Self {
        Self(helixrs::ShortOptionRules {
            call_spot: call_spot.0,
            call_floor,
            put_spot: put_spot.0,
            put_strike: put_strike.0,
            uncovered_call: uncovered_call.0,
        })
    }

    fn __repr__(&self) -> String {
        format!("ShortOptionRules(call_floor={})", self.0.call_floor)
    }
}

/// What one market is charged. `perpetual_rate` is on a perpetual's size, as a
/// decimal of spot. A kind of contract with no rules is not listed.
#[pyclass(
    name = "StandardMarketRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyStandardMarketRules(helixrs::StandardMarketRules);

#[pymethods]
impl PyStandardMarketRules {
    #[new]
    #[pyo3(signature = (underlying, *, perpetual_rate = None, short_options = None))]
    fn new(
        underlying: String,
        perpetual_rate: Option<PyMarginRate>,
        short_options: Option<PyShortOptionRules>,
    ) -> Self {
        Self(helixrs::StandardMarketRules {
            underlying,
            perpetual_rate: perpetual_rate.map(|r| r.0),
            short_options: short_options.map(|r| r.0),
        })
    }

    fn __repr__(&self) -> String {
        format!("StandardMarketRules({})", self.0.underlying)
    }
}

/// An asset that counts as collateral. `haircut` is the part of its value not
/// credited when held, and `borrow_haircut` the part charged on top of its value
/// when borrowed. Without the second it cannot be borrowed.
#[pyclass(
    name = "CollateralRule",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyCollateralRule(pub(crate) helixrs::CollateralRule);

#[pymethods]
impl PyCollateralRule {
    #[new]
    #[pyo3(signature = (asset, *, haircut, borrow_haircut = None))]
    fn new(asset: String, haircut: PyMarginRate, borrow_haircut: Option<PyMarginRate>) -> Self {
        Self(helixrs::CollateralRule {
            asset,
            haircut: haircut.0,
            borrow_haircut: borrow_haircut.map(|r| r.0),
        })
    }

    fn __repr__(&self) -> String {
        format!("CollateralRule({})", self.0.asset)
    }
}

/// The standard margin rules of one manager: the markets it lists, the assets
/// that count as collateral other than the cash asset, and the charges for low
/// confidence and a cash asset below its peg.
///
/// A feed at or below the threshold in `contingency` is charged for. The peg
/// charge is `peg_factor` times the shortfall, on size at spot.
#[pyclass(
    name = "StandardMarginRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyStandardMarginRules(helixrs::StandardMarginRules);

#[pymethods]
impl PyStandardMarginRules {
    #[new]
    #[pyo3(signature = (*, markets, contingency, collateral = None))]
    fn new(
        markets: Vec<PyStandardMarketRules>,
        contingency: PyAccountMarginRules,
        collateral: Option<Vec<PyCollateralRule>>,
    ) -> Self {
        Self(helixrs::StandardMarginRules {
            markets: markets.into_iter().map(|m| m.0).collect(),
            collateral: collateral
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.0)
                .collect(),
            contingency: contingency.0,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "StandardMarginRules(markets={}, collateral={})",
            self.0.markets.len(),
            self.0.collateral.len()
        )
    }
}

/// One way of margining an account within a `RiskUniverse`. No other manager in
/// any universe shares its `id`. Leave `rules` out where it margins another way,
/// such as by portfolio.
#[pyclass(
    name = "MarginManager",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyMarginManager(helixrs::MarginManager);

#[pymethods]
impl PyMarginManager {
    #[new]
    #[pyo3(signature = (id, rules = None))]
    fn new(id: String, rules: Option<PyStandardMarginRules>) -> Self {
        Self(helixrs::MarginManager {
            id,
            rules: rules.map(|r| r.0),
        })
    }

    fn __repr__(&self) -> String {
        format!("MarginManager({})", self.0.id)
    }

    /// Its id.
    #[getter]
    fn id(&self) -> &str {
        &self.0.id
    }

    /// Its standard margin rules, or `None` where it margins another way.
    #[getter]
    fn rules(&self) -> Option<PyStandardMarginRules> {
        self.0.rules.clone().map(PyStandardMarginRules)
    }
}

/// Markets and collateral kept apart from every other universe's. `settlement`
/// is its cash asset.
#[pyclass(name = "RiskUniverse", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyRiskUniverse(pub(crate) helixrs::RiskUniverse);

#[pymethods]
impl PyRiskUniverse {
    #[new]
    #[pyo3(signature = (name, *, settlement, managers))]
    fn new(name: String, settlement: String, managers: Vec<PyMarginManager>) -> Self {
        Self(helixrs::RiskUniverse {
            name,
            settlement,
            managers: managers.into_iter().map(|m| m.0).collect(),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "RiskUniverse({}, settlement={}, managers={})",
            self.0.name,
            self.0.settlement,
            self.0.managers.len()
        )
    }

    /// Its name.
    #[getter]
    fn name(&self) -> &str {
        &self.0.name
    }

    /// Its cash asset.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }
}

/// A balance of an asset other than the cash asset, negative when borrowed.
/// `price` is of one unit, in the cash asset, and `confidence`, zero to one, is
/// of its feed.
#[pyclass(
    name = "CollateralBalance",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyCollateralBalance(pub(crate) helixrs::CollateralBalance);

#[pymethods]
impl PyCollateralBalance {
    #[new]
    #[pyo3(signature = (asset, quantity, *, price, confidence = 1.0))]
    fn new(asset: String, quantity: f64, price: f64, confidence: f64) -> Self {
        Self(helixrs::CollateralBalance {
            asset,
            quantity,
            price,
            confidence,
        })
    }

    fn __repr__(&self) -> String {
        format!("CollateralBalance({}, {})", self.0.asset, self.0.quantity)
    }
}

#[derive(FromPyObject)]
enum Ordered {
    Option(PyMarginOption),
    Perpetual(PyMarginPerpetual),
}

/// An open limit order, as the part not yet filled. `position` is what it
/// trades, a `MarginOption` or a `MarginPerpetual` with nothing unsettled, whose
/// quantity is the order's, positive to buy. `price` is the limit price of one
/// unit of the underlying.
#[pyclass(name = "OpenOrder", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyOpenOrder(helixrs::OpenOrder);

#[pymethods]
impl PyOpenOrder {
    #[new]
    fn new(position: Ordered, price: f64) -> Self {
        let position = match position {
            Ordered::Option(o) => helixrs::OrderedPosition::Option(o.0),
            Ordered::Perpetual(p) => helixrs::OrderedPosition::Perpetual(p.0),
        };
        Self(helixrs::OpenOrder { position, price })
    }

    fn __repr__(&self) -> String {
        let (label, quantity) = match &self.0.position {
            helixrs::OrderedPosition::Option(o) => (&o.label, o.quantity),
            helixrs::OrderedPosition::Perpetual(p) => (&p.label, p.quantity),
        };
        format!("OpenOrder({label}, {quantity}, price={})", self.0.price)
    }
}

/// The positions and open orders on one underlying. Lines of one option net, and
/// so do perpetuals. Every charge is on `spot`. The confidences, zero to one, are
/// of the spot and perpetual feeds.
#[pyclass(
    name = "StandardMarket",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyStandardMarket(pub(crate) helixrs::StandardMarket);

#[pymethods]
impl PyStandardMarket {
    #[new]
    #[pyo3(signature = (underlying, *, spot, options = None, perpetuals = None, orders = None,
        spot_confidence = 1.0, perpetual_confidence = 1.0))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: String,
        spot: f64,
        options: Option<Vec<PyMarginOption>>,
        perpetuals: Option<Vec<PyMarginPerpetual>>,
        orders: Option<Vec<PyOpenOrder>>,
        spot_confidence: f64,
        perpetual_confidence: f64,
    ) -> Self {
        let options = options.unwrap_or_default();
        let perpetuals = perpetuals.unwrap_or_default();
        let orders = orders.unwrap_or_default();
        Self(helixrs::StandardMarket {
            underlying,
            spot,
            spot_confidence,
            perpetual_confidence,
            options: options.into_iter().map(|o| o.0).collect(),
            perpetuals: perpetuals.into_iter().map(|p| p.0).collect(),
            orders: orders.into_iter().map(|o| o.0).collect(),
        })
    }

    fn __repr__(&self) -> String {
        let m = &self.0;
        format!(
            "StandardMarket({}, options={}, perpetuals={}, orders={})",
            m.underlying,
            m.options.len(),
            m.perpetuals.len(),
            m.orders.len()
        )
    }
}

/// An account under one manager, named by its id. `cash` is the balance of the
/// universe's cash asset, negative when borrowed, and `cash_price` its price,
/// one at its peg.
#[pyclass(
    name = "StandardMarginAccount",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyStandardMarginAccount(pub(crate) helixrs::StandardMarginAccount);

#[pymethods]
impl PyStandardMarginAccount {
    #[new]
    #[pyo3(signature = (manager, *, cash = 0.0, cash_price = 1.0, collateral = None,
        markets = None))]
    fn new(
        manager: String,
        cash: f64,
        cash_price: f64,
        collateral: Option<Vec<PyCollateralBalance>>,
        markets: Option<Vec<PyStandardMarket>>,
    ) -> Self {
        let collateral = collateral.unwrap_or_default();
        let markets = markets.unwrap_or_default();
        Self(helixrs::StandardMarginAccount {
            manager,
            cash,
            cash_price,
            collateral: collateral.into_iter().map(|c| c.0).collect(),
            markets: markets.into_iter().map(|m| m.0).collect(),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "StandardMarginAccount({}, cash={}, markets={})",
            self.0.manager,
            self.0.cash,
            self.0.markets.len()
        )
    }
}

/// The standard margin of an account at one time. Both margin figures are what
/// is left after a requirement, so they are positive while it is covered.
#[pyclass(name = "StandardMargin", module = "helixio.risk", frozen)]
pub struct PyStandardMargin(pub(crate) helixrs::StandardMargin);

#[pymethods]
impl PyStandardMargin {
    fn __repr__(&self) -> String {
        format!(
            "StandardMargin(initial_margin={:.2}, maintenance_margin={:.2}, \
             open_orders_margin={:.2})",
            self.0.initial_margin, self.0.maintenance_margin, self.0.open_orders_margin
        )
    }

    /// The risk universe the account's manager belongs to.
    #[getter]
    fn universe(&self) -> &str {
        &self.0.universe
    }

    /// The asset every amount is in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }

    /// The value of the account before any haircut or requirement.
    #[getter]
    fn mark_to_market(&self) -> f64 {
        self.0.mark_to_market
    }

    /// What is left after the initial requirement, before open orders.
    #[getter]
    fn initial_margin(&self) -> f64 {
        self.0.initial_margin
    }

    /// What is left after the maintenance requirement.
    #[getter]
    fn maintenance_margin(&self) -> f64 {
        self.0.maintenance_margin
    }

    /// What open orders take from initial margin, zero or negative.
    #[getter]
    fn open_orders_margin(&self) -> f64 {
        self.0.open_orders_margin
    }

    /// Net perpetuals and options, long and short alike, at spot.
    #[getter]
    fn gross_notional(&self) -> f64 {
        self.0.gross_notional
    }

    /// Initial margin after open orders. New risk needs it to be positive.
    fn available_funds(&self) -> f64 {
        self.0.available_funds()
    }

    /// Gross notional over the account's value, or `None` where the account is
    /// worth nothing or less.
    fn leverage(&self) -> Option<f64> {
        self.0.leverage()
    }

    /// The addends, one row each, with `underlying` blank for the whole account.
    /// `initial` and `maintenance` sum to the two margin figures.
    ///
    /// `depeg` and `low_confidence` rows are there only when charged, and add to
    /// initial margin alone. An `expiry_offset` row gives back what an expiry's
    /// options are charged beyond the most they can lose.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// Every open order. `fills` is one where it fills in the combination that
    /// takes the most from initial margin, and zero where it does not.
    fn order_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.order_records())
    }

    /// Units of each perpetual that can still be bought and sold at its mark
    /// price before available funds run out, open orders and closing trades
    /// counted and fees not. Each is on its own: using one uses up the others.
    fn capacity_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.capacity_records())
    }
}

/// The universe and manager with the id `manager`. Raises `ValueError` unless
/// exactly one has it.
#[pyfunction]
pub(crate) fn resolve_margin_manager(
    universes: Vec<PyRiskUniverse>,
    manager: &str,
) -> PyResult<(PyRiskUniverse, PyMarginManager)> {
    let universes: Vec<_> = universes.into_iter().map(|u| u.0).collect();
    helixrs::resolve_margin_manager(&universes, manager)
        .map(|(u, m)| (PyRiskUniverse(u.clone()), PyMarginManager(m.clone())))
        .map_err(value_err)
}

/// The standard margin of `account` at `as_of`, a time with a time zone, from
/// which every option's time left runs. `universes` are those in force then.
///
/// The account's manager settles the cash asset, the markets it may hold and the
/// collateral that counts. Each position is charged on its own, with offsets
/// only between options of one expiry. Low confidence, a cash asset below its
/// peg and open orders add to the initial requirement only.
///
/// Raises `ValueError` for an account whose manager is not in one universe or has
/// no standard rules, a market, contract or borrowed asset the manager does not
/// list, a number outside its range, a contract in the wrong market or cash
/// asset, options that disagree on their forward, discount or volatility, an
/// option that has expired, or more than 16 orders on one expiry's options.
#[pyfunction]
#[pyo3(signature = (account, universes, *, as_of))]
pub(crate) fn standard_margin(
    account: PyStandardMarginAccount,
    universes: Vec<PyRiskUniverse>,
    as_of: Timestamp,
) -> PyResult<PyStandardMargin> {
    let universes: Vec<_> = universes.into_iter().map(|u| u.0).collect();
    helixrs::standard_margin(&account.0, &universes, as_of)
        .map(PyStandardMargin)
        .map_err(value_err)
}
