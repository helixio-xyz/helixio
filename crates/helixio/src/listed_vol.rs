//! Volatility surfaces for listed options, the fit that builds one from
//! quotes, and the Greeks read from it.

use helixrs::{DeltaConvention, DeltaQuote};
use jiff::Timestamp;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::intraday::{PyListedOption, PyOptionMarket};
use crate::price_distribution::PyPriceDistribution;
use crate::records::PyRecords;
use crate::stores::PyDeltaConvention;
use crate::vocab::Named;

crate::vocab::simple_vocabulary! {
    /// What an option quote states: a lognormal `Vol`, a decimal per year of
    /// 365 days, or a `Premium` in the quote asset per unit of the underlying.
    PyOptionQuoteConvention, helixrs::OptionQuoteConvention, "OptionQuoteConvention",
    "helixio.vols", "an option quote convention";
    Vol,
    Premium,
}

crate::vocab::simple_vocabulary! {
    /// What a smile does when spot moves: each strike keeps its volatility
    /// (`StickyStrike`), or each delta does (`StickyDelta`).
    PySmileDynamics, helixrs::SmileDynamics, "SmileDynamics", "helixio.vols",
    "smile dynamics";
    StickyStrike,
    StickyDelta,
}

/// Raw SVI parameters of one expiry's total variance in log-moneyness
/// `k = ln(strike / forward)`:
/// `a + b * (rho * (k - m) + sqrt((k - m)**2 + sigma**2))`.
///
/// Raises `ValueError` unless `b >= 0`, `|rho| < 1`, `sigma > 0` and the least
/// total variance is positive. Arbitrage is reported by the surface and not
/// refused here.
#[pyclass(
    name = "SviParameters",
    module = "helixio.vols",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PySviParameters(helixrs::SviParameters);

#[pymethods]
impl PySviParameters {
    #[new]
    fn new(a: f64, b: f64, rho: f64, m: f64, sigma: f64) -> PyResult<Self> {
        helixrs::SviParameters::new(a, b, rho, m, sigma)
            .map(Self)
            .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        let p = &self.0;
        format!(
            "SviParameters(a={}, b={}, rho={}, m={}, sigma={})",
            p.a, p.b, p.rho, p.m, p.sigma
        )
    }

    /// The level.
    #[getter]
    fn a(&self) -> f64 {
        self.0.a
    }

    /// The average wing slope.
    #[getter]
    fn b(&self) -> f64 {
        self.0.b
    }

    /// The tilt.
    #[getter]
    fn rho(&self) -> f64 {
        self.0.rho
    }

    /// The centre, in log-moneyness.
    #[getter]
    fn m(&self) -> f64 {
        self.0.m
    }

    /// The width of the bend at the centre.
    #[getter]
    fn sigma(&self) -> f64 {
        self.0.sigma
    }

    /// The smallest total variance on the smile.
    fn least_variance(&self) -> f64 {
        self.0.least_variance()
    }

    /// Total variance at log-moneyness `k`.
    fn total_variance(&self, k: f64) -> f64 {
        self.0.total_variance(k)
    }

    /// Gatheral's `g` at log-moneyness `k`: the implied density is negative
    /// where it is.
    fn butterfly(&self, k: f64) -> f64 {
        self.0.butterfly(k)
    }
}

/// One expiry's smile and the market it was read from.
///
/// `svi` is total variance from `time`, when the quotes were observed, to
/// `expiry`. `forward` is the underlying's forward price for the expiry and
/// `discount` the factor from `time` to the payment. `quote_convention` records
/// what the quotes stated. Both times need a time zone.
#[pyclass(
    name = "ListedVolSlice",
    module = "helixio.vols",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyListedVolSlice(helixrs::ListedVolSlice);

