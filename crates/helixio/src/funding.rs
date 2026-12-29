//! Funding rates and payments of perpetual futures.

use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::intraday::{PyFundingPayment, PyPositionActivity};
use crate::records;

/// How a funding rate follows from a premium. The rules are the caller's.
///
/// Every rate is a decimal per hour, positive when a long position pays.
/// Divide a rate quoted for eight hours by eight. With `p` the premium divided
/// by `convergence_hours`, the hourly rate is `p` plus `interest_rate - p` held
/// within `interest_bound` of zero, then held between `min_rate` and `max_rate`.
/// That bound is the clamp some venues call dampening.
#[pyclass(
    name = "FundingPolicy",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyFundingPolicy(pub(crate) helixrs::FundingPolicy);

#[pymethods]
impl PyFundingPolicy {
    #[new]
    #[pyo3(signature = (*, convergence_hours, interest_rate = 0.0, interest_bound = 0.0,
        min_rate = None, max_rate = None))]
    fn new(
        convergence_hours: f64,
        interest_rate: f64,
        interest_bound: f64,
        min_rate: Option<f64>,
        max_rate: Option<f64>,
    ) -> PyResult<Self> {
        let policy = helixrs::FundingPolicy {
            convergence_hours,
            interest_rate,
            interest_bound,
            min_rate,
            max_rate,
        };
        policy.hourly_rate(0.0).map_err(value_err)?;
        Ok(Self(policy))
    }

    fn __repr__(&self) -> String {
        format!(
            "FundingPolicy(convergence_hours={}, interest_rate={}, interest_bound={})",
            self.0.convergence_hours, self.0.interest_rate, self.0.interest_bound
        )
    }

    /// The hourly rate for `premium`, a decimal of the underlying's price.
    /// Average the premium first where the rules say so.
    fn hourly_rate(&self, premium: f64) -> PyResult<f64> {
        self.0.hourly_rate(premium).map_err(value_err)
    }
}

/// A funding rate in force from `time` until the next one. `hourly_rate` is a
/// decimal per hour, positive when a long position pays, and `price` is the
/// underlying's, which turns a size into the amount the rate is charged on.
#[pyclass(name = "FundingRate", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyFundingRate(helixrs::FundingRate);

#[pymethods]
impl PyFundingRate {
    #[new]
    fn new(time: Timestamp, hourly_rate: f64, price: f64) -> Self {
        Self(helixrs::FundingRate {
            time,
            hourly_rate,
            price,
        })
    }

    fn __repr__(&self) -> String {
        let r = &self.0;
        format!("FundingRate({}, {} @ {})", r.time, r.hourly_rate, r.price)
    }
}

/// A running total of funding per unit of the underlying in the quote asset,
/// or per unit of the quote asset for an inverse perpetual, rising when a long
/// position pays. A quanto's payment is this times its conversion rate. Only
/// differences are read.
#[pyclass(name = "FundingIndex", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyFundingIndex(helixrs::FundingIndex);

#[pymethods]
impl PyFundingIndex {
    #[new]
    fn new(time: Timestamp, value: f64) -> Self {
        Self(helixrs::FundingIndex { time, value })
    }

    fn __repr__(&self) -> String {
        format!("FundingIndex({}, {})", self.0.time, self.0.value)
    }
}

/// The funding of one position over a window. Amounts are in the settlement
/// asset, positive when received.
#[pyclass(name = "FundingAccrual", module = "helixio.risk", frozen)]
pub struct PyFundingAccrual(pub(crate) helixrs::FundingAccrual);

#[pymethods]
impl PyFundingAccrual {
    fn __repr__(&self) -> String {
        format!(
            "FundingAccrual(payments={}, paid={:.2}, closing_accrued={:.2})",
            self.0.payments.len(),
            self.0.paid(),
            self.0.closing_accrued
        )
    }

    /// The asset every amount is in.
    #[getter]
    fn settlement(&self) -> &str {
        &self.0.settlement
    }

    /// What was accrued and unpaid at the start.
    #[getter]
    fn opening_accrued(&self) -> f64 {
        self.0.opening_accrued
    }

    /// What is accrued and unpaid at the end: `opening_accrued` plus the
    /// amounts in `records` less the payments. It opens the next window.
    #[getter]
    fn closing_accrued(&self) -> f64 {
        self.0.closing_accrued
    }

