//! The market stores a Python caller pins — survival, inflation, base
//! correlation, FX volatility — and the bond handle three products are
//! written on.
//!
//! Each class is a frozen handle over the core's own type. The one accessor
//! each store carries is the **passive** instantiation a pricer uses — the
//! same trait method under `f64` — so a number read here is a number the
//! valuation would have read.

use std::sync::Arc;

use helixrs::curves::inflation::{
    Inflation, InflationCurve, LevelInterpolation, PiecewiseInflation,
};
use helixrs::curves::survival::{FlatHazard, PiecewiseSurvival, Survival, SurvivalProbability};
use helixrs::instruments::bonds;
use helixrs::marketdata::base_correlation::BaseCorrelation;
use helixrs::marketdata::cms_spread_correlation::CmsSpreadCorrelationCurve;
use helixrs::marketdata::credit_vol::CreditVolSurface;
use helixrs::marketdata::fx::CurrencyPair;
use helixrs::marketdata::fx_vol::{DeltaConvention, DeltaQuote, FxVolSmile, FxVolSurface};
use helixrs::marketdata::rate_vol::{RateVolSurface, VolConvention};
use helixrs::statics::conventions::{Frequency, YieldBasis};
use helixrs::statics::securities::PriceBasis;
use helixrs::{FixedRateBond, FlatSpread, PiecewiseSpread};
use jiff::civil::Date;
use pyo3::prelude::*;

use crate::vocab::Named;
use crate::{currency, err, value_err};

crate::vocab::simple_vocabulary! {
    /// How an FX delta is quoted: `Spot` or `Fwd`, each plain or
    /// premium-adjusted (`PaSpot`, `PaFwd`).
    PyDeltaConvention, DeltaConvention, "DeltaConvention", "helixio.vols", "a delta convention";
    Spot,
    Fwd,
    PaSpot,
    PaFwd,
}

crate::vocab::simple_vocabulary! {
    /// How a rate volatility is quoted: `Normal` (basis-point) or `Lognormal`.
    PyVolConvention, VolConvention, "VolConvention", "helixio.vols", "a volatility convention";
    Normal,
    Lognormal,
}

crate::vocab::simple_vocabulary! {
    /// What a cube's strikes measure: an `Absolute` rate, or a
    /// `SpreadToAtm` over the forward.
    PyStrikeAxis, helixrs::StrikeAxis, "StrikeAxis", "helixio.vols", "a strike axis";
    Absolute,
    SpreadToAtm,
}

crate::vocab::simple_vocabulary! {
    /// The convention a quoted yield is stated under: a street convention
    /// (`UsStreet`, `UkGilt`, `DeGovt`, or the bond's own `Default`), a fixed
    /// compounding (`Annual` … `Monthly`, `Continuous`, `Simple`), or one of
    /// the two conventions that are not a discounting relationship (`Ise`,
    /// `JapaneseSimple`). Every `yield_convention` parameter takes the member
    /// or its spelling (`"ust"`, `"semiannual"`, `"jgb"`).
    PyYieldConvention, helixrs::YieldQuoteConvention, "YieldConvention", "helixio.bonds",
    "a yield convention";
    Default,
    UsStreet,
    UkGilt,
    DeGovt,
    Annual,
    SemiAnnual,
    Quarterly,
    Monthly,
    Continuous,
    Simple,
    Ise,
    JapaneseSimple,
}

/// The yield basis a quote is stated on, from the convention a caller named.
///
/// A basis is a compounding **and** a frequency, and a caller who could state
/// one without the other could only get the pairing wrong. So it crosses as a
/// single name — the package's vocabulary style, as `parse_delta_convention`
/// above — resolved against the bond's own payment frequency. The two
/// conventions with no single basis are refused here by name: the readings
/// that reach this (a duration, a convexity, a calibration instrument) need one.
pub(crate) fn parse_yield_basis(
    yield_convention: Named<helixrs::YieldQuoteConvention>,
    bond_frequency: Frequency,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<YieldBasis> {
    // The resolution, and its refusal, are the core's.
    yield_convention
        .value()
        .basis_on(
            bond_frequency,
            day_count.map(crate::calendars::DayCount::convention),
        )
        .map_err(err)
}

/// A spread curve: a continuously compounded spread over a date, applied on
/// top of the discounting a security is priced on. Dated, its pillars are
/// free parameters and report risk on the `security_spread` axis; flat, it
/// is declared data and reports none.
#[pyclass(
    name = "SpreadCurve",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PySpreadCurve {
    pub(crate) inner: Arc<helixrs::Curve>,
}

#[pymethods]
impl PySpreadCurve {
    fn __repr__(&self) -> String {
        format!(
            "SpreadCurve({}, {} pillars)",
            self.reference_date(),
            self.pillars().len()
        )
    }

    /// A dated spread from `(date, spread)` pillars, linear between them and
    /// flat beyond the last; every pillar lies after `reference`.
    #[new]
    pub(crate) fn new(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] pillars: Vec<(Date, f64)>,
    ) -> PyResult<Self> {
        let curve = PiecewiseSpread::new(reference, &pillars).map_err(err)?;
        Ok(Self {
            inner: Arc::new(helixrs::Curve::PiecewiseSpread(curve)),
        })
    }

    /// One constant spread, anchored at `reference`.
    #[staticmethod]
    pub(crate) fn flat(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        spread: f64,
    ) -> PyResult<Self> {
        let curve = FlatSpread::new(reference, spread).map_err(err)?;
        Ok(Self {
            inner: Arc::new(helixrs::Curve::FlatSpread(curve)),
        })
    }

    /// The date the spread is measured from.
    fn reference_date(&self) -> Date {
        match self.inner.as_ref() {
            helixrs::Curve::PiecewiseSpread(c) => c.reference_date(),
            helixrs::Curve::FlatSpread(c) => c.reference_date(),
            _ => unreachable!("a spread curve holds a spread arm"),
        }
    }

    /// The spread at `at`, in continuously compounded zero-rate terms.
    fn spread(&self, #[pyo3(from_py_with = crate::dates_arg::date)] at: Date) -> PyResult<f64> {
        match self.inner.as_ref() {
            helixrs::Curve::PiecewiseSpread(c) => c.spread_at(at).map_err(err),
            helixrs::Curve::FlatSpread(c) => Ok(c.spread()),
            _ => unreachable!("a spread curve holds a spread arm"),
        }
    }

    /// The dated pillars as `(date, spread)`; a flat spread has none.
    fn pillars(&self) -> Vec<(Date, f64)> {
        match self.inner.as_ref() {
            helixrs::Curve::PiecewiseSpread(c) => c
                .pillar_dates()
                .iter()
                .copied()
                .zip(c.parameters().iter().copied())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The discount factor the spread alone contributes at `at`: `exp(−s·τ)`.
    fn discount(&self, #[pyo3(from_py_with = crate::dates_arg::date)] at: Date) -> PyResult<f64> {
        use helixrs::YieldCurve;
        helixrs::market::context::ResolvedCurve::<f64>::lift(&self.inner)
            .discount(at)
            .map_err(err)
    }
}

/// A repo spread: the simple spreads a desk marks — GC against the overnight
/// curve, a special against GC — at dated pillars, linear between them and
/// flat outside, accruing on a money-market `basis`. Pinned with
/// `MarketContext.with_repo_spread` over a base, it adds in simple-rate space,
/// `1/P = 1/P_base + s·τ`, and its pillars report risk on the repo axis.
#[pyclass(
    name = "RepoSpreadCurve",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PyRepoSpreadCurve {
    pub(crate) inner: Arc<helixrs::Curve>,
}

impl PyRepoSpreadCurve {
    fn spread_curve(&self) -> &helixrs::curves::spread::RepoSpread {
        match self.inner.as_ref() {
            helixrs::Curve::RepoSpread(c) => c,
            _ => unreachable!("a repo spread curve holds a repo spread"),
        }
    }
}

#[pymethods]
impl PyRepoSpreadCurve {
    fn __repr__(&self) -> String {
        format!(
            "RepoSpreadCurve({}, {} pillars, {})",
            self.reference_date(),
            self.spread_curve().pillar_dates().len(),
            self.spread_curve().day_count().code()
        )
    }

    /// A repo spread from `(date, spread)` pillars after `reference`, accruing
    /// on `day_count` (ACT/360 for USD and EUR, ACT/365.FIXED for GBP).
    #[new]
    #[pyo3(signature = (reference, pillars, day_count = crate::calendars::DayCount::parsed("ACT/360")))]
    pub(crate) fn new(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] pillars: Vec<(Date, f64)>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve =
            helixrs::curves::spread::RepoSpread::new(reference, &pillars, day_count.convention())
                .map_err(err)?;
        Ok(Self {
            inner: Arc::new(helixrs::Curve::RepoSpread(curve)),
        })
    }

    /// The spread over `base` that reprices term repos quoted from its
    /// reference date, `quotes` as `(maturity, simple rate)` on `day_count`:
    /// each pillar is the rate less the base's simple rate to that date.
    #[staticmethod]
    #[pyo3(signature = (base, quotes, day_count = crate::calendars::DayCount::parsed("ACT/360")))]
    fn from_term_rates(
        base: &crate::PyDiscountCurve,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] quotes: Vec<(Date, f64)>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve = helixrs::curves::spread::RepoSpread::from_term_rates(
            &base.inner.view::<f64>(),
            &quotes,
            day_count.convention(),
        )
        .map_err(err)?;
        Ok(Self {
            inner: Arc::new(helixrs::Curve::RepoSpread(curve)),
        })
    }

    /// The date the spread is measured from.
    fn reference_date(&self) -> Date {
        self.spread_curve().reference_date()
    }

    /// The pillars as `(date, spread)`.
    fn pillars(&self) -> Vec<(Date, f64)> {
        self.spread_curve().pillars()
    }

    /// The money-market day count the spread accrues on.
    fn day_count(&self) -> crate::calendars::PyDayCountFraction {
        self.spread_curve().day_count().into()
    }

    /// The spread at `at`.
    fn spread(&self, #[pyo3(from_py_with = crate::dates_arg::date)] at: Date) -> PyResult<f64> {
        self.spread_curve().spread(at).map_err(err)
    }
}

