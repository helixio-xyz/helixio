//! Discount curves and their calibration recipes.

use helixrs::calibration::CurveProvenance;
use helixrs::curves::discount::PiecewiseDiscount;
use helixrs::curves::family::Curve as CoreCurve;
use helixrs::curves::interp::Interpolation;
use helixrs::market::frame::Column;
use helixrs::market::store::PinnedCurve;
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::sync::Arc;

use crate::{err, records, value_err};

/// The kind of a core curve, as a refusal names it.
fn curve_kind(curve: &CoreCurve) -> &'static str {
    match curve {
        CoreCurve::Piecewise(_) => "piecewise",
        CoreCurve::Step(_) => "step",
        CoreCurve::Flat(_) => "flat",
        CoreCurve::NelsonSiegel(_) => "Nelson-Siegel",
        CoreCurve::Svensson(_) => "Svensson",
        CoreCurve::ExponentialSplines(_) => "exponential-splines",
        CoreCurve::CubicBSplines(_) => "cubic-b-splines",
        CoreCurve::FlatSpread(_) => "flat-spread",
        CoreCurve::PiecewiseSpread(_) => "piecewise-spread",
        CoreCurve::RepoSpread(_) => "repo-spread",
        CoreCurve::Shocked(_) => "shocked",
        CoreCurve::UltimateForward(_) => "ultimate-forward",
        CoreCurve::Rebased(_) => "rebased",
        CoreCurve::FxImplied(_) => "FX-implied",
        _ => "derived",
    }
}

/// How a market would build the curves under one key: its discount pillars
/// and, per projection index, its own pillars or none where the index
/// telescopes onto the discount curve. Read back from `MarketContext.recipe`.
#[pyclass(
    name = "CurveRecipe",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCurveRecipe {
    pub(crate) inner: helixrs::CurveRecipe,
}

/// A recipe's pillars as a table: `kind`, `curve_id`, `tenor` (empty for a
/// dated pillar), `date` (empty for a tenor pillar), `window_end` (a step
/// pillar's window end, empty otherwise).
#[pymethods]
impl PyCurveRecipe {
    /// The currency the recipe builds for.
    fn currency(&self) -> String {
        self.inner.currency().to_owned()
    }

    /// What binding a sheet does where its segments overlap: `"trim"` (drop
    /// the later segment's quote and report it), `"refuse"` or `"allow"`.
    fn overlap(&self) -> crate::products::PyOverlap {
        self.inner.overlap().into()
    }

    /// The discount segments in declaration order, as `(role, template,
    /// window)`: a window row carries its dates, every other row an empty
    /// window.
    fn discount_segments(&self) -> records::PyRecords {
        let segments = self.inner.discount();
        let windows = self.inner.windows();
        let mut role: Vec<String> = segments.iter().map(|s| s.role.name().to_owned()).collect();
        let mut template: Vec<String> = segments.iter().map(|s| s.template.clone()).collect();
        let mut window: Vec<String> = vec![String::new(); segments.len()];
        for w in windows {
            role.push("window".to_owned());
            template.push(w.template.clone());
            window.push(format!("{}..{}", w.start, w.end));
        }
        records::PyRecords::new(vec![
            ("role", Column::Text(role)),
            ("template", Column::Text(template)),
            ("window", Column::Text(window)),
        ])
    }

    /// The projection indices the recipe resolves, in order.
    fn projection_indices(&self) -> Vec<String> {
        self.inner.projection_indices().map(str::to_owned).collect()
    }

    /// The template of `index`'s own strip, or `None` where it telescopes
    /// onto the discount curve or the recipe does not resolve it.
    fn own_strip(&self, index: &str) -> Option<String> {
        self.inner.own_strip(index).map(str::to_owned)
    }

    /// Whether `index` telescopes onto the discount curve rather than
    /// calibrating a forward curve of its own.
    fn telescopes(&self, index: &str) -> bool {
        self.inner.telescopes(index)
    }

