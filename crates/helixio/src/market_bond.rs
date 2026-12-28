//! A bond on a market crossed to Python: `MarketContext.bond(id)` and
//! `MarketContext.bonds(ids)` return a `bonds.MarketBond`, whose readings
//! take no argument, and `bonds.readings(handles)` tables many of them.

use jiff::civil::Date;
use pyo3::prelude::*;

use helixrs::{MarketBond, MarketBondError};

use crate::records::PyRecords;
use crate::securities::PyBondSpec;
use crate::stores::PyFixedRateBond;
use crate::{PyMarket, err};

/// A bond on one dated market, resolved by any of its identifiers, with the
/// discount curve of its currency and its price fetched from the market's
/// data source where the market lacked them. Built by
/// `MarketContext.bond(id)` and `MarketContext.bonds(ids)`.
///
/// Every reading is taken at the market's date from the held price, with no
/// argument: `clean`, `dirty`, `accrued`, `settlement`, `yield_()`,
/// `yield_to_maturity()`, `z_spread()`, `dv01()`, `modified_duration()`,
/// `macaulay_duration()`, `convexity()`, and for a bond whose specification
/// states a call, `call_date`, `yield_to_call()` and `yield_to_worst()`.
/// Each equals the function it wraps called with this bond's price and
/// settlement. The bond is the bullet to maturity: its calls are read only
/// by the call yields and by `yield_()`, the yield the street quotes, which
/// is the yield to worst. `with_price(clean)` gives the same bond at another price.
#[pyclass(name = "MarketBond", frozen, module = "helixio.bonds", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyMarketBond {
    pub(crate) inner: MarketBond,
}

/// A handle's refusal as Python raises it: a fetch's gaps as `SnapshotError`,
/// the market's own refusal in its layer, an undated market as
/// `PricingError`, and a bond with no call asked its yield to call as
/// `ValueError`.
pub(crate) fn market_bond_err(py: Python<'_>, e: MarketBondError) -> PyErr {
    match e {
        MarketBondError::Fetch(snapshot) => crate::sources::snapshot_err(py, snapshot),
        MarketBondError::Pricing(pricing) => err(pricing),
        MarketBondError::Yield { error, .. } => {
            let raised = crate::SolveError::new_err(e.to_string());
            raised.set_cause(py, Some(err(error)));
            raised
        }
        MarketBondError::CallYield { error, .. } => {
            let raised = crate::SolveError::new_err(e.to_string());
            raised.set_cause(py, Some(err(error)));
            raised
        }
        MarketBondError::MissingFixing { .. } => {
            crate::MissingMarketInputError::new_err(e.to_string())
        }
        MarketBondError::NoCall { .. }
        | MarketBondError::NotLinked { .. }
        | MarketBondError::NoReferenceSwap { .. }
        | MarketBondError::UnknownTemplate { .. } => {
            pyo3::exceptions::PyValueError::new_err(e.to_string())
        }
        _ => crate::PricingError::new_err(e.to_string()),
    }
}

#[pymethods]
impl PyMarketBond {
    /// The security's canonical identifier.
    #[getter]
    fn identifier(&self) -> String {
        self.inner.identifier().to_owned()
    }

    /// The security's specification.
    #[getter]
    fn spec(&self) -> PyBondSpec {
        PyBondSpec {
            inner: self.inner.spec().clone(),
        }
    }

    /// The bond: the bullet to maturity.
    #[getter]
    fn bond(&self) -> PyFixedRateBond {
        PyFixedRateBond {
            inner: self.inner.bond().clone(),
        }
    }

    /// The market the readings are taken on: the one asked of, holding
    /// whatever was fetched for this bond.
    #[getter]
    fn market(&self) -> PyMarket {
        PyMarket {
            inner: self.inner.market().clone(),
        }
    }

    /// The market's date.
    #[getter]
    fn as_of(&self) -> Date {
        self.inner.as_of()
    }

    /// The date a trade on the market's date settles on.
    #[getter]
    fn settlement(&self) -> Date {
        self.inner.settlement()
    }

    /// The coupon accrued at settlement, per 100 of the face then alive.
    #[getter]
    fn accrued(&self) -> f64 {
        self.inner.accrued()
    }

    /// The clean price at settlement, per 100 of the face then alive: a
    /// sinking-fund bond's quoting basis, and per 100 face for a bullet.
    #[getter]
    fn clean(&self) -> f64 {
        self.inner.clean()
    }

    /// The dirty price at settlement, per 100 of the face then alive: clean
    /// plus accrued.
    #[getter]
    fn dirty(&self) -> f64 {
        self.inner.dirty()
    }

    /// The earliest issuer call after settlement, or `None` for a bond with
    /// none.
    #[getter]
    fn call_date(&self) -> Option<Date> {
        self.inner.call_date()
    }

    /// The yield the street quotes, a decimal on the security's own yield
    /// convention: the yield to worst. For a bond with a call after
    /// settlement, the lowest yield over its calls and maturity; for a bond
    /// with none, the yield to maturity. `FixedRateBond.yield_` is the
    /// other reading: the yield a price you state implies.
    fn quoted_yield(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner
            .quoted_yield()
            .map_err(|e| market_bond_err(py, e))
    }

    /// The yield to maturity, a decimal on the security's own yield
    /// convention, whatever the bond's calls. The risk readings and the swap
    /// spreads are taken at it.
    fn yield_to_maturity(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner
            .yield_to_maturity()
            .map_err(|e| market_bond_err(py, e))
    }

    /// The flat continuous spread over the discount curve of the bond's
    /// currency at which its flows reprice its price: the spread its quote
    /// pinned.
    fn z_spread(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner.z_spread().map_err(|e| market_bond_err(py, e))
    }