/// A survival curve: an issuer's or an index's probability of surviving to a
/// date.
#[pyclass(
    name = "SurvivalCurve",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PySurvivalCurve {
    pub(crate) inner: Arc<Survival>,
    /// The ladder the curve was bootstrapped from, when it was; carried into
    /// `with_credit_curve` so a par-basis reading on the credit axis can flip
    /// through it, exactly as a `DiscountCurve` carries its own.
    pub(crate) provenance: Option<Arc<helixrs::calibration::CurveProvenance>>,
    /// What the curve was calibrated from, when it was; carried into
    /// `with_credit_curve` so quote-held recovery risk can solve it again.
    pub(crate) refit: Option<Arc<helixrs::calibration::SurvivalRefit>>,
}

#[pymethods]
impl PySurvivalCurve {
    pub(crate) fn __repr__(&self) -> String {
        {
            use helixrs::curves::survival::SurvivalProbability;
            let kind = match self.inner.as_ref() {
                helixrs::Survival::FlatHazard(_) => "flat hazard",
                helixrs::Survival::Isda(_) => "ISDA",
                helixrs::Survival::Piecewise(_) => "piecewise",
                helixrs::Survival::Density(_) => "default density",
                _ => "shocked",
            };
            format!(
                "SurvivalCurve({}, {kind}{})",
                self.inner.view::<f64>().reference_date(),
                if self.provenance.is_some() {
                    ", calibrated"
                } else {
                    ""
                }
            )
        }
    }

    /// Builds a piecewise curve from `(date, survival_probability)` pillars.
    #[new]
    #[pyo3(signature = (reference, pillars, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    pub(crate) fn new(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] pillars: Vec<(Date, f64)>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve =
            PiecewiseSurvival::new(reference, &pillars, day_count.convention()).map_err(err)?;
        Ok(Self {
            inner: Arc::new(Survival::Piecewise(curve)),
            provenance: None,
            refit: None,
        })
    }

    /// A curve stated by its default density: `(date, density)` nodes, the first on
    /// `reference`, the density linear between them and flat past the last;
    /// survival is one less its integral.
    #[staticmethod]
    #[pyo3(signature = (reference, nodes, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    pub(crate) fn default_density(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] nodes: Vec<(Date, f64)>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve = helixrs::DensitySurvival::new(reference, &nodes, day_count.convention())
            .map_err(err)?;
        Ok(Self {
            inner: Arc::new(Survival::Density(curve)),
            provenance: None,
            refit: None,
        })
    }

    /// A curve with one constant hazard rate.
    #[staticmethod]
    #[pyo3(signature = (reference, hazard, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    pub(crate) fn flat_hazard(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        hazard: f64,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve = FlatHazard::new(reference, hazard, day_count.convention()).map_err(err)?;
        Ok(Self {
            inner: Arc::new(Survival::FlatHazard(curve)),
            provenance: None,
            refit: None,
        })
    }

    /// The probability of surviving to a date.
    pub(crate) fn survival(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] at: Date,
    ) -> PyResult<f64> {
        self.inner
            .view::<f64>()
            .survival_probability(at)
            .map_err(err)
    }

    /// The instantaneous hazard rate `−d/dt ln S` at a date.
    pub(crate) fn hazard_rate(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] at: Date,
    ) -> PyResult<f64> {
        self.inner.view::<f64>().hazard_rate(at).map_err(err)
    }

    /// The default density `h·S` at a date;
    /// `default_density` is the constructor from densities.
    pub(crate) fn density_at(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] at: Date,
    ) -> PyResult<f64> {
        self.inner.view::<f64>().default_density(at).map_err(err)
    }
}

crate::vocab::simple_vocabulary! {
    /// How an inflation curve reads an index level between its nodes: `Linear`
    /// in the level, or `LogLinear` (linear in its logarithm).
    PyLevelInterpolation, LevelInterpolation, "LevelInterpolation", "helixio.curves",
    "a level interpolation";
    Linear,
    LogLinear,
}

/// An inflation index-level curve.
#[pyclass(
    name = "InflationCurve",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PyInflationCurve {
    pub(crate) inner: Arc<Inflation>,
    /// The ladder the curve was calibrated from, when it was; carried into
    /// `with_inflation_curve` so a par-basis reading on the inflation axis can flip
    /// through it, as a `DiscountCurve` carries its own.
    pub(crate) provenance: Option<Arc<helixrs::calibration::CurveProvenance>>,
}

#[pymethods]
impl PyInflationCurve {
    pub(crate) fn __repr__(&self) -> String {
        {
            use helixrs::curves::inflation::InflationCurve;
            format!(
                "InflationCurve({}{})",
                self.inner.view::<f64>().reference_date(),
                if self.provenance.is_some() {
                    ", calibrated"
                } else {
                    ""
                }
            )
        }
    }

    /// Builds a curve from `(date, index_level)` nodes, interpolated
    /// `"linear"` or `"log_linear"` in the level.
    #[new]
    #[pyo3(signature = (
        reference, nodes, level_interpolation = Named::parsed("linear"), day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED"), seasonality = None,
        seasonality_base_month = 1,
    ))]
    pub(crate) fn new(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] nodes: Vec<(Date, f64)>,
        level_interpolation: Named<LevelInterpolation>,
        day_count: crate::calendars::DayCount,
        seasonality: Option<Vec<f64>>,
        seasonality_base_month: u32,
    ) -> PyResult<Self> {
        if !(1..=12).contains(&seasonality_base_month) {
            return Err(value_err(format!(
                "seasonality_base_month is a calendar month, 1 to 12; got {seasonality_base_month}"
            )));
        }
        let interp = level_interpolation.value();
        let mut curve = PiecewiseInflation::new(reference, &nodes, interp, day_count.convention())
            .map_err(err)?;
        if let Some(factors) = seasonality {
            let mut twelve: [f64; 12] = factors.try_into().map_err(|f: Vec<f64>| {
                value_err(format!(
                    "seasonality takes twelve monthly factors, January first; got {} (the first is seasonality_base_month's where one is given)",
                    f.len()
                ))
            })?;
            // The first factor is the base month's, the factors running from
            // the seasonality base date; the core reads January first.
            twelve.rotate_right((seasonality_base_month - 1) as usize);
            curve = curve.with_seasonality(twelve);
        }
        Ok(Self {
            inner: Arc::new(Inflation::Piecewise(curve)),
            provenance: None,
        })
    }

    /// The index level at a date.
    pub(crate) fn index_level(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] at: Date,
    ) -> PyResult<f64> {
        self.inner.view::<f64>().index_level(at).map_err(err)
    }
}

