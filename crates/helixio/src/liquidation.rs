//! Liquidation boundaries and partial closeouts, under either margin.

use jiff::Timestamp;
use pyo3::IntoPyObjectExt;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::portfolio_margin::{PyCloseoutAssumption, PyMarginAccount};
use crate::records;
use crate::standard_margin::{PyRiskUniverse, PyStandardMarginAccount};

#[derive(FromPyObject)]
pub(crate) enum Account {
    Standard(PyStandardMarginAccount),
    Portfolio(PyMarginAccount),
}

impl Account {
    fn margined(
        self,
        universes: Option<Vec<PyRiskUniverse>>,
    ) -> PyResult<helixrs::MarginedAccount> {
        match (self, universes) {
            (Self::Standard(account), Some(universes)) => Ok(helixrs::MarginedAccount::Standard {
                account: account.0,
                universes: universes.into_iter().map(|u| u.0).collect(),
            }),
            (Self::Portfolio(account), None) => Ok(helixrs::MarginedAccount::Portfolio(account.0)),
            (Self::Standard(_), None) => Err(value_err(
                "a StandardMarginAccount needs the universes in force",
            )),
            (Self::Portfolio(_), Some(_)) => Err(value_err(
                "universes are read for a StandardMarginAccount only",
            )),
        }
    }
}

/// The account alone, as the class it came in as.
pub(crate) fn unwrapped(py: Python<'_>, account: helixrs::MarginedAccount) -> PyResult<Py<PyAny>> {
    match account {
        helixrs::MarginedAccount::Standard { account, .. } => {
            PyStandardMarginAccount(account).into_py_any(py)
        }
        helixrs::MarginedAccount::Portfolio(account) => PyMarginAccount(account).into_py_any(py),
    }
}

/// The relative moves of one factor to search, from `low`, zero or negative, to
/// `high`, zero or positive, in equal `steps` from 1 to 200. Zero is always
/// searched too.
#[pyclass(name = "ShockRange", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyShockRange(pub(crate) helixrs::ShockRange);

#[pymethods]
impl PyShockRange {
    #[new]
    #[pyo3(signature = (low, high, *, steps = 10))]
    fn new(low: f64, high: f64, steps: u32) -> Self {
        Self(helixrs::ShockRange { low, high, steps })
    }

    fn __repr__(&self) -> String {
        let r = &self.0;
        format!("ShockRange({}, {}, steps={})", r.low, r.high, r.steps)
    }
}

/// Where an account's maintenance margin is breached, from
/// `liquidation_boundary`.
#[pyclass(name = "LiquidationBoundary", module = "helixio.risk", frozen)]
pub struct PyLiquidationBoundary(pub(crate) helixrs::LiquidationBoundary);

#[pymethods]
impl PyLiquidationBoundary {
    fn __repr__(&self) -> String {
        format!(
            "LiquidationBoundary(maintenance_margin={:.2}, {})",
            self.0.maintenance_margin,
            self.0.explanation()
        )
    }

    /// Maintenance margin before any move.
    #[getter]
    fn maintenance_margin(&self) -> f64 {
        self.0.maintenance_margin
    }

    /// Why there is no single threshold: `already_breached`, `several_factors`,
    /// `several_crossings` or `no_breach`. Empty where there is one.
    #[getter]
    fn reasons(&self) -> Vec<&'static str> {
        self.0.reasons.iter().map(|r| r.code()).collect()
    }

    /// The one factor that moves the margin, `spot`, `vol` or `collateral`, and
    /// the relative move at which it is breached. `None` where one number would
    /// mislead.
    fn threshold(&self) -> Option<(&'static str, f64)> {
        self.0.threshold().map(|(f, shock)| (f.code(), shock))
    }

    /// The threshold in words, or why there is none.
    fn explanation(&self) -> String {
        self.0.explanation()
    }

    /// Every change of coverage along one factor, with the other two unchanged.
    /// `shock` is the last move that leaves the account covered. Moving further
    /// from zero, a `breach` is entered or a `recovery` leaves one.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }

    /// One row per factor. `matters` is one where it moves the margin anywhere
    /// on the surface, `monotone` one where the margin only rises or only falls
    /// with the other two unchanged, and `crossings` counts the changes of
    /// coverage then.
    fn factor_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.factor_records())
    }

    /// The breach surface: one row per change of coverage along spot, at each
    /// move of volatility and collateral. `maintenance_margin` is with spot
    /// unchanged. Where coverage never changes there is one row, with
    /// `spot_shock` `nan` and `crossing` blank.
    fn surface_records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.surface_records())
    }
}

