//! The probabilities a listed volatility surface gives a price.

use jiff::Timestamp;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::records::PyRecords;

/// One expiry's distribution of the underlying's price, from
/// `ListedVolSurface.distribution`.
///
/// These are the probabilities option prices imply, under the forward measure.
/// They carry a risk premium and are not a forecast. A smile with butterfly
/// arbitrage has a negative density somewhere, which `negative_probability`
/// measures; `calibrate_listed_vols(..., butterfly_free=True)` fits one without.
#[pyclass(
    name = "PriceDistribution",
    module = "helixio.vols",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyPriceDistribution(pub(crate) helixrs::PriceDistribution);

#[pymethods]
impl PyPriceDistribution {
    fn __repr__(&self) -> String {
        format!(
            "PriceDistribution({}, forward={})",
            self.0.expiry(),
            self.0.forward()
        )
    }

    /// The instant the price is observed, in UTC.
    #[getter]
    fn expiry(&self) -> Timestamp {
        self.0.expiry()
    }

    /// The forward price, which is also the mean.
    #[getter]
    fn forward(&self) -> f64 {
        self.0.forward()
    }

    /// The probability density at `price`, per unit of price.
    fn density(&self, price: f64) -> f64 {
        self.0.density(price)
    }

    /// The probability that the price ends below `price`.
    fn probability_below(&self, price: f64) -> f64 {
        self.0.probability_below(price)
    }

    /// The probability that the price ends above `price`, accurate where it is
    /// too small to be one less `probability_below`.
    fn probability_above(&self, price: f64) -> f64 {
        self.0.probability_above(price)
    }

    /// The probability that the price ends between `low` and `high`.
    fn probability_between(&self, low: f64, high: f64) -> f64 {
        self.0.probability_between(low, high)
    }

    /// The price with `probability`, a decimal between 0 and 1, of ending below
    /// it.
    fn quantile(&self, probability: f64) -> PyResult<f64> {
        self.0.quantile(probability).map_err(value_err)
    }

    /// The mean, variance, skewness and excess kurtosis of the price, over the
    /// whole distribution. A fitted call wing often makes some infinite.
    fn moments(&self) -> PyPriceMoments {
        PyPriceMoments(self.0.moments())
    }

    /// The moments of the price given that it ends between `low` and `high`. They
    /// are finite where `moments` are not, and say nothing of the tails left out.
    fn moments_between(&self, low: f64, high: f64) -> PyPriceMoments {
        PyPriceMoments(self.0.moments_between(low, high))
    }

    /// How much probability the smile makes negative, as a positive number:
    /// zero on a smile with no butterfly arbitrage within ten standard
    /// deviations.
    fn negative_probability(&self) -> f64 {
        self.0.negative_probability()
    }

    /// `points` evenly spaced prices that leave `tail` probability out on each
    /// side.
    #[pyo3(signature = (points = 201, *, tail = 0.001))]
    fn prices(&self, points: usize, tail: f64) -> PyResult<Vec<f64>> {
        self.0.prices(points, tail).map_err(value_err)
    }

    /// One row per price: `price`, `density`, `probability_below` and
    /// `probability_above`. With no `prices`, those `prices()` gives.
    #[pyo3(signature = (prices = None))]
    fn records(&self, prices: Option<Vec<f64>>) -> PyResult<PyRecords> {
        let prices = match prices {
            Some(prices) => prices,
            None => self.prices(201, 0.001)?,
        };
        Ok(PyRecords::new(self.0.records(&prices)))
    }
}

/// The mean and standardised moments of a price, from
/// `PriceDistribution.moments` or `moments_between`.
///
/// A steep call wing makes the higher moments infinite. They read as `inf` then,
/// and a ratio with an infinite variance as `nan`.
#[pyclass(name = "PriceMoments", module = "helixio.vols", frozen)]
pub struct PyPriceMoments(helixrs::PriceMoments);

#[pymethods]
impl PyPriceMoments {
    fn __repr__(&self) -> String {
        let m = &self.0;
        format!(
            "PriceMoments(mean={}, variance={}, skewness={}, excess_kurtosis={})",
            m.mean, m.variance, m.skewness, m.excess_kurtosis
        )
    }

    /// The expected price: the forward, over the whole distribution.
    #[getter]
    fn mean(&self) -> f64 {
        self.0.mean
    }

    /// The variance, in squared price units.
    #[getter]
    fn variance(&self) -> f64 {
        self.0.variance
    }

    /// The third central moment over the standard deviation cubed.
    #[getter]
    fn skewness(&self) -> f64 {
        self.0.skewness
    }

    /// The fourth central moment over the variance squared, less three.
    #[getter]
    fn excess_kurtosis(&self) -> f64 {
        self.0.excess_kurtosis
    }
}