/// A base-correlation skew across an index's capital structure.
#[pyclass(
    name = "BaseCorrelation",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PyBaseCorrelation {
    pub(crate) inner: Arc<BaseCorrelation>,
}

#[pymethods]
impl PyBaseCorrelation {
    pub(crate) fn __repr__(&self) -> String {
        format!("BaseCorrelation({} points)", self.inner.points().len())
    }

    /// Builds a skew from `(detachment, correlation)` points in rising
    /// detachment order.
    #[new]
    pub(crate) fn new(points: Vec<(f64, f64)>) -> PyResult<Self> {
        let curve = BaseCorrelation::new(&points).map_err(value_err)?;
        Ok(Self {
            inner: Arc::new(curve),
        })
    }

    /// One correlation for every detachment.
    #[staticmethod]
    pub(crate) fn flat(rho: f64) -> PyResult<Self> {
        let curve = BaseCorrelation::flat(rho).map_err(value_err)?;
        Ok(Self {
            inner: Arc::new(curve),
        })
    }

    /// The base correlation at a detachment point.
    pub(crate) fn correlation(&self, detachment: f64) -> f64 {
        self.inner.correlation(detachment)
    }
}

/// The market's correlation between two swap indices' rates by option
/// expiry in years — linear between pillars, flat beyond them — or one flat
/// mark with no pillar.
#[pyclass(
    name = "CmsSpreadCorrelationCurve",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCmsSpreadCorrelationCurve {
    pub(crate) inner: CmsSpreadCorrelationCurve,
}

#[pymethods]
impl PyCmsSpreadCorrelationCurve {
    pub(crate) fn __repr__(&self) -> String {
        if self.inner.is_flat() {
            format!(
                "CmsSpreadCorrelationCurve(flat {})",
                self.inner.parameters()[0]
            )
        } else if self.inner.is_surface() {
            format!(
                "CmsSpreadCorrelationCurve(surface {} expiries)",
                self.inner.expiries().len()
            )
        } else {
            format!(
                "CmsSpreadCorrelationCurve({} expiries)",
                self.inner.expiries().len()
            )
        }
    }

    /// Builds a term structure from `(expiry_years, correlation)` pillars in
    /// rising expiry order.
    #[new]
    pub(crate) fn new(pillars: Vec<(f64, f64)>) -> PyResult<Self> {
        Ok(Self {
            inner: CmsSpreadCorrelationCurve::new(&pillars).map_err(value_err)?,
        })
    }

    /// One correlation at every expiry, with no pillar.
    #[staticmethod]
    pub(crate) fn flat(correlation: f64) -> Self {
        Self {
            inner: CmsSpreadCorrelationCurve::flat(correlation),
        }
    }

    /// A 2-D surface from `((expiry, strike), correlation)` nodes.
    #[staticmethod]
    pub(crate) fn with_strikes(nodes: Vec<((f64, f64), f64)>) -> PyResult<Self> {
        Ok(Self {
            inner: CmsSpreadCorrelationCurve::with_strikes(&nodes).map_err(value_err)?,
        })
    }

    /// Whether this is the flat mark, with no pillar.
    pub(crate) fn is_flat(&self) -> bool {
        self.inner.is_flat()
    }

    /// Whether this is a 2-D surface.
    pub(crate) fn is_surface(&self) -> bool {
        self.inner.is_surface()
    }

    /// The pillar expiries in years; empty for a flat mark.
    pub(crate) fn expiries(&self) -> Vec<f64> {
        self.inner.expiries().to_vec()
    }

    /// The correlations, one per pillar (or the one flat mark).
    pub(crate) fn parameters(&self) -> Vec<f64> {
        self.inner.parameters()
    }

    /// The correlation at an option expiry in years and strike (if a surface).
    #[pyo3(signature = (expiry_years, strike = None))]
    pub(crate) fn correlation(&self, expiry_years: f64, strike: Option<f64>) -> PyResult<f64> {
        self.inner
            .correlation(expiry_years, strike)
            .map_err(value_err)
    }
}

/// A CMS spread correlation as a caller hands it to the market: a number
/// (the flat mark) or a term structure.
#[derive(FromPyObject)]
pub(crate) enum PyCmsSpreadCorrelationInput {
    Curve(PyCmsSpreadCorrelationCurve),
    Flat(f64),
}

impl From<PyCmsSpreadCorrelationInput> for CmsSpreadCorrelationCurve {
    fn from(input: PyCmsSpreadCorrelationInput) -> Self {
        match input {
            PyCmsSpreadCorrelationInput::Curve(curve) => curve.inner,
            PyCmsSpreadCorrelationInput::Flat(rho) => CmsSpreadCorrelationCurve::flat(rho),
        }
    }
}

/// The Black volatility of a credit name's forward CDS spread by option
/// expiry, in years: linear in total variance between quoted expiries, flat
/// beyond them.
#[pyclass(
    name = "CreditVolSurface",
    frozen,
    module = "helixio.vols",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCreditVolSurface {
    pub(crate) inner: CreditVolSurface,
}

#[pymethods]
impl PyCreditVolSurface {
    pub(crate) fn __repr__(&self) -> String {
        let points = self.inner.points();
        match points.as_slice() {
            [(_, vol)] => format!("CreditVolSurface(flat {vol})"),
            _ => format!("CreditVolSurface({} expiries)", points.len()),
        }
    }

    /// Builds a surface from `(expiry_years, vol)` points in rising expiry
    /// order.
    #[new]
    pub(crate) fn new(points: Vec<(f64, f64)>) -> PyResult<Self> {
        Ok(Self {
            inner: CreditVolSurface::new(&points).map_err(value_err)?,
        })
    }

    /// One vol at every expiry.
    #[staticmethod]
    pub(crate) fn flat(vol: f64) -> PyResult<Self> {
        Ok(Self {
            inner: CreditVolSurface::flat(vol).map_err(value_err)?,
        })
    }

    /// The quoted `(expiry_years, vol)` points, in order.
    pub(crate) fn points(&self) -> Vec<(f64, f64)> {
        self.inner.points()
    }

    /// The vol at `expiry_years`.
    pub(crate) fn vol(&self, expiry_years: f64) -> f64 {
        self.inner.vol(expiry_years)
    }
}

/// One expiry's smile: `(quote, vol)` nodes, the quote spelled as the market
/// spells it — `"25P"`, `"ATM"`, `"25C"` — held from the lowest strike's
/// quote to the highest's. A value of its own, so a caller can build one from
/// the market's three quotes or from nodes, read its nodes back, and hand it
/// to a surface.
#[pyclass(name = "FxVolSmile", frozen, module = "helixio.vols", from_py_object)]
#[derive(Clone)]
pub struct PyFxVolSmile {
    pub(crate) inner: FxVolSmile,
}

#[pymethods]
impl PyFxVolSmile {
    /// A smile from `(quote, vol)` nodes; a quote that is not `ATM`, a put
    /// such as `25P` or a call such as `25C`, a non-positive vol or the same
    /// quote twice is refused.
    #[new]
    fn new(nodes: Vec<(String, f64)>) -> PyResult<Self> {
        let nodes = nodes
            .iter()
            .map(|(quote, vol)| {
                quote
                    .parse::<DeltaQuote>()
                    .map(|q| (q, *vol))
                    .map_err(value_err)
            })
            .collect::<PyResult<Vec<_>>>()?;
        Ok(Self {
            inner: FxVolSmile::new(&nodes).map_err(value_err)?,
        })
    }