#[pymethods]
impl PyListedVolSlice {
    #[new]
    #[pyo3(signature = (expiry, time, forward, svi, *, discount = 1.0,
        quote_convention = Named(helixrs::OptionQuoteConvention::Vol)))]
    fn new(
        expiry: Timestamp,
        time: Timestamp,
        forward: f64,
        svi: PySviParameters,
        discount: f64,
        quote_convention: Named<helixrs::OptionQuoteConvention>,
    ) -> Self {
        Self(helixrs::ListedVolSlice {
            expiry,
            time,
            forward,
            discount,
            quote_convention: quote_convention.value(),
            svi: svi.0,
        })
    }

    fn __repr__(&self) -> String {
        let s = &self.0;
        format!(
            "ListedVolSlice({}, time={}, forward={}, discount={})",
            s.expiry, s.time, s.forward, s.discount
        )
    }

    /// The instant the options expire, in UTC.
    #[getter]
    fn expiry(&self) -> Timestamp {
        self.0.expiry
    }

    /// When the quotes were observed, in UTC.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time
    }

    /// The forward price for the expiry.
    #[getter]
    fn forward(&self) -> f64 {
        self.0.forward
    }

    /// The discount factor from `time` to the payment.
    #[getter]
    fn discount(&self) -> f64 {
        self.0.discount
    }

    /// What the quotes behind the smile stated.
    #[getter]
    fn quote_convention(&self) -> PyOptionQuoteConvention {
        self.0.quote_convention.into()
    }

    /// The smile.
    #[getter]
    fn svi(&self) -> PySviParameters {
        PySviParameters(self.0.svi)
    }
}

/// The volatility surface of one underlying's listed options, from one
/// `ListedVolSlice` per expiry.
///
/// It is read as of `time`, the latest observation. At fixed log-moneyness,
/// total variance is linear in time between expiries and volatility is flat
/// beyond them; wings are linear in total variance. A delta is named `"25P"`,
/// `"ATM"` (the delta-neutral straddle) or `"25C"`, under `delta_convention`,
/// which must be a forward delta. Every `expiry` is a time with a time zone.
#[pyclass(
    name = "ListedVolSurface",
    module = "helixio.vols",
    frozen,
    from_py_object
)]
#[derive(Clone)]
pub struct PyListedVolSurface(pub(crate) helixrs::ListedVolSurface);

fn delta_quote(quote: &str) -> PyResult<DeltaQuote> {
    quote.parse().map_err(value_err)
}

