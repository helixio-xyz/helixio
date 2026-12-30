//! Impact prices from an order book, and perpetual marks rebuilt from
//! observations.

use jiff::{SignedDuration, Timestamp};
use pyo3::prelude::*;

use crate::exceptions::value_err;

/// A price level of an order book: `price` per unit of the underlying in the
/// quote asset, and `quantity` in contracts.
#[pyclass(name = "BookLevel", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone, Copy)]
pub struct PyBookLevel(helixrs::BookLevel);

#[pymethods]
impl PyBookLevel {
    fn __repr__(&self) -> String {
        format!(
            "BookLevel(price={}, quantity={})",
            self.0.price, self.0.quantity
        )
    }

    #[new]
    fn new(price: f64, quantity: f64) -> Self {
        Self(helixrs::BookLevel { price, quantity })
    }

    /// The price per unit of the underlying, in the quote asset.
    #[getter]
    fn price(&self) -> f64 {
        self.0.price
    }

    /// The size at the price, in contracts.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.quantity
    }
}

/// An order book at one time, as the caller observed it. The sides may be given
/// in any order. `time` needs a time zone.
#[pyclass(name = "OrderBook", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyOrderBook(helixrs::OrderBook);

#[pymethods]
impl PyOrderBook {
    fn __repr__(&self) -> String {
        format!(
            "OrderBook({}, bids={}, asks={})",
            self.0.time,
            self.0.bids.len(),
            self.0.asks.len()
        )
    }

    #[new]
    fn new(time: Timestamp, bids: Vec<PyBookLevel>, asks: Vec<PyBookLevel>) -> Self {
        Self(helixrs::OrderBook {
            time,
            bids: bids.into_iter().map(|level| level.0).collect(),
            asks: asks.into_iter().map(|level| level.0).collect(),
        })
    }

    /// When the book was observed.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time
    }

    /// The bids, in the order given.
    #[getter]
    fn bids(&self) -> Vec<PyBookLevel> {
        self.0
            .bids
            .iter()
            .map(|level| PyBookLevel(*level))
            .collect()
    }

    /// The asks, in the order given.
    #[getter]
    fn asks(&self) -> Vec<PyBookLevel> {
        self.0
            .asks
            .iter()
            .map(|level| PyBookLevel(*level))
            .collect()
    }
}

/// The notional an impact price is averaged over, with its unit: `quote` is an
/// amount of the quote asset, `contracts` a size in contracts.
#[pyclass(
    name = "ImpactNotional",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone, Copy)]
pub struct PyImpactNotional(helixrs::ImpactNotional);

#[pymethods]
impl PyImpactNotional {
    fn __repr__(&self) -> String {
        match self.0 {
            helixrs::ImpactNotional::Quote { amount, multiplier } => {
                format!("ImpactNotional.quote({amount}, multiplier={multiplier})")
            }
            helixrs::ImpactNotional::Contracts(size) => {
                format!("ImpactNotional.contracts({size})")
            }
        }
    }

    /// An amount of the quote asset, where each contract is `multiplier` units of
    /// the underlying. A level is worth `price × quantity × multiplier` of quote.
    #[staticmethod]
    #[pyo3(signature = (amount, *, multiplier))]
    fn quote(amount: f64, multiplier: f64) -> Self {
        Self(helixrs::ImpactNotional::Quote { amount, multiplier })
    }

    /// A size in contracts of the underlying.
    #[staticmethod]
    fn contracts(size: f64) -> Self {
        Self(helixrs::ImpactNotional::Contracts(size))
    }

    /// The amount, in the quote asset or in contracts.
    #[getter]
    fn amount(&self) -> f64 {
        match self.0 {
            helixrs::ImpactNotional::Quote { amount, .. }
            | helixrs::ImpactNotional::Contracts(amount) => amount,
        }
    }

    /// `"quote"` or `"contracts"`.
    #[getter]
    fn unit(&self) -> &'static str {
        match self.0 {
            helixrs::ImpactNotional::Quote { .. } => "quote",
            helixrs::ImpactNotional::Contracts(_) => "contracts",
        }
    }

    /// Units of the underlying per contract, for a quote notional; `None` for
    /// contracts.
    #[getter]
    fn multiplier(&self) -> Option<f64> {
        match self.0 {
            helixrs::ImpactNotional::Quote { multiplier, .. } => Some(multiplier),
            helixrs::ImpactNotional::Contracts(_) => None,
        }
    }
}