    /// The market's three-quote smile: the ATM vol and the 25-delta wings
    /// from a risk reversal and a butterfly.
    #[staticmethod]
    fn from_quotes(atm: f64, risk_reversal: f64, butterfly: f64) -> PyResult<Self> {
        Ok(Self {
            inner: FxVolSmile::from_quotes(atm, risk_reversal, butterfly).map_err(value_err)?,
        })
    }

    /// The node quotes, in smile order: puts, ATM, calls.
    fn quotes(&self) -> Vec<String> {
        self.inner
            .quotes()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// The node vols, in smile order.
    fn vols(&self) -> Vec<f64> {
        self.inner.vols().to_vec()
    }

    fn __repr__(&self) -> String {
        format!("FxVolSmile({} nodes)", self.inner.quotes().len())
    }
}

/// One smile of a surface as Python spells it: the market's quote quadruple,
/// or a built smile at its expiry.
#[derive(FromPyObject)]
pub(crate) enum PySmileInput {
    Quotes((Date, f64, f64, f64)),
    Smile((Date, PyFxVolSmile)),
}

/// An FX volatility surface: one smile per expiry.
#[pyclass(name = "FxVolSurface", frozen, module = "helixio.vols", from_py_object)]
#[derive(Clone)]
pub struct PyFxVolSurface {
    pub(crate) inner: FxVolSurface,
}

#[pymethods]
impl PyFxVolSurface {
    fn __repr__(&self) -> String {
        format!(
            "FxVolSurface({} expiries, {})",
            self.expiries().len(),
            self.day_count()
        )
    }

    /// Builds a surface from one smile per expiry — `(expiry, atm,
    /// risk_reversal, butterfly)` quotes, or `(expiry, FxVolSmile)` — under
    /// `"spot"`, `"forward"`, `"spot_premium"` or `"forward_premium"` deltas.
    ///
    /// `day_count` is the measure the quoted vols are *per unit of*, used to
    /// turn an expiry date into the total variance `σ²τ`. ACT/365 fixed unless
    /// the market quotes otherwise.
    #[new]
    #[pyo3(signature = (base, quote, reference, smiles, delta_convention = Named::parsed("spot"), day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    pub(crate) fn new(
        base: &str,
        quote: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        smiles: Vec<PySmileInput>,
        delta_convention: Named<DeltaConvention>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let convention = delta_convention.value();
        let smiles = smiles
            .into_iter()
            .map(|entry| match entry {
                PySmileInput::Quotes((expiry, atm, rr, bf)) => FxVolSmile::from_quotes(atm, rr, bf)
                    .map(|smile| (expiry, smile))
                    .map_err(value_err),
                PySmileInput::Smile((expiry, smile)) => Ok((expiry, smile.inner)),
            })
            .collect::<PyResult<Vec<_>>>()?;
        let pair = CurrencyPair::new(currency(base)?, currency(quote)?);
        let surface = FxVolSurface::new(pair, convention, reference, smiles)
            .map_err(value_err)?
            .with_day_count(day_count.convention());
        Ok(Self { inner: surface })
    }

    /// The day count the surface's total variance is measured in.
    pub(crate) fn day_count(&self) -> crate::calendars::PyDayCountFraction {
        self.inner.day_count().into()
    }

    /// The expiries the surface has smiles at.
    pub(crate) fn expiries(&self) -> Vec<Date> {
        self.inner.expiries().to_vec()
    }

    /// The smile stored at exactly `expiry`, or `None` — what was stored,
    /// not an interpolation.
    pub(crate) fn smile(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    ) -> Option<PyFxVolSmile> {
        self.inner
            .smile(expiry)
            .map(|s| PyFxVolSmile { inner: s.clone() })
    }

    /// The quotes every smile carries, in smile order: puts, ATM, calls.
    pub(crate) fn quotes(&self) -> Vec<String> {
        self.inner
            .quotes()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// The vol the surface holds for `quote` at `expiry`: the node itself at
    /// a stored expiry, or its blend in total variance between the stored
    /// expiries either side, flat beyond the ends. A node read, before any
    /// strike is resolved.
    pub(crate) fn vol_at_quote(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
        quote: &str,
    ) -> PyResult<f64> {
        let quote = quote.parse::<DeltaQuote>().map_err(value_err)?;
        self.inner
            .view::<f64>()
            .vol_at_quote(expiry, quote)
            .map_err(helixrs::MarketDataError::from)
            .map_err(err)
    }

    /// The vol at `strike` for an option expiring at `expiry`, given the
    /// pair's `forward` to delivery and the base currency's discount factor
    /// `df_base`: each node placed at the strike its quote resolves to, then
    /// linear in log-moneyness between the adjacent node strikes and flat
    /// beyond the wings; across expiries linear in total variance.
    pub(crate) fn vol_at_strike(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
        strike: f64,
        forward: f64,
        df_base: f64,
    ) -> PyResult<f64> {
        self.inner
            .view::<f64>()
            .vol_at_strike(expiry, strike, forward, df_base)
            .map_err(helixrs::MarketDataError::from)
            .map_err(err)
    }

    /// The strike at which an option expiring at `expiry` has `delta` under
    /// the smile's own vol at that strike — the strike-vol fixed point a
    /// delta-labelled trade resolves to — given the pair's `forward` and the
    /// base currency's discount factor `df_base`, in the surface's delta
    /// convention. A positive delta is a call's, a negative one a put's.
    pub(crate) fn strike_at_delta(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
        delta: f64,
        forward: f64,
        df_base: f64,
    ) -> PyResult<f64> {
        self.inner
            .view::<f64>()
            .strike_at_delta(expiry, delta, forward, df_base)
            .map_err(helixrs::MarketDataError::from)
            .map_err(err)
    }
}

/// A surface moved onto the strike axis the caller named. Reading a smile at
/// spreads to the at-the-money forward is the swaption market's convention,
/// so it is named at construction rather than derived from the numbers, which
/// cannot tell a 1% strike from a 100bp spread.
fn on_strike_axis(
    surface: RateVolSurface,
    strike_axis: Named<helixrs::StrikeAxis>,
) -> RateVolSurface {
    match strike_axis.value() {
        helixrs::StrikeAxis::Absolute => surface,
        helixrs::StrikeAxis::SpreadToAtm => surface.over_the_forward(),
    }
}

/// A rate volatility surface on an expiry × tenor grid — the swaption vols a
/// swaption reads, and the yield vols a bond option reads — optionally
/// carrying a smile in absolute rate strikes, which a cap reads.
#[pyclass(
    name = "RateVolSurface",
    frozen,
    module = "helixio.vols",
    from_py_object
)]
#[derive(Clone)]
pub struct PyRateVolSurface {
    pub(crate) inner: RateVolSurface,
}

#[pymethods]
impl PyRateVolSurface {
    fn __repr__(&self) -> String {
        format!(
            "RateVolSurface({} expiries × {} tenors, {}, {})",
            self.expiries().len(),
            self.tenors().len(),
            self.vol_convention(),
            self.strike_axis()
        )
    }

    /// Return a grid interpolating volatility across expiries if enabled, total variance otherwise.
    fn with_linear_volatility(&self, enabled: bool) -> Self {
        Self {
            inner: self.inner.clone().with_linear_volatility(enabled),
        }
    }

    /// Whether interpolation across expiries is linear in volatility.
    fn linear_volatility(&self) -> bool {
        self.inner.linear_volatility()
    }

