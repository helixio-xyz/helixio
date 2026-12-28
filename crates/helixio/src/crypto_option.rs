//! Crypto option terms and replay.
use crate::{exceptions::value_err, records, vocab::Named};
use jiff::Timestamp;
use pyo3::prelude::*;

/// Linear BTC or ETH call or put. The index ends in BTC/USD or ETH/USD.
/// Times require a time zone. Settlement and fees use the declared cash asset,
/// one unit per USD point per underlying unit. Premium is quoted separately.
/// The caller must verify that the declared assets are cash currencies.
#[pyclass(
    name = "CryptoOption",
    module = "helixio.products",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyCryptoOption(helixrs::CryptoOption);

#[pymethods]
impl PyCryptoOption {
    #[new]
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(underlying, *, strike, kind, trading_cutoff, expiry, index, premium_currency, settlement_currency, cash_asset, multiplier=1.0))]
    fn new(
        underlying: String,
        strike: f64,
        kind: Named<helixrs::OptionKind>,
        trading_cutoff: Timestamp,
        expiry: Timestamp,
        index: String,
        premium_currency: String,
        settlement_currency: String,
        cash_asset: &str,
        multiplier: f64,
    ) -> PyResult<Self> {
        let listed = helixrs::ListedOption::new(helixrs::ListedOptionTerms {
            underlying,
            quote: settlement_currency,
            strike,
            expiry,
            kind: kind.0,
            multiplier,
        })
        .map_err(value_err)?;
        helixrs::CryptoOption::new(listed, trading_cutoff, index, premium_currency, cash_asset)
            .map(Self)
            .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        format!(
            "CryptoOption({} {} {}, expiry={})",
            self.index(),
            self.strike(),
            self.0.listed().terms().kind,
            self.expiry()
        )
    }
    /// Underlying coin.
    #[getter]
    fn underlying(&self) -> &str {
        &self.0.listed().terms().underlying
    }
    /// Strike in USD per unit.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.listed().terms().strike
    }
    /// Call or put.
    #[getter]
    fn kind(&self) -> crate::products::PyOptionKind {
        self.0.listed().terms().kind.into()
    }
    /// Units per contract.
    #[getter]
    fn multiplier(&self) -> f64 {
        self.0.listed().terms().multiplier
    }
    /// Expiry instant.
    #[getter]
    fn expiry(&self) -> Timestamp {
        self.0.listed().terms().expiry
    }
    /// Last permitted fill time.
    #[getter]
    fn trading_cutoff(&self) -> Timestamp {
        self.0.trading_cutoff()
    }
    /// Reference index.
    #[getter]
    fn index(&self) -> &str {
        self.0.index()
    }
    /// Premium asset.
    #[getter]
    fn premium_currency(&self) -> &str {
        self.0.premium_currency()
    }
    /// Cash asset for fees and settlement.
    #[getter]
    fn settlement_currency(&self) -> &str {
        self.0.settlement_currency()
    }
}

/// Apply fills and expiry in time order to one position. Repeating the same
/// event id and inputs changes nothing. Conflicts raise ValueError.
#[pyclass(name = "CryptoOptionLedger", module = "helixio.risk")]
pub struct PyCryptoOptionLedger(helixrs::CryptoOptionLedger);

#[pymethods]
impl PyCryptoOptionLedger {
    #[new]
    fn new(contract: PyCryptoOption) -> Self {
        Self(helixrs::CryptoOptionLedger::new(contract.0))
    }
    fn __repr__(&self) -> String {
        format!("CryptoOptionLedger(quantity={})", self.quantity())
    }
    /// Signed contracts open.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.quantity()
    }
    /// Remaining value at a mark per underlying unit.
    fn value(&self, mark: f64) -> f64 {
        self.0.value(mark)
    }
    /// Net receipts in one currency, realised P&L when flat.
    fn cash(&self, currency: &str) -> f64 {
        self.0.cash(currency)
    }
    /// Buy with positive quantity or sell with negative quantity. Price is
    /// premium per unit. A positive total fee debits either side.
    #[pyo3(signature=(id,time,*,quantity,price,fee))]
    fn fill(
        &mut self,
        id: &str,
        time: Timestamp,
        quantity: f64,
        price: f64,
        fee: f64,
    ) -> PyResult<()> {
        self.0
            .fill(id, time, quantity, price, fee)
            .map_err(value_err)
    }
    /// Close with the opposite signed quantity and official final index.
    /// A position already closed by fills rejects settlement and posts no row.
    #[pyo3(signature=(id,time,*,quantity,final_index))]
    fn settle(
        &mut self,
        id: &str,
        time: Timestamp,
        quantity: f64,
        final_index: Option<f64>,
    ) -> PyResult<()> {
        self.0
            .settle(id, time, quantity, final_index)
            .map_err(value_err)
    }
    /// Event id, time, kind, currency and signed amount per cash entry.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.0.records())
    }
}
