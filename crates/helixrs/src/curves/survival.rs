//! Credit term structures: survival probability and hazard rate.
//!
//! A **separate** closed set from the discount families, and deliberately so.
//! The vocabulary here is survival probability and hazard rate, not discount
//! factor and zero rate; sharing one enum would mean one of the two carrying
//! methods it cannot answer. Everything else is the same discipline as the
//! discount side — storage holds `f64` and no AD state, a lift produces a mode
//! view that borrows it, and the evaluation trait says only what a curve *is*.
//!
//! Each family carries its own day count. That is not dead configuration: a
//! hazard rate is quoted under a convention, and ISDA names ACT/365F for the
//! integration specifically, so the curve has to know which one it means.

use jiff::civil::Date;

use super::discount::{
    CurveError, Seedable, lift_seeded, locate_segment, require_finite, take_params, take_seed,
    year_fraction_fast, year_fraction_under,
};
use crate::core::scalar::Scalar;
use crate::curves::closed_set;
use crate::curves::family::{Family, ParameterLabel};
use crate::statics::daycounts::DayCountFraction;

/// What a credit pricer sees. Two questions, one mode, no AD vocabulary.
///
/// [`default_probability`](Self::default_probability) and
/// [`default_density`](Self::default_density) are derived rather than required:
/// they are restatements of the two primitives, and a family that could answer
/// them differently would be answering a different question.
pub trait SurvivalProbability<R: Scalar> {
    /// The date at which the survival probability is 1.
    fn reference_date(&self) -> Date;

    /// The survival probability `S(t) = P(τ > t)`.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn survival_probability(&self, date: Date) -> Result<R, CurveError>;

    /// The log survival `ln S(t) = −∫h` — the composition seam on the credit
    /// side. A shocked curve adds to it and exponentiates once; the families
    /// answer it from what they store rather than `ln` an `exp`.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.survival_probability(date)?.ln())
    }

    /// The survival probability at the proleptic-Gregorian day number
    /// `ordinal` — the credit side of
    /// [`YieldCurve::discount_at_ordinal`](super::discount::YieldCurve::discount_at_ordinal).
    /// A family whose day count is actual days over a constant answers it by
    /// integer subtraction; the default converts back to a date.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `ordinal` precedes the reference
    /// date's, exactly as the date query reports it.
    fn survival_probability_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.survival_probability(super::discount::date_of_ordinal(ordinal))
    }

    /// The log survival at `ordinal`; see
    /// [`survival_probability_at_ordinal`](Self::survival_probability_at_ordinal).
    ///
    /// # Errors
    /// As [`survival_probability_at_ordinal`](Self::survival_probability_at_ordinal).
    fn log_survival_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.log_survival(super::discount::date_of_ordinal(ordinal))
    }

    /// The instantaneous hazard rate `h(t) = −d/dt ln S(t)`.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError>;

    /// The default probability `P(t) = 1 − S(t)`.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn default_probability(&self, date: Date) -> Result<R, CurveError> {
        Ok(R::multiplicative_identity() - self.survival_probability(date)?)
    }

    /// The default density `f(t) = h(t)·S(t)`.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn default_density(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.hazard_rate(date)? * self.survival_probability(date)?)
    }
}

// --- FlatHazard --------------------------------------------------------------

/// A constant-hazard curve: `S(t) = exp(−h·τ)`, `h(t) = h`.
///
/// The single-parameter credit curve, and the credit analogue of a flat discount
/// curve — except that the hazard *is* a free parameter here, where a flat
/// discount curve's rate is exogenous. A one-name curve quoted off a single
/// spread is calibrated to that spread, so it carries risk on it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FlatHazard {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    hazard: f64,
    day_count: DayCountFraction,
    /// `reference_date` as a day number, and the divisor an ordinal query
    /// measures time with when the day count admits one.
    reference_ordinal: i32,
    fast_basis: Option<f64>,
}

impl FlatHazard {
    /// A flat-hazard curve with constant hazard `hazard` under `day_count`.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the hazard is negative — a negative hazard
    /// is a survival probability that rises with time.
    pub fn new(
        reference_date: Date,
        hazard: f64,
        day_count: DayCountFraction,
    ) -> Result<Self, CurveError> {
        crate::curves::discount::validate_time_axis(day_count)?;
        require_finite(hazard, "hazard rate", None)?;
        if hazard < 0.0 {
            return Err(CurveError::Malformed("a hazard rate must be non-negative"));
        }
        Ok(Self {
            reference_date,
            hazard,
            day_count,
            reference_ordinal: crate::dates::ordinal(reference_date),
            fast_basis: day_count.actual_basis(),
        })
    }

    /// The free parameter — the hazard.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        std::slice::from_ref(&self.hazard)
    }

    /// The convention the hazard is quoted and integrated under.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.day_count
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FlatHazardView<'_, R> {
        FlatHazardView {
            data: self,
            hazard: R::from(self.hazard),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> FlatHazardView<'a, R> {
        let hazard = take_params(rest, 1)[0];
        FlatHazardView { data: self, hazard }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> FlatHazardView<'_, R> {
        let hazard = match take_seed(seed, 1) {
            Some(_) => R::seed(self.hazard),
            None => R::from(self.hazard),
        };
        FlatHazardView { data: self, hazard }
    }
}

/// [`FlatHazard`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct FlatHazardView<'a, R: Scalar> {
    data: &'a FlatHazard,
    hazard: R,
}

impl<R: Scalar> SurvivalProbability<R> for FlatHazardView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok((-self.hazard * tau).exponential())
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok(-self.hazard * tau)
    }
    fn survival_probability_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.log_survival_at_ordinal(ordinal)?.exponential())
    }
    fn log_survival_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        let d = self.data;
        let tau = match d.fast_basis {
            Some(basis) => {
                year_fraction_fast(d.reference_date, d.reference_ordinal, ordinal, basis)?
            }
            None => year_fraction_under(
                d.day_count,
                d.reference_date,
                super::discount::date_of_ordinal(ordinal),
            )?,
        };
        Ok(-self.hazard * tau)
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        // Queried for the error, not the value: a hazard before the reference
        // date is as much a caller error here as a discount factor is there.
        year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok(self.hazard)
    }
}

// --- IsdaSurvival ------------------------------------------------------------

/// The ISDA-standard piecewise-flat-hazard curve — what a CDS bootstrap returns.
///
/// `hazards[i]` is the constant hazard over the half-open segment
/// `(previous pillar, pillar_dates[i]]`, the first running from the reference
/// date. The hazard query is right-closed at a pillar by ISDA convention, and
/// past the last pillar the final segment's hazard extends rather than the
/// survival probability going flat — a flat `S` past the last quoted tenor would
/// assert the entity cannot default there, which no quote supports.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IsdaSurvival {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pillar_dates: Vec<Date>,
    /// The free parameters: one constant hazard per segment.
    hazards: Vec<f64>,
    day_count: DayCountFraction,
    /// Each segment's year fraction under `day_count`, from the previous
    /// pillar (or the reference date) to its own — the passive weights a
    /// cumulative-hazard query fuses over, computed once here so a query is a
    /// segment locate plus one partial period rather than a walk of the
    /// convention over every pillar behind it.
    seg_tau: Vec<f64>,
    /// The reference date and pillar dates as day numbers, and the divisor
    /// an ordinal query measures the open segment with when the day count
    /// admits one — `None` routes the ordinal query through the date path.
    reference_ordinal: i32,
    pillar_ordinals: Vec<i32>,
    fast_basis: Option<f64>,
    // Derived from the stored hazards. Keep the wire format unchanged.
    #[cfg_attr(feature = "serde", serde(skip))]
    prefix: std::sync::OnceLock<Vec<f64>>,
}

