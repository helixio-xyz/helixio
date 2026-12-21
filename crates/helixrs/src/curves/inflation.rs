//! Inflation term structures: a projected price-index level.
//!
//! A third closed set, by the same argument that separates credit from
//! discounting: an inflation curve answers with an index **level**, not a
//! discount factor or a survival probability, so it carries its own evaluation
//! trait rather than methods it cannot answer.
//!
//! Like every other curve, it sits behind a trait object. Nothing here is
//! un-object-safe: the lift is a generic method on the closed *storage* enum, and
//! the per-mode evaluation trait is an ordinary object-safe trait.

use jiff::civil::Date;

use super::discount::{
    CurveError, Seedable, lift_seeded, locate_segment, require_finite, take_params, take_seed,
};
use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;
use crate::curves::closed_set;
use crate::curves::family::{Family, ParameterLabel};
use crate::statics::daycounts::DayCountFraction;

/// The observation date a flow paying on `date` is indexed off: `date` less the
/// indexation lag, in whole months.
///
/// **The one lag rule.** A linker, a zero-coupon inflation swap and a
/// year-on-year swap all observe through this, so a change to it reaches all
/// three or none. It lives beside the curve rather than beside any one product
/// because it is a property of how an index is read, not of what reads it.
///
/// # Panics
/// If the date arithmetic overflows, which no traded date does.
#[must_use]
pub fn lagged_observation(date: Date, lag_months: u32) -> Date {
    date.checked_sub(jiff::Span::new().months(lag_months))
        .expect("a traded date stays within the calendar")
}

/// What an inflation pricer sees. One question, one mode.
pub trait InflationCurve<R: Scalar> {
    /// The curve's reference date.
    fn reference_date(&self) -> Date;

    /// The projected price-index level at `date`, seasonally adjusted where the
    /// curve carries seasonality.
    ///
    /// A date before the reference is served from the curve's history: an
    /// index level has no unit anchor, so nodes may precede the reference.
    ///
    /// # Errors
    /// [`CurveError`] from the curve's own checks.
    fn index_level(&self, date: Date) -> Result<R, CurveError>;

    /// The date of the curve's first node: the print it is anchored to. A
    /// month before it was published before the curve begins, so its level is
    /// a print the curve does not hold, and the level the curve returns there
    /// is its first node held flat.
    fn base_date(&self) -> Date;
}

/// How projected levels between nodes are computed.
///
/// A discount curve's pillars are log discount factors, so its interpolation
/// acts on log ordinates by construction. An inflation curve's ordinates are raw
/// levels, so each member here has to name what it acts on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LevelInterpolation {
    /// Straight line on index levels.
    #[default]
    Linear,
    /// Straight line on `ln(level)` — exponential growth between nodes, so the
    /// midpoint of levels `a` and `b` is `√(a·b)`.
    LogLinear,
}

impl_vocabulary! {
    LevelInterpolation, "level interpolation";
    Linear    => "linear";
    LogLinear => "log_linear";
}

/// A piecewise inflation curve over `(date, level)` nodes, with optional
/// twelve-month seasonality.
///
/// Unlike a discount or survival curve there is **no unit anchor**: an index
/// level at the reference date is a quoted number like any other, so every node
/// is a free parameter and none of them is implicit.
///
/// Seasonality is a property of the curve, not of a coupon: it reshapes the
/// interpolated level by the query month's factor, so a coupon stays
/// seasonality-agnostic and two curves differing only in seasonality are two
/// curves rather than one curve read two ways.
///
/// It **reshapes within a year and does not move the curve**: the factors are
/// normalised by the one belonging to the first node's month, so that node —
/// the level the curve is anchored to, usually the last published print — reads
/// back unchanged. Applying the raw factors instead would scale the anchor by
/// its own factor, and a curve built from a print would stop reproducing it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PiecewiseInflation {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    dates: Vec<Date>,
    taus: Vec<f64>,
    /// The free parameters: the index level at each node.
    levels: Vec<f64>,
    interp: LevelInterpolation,
    /// Twelve monthly factors, index 0 = January.
    seasonality: Option<[f64; 12]>,
    day_count: DayCountFraction,
}

