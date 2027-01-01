//! The piecewise discount curve, and the evaluation trait pricers see.

use std::borrow::Cow;
use std::sync::Arc;

use crate::qad::Real;
use jiff::civil::Date;

use super::interp::{Interpolation, SplinePlan};
use crate::core::scalar::Scalar;
use crate::statics::daycounts::DayCountFraction;

/// Year fraction from `reference` to `date` on ACT/365.
///
/// The **abscissa** every piecewise family parametrises its pillars over, and
/// the default a rate is formed under when no other measure is stated. The two
/// are separate: see [`YieldCurve::rate_day_count`] for which of them a caller
/// can move, and which is internal and cannot be.
///
/// # Errors
/// [`CurveError::BeforeReference`] if `date` precedes `reference`. Discounting
/// backwards is a caller error, not an extrapolation choice, so it is reported
/// rather than clamped.
pub fn year_fraction(reference: Date, date: Date) -> Result<f64, CurveError> {
    if date < reference {
        return Err(CurveError::BeforeReference {
            queried: date,
            reference,
        });
    }
    Ok(f64::from(crate::dates::ordinal(date) - crate::dates::ordinal(reference)) / 365.0)
}

/// The date at a proleptic-Gregorian day number, for the trait's default
/// ordinal entries. An ordinal outside jiff's range maps to `Date::MIN`,
/// which every curve then reports as a pre-reference query.
pub(crate) fn date_of_ordinal(ordinal: i32) -> Date {
    crate::dates::from_ordinal(ordinal).unwrap_or(Date::MIN)
}

/// Year fraction from a reference ordinal to `ordinal` on ACT/365 — the
/// integer form of [`year_fraction`], bit-identical to it because
/// `crate::dates::ordinal(date) − crate::dates::ordinal(reference)` equals
/// `(date − reference).get_days()` exactly.
///
/// # Errors
/// [`CurveError::BeforeReference`] if `ordinal` precedes `reference_ordinal`.
pub(crate) fn year_fraction_at_ordinal(
    reference: Date,
    reference_ordinal: i32,
    ordinal: i32,
) -> Result<f64, CurveError> {
    year_fraction_fast(reference, reference_ordinal, ordinal, 365.0)
}

/// The year fraction from `from_ordinal` to `ordinal` under a fast basis —
/// bit-identical to `day_count.year_fraction(from, to)` for the conventions
/// [`DayCountFraction::actual_basis`] admits, because `actual_days` is exactly this integer
/// difference widened and divided.
///
/// # Errors
/// [`CurveError::BeforeReference`] if `ordinal` precedes `from_ordinal`.
#[inline]
pub(crate) fn year_fraction_fast(
    from: Date,
    from_ordinal: i32,
    ordinal: i32,
    basis: f64,
) -> Result<f64, CurveError> {
    if ordinal < from_ordinal {
        return Err(CurveError::BeforeReference {
            queried: date_of_ordinal(ordinal),
            reference: from,
        });
    }
    Ok(f64::from(ordinal - from_ordinal) / basis)
}

/// Reject day counts unsuitable for measuring curve time.
pub(crate) fn validate_time_axis(day_count: DayCountFraction) -> Result<(), CurveError> {
    if matches!(
        day_count,
        DayCountFraction::Act360Inclusive
            | DayCountFraction::Act36525Inclusive
            | DayCountFraction::Act366Inclusive
            | DayCountFraction::OneInclusive
            | DayCountFraction::OnePerPeriod
    ) {
        return Err(CurveError::Malformed(
            "curve time requires a zero origin and a dated day count",
        ));
    }
    Ok(())
}

/// Year fraction from `reference` to `date` under `day_count`.
///
/// The measured form every rate reading goes through. The discount families
/// default to ACT/365 and parametrise their pillars on [`year_fraction`]; the
/// credit and inflation families carry their own convention, because a hazard
/// rate is quoted under one and ISDA names ACT/365F specifically.
///
/// Bit-identical to [`year_fraction`] when `day_count` is
/// [`DayCountFraction::Act365Fixed`] — both are `days / 365` over the same
/// day difference — which is what lets the default path stay untouched.
///
/// # Errors
/// [`CurveError::BeforeReference`] if `date` precedes `reference`.
pub(crate) fn year_fraction_under(
    day_count: DayCountFraction,
    reference: Date,
    date: Date,
) -> Result<f64, CurveError> {
    if date < reference {
        return Err(CurveError::BeforeReference {
            queried: date,
            reference,
        });
    }
    Ok(day_count.year_fraction(reference, date))
}

/// The detail behind [`CurveError::UnknownIndex`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownIndexError {
    /// The code asked for.
    pub index: String,
    /// The registered rate-index codes a swap can be built on.
    pub known: Vec<String>,
}