impl PartialEq for IsdaSurvival {
    fn eq(&self, other: &Self) -> bool {
        self.reference_date == other.reference_date
            && self.pillar_dates == other.pillar_dates
            && self.hazards == other.hazards
            && self.day_count == other.day_count
    }
}

fn hazard_prefix<R: Scalar>(weights: &[f64], hazards: &[R], out: &mut [R]) {
    let mut sum = R::additive_identity();
    out[0] = sum;
    for ((slot, &tau), &hazard) in out[1..].iter_mut().zip(weights).zip(hazards) {
        sum = sum + hazard * tau;
        *slot = sum;
    }
}

impl IsdaSurvival {
    /// A curve from `(pillar date, segment hazard)` pairs.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are no segments, if the pillar dates
    /// do not strictly increase from the reference date, or if a hazard is
    /// negative.
    pub fn new(
        reference_date: Date,
        segments: &[(Date, f64)],
        day_count: DayCountFraction,
    ) -> Result<Self, CurveError> {
        crate::curves::discount::validate_time_axis(day_count)?;
        if segments.is_empty() {
            return Err(CurveError::Malformed(
                "a survival curve needs at least one segment",
            ));
        }
        let mut prev = reference_date;
        for (d, h) in segments {
            if *d <= prev {
                return Err(CurveError::Malformed(
                    "pillar dates must strictly increase from the reference date",
                ));
            }
            require_finite(*h, "hazard rate", Some(*d))?;
            if *h < 0.0 {
                return Err(CurveError::Malformed("a hazard rate must be non-negative"));
            }
            prev = *d;
        }
        Ok(Self {
            reference_date,
            pillar_dates: segments.iter().map(|(d, _)| *d).collect(),
            hazards: segments.iter().map(|(_, h)| *h).collect(),
            day_count,
            reference_ordinal: crate::dates::ordinal(reference_date),
            pillar_ordinals: segments
                .iter()
                .map(|(d, _)| crate::dates::ordinal(*d))
                .collect(),
            fast_basis: day_count.actual_basis(),
            prefix: std::sync::OnceLock::new(),
            seg_tau: {
                let mut prev = reference_date;
                let mut out = Vec::with_capacity(segments.len());
                for (d, _) in segments {
                    out.push(year_fraction_under(day_count, prev, *d)?);
                    prev = *d;
                }
                out
            },
        })
    }

    /// The pillar dates, in order.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        &self.pillar_dates
    }

    /// The free parameters — the segment hazards.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.hazards
    }

    /// The convention the hazards are integrated under.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.day_count
    }

    fn stored_prefix<R: Scalar>(&self) -> &[R] {
        // Only the passive mode borrows the stored values. Active modes
        // need their own prefix or the fused weighted sum.
        if std::any::TypeId::of::<R>() != std::any::TypeId::of::<f64>() {
            return &[];
        }
        let sums = self.prefix.get_or_init(|| {
            let mut out = vec![0.; self.hazards.len() + 1];
            hazard_prefix(&self.seg_tau, &self.hazards, &mut out);
            out
        });
        match R::lift(sums) {
            std::borrow::Cow::Borrowed(slice) => slice,
            std::borrow::Cow::Owned(_) => unreachable!("f64 borrows stored parameters"),
        }
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> IsdaSurvivalView<'_, R> {
        IsdaSurvivalView {
            data: self,
            params: R::lift(&self.hazards),
            prefix: self.stored_prefix(),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> IsdaSurvivalView<'a, R> {
        let params = take_params(rest, self.hazards.len());
        // Market views may substitute bumped values. Equal primal values alone
        // are insufficient in active modes, which also carry derivative seeds.
        let prefix = if std::any::TypeId::of::<R>() == std::any::TypeId::of::<f64>()
            && params
                .iter()
                .zip(&self.hazards)
                .all(|(p, h)| p.value().to_bits() == h.to_bits())
        {
            self.stored_prefix()
        } else {
            &[]
        };
        IsdaSurvivalView {
            data: self,
            params: std::borrow::Cow::Borrowed(params),
            prefix,
        }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> IsdaSurvivalView<'_, R> {
        let local = take_seed(seed, self.hazards.len());
        IsdaSurvivalView {
            data: self,
            params: lift_seeded(&self.hazards, local),
            prefix: &[],
        }
    }

    /// The segment a date falls in, right-closed at a pillar, clamped past the
    /// last.
    fn segment_index(&self, date: Date) -> usize {
        match self.pillar_dates.binary_search(&date) {
            Ok(i) => i,
            Err(i) => i.min(self.pillar_dates.len() - 1),
        }
    }
}

/// [`IsdaSurvival`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct IsdaSurvivalView<'a, R: Scalar> {
    data: &'a IsdaSurvival,
    params: std::borrow::Cow<'a, [R]>,
    prefix: &'a [R],
}

impl<'a, R: Scalar> IsdaSurvivalView<'a, R> {
    pub(crate) fn prepare_prefix(&mut self, scratch: &'a mut [R]) {
        hazard_prefix(&self.data.seg_tau, &self.params, scratch);
        self.prefix = scratch;
    }

    #[inline]
    fn completed(&self, n: usize) -> R {
        if let Some(&integral) = self.prefix.get(n) {
            integral
        } else if n == 0 {
            R::additive_identity()
        } else {
            R::weighted_accumulate(&self.data.seg_tau[..n], &self.params[..n])
        }
    }

    /// This mode's parameters — the segment hazards.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The cumulative hazard `∫h` from the reference date to `date`.
    fn cumulative_hazard(&self, date: Date) -> Result<R, CurveError> {
        let d = self.data;
        let n = d.hazards.len();
        let params = self.params.as_ref();
        let full = d.pillar_dates.partition_point(|p| *p <= date);
        let (prefix, open, prev) = if full == n {
            // At or past the last pillar: the final segment's hazard extends.
            (n, n - 1, d.pillar_dates[n - 1])
        } else if full == 0 {
            (0, 0, d.reference_date)
        } else {
            (full, full, d.pillar_dates[full - 1])
        };
        let partial = year_fraction_under(d.day_count, prev, date)?;
        Ok(self.completed(prefix) + params[open] * partial)
    }

    /// [`cumulative_hazard`](Self::cumulative_hazard) by day ordinal: the
    /// same prefix sum, the segment located over the stored ordinals, and the
    /// open segment measured by integer subtraction under a fast basis — or
    /// through the date path under any other convention.
    fn cumulative_hazard_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        let d = self.data;
        let Some(basis) = d.fast_basis else {
            return self.cumulative_hazard(super::discount::date_of_ordinal(ordinal));
        };
        let n = d.hazards.len();
        let params = self.params.as_ref();
        let full = d.pillar_ordinals.partition_point(|p| *p <= ordinal);
        let (prefix, open, prev, prev_ordinal) = if full == n {
            (n, n - 1, d.pillar_dates[n - 1], d.pillar_ordinals[n - 1])
        } else if full == 0 {
            (0, 0, d.reference_date, d.reference_ordinal)
        } else {
            (
                full,
                full,
                d.pillar_dates[full - 1],
                d.pillar_ordinals[full - 1],
            )
        };
        let partial = year_fraction_fast(prev, prev_ordinal, ordinal, basis)?;
        Ok(self.completed(prefix) + params[open] * partial)
    }
}