impl PiecewiseInflation {
    /// A curve from `(date, index level)` nodes.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are no nodes, if the dates are not
    /// strictly ascending, or if a level is not strictly positive — a
    /// non-positive level makes the index ratios a coupon needs undefined.
    pub fn new(
        reference_date: Date,
        nodes: &[(Date, f64)],
        interp: LevelInterpolation,
        day_count: DayCountFraction,
    ) -> Result<Self, CurveError> {
        crate::curves::discount::validate_time_axis(day_count)?;
        if nodes.is_empty() {
            return Err(CurveError::Malformed(
                "an inflation curve needs at least one node",
            ));
        }
        let mut prev: Option<Date> = None;
        for (d, level) in nodes {
            if let Some(p) = prev
                && *d <= p
            {
                return Err(CurveError::Malformed(
                    "inflation node dates must be strictly ascending",
                ));
            }
            Self::check_level(*d, *level)?;
            prev = Some(*d);
        }
        Ok(Self {
            reference_date,
            dates: nodes.iter().map(|(d, _)| *d).collect(),
            taus: nodes
                .iter()
                .map(|(d, _)| signed_years(day_count, reference_date, *d))
                .collect(),
            levels: nodes.iter().map(|(_, l)| *l).collect(),
            interp,
            seasonality: None,
            day_count,
        })
    }

    /// This curve with twelve monthly seasonality factors attached, index 0 =
    /// January.
    ///
    /// The factors are read as a ratio against the first node's month, so only
    /// their **relative** shape matters: multiplying all twelve by a constant
    /// changes nothing, and the curve's anchor reads back unchanged whatever
    /// they are. A caller whose factors are published against a different
    /// starting month rotates the array; there is no base-month argument
    /// because a rotation is the whole of what one would do.
    #[must_use]
    pub fn with_seasonality(mut self, factors: [f64; 12]) -> Self {
        self.seasonality = Some(factors);
        self
    }

    /// The month whose factor every other is read against: the first node's,
    /// which is the level this curve is anchored to.
    fn anchor_month0(&self) -> usize {
        usize::try_from(self.dates[0].month() - 1).expect("month index")
    }

    /// The node dates, in order.
    #[must_use]
    pub fn node_dates(&self) -> &[Date] {
        &self.dates
    }

    fn check_level(date: Date, level: f64) -> Result<(), CurveError> {
        require_finite(level, "index level", Some(date))?;
        if level <= 0.0 {
            return Err(CurveError::Malformed(
                "an index level must be strictly positive",
            ));
        }
        Ok(())
    }

    /// Refresh the calibration ordinates while retaining the validated date grid.
    pub(crate) fn replace_levels(&mut self, levels: &[f64]) -> Result<(), CurveError> {
        if levels.len() != self.levels.len() {
            return Err(CurveError::ParameterCountMismatch {
                expected: self.levels.len(),
                given: levels.len(),
            });
        }
        for (&date, &level) in self.dates.iter().zip(levels) {
            Self::check_level(date, level)?;
        }
        self.levels.copy_from_slice(levels);
        Ok(())
    }

    /// The free parameters — the level at each node.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.levels
    }

    /// The level space nodes are interpolated in.
    #[must_use]
    pub fn interpolation(&self) -> LevelInterpolation {
        self.interp
    }

    /// The day count the curve measures time under.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.day_count
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> PiecewiseInflationView<'_, R> {
        PiecewiseInflationView {
            data: self,
            params: R::lift(&self.levels),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> PiecewiseInflationView<'a, R> {
        PiecewiseInflationView {
            data: self,
            params: std::borrow::Cow::Borrowed(take_params(rest, self.levels.len())),
        }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> PiecewiseInflationView<'_, R> {
        let local = take_seed(seed, self.levels.len());
        PiecewiseInflationView {
            data: self,
            params: lift_seeded(&self.levels, local),
        }
    }
}

/// [`PiecewiseInflation`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct PiecewiseInflationView<'a, R: Scalar> {
    data: &'a PiecewiseInflation,
    params: std::borrow::Cow<'a, [R]>,
}

impl<R: Scalar> PiecewiseInflationView<'_, R> {
    /// This mode's parameters — the node levels.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The node ordinate at `i`, in whichever space this curve interpolates.
    fn ordinate(&self, i: usize) -> R {
        let level = self.params.as_ref()[i];
        match self.data.interp {
            LevelInterpolation::Linear => level,
            LevelInterpolation::LogLinear => level.ln(),
        }
    }

    /// The pre-seasonality level at `tau`: linear in the interpolation space,
    /// flat beyond either end.
    fn raw_level(&self, tau: f64) -> R {
        let taus = &self.data.taus;
        let n = taus.len();
        let ordinate = if tau >= taus[n - 1] {
            self.ordinate(n - 1)
        } else {
            let hi = locate_segment(taus, tau, 0);
            if hi == 0 {
                // Flat back to the first node. There is no unit anchor to
                // interpolate toward: an index level has no natural value at
                // `tau = 0` that the curve did not quote.
                self.ordinate(0)
            } else {
                let (t0, t1) = (taus[hi - 1], taus[hi]);
                let (y0, y1) = (self.ordinate(hi - 1), self.ordinate(hi));
                if (t1 - t0).abs() < f64::EPSILON {
                    y1
                } else {
                    let w = (tau - t0) / (t1 - t0);
                    y0 + (y1 - y0) * w
                }
            }
        };
        match self.data.interp {
            LevelInterpolation::Linear => ordinate,
            LevelInterpolation::LogLinear => ordinate.exponential(),
        }
    }
}