    /// What was paid, in time order, ready for a `PositionActivity`.
    #[getter]
    fn payments(&self) -> Vec<PyFundingPayment> {
        self.0
            .payments
            .iter()
            .copied()
            .map(PyFundingPayment)
            .collect()
    }

    /// The payments summed.
    fn paid(&self) -> f64 {
        self.0.paid()
    }

    /// One row per stretch of time with one size and one rate. `index_change`
    /// is funding per unit of the underlying, and `start` and `end` are RFC 3339
    /// text in UTC. Where an index was given, `hourly_rate` and `price` are
    /// `nan`.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}

/// How far the prices to trade a set amount are from `price`, the
/// underlying's, as a decimal of it. It is positive where `impact_bid` is
/// above, negative where `impact_ask` is below, and otherwise zero.
#[pyfunction]
pub(crate) fn funding_premium(impact_bid: f64, impact_ask: f64, price: f64) -> PyResult<f64> {
    helixrs::funding_premium(impact_bid, impact_ask, price).map_err(value_err)
}

/// Accrues the funding of a perpetual position from `start`, included, to
/// `end`, excluded, on the size held after each fill and transfer.
///
/// Give `rates`, each in force until the next and for at most `max_rate_age`,
/// or `index`, with a level wherever a held size changes, is paid or meets an
/// end of the window. What has accrued is paid at each of `settlements`.
/// `opening_accrued` is the `closing_accrued` of the window before.
///
/// The activity's marks and its own `funding` are not used. Raises `ValueError`
/// for an invalid input, and for a rate or level that is missing or too old
/// while a size is held. Times need a time zone.
#[pyfunction]
#[pyo3(signature = (activity, start, end, *, rates = None, max_rate_age = None, index = None,
    settlements = None, opening_accrued = 0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn accrue_funding(
    activity: PyPositionActivity,
    start: Timestamp,
    end: Timestamp,
    rates: Option<Vec<PyFundingRate>>,
    max_rate_age: Option<SignedDuration>,
    index: Option<Vec<PyFundingIndex>>,
    settlements: Option<Vec<Timestamp>>,
    opening_accrued: f64,
) -> PyResult<PyFundingAccrual> {
    let accrue = |source: helixrs::FundingSource<'_>| {
        helixrs::accrue_funding(
            &activity.0,
            source,
            settlements.as_deref().unwrap_or_default(),
            opening_accrued,
            start,
            end,
        )
        .map(PyFundingAccrual)
        .map_err(value_err)
    };
    with_source(rates, max_rate_age, index, accrue)
}

/// Funding paid at the time of each of `rates`, for `period_hours`, on the size
/// held just before that time, whatever was held earlier. A fill or transfer at
/// the same time comes after the payment. Nothing is paid where nothing is held.
///
/// Raises `ValueError` for an invalid input or a rate outside the window.
#[pyfunction]
#[pyo3(signature = (activity, rates, start, end, *, period_hours))]
pub(crate) fn periodic_funding(
    activity: PyPositionActivity,
    rates: Vec<PyFundingRate>,
    start: Timestamp,
    end: Timestamp,
    period_hours: f64,
) -> PyResult<Vec<PyFundingPayment>> {
    let rates: Vec<_> = rates.into_iter().map(|r| r.0).collect();
    helixrs::periodic_funding(&activity.0, &rates, period_hours, start, end)
        .map(|payments| payments.into_iter().map(PyFundingPayment).collect())
        .map_err(value_err)
}

/// Reads the arguments that name a source of funding, and hands it to `read`.
pub(crate) fn with_source<T>(
    rates: Option<Vec<PyFundingRate>>,
    max_rate_age: Option<SignedDuration>,
    index: Option<Vec<PyFundingIndex>>,
    read: impl FnOnce(helixrs::FundingSource<'_>) -> PyResult<T>,
) -> PyResult<T> {
    match (rates, max_rate_age, index) {
        (Some(rates), Some(max_age), None) => {
            let rates: Vec<_> = rates.into_iter().map(|r| r.0).collect();
            read(helixrs::FundingSource::Rates {
                rates: &rates,
                max_age,
            })
        }
        (None, None, Some(index)) => {
            let index: Vec<_> = index.into_iter().map(|i| i.0).collect();
            read(helixrs::FundingSource::Index(&index))
        }
        _ => Err(value_err("give rates with max_rate_age, or index alone")),
    }
}