impl<R: Scalar> SurvivalProbability<R> for IsdaSurvivalView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        Ok((-self.cumulative_hazard(date)?).exponential())
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        Ok(-self.cumulative_hazard(date)?)
    }
    fn survival_probability_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok((-self.cumulative_hazard_at_ordinal(ordinal)?).exponential())
    }
    fn log_survival_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(-self.cumulative_hazard_at_ordinal(ordinal)?)
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok(self.params.as_ref()[self.data.segment_index(date)])
    }
}

// --- PiecewiseSurvival -------------------------------------------------------

/// A survival curve stored as log-survival at dated pillars — the credit
/// analogue of the piecewise discount curve, and interchangeable with
/// [`IsdaSurvival`] behind the evaluation trait.
///
/// The anchor (`τ = 0`, `ln S = 0`) is implicit rather than stored, for the same
/// reason the discount curve's is: it is not a free parameter, and storing it
/// would put a permanently-zero row in every risk ladder. Past the last pillar
/// the final segment's constant forward hazard continues, which is what keeps
/// this family agreeing with [`IsdaSurvival`] in the tail.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PiecewiseSurvival {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    dates: Vec<Date>,
    taus: Vec<f64>,
    /// The free parameters: `ln S` at each pillar.
    log_survival: Vec<f64>,
    day_count: DayCountFraction,
}

impl PiecewiseSurvival {
    /// A curve from `(pillar date, survival probability)` pairs.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are no pillars, if the dates do not
    /// strictly increase from the reference date, or if a survival probability
    /// is outside `(0, 1]`.
    pub fn new(
        reference_date: Date,
        pillars: &[(Date, f64)],
        day_count: DayCountFraction,
    ) -> Result<Self, CurveError> {
        crate::curves::discount::validate_time_axis(day_count)?;
        if pillars.is_empty() {
            return Err(CurveError::Malformed(
                "a survival curve needs at least one pillar",
            ));
        }
        let mut prev = reference_date;
        for (d, s) in pillars {
            if *d <= prev {
                return Err(CurveError::Malformed(
                    "pillar dates must strictly increase from the reference date",
                ));
            }
            require_finite(*s, "survival probability", Some(*d))?;
            if *s <= 0.0 || *s > 1.0 {
                return Err(CurveError::Malformed(
                    "a survival probability must lie in (0, 1]",
                ));
            }
            prev = *d;
        }
        Ok(Self {
            reference_date,
            dates: pillars.iter().map(|(d, _)| *d).collect(),
            taus: pillars
                .iter()
                .map(|(d, _)| year_fraction_under(day_count, reference_date, *d).unwrap_or(0.0))
                .collect(),
            log_survival: pillars.iter().map(|(_, s)| s.ln()).collect(),
            day_count,
        })
    }

    /// The pillar dates, in order.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        &self.dates
    }

    /// The free parameters — log survival at each pillar.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.log_survival
    }

    /// The convention the pillars are dated under.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.day_count
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> PiecewiseSurvivalView<'_, R> {
        PiecewiseSurvivalView {
            data: self,
            params: R::lift(&self.log_survival),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> PiecewiseSurvivalView<'a, R> {
        PiecewiseSurvivalView {
            data: self,
            params: std::borrow::Cow::Borrowed(take_params(rest, self.log_survival.len())),
        }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> PiecewiseSurvivalView<'_, R> {
        let local = take_seed(seed, self.log_survival.len());
        PiecewiseSurvivalView {
            data: self,
            params: lift_seeded(&self.log_survival, local),
        }
    }
}

/// [`PiecewiseSurvival`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct PiecewiseSurvivalView<'a, R: Scalar> {
    data: &'a PiecewiseSurvival,
    params: std::borrow::Cow<'a, [R]>,
}

impl<R: Scalar> PiecewiseSurvivalView<'_, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The pillar to the left of index `hi`, with the implicit anchor standing
    /// in at the left end.
    fn left_of(&self, hi: usize) -> (f64, R) {
        if hi == 0 {
            (0.0, R::additive_identity())
        } else {
            (self.data.taus[hi - 1], self.params.as_ref()[hi - 1])
        }
    }

    /// The constant forward hazard of the segment ending at pillar `hi`.
    fn segment_hazard(&self, hi: usize) -> R {
        let (t0, g0) = self.left_of(hi);
        let t1 = self.data.taus[hi];
        let g1 = self.params.as_ref()[hi];
        if (t1 - t0).abs() < f64::EPSILON {
            return R::additive_identity();
        }
        (g0 - g1) / (t1 - t0)
    }

    /// `ln S` at `tau`: linear between pillars, and past the last pillar the
    /// final segment's hazard continues.
    fn log_survival_at(&self, tau: f64) -> R {
        let taus = &self.data.taus;
        let n = taus.len();
        if tau > taus[n - 1] {
            let hazard = self.segment_hazard(n - 1);
            let last = self.params.as_ref()[n - 1];
            return last - hazard * (tau - taus[n - 1]);
        }
        let hi = locate_segment(taus, tau, n - 1);
        let (t0, g0) = self.left_of(hi);
        let (t1, g1) = (taus[hi], self.params.as_ref()[hi]);
        if (t1 - t0).abs() < f64::EPSILON {
            return g1;
        }
        let w = (tau - t0) / (t1 - t0);
        g0 + (g1 - g0) * w
    }
}

impl<R: Scalar> SurvivalProbability<R> for PiecewiseSurvivalView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok(self.log_survival_at(tau).exponential())
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok(self.log_survival_at(tau))
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        let taus = &self.data.taus;
        let n = taus.len();
        // Past the last pillar the final segment's hazard extends, which is what
        // makes this family agree with `IsdaSurvival` in the tail.
        let hi = locate_segment(taus, tau, n - 1);
        Ok(self.segment_hazard(hi))
    }
}

// --- DensitySurvival ---------------------------------------------------------

/// A survival curve stated by its **default density**, `f(t) = −dS/dt`.
///
/// The density is linear between nodes, the first node at the reference
/// date, and flat past the last; `S(t) = 1 − ∫₀ᵗ f` is integrated exactly
/// (the trapezoid of a linear segment), and the hazard is `f/S`. The
/// densities are the free parameters, and `S` is affine in them, so the
/// adjoint is exact. A density flat past the last node keeps `S` falling
/// linearly; a query where it would reach zero is refused.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DensitySurvival {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    dates: Vec<Date>,
    taus: Vec<f64>,
    /// The free parameters: the default density at each node — or, for a
    /// flat-first curve, at each node after the reference date.
    densities: Vec<f64>,
    /// Whether the reference node reads the first pillar's density rather
    /// than holding its own, so that a calibrated curve carries one
    /// free parameter per calibration instrument.
    flat_first: bool,
    day_count: DayCountFraction,
}