/// Part of one option or perpetual to close: the underlying of its market or
/// bucket, the label it carries there, and the fraction closed, above zero and
/// at most one.
#[pyclass(name = "PartialClose", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyPartialClose(pub(crate) helixrs::PartialClose);

#[pymethods]
impl PyPartialClose {
    #[new]
    fn new(underlying: String, label: String, fraction: f64) -> Self {
        Self(helixrs::PartialClose {
            underlying,
            label,
            fraction,
        })
    }

    fn __repr__(&self) -> String {
        let c = &self.0;
        format!(
            "PartialClose({}, {}, {})",
            c.underlying, c.label, c.fraction
        )
    }
}

/// An account before and after a partial closeout, from `partial_closeout`.
#[pyclass(name = "PartialCloseout", module = "helixio.risk", frozen)]
pub struct PyPartialCloseout(pub(crate) helixrs::PartialCloseout);

#[pymethods]
impl PyPartialCloseout {
    fn __repr__(&self) -> String {
        format!(
            "PartialCloseout({}, margin_before={:.2}, margin_after={:.2})",
            self.0.outcome().code(),
            self.0.margin_before,
            self.0.margin_after
        )
    }

    /// Maintenance margin before.
    #[getter]
    fn margin_before(&self) -> f64 {
        self.0.margin_before
    }

    /// Maintenance margin of what is left.
    #[getter]
    fn margin_after(&self) -> f64 {
        self.0.margin_after
    }

    /// The value of the account before.
    #[getter]
    fn value_before(&self) -> f64 {
        self.0.value_before
    }

    /// Its value after, lower by the slippage and fees.
    #[getter]
    fn value_after(&self) -> f64 {
        self.0.value_after
    }

    /// What is left, as the class of account that was passed.
    #[getter]
    fn residual(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        unwrapped(py, self.0.residual.clone())
    }

    /// Slippage and fees together, zero or negative.
    fn cost(&self) -> f64 {
        self.0.cost()
    }

    /// The fall in the maintenance requirement, negative where closing raised
    /// it. The margin moves by this and `cost()` together.
    fn requirement_released(&self) -> f64 {
        self.0.requirement_released()
    }

    /// `restored` where the account was breached and is now covered,
    /// `still_covered`, `still_breached`, or `worsened` where it is breached by
    /// more than before.
    fn outcome(&self) -> &'static str {
        self.0.outcome().code()
    }

    /// The outcome in words, with what the close released and cost.
    fn explanation(&self) -> String {
        self.0.explanation()
    }

    /// One row per position closed. `quantity` has the sign of the position and
    /// `proceeds` is cash received at the mark. `slippage` and `fee` are zero or
    /// negative.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}

/// `account`, of either class, at the prices and volatilities after a joint
/// relative move, with the P&L of its perpetuals left unsettled.
///
/// `spot` moves spot, forwards, perpetual prices and the collateral that tracks
/// it, `vol` every volatility, and `collateral` every collateral price on top.
/// Spot and volatility move for `underlying`, or for all of them together
/// without it. Collateral in a moved bucket, named after a moved underlying or
/// listed in `tracking` moves with spot. Open orders keep their limit prices.
///
/// Raises `ValueError` for a move of -1 or below, other than one of -1 in
/// volatility, or a name the account does not hold.
#[pyfunction]
#[pyo3(signature = (account, *, spot = 0.0, vol = 0.0, collateral = 0.0, underlying = None,
    tracking = None))]