    /// DV01 per 100 face at the yield to maturity.
    fn dv01(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner.dv01().map_err(|e| market_bond_err(py, e))
    }

    /// Modified duration at the yield to maturity.
    fn modified_duration(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner
            .modified_duration()
            .map_err(|e| market_bond_err(py, e))
    }

    /// Macaulay duration at the yield to maturity.
    fn macaulay_duration(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner
            .macaulay_duration()
            .map_err(|e| market_bond_err(py, e))
    }

    /// Convexity at the yield to maturity.
    fn convexity(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner.convexity().map_err(|e| market_bond_err(py, e))
    }

    /// An inflation-linked bond's index ratio at settlement: its reference
    /// index over its base index. Its price, accrued and yield are real; times
    /// this ratio they are nominal. Raises `ValueError` for a nominal bond and
    /// `MissingMarketInputError` naming the index and month of a missing
    /// print.
    fn index_ratio(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner.index_ratio().map_err(|e| market_bond_err(py, e))
    }

    /// An inflation-linked bond's dirty price in nominal terms: the real
    /// dirty price times the index ratio.
    fn nominal_dirty(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner
            .nominal_dirty()
            .map_err(|e| market_bond_err(py, e))
    }

    /// An inflation-linked bond's accrued interest in nominal terms: the real
    /// accrued times the index ratio.
    fn nominal_accrued(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner
            .nominal_accrued()
            .map_err(|e| market_bond_err(py, e))
    }

    /// The yield to the earliest call after settlement. Raises `ValueError`
    /// naming the identifier for a bond with no call.
    fn yield_to_call(&self, py: Python<'_>) -> PyResult<f64> {
        self.inner
            .yield_to_call()
            .map_err(|e| market_bond_err(py, e))
    }

    /// The lowest yield over maturity and every call after settlement, as
    /// `(date, yield)`; for a bond with no call, the yield to maturity dated
    /// on the maturity.
    fn yield_to_worst(&self, py: Python<'_>) -> PyResult<(Date, f64)> {
        self.inner
            .yield_to_worst()
            .map_err(|e| market_bond_err(py, e))
    }

    /// The yield to maturity less the par rate of the reference swap from
    /// its spot date to the bond's maturity: the street spread to swaps. The
    /// par rate is restated on the compounding of the bond's yield first, so
    /// a semi-annual USD yield is set against the annual SOFR OIS rate
    /// restated semi-annually; the day count is not converted. The swap is `template` when named, else
    /// the reference swap of the bond's currency (SOFR OIS for USD, the swap
    /// against 6M EURIBOR for EUR). Raises `ValueError` for a currency with
    /// no reference swap or an unregistered template.
    #[pyo3(signature = (template = None))]
    fn i_spread(
        &self,
        py: Python<'_>,
        template: Option<crate::products::TemplateCode>,
    ) -> PyResult<f64> {
        let template = template.as_deref();
        self.inner
            .i_spread(template)
            .map_err(|e| market_bond_err(py, e))
    }

    /// The par-par asset-swap spread: the spread over the reference swap's
    /// floating index that values a package bought at the clean price plus
    /// the coupon accrued to the swap's spot date at zero. Over SOFR for USD
    /// and over 6M EURIBOR for EUR, where the z-spread is over the discount
    /// curve, so for a EUR bond the two differ by the EURIBOR basis. The
    /// swap is `template` when named. Raises as `i_spread`.
    #[pyo3(signature = (template = None))]
    fn asset_swap_spread(
        &self,
        py: Python<'_>,
        template: Option<crate::products::TemplateCode>,
    ) -> PyResult<f64> {
        let template = template.as_deref();
        self.inner
            .asset_swap_spread(template)
            .map_err(|e| market_bond_err(py, e))
    }

    /// The same bond at `clean`: its market holding `clean` as the quote and
    /// every reading taken from it. This handle is unchanged.
    fn with_price(&self, py: Python<'_>, clean: f64) -> PyResult<Self> {
        Ok(PyMarketBond {
            inner: self
                .inner
                .with_price(clean)
                .map_err(|e| market_bond_err(py, e))?,
        })
    }

    /// Every reading as one table row: `id`, `as_of`, `settlement`,
    /// `clean`, `dirty`, `accrued` (the three prices per 100 of the face
    /// alive at settlement), `yield` (`yield_()`, to worst),
    /// `yield_to_maturity`, `z_spread`, `dv01`, `modified_duration`,
    /// `macaulay_duration`, `convexity`, `call_date`, `yield_to_call`,
    /// `worst_date`, `yield_to_worst`, `i_spread` and `asset_swap_spread`. A bond with no call has an empty `call_date` and a
    /// `yield_to_call` of NaN; a bond whose currency has no reference swap
    /// has both swap spreads NaN.
    fn readings(&self, py: Python<'_>) -> PyResult<PyRecords> {
        self.inner
            .readings()
            .map(PyRecords::new)
            .map_err(|e| market_bond_err(py, e))
    }

    fn __repr__(&self) -> String {
        format!(
            "MarketBond({:?}, as_of={}, clean={:.6})",
            self.inner.identifier(),
            self.inner.as_of(),
            self.inner.clean()
        )
    }
}

/// The readings of every bond in `bonds`, one row each in order, as
/// `MarketBond.readings` spells a row.
#[pyfunction]
pub(crate) fn readings(py: Python<'_>, bonds: Vec<PyRef<'_, PyMarketBond>>) -> PyResult<PyRecords> {
    let held: Vec<MarketBond> = bonds.iter().map(|b| b.inner.clone()).collect();
    py.detach(|| helixrs::market::market_bond::readings(&held))
        .map(PyRecords::new)
        .map_err(|e| market_bond_err(py, e))
}