impl DensitySurvival {
    /// A curve from `(date, density)` nodes, the first on the reference
    /// date.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are fewer than two nodes, the first
    /// is not on the reference date, the dates do not strictly increase, a
    /// density is negative or not finite, or the densities exhaust survival
    /// by the last node.
    pub fn new(
        reference_date: Date,
        nodes: &[(Date, f64)],
        day_count: DayCountFraction,
    ) -> Result<Self, CurveError> {
        crate::curves::discount::validate_time_axis(day_count)?;
        if nodes.len() < 2 {
            return Err(CurveError::Malformed(
                "a density curve needs a node at the reference date and one after it",
            ));
        }
        if nodes[0].0 != reference_date {
            return Err(CurveError::Malformed(
                "a density curve's first node is its reference date",
            ));
        }
        for pair in nodes.windows(2) {
            if pair[1].0 <= pair[0].0 {
                return Err(CurveError::Malformed(
                    "node dates must strictly increase from the reference date",
                ));
            }
        }
        for (d, f) in nodes {
            require_finite(*f, "default density", Some(*d))?;
            if *f < 0.0 {
                return Err(CurveError::Malformed(
                    "a default density must be non-negative",
                ));
            }
        }
        let curve = Self {
            reference_date,
            dates: nodes.iter().map(|(d, _)| *d).collect(),
            taus: nodes
                .iter()
                .map(|(d, _)| year_fraction_under(day_count, reference_date, *d).unwrap_or(0.0))
                .collect(),
            densities: nodes.iter().map(|(_, f)| *f).collect(),
            flat_first: false,
            day_count,
        };
        curve.check_survival(&curve.densities)?;
        Ok(curve)
    }

    /// A curve from `(date, density)` pillars after the reference date, the
    /// density at the reference date **being** the first pillar's: one free
    /// parameter per pillar, the first segment flat whatever the parameters.
    ///
    /// # Errors
    /// As [`new`](Self::new), on the nodes the pillars imply.
    pub(crate) fn flat_first(
        reference_date: Date,
        pillars: &[(Date, f64)],
        day_count: DayCountFraction,
    ) -> Result<Self, CurveError> {
        crate::curves::discount::validate_time_axis(day_count)?;
        let Some(first) = pillars.first() else {
            return Err(CurveError::Malformed(
                "a density curve needs a node at the reference date and one after it",
            ));
        };
        let nodes: Vec<(Date, f64)> = std::iter::once((reference_date, first.1))
            .chain(pillars.iter().copied())
            .collect();
        let mut curve = Self::new(reference_date, &nodes, day_count)?;
        curve.densities.remove(0);
        curve.flat_first = true;
        Ok(curve)
    }

    /// Check the integrated mass on the same dates for each calibration seed.
    pub(crate) fn check_survival(&self, densities: &[f64]) -> Result<(), CurveError> {
        let last = self.taus[self.taus.len() - 1];
        let view = DensitySurvivalView {
            data: self,
            params: std::borrow::Cow::Borrowed(densities),
        };
        if view.defaulted_by(last) >= 1.0 {
            return Err(CurveError::Malformed(
                "the densities exhaust survival by the last node",
            ));
        }
        Ok(())
    }

    /// The date each free parameter is the density of — every node's, or,
    /// for a flat-first curve, every node's after the reference date, the
    /// first of them also carrying the reference date's.
    #[must_use]
    pub fn parameter_dates(&self) -> &[Date] {
        &self.dates[usize::from(self.flat_first)..]
    }

    /// The year fraction of each parameter's date, as
    /// [`parameter_dates`](Self::parameter_dates).
    pub(crate) fn parameter_taus(&self) -> &[f64] {
        &self.taus[usize::from(self.flat_first)..]
    }

    /// The node dates, the reference date first.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        &self.dates
    }

    /// The free parameters — the density at each node, or at each node
    /// after the reference date for a flat-first curve.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.densities
    }

    /// The convention the nodes are dated under.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.day_count
    }

    /// This curve lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> DensitySurvivalView<'_, R> {
        DensitySurvivalView {
            data: self,
            params: R::lift(&self.densities),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> DensitySurvivalView<'a, R> {
        DensitySurvivalView {
            data: self,
            params: std::borrow::Cow::Borrowed(take_params(rest, self.densities.len())),
        }
    }

    /// One step of the seeded walk. See
    /// [`take_seed`](super::discount::take_seed).
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> DensitySurvivalView<'_, R> {
        let local = take_seed(seed, self.densities.len());
        DensitySurvivalView {
            data: self,
            params: lift_seeded(&self.densities, local),
        }
    }
}

/// [`DensitySurvival`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct DensitySurvivalView<'a, R: Scalar> {
    data: &'a DensitySurvival,
    params: std::borrow::Cow<'a, [R]>,
}

impl<R: Scalar> DensitySurvivalView<'_, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The density at node `k`: its own parameter, or — the reference node
    /// of a flat-first curve — the first pillar's.
    fn node(&self, k: usize) -> R {
        let shift = usize::from(self.data.flat_first);
        self.params.as_ref()[k.saturating_sub(shift)]
    }

    /// The density at `tau`: linear between nodes, flat past the last.
    fn density_at(&self, tau: f64) -> R {
        let taus = &self.data.taus;
        let n = taus.len();
        if tau >= taus[n - 1] {
            return self.node(n - 1);
        }
        let hi = locate_segment(taus, tau, n - 1).max(1);
        let (t0, t1) = (taus[hi - 1], taus[hi]);
        let w = (tau - t0) / (t1 - t0);
        self.node(hi - 1) + (self.node(hi) - self.node(hi - 1)) * w
    }

    /// `∫₀^tau f`: whole segments by the trapezoid, the part segment to
    /// `tau` likewise, and the flat tail past the last node.
    fn defaulted_by(&self, tau: f64) -> R {
        let taus = &self.data.taus;
        let f = |k: usize| self.node(k);
        let n = taus.len();
        let mut total = R::additive_identity();
        for i in 1..n {
            let (t0, t1) = (taus[i - 1], taus[i]);
            if tau <= t0 {
                return total;
            }
            if tau < t1 {
                return total + (f(i - 1) + self.density_at(tau)) * ((tau - t0) * 0.5);
            }
            total = total + (f(i - 1) + f(i)) * ((t1 - t0) * 0.5);
        }
        total + f(n - 1) * (tau - taus[n - 1])
    }

    fn survival_at(&self, tau: f64) -> Result<R, CurveError> {
        let survival = -self.defaulted_by(tau) + 1.0;
        if survival.value() <= 0.0 {
            return Err(CurveError::Malformed(
                "the density curve's survival is exhausted by this date",
            ));
        }
        Ok(survival)
    }
}

impl<R: Scalar> SurvivalProbability<R> for DensitySurvivalView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        self.survival_at(tau)
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.survival_probability(date)?.ln())
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok(self.density_at(tau) / self.survival_at(tau)?)
    }
    fn default_density(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.data.day_count, self.data.reference_date, date)?;
        Ok(self.density_at(tau))
    }
}

// --- ShockedSurvival ---------------------------------------------------------

/// A base credit curve under a named parallel hazard shock: `h(t) + Δ`, and so
/// `S(t)·exp(−Δ·τ)`.
///
/// The shift is stated data carrying a label, not a free parameter — the same
/// rule the discount side's shock follows, and for the same reason: a scenario
/// is what a report keys a row by, not something a solve moves.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShockedSurvival {
    base: Box<Survival>,
    shift: f64,
    label: String,
}