pub(crate) fn shock_margin_account(
    py: Python<'_>,
    account: Account,
    spot: f64,
    vol: f64,
    collateral: f64,
    underlying: Option<String>,
    tracking: Option<Vec<String>>,
) -> PyResult<Py<PyAny>> {
    let account = match account {
        Account::Standard(account) => helixrs::MarginedAccount::Standard {
            account: account.0,
            universes: Vec::new(),
        },
        Account::Portfolio(account) => helixrs::MarginedAccount::Portfolio(account.0),
    };
    let scope = helixrs::ShockScope {
        underlying,
        tracking: tracking.unwrap_or_default(),
    };
    let shock = helixrs::MarginShock {
        spot,
        vol,
        collateral,
    };
    let moved = account.shocked(&scope, &shock).map_err(value_err)?;
    unwrapped(py, moved)
}

/// Where the maintenance margin of `account` is breached as spot, volatility and
/// collateral move, at `as_of`, a time with a time zone.
///
/// A `StandardMarginAccount` is margined by `standard_margin` and needs its
/// `universes`; a `MarginAccount` is margined by `portfolio_margin`. The margin
/// is worked out again in full at every move. `spot`, `vol` and `collateral` are
/// the ranges searched, and `underlying` and `tracking` say what moves, as in
/// `shock_margin_account`. Open orders are not read.
///
/// The result has a single threshold only where one factor alone moves the
/// margin and the breach is crossed once. Otherwise read `surface_records()`.
/// A breach narrower than a step can be missed away from strikes.
///
/// Raises `ValueError` for an account that cannot be margined, a name it does
/// not hold, and a range that does not hold zero, reaches -1 (below -1 for
/// `vol`) or has no steps or more than 200.
#[pyfunction]
#[pyo3(signature = (account, *, spot, vol, collateral, as_of, universes = None, underlying = None,
    tracking = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn liquidation_boundary(
    py: Python<'_>,
    account: Account,
    spot: PyShockRange,
    vol: PyShockRange,
    collateral: PyShockRange,
    as_of: Timestamp,
    universes: Option<Vec<PyRiskUniverse>>,
    underlying: Option<String>,
    tracking: Option<Vec<String>>,
) -> PyResult<PyLiquidationBoundary> {
    let account = account.margined(universes)?;
    let scope = helixrs::ShockScope {
        underlying,
        tracking: tracking.unwrap_or_default(),
    };
    let ranges = helixrs::ShockRanges {
        spot: spot.0,
        vol: vol.0,
        collateral: collateral.0,
    };
    py.detach(|| helixrs::liquidation_boundary(&account, &scope, &ranges, as_of))
        .map(PyLiquidationBoundary)
        .map_err(value_err)
}

/// Closes part of the positions named at the prices in `account`, takes slippage
/// and fees from cash, and margins what is left at `as_of`.
///
/// An option is closed at its value and a perpetual at its mark price, whose
/// unsettled P&L is paid in the same proportion. Slippage is that of
/// `closeout_cost` for the part closed, under one of `assumptions` per
/// underlying. The fees are decimals of the size closed at spot. A
/// `StandardMarginAccount` needs its `universes`. To close out after a move,
/// pass the account `shock_margin_account` gives. Collateral is not sold.
///
/// Raises `ValueError` for an account that cannot be margined, a label that is
/// not exactly one option or perpetual of its underlying, a position closed
/// twice, a fraction outside zero to one, a negative fee, and an underlying
/// closed with no assumption.
#[pyfunction]
#[pyo3(signature = (account, closes, *, assumptions, as_of, perpetual_fee = 0.0, option_fee = 0.0,
    universes = None))]
pub(crate) fn partial_closeout(
    account: Account,
    closes: Vec<PyPartialClose>,
    assumptions: Vec<PyCloseoutAssumption>,
    as_of: Timestamp,
    perpetual_fee: f64,
    option_fee: f64,
    universes: Option<Vec<PyRiskUniverse>>,
) -> PyResult<PyPartialCloseout> {
    let account = account.margined(universes)?;
    let closes: Vec<_> = closes.into_iter().map(|c| c.0).collect();
    let terms = helixrs::CloseoutTerms {
        assumptions: assumptions.into_iter().map(|a| a.0).collect(),
        perpetual_fee,
        option_fee,
    };
    helixrs::partial_closeout(&account, &closes, &terms, as_of)
        .map(PyPartialCloseout)
        .map_err(value_err)
}
