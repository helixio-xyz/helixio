//! One margin for a subaccount, under the manager in force.

use jiff::Timestamp;
use pyo3::IntoPyObjectExt;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::liquidation::{
    PyLiquidationBoundary, PyPartialClose, PyPartialCloseout, PyShockRange, unwrapped,
};
use crate::portfolio_margin::{
    PyAccountMarginRules, PyCloseoutAssumption, PyPortfolioMargin, PyUnderlyingMarginRules,
};
use crate::records;
use crate::standard_margin::{
    PyCollateralBalance, PyCollateralRule, PyRiskUniverse, PyStandardMargin, PyStandardMarket,
};

/// The portfolio margin rules of one underlying.
#[pyclass(
    name = "PortfolioMarketRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPortfolioMarketRules(helixrs::PortfolioMarketRules);

#[pymethods]
impl PyPortfolioMarketRules {
    #[new]
    fn new(underlying: String, rules: PyUnderlyingMarginRules) -> Self {
        Self(helixrs::PortfolioMarketRules {
            underlying,
            rules: rules.0,
        })
    }

    fn __repr__(&self) -> String {
        format!("PortfolioMarketRules({})", self.0.underlying)
    }
}

/// An asset that counts as collateral under portfolio margin, with the haircuts
/// of `rule`. It offsets the positions on the underlying it `tracks` and takes
/// their shocks. Without one it takes its haircut only.
#[pyclass(
    name = "PortfolioCollateralRule",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPortfolioCollateralRule(helixrs::PortfolioCollateralRule);

#[pymethods]
impl PyPortfolioCollateralRule {
    #[new]
    #[pyo3(signature = (rule, *, tracks = None))]
    fn new(rule: PyCollateralRule, tracks: Option<String>) -> Self {
        Self(helixrs::PortfolioCollateralRule {
            rule: rule.0,
            tracks,
        })
    }

    fn __repr__(&self) -> String {
        format!("PortfolioCollateralRule({})", self.0.rule.asset)
    }
}

/// The rules of a manager that margins by portfolio. `manager` is its id, which
/// a universe lists with no standard rules.
#[pyclass(
    name = "PortfolioManagerRules",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPortfolioManagerRules(helixrs::PortfolioManagerRules);

#[pymethods]
impl PyPortfolioManagerRules {
    #[new]
    #[pyo3(signature = (manager, *, markets, contingency, collateral = None))]
    fn new(
        manager: String,
        markets: Vec<PyPortfolioMarketRules>,
        contingency: PyAccountMarginRules,
        collateral: Option<Vec<PyPortfolioCollateralRule>>,
    ) -> Self {
        let collateral = collateral.unwrap_or_default();
        Self(helixrs::PortfolioManagerRules {
            manager,
            markets: markets.into_iter().map(|m| m.0).collect(),
            collateral: collateral.into_iter().map(|c| c.0).collect(),
            contingency: contingency.0,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "PortfolioManagerRules({}, markets={}, collateral={})",
            self.0.manager,
            self.0.markets.len(),
            self.0.collateral.len()
        )
    }
}

/// Every universe and rule that applies from `effective`, a time with a time
/// zone, until a later rulebook does. `portfolio` has the rules of the managers
/// that margin by portfolio.
#[pyclass(
    name = "MarginRulebook",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyMarginRulebook(helixrs::MarginRulebook);

#[pymethods]
impl PyMarginRulebook {
    #[new]
    #[pyo3(signature = (effective, *, universes, portfolio = None))]
    fn new(
        effective: Timestamp,
        universes: Vec<PyRiskUniverse>,
        portfolio: Option<Vec<PyPortfolioManagerRules>>,
    ) -> Self {
        let portfolio = portfolio.unwrap_or_default();
        Self(helixrs::MarginRulebook {
            effective,
            universes: universes.into_iter().map(|u| u.0).collect(),
            portfolio: portfolio.into_iter().map(|p| p.0).collect(),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "MarginRulebook({}, universes={}, portfolio={})",
            self.0.effective,
            self.0.universes.len(),
            self.0.portfolio.len()
        )
    }
}

/// The manager of a subaccount from `effective`, a time with a time zone, until
/// a later assignment of the same subaccount.
#[pyclass(
    name = "ManagerAssignment",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyManagerAssignment(helixrs::ManagerAssignment);

#[pymethods]
impl PyManagerAssignment {
    #[new]
    fn new(subaccount: String, manager: String, effective: Timestamp) -> Self {
        Self(helixrs::ManagerAssignment {
            subaccount,
            manager,
            effective,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "ManagerAssignment({}, {}, {})",
            self.0.subaccount, self.0.manager, self.0.effective
        )
    }
}

/// What a subaccount holds, whichever way it is margined. `cash` is the balance
/// of the cash asset, negative when borrowed, and `cash_price` its price, one at
/// its peg. Portfolio margin takes no open orders.
#[pyclass(name = "Subaccount", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PySubaccount(helixrs::Subaccount);

#[pymethods]
impl PySubaccount {
    #[new]
    #[pyo3(signature = (id, *, cash = 0.0, cash_price = 1.0, collateral = None, markets = None))]
    fn new(
        id: String,
        cash: f64,
        cash_price: f64,
        collateral: Option<Vec<PyCollateralBalance>>,
        markets: Option<Vec<PyStandardMarket>>,
    ) -> Self {
        let collateral = collateral.unwrap_or_default();
        let markets = markets.unwrap_or_default();
        Self(helixrs::Subaccount {
            id,
            cash,
            cash_price,
            collateral: collateral.into_iter().map(|c| c.0).collect(),
            markets: markets.into_iter().map(|m| m.0).collect(),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "Subaccount({}, cash={}, markets={})",
            self.0.id,
            self.0.cash,
            self.0.markets.len()
        )
    }
}

/// The manager in force for a subaccount, from `resolve_subaccount_manager`.
#[pyclass(name = "EffectiveManager", module = "helixio.risk", frozen)]
pub struct PyEffectiveManager(helixrs::EffectiveManager);

#[pymethods]
impl PyEffectiveManager {
    fn __repr__(&self) -> String {
        format!(
            "EffectiveManager({}, universe={}, method={})",
            self.0.manager,
            self.0.universe.name,
            self.0.method().code()
        )
    }