    /// The windows the recipe fixes, as `(template, start, end)`.
    fn windows(&self) -> records::PyRecords {
        let windows = self.inner.windows();
        records::PyRecords::new(vec![
            (
                "template",
                Column::Text(windows.iter().map(|w| w.template.clone()).collect()),
            ),
            (
                "start",
                Column::Date(windows.iter().map(|w| Some(w.start)).collect()),
            ),
            (
                "end",
                Column::Date(windows.iter().map(|w| Some(w.end)).collect()),
            ),
        ])
    }

    /// The hub currency a triangulated cross discount is derived through.
    fn discount_via(&self) -> Option<String> {
        self.inner.discount_via().map(str::to_owned)
    }

    /// Whether the discount curve is implied from FX swaps alone.
    fn is_fx_implied(&self) -> bool {
        self.inner.is_fx_implied()
    }

    fn __str__(&self) -> String {
        self.inner.to_string()
    }

    fn __repr__(&self) -> String {
        format!("CurveRecipe({})", self.inner)
    }
}

/// A discount curve.
#[pyclass(
    name = "DiscountCurve",
    frozen,
    module = "helixio.curves",
    from_py_object
)]
#[derive(Clone)]
pub struct PyDiscountCurve {
    pub(crate) inner: Arc<CoreCurve>,
    /// The ladder this curve was calibrated from, where it came from a
    /// calibration.
    ///
    /// Carried on the curve rather than passed to `MarketContext.with_*`, for the
    /// reason the core carries it on `PinnedCurve`: what is pinned decides
    /// whether a ladder comes with it. A curve built by hand has none and says
    /// so; the one `Calibration.curve()` hands back has its own, and pinning it
    /// needs no extra argument and admits no mismatched pair.
    pub(crate) provenance: Option<Arc<CurveProvenance>>,
    /// What the curve was calibrated from, carried into a market beside the
    /// ladder so a quote scenario can solve it again.
    pub(crate) refit: Option<Arc<helixrs::calibration::CurveRefit>>,
}

impl PyDiscountCurve {
    /// A curve with no ladder behind it — what a *fit* produces.
    ///
    /// A fitted curve carries no provenance because it has none to carry: a
    /// smoother has no calibration instrument that reprices, so there is no ladder and no
    /// `∂z/∂q` a par-basis measure could read. That is a fact about the fit,
    /// not an omission, and it is why this is a separate constructor rather
    /// than an `Option` threaded through the calibrated one.
    /// This curve as a calibration reads it when solving another curve
    /// against it: the curve, and the ladder it carries, so the solved curve
    /// records what its quotes answer to.
    pub(crate) fn upstream(&self) -> helixrs::Upstream<'_> {
        helixrs::Upstream {
            curve: &self.inner,
            ladder: self.provenance.as_ref(),
        }
    }

    pub(crate) fn from_curve(curve: CoreCurve) -> Self {
        Self {
            inner: Arc::new(curve),
            provenance: None,
            refit: None,
        }
    }

    /// The date this curve is a curve as of — what a market checks a pin against.
    pub(crate) fn reference_date(&self) -> Date {
        use helixrs::YieldCurve;
        helixrs::market::context::ResolvedCurve::<f64>::lift(&self.inner).reference_date()
    }

    /// The stored curve, for a sibling module that needs to query it.
    pub(crate) fn curve(&self) -> &Arc<CoreCurve> {
        &self.inner
    }

    /// This curve on its way into a market as a rate curve, with whatever
    /// ladder it carries.
    ///
    /// A spread read back from `curve("repo(KEY)")` is refused: it is a
    /// spread over a base, pinned with `with_repo_spread`, and as a rate
    /// curve it would discount off the spread alone. The ladder never fails
    /// here: a `DiscountCurve`'s ladder arrives from one place, `Calibration`,
    /// where the curve and the ladder are two halves of one solve and cannot
    /// disagree in length.
    pub(crate) fn pinned(&self) -> PyResult<PinnedCurve> {
        if matches!(self.inner.as_ref(), helixrs::Curve::RepoSpread(_)) {
            return Err(PyValueError::new_err(
                "a repo spread is a spread, not a rate curve: pin it with \
                 with_repo_spread over its base",
            ));
        }
        let pinned = PinnedCurve::from(Arc::clone(&self.inner));
        let pinned = match &self.provenance {
            None => pinned,
            Some(p) => pinned
                .with_provenance(Arc::clone(p))
                .expect("a calibration's curve and ladder come out of one solve"),
        };
        Ok(match &self.refit {
            None => pinned,
            Some(refit) => pinned.with_refit(Arc::clone(refit)),
        })
    }
}