/// Years from `reference` to `date`, negative for a date before it. ACT/ACT and BUS/252 count a
/// reversed pair as zero, which would stack every history node at `t = 0`.
fn signed_years(day_count: DayCountFraction, reference: Date, date: Date) -> f64 {
    if date < reference {
        -day_count.year_fraction(date, reference)
    } else {
        day_count.year_fraction(reference, date)
    }
}

impl<R: Scalar> InflationCurve<R> for PiecewiseInflationView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn base_date(&self) -> Date {
        self.data.node_dates()[0]
    }
    fn index_level(&self, date: Date) -> Result<R, CurveError> {
        // A level curve has no unit anchor at its reference: its nodes may
        // precede the reference, and a lagged observation is in the past by
        // construction, so a date before the reference is history served off
        // the same nodes — flat before the first — not a refusal.
        let tau = signed_years(self.data.day_count, self.data.reference_date, date);
        let level = self.raw_level(tau);
        let Some(factors) = self.data.seasonality else {
            return Ok(level);
        };
        // Composes identically over both interpolation spaces: it scales the
        // level after interpolation, never the ordinate before it.
        //
        // Normalised by the first node's month, so the level the curve is
        // anchored to reads back unchanged and seasonality reshapes the year
        // rather than shifting it. Dividing by a stated factor keeps this a
        // ratio of two contract terms: no market input enters.
        let month = usize::try_from(date.month() - 1).expect("month index");
        Ok(level * (factors[month] / factors[self.data.anchor_month0()]))
    }
}

// --- ShockedInflation -------------------------------------------------------

/// A base inflation curve under a named move in its **zero inflation rate**.
///
/// The curve projects an index as `I(T) = I(base)·(1 + z)^t` — `z` the curve's
/// annually compounded zero inflation rate, `t` the year fraction from its base
/// date — and a zero-coupon inflation swap is quoted in the same `z`. A
/// "breakeven +10bp" is `z + 0.0010`, so this reads the base's level, recovers
/// its `z`, moves it by `Δ(T)` and projects again:
///
/// `I'(T) = I(base)·((I(T)/I(base))^(1/t) + Δ(T))^t`.
///
/// The base date is the base curve's **first node** — its anchor, the level it
/// reproduces and seasonality is normalised against — and `t` runs on the
/// base's own day count. A level at or before the base date is history and
/// does not move.
///
/// The move is stated data carrying a label, not a free parameter, as for the
/// other families' shocks: a shocked market lifts to the same vector as its
/// base.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShockedInflation {
    base: Box<Inflation>,
    /// `(date, Δ)` knots, interpolated linearly and flat beyond either end —
    /// one knot for a parallel move.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    knots: Vec<(Date, f64)>,
    label: String,
}

impl ShockedInflation {
    /// `base` with its zero inflation rate moved by `shift` at every date,
    /// reported under `label`.
    #[must_use]
    pub fn parallel(base: Inflation, shift: f64, label: impl Into<String>) -> Self {
        let anchor = base.base_date();
        Self {
            base: Box::new(base),
            knots: vec![(anchor, shift)],
            label: label.into(),
        }
    }

    /// `base` with its zero inflation rate moved by `Δ(T)`, linear between the
    /// dated knots and flat beyond them, reported under `label`.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are no knots, or if their dates do
    /// not strictly ascend; [`CurveError::NonFinite`] for a move that is not
    /// finite.
    pub fn dated(
        base: Inflation,
        knots: &[(Date, f64)],
        label: impl Into<String>,
    ) -> Result<Self, CurveError> {
        if knots.is_empty() {
            return Err(CurveError::Malformed(
                "a dated inflation shock needs a knot",
            ));
        }
        for pair in knots.windows(2) {
            if pair[1].0 <= pair[0].0 {
                return Err(CurveError::Malformed(
                    "inflation shock knots must be strictly ascending",
                ));
            }
        }
        for (date, shift) in knots {
            require_finite(*shift, "inflation shock", Some(*date))?;
        }
        Ok(Self {
            base: Box::new(base),
            knots: knots.to_vec(),
            label: label.into(),
        })
    }

    /// The unshocked curve.
    #[must_use]
    pub fn base(&self) -> &Inflation {
        &self.base
    }