    /// Its id.
    #[getter]
    fn manager(&self) -> &str {
        &self.0.manager
    }

    /// The universe it belongs to.
    #[getter]
    fn universe(&self) -> PyRiskUniverse {
        PyRiskUniverse(self.0.universe.clone())
    }

    /// When it became the subaccount's.
    #[getter]
    fn assigned(&self) -> Timestamp {
        self.0.assigned
    }

    /// When its rules took effect.
    #[getter]
    fn rules_effective(&self) -> Timestamp {
        self.0.rules_effective
    }

    /// Its rules where it margins by portfolio. `None` where it margins by the
    /// standard rules in `universe`.
    #[getter]
    fn portfolio(&self) -> Option<PyPortfolioManagerRules> {
        self.0.portfolio.clone().map(PyPortfolioManagerRules)
    }

    /// How it margins, `standard` or `portfolio`.
    fn method(&self) -> &'static str {
        self.0.method().code()
    }
}

fn scope(underlying: Option<String>, tracking: Option<Vec<String>>) -> helixrs::ShockScope {
    helixrs::ShockScope {
        underlying,
        tracking: tracking.unwrap_or_default(),
    }
}

/// The margin of a subaccount at one time, from `account_margin`. Both margin
/// figures are what is left after a requirement, so they are positive while it
/// is covered.
#[pyclass(name = "AccountMargin", module = "helixio.risk", frozen)]
pub struct PyAccountMargin(helixrs::AccountMargin);

#[pymethods]
impl PyAccountMargin {
    fn __repr__(&self) -> String {
        format!(
            "AccountMargin({}, {}, initial_margin={:.2}, maintenance_margin={:.2})",
            self.0.subaccount.id,
            self.0.method().code(),
            self.0.initial_margin(),
            self.0.maintenance_margin()
        )
    }

    /// The subaccount as given.
    #[getter]
    fn subaccount(&self) -> PySubaccount {
        PySubaccount(self.0.subaccount.clone())
    }

    /// The time it is margined at.
    #[getter]
    fn as_of(&self) -> Timestamp {
        self.0.as_of
    }

    /// The manager in force then.
    #[getter]
    fn manager(&self) -> PyEffectiveManager {
        PyEffectiveManager(self.0.manager.clone())
    }

    /// The account as its method reads it, a `StandardMarginAccount` or a
    /// `MarginAccount`.
    #[getter]
    fn account(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        unwrapped(py, self.0.account.clone())
    }