    /// A surface from ascending `expiries` and `tenors`, both in years, and
    /// one row of vols per expiry in tenor order.
    #[new]
    #[pyo3(signature = (expiries, tenors, vols, vol_convention = Named::parsed("normal"), day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    pub(crate) fn new(
        expiries: Vec<f64>,
        tenors: Vec<f64>,
        vols: Vec<Vec<f64>>,
        vol_convention: Named<VolConvention>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let surface = RateVolSurface::new(expiries, tenors, &vols, vol_convention.value())
            .map_err(value_err)?
            .with_day_count(day_count.convention());
        Ok(Self { inner: surface })
    }

    /// The day count the expiry axis is measured on — the years from
    /// valuation to each fixing or expiry, for the read and for the
    /// variance. `ACT/365.FIXED` unless the surface was built with another.
    pub(crate) fn day_count(&self) -> crate::calendars::PyDayCountFraction {
        self.inner.day_count().into()
    }

    /// The expiries the grid is quoted on, in years.
    pub(crate) fn expiries(&self) -> Vec<f64> {
        self.inner.expiries().to_vec()
    }

    /// A surface carrying a smile: the cap market's quote grid of ascending
    /// `expiries` in years at one `tenor_years` across ascending `strikes`,
    /// with one row of vols per expiry and one entry per strike. The strikes
    /// are absolute rates unless `strike_axis` names `spread_to_atm`.
    #[staticmethod]
    #[pyo3(signature = (
        expiries, tenor_years, strikes, vols,
        vol_convention = Named::parsed("normal"), strike_axis = Named::parsed("absolute"),
    ))]
    pub(crate) fn smile(
        expiries: Vec<f64>,
        tenor_years: f64,
        strikes: Vec<f64>,
        vols: Vec<Vec<f64>>,
        vol_convention: Named<VolConvention>,
        strike_axis: Named<helixrs::StrikeAxis>,
    ) -> PyResult<Self> {
        let surface = RateVolSurface::smile(
            expiries,
            tenor_years,
            strikes,
            &vols,
            vol_convention.value(),
        )
        .map_err(value_err)?;
        Ok(Self {
            inner: on_strike_axis(surface, strike_axis),
        })
    }

    /// A surface over all three axes: ascending `expiries` and `tenors`, both
    /// in years, ascending `strikes`, and one vol per triple —
    /// `vols[expiry][tenor][strike]`. What a currency needs when two index
    /// tenors both carry a skew. The swaption market quotes its cube against
    /// the at-the-money forward, so name `strike_axis` as `spread_to_atm`
    /// there; a cap cube stays on the default absolute axis.
    #[staticmethod]
    #[pyo3(signature = (
        expiries, tenors, strikes, vols,
        vol_convention = Named::parsed("normal"), strike_axis = Named::parsed("absolute"),
    ))]
    pub(crate) fn cube(
        expiries: Vec<f64>,
        tenors: Vec<f64>,
        strikes: Vec<f64>,
        vols: Vec<Vec<Vec<f64>>>,
        vol_convention: Named<VolConvention>,
        strike_axis: Named<helixrs::StrikeAxis>,
    ) -> PyResult<Self> {
        let surface =
            RateVolSurface::cube(expiries, tenors, strikes, &vols, vol_convention.value())
                .map_err(value_err)?;
        Ok(Self {
            inner: on_strike_axis(surface, strike_axis),
        })
    }

    /// The tenors the grid is quoted on, in years.
    pub(crate) fn tenors(&self) -> Vec<f64> {
        self.inner.tenors().to_vec()
    }

    /// What the strike pillars measure: `absolute` or `spread_to_atm`.
    pub(crate) fn strike_axis(&self) -> PyStrikeAxis {
        self.inner.strike_axis().into()
    }

    /// The strikes the smile is quoted on, where the surface carries one.
    pub(crate) fn strikes(&self) -> Option<Vec<f64>> {
        self.inner.strikes().map(<[f64]>::to_vec)
    }

    /// The vol at `(expiry_years, tenor_years)`, both year fractions —
    /// linear in vol across the tenor axis, by default linear in total variance across
    /// the expiry axis, flat beyond every edge — and at `strike` where the
    /// surface carries a smile, linear in vol between strikes and flat
    /// beyond. A surface quoted at the money answers every strike alike; a
    /// smiled one must be given a strike.
    #[pyo3(signature = (expiry_years, tenor_years, strike = None))]
    pub(crate) fn vol(
        &self,
        expiry_years: f64,
        tenor_years: f64,
        strike: Option<f64>,
    ) -> PyResult<f64> {
        let view = self.inner.view::<f64>();
        match strike {
            // One coordinate, read on whichever axis the surface carries: a
            // swaption cube's number is a spread to the forward, a cap's an
            // absolute strike.
            Some(k) => match self.inner.strike_axis() {
                helixrs::StrikeAxis::SpreadToAtm => view
                    .vol_at_spread(expiry_years, tenor_years, k)
                    .map_err(value_err),
                helixrs::StrikeAxis::Absolute => view
                    .vol_at_strike(expiry_years, tenor_years, k)
                    .map_err(value_err),
            },
            None if self.inner.is_smiled() => {
                Err(value_err("a surface carrying a smile is read at a strike"))
            }
            None => Ok(view.vol(expiry_years, tenor_years)),
        }
    }

    /// Whether the vols are normal or lognormal.
    ///
    /// Spelled the same as the constructor's keyword, so a value read out of
    /// one surface passes straight back into another without being renamed in
    /// the caller's hands.
    pub(crate) fn vol_convention(&self) -> PyVolConvention {
        self.inner.convention().into()
    }
}

/// A year-on-year inflation optionlet volatility surface over expiry ×
/// absolute YoY strike — what a YoY cap, floor or collared YoY coupon reads,
/// pinned per price index. Normal (Bachelier) or lognormal (Black), a
/// lognormal one optionally `displacement`-shifted (a displacement of one
/// prices on `1 + rate`). Each optionlet reads it at the time from the first of
/// the month of (valuation − lag) to its period end − lag, ACT/365F.
#[pyclass(
    name = "YoyVolSurface",
    frozen,
    module = "helixio.vols",
    from_py_object
)]
#[derive(Clone)]
pub struct PyYoyVolSurface {
    pub(crate) inner: helixrs::YoyVolSurface,
}

#[pymethods]
impl PyYoyVolSurface {
    /// A surface over ascending `expiries` (years) × ascending absolute YoY
    /// `strikes`, one row of vols per expiry and one entry per strike.
    #[new]
    #[pyo3(signature = (expiries, strikes, vols, vol_convention = Named::parsed("normal"), displacement = 0.0))]
    pub(crate) fn new(
        expiries: Vec<f64>,
        strikes: Vec<f64>,
        vols: Vec<Vec<f64>>,
        vol_convention: Named<VolConvention>,
        displacement: f64,
    ) -> PyResult<Self> {
        let surface = helixrs::YoyVolSurface::new(expiries, strikes, &vols, vol_convention.value())
            .and_then(|s| s.with_displacement(displacement))
            .map_err(value_err)?;
        Ok(Self { inner: surface })
    }

    /// One vol at every expiry and strike.
    #[staticmethod]
    #[pyo3(signature = (vol, vol_convention = Named::parsed("normal"), displacement = 0.0))]
    pub(crate) fn flat(
        vol: f64,
        vol_convention: Named<VolConvention>,
        displacement: f64,
    ) -> PyResult<Self> {
        let surface = helixrs::YoyVolSurface::flat(vol, vol_convention.value())
            .and_then(|s| s.with_displacement(displacement))
            .map_err(value_err)?;
        Ok(Self { inner: surface })
    }

    /// The expiries the grid is quoted on, in years.
    pub(crate) fn expiries(&self) -> Vec<f64> {
        self.inner.expiries().to_vec()
    }

    /// The strikes the smile is quoted on; `None` on a flat surface.
    pub(crate) fn strikes(&self) -> Option<Vec<f64>> {
        self.inner.strikes().map(<[f64]>::to_vec)
    }

    /// Whether the vols are normal or lognormal.
    pub(crate) fn vol_convention(&self) -> PyVolConvention {
        self.inner.convention().into()
    }

    /// The lognormal displacement; zero on a normal or plain Black surface.
    pub(crate) fn displacement(&self) -> f64 {
        self.inner.displacement()
    }

    /// The vol at `expiry_years` and the absolute YoY `strike`: linear in
    /// vol between strikes, linear in total variance between expiries, flat
    /// beyond every edge.
    pub(crate) fn vol(&self, expiry_years: f64, strike: f64) -> f64 {
        self.inner.view::<f64>().vol(expiry_years, strike)
    }