    /// The move at `date`: linear between knots, flat beyond them.
    fn shift_at(&self, date: Date) -> f64 {
        let knots = &self.knots;
        let (first, last) = (knots[0], knots[knots.len() - 1]);
        if date <= first.0 {
            return first.1;
        }
        if date >= last.0 {
            return last.1;
        }
        let hi = knots.partition_point(|(d, _)| *d <= date);
        let ((d0, s0), (d1, s1)) = (knots[hi - 1], knots[hi]);
        // Day counts between dates on the calendar: exact in `f64`.
        let days = |from: Date, to: Date| f64::from((to - from).get_days());
        let w = days(d0, date) / days(d0, d1);
        s0 + (s1 - s0) * w
    }

    /// This transform lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> ShockedInflationView<'_, R> {
        ShockedInflationView {
            data: self,
            base: Box::new(self.base.view::<R>()),
        }
    }

    /// One step of a substituted walk. Reaches the base only: the move is
    /// stated data, not a parameter.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> ShockedInflationView<'a, R> {
        ShockedInflationView {
            data: self,
            base: Box::new(self.base.view_with_slice(rest)),
        }
    }

    /// One step of the seeded walk. The seed reaches the base only.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> ShockedInflationView<'_, R> {
        ShockedInflationView {
            data: self,
            base: Box::new(self.base.view_seeding(seed)),
        }
    }
}

/// [`ShockedInflation`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct ShockedInflationView<'a, R: Scalar> {
    data: &'a ShockedInflation,
    base: Box<InflationView<'a, R>>,
}

impl<R: Scalar> ShockedInflationView<'_, R> {}

impl<R: Scalar> InflationCurve<R> for ShockedInflationView<'_, R> {
    fn reference_date(&self) -> Date {
        self.base.reference_date()
    }
    fn base_date(&self) -> Date {
        self.base.base_date()
    }
    fn index_level(&self, date: Date) -> Result<R, CurveError> {
        let level = self.base.index_level(date)?;
        let anchor = self.data.base.base_date();
        if date <= anchor {
            return Ok(level);
        }
        let shift = self.data.shift_at(date);
        let t = self.data.base.day_count().year_fraction(anchor, date);
        if shift == 0.0 || t <= 0.0 {
            return Ok(level);
        }
        let anchor_level = self.base.index_level(anchor)?;
        // In log space: ln I' = ln I0 + t·ln(exp(ln(I/I0)/t) + Δ).
        let growth = ((level / anchor_level).ln() / t).exponential() + shift;
        if growth.value() <= 0.0 {
            return Err(CurveError::Malformed(
                "an inflation shock drove the index's growth factor to zero or below",
            ));
        }
        Ok(anchor_level * (growth.ln() * t).exponential())
    }
}

// --- the closed set ----------------------------------------------------------

/// A stored inflation term structure. Passive parameters, no AD state.
///
/// A closed enum rather than a trait object because a generic `view::<R>()`
/// is not object-safe, so the *set* has to be closed for the lift to be a
/// generic method — and a new family then arrives as a variant the compiler
/// makes every caller handle.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Inflation {
    /// Dated index-level nodes.
    Piecewise(PiecewiseInflation),
    /// A base under a named move in its zero inflation rate.
    Shocked(ShockedInflation),
}

// The lifts and the `Family` forwards, from the one variant list.
closed_set!(Inflation => InflationView { Piecewise, Shocked });

impl Inflation {
    /// The date the curve is anchored to — its first node, usually the last
    /// published print; for a shock, its base's.
    #[must_use]
    pub fn base_date(&self) -> Date {
        match self {
            Inflation::Piecewise(c) => c.node_dates()[0],
            Inflation::Shocked(c) => c.base().base_date(),
        }
    }

    /// The day count the curve measures time under — for a shock, its base's.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        match self {
            Inflation::Piecewise(c) => c.day_count(),
            Inflation::Shocked(c) => c.base().day_count(),
        }
    }

    /// The node dates — for a shock, its base's.
    #[must_use]
    pub fn node_dates(&self) -> &[Date] {
        match self {
            Inflation::Piecewise(c) => c.node_dates(),
            Inflation::Shocked(c) => c.base().node_dates(),
        }
    }
}

impl Family for Inflation {
    fn parameters(&self) -> &[f64] {
        match self {
            Inflation::Piecewise(c) => c.parameters(),
            Inflation::Shocked(_) => &[],
        }
    }

    /// The node curve is a leaf; a shock reads its base. Stated per variant
    /// rather than assumed, so a composite is counted, flattened and labelled
    /// by the shared walks because it reports its base here.
    fn parts(&self) -> Vec<&Inflation> {
        match self {
            Inflation::Piecewise(_) => Vec::new(),
            Inflation::Shocked(c) => vec![c.base()],
        }
    }