impl ShockedSurvival {
    /// `base` with every hazard shifted by `shift`, reported under `label`.
    ///
    /// The shock measures time under the **base's own day count** — carrying a
    /// second convention here would let `S`, `h` and the density disagree with
    /// each other, since `hazard_rate` reports `h + Δ` on the base's measure.
    #[must_use]
    pub fn parallel(base: Survival, shift: f64, label: impl Into<String>) -> Self {
        Self {
            base: Box::new(base),
            shift,
            label: label.into(),
        }
    }

    /// The unshocked curve.
    #[must_use]
    pub fn base(&self) -> &Survival {
        &self.base
    }

    /// This transform lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> ShockedSurvivalView<'_, R> {
        ShockedSurvivalView {
            data: self,
            base: Box::new(self.base.view::<R>()),
            shift: R::from(self.shift),
        }
    }

    /// One step of a substituted walk. See
    /// [`take_params`](super::discount::take_params).
    ///
    /// Reaches the base only, for the same reason the seeded walk does.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> ShockedSurvivalView<'a, R> {
        ShockedSurvivalView {
            data: self,
            base: Box::new(self.base.view_with_slice(rest)),
            shift: R::from(self.shift),
        }
    }

    /// One step of the seeded walk. The seed reaches the base only; see
    /// [`ShockedSurvival`]'s note on why the shift is not a parameter.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> ShockedSurvivalView<'_, R> {
        ShockedSurvivalView {
            data: self,
            base: Box::new(self.base.view_seeding(seed)),
            shift: R::from(self.shift),
        }
    }
}

/// [`ShockedSurvival`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct ShockedSurvivalView<'a, R: Scalar> {
    data: &'a ShockedSurvival,
    base: Box<SurvivalView<'a, R>>,
    shift: R,
}

impl<R: Scalar> ShockedSurvivalView<'_, R> {
    /// The name a scenario report keys this perturbation by.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.data.label
    }
}

impl<R: Scalar> SurvivalProbability<R> for ShockedSurvivalView<'_, R> {
    fn reference_date(&self) -> Date {
        self.base.reference_date()
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_survival(date)?.exponential())
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        // The base's own measure, so `−d ln S/dτ` restates `hazard_rate`
        // exactly: a second convention here would make the two disagree. In
        // log space the shock is an addition, and one exponentiation serves.
        let tau = year_fraction_under(self.data.base.day_count(), self.reference_date(), date)?;
        Ok(self.base.log_survival(date)? - self.shift * tau)
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.base.hazard_rate(date)? + self.shift)
    }
}

// --- ScaledSurvival ----------------------------------------------------------

/// A base credit curve whose hazard is multiplied by a piecewise-constant
/// term structure: `β_k` on the segment ending at the k-th scaling pillar
/// (right-closed, as the ISDA family's segments are), the last `β` past it.
///
/// `ln S'(t) = Σ_k β_k·(ln S(t∧p_k) − ln S(t∧p_{k−1}))`, exact on any base.
/// It is how an index's skew adjustment moves every constituent in
/// proportion to its own hazard. The factors are stated data, as a shock's
/// shift is: a risk pass reads the base's parameters and holds the skew.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ScaledSurvival {
    base: Box<Survival>,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pillars: Vec<Date>,
    factors: Vec<f64>,
    /// The base's pillars and the scaling pillars merged: every date the
    /// scaled hazard can change on.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    breaks: Vec<Date>,
}

impl ScaledSurvival {
    /// `base` with its hazard scaled by each segment's factor up to that
    /// segment's date; `segments` are `(pillar, factor)` pairs.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are no segments, the pillars do not
    /// strictly increase from the base's reference date, or a factor is
    /// negative; [`CurveError::NonFinite`] for a factor that is not finite.
    pub fn new(base: Survival, segments: &[(Date, f64)]) -> Result<Self, CurveError> {
        if segments.is_empty() {
            return Err(CurveError::Malformed(
                "a scaled survival curve needs at least one factor",
            ));
        }
        let reference = base.view::<f64>().reference_date();
        let mut prev = reference;
        for (d, f) in segments {
            if *d <= prev {
                return Err(CurveError::Malformed(
                    "scaling pillars must strictly increase from the reference date",
                ));
            }
            require_finite(*f, "hazard factor", Some(*d))?;
            if *f < 0.0 {
                return Err(CurveError::Malformed(
                    "a hazard factor must be non-negative",
                ));
            }
            prev = *d;
        }
        let pillars: Vec<Date> = segments.iter().map(|(d, _)| *d).collect();
        let mut breaks: Vec<Date> = base.pillar_dates().to_vec();
        breaks.extend(&pillars);
        breaks.sort_unstable();
        breaks.dedup();
        Ok(Self {
            base: Box::new(base),
            factors: segments.iter().map(|(_, f)| *f).collect(),
            pillars,
            breaks,
        })
    }

    /// The unscaled curve.
    #[must_use]
    pub fn base(&self) -> &Survival {
        &self.base
    }

    /// Every date the scaled hazard can change on.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        &self.breaks
    }

    /// This transform lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> ScaledSurvivalView<'_, R> {
        ScaledSurvivalView {
            data: self,
            base: Box::new(self.base.view::<R>()),
        }
    }

    /// One step of a substituted walk; reaches the base only.
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> ScaledSurvivalView<'a, R> {
        ScaledSurvivalView {
            data: self,
            base: Box::new(self.base.view_with_slice(rest)),
        }
    }

    /// One step of the seeded walk; the seed reaches the base only.
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> ScaledSurvivalView<'_, R> {
        ScaledSurvivalView {
            data: self,
            base: Box::new(self.base.view_seeding(seed)),
        }
    }
}

/// [`ScaledSurvival`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct ScaledSurvivalView<'a, R: Scalar> {
    data: &'a ScaledSurvival,
    base: Box<SurvivalView<'a, R>>,
}

impl<R: Scalar> SurvivalProbability<R> for ScaledSurvivalView<'_, R> {
    fn reference_date(&self) -> Date {
        self.base.reference_date()
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_survival(date)?.exponential())
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        let (pillars, factors) = (&self.data.pillars, &self.data.factors);
        let mut total = R::additive_identity();
        let mut behind = R::additive_identity();
        for (k, pillar) in pillars.iter().enumerate() {
            if date <= *pillar {
                let here = self.base.log_survival(date)?;
                return Ok(total + (here - behind) * R::from(factors[k]));
            }
            let here = self.base.log_survival(*pillar)?;
            total = total + (here - behind) * R::from(factors[k]);
            behind = here;
        }
        let last = factors[factors.len() - 1];
        Ok(total + (self.base.log_survival(date)? - behind) * R::from(last))
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        let pillars = &self.data.pillars;
        let k = pillars
            .iter()
            .position(|p| date <= *p)
            .unwrap_or(pillars.len() - 1);
        Ok(self.base.hazard_rate(date)? * R::from(self.data.factors[k]))
    }
}

// --- the closed set ----------------------------------------------------------

/// A stored credit term structure. Passive parameters, no AD state.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Survival {
    /// One hazard, all maturities.
    FlatHazard(FlatHazard),
    /// Piecewise-flat segment hazards — the ISDA bootstrap's output.
    Isda(IsdaSurvival),
    /// Dated log-survival pillars.
    Piecewise(PiecewiseSurvival),
    /// A base under a named parallel hazard shock.
    Shocked(ShockedSurvival),
    /// A base under a term structure of hazard multipliers.
    Scaled(ScaledSurvival),
    /// A piecewise-linear default density.
    Density(DensitySurvival),
}