    /// The result of that method, a `StandardMargin` or a `PortfolioMargin`.
    #[getter]
    fn detail(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        match self.0.detail.clone() {
            helixrs::MarginDetail::Standard(m) => PyStandardMargin(m).into_py_any(py),
            helixrs::MarginDetail::Portfolio(m) => PyPortfolioMargin(m).into_py_any(py),
        }
    }

    /// How it was margined, `standard` or `portfolio`.
    fn method(&self) -> &'static str {
        self.0.method().code()
    }

    /// The asset every amount is in.
    fn settlement(&self) -> &str {
        self.0.settlement()
    }

    /// The value of the account before any requirement.
    fn mark_to_market(&self) -> f64 {
        self.0.mark_to_market()
    }

    /// What is left after the initial requirement, before open orders.
    fn initial_margin(&self) -> f64 {
        self.0.initial_margin()
    }

    /// What is left after the maintenance requirement.
    fn maintenance_margin(&self) -> f64 {
        self.0.maintenance_margin()
    }

    /// Initial margin after open orders. New risk needs it to be positive.
    fn available_funds(&self) -> f64 {
        self.0.available_funds()
    }

    /// Whether the maintenance requirement is not met.
    fn breached(&self) -> bool {
        self.0.breached()
    }

    /// Where the maintenance requirement is breached as spot, volatility and
    /// collateral move over the ranges given, as in `risk.liquidation_boundary`.
    #[pyo3(signature = (*, spot, vol, collateral, underlying = None, tracking = None))]
    fn liquidation_boundary(
        &self,
        py: Python<'_>,
        spot: PyShockRange,
        vol: PyShockRange,
        collateral: PyShockRange,
        underlying: Option<String>,
        tracking: Option<Vec<String>>,
    ) -> PyResult<PyLiquidationBoundary> {
        let ranges = helixrs::ShockRanges {
            spot: spot.0,
            vol: vol.0,
            collateral: collateral.0,
        };
        let scope = scope(underlying, tracking);
        py.detach(|| self.0.liquidation_boundary(&scope, &ranges))
            .map(PyLiquidationBoundary)
            .map_err(value_err)
    }

    /// The account after part of it is closed, net of slippage and fees, as in
    /// `risk.partial_closeout`.
    #[pyo3(signature = (closes, *, assumptions, perpetual_fee = 0.0, option_fee = 0.0))]
    fn partial_closeout(
        &self,
        closes: Vec<PyPartialClose>,
        assumptions: Vec<PyCloseoutAssumption>,
        perpetual_fee: f64,
        option_fee: f64,
    ) -> PyResult<PyPartialCloseout> {
        let closes: Vec<_> = closes.into_iter().map(|c| c.0).collect();
        let terms = helixrs::CloseoutTerms {
            assumptions: assumptions.into_iter().map(|a| a.0).collect(),
            perpetual_fee,
            option_fee,
        };
        self.0
            .partial_closeout(&closes, &terms)
            .map(PyPartialCloseout)
            .map_err(value_err)
    }

    /// What each move does to the margin on its own, and what they do only
    /// together. Each is margined again in full.
    ///
    /// `spot`, `vol`, `collateral`, `underlying` and `tracking` are as in
    /// `shock_margin_account`. `confidence`, zero to one, caps the confidence of
    /// every feed, which adds to the initial requirement only. With `assumptions`,
    /// one per underlying held, the cost of closing every option and perpetual is
    /// taken from the margin, fees included. Neither method requires that cost.
    ///
    /// Raises `ValueError` for a move or name `shock_margin_account` refuses, a
    /// confidence outside zero to one, and a closeout `partial_closeout` refuses.
    #[pyo3(signature = (*, spot = 0.0, vol = 0.0, collateral = 0.0, confidence = None,
        assumptions = None, perpetual_fee = 0.0, option_fee = 0.0, underlying = None,
        tracking = None))]
    #[allow(clippy::too_many_arguments)]
    fn stress(
        &self,
        spot: f64,
        vol: f64,
        collateral: f64,
        confidence: Option<f64>,
        assumptions: Option<Vec<PyCloseoutAssumption>>,
        perpetual_fee: f64,
        option_fee: f64,
        underlying: Option<String>,
        tracking: Option<Vec<String>>,
    ) -> PyResult<PyStressedAccountMargin> {
        if assumptions.is_none() && (perpetual_fee != 0.0 || option_fee != 0.0) {
            return Err(value_err("a fee is read with closeout assumptions only"));
        }
        let stress = helixrs::AccountStress {
            scope: scope(underlying, tracking),
            shock: helixrs::MarginShock {
                spot,
                vol,
                collateral,
            },
            confidence,
            closeout: assumptions.map(|assumptions| helixrs::CloseoutTerms {
                assumptions: assumptions.into_iter().map(|a| a.0).collect(),
                perpetual_fee,
                option_fee,
            }),
        };
        self.0
            .stress(&stress)
            .map(PyStressedAccountMargin)
            .map_err(value_err)
    }

    /// The addends, one row each, with `underlying` blank for the whole account.
    /// `initial` and `maintenance` sum to the two margin figures, and over the
    /// rows whose `kind` is `value` to the account's value.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}