/// A curve query that cannot be answered.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CurveError {
    /// A query before the curve's reference date. Discounting backwards is not
    /// an extrapolation choice; it is a caller error, so it is reported rather
    /// than clamped.
    BeforeReference {
        /// The date queried.
        queried: Date,
        /// The curve's reference date.
        reference: Date,
    },
    /// A curve was built from, or asked for, something that cannot make one:
    /// no pillars, pillars out of order, a value outside the range its family
    /// allows. The message names the fault.
    Malformed(&'static str),
    /// A quote that is NaN or infinite was supplied to a curve constructor.
    /// Positivity and monotonicity bounds cannot catch NaN — every comparison
    /// with it is false — so finiteness is its own check and its own error.
    NonFinite {
        /// What the quote was for: "discount factor", "hazard rate", …
        what: &'static str,
        /// The pillar date the quote was supplied at, where the quote is dated.
        at: Option<Date>,
    },
    /// A date range whose start is not strictly before its end — a product
    /// built with its effective date on or after its termination. Left
    /// unchecked this would generate a descending schedule whose coupons carry
    /// negative accrual fractions and price to sign-flipped values.
    InvertedDates {
        /// The start of the range — a product's effective date.
        effective: Date,
        /// The end of the range — a product's termination date.
        termination: Date,
    },
    /// A swap draft was built with no fixed rate stated: the one term a
    /// template cannot decide, and one this library never defaults to 0%.
    NoFixedRate,
    /// A swap draft was asked of a template whose family builds no swap.
    NotASwapTemplate {
        /// The family's name, as the template registry spells it.
        family: &'static str,
    },
    /// A product build referenced a rate-index code the index registry does
    /// not know, or one no registered swap template covers.
    ///
    /// Boxed: it carries heap-sized detail (the code and the whole registered
    /// list) and is raised at build time only, so holding it behind a pointer
    /// keeps every `Result<R, CurveError>` on the discount-factor query path
    /// from being widened by it.
    UnknownIndex(Box<UnknownIndexError>),
    /// A substituted lift was handed a parameter vector of the wrong length.
    ParameterCountMismatch {
        /// How many free parameters the curve has, counting every curve it reads.
        expected: usize,
        /// How many were supplied.
        given: usize,
    },
    /// A seeded lift named a parameter the curve does not have.
    NoSuchParameter {
        /// The index asked for.
        index: usize,
        /// How many free parameters the curve actually has, counting every
        /// curve it reads.
        count: usize,
    },
    /// A curve was bound to a market that is as of another date — the typed
    /// half of the reference-date invariant, raised by a checked binder.
    ///
    /// Boxed for the reason [`UnknownIndex`](Self::UnknownIndex) is: it carries
    /// a key, and it is raised at bind time only.
    ReferenceDateMismatch(Box<crate::market::store::ReferenceDateMismatch>),
    /// A repo spread over its base left no positive accrual at a date:
    /// `1/P_base + s·τ ≤ 0`, so the repo curve has no discount factor there.
    /// A deeply negative special read far out is how this arises.
    NonPositiveRepoFactor {
        /// The date read.
        at: Date,
    },
    /// An index level was read off a curve where the index published a print
    /// the store does not hold: the curve's level there is not what the index
    /// printed, so the read is refused, naming the index and month.
    ///
    /// Boxed, like [`UnknownIndex`](Self::UnknownIndex): raised on a refused read only.
    MarketData(Box<crate::marketdata::MarketDataError>),
}

impl CurveError {
    /// Whether the caller's input was wrong — a curve built from bad pillars,
    /// a product dated backwards, an index nobody registered, a date before
    /// the curve begins — rather than a failure inside a lift.
    ///
    /// Exhaustive, so a new variant does not compile until someone decides;
    /// a binding raises the first kind as the language's own input error.
    #[must_use]
    pub fn is_caller_input(&self) -> bool {
        match self {
            CurveError::BeforeReference { .. }
            | CurveError::Malformed(_)
            | CurveError::NonFinite { .. }
            | CurveError::InvertedDates { .. }
            | CurveError::NoFixedRate
            | CurveError::NotASwapTemplate { .. }
            | CurveError::UnknownIndex(_)
            | CurveError::ReferenceDateMismatch(_)
            | CurveError::NonPositiveRepoFactor { .. } => true,
            CurveError::ParameterCountMismatch { .. }
            | CurveError::NoSuchParameter { .. }
            | CurveError::MarketData(_) => false,
        }
    }
}

impl std::fmt::Display for CurveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CurveError::BeforeReference { queried, reference } => write!(
                f,
                "cannot discount to {queried}: it precedes the curve's reference date {reference}"
            ),
            CurveError::Malformed(why) => write!(f, "malformed curve: {why}"),
            CurveError::NonFinite { what, at } => match at {
                Some(at) => write!(f, "the {what} at {at} is not a finite number"),
                None => write!(f, "the {what} is not a finite number"),
            },
            CurveError::InvertedDates {
                effective,
                termination,
            } => write!(
                f,
                "the effective date {effective} must fall strictly before the termination date {termination}"
            ),
            CurveError::NoFixedRate => write!(
                f,
                "the swap has no fixed rate: state one with `with_fixed_rate`, or \
                 strike it at par against a market with `at_par`"
            ),
            CurveError::NotASwapTemplate { family } => write!(
                f,
                "a {family} template drafts no swap; a draft takes an OIS or an IRS (vanilla swap) \
                 template"
            ),
            CurveError::MarketData(e) => write!(f, "{e}"),
            CurveError::UnknownIndex(e) => write!(
                f,
                "unknown rate index {}; registered indices: {}",
                e.index,
                e.known.join(", ")
            ),
            CurveError::ParameterCountMismatch { expected, given } => write!(
                f,
                "this curve has {expected} free parameters, but {given} were supplied"
            ),
            CurveError::NoSuchParameter { index, count } => write!(
                f,
                "cannot seed parameter {index}: this curve has {count} free parameters"
            ),
            CurveError::ReferenceDateMismatch(e) => write!(f, "{e}"),
            CurveError::NonPositiveRepoFactor { at } => write!(
                f,
                "the repo spread leaves no positive accrual at {at}: the spread is below \
                 what the base can carry that far"
            ),
        }
    }
}

impl std::error::Error for CurveError {}

/// Rejects a quote that is NaN or infinite, before any bound is checked.
///
/// Every quote-accepting curve constructor calls this ahead of its positivity
/// or monotonicity checks, because those are comparisons and a comparison with
/// NaN is false: without this, `NaN <= 0.0` failing to hold would admit a NaN
/// quote as "strictly positive" and poison every evaluation downstream.
pub(crate) fn require_finite(
    value: f64,
    what: &'static str,
    at: Option<Date>,
) -> Result<(), CurveError> {
    if !value.is_finite() {
        return Err(CurveError::NonFinite { what, at });
    }
    Ok(())
}

/// A pillar's discount factor is finite and strictly positive — the check
/// [`PiecewiseDiscount::from_discount_factors`] makes of each one.
///
/// # Errors
/// [`CurveError::NonFinite`] or [`CurveError::Malformed`], as that constructor
/// reports them.
pub(crate) fn require_discount_factor(at: Date, df: f64) -> Result<(), CurveError> {
    require_finite(df, "discount factor", Some(at))?;
    if df <= 0.0 {
        return Err(CurveError::Malformed(
            "a discount factor must be strictly positive",
        ));
    }
    Ok(())
}

/// The index of the first pillar year fraction at or past `tau`, or
/// `fallback` when `tau` lies beyond the last pillar — the segment locate
/// every piecewise family shares.
///
/// Binary rather than linear: the pillar year fractions are strictly
/// increasing by construction, and this sits on the hot path of every curve
/// read. Exactly `taus.iter().position(|t| *t >= tau).unwrap_or(fallback)`,
/// once, instead of that scan pasted per family.
pub(crate) fn locate_segment(taus: &[f64], tau: f64, fallback: usize) -> usize {
    let hi = taus.partition_point(|&t| t < tau);
    if hi == taus.len() { fallback } else { hi }
}