#[pymethods]
impl PyListedVolSurface {
    #[new]
    #[pyo3(signature = (underlying, slices, *, quote,
        delta_convention = Named(DeltaConvention::Fwd)))]
    fn new(
        underlying: String,
        slices: Vec<PyListedVolSlice>,
        quote: String,
        delta_convention: Named<DeltaConvention>,
    ) -> PyResult<Self> {
        let slices = slices.into_iter().map(|s| s.0).collect();
        helixrs::ListedVolSurface::new(underlying, quote, delta_convention.value(), slices)
            .map(Self)
            .map_err(value_err)
    }

    fn __repr__(&self) -> String {
        format!(
            "ListedVolSurface({}/{}, {} expiries, time={})",
            self.0.underlying(),
            self.0.quote(),
            self.0.slices().len(),
            self.0.time()
        )
    }

    /// What the options are on.
    #[getter]
    fn underlying(&self) -> &str {
        self.0.underlying()
    }

    /// The asset strikes and premiums are in.
    #[getter]
    fn quote(&self) -> &str {
        self.0.quote()
    }

    /// The convention deltas are read under.
    #[getter]
    fn delta_convention(&self) -> PyDeltaConvention {
        self.0.delta_convention().into()
    }

    /// The latest observation, in UTC, which the surface is read as of.
    #[getter]
    fn time(&self) -> Timestamp {
        self.0.time()
    }

    /// The smiles, earliest expiry first.
    #[getter]
    fn slices(&self) -> Vec<PyListedVolSlice> {
        self.0
            .slices()
            .iter()
            .copied()
            .map(PyListedVolSlice)
            .collect()
    }

    /// The forward price for `expiry`.
    fn forward(&self, expiry: Timestamp) -> PyResult<f64> {
        self.0.forward(expiry).map_err(value_err)
    }

    /// The discount factor from the surface's time to `expiry`.
    fn discount(&self, expiry: Timestamp) -> PyResult<f64> {
        self.0.discount(expiry).map_err(value_err)
    }

    /// The lognormal volatility at `strike` for `expiry`, listed or not.
    fn vol(&self, strike: f64, expiry: Timestamp) -> PyResult<f64> {
        self.0.vol(strike, expiry).map_err(value_err)
    }

    /// The strike the market names `quote`. Where a premium-adjusted call
    /// delta has two strikes, the higher.
    fn strike_at(&self, quote: &str, expiry: Timestamp) -> PyResult<f64> {
        self.0
            .strike_at(delta_quote(quote)?, expiry)
            .map_err(value_err)
    }

    /// The volatility at the strike the market names `quote`.
    fn vol_at(&self, quote: &str, expiry: Timestamp) -> PyResult<f64> {
        self.0
            .vol_at(delta_quote(quote)?, expiry)
            .map_err(value_err)
    }

    /// The call volatility less the put volatility at the unsigned `delta`, a
    /// decimal such as `0.25`.
    fn risk_reversal(&self, delta: f64, expiry: Timestamp) -> PyResult<f64> {
        self.0.risk_reversal(delta, expiry).map_err(value_err)
    }

    /// The average of the call and put volatilities at the unsigned `delta`,
    /// less the delta-neutral volatility.
    fn butterfly(&self, delta: f64, expiry: Timestamp) -> PyResult<f64> {
        self.0.butterfly(delta, expiry).map_err(value_err)
    }

    /// The distribution of the underlying's price at `expiry`, listed or not, as
    /// the surface's option prices imply it. It carries a risk premium and is
    /// not a forecast.
    fn distribution(&self, expiry: Timestamp) -> PyResult<PyPriceDistribution> {
        self.0
            .distribution(expiry)
            .map(PyPriceDistribution)
            .map_err(value_err)
    }

    /// One row per expiry and strike, listed or not, with the `vol` there: the lines
    /// of a smile chart or the grid of a surface chart. With no `strikes`, each
    /// expiry gets its own, two and a half standard deviations either side of its
    /// `forward`. With no `expiries`, the listed ones.
    #[pyo3(signature = (strikes = None, expiries = None))]
    fn vol_records(
        &self,
        strikes: Option<Vec<f64>>,
        expiries: Option<Vec<Timestamp>>,
    ) -> PyResult<PyRecords> {
        let expiries =
            expiries.unwrap_or_else(|| self.0.slices().iter().map(|s| s.expiry).collect());
        self.0
            .vol_records(strikes.as_deref(), &expiries)
            .map(PyRecords::new)
            .map_err(value_err)
    }

    /// One row per expiry and probability, with the `price` that has
    /// `probability` below it: the lines of a fan chart. With no `expiries`, the
    /// listed ones.
    #[pyo3(signature = (probabilities, expiries = None))]
    fn quantile_records(
        &self,
        probabilities: Vec<f64>,
        expiries: Option<Vec<Timestamp>>,
    ) -> PyResult<PyRecords> {
        let expiries =
            expiries.unwrap_or_else(|| self.0.slices().iter().map(|s| s.expiry).collect());
        self.0
            .quantile_records(&probabilities, &expiries)
            .map(PyRecords::new)
            .map_err(value_err)
    }

    /// One row per listed expiry, at the strike equal to the forward.
    /// `forward_vol` covers the time since the expiry before, and is `nan`
    /// where total variance falls.
    fn term_structure(&self) -> PyRecords {
        PyRecords::new(self.0.term_structure())
    }

    /// One row per no-arbitrage condition the listed smiles fail, at its worst
    /// point: a `butterfly`, a `wing` past Lee's bound or a `calendar`.
    /// `amount` is negative. The table is empty when none fails.
    fn arbitrage_records(&self) -> PyRecords {
        PyRecords::new(self.0.arbitrage_records())
    }

    /// The surface after spot and every forward move by `relative`, a decimal
    /// (`0.05` is up 5%), with the smile moving as `dynamics` says.
    fn with_spot_shock(
        &self,
        relative: f64,
        dynamics: Named<helixrs::SmileDynamics>,
    ) -> PyResult<Self> {
        self.0
            .with_spot_shock(relative, dynamics.value())
            .map(Self)
            .map_err(value_err)
    }

    /// The market `option` is valued on at `at`: its expiry's forward, the
    /// volatility at its strike and the discount factor from `at`. Raises
    /// `ValueError` before the surface's time and after expiry.
    fn option_market(&self, option: &PyListedOption, at: Timestamp) -> PyResult<PyOptionMarket> {
        self.0
            .option_market(&option.0, at)
            .map(PyOptionMarket)
            .map_err(value_err)
    }

    /// The value and sensitivities of `option` at `at`, by automatic
    /// differentiation, with the smile moving as `dynamics` says.
    fn greeks(
        &self,
        option: &PyListedOption,
        at: Timestamp,
        dynamics: Named<helixrs::SmileDynamics>,
    ) -> PyResult<PyListedOptionGreeks> {
        self.0
            .greeks(&option.0, at, dynamics.value())
            .map(PyListedOptionGreeks)
            .map_err(value_err)
    }
}