    fn __repr__(&self) -> String {
        format!(
            "YoyVolSurface({} expiries × {} strikes, {}, displacement {})",
            self.inner.expiries().len(),
            self.inner.strikes().map_or(1, <[f64]>::len),
            self.vol_convention(),
            self.inner.displacement()
        )
    }
}

/// A zero-coupon CPI option volatility surface over expiry × annualised
/// zero-coupon strike — what a zero-coupon inflation cap, floor or collared
/// CPI notional reads, pinned per price index. Lognormal is Black-76 on the
/// forward index ratio `I(T)/I(T0)` at strike `(1+k)^τ`; normal is Bachelier
/// on the same ratio, the vol in ratio units. Read at the time from the first
/// of the month of (valuation − lag) to maturity − lag, ACT/365F.
#[pyclass(
    name = "CpiVolSurface",
    frozen,
    module = "helixio.vols",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCpiVolSurface {
    pub(crate) inner: helixrs::CpiVolSurface,
}

#[pymethods]
impl PyCpiVolSurface {
    /// A surface over ascending `expiries` (years) × ascending annualised
    /// zero-coupon `strikes`, one row of vols per expiry and one entry per
    /// strike.
    #[new]
    #[pyo3(signature = (expiries, strikes, vols, vol_convention = Named::parsed("lognormal")))]
    pub(crate) fn new(
        expiries: Vec<f64>,
        strikes: Vec<f64>,
        vols: Vec<Vec<f64>>,
        vol_convention: Named<VolConvention>,
    ) -> PyResult<Self> {
        let surface = helixrs::CpiVolSurface::new(expiries, strikes, &vols, vol_convention.value())
            .map_err(value_err)?;
        Ok(Self { inner: surface })
    }

    /// One vol at every expiry and strike.
    #[staticmethod]
    #[pyo3(signature = (vol, vol_convention = Named::parsed("lognormal")))]
    pub(crate) fn flat(vol: f64, vol_convention: Named<VolConvention>) -> PyResult<Self> {
        let surface =
            helixrs::CpiVolSurface::flat(vol, vol_convention.value()).map_err(value_err)?;
        Ok(Self { inner: surface })
    }

    /// The expiries the grid is quoted on, in years.
    pub(crate) fn expiries(&self) -> Vec<f64> {
        self.inner.expiries().to_vec()
    }

    /// The annualised strikes the smile is quoted on; `None` on a flat
    /// surface.
    pub(crate) fn strikes(&self) -> Option<Vec<f64>> {
        self.inner.strikes().map(<[f64]>::to_vec)
    }

    /// Whether the vols are normal or lognormal.
    pub(crate) fn vol_convention(&self) -> PyVolConvention {
        self.inner.convention().into()
    }

    /// The vol at `expiry_years` and the annualised `strike`: linear in vol
    /// between strikes, linear in total variance between expiries, flat
    /// beyond every edge.
    pub(crate) fn vol(&self, expiry_years: f64, strike: f64) -> f64 {
        self.inner.view::<f64>().vol(expiry_years, strike)
    }

    fn __repr__(&self) -> String {
        format!(
            "CpiVolSurface({} expiries × {} strikes, {})",
            self.inner.expiries().len(),
            self.inner.strikes().map_or(1, <[f64]>::len),
            self.vol_convention(),
        )
    }
}

/// A listed bond future's option vol surface over listed expiry dates ×
/// strikes per 100 face — what every option exercising into that contract
/// reads, pinned per contract with `MarketContext.with_future_option_vols`.
/// Lognormal is a Black-76 price vol; normal a Bachelier price vol in points
/// per year. Sticky-strike: linear in vol between strikes, linear in total
/// variance between expiries, flat beyond every edge; time is `day_count`
/// (ACT/365F unless stated) from `reference`.
#[pyclass(
    name = "FutureOptionVolSurface",
    frozen,
    module = "helixio.vols",
    from_py_object
)]
#[derive(Clone)]
pub struct PyFutureOptionVolSurface {
    pub(crate) inner: helixrs::marketdata::future_option_vol::FutureOptionVolSurface,
}

#[pymethods]
impl PyFutureOptionVolSurface {
    /// A surface marked on `reference` over ascending listed `expiries` ×
    /// ascending `strikes` (per 100), one row of vols per expiry.
    #[new]
    #[pyo3(signature = (reference, expiries, strikes, vols, vol_convention = Named::parsed("lognormal"), day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    pub(crate) fn new(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: jiff::civil::Date,
        #[pyo3(from_py_with = crate::dates_arg::dates)] expiries: Vec<jiff::civil::Date>,
        strikes: Vec<f64>,
        vols: Vec<Vec<f64>>,
        vol_convention: Named<VolConvention>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let surface = helixrs::marketdata::future_option_vol::FutureOptionVolSurface::new(
            reference,
            expiries,
            strikes,
            &vols,
            vol_convention.value(),
        )
        .map_err(value_err)?
        .with_day_count(day_count.convention());
        Ok(Self { inner: surface })
    }

    /// One vol at every expiry and strike, marked on `reference`.
    #[staticmethod]
    #[pyo3(signature = (reference, vol, vol_convention = Named::parsed("lognormal"), day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    pub(crate) fn flat(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: jiff::civil::Date,
        vol: f64,
        vol_convention: Named<VolConvention>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let surface = helixrs::marketdata::future_option_vol::FutureOptionVolSurface::flat(
            reference,
            vol,
            vol_convention.value(),
        )
        .map_err(value_err)?
        .with_day_count(day_count.convention());
        Ok(Self { inner: surface })
    }

    /// The date the surface was marked on.
    pub(crate) fn reference(&self) -> jiff::civil::Date {
        self.inner.reference()
    }

    /// The listed expiries; empty on a flat surface.
    pub(crate) fn expiries(&self) -> Vec<jiff::civil::Date> {
        self.inner.expiries().to_vec()
    }

    /// The strikes, per 100; empty on a flat surface.
    pub(crate) fn strikes(&self) -> Vec<f64> {
        self.inner.strikes().to_vec()
    }

    /// The day count the vols are quoted per year of.
    pub(crate) fn day_count(&self) -> crate::calendars::PyDayCountFraction {
        self.inner.day_count().into()
    }

    /// Whether the vols are normal or lognormal.
    pub(crate) fn vol_convention(&self) -> PyVolConvention {
        self.inner.convention().into()
    }

    /// The vol at `expiry` and `strike`.
    pub(crate) fn vol(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] expiry: jiff::civil::Date,
        strike: f64,
    ) -> f64 {
        self.inner.view::<f64>().vol(expiry, strike)
    }

    fn __repr__(&self) -> String {
        format!(
            "FutureOptionVolSurface({} expiries × {} strikes, {})",
            self.inner.expiries().len().max(1),
            self.inner.strikes().len().max(1),
            self.vol_convention(),
        )
    }
}

/// A fixed-rate bullet bond — the underlying a callable, a forward and a
/// total-return swap are written on. Not an instrument: the core values a
/// plain bond only through the products written on it.
#[pyclass(
    name = "FixedRateBond",
    frozen,
    module = "helixio.products",
    from_py_object
)]
#[derive(Clone)]
pub struct PyFixedRateBond {
    pub(crate) inner: FixedRateBond,
}

impl PyFixedRateBond {
    /// A bullet paying `coupon` at `frequency` (a period such as `"6M"`) on
    /// `day_count`, redeeming `face` at maturity.
    pub(crate) fn new(
        currency: &str,
        issue: Date,
        maturity: Date,
        coupon: f64,
        frequency: Named<Frequency>,
        day_count: crate::calendars::DayCount,
        face: f64,
    ) -> PyResult<Self> {
        let bond = FixedRateBond::bullet(
            crate::currency(currency)?,
            issue,
            maturity,
            coupon,
            frequency.value(),
            day_count.convention(),
            face,
        )
        .map_err(err)?;
        Ok(Self { inner: bond })
    }
}