/// What a pricer sees: discount and rate queries in one mode, no AD vocabulary.
pub trait YieldCurve<R: Scalar> {
    /// The date at which the discount factor is 1.
    fn reference_date(&self) -> Date;
    /// The discount factor to `date`.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn discount(&self, date: Date) -> Result<R, CurveError>;
    /// The log discount factor to `date`.
    ///
    /// **The composition seam.** Every stored family holds or derives its
    /// curve in log space, and a composed curve is a *sum* of its parts'
    /// logs: this method lets a composite add logs and exponentiate once,
    /// rather than exponentiate each part and multiply — and lets the rate
    /// defaults below read a log directly rather than `ln` an `exp`. Leaves
    /// override it to answer from what they store; the default here serves a
    /// family that genuinely only knows its discount factor.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.discount(date)?.ln())
    }
    /// The discount factor to the proleptic-Gregorian day number `ordinal`.
    ///
    /// **The hot-path entry.** A coupon stores its dates' ordinals at build,
    /// and the piecewise leaf answers this with one integer subtraction
    /// against its stored reference ordinal instead of decoding two dates —
    /// bit-identically, because both are differences in the same day
    /// numbering. The default converts back to a date and answers through
    /// [`discount`](Self::discount): correct for any family, and the slow
    /// path only for one that has not overridden it.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `ordinal` precedes the reference
    /// date's, exactly as the date query reports it.
    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.discount(date_of_ordinal(ordinal))
    }
    /// The log discount factor at `ordinal`; see
    /// [`discount_at_ordinal`](Self::discount_at_ordinal).
    ///
    /// # Errors
    /// As [`discount_at_ordinal`](Self::discount_at_ordinal).
    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        self.log_discount(date_of_ordinal(ordinal))
    }
    /// The day count this curve **forms a rate under**.
    ///
    /// Not the measure it discounts on: a pillar here is a dated discount
    /// factor, so the curve is a function of dates and the year fractions it
    /// interpolates over are an internal parametrisation rather than anything
    /// the caller stated. Changing this moves no discount factor, and a family
    /// whose implementation moves one is wrong.
    ///
    /// The measure becomes visible exactly where a rate is formed — the two
    /// readings below, and a family built *from* a rate, which answers from the
    /// convention it was given. ACT/365 fixed by default.
    fn rate_day_count(&self) -> DayCountFraction {
        DayCountFraction::Act365Fixed
    }

    /// The continuously-compounded zero rate to `date`.
    ///
    /// Derived from [`log_discount`](Self::log_discount) by default, measured
    /// under [`rate_day_count`](Self::rate_day_count). A family that can
    /// compute it more directly overrides.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if `date` precedes the reference date.
    fn zero_rate(&self, date: Date) -> Result<R, CurveError> {
        let tau = year_fraction_under(self.rate_day_count(), self.reference_date(), date)?;
        if tau <= 0.0 {
            return Ok(R::additive_identity());
        }
        Ok(-self.log_discount(date)? / tau)
    }

    /// The continuously-compounded forward rate between `start` and `end`.
    ///
    /// Derived from [`log_discount`](Self::log_discount) by default, over the
    /// span [`rate_day_count`](Self::rate_day_count) measures.
    ///
    /// # Errors
    /// [`CurveError::BeforeReference`] if either date precedes the reference date.
    fn forward_rate(&self, start: Date, end: Date) -> Result<R, CurveError> {
        let day_count = self.rate_day_count();
        let t0 = year_fraction_under(day_count, self.reference_date(), start)?;
        let t1 = year_fraction_under(day_count, self.reference_date(), end)?;
        if (t1 - t0).abs() < f64::EPSILON {
            return Ok(R::additive_identity());
        }
        Ok((self.log_discount(start)? - self.log_discount(end)?) / (t1 - t0))
    }
}

/// A discount curve stored as log discount factors at dated pillars, read
/// between them under its [`Interpolation`] scheme — log-linear by default,
/// optionally a second scheme from a changeover pillar onward — and at the
/// last segment's forward rate beyond the last.
///
/// The parameters are `f64`. Lifting them into a mode is [`Self::view`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PiecewiseDiscount {
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference_date: Date,
    /// `reference_date` as a proleptic-Gregorian day number, so a query by
    /// ordinal measures time with one integer subtraction. Bit-identical to
    /// the date subtraction: both are differences in the same day numbering.
    reference_ordinal: i32,
    /// Free pillar dates, strictly increasing and all after `reference_date`.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    dates: Vec<Date>,
    /// Year fractions from the reference date, index-aligned with `dates`.
    taus: Vec<f64>,
    /// Natural log of the discount factor at each pillar. The anchor
    /// (`tau = 0`, `log_df = 0`) is implicit rather than stored: it is not a
    /// free parameter, and storing it would put a permanently-zero row in every
    /// risk ladder.
    log_dfs: Vec<f64>,
    /// How the curve reads between its pillars. A stored property, not an
    /// evaluation argument: two curves over the same pillars under different
    /// schemes are two curves.
    interp: Interpolation,
    /// A second scheme and the pillar it takes over at, when the curve is read
    /// under two.
    ///
    /// `Some((long, k))` means: `interp` from the anchor to `dates[k]`, and
    /// `long` from `dates[k]` onward. The changeover is a **pillar of this
    /// curve** rather than a free date — a knot between pillars would move the
    /// curve while owning no row in any risk ladder, which is the discipline
    /// the implicit anchor already follows.
    ///
    /// The changeover pillar is the right end knot of the short side and the
    /// left end knot of the long one, so both reproduce it and the curve is
    /// continuous there. It is **not** the anchor's twin: the anchor is pinned
    /// at zero and owns no adjoint, while this is a free parameter that owns a
    /// risk row and that both sides' coefficients depend on.
    mixed: Option<(Interpolation, usize)>,
    /// The long side's year fractions, measured **from the changeover** so it
    /// can be read in the same frame every scheme assumes. Passive and
    /// identical every lift, so it is stored here rather than rebuilt per
    /// query — a query must allocate nothing.
    long_taus: Vec<f64>,
    /// What the short side's spline solve takes from the pillars alone, for a
    /// scheme that solves a banded system: built when the scheme or the
    /// changeover is set, so each lift solves only for its ordinates.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    plan: Option<Arc<SplinePlan>>,
    /// The long side's, over [`long_taus`](Self::long_taus).
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    long_plan: Option<Arc<SplinePlan>>,
    /// The day count a rate read off this curve is formed under.
    ///
    /// Deliberately **not** the measure `taus` above are built on. Those
    /// parametrise the pillars a caller stated as dated discount factors, and
    /// rescaling them would move a factor the caller gave; this is read only
    /// where a rate is formed. A curve that never reports a rate reads the
    /// same whatever this says, which is the property
    /// `rate_measure_moves_no_factor` holds it to.
    rate_day_count: DayCountFraction,
}