#[pymethods]
impl PyDiscountCurve {
    /// Builds a curve from `(date, discount_factor)` pillars.
    ///
    /// Dates are `datetime.date` — the type system refuses a malformed date
    /// before this code runs, so there is no date validation to do here.
    #[new]
    #[pyo3(signature = (reference, pillars, interpolation = crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"), long_interpolation = None, changeover = None, rate_day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] pillars: Vec<(Date, f64)>,
        interpolation: crate::vocab::Named<helixrs::curves::interp::Interpolation>,
        long_interpolation: Option<crate::vocab::Named<helixrs::curves::interp::Interpolation>>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] changeover: Option<Date>,
        rate_day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let scheme = interpolation.value();
        // A pillar list may open with the anchor, 1.0 today: the curve already
        // holds it, so it is dropped. Any other factor at today is refused below.
        let pillars = match pillars.split_first() {
            // The anchor is exactly one, not nearly.
            Some((&(date, factor), rest)) if date == reference && factor == 1.0 => rest,
            _ => &pillars[..],
        };
        let mut curve = PiecewiseDiscount::from_discount_factors(reference, pillars)
            .map_err(err)?
            .with_interpolation(scheme)
            .map_err(value_err)?;
        // The two arrive together or not at all: a long scheme with no
        // changeover names no pillar to take over at, and a changeover with no
        // long scheme names a pillar for nothing to happen at.
        match (long_interpolation, changeover) {
            (Some(long), Some(at)) => {
                let long = long.value();
                curve = curve.with_long_interpolation(long, at).map_err(value_err)?;
            }
            (None, None) => {}
            (Some(_), None) => {
                return Err(PyValueError::new_err(
                    "long_interpolation needs a `changeover` pillar",
                ));
            }
            (None, Some(_)) => {
                return Err(PyValueError::new_err(
                    "a `changeover` needs a `long_interpolation`",
                ));
            }
        }
        Ok(Self {
            inner: Arc::new(CoreCurve::Piecewise(
                curve.with_rate_day_count(rate_day_count.convention()),
            )),
            provenance: None,
            refit: None,
        })
    }

    /// The day count this curve forms a **rate** under.
    ///
    /// Not what it discounts on. The pillars are dated discount factors, so
    /// the curve is a function of dates and this moves no factor it returns —
    /// it is read where `zero_rate` and `forward_rate` divide a log factor
    /// into a rate, and nowhere else.
    fn rate_day_count(&self) -> crate::calendars::PyDayCountFraction {
        use helixrs::curves::discount::YieldCurve;
        // Through the view rather than by matching the family, so a curve that
        // arrived here already composed or shocked answers with the measure it
        // inherited instead of the default its wrapper would otherwise give.
        self.inner.view::<f64>().rate_day_count().into()
    }

    /// The second scheme and the pillar it takes over at, when this curve
    /// reads under two.
    pub(crate) fn long_interpolation(&self) -> Option<(crate::arguments::PyInterpolation, Date)> {
        match self.inner.as_ref() {
            CoreCurve::Piecewise(c) => c.long_interpolation().map(|(s, d)| (s.into(), d)),
            _ => None,
        }
    }

    /// One continuously compounded zero rate on `day_count`, anchored at
    /// `reference`: the discount factor to a date is `exp(-rate × t)` with
    /// `t` measured on the day count from the reference. The first curve a
    /// notebook wants; the sibling of `SpreadCurve.flat` and
    /// `SurvivalCurve.flat_hazard`.
    #[staticmethod]
    #[pyo3(signature = (reference, rate, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    fn flat(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        rate: f64,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve = CoreCurve::flat(reference, rate, day_count.convention()).map_err(err)?;
        Ok(Self::from_curve(curve))
    }

    /// Continuously compounded zero rates on `day_count`, read linearly in the
    /// zero rate between nodes.
    /// A node on `reference` states the rate the first segment starts from.
    #[staticmethod]
    #[pyo3(signature = (reference, nodes, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED")))]
    fn from_zero_rates(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] nodes: Vec<(Date, f64)>,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve =
            CoreCurve::from_zero_rates(reference, &nodes, day_count.convention()).map_err(err)?;
        Ok(Self::from_curve(curve))
    }

    /// This curve under a flat continuously compounded zero spread on
    /// `day_count`, measured from its reference: each discount factor times
    /// `exp(−spread · τ)`.
    fn with_zero_spread(
        &self,
        spread: f64,
        day_count: crate::calendars::DayCount,
    ) -> PyResult<Self> {
        let curve = (*self.inner)
            .clone()
            .with_zero_spread(spread, day_count.convention())
            .map_err(err)?;
        Ok(Self::from_curve(curve))
    }

    /// This curve's discount factors times `spread`'s, which must share its
    /// reference date. A zero-rate curve as `spread` adds its zero rates, on
    /// that curve's day count, to this curve's.
    fn with_spread(&self, spread: &PyDiscountCurve) -> PyResult<Self> {
        let curve = (*self.inner)
            .clone()
            .with_spread((*spread.inner).clone())
            .map_err(err)?;
        Ok(Self::from_curve(curve))
    }

    /// Keep discounts through `cutoff`. Thereafter the supplied continuous
    /// forward `last_liquid` tends to `ultimate` at speed `alpha` per ACT/365F
    /// year. Zero speed keeps the first rate flat. The forward can jump at
    /// cutoff. Risk parameters are the two rates, speed, then base parameters.
    fn with_ultimate_forward(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] cutoff: Date,
        last_liquid: f64,
        ultimate: f64,
        alpha: f64,
    ) -> PyResult<Self> {
        Ok(Self::from_curve(
            (*self.inner)
                .clone()
                .with_ultimate_forward(cutoff, last_liquid, ultimate, alpha)
                .map_err(err)?,
        ))
    }

    /// This curve read forward from `reference`: its discount factor over its
    /// own there. A date before this
    /// curve's own reference is refused.
    fn rebased(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    ) -> PyResult<Self> {
        let curve = (*self.inner).clone().rebased(reference).map_err(err)?;
        Ok(Self::from_curve(curve))
    }

    /// A curve implied by FX forwards over `base` by covered interest parity:
    /// for `pair` quoted as quote units per one base, with the spot settling
    /// on `spot_date`, the quote currency's discount factor past it is
    /// `DF(spot_date) · (spot / F(t)) · DF_base(t) / DF_base(spot_date)`, `F`
    /// interpolating the `forwards` outrights from the spot, and the stub to
    /// `spot_date` is log-linear from `base`'s reference date to the first
    /// pillar, as a ladder of FX swaps solves it. The spot is the curve's one
    /// risk parameter; the outrights pin its shape.
    #[staticmethod]
    fn fx_implied(
        base: &PyDiscountCurve,
        pair: &str,
        spot: f64,
        #[pyo3(from_py_with = crate::dates_arg::date)] spot_date: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_values)] forwards: Vec<(Date, f64)>,
    ) -> PyResult<Self> {
        let pair: helixrs::CurrencyPair = pair.parse().map_err(value_err)?;
        let curve = helixrs::FxImplied::new((*base.inner).clone(), spot, spot_date, &forwards)
            .map_err(err)?
            .with_pair(pair);
        Ok(Self::from_curve(CoreCurve::FxImplied(curve)))
    }

    /// A step curve: log-linear between pillars that carry an identity — a
    /// central-bank meeting, a turn of period, or none — so risk read back
    /// from it is keyed by the event rather than by a date.
    ///
    /// `knots` are `(date, tag)` pairs, the tag `"meeting:FED"` (any bank
    /// code), `"turn"` or `"anon"` — what `knot_tags()` reads back — and
    /// `discount_factors` one per knot. `dates.meeting_dates` and
    /// `dates.turn_dates` give the dates a knot lands on.
    #[staticmethod]
    fn step_forward(
        #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
        #[pyo3(from_py_with = crate::dates_arg::dated_texts)] knots: Vec<(Date, String)>,
        discount_factors: Vec<f64>,
    ) -> PyResult<Self> {
        let knots = knots
            .into_iter()
            .map(|(date, tag)| {
                helixrs::KnotKind::from_tag(&tag, date)
                    .map(|kind| (date, kind))
                    .map_err(value_err)
            })
            .collect::<PyResult<Vec<_>>>()?;
        let curve =
            helixrs::StepForward::from_discount_factors(reference, &knots, &discount_factors)
                .map_err(err)?;
        Ok(Self::from_curve(CoreCurve::Step(curve)))
    }

    /// The tag of each pillar of a step curve, in date order — `"meeting:FED"`,
    /// `"turn"` or `"anon"` — or `None` for a curve whose pillars carry no
    /// identity.
    fn knot_tags(&self) -> Option<Vec<String>> {
        match self.inner.as_ref() {
            CoreCurve::Step(c) => Some(c.knot_kinds().iter().map(helixrs::KnotKind::tag).collect()),
            _ => None,
        }
    }

    /// The curve's pillars as one table: `date`, `discount_factor` and
    /// `zero_rate` (continuously compounded under `rate_day_count`), one row
    /// per pillar in date order, plus `tag` for a step curve. Each row's
    /// `discount_factor` is `discount(date)` and its `zero_rate` is
    /// `zero_rate(date)`, so the table is the point readers over the pillars
    /// and nothing else. A curve with no pillars — flat, FX-implied, a fitted
    /// form or a spread over another curve — raises `ValueError` naming its
    /// kind rather than returning an empty table.
    fn nodes(&self) -> PyResult<records::PyRecords> {
        let (dates, tags): (Vec<Date>, Option<Vec<String>>) = match self.inner.as_ref() {
            CoreCurve::Piecewise(c) => (c.pillar_dates().to_vec(), None),
            CoreCurve::Step(c) => (
                c.pillar_dates().to_vec(),
                Some(c.knot_kinds().iter().map(helixrs::KnotKind::tag).collect()),
            ),
            other => {
                return Err(PyValueError::new_err(format!(
                    "a {} curve has no pillars to list",
                    curve_kind(other)
                )));
            }
        };
        let mut discount_factors = Vec::with_capacity(dates.len());
        let mut zero_rates = Vec::with_capacity(dates.len());
        for &date in &dates {
            discount_factors.push(self.discount(date)?);
            zero_rates.push(self.zero_rate(date)?);
        }
        let mut columns = vec![
            ("date", Column::Date(dates.into_iter().map(Some).collect())),
            ("discount_factor", Column::Number(discount_factors)),
            ("zero_rate", Column::Number(zero_rates)),
        ];
        if let Some(tags) = tags {
            columns.push(("tag", Column::Text(tags)));
        }
        Ok(records::PyRecords::new(columns))
    }

    pub(crate) fn __repr__(&self) -> String {
        let reference = self.reference_date();
        let interpolation = self.interpolation();
        match &*self.inner {
            CoreCurve::Flat(curve) => {
                format!(
                    "DiscountCurve({reference}, flat {}, {})",
                    curve.rate(),
                    self.rate_day_count()
                )
            }
            CoreCurve::Piecewise(curve) => {
                let pillars = curve.pillar_dates();
                match (pillars.first(), pillars.last()) {
                    (Some(first), Some(last)) => format!(
                        "DiscountCurve({reference}, {} pillars {first} → {last}, {interpolation})",
                        pillars.len()
                    ),
                    _ => format!("DiscountCurve({reference}, no pillars, {interpolation})"),
                }
            }
            _ => format!(
                "DiscountCurve({reference}, {} parameters, {interpolation})",
                self.parameter_count()
            ),
        }
    }

    /// The scheme the curve reads between its pillars.
    pub(crate) fn interpolation(&self) -> crate::arguments::PyInterpolation {
        match self.inner.as_ref() {
            CoreCurve::Piecewise(c) => c.interpolation().into(),
            _ => Interpolation::default().into(),
        }
    }

    /// The discount factor to a date.
    ///
    /// Past the last pillar the curve carries on at its last segment's forward
    /// rate — a flat-forward extrapolation, taken silently rather than refused.
    /// A date before the reference date raises `ValueError`.
    pub(crate) fn discount(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] at: Date,
    ) -> PyResult<f64> {
        use helixrs::curves::discount::YieldCurve;
        // The passive instantiation of the same trait a pricer uses.
        self.inner.view::<f64>().discount(at).map_err(err)
    }

    /// The continuously-compounded zero rate to `at`, under the curve's
    /// `rate_day_count` — ACT/365 fixed unless it was built with another.
    ///
    /// A property of the **curve**, on the measure it was told rates are
    /// quoted in. It is not the rate any index quotes: see `Index.forecast`,
    /// which is simple, on the index's own day count, over the index's own
    /// window.
    fn zero_rate(&self, #[pyo3(from_py_with = crate::dates_arg::date)] at: Date) -> PyResult<f64> {
        use helixrs::curves::discount::YieldCurve;
        self.inner.view::<f64>().zero_rate(at).map_err(err)
    }

    /// The continuously-compounded forward rate between `start` and `end`, on
    /// ACT/365.
    ///
    /// As with `zero_rate`, a reading of the curve rather than of an index. A
    /// caller who wants the rate a coupon fixes on wants `Index.forecast`; for an
    /// ACT/360 index the two differ.
    fn forward_rate(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    ) -> PyResult<f64> {
        use helixrs::curves::discount::YieldCurve;
        self.inner
            .view::<f64>()
            .forward_rate(start, end)
            .map_err(err)
    }

    /// How many free parameters the curve has.
    pub(crate) fn parameter_count(&self) -> usize {
        self.inner.parameter_count()
    }

    /// The fitted form's natural parameters, as Rust's `natural()` reads
    /// them: `[β0, β1, β2, λ]` for a Nelson-Siegel curve, `[β0, β1, β2, β3,
    /// λ1, λ2]` for a Svensson one, the decays squashed back to their
    /// natural scale. What `curves.fit_bond_curve` solved, read back without
    /// re-deriving it from the zero rates.
    ///
    /// Raises `ValueError` on any other curve: a piecewise curve has
    /// pillars, an exponential-splines fit has basis weights, and neither is
    /// a natural parameter vector.
    fn natural(&self) -> PyResult<Vec<f64>> {
        match self.inner.as_ref() {
            CoreCurve::NelsonSiegel(c) => {
                let (b0, b1, b2, l) = c.natural();
                Ok(vec![b0, b1, b2, l])
            }
            CoreCurve::Svensson(c) => {
                let (b0, b1, b2, b3, l1, l2) = c.natural();
                Ok(vec![b0, b1, b2, b3, l1, l2])
            }
            _ => Err(value_err(
                "natural parameters belong to a fitted Nelson-Siegel or Svensson \
                 form; this curve carries none",
            )),
        }
    }
}