/// The margin of an account before and after a stress, from
/// `AccountMargin.stress`.
#[pyclass(name = "StressedAccountMargin", module = "helixio.risk", frozen)]
pub struct PyStressedAccountMargin(helixrs::StressedAccountMargin);

#[pymethods]
impl PyStressedAccountMargin {
    fn __repr__(&self) -> String {
        format!(
            "StressedAccountMargin(initial_after={:.2}, maintenance_after={:.2})",
            self.0.initial_after(),
            self.0.maintenance_after()
        )
    }

    /// Initial margin before.
    #[getter]
    fn initial_before(&self) -> f64 {
        self.0.initial_before
    }

    /// Maintenance margin before.
    #[getter]
    fn maintenance_before(&self) -> f64 {
        self.0.maintenance_before
    }

    /// Initial margin after every move together.
    fn initial_after(&self) -> f64 {
        self.0.initial_after()
    }

    /// Maintenance margin after every move together.
    fn maintenance_after(&self) -> f64 {
        self.0.maintenance_after()
    }

    /// The change each move makes on its own: `spot`, `vol`, `collateral`,
    /// `oracle_confidence` and `liquidity`. `interaction` is what they do only
    /// together, so the rows sum to the whole change.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}

/// One figure of a `MarginSnapshot`, as an addend to margin: negative for a
/// charge. `item` is a name `AccountMargin.records` gives, or any other, which is
/// then compared with zero. Leave `underlying` out for the whole account and
/// `position` out for all of the item's together.
#[pyclass(
    name = "SnapshotFigure",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PySnapshotFigure(helixrs::SnapshotFigure);

#[pymethods]
impl PySnapshotFigure {
    #[new]
    #[pyo3(signature = (item, *, initial, maintenance, underlying = None, position = None))]
    fn new(
        item: String,
        initial: f64,
        maintenance: f64,
        underlying: Option<String>,
        position: Option<String>,
    ) -> Self {
        Self(helixrs::SnapshotFigure {
            underlying,
            item,
            position,
            initial,
            maintenance,
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "SnapshotFigure({}, initial={}, maintenance={})",
            self.0.item, self.0.initial, self.0.maintenance
        )
    }
}

/// A subaccount's margin as stated elsewhere at `as_of`, a time with a time zone.
/// Both margins are positive while it is covered, and the initial one is before
/// open orders. `figures` is what it itemises, which can be nothing.
#[pyclass(
    name = "MarginSnapshot",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyMarginSnapshot(helixrs::MarginSnapshot);

#[pymethods]
impl PyMarginSnapshot {
    #[new]
    #[pyo3(signature = (subaccount, *, as_of, settlement, initial_margin, maintenance_margin,
        figures = None))]
    fn new(
        subaccount: String,
        as_of: Timestamp,
        settlement: String,
        initial_margin: f64,
        maintenance_margin: f64,
        figures: Option<Vec<PySnapshotFigure>>,
    ) -> Self {
        let figures = figures.unwrap_or_default();
        Self(helixrs::MarginSnapshot {
            subaccount,
            as_of,
            settlement,
            initial_margin,
            maintenance_margin,
            figures: figures.into_iter().map(|f| f.0).collect(),
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "MarginSnapshot({}, {}, maintenance_margin={})",
            self.0.subaccount, self.0.as_of, self.0.maintenance_margin
        )
    }
}

/// Why two margins differ, item by item, from `compare_margins` or
/// `compare_to_snapshot`.
#[pyclass(name = "MarginComparison", module = "helixio.risk", frozen)]
pub struct PyMarginComparison(helixrs::MarginComparison);

#[pymethods]
impl PyMarginComparison {
    fn __repr__(&self) -> String {
        format!("MarginComparison({})", self.0.explanation())
    }