impl PiecewiseDiscount {
    /// Builds a curve from pillar dates and their discount factors.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if there are no pillars, if the dates are not
    /// strictly increasing, if any date is not after `reference_date`, or if any
    /// discount factor is not strictly positive.
    /// [`CurveError::NonFinite`] if any discount factor is NaN or infinite.
    pub fn from_discount_factors(
        reference_date: Date,
        pillars: &[(Date, f64)],
    ) -> Result<Self, CurveError> {
        if pillars.is_empty() {
            return Err(CurveError::Malformed("a curve needs at least one pillar"));
        }
        let mut prev = reference_date;
        for (d, df) in pillars {
            if *d <= prev {
                return Err(CurveError::Malformed(
                    "pillar dates must strictly increase from the reference date",
                ));
            }
            require_discount_factor(*d, *df)?;
            prev = *d;
        }
        Ok(Self {
            reference_date,
            reference_ordinal: crate::dates::ordinal(reference_date),
            dates: pillars.iter().map(|(d, _)| *d).collect(),
            taus: pillars
                .iter()
                .map(|(d, _)| f64::from((*d - reference_date).get_days()) / 365.0)
                .collect(),
            log_dfs: pillars.iter().map(|(_, df)| df.ln()).collect(),
            interp: Interpolation::default(),
            mixed: None,
            long_taus: Vec::new(),
            plan: None,
            long_plan: None,
            rate_day_count: DayCountFraction::Act365Fixed,
        })
    }

    /// This curve reporting its rates under `day_count`.
    ///
    /// Moves no discount factor — see the field's own note — so a caller who
    /// only ever discounts can ignore it, and a caller quoting a market that
    /// measures otherwise states it once here rather than restating every rate
    /// it reads back.
    #[must_use]
    pub fn with_rate_day_count(mut self, day_count: DayCountFraction) -> Self {
        self.rate_day_count = day_count;
        self
    }

    /// The day count this curve forms a rate under.
    #[must_use]
    pub fn rate_day_count(&self) -> DayCountFraction {
        self.rate_day_count
    }

    /// This curve read under `interp` between its pillars.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the scheme's own parameters are unusable —
    /// a non-positive tension, a non-finite clamped end slope.
    pub fn with_interpolation(mut self, interp: Interpolation) -> Result<Self, CurveError> {
        interp.validate()?;
        self.interp = interp;
        self.replan();
        Ok(self)
    }

    /// Rebuilds the spline plans for the schemes and pillars now in force.
    /// Called wherever either changes, so a plan held is always the one its
    /// side would build.
    fn replan(&mut self) {
        let short = match self.mixed {
            Some((_, k)) => &self.taus[..=k],
            None => &self.taus[..],
        };
        self.plan = SplinePlan::kept_for(self.interp, short).map(Arc::new);
        self.long_plan = self
            .mixed
            .and_then(|(long, _)| SplinePlan::kept_for(long, &self.long_taus))
            .map(Arc::new);
    }

    /// This curve read under `long` from `changeover` onward, and under its
    /// existing scheme before it.
    ///
    /// `changeover` must be one of this curve's own pillar dates. It becomes
    /// the shared end knot of both sides, so both reproduce it and the curve
    /// is continuous there — but only C⁰: the instantaneous forward jumps
    /// across it, as it already does at every interior pillar of a
    /// [`BackwardFlat`] curve. Matching the derivative would make each side's
    /// solve depend on the other's ordinates, which is the coupling that
    /// reading a curve in two halves exists to avoid.
    ///
    /// [`BackwardFlat`]: Interpolation::BackwardFlat
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if `long`'s own parameters are unusable, if
    /// `changeover` is not a pillar of this curve, or if it is the last one.
    pub fn with_long_interpolation(
        mut self,
        long: Interpolation,
        changeover: Date,
    ) -> Result<Self, CurveError> {
        long.validate()?;
        // The anchor rate is the reference date's; on the long side the
        // leftmost knot is the changeover, where no rate was stated.
        if matches!(long, Interpolation::AnchoredLinearZero { .. }) {
            return Err(CurveError::Malformed(
                "an anchored linear-zero scheme reads from the reference date, not a changeover",
            ));
        }
        let k = self
            .dates
            .iter()
            .position(|d| *d == changeover)
            .ok_or(CurveError::Malformed(
                "the changeover must be one of the curve's own pillars",
            ))?;
        // The long side needs a pillar of its own past the shared knot.
        if k + 1 == self.dates.len() {
            return Err(CurveError::Malformed(
                "the changeover must leave at least one pillar after it",
            ));
        }
        let t0 = self.taus[k];
        self.long_taus = self.taus[k + 1..].iter().map(|t| t - t0).collect();
        self.mixed = Some((long, k));
        self.replan();
        Ok(self)
    }