/// A listed option's value and sensitivities, per unit of the underlying, in
/// the quote asset.
///
/// `delta` and `gamma` are against the forward for the option's expiry. For
/// spot Greeks, multiply `delta` by `forward / spot` and `gamma` by its square.
#[pyclass(name = "ListedOptionGreeks", module = "helixio.risk", frozen)]
pub struct PyListedOptionGreeks(helixrs::ListedOptionGreeks);

#[pymethods]
impl PyListedOptionGreeks {
    fn __repr__(&self) -> String {
        let g = &self.0;
        format!(
            "ListedOptionGreeks(price={}, delta={}, gamma={}, vega={}, theta={}, rho={})",
            g.price, g.delta, g.gamma, g.vega, g.theta, g.rho
        )
    }

    /// The market the option was valued on.
    #[getter]
    fn market(&self) -> PyOptionMarket {
        PyOptionMarket(self.0.market)
    }

    /// The forward price the option was valued on.
    #[getter]
    fn forward(&self) -> f64 {
        self.0.market.forward
    }

    /// The volatility the option was valued on.
    #[getter]
    fn vol(&self) -> f64 {
        self.0.market.vol
    }

    /// The discount factor the option was valued on.
    #[getter]
    fn discount(&self) -> f64 {
        self.0.market.discount
    }

    /// The discounted Black-76 value.
    #[getter]
    fn price(&self) -> f64 {
        self.0.price
    }

    /// The change in value per unit move of the forward.
    #[getter]
    fn delta(&self) -> f64 {
        self.0.delta
    }

    /// The change in `delta` per unit move of the forward.
    #[getter]
    fn gamma(&self) -> f64 {
        self.0.gamma
    }

    /// The change in value per unit of volatility: divide by 100 for a point.
    #[getter]
    fn vega(&self) -> f64 {
        self.0.vega
    }

    /// The rate the value changes as time passes, per day. Within the last day
    /// it can exceed the value left.
    #[getter]
    fn theta(&self) -> f64 {
        self.0.theta
    }

    /// The change in value per unit of the zero rate to expiry, with the forward
    /// held: divide by 10,000 for a basis point.
    #[getter]
    fn rho(&self) -> f64 {
        self.0.rho
    }
}

/// One expiry's quotes and the market they were observed in.
///
/// `quotes` holds `(strike, kind, value)` rows in any order, with `kind` `call`
/// or `put` and `value` a volatility or a premium as `quote_convention` says.
/// `forward` is the underlying's forward price for the expiry and `discount`
/// the factor from `time` to the payment. Both times need a time zone. Build one
/// from bids and asks with `prepare_option_chain`.
#[pyclass(name = "OptionChain", module = "helixio.vols", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyOptionChain(pub(crate) helixrs::OptionChain);

#[pymethods]
impl PyOptionChain {
    #[new]
    #[pyo3(signature = (expiry, time, forward, quotes, *, discount = 1.0,
        quote_convention = Named(helixrs::OptionQuoteConvention::Vol)))]
    fn new(
        expiry: Timestamp,
        time: Timestamp,
        forward: f64,
        quotes: Vec<(f64, Named<helixrs::OptionKind>, f64)>,
        discount: f64,
        quote_convention: Named<helixrs::OptionQuoteConvention>,
    ) -> Self {
        Self(helixrs::OptionChain {
            expiry,
            time,
            forward,
            discount,
            quote_convention: quote_convention.value(),
            quotes: quotes
                .into_iter()
                .map(|(strike, kind, value)| helixrs::OptionQuote {
                    strike,
                    kind: kind.value(),
                    value,
                    weight: 1.0,
                })
                .collect(),
        })
    }

    /// The forward price for the expiry.
    #[getter]
    fn forward(&self) -> f64 {
        self.0.forward
    }

    /// One row per quote, in the order given: `strike`, `kind`, `value` and the
    /// `weight` it counts with.
    fn records(&self) -> PyRecords {
        PyRecords::new(self.0.records())
    }

    fn __repr__(&self) -> String {
        let c = &self.0;
        format!(
            "OptionChain({}, time={}, forward={}, {} {} quotes)",
            c.expiry,
            c.time,
            c.forward,
            c.quotes.len(),
            c.quote_convention
        )
    }
}