#[pymethods]
impl PyFixedRateBond {
    /// This bond with its first coupon on `first_coupon`: a long first period
    /// where it falls more than a period after issue, accruing by the ICMA
    /// split under ACT/ACT ICMA.
    fn with_first_coupon(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] first_coupon: Date,
    ) -> PyResult<Self> {
        self.inner
            .clone()
            .with_first_coupon(first_coupon)
            .map(|inner| Self { inner })
            .map_err(crate::err)
    }

    /// This bond with its last regular coupon on `penultimate`: the grid
    /// anchored there and a short or long final period to maturity, accruing
    /// by the ICMA split (notional periods forward from `penultimate`) under
    /// ACT/ACT ICMA.
    fn with_penultimate_coupon(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] penultimate: Date,
    ) -> PyResult<Self> {
        self.inner
            .clone()
            .with_penultimate_coupon(penultimate)
            .map(|inner| Self { inner })
            .map_err(crate::err)
    }

    /// This bond with its coupon grid rolled on the calendar end of the
    /// month, which takes effect only when the maturity is a month end.
    #[pyo3(signature = (end_of_month = true))]
    fn with_end_of_month(&self, end_of_month: bool) -> Self {
        Self {
            inner: self.inner.clone().with_end_of_month(end_of_month),
        }
    }

    /// The call that built this bond, with typed spellings, so the repr reads
    /// back: `fixed_rate_bond("USD", datetime.date(2025, 5, 15), …,
    /// frequency=Frequency.SemiAnnual, day_count=DayCountFraction.ActActIcma)`.
    fn __repr__(&self) -> String {
        let date = |d: &Date| format!("datetime.date({}, {}, {})", d.year(), d.month(), d.day());
        let issue = self
            .inner
            .schedule
            .first()
            .map_or_else(|| "?".to_owned(), date);
        let maturity = self
            .inner
            .schedule
            .last()
            .map_or_else(|| "?".to_owned(), date);
        let mut out = format!(
            "fixed_rate_bond({:?}, {issue}, {maturity}, coupon={:?}, frequency={}, day_count={}",
            self.currency(),
            self.inner.coupon,
            crate::calendars::frequency_spelling(self.inner.frequency),
            crate::calendars::day_count_spelling(self.inner.day_count),
        );
        if self.inner.face != 100.0 {
            use std::fmt::Write;
            let _ = write!(out, ", face={:?}", self.inner.face);
        }
        out.push(')');
        if let Some(rule) = self.inner.ex_div {
            use std::fmt::Write;
            let _ = write!(
                out,
                ".with_ex_div({}, DayType.{})",
                rule.days,
                match rule.day_type {
                    helixrs::DayType::Business => "Business",
                    helixrs::DayType::Calendar => "Calendar",
                }
            );
        }
        out
    }

    /// This bond trading ex-dividend `days` before each coupon, counted in
    /// `day_type` days (`Business` on the currency's settlement calendar, or
    /// `Calendar`): a buyer settling strictly after a coupon's ex-dividend
    /// date forgoes it, and accrued turns negative. Settlement **on** the
    /// ex-dividend date is still cum-dividend.
    #[pyo3(signature = (days, day_type = Named::parsed("Business")))]
    fn with_ex_div(
        &self,
        days: u16,
        day_type: Named<helixrs::statics::conventions::DayType>,
    ) -> Self {
        Self {
            inner: self
                .inner
                .clone()
                .with_ex_div(helixrs::statics::securities::ExDivRule {
                    days,
                    day_type: day_type.value(),
                }),
        }
    }

    /// The ex-dividend date of the coupon paying on `coupon_date`, or `None`
    /// for a bond with no ex-dividend rule.
    fn ex_div_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] coupon_date: Date,
    ) -> Option<Date> {
        self.inner.ex_div_date(coupon_date)
    }

    /// The coupon date a buyer settling on `settlement` forgoes, or `None`
    /// when the bond trades cum-dividend then.
    fn forgone_coupon_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    ) -> Option<Date> {
        self.inner.forgone_coupon_date(settlement)
    }

    /// Whether the bond trades ex-dividend at `settlement`.
    fn is_ex_div(&self, #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date) -> bool {
        self.inner.is_ex_div(settlement)
    }

    /// The bond's currency code.
    pub(crate) fn currency(&self) -> String {
        self.inner.currency.code().into()
    }

    /// The redemption date.
    pub(crate) fn maturity(&self) -> Option<Date> {
        self.inner.schedule.last().copied()
    }

    /// The annual coupon rate.
    pub(crate) fn coupon(&self) -> f64 {
        self.inner.coupon
    }

    /// The face amount.
    pub(crate) fn face(&self) -> f64 {
        self.inner.face
    }

    /// This bond as an instrument — the callable with an empty exercise
    /// schedule — so a bullet books, values and tables without naming the
    /// callable. `callable_bond(bond, [])` is the same instrument.
    pub(crate) fn instrument(&self) -> crate::PyInstrument {
        crate::products::wrap(self.inner.instrument())
    }

    /// This bond as an instrument valued risky on `issuer`'s credit —
    /// survival-weighted flows plus recovery of face; `callable_bond(bond, [], issuer=)` is the same.
    fn issued_by(&self, issuer: &str) -> PyResult<crate::PyInstrument> {
        Ok(crate::products::wrap(
            self.inner.issued_by(crate::credit_id(issuer)?),
        ))
    }

    /// The bond's value against `market`, through `instrument`:
    /// a bullet reaches a curve without composing a product around it.
    fn npv(&self, py: Python<'_>, market: &crate::PyMarket) -> PyResult<f64> {
        self.instrument().npv(py, market, None)
    }

    /// The bond's cashflow table against `market`, through its instrument.
    fn cashflow_records(
        &self,
        py: Python<'_>,
        market: &crate::PyMarket,
    ) -> PyResult<crate::records::PyRecords> {
        self.instrument().cashflow_records(py, market)
    }
    /// This bond paying on `calendar` under `business_day_convention` — the payment
    /// calendar and payment convention, both separate from the accrual
    /// schedule.
    ///
    /// The accrual does not move: every period still accrues over its
    /// unadjusted boundaries, which is what keeps the clean price continuous
    /// across a coupon date. Only the date each flow is paid and discounted
    /// on rolls, which is the street's bond.
    #[pyo3(signature = (calendar, business_day_convention = Named::parsed("following")))]
    pub(crate) fn with_payment_calendar(
        &self,
        calendar: &crate::calendars::PyCalendar,
        business_day_convention: Named<helixrs::BusinessDayConvention>,
    ) -> Self {
        Self {
            inner: self.inner.clone().with_payment_calendar(
                std::sync::Arc::clone(calendar.handle()),
                business_day_convention.value(),
            ),
        }
    }

    /// This bond settling `days` business days on `calendar` after it trades,
    /// `bonds.z_spread` reads it.
    pub(crate) fn with_settlement_lag(
        &self,
        days: i32,
        calendar: &crate::calendars::PyCalendar,
    ) -> Self {
        Self {
            inner: self
                .inner
                .clone()
                .with_settlement_lag(days, std::sync::Arc::clone(calendar.handle())),
        }
    }

    /// The date a trade on `trade_date` settles on: the settlement lag walked
    /// from it, never before issue.
    pub(crate) fn settlement_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    ) -> Date {
        self.inner.settlement_date(trade_date)
    }

    /// This bond accruing over boundaries rolled on `calendar` under
    /// `business_day_convention` — issue, every coupon date and maturity. Opt-in: the
    /// default accrues unadjusted. Kept on the bond, so a schedule built
    /// afterwards rolls too; set it before `with_amortisation`.
    #[pyo3(signature = (calendar, business_day_convention = Named::parsed("following")))]
    pub(crate) fn with_accrual_adjustment(
        &self,
        calendar: &crate::calendars::PyCalendar,
        business_day_convention: Named<helixrs::BusinessDayConvention>,
    ) -> Self {
        Self {
            inner: self.inner.clone().with_accrual_adjustment(
                std::sync::Arc::clone(calendar.handle()),
                business_day_convention.value(),
            ),
        }
    }

    /// The date an accrual ending on `accrual_end` is paid.
    pub(crate) fn payment_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] accrual_end: Date,
    ) -> Date {
        self.inner.payment_date(accrual_end)
    }

    /// This bond with a notional profile: one fraction of the original face
    /// per coupon period, starting at 1, positive and never rising. Every
    /// price and flow stays per 100 of the original face; `per_current_face`
    /// restates one as the market's per-current-face quote.
    pub(crate) fn with_amortisation(&self, outstanding: Vec<f64>) -> PyResult<Self> {
        let bond = self
            .inner
            .clone()
            .with_amortisation(outstanding)
            .map_err(err)?;
        Ok(Self { inner: bond })
    }
    /// Whether any principal is repaid before maturity.
    pub(crate) fn is_amortising(&self) -> bool {
        self.inner.is_amortising()
    }
    /// The fraction of the original face alive on `date`.
    pub(crate) fn outstanding_fraction(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> f64 {
        self.inner.outstanding_fraction(date)
    }
    /// The face alive on `date`.
    pub(crate) fn current_face(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> f64 {
        self.inner.current_face(date)
    }
    /// An amount per 100 of the original face restated per 100 of the face
    /// alive on `date` — the market's quote for an amortiser, the identity for
    /// a bullet. Refused at or after maturity, when nothing is alive.
    pub(crate) fn per_current_face(
        &self,
        amount: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> PyResult<f64> {
        self.inner.per_current_face(amount, date).ok_or_else(|| {
            value_err(format!(
                "no face is outstanding on {date}; there is nothing to quote against"
            ))
        })
    }
    /// The inverse: an amount per 100 of the face alive on `date` restated
    /// per 100 of the original face, which the pricing methods take.
    pub(crate) fn per_original_face(
        &self,
        amount: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> f64 {
        self.inner.per_original_face(amount, date)
    }

    /// The flows still to pay after `settlement`, per 100 face, as a table:
    /// each flow's `accrual_end` (the period that earned it), `payment_date`,
    /// `time` from settlement — on the bond's own axis, in its periods under
    /// ACT/ACT ICMA, or on `day_count` where one is named — and `amount`
    /// (coupons and the redemption, a forgone coupon removed).
    #[pyo3(signature = (settlement, day_count = None))]
    fn flows(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        day_count: Option<crate::calendars::DayCount>,
    ) -> crate::records::PyRecords {
        crate::records::PyRecords::new(self.inner.flows(
            settlement,
            day_count.map(crate::calendars::DayCount::convention),
        ))
    }

    /// The coupon accrued per 100 of face at `settlement`.
    pub(crate) fn accrued(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    ) -> f64 {
        self.inner.accrued(settlement)
    }

    /// The price per 100 face at `yield_`, on a named price basis and under a
    /// named yield convention.
    ///
    /// `basis` is `"clean"` or `"dirty"`. It defaults to **clean**, which is
    /// what a market means by a bond's price; the all-in figure is
    /// `basis="dirty"` and differs by the accrued interest.
    ///
    /// `yield_convention` names either a compounding basis — reaching the
    /// ordinary pricing body — or one of the two conventions that are not that
    /// body, `"ise"` and `"jgb"`. The two axes are independent: every
    /// convention serves both bases. `"default"` on a bond booked from a
    /// specification with a calculation type quotes on that type's method:
    /// simple interest for a bill (990, 1280), compounding with a simple
    /// final period for Turkish and South African bonds (1014, 368).
    #[pyo3(signature = (yield_, settlement, price_basis = Named::parsed("clean"), yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn price(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        price_basis: Named<PriceBasis>,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> f64 {
        self.inner.price(
            yield_,
            settlement,
            price_basis.value(),
            yield_convention.value(),
            day_count.map(crate::calendars::DayCount::convention),
        )
    }

    /// The yield `price` implies, read on a named price basis and under a named
    /// yield convention — the inverse of `price`.
    ///
    /// Spelled with a trailing underscore because `yield` is a Python keyword.
    #[pyo3(signature = (price, settlement, price_basis = Named::parsed("clean"), yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn yield_(
        &self,
        price: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        price_basis: Named<PriceBasis>,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<f64> {
        self.inner
            .yield_(
                price,
                settlement,
                price_basis.value(),
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)
    }

    /// The price and its first two yield derivatives at `yield_`, from one
    /// second-order pricing pass; every yield-space measure is a reading of
    /// the three.
    #[pyo3(signature = (yield_, settlement, yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn yield_moments(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<PyYieldMoments> {
        let inner = self
            .inner
            .yield_moments(
                yield_,
                settlement,
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)?;
        Ok(PyYieldMoments { inner })
    }

    /// The modified duration at `yield_`: the price's relative sensitivity to
    /// the yield, `−(1/P)·dP/dy`, under the named yield convention.
    #[pyo3(signature = (yield_, settlement, yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn modified_duration(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<f64> {
        self.inner
            .modified_duration(
                yield_,
                settlement,
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)
    }

    /// Macaulay duration at `yield_`: the PV-weighted mean time to the bond's
    /// remaining flows.
    #[pyo3(signature = (yield_, settlement, yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn macaulay_duration(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<f64> {
        self.inner
            .macaulay_duration(
                yield_,
                settlement,
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)
    }

    /// Convexity at `yield_`: `P″/P`.
    #[pyo3(signature = (yield_, settlement, yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn convexity(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<f64> {
        self.inner
            .convexity(
                yield_,
                settlement,
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)
    }

    /// DV01 per 100 face at `yield_`.
    #[pyo3(signature = (yield_, settlement, yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn dv01(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<f64> {
        self.inner
            .dv01(
                yield_,
                settlement,
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)
    }

    /// DV01 in money at the bond's own face.
    #[pyo3(signature = (yield_, settlement, yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn money_dv01(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<f64> {
        self.inner
            .money_dv01(
                yield_,
                settlement,
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)
    }

    /// Money duration at the bond's own face: modified duration times the
    /// money price.
    #[pyo3(signature = (yield_, settlement, yield_convention = Named::parsed("default"), day_count = None))]
    pub(crate) fn money_duration(
        &self,
        yield_: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
        yield_convention: Named<helixrs::YieldQuoteConvention>,
        day_count: Option<crate::calendars::DayCount>,
    ) -> PyResult<f64> {
        self.inner
            .money_duration(
                yield_,
                settlement,
                yield_convention.value(),
                day_count.map(crate::calendars::DayCount::convention),
            )
            .map_err(err)
    }
}

