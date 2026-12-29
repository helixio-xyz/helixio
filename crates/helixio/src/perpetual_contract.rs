//! Perpetuals that settle in their underlying or in a third asset.

use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::intraday::PyLinearPerpetual;

/// A perpetual future worth a fixed amount of its quote asset, which pays in
/// its underlying.
///
/// `multiplier` is units of the quote asset per contract. From price `a` to `b`,
/// `q` contracts earn `q * multiplier * (1/a - 1/b)` of the underlying.
/// `quantity_increment` is the smallest step in size, where the venue states
/// one. Raises `ValueError` for a blank name or a number that is not positive.
///
/// Currency exposure: the P&L is paid in the underlying, so a realised amount
/// in the underlying depends only on the entry and exit prices. An open
/// position's amount in the underlying also moves with its mark, because the
/// mark is the contract's price. A caller who reads it in the quote asset
/// multiplies it by the underlying's price at that time.
#[pyclass(
    name = "InversePerpetual",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyInversePerpetual(pub(crate) helixrs::InversePerpetual);

#[pymethods]
impl PyInversePerpetual {
    #[new]
    #[pyo3(signature = (underlying, *, quote, multiplier = 1.0, quantity_increment = None))]
    fn new(
        underlying: String,
        quote: String,
        multiplier: f64,
        quantity_increment: Option<f64>,
    ) -> PyResult<Self> {
        helixrs::InversePerpetual::new(helixrs::InversePerpetualTerms {
            underlying,
            quote,
            multiplier,
            quantity_increment,
        })
        .map(Self)
        .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        let t = self.0.terms();
        format!(
            "InversePerpetual({}, quote={}, multiplier={})",
            t.underlying, t.quote, t.multiplier
        )
    }

    /// What the contract is on, and the asset it pays in.
    #[getter]
    fn underlying(&self) -> &str {
        &self.0.terms().underlying
    }

    /// The asset prices are quoted in.
    #[getter]
    fn quote(&self) -> &str {
        &self.0.terms().quote
    }

    /// Units of the quote asset per contract.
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
    /// underlying. It falls as the price rises.
    fn notional(&self, quantity: f64, price: f64) -> f64 {
        self.0.notional(quantity, price)
    }
}

/// A perpetual future that pays in a third asset at a rate the contract fixes.
///
/// `multiplier` is units of the underlying per contract, and `conversion_rate`
/// units of `settlement` paid per unit of `quote`. It is no market rate and never
/// moves. `quantity_increment` is the smallest step in size, where the venue
/// states one. Raises `ValueError` for a blank name, a number that is not
/// positive, or a settlement asset that is the quote or the underlying.
///
/// Currency exposure: the P&L in the settlement asset is fixed by the rate, so a
/// move in the market rate does not change it. A caller who converts it to the
/// quote asset multiplies it by the market rate at that time.
#[pyclass(
    name = "QuantoPerpetual",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyQuantoPerpetual(pub(crate) helixrs::QuantoPerpetual);

#[pymethods]
impl PyQuantoPerpetual {
    #[new]
    #[pyo3(signature = (underlying, *, quote, settlement, conversion_rate, multiplier = 1.0,
        quantity_increment = None))]
    fn new(
        underlying: String,
        quote: String,
        settlement: String,
        conversion_rate: f64,
        multiplier: f64,
        quantity_increment: Option<f64>,
    ) -> PyResult<Self> {
        helixrs::QuantoPerpetual::new(helixrs::QuantoPerpetualTerms {
            underlying,
            quote,
            settlement,
            multiplier,
            conversion_rate,
            quantity_increment,
        })
        .map(Self)
        .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        let t = self.0.terms();
        format!(
            "QuantoPerpetual({}, quote={}, settlement={}, conversion_rate={}, multiplier={})",
            t.underlying, t.quote, t.settlement, t.conversion_rate, t.multiplier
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

    /// Units of the settlement asset paid per unit of the quote asset.
    #[getter]
    fn conversion_rate(&self) -> f64 {
        self.0.terms().conversion_rate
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

    /// The signed notional of `quantity` contracts at `price`, in the settlement
    /// asset at the contract's rate.
    fn notional(&self, quantity: f64, price: f64) -> f64 {
        self.0.notional(quantity, price)
    }
}

/// Any perpetual a ledger can hold.
#[derive(FromPyObject, IntoPyObject)]
pub(crate) enum PerpetualArg {
    Linear(PyLinearPerpetual),
    Inverse(PyInversePerpetual),
    Quanto(PyQuantoPerpetual),
}

impl From<PerpetualArg> for helixrs::PerpetualContract {
    fn from(contract: PerpetualArg) -> Self {
        match contract {
            PerpetualArg::Linear(c) => c.0.into(),
            PerpetualArg::Inverse(c) => c.0.into(),
            PerpetualArg::Quanto(c) => c.0.into(),
        }
    }
}

impl PerpetualArg {
    /// The Python class for `contract`.
    pub(crate) fn of(contract: helixrs::PerpetualContract) -> PyResult<Self> {
        match contract {
            helixrs::PerpetualContract::Linear(c) => Ok(Self::Linear(PyLinearPerpetual(c))),
            helixrs::PerpetualContract::Inverse(c) => Ok(Self::Inverse(PyInversePerpetual(c))),
            helixrs::PerpetualContract::Quanto(c) => Ok(Self::Quanto(PyQuantoPerpetual(c))),
            other => Err(value_err(format!("no Python class holds {other:?}"))),
        }
    }
}