/// The impact bid and ask of one order book over one notional, in the quote
/// asset per unit of the underlying.
#[pyclass(name = "ImpactPrices", module = "helixio.risk", frozen)]
pub struct PyImpactPrices(helixrs::ImpactPrices);

#[pymethods]
impl PyImpactPrices {
    fn __repr__(&self) -> String {
        format!(
            "ImpactPrices(impact_bid={}, impact_ask={})",
            self.0.impact_bid, self.0.impact_ask
        )
    }

    /// When the book was observed.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time
    }

    /// The notional averaged over.
    #[getter]
    fn notional(&self) -> PyImpactNotional {
        PyImpactNotional(self.0.notional)
    }

    /// The average price to sell the notional into the bids.
    #[getter]
    fn impact_bid(&self) -> f64 {
        self.0.impact_bid
    }

    /// The average price to buy the notional from the asks.
    #[getter]
    fn impact_ask(&self) -> f64 {
        self.0.impact_ask
    }
}

/// The average prices to sell `notional` into the bids and buy it from the asks
/// of `book`. A side that holds less than the notional is refused.
///
/// Raises `ValueError` for a price, quantity, notional or multiplier that is not
/// positive, a crossed book, or a side short of the notional, naming the side,
/// what it holds and what was asked.
#[pyfunction]
#[pyo3(signature = (book, notional))]
pub(crate) fn impact_prices(
    book: &PyOrderBook,
    notional: &PyImpactNotional,
) -> PyResult<PyImpactPrices> {
    helixrs::impact_prices(&book.0, notional.0)
        .map(PyImpactPrices)
        .map_err(value_err)
}

/// How a perpetual's mark is rebuilt: spot plus the time-weighted average of
/// perp less spot over `window`, held within `lower_ratio` to `upper_ratio` of
/// spot. `perp_price` names the perp price the observations hold, as the caller
/// states it; it is reported back and never interpreted. With `max_gap` set, an
/// observation that stood longer than that before the next one, or the mark time,
/// refuses the mark.
#[pyclass(name = "MarkProfile", module = "helixio.risk", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyMarkProfile(helixrs::MarkProfile);

#[pymethods]
impl PyMarkProfile {
    fn __repr__(&self) -> String {
        format!(
            "MarkProfile(perp_price={:?}, lower_ratio={}, upper_ratio={})",
            self.0.perp_price, self.0.lower_ratio, self.0.upper_ratio
        )
    }

    #[new]
    #[pyo3(signature = (*, perp_price, window, lower_ratio, upper_ratio, max_gap=None))]
    fn new(
        perp_price: String,
        window: SignedDuration,
        lower_ratio: f64,
        upper_ratio: f64,
        max_gap: Option<SignedDuration>,
    ) -> Self {
        Self(helixrs::MarkProfile {
            perp_price,
            window,
            lower_ratio,
            upper_ratio,
            max_gap,
        })
    }

    /// The perp price the observations hold, as the caller named it.
    #[getter]
    fn perp_price(&self) -> String {
        self.0.perp_price.clone()
    }

    /// The length of the window the premium is averaged over.
    #[getter]
    fn window(&self) -> SignedDuration {
        self.0.window
    }

    /// The lowest mark, as a fraction of spot.
    #[getter]
    fn lower_ratio(&self) -> f64 {
        self.0.lower_ratio
    }

    /// The highest mark, as a fraction of spot.
    #[getter]
    fn upper_ratio(&self) -> f64 {
        self.0.upper_ratio
    }

    /// The longest an observation may stand before the next one, or the mark
    /// time; `None` takes the observations as they are.
    #[getter]
    fn max_gap(&self) -> Option<SignedDuration> {
        self.0.max_gap
    }
}

/// A perp and spot price observed together at `time`. Each observation holds
/// until the next one. `time` needs a time zone.
#[pyclass(
    name = "MarkObservation",
    module = "helixio.risk",
    frozen,
    from_py_object
)]
#[derive(Clone, Copy)]
pub struct PyMarkObservation(helixrs::MarkObservation);

#[pymethods]
impl PyMarkObservation {
    fn __repr__(&self) -> String {
        format!(
            "MarkObservation({}, perp={}, spot={})",
            self.0.time, self.0.perp, self.0.spot
        )
    }

    #[new]
    fn new(time: Timestamp, perp: f64, spot: f64) -> Self {
        Self(helixrs::MarkObservation { time, perp, spot })
    }

    /// When they were observed.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time
    }

    /// The perpetual's price, of the kind the profile names.
    #[getter]
    fn perp(&self) -> f64 {
        self.0.perp
    }

    /// The underlying's spot price.
    #[getter]
    fn spot(&self) -> f64 {
        self.0.spot
    }
}