/// A bond's dirty price and its first two yield derivatives at one yield,
/// from one second-order pricing pass. Every yield-space measure is a ratio
/// of these, so a caller wanting duration, convexity and DV01 together prices
/// once and reads three.
#[pyclass(
    name = "YieldMoments",
    frozen,
    module = "helixio.bonds",
    from_py_object
)]
#[derive(Clone, Copy)]
pub(crate) struct PyYieldMoments {
    inner: bonds::YieldMoments,
}

#[pymethods]
impl PyYieldMoments {
    /// The dirty price per 100 face.
    #[getter]
    fn dirty_price(&self) -> f64 {
        self.inner.price
    }
    /// `∂P/∂y`.
    #[getter]
    fn first(&self) -> f64 {
        self.inner.first
    }
    /// `∂²P/∂y²`.
    #[getter]
    fn second(&self) -> f64 {
        self.inner.second
    }
    /// Modified duration `−P′/P`.
    fn modified_duration(&self) -> f64 {
        self.inner.modified_duration()
    }
    /// Convexity `P″/P`.
    fn convexity(&self) -> f64 {
        self.inner.convexity()
    }
    /// DV01 per 100 face.
    fn dv01(&self) -> f64 {
        self.inner.dv01()
    }
    /// `∂y/∂P`, the implicit-function derivative `1/P′`.
    fn yield_sensitivity(&self) -> f64 {
        self.inner.yield_sensitivity()
    }
    /// Money duration at a stated face.
    fn money_duration(&self, face: f64) -> f64 {
        self.inner.money_duration(face)
    }
    /// DV01 in money at a stated face.
    fn money_dv01(&self, face: f64) -> f64 {
        self.inner.money_dv01(face)
    }
    fn __repr__(&self) -> String {
        format!(
            "YieldMoments(price {:.6}, first {:.6}, second {:.6})",
            self.inner.price, self.inner.first, self.inner.second
        )
    }
}