    /// Why this curve cannot report correct pillar sensitivities, if it
    /// cannot — **the worse of its two sides**.
    ///
    /// A curve is no more differentiable than the least differentiable scheme
    /// reachable in it, which is the rule a composed family already follows,
    /// applied here across the changeover. Mixing a recording scheme with a
    /// refusing one refuses: half the adjoints would be frozen, and a ladder
    /// with a frozen half is not a ladder a caller can act on.
    #[must_use]
    pub fn adjoint_refusal(&self) -> Option<&'static str> {
        self.interp
            .adjoint_refusal()
            .or_else(|| self.mixed.and_then(|(long, _)| long.adjoint_refusal()))
    }

    /// The second scheme and its changeover pillar, when this curve reads
    /// under two.
    #[must_use]
    pub fn long_interpolation(&self) -> Option<(Interpolation, Date)> {
        self.mixed.map(|(s, k)| (s, self.dates[k]))
    }

    /// How this curve reads between its pillars.
    #[must_use]
    pub fn interpolation(&self) -> Interpolation {
        self.interp
    }

    /// The free pillar dates, in order.
    #[must_use]
    pub fn pillar_dates(&self) -> &[Date] {
        &self.dates
    }

    /// The stored parameters — log discount factors at the free pillars.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.log_dfs
    }

    /// This curve lifted into mode `R`.
    ///
    /// The view borrows this storage; for the passive mode it borrows the
    /// parameters too, so a value-only valuation allocates nothing per curve.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> PiecewiseView<'_, R> {
        PiecewiseView::build(self, R::lift(&self.log_dfs))
    }

    /// This curve with `params` substituted, keeping every date and year
    /// fraction. The shape is what calibration and a bumped reprice vary.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if `params` is not the same length as the
    /// curve's own parameter vector.
    pub fn with_parameters(&self, params: &[f64]) -> Result<Self, CurveError> {
        if params.len() != self.log_dfs.len() {
            return Err(CurveError::Malformed(
                "parameter vector must match the curve's pillar count",
            ));
        }
        let mut next = self.clone();
        next.log_dfs.copy_from_slice(params);
        Ok(next)
    }

    /// This curve lifted into mode `R` with pillar `index` seeded — a unit
    /// derivative there and zero elsewhere. The single-input, single-output shape
    /// the sequential calibration solve needs.
    ///
    /// # Errors
    /// [`CurveError::NoSuchParameter`] if `index` is not a pillar of this curve.
    pub fn view_seeded<R: Scalar + Seedable>(
        &self,
        index: usize,
    ) -> Result<PiecewiseView<'_, R>, CurveError> {
        if index >= self.log_dfs.len() {
            return Err(CurveError::NoSuchParameter {
                index,
                count: self.log_dfs.len(),
            });
        }
        Ok(self.view_seeding(&mut Some(index)))
    }

    /// This curve lifted into mode `R` over parameters supplied by the caller,
    /// borrowed rather than copied. See
    /// [`take_params`](take_params).
    pub(crate) fn view_with_slice<'a, R: Scalar>(
        &'a self,
        rest: &mut &'a [R],
    ) -> PiecewiseView<'a, R> {
        PiecewiseView::build(self, Cow::Borrowed(take_params(rest, self.log_dfs.len())))
    }

    /// One step of the seeded walk. See [`take_seed`].
    pub(crate) fn view_seeding<R: Scalar + Seedable>(
        &self,
        seed: &mut Option<usize>,
    ) -> PiecewiseView<'_, R> {
        let local = take_seed(seed, self.log_dfs.len());
        PiecewiseView::build(self, lift_seeded(&self.log_dfs, local))
    }

    /// The short side's knots: the pillars up to and including the changeover,
    /// or all of them on a single-scheme curve. The implicit anchor is its
    /// left end, exactly as for an unmixed curve.
    fn short_side<'a, R: Scalar>(&'a self, params: &'a [R]) -> (&'a [f64], &'a [R]) {
        match self.mixed {
            Some((_, k)) => (&self.taus[..=k], &params[..=k]),
            None => (&self.taus, params),
        }
    }

    /// The long side's knots, **shifted so the changeover pillar sits where
    /// the anchor sits on the short side** — at `(0, 0)`.
    ///
    /// The shift is what lets one solver serve both halves untouched: every
    /// scheme takes its leftmost knot to be the implicit `(0, 0)`, so
    /// subtracting the changeover's year fraction and its ordinate makes the
    /// changeover play that role. A scheme reading only *differences* between
    /// knots — every spline, and the log-linear and forward-flat readings — is
    /// unaffected by this, because the system is linear and shifting every
    /// ordinate by a constant shifts the interpolant by the same constant.
    ///
    /// The two **rate-based** schemes are the exception and it is a real one.
    /// [`BackwardFlat`] and [`LinearZero`] read `−y/τ`, a rate measured from
    /// their leftmost knot. On the long side that knot is the changeover, so
    /// the rate they hold flat or interpolate is a **forward** zero rate from
    /// the changeover rather than a spot zero rate from the reference date.
    /// That is a different quantity, and it is the one a long-end scheme
    /// arguably wants — but it is not what an unmixed curve means by those
    /// schemes, so it is stated rather than left to be discovered.
    ///
    /// [`BackwardFlat`]: Interpolation::BackwardFlat
    /// [`LinearZero`]: Interpolation::LinearZero
    fn long_ordinates<R: Scalar>(params: &[R], k: usize) -> Vec<R> {
        let y0 = params[k];
        params[k + 1..].iter().map(|y| *y - y0).collect()
    }

    /// Year fraction from this curve's reference date.
    fn tau(&self, date: Date) -> Result<f64, CurveError> {
        // The reference's day number is stored, so only `date` is decoded.
        self.tau_at_ordinal(crate::dates::ordinal(date))
    }

    /// Year fraction from this curve's reference date, by day ordinal.
    fn tau_at_ordinal(&self, ordinal: i32) -> Result<f64, CurveError> {
        year_fraction_at_ordinal(self.reference_date, self.reference_ordinal, ordinal)
    }

    /// Year fraction from this curve's reference date **under the measure it
    /// reports rates in** — the companion to [`tau`](Self::tau), which is the
    /// abscissa. Equal to it, bit for bit, on the ACT/365 default.
    fn measured_tau(&self, date: Date) -> Result<f64, CurveError> {
        year_fraction_under(self.rate_day_count, self.reference_date, date)
    }
}

/// [`PiecewiseDiscount`] lifted into one pricing mode.
///
/// Borrows the storage; owns only this mode's parameters (and for the passive
/// mode, borrows those too).
#[derive(Clone, Debug)]
pub struct PiecewiseView<'a, R: Scalar> {
    data: &'a PiecewiseDiscount,
    params: Cow<'a, [R]>,
    /// A global scheme's coefficients, solved once here and shared by every
    /// query against this view. `None` under a local scheme, which reads only
    /// the pillars bracketing a query and so has nothing to precompute.
    ///
    /// On a mixed curve this belongs to the **short** side and is solved over
    /// the anchor-to-changeover knots alone.
    coefficients: Option<std::sync::Arc<[R]>>,
    /// The long side's coefficients on a mixed curve, solved over the
    /// changeover-to-last knots alone. Neither side's solve reads the other's
    /// ordinates: that independence is what keeps the two halves from having
    /// to agree on a derivative at the join.
    long_coefficients: Option<std::sync::Arc<[R]>>,
    /// The long side's ordinates in its shifted frame, built once per lift for
    /// the same reason its taus live on the curve: a query allocates nothing.
    long_ys: Option<Vec<R>>,
}