/// A mark rebuilt at `time`. `clamp` is `"lower"` or `"upper"` where the mark
/// was held at a band edge, and `None` otherwise.
#[pyclass(name = "ReconstructedMark", module = "helixio.risk", frozen)]
pub struct PyReconstructedMark(helixrs::ReconstructedMark);

fn clamp_name(clamp: Option<helixrs::ClampBound>) -> Option<&'static str> {
    clamp.map(|bound| match bound {
        helixrs::ClampBound::Lower => "lower",
        helixrs::ClampBound::Upper => "upper",
    })
}

#[pymethods]
impl PyReconstructedMark {
    fn __repr__(&self) -> String {
        format!(
            "ReconstructedMark(mark={}, clamp={:?})",
            self.0.mark,
            clamp_name(self.0.clamp)
        )
    }

    /// The time the mark is for.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time
    }

    /// The spot price in force at that time.
    #[getter]
    fn spot(&self) -> f64 {
        self.0.spot
    }

    /// The time-weighted average of perp less spot over the window.
    #[getter]
    fn premium(&self) -> f64 {
        self.0.premium
    }

    /// Spot plus the premium, before the band is applied.
    #[getter]
    fn unclamped(&self) -> f64 {
        self.0.unclamped
    }

    /// The mark, within the band.
    #[getter]
    fn mark(&self) -> f64 {
        self.0.mark
    }

    /// `"lower"` or `"upper"` where the mark was held at a band edge, else `None`.
    #[getter]
    fn clamp(&self) -> Option<&'static str> {
        clamp_name(self.0.clamp)
    }
}

/// A reference mark and the mark rebuilt at its time. Where no mark can be
/// rebuilt, `mark` is `None` and `reason` says why.
#[pyclass(name = "MarkComparison", module = "helixio.risk", frozen)]
pub struct PyMarkComparison(helixrs::MarkComparison);

#[pymethods]
impl PyMarkComparison {
    fn __repr__(&self) -> String {
        format!(
            "MarkComparison({}, reference={})",
            self.0.time, self.0.reference
        )
    }

    /// The reference's time.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time
    }

    /// The reference mark.
    #[getter]
    fn reference(&self) -> f64 {
        self.0.reference
    }

    /// The rebuilt mark, or `None` where none could be built.
    #[getter]
    fn mark(&self) -> Option<PyReconstructedMark> {
        self.0.mark.map(PyReconstructedMark)
    }

    /// The rebuilt mark less the reference, or `None` where no mark was built.
    #[getter]
    fn difference(&self) -> Option<f64> {
        self.0.difference()
    }

    /// Why no mark could be built, or `None`.
    #[getter]
    fn reason(&self) -> Option<String> {
        self.0.reason.as_ref().map(ToString::to_string)
    }
}

/// The mark at `at`, from the observations in force over its window.
///
/// Raises `ValueError` for an invalid profile or observation, duplicate
/// observation times, no observation in force at `at`, none in force at the
/// window's start, or an observation standing longer than the profile's
/// `max_gap`.
#[pyfunction]
#[pyo3(signature = (observations, at, profile))]
pub(crate) fn reconstruct_mark(
    observations: Vec<PyMarkObservation>,
    at: Timestamp,
    profile: &PyMarkProfile,
) -> PyResult<PyReconstructedMark> {
    let observations: Vec<_> = observations.into_iter().map(|obs| obs.0).collect();
    helixrs::reconstruct_mark(&observations, at, &profile.0)
        .map(PyReconstructedMark)
        .map_err(value_err)
}

/// Compares the marks rebuilt at each reference time with the reference mark
/// there, one row per reference time.
///
/// Raises `ValueError` for an invalid profile, observation or reference mark,
/// or duplicate observation times. A reference time with no rebuildable mark
/// gets a row with its reason instead.
#[pyfunction]
#[pyo3(signature = (observations, profile, reference))]
pub(crate) fn reconcile_marks(
    observations: Vec<PyMarkObservation>,
    profile: &PyMarkProfile,
    reference: Vec<(Timestamp, f64)>,
) -> PyResult<Vec<PyMarkComparison>> {
    let observations: Vec<_> = observations.into_iter().map(|obs| obs.0).collect();
    helixrs::reconcile_marks(&observations, &profile.0, &reference)
        .map(|rows| rows.into_iter().map(PyMarkComparison).collect())
        .map_err(value_err)
}