// The lifts and the `Family` forwards, from the one variant list.
closed_set!(Survival => SurvivalView {
    FlatHazard,
    Isda,
    Piecewise,
    Shocked,
    Scaled,
    Density,
});

impl Survival {
    /// The dates the hazard changes at — the pillars a CDS's protection
    /// integral must break its intervals on so that each carries a flat
    /// hazard. Empty for a flat hazard.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        match self {
            Survival::FlatHazard(_) => &[],
            Survival::Isda(c) => c.pillar_dates(),
            Survival::Piecewise(c) => c.pillar_dates(),
            Survival::Shocked(c) => c.base().pillar_dates(),
            Survival::Scaled(c) => c.pillar_dates(),
            Survival::Density(c) => c.pillar_dates(),
        }
    }

    /// The day count this curve measures time under — for a shock, its base's.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        match self {
            Survival::FlatHazard(c) => c.day_count(),
            Survival::Isda(c) => c.day_count(),
            Survival::Piecewise(c) => c.day_count(),
            Survival::Shocked(c) => c.base().day_count(),
            Survival::Scaled(c) => c.base().day_count(),
            Survival::Density(c) => c.day_count(),
        }
    }
}

impl Family for Survival {
    fn parameters(&self) -> &[f64] {
        match self {
            Survival::FlatHazard(c) => c.parameters(),
            Survival::Isda(c) => c.parameters(),
            Survival::Piecewise(c) => c.parameters(),
            Survival::Density(c) => c.parameters(),
            Survival::Shocked(_) | Survival::Scaled(_) => &[],
        }
    }

    /// A leaf reads none, and a shock's shift is stated data rather than a
    /// curve.
    fn parts(&self) -> Vec<&Survival> {
        match self {
            Survival::FlatHazard(_)
            | Survival::Isda(_)
            | Survival::Piecewise(_)
            | Survival::Density(_) => Vec::new(),
            Survival::Shocked(c) => vec![c.base()],
            Survival::Scaled(c) => vec![c.base()],
        }
    }

    fn own_labels(&self) -> Vec<ParameterLabel> {
        match self {
            // A single hazard for every maturity is a level, not a pillar:
            // labelling it with a date would invite a tenor bucket to claim
            // a number that belongs to the whole curve.
            Survival::FlatHazard(_) => vec![ParameterLabel::Level],
            Survival::Isda(c) => c
                .pillar_dates()
                .iter()
                .copied()
                .map(ParameterLabel::Pillar)
                .collect(),
            Survival::Piecewise(c) => c
                .pillar_dates()
                .iter()
                .copied()
                .map(ParameterLabel::Pillar)
                .collect(),
            Survival::Density(c) => c
                .parameter_dates()
                .iter()
                .copied()
                .map(ParameterLabel::Pillar)
                .collect(),
            Survival::Shocked(_) | Survival::Scaled(_) => Vec::new(),
        }
    }

    /// Every credit family implemented so far records exact adjoints in the
    /// parameters it stores, so this is `None` throughout. The method exists
    /// because a risk pass must ask, not assume: when a family arrives that
    /// cannot record exact adjoints, the read-back refuses here rather than
    /// each caller remembering to check.
    fn own_refusal(&self) -> Option<&'static str> {
        None
    }
}