    /// What the base is.
    #[getter]
    fn base_name(&self) -> &str {
        &self.0.base_name
    }

    /// What the other is.
    #[getter]
    fn other_name(&self) -> &str {
        &self.0.other_name
    }

    /// The initial margin of the other less that of the base.
    fn initial_change(&self) -> f64 {
        self.0.change().initial
    }

    /// The maintenance margin of the other less that of the base.
    fn maintenance_change(&self) -> f64 {
        self.0.change().maintenance
    }

    /// The difference in maintenance margin in words: the two figures, whether
    /// each is breached, and the items that make the most of it.
    fn explanation(&self) -> String {
        self.0.explanation()
    }

    /// One row per item and position. `initial` and `maintenance` are the other
    /// less the base, and sum to the differences between the margins.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// `records()` with the positions of each item summed.
    fn item_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.item_records())
    }
}

/// The manager in force for `subaccount` at `as_of`, a time with a time zone,
/// with its universe and rules: the latest of `assignments` and `rulebooks` to
/// have taken effect.
///
/// Raises `ValueError` where neither has, two take effect at the same time, the
/// rulebook does not have the manager in exactly one universe, or the manager
/// does not have either standard or portfolio rules.
#[pyfunction]
#[pyo3(signature = (subaccount, assignments, rulebooks, *, as_of))]
pub(crate) fn resolve_subaccount_manager(
    subaccount: &str,
    assignments: Vec<PyManagerAssignment>,
    rulebooks: Vec<PyMarginRulebook>,
    as_of: Timestamp,
) -> PyResult<PyEffectiveManager> {
    let assignments: Vec<_> = assignments.into_iter().map(|a| a.0).collect();
    let rulebooks: Vec<_> = rulebooks.into_iter().map(|r| r.0).collect();
    helixrs::resolve_subaccount_manager(subaccount, &assignments, &rulebooks, as_of)
        .map(PyEffectiveManager)
        .map_err(value_err)
}

/// The margin of `subaccount` at `as_of`, a time with a time zone, by the method
/// and rules of the manager in force for it then.
///
/// `standard_margin` and `portfolio_margin` stay separate: the manager settles
/// which one applies. The result reports either in the same rows.
///
/// Raises `ValueError` as `resolve_subaccount_manager` and the method do. Under
/// portfolio margin it is also raised for an open order, a market or borrowed
/// asset the manager does not list, and collateral that tracks an underlying the
/// account has no market for.
#[pyfunction]
#[pyo3(signature = (subaccount, assignments, rulebooks, *, as_of))]
pub(crate) fn account_margin(
    subaccount: PySubaccount,
    assignments: Vec<PyManagerAssignment>,
    rulebooks: Vec<PyMarginRulebook>,
    as_of: Timestamp,
) -> PyResult<PyAccountMargin> {
    let assignments: Vec<_> = assignments.into_iter().map(|a| a.0).collect();
    let rulebooks: Vec<_> = rulebooks.into_iter().map(|r| r.0).collect();
    helixrs::account_margin(&subaccount.0, &assignments, &rulebooks, as_of)
        .map(PyAccountMargin)
        .map_err(value_err)
}

/// Why the margin of `other` differs from that of `base`, position by position.
/// They can be two accounts, or one under two managers or at two times.
///
/// Items are matched by market, name and position, so give a position the same
/// label in both accounts to set it against itself. Raises `ValueError` where
/// they are not in one cash asset.
#[pyfunction]
pub(crate) fn compare_margins(
    base: &PyAccountMargin,
    other: &PyAccountMargin,
) -> PyResult<PyMarginComparison> {
    helixrs::compare_margins(&base.0, &other.0)
        .map(PyMarginComparison)
        .map_err(value_err)
}

/// Why `margin` differs from `snapshot`, which is the base, item by item.
///
/// An item is as fine as the snapshot gives it. All it does not itemise, on
/// either side, is in one `not_itemised` row. Raises `ValueError` where they are
/// not of one subaccount, time and cash asset, for a figure that is not finite,
/// and for two that overlap.
#[pyfunction]
pub(crate) fn compare_to_snapshot(
    margin: &PyAccountMargin,
    snapshot: PyMarginSnapshot,
) -> PyResult<PyMarginComparison> {
    helixrs::compare_to_snapshot(&margin.0, &snapshot.0)
        .map(PyMarginComparison)
        .map_err(value_err)
}