    fn own_labels(&self) -> Vec<ParameterLabel> {
        match self {
            Inflation::Piecewise(c) => c
                .node_dates()
                .iter()
                .copied()
                .map(ParameterLabel::Pillar)
                .collect(),
            Inflation::Shocked(_) => Vec::new(),
        }
    }

    /// A level interpolation that could not record exact adjoints in its
    /// stored levels would refuse here. Every scheme implemented records
    /// them, so this is `None` — but a risk pass asks rather than assuming,
    /// which is what makes adding such a scheme a decision someone takes here.
    fn own_refusal(&self) -> Option<&'static str> {
        match self {
            Inflation::Piecewise(_) | Inflation::Shocked(_) => None,
        }
    }
}

/// An [`Inflation`] curve lifted into one pricing mode.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum InflationView<'a, R: Scalar> {
    /// See [`Inflation::Piecewise`].
    Piecewise(PiecewiseInflationView<'a, R>),
    /// See [`Inflation::Shocked`].
    Shocked(ShockedInflationView<'a, R>),
}

impl<R: Scalar> InflationCurve<R> for InflationView<'_, R> {
    fn reference_date(&self) -> Date {
        match self {
            InflationView::Piecewise(v) => v.reference_date(),
            InflationView::Shocked(v) => v.reference_date(),
        }
    }
    fn index_level(&self, date: Date) -> Result<R, CurveError> {
        match self {
            InflationView::Piecewise(v) => v.index_level(date),
            InflationView::Shocked(v) => v.index_level(date),
        }
    }
    fn base_date(&self) -> Date {
        match self {
            InflationView::Piecewise(v) => v.base_date(),
            InflationView::Shocked(v) => v.base_date(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Inflation, InflationCurve, LevelInterpolation, PiecewiseInflation};
    use crate::curves::discount::CurveError;
    use crate::qad::{Adjoint, FirstOrderForward, SecondOrderForward, Tape};
    use crate::statics::daycounts::DayCountFraction;
    use jiff::civil::Date;

    const DC: DayCountFraction = DayCountFraction::Act365Fixed;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }
    fn nodes() -> Vec<(Date, f64)> {
        vec![
            (d(2026, 7, 1), 120.0),
            (d(2027, 7, 1), 124.8),
            (d(2031, 7, 1), 145.0),
        ]
    }
    fn curve(interp: LevelInterpolation) -> Inflation {
        Inflation::Piecewise(
            PiecewiseInflation::new(r(), &nodes(), interp, DC).expect("well formed"),
        )
    }

    #[test]
    fn a_nan_index_level_is_rejected_at_construction() {
        let err = PiecewiseInflation::new(
            r(),
            &[(d(2026, 7, 1), f64::NAN)],
            LevelInterpolation::Linear,
            DC,
        )
        .expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { at: Some(_), .. }));
    }

    /// The invariants shared with the other sets, through the one generic
    /// check.
    #[test]
    fn every_family_satisfies_the_shared_invariants() {
        for c in every_family() {
            crate::curves::family::assert_family_invariants(&c);
        }
    }

    /// Every family, so a new variant that is not exercised is visible.
    fn every_family() -> Vec<Inflation> {
        vec![
            curve(LevelInterpolation::Linear),
            curve(LevelInterpolation::LogLinear),
            Inflation::Piecewise(
                PiecewiseInflation::new(r(), &nodes(), LevelInterpolation::Linear, DC)
                    .expect("well formed")
                    .with_seasonality([
                        1.001, 0.999, 1.002, 1.000, 0.998, 1.003, 1.001, 0.999, 1.000, 1.002,
                        0.997, 1.001,
                    ]),
            ),
            shocked(0.001),
        ]
    }

    #[test]
    fn every_family_reproduces_its_nodes() {
        for c in every_family() {
            let v = c.view::<f64>();
            for (at, level) in nodes() {
                let got: f64 = v.index_level(at).expect("projects");
                // Seasonality scales the node, so compare the ratio's magnitude.
                assert!(
                    (got / level - 1.0).abs() < 5e-3,
                    "{c:?} at {at}: {got} vs {level}"
                );
            }
        }
    }

    #[test]
    fn every_family_serves_its_history() {
        // No unit anchor: a date before the reference is history, flat
        // before the first node like the tail beyond the last.
        for c in every_family() {
            let v = c.view::<f64>();
            let early: f64 = v.index_level(d(2025, 1, 1)).expect("history");
            let first: f64 = v.index_level(d(2026, 7, 1)).expect("first node");
            assert!(
                (early / first - 1.0).abs() < 5e-3,
                "{c:?}: {early} vs {first}"
            );
        }
        // And a node that itself precedes the reference is read back at its
        // level, with the interpolation running through it.
        let history = PiecewiseInflation::new(
            r(),
            &[(d(2025, 7, 1), 100.0), (d(2026, 7, 1), 120.0)],
            LevelInterpolation::Linear,
            DC,
        )
        .expect("well formed");
        let v = history.view::<f64>();
        assert_eq!(v.index_level(d(2025, 7, 1)).expect("history"), 100.0);
        let mid: f64 = v.index_level(d(2026, 1, 1)).expect("history");
        assert!(mid > 100.0 && mid < 120.0, "{mid}");
    }

    /// ACT/ACT counts a reversed pair as zero years, which would put every
    /// history node at `t = 0`: the first history node read back for the
    /// second, and the segment into the future starting from the wrong level.
    /// Signed years keep every node where its date is, on any day count.
    #[test]
    fn history_nodes_keep_their_place_on_act_act() {
        let reference = d(2026, 10, 1);
        let isda = DayCountFraction::ActActIsda;
        let c = PiecewiseInflation::new(
            reference,
            &[
                (d(2026, 6, 1), 300.0),
                (d(2026, 7, 1), 302.0),
                (d(2027, 7, 1), 310.0),
            ],
            LevelInterpolation::Linear,
            isda,
        )
        .expect("well formed");
        let v = c.view::<f64>();
        assert_eq!(v.index_level(d(2026, 6, 1)).expect("history"), 300.0);
        assert_eq!(v.index_level(d(2026, 7, 1)).expect("history"), 302.0);
        let behind = isda.year_fraction(d(2026, 7, 1), reference);
        let ahead = isda.year_fraction(reference, d(2027, 7, 1));
        let want = 302.0 + 8.0 * behind / (behind + ahead);
        let got: f64 = v.index_level(reference).expect("projects");
        assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    }

    #[test]
    fn values_are_bit_identical_across_modes_for_every_family() {
        let queries = [d(2026, 3, 1), d(2027, 1, 1), d(2029, 6, 1), d(2040, 1, 1)];
        for c in every_family() {
            for at in queries {
                let passive: f64 = c.view::<f64>().index_level(at).expect("projects");
                let mut tape = Tape::<f64>::empty();
                let reverse = {
                    let _rec = tape.record();
                    c.view::<Adjoint<f64>>()
                        .index_level(at)
                        .expect("projects")
                        .value()
                };
                let fwd1 = c
                    .view::<FirstOrderForward<f64>>()
                    .index_level(at)
                    .expect("projects")
                    .value();
                let fwd2 = c
                    .view::<SecondOrderForward<f64>>()
                    .index_level(at)
                    .expect("projects")
                    .value();
                for (mode, active) in [
                    ("reverse", reverse),
                    ("first_order_forward", fwd1),
                    ("second_order_forward", fwd2),
                ] {
                    assert_eq!(passive, active, "{c:?} at {at} disagreed with {mode}");
                }
            }
        }
    }

    // The two level spaces agree at nodes and differ between: a log-linear
    // midpoint is the geometric mean, a linear one the arithmetic mean.
    #[test]
    fn the_two_level_spaces_agree_at_nodes_and_differ_between() {
        let lin = curve(LevelInterpolation::Linear);
        let log = curve(LevelInterpolation::LogLinear);
        for (at, _) in nodes() {
            let a: f64 = lin.view::<f64>().index_level(at).expect("projects");
            let b: f64 = log.view::<f64>().index_level(at).expect("projects");
            assert!((a - b).abs() < 1e-12, "at {at}: {a} vs {b}");
        }
        let mid = d(2027, 1, 1);
        let a: f64 = lin.view::<f64>().index_level(mid).expect("projects");
        let b: f64 = log.view::<f64>().index_level(mid).expect("projects");
        assert!(
            b < a,
            "the geometric mean must sit below the arithmetic: {b} vs {a}"
        );
    }

    // Seasonality is the curve's, not the coupon's: it reshapes the level by
    // the query month's factor relative to the anchor's, and leaves the
    // interpolation alone.
    #[test]
    fn seasonality_reshapes_the_level_against_the_anchor_month() {
        let factors = [
            1.001, 0.999, 1.002, 1.000, 0.998, 1.003, 1.001, 0.999, 1.000, 1.002, 0.997, 1.001,
        ];
        let plain = PiecewiseInflation::new(r(), &nodes(), LevelInterpolation::Linear, DC)
            .expect("well formed");
        let seasonal = plain.clone().with_seasonality(factors);
        let anchor = usize::try_from(plain.node_dates()[0].month() - 1).expect("month index");
        for at in [d(2026, 8, 15), d(2027, 3, 2), d(2030, 11, 30)] {
            let base: f64 = plain.view::<f64>().index_level(at).expect("projects");
            let got: f64 = seasonal.view::<f64>().index_level(at).expect("projects");
            let expected = base * factors[usize::try_from(at.month() - 1).expect("month index")]
                / factors[anchor];
            assert!(
                (got - expected).abs() < 1e-12,
                "at {at}: {got} vs {expected}"
            );
        }
    }

    // The point of the normalisation: the level the curve is anchored to reads
    // back unchanged, so a curve built from a published print still reproduces
    // it once seasonality is attached.
    #[test]
    fn seasonality_leaves_the_anchor_where_it_was() {
        // Made-up factors with a winter high and a summer low.
        let factors = [
            1.003, 1.002, 1.000, 1.0005, 1.001, 0.999, 0.996, 0.995, 0.996, 1.0005, 1.0035, 1.004,
        ];
        let plain = PiecewiseInflation::new(r(), &nodes(), LevelInterpolation::Linear, DC)
            .expect("well formed");
        let seasonal = plain.clone().with_seasonality(factors);
        let anchor = plain.node_dates()[0];
        let before: f64 = plain.view::<f64>().index_level(anchor).expect("projects");
        let after: f64 = seasonal
            .view::<f64>()
            .index_level(anchor)
            .expect("projects");
        assert!(
            (after - before).abs() < 1e-12,
            "the anchor moved from {before} to {after}"
        );

        // Only the relative shape matters: scaling every factor changes
        // nothing anywhere, which is what makes this a reshaping.
        let doubled = factors.map(|f| f * 2.0);
        let scaled = plain.clone().with_seasonality(doubled);
        for at in [anchor, d(2027, 3, 2), d(2030, 11, 30)] {
            let a: f64 = seasonal.view::<f64>().index_level(at).expect("projects");
            let b: f64 = scaled.view::<f64>().index_level(at).expect("projects");
            assert!((a - b).abs() < 1e-12, "at {at}: {a} vs {b}");
        }
    }

    // Every node is a free parameter — there is no unit anchor to exclude.
    #[test]
    fn every_node_is_a_free_parameter() {
        let c = curve(LevelInterpolation::Linear);
        assert_eq!(c.parameter_count(), 3);
        assert_eq!(
            c.view_seeded::<FirstOrderForward<f64>>(3).err(),
            Some(CurveError::NoSuchParameter { index: 3, count: 3 })
        );
    }

    #[test]
    fn a_seeded_lift_matches_a_central_difference_for_every_parameter() {
        let at = d(2029, 6, 1);
        for interp in [LevelInterpolation::Linear, LevelInterpolation::LogLinear] {
            let base: Vec<f64> = nodes().iter().map(|(_, l)| *l).collect();
            let build = |p: &[f64]| -> Inflation {
                let ns: Vec<(Date, f64)> = nodes()
                    .iter()
                    .zip(p)
                    .map(|((dt, _), level)| (*dt, *level))
                    .collect();
                Inflation::Piecewise(
                    PiecewiseInflation::new(r(), &ns, interp, DC).expect("well formed"),
                )
            };
            let c = build(&base);
            for i in 0..base.len() {
                let derivative = c
                    .view_seeded::<FirstOrderForward<f64>>(i)
                    .expect("a parameter")
                    .index_level(at)
                    .expect("projects")
                    .first_derivative();
                let h = 1e-6 * base[i].abs();
                let moved = |sign: f64| -> f64 {
                    let mut p = base.clone();
                    p[i] += sign * h;
                    build(&p).view::<f64>().index_level(at).expect("projects")
                };
                let fd = (moved(1.0) - moved(-1.0)) / (2.0 * h);
                let rel = (derivative - fd).abs() / fd.abs().max(1e-6);
                assert!(rel < 1e-5, "{interp:?} parameter {i}: {derivative} vs {fd}");
            }
        }
    }

    // The inflation family, behind a trait object like every other, stated as a
    // test.
    #[test]
    fn every_family_resolves_behind_one_trait_object_in_every_mode() {
        fn through<R: crate::core::scalar::Scalar>(c: &Inflation, at: Date) -> R {
            let view = c.view::<R>();
            let object: &dyn InflationCurve<R> = &view;
            object.index_level(at).expect("projects")
        }
        let at = d(2029, 6, 1);
        for c in every_family() {
            let passive: f64 = through::<f64>(&c, at);
            let mut tape = Tape::<f64>::empty();
            let active = {
                let _rec = tape.record();
                through::<Adjoint<f64>>(&c, at).value()
            };
            assert_eq!(passive, active, "{c:?}");
            assert_eq!(
                passive,
                through::<FirstOrderForward<f64>>(&c, at).value(),
                "{c:?}"
            );
        }
    }

    // --- the shock ----------------------------------------------------------

    use super::ShockedInflation;

    /// The zero inflation rate a curve implies at `date`, annually compounded
    /// from its first node: `(I(T)/I(base))^(1/t) − 1`.
    fn zero_rate(c: &Inflation, date: Date) -> f64 {
        let v = c.view::<f64>();
        let base = c.base_date();
        let t = DC.year_fraction(base, date);
        (v.index_level(date).expect("projects") / v.index_level(base).expect("projects"))
            .powf(1.0 / t)
            - 1.0
    }

    fn shocked(shift: f64) -> Inflation {
        Inflation::Shocked(ShockedInflation::parallel(
            curve(LevelInterpolation::LogLinear),
            shift,
            "breakeven",
        ))
    }

    #[test]
    fn a_parallel_shock_moves_the_zero_inflation_rate_by_its_amount() {
        let base = curve(LevelInterpolation::LogLinear);
        let up = shocked(0.0010);
        for at in [
            d(2026, 12, 1),
            d(2027, 7, 1),
            d(2029, 3, 15),
            d(2031, 7, 1),
            d(2035, 1, 1),
        ] {
            let moved = zero_rate(&up, at) - zero_rate(&base, at);
            assert!((moved - 0.0010).abs() < 1e-12, "{at}: {moved}");
        }
    }

    #[test]
    fn history_does_not_move_and_a_zero_shock_is_the_identity() {
        let base = curve(LevelInterpolation::Linear)
            .view::<f64>()
            .index_level(d(2026, 7, 1));
        let up = shocked(0.05);
        for at in [d(2025, 1, 1), d(2026, 7, 1)] {
            assert_eq!(
                up.view::<f64>().index_level(at),
                curve(LevelInterpolation::LogLinear)
                    .view::<f64>()
                    .index_level(at)
            );
        }
        assert_eq!(base.expect("projects"), 120.0);
        let flat = shocked(0.0);
        let plain = curve(LevelInterpolation::LogLinear);
        for at in [d(2027, 7, 1), d(2033, 1, 1)] {
            let a: f64 = flat.view::<f64>().index_level(at).expect("projects");
            let b: f64 = plain.view::<f64>().index_level(at).expect("projects");
            assert!(((a - b) / b).abs() < 1e-12, "{a} vs {b}");
        }
    }

    #[test]
    fn a_dated_shock_is_linear_between_its_knots_and_flat_beyond() {
        let base = curve(LevelInterpolation::LogLinear);
        let knots = [(d(2027, 7, 1), 0.0), (d(2031, 7, 1), 0.0040)];
        let tilted = Inflation::Shocked(
            ShockedInflation::dated(base.clone(), &knots, "steepener").expect("well formed"),
        );
        let move_at = |at| zero_rate(&tilted, at) - zero_rate(&base, at);
        assert!(move_at(d(2027, 1, 1)).abs() < 1e-12);
        assert!((move_at(d(2034, 1, 1)) - 0.0040).abs() < 1e-12);
        let mid = d(2029, 7, 1);
        let w = f64::from((mid - d(2027, 7, 1)).get_days())
            / f64::from((d(2031, 7, 1) - d(2027, 7, 1)).get_days());
        assert!((move_at(mid) - 0.0040 * w).abs() < 1e-12);
        assert!(ShockedInflation::dated(base.clone(), &[], "x").is_err());
        assert!(ShockedInflation::dated(base, &[knots[1], knots[0]], "x").is_err());
    }

    #[test]
    fn a_shock_owns_no_parameters_and_every_mode_agrees() {
        let up = shocked(0.0010);
        crate::curves::family::assert_family_invariants(&up);
        assert!(crate::curves::family::Family::parameters(&up).is_empty());
        let at = d(2029, 6, 1);
        let passive: f64 = up.view::<f64>().index_level(at).expect("projects");
        assert_eq!(
            passive,
            up.view::<FirstOrderForward<f64>>()
                .index_level(at)
                .expect("projects")
                .value()
        );
        let mut tape = Tape::<f64>::empty();
        let active = {
            let _rec = tape.record();
            up.view::<Adjoint<f64>>()
                .index_level(at)
                .expect("projects")
                .value()
        };
        assert_eq!(passive, active);
    }

    #[test]
    fn a_shock_below_minus_one_hundred_percent_refuses() {
        let crash = shocked(-2.0);
        assert!(matches!(
            crash.view::<f64>().index_level(d(2030, 1, 1)),
            Err(CurveError::Malformed(_))
        ));
    }
}