/// A [`Survival`] lifted into one pricing mode.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum SurvivalView<'a, R: Scalar> {
    /// See [`Survival::FlatHazard`].
    FlatHazard(FlatHazardView<'a, R>),
    /// See [`Survival::Isda`].
    Isda(IsdaSurvivalView<'a, R>),
    /// See [`Survival::Piecewise`].
    Piecewise(PiecewiseSurvivalView<'a, R>),
    /// See [`Survival::Shocked`].
    Shocked(ShockedSurvivalView<'a, R>),
    /// See [`Survival::Scaled`].
    Scaled(ScaledSurvivalView<'a, R>),
    /// See [`Survival::Density`].
    Density(DensitySurvivalView<'a, R>),
}

/// Dispatch one `SurvivalProbability` method across every variant.
macro_rules! dispatch {
    ($self:ident, $m:ident $(, $a:ident)*) => {
        match $self {
            SurvivalView::FlatHazard(v) => v.$m($($a),*),
            SurvivalView::Isda(v) => v.$m($($a),*),
            SurvivalView::Piecewise(v) => v.$m($($a),*),
            SurvivalView::Shocked(v) => v.$m($($a),*),
            SurvivalView::Scaled(v) => v.$m($($a),*),
            SurvivalView::Density(v) => v.$m($($a),*),
        }
    };
}

impl<R: Scalar> SurvivalProbability<R> for SurvivalView<'_, R> {
    fn reference_date(&self) -> Date {
        dispatch!(self, reference_date)
    }
    fn survival_probability(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, survival_probability, date)
    }
    fn log_survival(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, log_survival, date)
    }
    fn survival_probability_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        dispatch!(self, survival_probability_at_ordinal, ordinal)
    }
    fn log_survival_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        dispatch!(self, log_survival_at_ordinal, ordinal)
    }
    fn hazard_rate(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, hazard_rate, date)
    }
    fn default_probability(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, default_probability, date)
    }
    fn default_density(&self, date: Date) -> Result<R, CurveError> {
        dispatch!(self, default_density, date)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FlatHazard, IsdaSurvival, PiecewiseSurvival, ShockedSurvival, Survival, SurvivalProbability,
    };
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

    /// The shock measures time on its base's own day count, so the
    /// finite difference `−Δln S/Δτ` restates `hazard_rate` exactly. A second,
    /// independent convention on the shock would break this.
    #[test]
    fn a_shocked_curve_keeps_survival_and_hazard_consistent() {
        use super::SurvivalProbability;
        // A base deliberately on Act/360, not the crate's usual Act/365F.
        let base = Survival::FlatHazard(
            FlatHazard::new(r(), 0.02, DayCountFraction::Act360).expect("well formed"),
        );
        let shocked = Survival::Shocked(ShockedSurvival::parallel(base, 0.005, "CREDIT_50BP"));
        let v = shocked.view::<f64>();

        let (a, b) = (d(2028, 6, 1), d(2028, 6, 3));
        let sa: f64 = v.survival_probability(a).expect("prices");
        let sb: f64 = v.survival_probability(b).expect("prices");
        let dc = DayCountFraction::Act360;
        let dtau = dc.year_fraction(r(), b) - dc.year_fraction(r(), a);
        let fd = -(sb.ln() - sa.ln()) / dtau;
        let h: f64 = v.hazard_rate(a).expect("prices");
        assert!(
            (fd - h).abs() < 1e-9,
            "−Δln S/Δτ = {fd} disagrees with the reported hazard {h}"
        );
    }

    #[test]
    fn a_nan_flat_hazard_is_rejected_at_construction() {
        let err = FlatHazard::new(r(), f64::NAN, DC).expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { .. }));
    }

    #[test]
    fn a_nan_hazard_pillar_is_rejected_at_construction() {
        let err = IsdaSurvival::new(r(), &[(d(2027, 1, 1), f64::NAN)], DC)
            .expect_err("NaN must not construct");
        assert!(matches!(err, CurveError::NonFinite { at: Some(_), .. }));
    }

    #[test]
    fn a_nan_survival_probability_is_rejected_at_construction() {
        let err = PiecewiseSurvival::new(r(), &[(d(2027, 1, 1), f64::NAN)], DC)
            .expect_err("NaN is not in (0, 1]");
        assert!(matches!(err, CurveError::NonFinite { at: Some(_), .. }));
    }

    fn flat() -> Survival {
        Survival::FlatHazard(FlatHazard::new(r(), 0.02, DC).expect("well formed"))
    }
    fn isda() -> Survival {
        Survival::Isda(
            IsdaSurvival::new(r(), &[(d(2027, 1, 1), 0.012), (d(2031, 1, 1), 0.019)], DC)
                .expect("well formed"),
        )
    }
    fn piecewise() -> Survival {
        Survival::Piecewise(
            PiecewiseSurvival::new(r(), &[(d(2027, 1, 1), 0.988), (d(2031, 1, 1), 0.91)], DC)
                .expect("well formed"),
        )
    }

    #[test]
    fn hazard_prefix_tracks_substituted_values_and_seeds() {
        let segments: Vec<_> = (1..=40)
            .map(|i| (d(2026 + i, 1, 1), 0.01 + 0.0001 * f64::from(i)))
            .collect();
        let curve = IsdaSurvival::new(r(), &segments, DC).unwrap();
        let stored = curve.view::<f64>();
        let mut scratch = vec![FirstOrderForward::constant(0.); segments.len() + 1];
        for index in [0, 19, 39] {
            let mut hazards = curve.parameters().to_vec();
            hazards[index] += 0.001;
            let bumped = curve.view_with_slice(&mut hazards.as_slice());
            let mut forward_values: Vec<_> = hazards
                .iter()
                .copied()
                .map(FirstOrderForward::constant)
                .collect();
            forward_values[index] = FirstOrderForward::variable(hazards[index]);
            let direct = curve.view_with_slice(&mut forward_values.as_slice());
            let mut prepared = direct.clone();
            prepared.prepare_prefix(&mut scratch);
            for date in [
                r(),
                d(2027, 1, 1),
                d(2046, 2, 1),
                d(2066, 1, 1),
                d(2070, 6, 1),
            ] {
                let expected = direct.log_survival(date).unwrap();
                let actual = prepared
                    .log_survival_at_ordinal(crate::dates::ordinal(date))
                    .unwrap();
                assert_eq!(actual.value().to_bits(), expected.value().to_bits());
                assert_eq!(
                    actual.first_derivative().to_bits(),
                    expected.first_derivative().to_bits()
                );
                assert_eq!(
                    bumped.log_survival(date).unwrap().to_bits(),
                    expected.value().to_bits()
                );
            }
            let end = d(2070, 6, 1);
            assert!(bumped.log_survival(end).unwrap() < stored.log_survival(end).unwrap());
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn hazard_prefix_is_derived_after_loading() {
        let Survival::Isda(curve) = isda() else {
            unreachable!()
        };
        let bytes = postcard::to_stdvec(&curve).unwrap();
        let end = d(2040, 2, 29);
        let expected = curve.view::<f64>().log_survival(end).unwrap();
        assert_eq!(postcard::to_stdvec(&curve).unwrap(), bytes);
        let loaded: IsdaSurvival = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(loaded, curve);
        assert_eq!(
            loaded.view::<f64>().log_survival(end).unwrap().to_bits(),
            expected.to_bits()
        );
    }

    /// The ordinal entries answer exactly what the date entries answer — same
    /// bits, and the same refusal before the reference date — for the
    /// families that override them, on a fast basis and on one that is not.
    #[test]
    fn the_ordinal_reads_are_the_date_reads() {
        let act360 = Survival::Isda(
            IsdaSurvival::new(
                r(),
                &[(d(2027, 1, 1), 0.012), (d(2031, 1, 1), 0.019)],
                DayCountFraction::Act360,
            )
            .expect("well formed"),
        );
        let curves = [
            flat(),
            isda(),
            piecewise(),
            act360,
            Survival::Shocked(ShockedSurvival::parallel(isda(), 0.005, "CREDIT_50BP")),
        ];
        let dates = [
            d(2025, 12, 31),
            r(),
            d(2026, 1, 2),
            d(2026, 6, 17),
            d(2027, 1, 1),
            d(2029, 7, 4),
            d(2031, 1, 1),
            d(2040, 2, 29),
        ];
        let bits = |v: Result<f64, CurveError>| v.map(f64::to_bits);
        for curve in &curves {
            let view = curve.view::<f64>();
            for date in dates {
                let ordinal = crate::dates::ordinal(date);
                assert_eq!(
                    bits(view.log_survival_at_ordinal(ordinal)),
                    bits(view.log_survival(date)),
                    "{curve:?} log survival at {date}"
                );
                assert_eq!(
                    bits(view.survival_probability_at_ordinal(ordinal)),
                    bits(view.survival_probability(date)),
                    "{curve:?} survival at {date}"
                );
            }
        }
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
    fn every_family() -> Vec<Survival> {
        vec![
            flat(),
            isda(),
            piecewise(),
            Survival::Shocked(ShockedSurvival::parallel(isda(), 0.005, "CREDIT_50BP")),
            Survival::Scaled(
                super::ScaledSurvival::new(isda(), &[(d(2028, 1, 1), 1.5), (d(2031, 1, 1), 0.8)])
                    .expect("well formed"),
            ),
            Survival::Density(
                super::DensitySurvival::new(
                    r(),
                    &[(r(), 0.02), (d(2029, 1, 1), 0.025), (d(2036, 1, 1), 0.03)],
                    DC,
                )
                .expect("well formed"),
            ),
        ]
    }

    #[test]
    fn every_family_is_one_at_its_reference_date() {
        for c in every_family() {
            let s: f64 = c.view::<f64>().survival_probability(r()).expect("prices");
            assert!((s - 1.0).abs() < 1e-15, "{c:?} gave S(0) = {s}");
        }
    }

    #[test]
    fn every_family_survives_monotonically() {
        let dates = [d(2026, 7, 1), d(2028, 1, 1), d(2031, 1, 1), d(2036, 1, 1)];
        for c in every_family() {
            let v = c.view::<f64>();
            let mut prev = 1.0_f64;
            for at in dates {
                let s: f64 = v.survival_probability(at).expect("prices");
                assert!(s > 0.0 && s <= prev, "{c:?} rose at {at}: {s} > {prev}");
                prev = s;
            }
        }
    }

    #[test]
    fn every_family_reports_a_pre_reference_query() {
        for c in every_family() {
            let v = c.view::<f64>();
            assert!(matches!(
                v.survival_probability(d(2025, 1, 1)),
                Err(CurveError::BeforeReference { .. })
            ));
            assert!(matches!(
                v.hazard_rate(d(2025, 1, 1)),
                Err(CurveError::BeforeReference { .. })
            ));
        }
    }

    #[test]
    fn values_are_bit_identical_across_modes_for_every_family() {
        let queries = [d(2026, 7, 1), d(2027, 1, 1), d(2029, 6, 1), d(2040, 1, 1)];
        for c in every_family() {
            for at in queries {
                let passive: f64 = c.view::<f64>().survival_probability(at).expect("prices");
                let mut tape = Tape::<f64>::empty();
                let reverse = {
                    let _rec = tape.record();
                    c.view::<Adjoint<f64>>()
                        .survival_probability(at)
                        .expect("prices")
                        .value()
                };
                let fwd1 = c
                    .view::<FirstOrderForward<f64>>()
                    .survival_probability(at)
                    .expect("prices")
                    .value();
                let fwd2 = c
                    .view::<SecondOrderForward<f64>>()
                    .survival_probability(at)
                    .expect("prices")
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

    // The two piecewise parameterisations are the same abstraction quoted two
    // ways, so a curve built from one must reproduce the other's tail rather
    // than holding survival flat past the last pillar.
    #[test]
    fn the_two_parameterisations_agree_in_the_tail() {
        // A single-segment ISDA curve and the log-survival curve it implies.
        let h = 0.012_f64;
        let pillar = d(2027, 1, 1);
        let tau = DC.year_fraction(r(), pillar);
        let isda = IsdaSurvival::new(r(), &[(pillar, h)], DC).expect("well formed");
        let pw =
            PiecewiseSurvival::new(r(), &[(pillar, (-h * tau).exp())], DC).expect("well formed");
        for at in [d(2026, 6, 1), pillar, d(2033, 1, 1)] {
            let a: f64 = isda.view::<f64>().survival_probability(at).expect("prices");
            let b: f64 = pw.view::<f64>().survival_probability(at).expect("prices");
            assert!((a - b).abs() < 1e-12, "at {at}: {a} vs {b}");
            let ha: f64 = isda.view::<f64>().hazard_rate(at).expect("rates");
            let hb: f64 = pw.view::<f64>().hazard_rate(at).expect("rates");
            assert!((ha - hb).abs() < 1e-12, "hazard at {at}: {ha} vs {hb}");
        }
    }

    // A parallel shock adds to the hazard and multiplies the survival.
    #[test]
    fn a_parallel_shock_widens_hazard_and_survival_together() {
        let at = d(2029, 1, 1);
        let base = isda();
        let shocked = Survival::Shocked(ShockedSurvival::parallel(isda(), 0.005, "CREDIT_50BP"));
        let hb: f64 = base.view::<f64>().hazard_rate(at).expect("rates");
        let hs: f64 = shocked.view::<f64>().hazard_rate(at).expect("rates");
        assert!((hs - hb - 0.005).abs() < 1e-15, "{hs} vs {hb} + 50bp");

        let sb: f64 = base.view::<f64>().survival_probability(at).expect("prices");
        let ss: f64 = shocked
            .view::<f64>()
            .survival_probability(at)
            .expect("prices");
        assert!(ss < sb, "a positive hazard shock must lower survival");

        match shocked.view::<f64>() {
            super::SurvivalView::Shocked(v) => assert_eq!(v.label(), "CREDIT_50BP"),
            other => panic!("wrong variant: {other:?}"),
        }
    }

    // The derived measures are restatements, not independent answers.
    #[test]
    fn the_derived_measures_restate_the_primitives() {
        let at = d(2029, 1, 1);
        for c in every_family() {
            let v = c.view::<f64>();
            let s: f64 = v.survival_probability(at).expect("prices");
            let h: f64 = v.hazard_rate(at).expect("rates");
            let p: f64 = v.default_probability(at).expect("prices");
            let f: f64 = v.default_density(at).expect("prices");
            assert!((p - (1.0 - s)).abs() < 1e-15, "{c:?}");
            assert!((f - h * s).abs() < 1e-15, "{c:?}");
        }
    }

    // A shock owns no parameter, so a seed reaches only the base underneath.
    #[test]
    fn a_shock_owns_no_parameter_and_the_seed_reaches_its_base() {
        let shocked = Survival::Shocked(ShockedSurvival::parallel(isda(), 0.005, "CREDIT_50BP"));
        assert!(shocked.parameters().is_empty());
        assert_eq!(shocked.parameter_count(), 2, "the base's two segments");
        assert_eq!(
            shocked.view_seeded::<FirstOrderForward<f64>>(2).err(),
            Some(CurveError::NoSuchParameter { index: 2, count: 2 })
        );
    }

    // Every parameter of every family, against a central difference.
    #[test]
    fn a_seeded_lift_matches_a_central_difference_for_every_parameter() {
        let at = d(2029, 6, 1);
        #[allow(clippy::type_complexity)]
        let cases: Vec<(&str, Box<dyn Fn(&[f64]) -> Survival>, Vec<f64>)> = vec![
            (
                "flat hazard",
                Box::new(|p: &[f64]| {
                    Survival::FlatHazard(FlatHazard::new(r(), p[0], DC).expect("well formed"))
                }),
                vec![0.02],
            ),
            (
                "isda",
                Box::new(|p: &[f64]| {
                    Survival::Isda(
                        IsdaSurvival::new(r(), &[(d(2027, 1, 1), p[0]), (d(2031, 1, 1), p[1])], DC)
                            .expect("well formed"),
                    )
                }),
                vec![0.012, 0.019],
            ),
            (
                "piecewise",
                Box::new(|p: &[f64]| {
                    Survival::Piecewise(
                        PiecewiseSurvival::new(
                            r(),
                            &[(d(2027, 1, 1), p[0].exp()), (d(2031, 1, 1), p[1].exp())],
                            DC,
                        )
                        .expect("well formed"),
                    )
                }),
                vec![0.988_f64.ln(), 0.91_f64.ln()],
            ),
            (
                "shocked",
                Box::new(|p: &[f64]| {
                    Survival::Shocked(ShockedSurvival::parallel(
                        Survival::Isda(
                            IsdaSurvival::new(
                                r(),
                                &[(d(2027, 1, 1), p[0]), (d(2031, 1, 1), p[1])],
                                DC,
                            )
                            .expect("well formed"),
                        ),
                        0.005,
                        "CREDIT_50BP",
                    ))
                }),
                vec![0.012, 0.019],
            ),
        ];

        for (name, build, base) in cases {
            let c = build(&base);
            assert_eq!(c.parameter_count(), base.len(), "{name}: count disagrees");
            for i in 0..base.len() {
                let derivative = c
                    .view_seeded::<FirstOrderForward<f64>>(i)
                    .expect("a parameter")
                    .survival_probability(at)
                    .expect("prices")
                    .first_derivative();
                assert!(
                    derivative != 0.0,
                    "{name} parameter {i} reported no sensitivity"
                );

                let h = 1e-7 * base[i].abs().max(1.0);
                let moved = |sign: f64| -> f64 {
                    let mut p = base.clone();
                    p[i] += sign * h;
                    build(&p)
                        .view::<f64>()
                        .survival_probability(at)
                        .expect("prices")
                };
                let fd = (moved(1.0) - moved(-1.0)) / (2.0 * h);
                let rel = (derivative - fd).abs() / fd.abs().max(1e-6);
                assert!(rel < 1e-5, "{name} parameter {i}: {derivative} vs {fd}");
            }
        }
    }

    // Every credit family resolves through one object-safe trait per mode, the
    // same statement the discount and inflation sets make.
    #[test]
    fn every_family_resolves_behind_one_trait_object_in_every_mode() {
        fn through<R: crate::core::scalar::Scalar>(c: &Survival, at: Date) -> R {
            let view = c.view::<R>();
            let object: &dyn SurvivalProbability<R> = &view;
            object.survival_probability(at).expect("prices")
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
}