/// Raw SVI and constrained SSVI surfaces fitted to the same quotes.
///
/// Raw SVI fits each expiry on its own and can hold arbitrage, which
/// `arbitrage_records` reports. SSVI fits all expiries together under bounds
/// that rule out butterfly and calendar arbitrage.
#[pyclass(name = "ListedVolFit", module = "helixio.vols", frozen)]
pub struct PyListedVolFit(helixrs::ListedVolFit);

#[pymethods]
impl PyListedVolFit {
    fn __repr__(&self) -> String {
        format!(
            "ListedVolFit({} expiries, {} quotes, {} rejected)",
            self.0.svi.slices().len(),
            self.0.residuals.len(),
            self.0.rejected.len()
        )
    }

    /// The raw SVI surface.
    #[getter]
    fn svi(&self) -> PyListedVolSurface {
        PyListedVolSurface(self.0.svi.clone())
    }

    /// The SSVI surface.
    #[getter]
    fn ssvi(&self) -> PyListedVolSurface {
        PyListedVolSurface(self.0.ssvi.clone())
    }

    /// The `(rho, eta, gamma)` all SSVI expiries share. One expiry does not
    /// determine `eta` and `gamma` separately.
    #[getter]
    fn ssvi_parameters(&self) -> (f64, f64, f64) {
        let p = &self.0.ssvi_parameters;
        (p.rho, p.eta, p.gamma)
    }

    /// One row per surface (`svi` or `ssvi`) and expiry: the market the smile
    /// keeps, its SVI parameters, its volatility errors and whether it was
    /// accepted.
    fn parameters(&self) -> PyRecords {
        PyRecords::new(self.0.parameters())
    }

    /// One row per fitted quote: its volatility and premium, and each
    /// surface's error, model less market.
    fn residual_records(&self) -> PyRecords {
        PyRecords::new(self.0.residual_records())
    }

    /// One row per quote that was not fitted, and the reason.
    fn rejected_records(&self) -> PyRecords {
        PyRecords::new(self.0.rejected_records())
    }

    /// One row per no-arbitrage condition that fails, with a `source` of
    /// `quotes`, `svi` or `ssvi`.
    fn arbitrage_records(&self) -> PyRecords {
        PyRecords::new(self.0.arbitrage_records())
    }
}

/// Fits raw SVI and SSVI to `chains`, one per expiry, of options on
/// `underlying` quoted in `quote`.
///
/// Quotes that cannot be used are set aside with a reason; each expiry needs
/// five usable strikes. `vega_weighted` weights quotes by vega and not equally.
/// An expiry is accepted when its RMS volatility error is at most `accept`
/// times its mean volatility; a poor fit is returned, not refused.
/// `butterfly_free` keeps each raw SVI smile's density from going negative. It
/// changes only a smile that has butterfly arbitrage, which then fits a little
/// less closely.
#[pyfunction]
#[pyo3(signature = (underlying, chains, *, quote,
    delta_convention = Named(DeltaConvention::Fwd), vega_weighted = true, accept = 0.01,
    butterfly_free = false))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_listed_vols(
    py: Python<'_>,
    underlying: &str,
    chains: Vec<PyOptionChain>,
    quote: &str,
    delta_convention: Named<DeltaConvention>,
    vega_weighted: bool,
    accept: f64,
    butterfly_free: bool,
) -> PyResult<PyListedVolFit> {
    let chains: Vec<_> = chains.into_iter().map(|c| c.0).collect();
    let spec = helixrs::ListedVolSpec {
        vega_weighted,
        accept,
        butterfly_free,
    };
    py.detach(|| {
        helixrs::calibrate_listed_vols(underlying, quote, delta_convention.value(), &chains, &spec)
    })
    .map(PyListedVolFit)
    .map_err(value_err)
}