impl<'a, R: Scalar> PiecewiseView<'a, R> {
    /// The one place a view is built: solves a global scheme's coefficients
    /// and leaves a local scheme's `None`.
    ///
    /// Every constructor routes through here so the solve cannot be forgotten
    /// on one path and silently produce a curve that reads as `LogLinear`.
    fn build(data: &'a PiecewiseDiscount, params: Cow<'a, [R]>) -> Self {
        let (short_taus, short_ys) = data.short_side(params.as_ref());
        let coefficients = data.interp.is_global().then(|| {
            data.interp
                .coefficients_on(data.plan.as_deref(), short_taus, short_ys)
        });
        // The long side, when there is one. Its leftmost knot is the
        // changeover pillar rather than the anchor, so its taus are shifted to
        // measure from there and its ordinates from that pillar's own value —
        // which is what lets one scheme's solver serve both sides unchanged.
        let long_ys = data
            .mixed
            .map(|(_, k)| PiecewiseDiscount::long_ordinates(params.as_ref(), k));
        let long_coefficients = data
            .mixed
            .zip(long_ys.as_ref())
            .and_then(|((long, _), ys)| {
                long.is_global()
                    .then(|| long.coefficients_on(data.long_plan.as_deref(), &data.long_taus, ys))
            });
        Self {
            data,
            params,
            coefficients,
            long_coefficients,
            long_ys,
        }
    }

    /// This mode's parameters. For the passive mode these are the stored ones,
    /// borrowed.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// A view over the same storage with `params` substituted — how the risk
    /// lift installs tape-registered handles without touching the storage.
    ///
    /// # Errors
    /// [`CurveError::ParameterCountMismatch`] if `params` is not one parameter
    /// per free pillar. Checked here so a wrong-length substitution fails at
    /// the seam instead of indexing out of bounds mid-valuation.
    pub fn with_parameters(data: &'a PiecewiseDiscount, params: &[R]) -> Result<Self, CurveError> {
        if params.len() != data.log_dfs.len() {
            return Err(CurveError::ParameterCountMismatch {
                expected: data.log_dfs.len(),
                given: params.len(),
            });
        }
        Ok(Self::build(data, Cow::Owned(params.to_vec())))
    }

    /// The log discount factor at `tau`, under this curve's scheme. The anchor
    /// `(0, 0)` is the implicit left end.
    fn log_df(&self, tau: f64) -> R {
        let params = self.params.as_ref();
        if let Some((long, k)) = self.data.mixed {
            let t0 = self.data.taus[k];
            if tau > t0 {
                // The long side, in its own shifted frame, lifted back by the
                // changeover's own ordinate. Both sides therefore return that
                // ordinate at the changeover itself, which is where the
                // curve's continuity comes from.
                let ys = self.long_ys.as_deref().expect("a mixed view builds them");
                return long.log_df_with(
                    &self.data.long_taus,
                    ys,
                    self.long_coefficients.as_deref(),
                    tau - t0,
                ) + params[k];
            }
        }
        let (taus, ys) = self.data.short_side(params);
        self.data
            .interp
            .log_df_with(taus, ys, self.coefficients.as_deref(), tau)
    }

    /// The discount factor at `tau`: `exp` of [`log_df`](Self::log_df), value
    /// for value, with a short-side read taken whole by
    /// [`Interpolation::df_with`].
    #[inline]
    fn df(&self, tau: f64) -> R {
        let params = self.params.as_ref();
        if let Some((_, k)) = self.data.mixed
            && tau > self.data.taus[k]
        {
            return self.log_df(tau).exponential();
        }
        let (taus, ys) = self.data.short_side(params);
        self.data
            .interp
            .df_with(taus, ys, self.coefficients.as_deref(), tau)
    }
}

impl<R: Scalar> YieldCurve<R> for PiecewiseView<'_, R> {
    fn reference_date(&self) -> Date {
        self.data.reference_date
    }

    fn discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.df(self.data.tau(date)?))
    }

    fn log_discount(&self, date: Date) -> Result<R, CurveError> {
        Ok(self.log_df(self.data.tau(date)?))
    }

    fn discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.df(self.data.tau_at_ordinal(ordinal)?))
    }

    fn log_discount_at_ordinal(&self, ordinal: i32) -> Result<R, CurveError> {
        Ok(self.log_df(self.data.tau_at_ordinal(ordinal)?))
    }

    fn rate_day_count(&self) -> DayCountFraction {
        self.data.rate_day_count
    }

    fn zero_rate(&self, date: Date) -> Result<R, CurveError> {
        // Two year fractions, and the distinction matters.
        // The abscissa locates the reading on the curve; the measure divides
        // that reading into a rate. They are the same number while the curve
        // reports under ACT/365 and differ otherwise — and only the second may
        // move, because the first parametrises pillars the caller stated.
        let abscissa = self.data.tau(date)?;
        let measured = self.data.measured_tau(date)?;
        // Guarded on the measure rather than the abscissa: a day count that
        // counts business days can return zero over a span the abscissa gives
        // a positive length to, and that is a rate with no period to accrue
        // over rather than a division by zero.
        if measured <= 0.0 {
            return Ok(R::additive_identity());
        }
        Ok(-self.log_df(abscissa) / measured)
    }

    fn forward_rate(&self, start: Date, end: Date) -> Result<R, CurveError> {
        let (t0, t1) = (self.data.tau(start)?, self.data.tau(end)?);
        let (m0, m1) = (self.data.measured_tau(start)?, self.data.measured_tau(end)?);
        if (m1 - m0).abs() < f64::EPSILON {
            return Ok(R::additive_identity());
        }
        Ok((self.log_df(t0) - self.log_df(t1)) / (m1 - m0))
    }
}

/// A forward mode that can carry a seeded unit derivative.
///
/// Separate from [`LiftParams`](crate::core::scalar::LiftParams) because seeding is meaningful only for a forward
/// mode: the passive scalar has no derivative to set, and a reverse-mode scalar
/// gets its sensitivity from tape registration rather than from a seed.
pub trait Seedable: Scalar {
    /// `value`, carrying a unit derivative in this mode's single direction.
    fn seed(value: f64) -> Self;
}

impl Seedable for crate::qad::FirstOrderForward<f64> {
    fn seed(value: f64) -> Self {
        crate::qad::FirstOrderForward::with_derivative(value, 1.0)
    }
}

impl Seedable for crate::qad::SecondOrderForward<f64> {
    fn seed(value: f64) -> Self {
        // Unit first derivative, zero second: the parameter is the independent
        // variable, so its own curvature with respect to itself is nil.
        crate::qad::SecondOrderForward::with_derivatives(value, 1.0, 0.0)
    }
}

/// Lift `stored` into mode `R`, setting a unit derivative at `seed` if one is
/// given and leaving every other parameter at a zero derivative.
///
/// The unseeded case is exactly [`Scalar::lift`], so the passive path still
/// borrows: a seeded lift is a *forward-mode* concept and the passive scalar
/// never reaches the owning branch.
pub(crate) fn lift_seeded<R: Scalar + Seedable>(
    stored: &[f64],
    seed: Option<usize>,
) -> Cow<'_, [R]> {
    let Some(i) = seed else {
        return R::lift(stored);
    };
    let mut params: Vec<R> = stored.iter().copied().map(R::from).collect();
    params[i] = R::seed(stored[i]);
    Cow::Owned(params)
}

/// One step of a *substituted* walk over a composition's parameters.
///
/// Takes this curve's own `n` parameters off the front of `rest` and leaves the
/// remainder for the curves it reads, in the order
/// [`parameter_owners`](super::family::Curve::parameter_owners) reports them —
/// the same order a seeded index counts in.
///
/// The returned slice is borrowed, so substituting costs no allocation at any
/// depth: a reverse-mode risk pass registers one
/// flat vector of handles, hands it here, and the storage is never touched.
pub(crate) fn take_params<'a, R: Scalar>(rest: &mut &'a [R], n: usize) -> &'a [R] {
    let (head, tail) = rest.split_at(n);
    *rest = tail;
    head
}

/// One step of a seeded walk over a composition's parameters.
///
/// The walk is a single flat index over every free parameter reachable from a
/// curve, in the order [`parameter_owners`](super::family::Curve::parameter_owners)
/// reports them. Each curve consumes its own parameters off the front: if the
/// index falls inside them the seed lands here, otherwise the index moves past
/// them and the curves it reads get their turn.
pub(crate) fn take_seed(seed: &mut Option<usize>, own: usize) -> Option<usize> {
    match *seed {
        Some(i) if i < own => {
            *seed = None;
            Some(i)
        }
        Some(i) => {
            *seed = Some(i - own);
            None
        }
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{CurveError, PiecewiseDiscount, PiecewiseView, YieldCurve};
    use crate::curves::interp::Interpolation;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }

    #[test]
    fn a_nan_discount_factor_is_rejected_at_construction() {
        let err = PiecewiseDiscount::from_discount_factors(r(), &[(d(2027, 1, 1), f64::NAN)])
            .expect_err("NaN must not construct a curve");
        assert_eq!(
            err,
            CurveError::NonFinite {
                what: "discount factor",
                at: Some(d(2027, 1, 1)),
            }
        );
    }

    #[test]
    fn an_infinite_discount_factor_is_rejected_at_construction() {
        let err = PiecewiseDiscount::from_discount_factors(r(), &[(d(2027, 1, 1), f64::INFINITY)])
            .expect_err("infinity must not construct a curve");
        assert!(matches!(err, CurveError::NonFinite { .. }));
    }

    #[test]
    fn a_wrong_length_substitution_is_a_typed_error_not_a_panic() {
        let c = PiecewiseDiscount::from_discount_factors(
            r(),
            &[(d(2027, 1, 1), 0.97), (d(2031, 1, 1), 0.84)],
        )
        .expect("well formed");
        let err = PiecewiseView::<f64>::with_parameters(&c, &[-0.03])
            .expect_err("one parameter for a two-pillar curve");
        assert_eq!(
            err,
            CurveError::ParameterCountMismatch {
                expected: 2,
                given: 1,
            }
        );
    }

    /// Both sides meet at the changeover and reproduce it, so the curve is
    /// continuous there — approached from either direction.
    #[test]
    fn the_two_sides_meet_at_the_changeover() {
        let r = d(2026, 1, 1);
        let pillars = [
            (d(2027, 1, 1), 0.9700_f64),
            (d(2029, 1, 1), 0.9000),
            (d(2031, 1, 1), 0.8400),
            (d(2036, 1, 1), 0.7000),
        ];
        let changeover = d(2029, 1, 1);
        for (short, long) in [
            (Interpolation::LogLinear, Interpolation::NaturalCubic),
            (Interpolation::ForwardFlat, Interpolation::MonotoneConvex),
            (Interpolation::NaturalCubic, Interpolation::LogLinear),
        ] {
            let c = PiecewiseDiscount::from_discount_factors(r, &pillars)
                .expect("well formed")
                .with_interpolation(short)
                .expect("valid")
                .with_long_interpolation(long, changeover)
                .expect("a pillar");
            let v = c.view::<f64>();
            let at: f64 = v.discount(changeover).expect("prices");
            assert!((at - 0.9000).abs() < 1e-12, "{short}/{long}: {at}");
            // Approaching from the right always lands on the pillar: the long
            // side's leftmost knot *is* the changeover, and every scheme
            // reproduces its leftmost knot.
            let after: f64 = v
                .discount(changeover + jiff::Span::new().days(1))
                .expect("p");
            assert!(
                (after - at).abs() < 1e-3,
                "{short}/{long} right {after} vs {at}"
            );
            // Approaching from the left is the short scheme's business, not
            // mixing's. `ForwardFlat` holds the *left* pillar's ordinate, so it
            // is discontinuous at every pillar of any curve and the changeover
            // is no exception. Mixing cannot confer a continuity the scheme
            // does not have; what it guarantees is that both sides reproduce
            // the changeover, which is asserted above.
            if !matches!(short, Interpolation::ForwardFlat) {
                let before: f64 = v
                    .discount(changeover - jiff::Span::new().days(1))
                    .expect("p");
                assert!(
                    (before - at).abs() < 1e-3,
                    "{short}/{long} left {before} vs {at}"
                );
            }
            // Every pillar still reproduces.
            for (date, df) in pillars {
                let got: f64 = v.discount(date).expect("prices");
                assert!((got - df).abs() < 1e-12, "{short}/{long} at {date}: {got}");
            }
        }
    }

    /// The sides are independent: a long-side ordinate cannot move the short
    /// side, and the changeover — a free parameter, unlike the anchor — moves
    /// both.
    #[test]
    fn the_sides_are_independent_and_the_changeover_is_shared() {
        let r = d(2026, 1, 1);
        let pillars = [
            (d(2027, 1, 1), 0.9700_f64),
            (d(2029, 1, 1), 0.9000),
            (d(2031, 1, 1), 0.8400),
            (d(2036, 1, 1), 0.7000),
        ];
        let build = |ys: &[f64]| {
            PiecewiseDiscount::from_discount_factors(
                r,
                &pillars
                    .iter()
                    .zip(ys)
                    .map(|((date, _), y)| (*date, y.exp()))
                    .collect::<Vec<_>>(),
            )
            .expect("well formed")
            .with_interpolation(Interpolation::NaturalCubic)
            .expect("valid")
            .with_long_interpolation(Interpolation::NaturalCubic, d(2029, 1, 1))
            .expect("a pillar")
        };
        let base: Vec<f64> = pillars.iter().map(|(_, df)| df.ln()).collect();
        let probe = d(2027, 7, 1); // strictly inside the short side
        let before: f64 = build(&base).view::<f64>().discount(probe).expect("p");

        // Move the last pillar — strictly after the changeover.
        let mut moved = base.clone();
        moved[3] -= 0.02;
        let after: f64 = build(&moved).view::<f64>().discount(probe).expect("p");
        assert_eq!(before, after, "a long-side pillar moved the short side");

        // Move the changeover itself: both sides must respond.
        let mut shifted = base.clone();
        shifted[1] -= 0.002;
        let v = build(&shifted);
        let v = v.view::<f64>();
        let short_side: f64 = v.discount(probe).expect("p");
        let long_side: f64 = v.discount(d(2033, 1, 1)).expect("p");
        let plain = build(&base);
        let plain = plain.view::<f64>();
        assert_ne!(short_side, plain.discount(probe).expect("p"));
        assert_ne!(long_side, plain.discount(d(2033, 1, 1)).expect("p"));
    }

    /// A curve declaring no second scheme reads under its one scheme
    /// throughout: it reports no changeover and reproduces every pillar.
    #[test]
    fn a_single_scheme_curve_reproduces_its_pillars() {
        let r = d(2026, 1, 1);
        let pillars = [
            (d(2027, 1, 1), 0.9700_f64),
            (d(2029, 1, 1), 0.9000),
            (d(2031, 1, 1), 0.8400),
            (d(2036, 1, 1), 0.7000),
        ];
        for scheme in Interpolation::ALL {
            let c = PiecewiseDiscount::from_discount_factors(r, &pillars)
                .expect("well formed")
                .with_interpolation(scheme)
                .expect("valid");
            assert!(c.long_interpolation().is_none());
            let v = c.view::<f64>();
            for (date, df) in pillars {
                let got: f64 = v.discount(date).expect("prices");
                assert!((got - df).abs() < 1e-12, "{scheme} at {date}: {got}");
            }
        }
    }

    /// A discount factor is the exponential of the log discount factor, bit
    /// for bit, under every scheme and on both sides of a changeover: the
    /// log-linear read that takes its exponential in the same call
    /// (`Interpolation::df_with`) answers what the two-step read answers, on
    /// the anchor, on a pillar, between pillars and past the last one.
    #[test]
    fn a_discount_factor_is_the_exponential_of_the_log_discount_factor() {
        let pillars = [
            (d(2027, 1, 1), 0.9700_f64),
            (d(2029, 1, 1), 0.9000),
            (d(2031, 1, 1), 0.8400),
            (d(2036, 1, 1), 0.7000),
        ];
        let single = Interpolation::ALL.iter().map(|&s| (s, None));
        let mixed = [
            (Interpolation::LogLinear, Some(Interpolation::NaturalCubic)),
            (Interpolation::NaturalCubic, Some(Interpolation::LogLinear)),
        ];
        let dates = [
            r(),
            d(2026, 1, 2),
            d(2026, 7, 17),
            d(2027, 1, 1),
            d(2028, 3, 15),
            d(2029, 1, 1),
            d(2029, 1, 2),
            d(2033, 9, 1),
            d(2036, 1, 1),
            d(2040, 2, 29),
        ];
        for (short, long) in single.chain(mixed) {
            let mut c = PiecewiseDiscount::from_discount_factors(r(), &pillars)
                .expect("well formed")
                .with_interpolation(short)
                .expect("valid");
            if let Some(long) = long {
                c = c
                    .with_long_interpolation(long, d(2029, 1, 1))
                    .expect("a pillar");
            }
            let v = c.view::<f64>();
            for at in dates {
                let ordinal = crate::dates::ordinal(at);
                let log: f64 = v.log_discount(at).expect("prices");
                let df: f64 = v.discount(at).expect("prices");
                let by_ordinal: f64 = v.discount_at_ordinal(ordinal).expect("prices");
                assert_eq!(
                    df.to_bits(),
                    log.exp().to_bits(),
                    "{short}/{long:?} at {at}"
                );
                assert_eq!(
                    by_ordinal.to_bits(),
                    df.to_bits(),
                    "{short}/{long:?} at {at}"
                );
            }
        }
    }

    /// A changeover that names no pillar of this curve is refused.
    #[test]
    fn a_changeover_off_the_pillars_is_refused() {
        let r = d(2026, 1, 1);
        let pillars = [(d(2027, 1, 1), 0.97_f64), (d(2029, 1, 1), 0.90)];
        let c = PiecewiseDiscount::from_discount_factors(r, &pillars).expect("well formed");
        assert!(
            c.clone()
                .with_long_interpolation(Interpolation::NaturalCubic, d(2028, 6, 1))
                .is_err(),
            "a date between pillars must not be accepted"
        );
        assert!(
            c.clone()
                .with_long_interpolation(Interpolation::NaturalCubic, d(2029, 1, 1))
                .is_err(),
            "the last pillar leaves the long side nothing to read"
        );
        assert!(
            c.with_long_interpolation(Interpolation::NaturalCubic, d(2027, 1, 1))
                .is_ok()
        );
    }
}
