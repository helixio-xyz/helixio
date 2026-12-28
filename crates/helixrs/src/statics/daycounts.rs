//! Day-count conventions — `DayCountFraction` and year-fraction helpers.
//!
//! Year fractions are deterministic functions of dates and return `f64`; the AD
//! scalar enters later, where an accrual amount multiplies a year fraction by a
//! rate.
//!
//! In saved state, the variants keep a fixed order: later additions follow
//! the original twelve, so earlier selections load unchanged.
//! Reversed ISDA, AFB, ICMA, NL/365 and BUS/252 carry a negative sign.
//! Inclusive actual counts add one even on reversed intervals. NASD parses as
//! bond basis. Supply scheduled US EOM explicitly for February adjustments.
//! Inverse dates can be non-unique on holidays and synthetic month ends.

use jiff::civil::Date;

use crate::core::convert::days_to_f64;
use crate::core::vocabulary::impl_code_vocabulary;
use crate::statics::calendars::{Calendar, add_period};
use crate::statics::conventions::Frequency;
use crate::statics::time::period::Period;

/// Year-fraction conventions, including FpML codes and explicit extensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DayCountFraction {
    /// `ACT/360` — actual days over 360.
    Act360,
    /// `ACT/365.FIXED` — actual days over 365.
    Act365Fixed,
    /// `NL/365` — actual days excluding any 29 February, over 365 (the JGB
    /// accrued basis; the no-leap variant of ACT/365.FIXED). A leap day
    /// strictly inside the window is not counted; a leap-day endpoint is
    /// treated as 28 February.
    Nl365,
    /// `30/360` — ISDA 2006 §4.16(f) bond basis. NASD aliases have no February rule.
    Thirty360,
    /// `30U/360` — SIFMA's 30/360 US for securities. The bond basis plus the
    /// February rules of an end-of-month security: when the period context
    /// states the schedule rolls on the month end, a start on the last day of
    /// February counts as the 30th, and so does an end on the last day of
    /// February when the start is one too. The end-of-month statement is
    /// [`PeriodContext::Scheduled`]'s `end_of_month`; without a context
    /// (the two-date form, [`PeriodContext::Simple`]) the February rules do not
    /// fire and the value is `30/360`'s.
    Thirty360Us,
    /// `30E/360` — Eurobond 30/360.
    ThirtyE360,
    /// `30E/360.ISDA` — 30E/360 with the ISDA end-of-month rule.
    ThirtyE360Isda,
    /// `ACT/ACT.ISDA` — actual/actual split across calendar years.
    ActActIsda,
    /// `ACT/ACT.ICMA` — actual/actual reference-period basis. A scheduled
    /// context supplies the reference period; without one the two dates are
    /// their own reference period — a period of `round(12·days/365)` months.
    ActActIcma,
    /// `ACT/ACT.AFB` — actual/actual French (AFB) basis.
    ActActAfb,
    /// `BUS/252` — business days over 252. BUS/252 is the Brazilian convention
    /// (B3, ANBIMA; ISDA's Brazil business days), so the plain
    /// [`DayCountFraction::year_fraction`] counts **BRBD** business days; pass
    /// another calendar via [`DayCountFraction::year_fraction_with_calendar`].
    Bus252,
    /// `1/1` — one per period whatever its length (FpML's `1/1`): a
    /// zero-coupon period accrues its whole rate once. A zero-length span
    /// accrues 0, and a reversed one −1.
    OnePerPeriod,
    /// `ACT/364` — Actual days over 364.
    Act364,
    /// `ACT/365.25` — Actual days over 365.25.
    Act36525,
    /// `ACT/366` — Actual days over 366.
    Act366,
    /// `ACT/360.INC` — Signed days plus one over 360.
    Act360Inclusive,
    /// `ACT/365.25.INC` — Signed days plus one over 365.25.
    Act36525Inclusive,
    /// `ACT/366.INC` — Signed days plus one over 366.
    Act366Inclusive,
    /// `30/360.ITALIAN` — February days above 27 become day 30.
    Thirty360Italian,
    /// `30/365` — Capped synthetic days over 365.
    Thirty365,
    /// `SIMPLE` — Whole months or bond basis.
    Simple,
    /// `1/1.INCLUSIVE` — Signed unit with positive equality.
    OneInclusive,
}

/// Period/schedule context a day count may need beyond the accrual dates.
///
/// Most conventions are pure functions of the two accrual dates and use
/// [`PeriodContext::Simple`]; the period-aware conventions (`ACT/ACT.ICMA`,
/// `30E/360.ISDA`, `30U/360`) query a [`PeriodContext::Scheduled`] for the
/// reference period, frequency, schedule end (maturity) and end-of-month flag.
/// Under `Simple` each of them falls back to its two-date reading: the dates
/// as their own reference period, no schedule end, no end-of-month roll.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PeriodContext {
    /// No period information — the context-free default.
    Simple,
    /// Full schedule context for the period-aware conventions.
    Scheduled {
        /// End of the schedule period containing the accrual start (the next
        /// coupon date); the reference period end for `ACT/ACT.ICMA`.
        period_end: Date,
        /// The coupon frequency (the ICMA reference-period basis divisor).
        frequency: Frequency,
        /// The schedule's maturity (end) date — used by `30E/360.ISDA` to gate
        /// the February end-of-month collapse.
        schedule_end: Date,
        /// Whether the schedule rolls on the end of the month — the SIFMA
        /// "end-of-month security" `30U/360` gates its February rules on.
        end_of_month: bool,
        /// Explicit ICMA reference-period length in days, for markets whose
        /// coupons chain in exact day steps (Turkish 91/182/364-day bonds) —
        /// the tenor step-back cannot recover those periods. `None` ⇒ recover
        /// the reference period from `period_end` minus one frequency tenor
        /// (calendar-month markets, including their stubs).
        reference_days: Option<u16>,
    },
}

impl PeriodContext {
    /// The schedule end (maturity), or `None` for [`PeriodContext::Simple`].
    pub fn schedule_end(self) -> Option<Date> {
        match self {
            PeriodContext::Simple => None,
            PeriodContext::Scheduled { schedule_end, .. } => Some(schedule_end),
        }
    }

    /// Whether the schedule rolls on the end of the month; `false` for
    /// [`PeriodContext::Simple`], which states nothing about the schedule.
    pub fn end_of_month(self) -> bool {
        match self {
            PeriodContext::Simple => false,
            PeriodContext::Scheduled { end_of_month, .. } => end_of_month,
        }
    }
}

/// Invalid reference period or unreachable date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayCountError(pub &'static str);
impl std::fmt::Display for DayCountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for DayCountError {}

/// Validated ACT/365.CANADIAN coupon reference.
#[derive(Clone, Copy, Debug)]
pub struct CanadianReference {
    start: Date,
    end: Date,
    frequency: i32,
}
impl CanadianReference {
    /// Infer the frequency of an explicit reference period.
    /// # Errors
    /// The period must round to one through twelve months.
    pub fn new(start: Date, end: Date) -> Result<Self, DayCountError> {
        let days = (end - start).get_days();
        let months = (12 * days + 182) / 365;
        if !(1..=12).contains(&months) {
            return Err(DayCountError(
                "Canadian reference must span 1 to 12 inferred months",
            ));
        }
        Ok(Self {
            start,
            end,
            frequency: 12 / months,
        })
    }
    /// Annualize the signed calendar days in the accrual.
    pub fn year_fraction(self, start: Date, end: Date) -> f64 {
        let days = (end - start).get_days();
        if days < 365 / self.frequency {
            f64::from(days) / 365.0
        } else {
            1.0 / f64::from(self.frequency)
                + f64::from(days - (self.end - self.start).get_days()) / 365.0
        }
    }
}

fn shift(date: Date, days: f64) -> Result<Date, DayCountError> {
    use crate::dates::{from_ordinal, ordinal};
    let rounded = days.round();
    let error = DayCountError("date outside representable range");
    if !(-7_400_000.0..=7_400_000.0).contains(&rounded) {
        return Err(error);
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "rounded within the calendar domain"
    )]
    let offset = rounded as i32;
    from_ordinal(ordinal(date) + offset).ok_or(error)
}

impl DayCountFraction {
    /// ACT/365.CANADIAN with explicit reference endpoints. Empty spans accrue zero.
    /// # Errors
    /// A nonempty span requires a valid reference.
    pub fn canadian_year_fraction(
        start: Date,
        end: Date,
        reference_start: Option<Date>,
        reference_end: Option<Date>,
    ) -> Result<f64, DayCountError> {
        if start == end {
            return Ok(0.0);
        }
        let (a, b) = reference_start.zip(reference_end).ok_or(DayCountError(
            "Canadian accrual requires both reference dates",
        ))?;
        Ok(CanadianReference::new(a, b)?.year_fraction(start, end))
    }

    /// ACT/365.CANADIAN fractions for adjacent coupon dates with explicit references per coupon.
    /// # Errors
    /// Reject unordered dates and missing or invalid references.
    pub fn canadian_accruals(
        dates: &[Date],
        reference_starts: &[Date],
        reference_ends: &[Date],
    ) -> Result<Vec<f64>, DayCountError> {
        if dates.len() < 2
            || dates.len() != reference_starts.len() + 1
            || reference_starts.len() != reference_ends.len()
            || dates.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(DayCountError(
                "supply ordered coupon dates and one reference pair per coupon",
            ));
        }
        dates
            .windows(2)
            .zip(reference_starts.iter().zip(reference_ends))
            .map(|(w, (&a, &b))| Ok(CanadianReference::new(a, b)?.year_fraction(w[0], w[1])))
            .collect()
    }

    /// Recover the nearest date. A matching corrected estimate wins on plateaus.
    /// # Errors
    /// Reject nonfinite or unreachable targets and unit conventions.
    pub fn year_fraction_to_date(self, start: Date, target: f64) -> Result<Date, DayCountError> {
        self.year_fraction_to_date_with_context(start, target, PeriodContext::Simple, None)
    }

    /// Recover a date using the same schedule or calendar at every step.
    /// Adjacent ties favor the search direction.
    /// # Errors
    /// Reject invalid periods, nonfinite targets, overflow and unit counters.
    pub fn year_fraction_to_date_with_context(
        self,
        start: Date,
        target: f64,
        context: PeriodContext,
        calendar: Option<&dyn Calendar>,
    ) -> Result<Date, DayCountError> {
        if !target.is_finite() || matches!(self, Self::OnePerPeriod | Self::OneInclusive) {
            return Err(DayCountError("require finite time and a dated convention"));
        }
        if self == Self::ActActIcma
            && let PeriodContext::Scheduled {
                reference_days,
                period_end,
                frequency,
                ..
            } = context
        {
            let tenor = frequency.to_period();
            if reference_days == Some(0)
                || !frequency.periods_per_year().is_finite()
                || tenor.multiplier <= 0
                || (reference_days.is_none()
                    && crate::statics::calendars::checked_add_period(
                        period_end,
                        Period::new(-tenor.multiplier, tenor.unit),
                    )
                    .is_none())
            {
                return Err(DayCountError("invalid ICMA reference period"));
            }
        }
        let measure = |d| match calendar {
            Some(cal) if self == Self::Bus252 => self.year_fraction_with_calendar(start, d, cal),
            _ => self.year_fraction_with_context(start, d, context),
        };
        let estimate = shift(start, 365.25 * target)?;
        let mut current = shift(estimate, 365.25 * (target - measure(estimate)))?;
        let mut residual = target - measure(current);
        let eps = 500.0 * f64::EPSILON;
        if residual.abs() <= 8.0 * f64::EPSILON * target.abs() {
            return Ok(current);
        }
        let direction = residual.signum();
        let step = if direction > 0.0 { 1 } else { -1 };
        // Each step advances in a single direction within the finite civil domain.
        for span in [
            jiff::Span::new().years(step),
            jiff::Span::new().months(step),
            jiff::Span::new().days(step),
        ] {
            while let Ok(next) = current.checked_add(span) {
                let remaining = target - measure(next);
                if direction * remaining < -eps {
                    break;
                }
                current = next;
                residual = remaining;
            }
        }
        if residual.abs() <= eps {
            return Ok(current);
        }
        let next = shift(current, direction)?;
        Ok(if (measure(next) - target).abs() <= residual.abs() + eps {
            next
        } else {
            current
        })
    }

    /// The constant divisor `K` for a convention that is exactly `actual_days / K`,
    /// or `None` for every convention that is not — the classification that lets
    /// an ordinal query measure time by integer subtraction. Exhaustive with no
    /// wildcard on purpose: a new convention must be classified here or the crate
    /// stops compiling, because defaulting one into the fast path would return a
    /// plausible wrong year fraction on every curve query rather than failing.
    #[inline]
    pub(crate) fn actual_basis(self) -> Option<f64> {
        match self {
            Self::Act364 => Some(364.0),
            Self::Act36525 => Some(365.25),
            Self::Act366 => Some(366.0),
            DayCountFraction::Act360 => Some(360.0),
            DayCountFraction::Act365Fixed => Some(365.0),
            DayCountFraction::Nl365
            | DayCountFraction::Thirty360
            | DayCountFraction::Thirty360Us
            | DayCountFraction::ThirtyE360
            | DayCountFraction::ThirtyE360Isda
            | DayCountFraction::ActActIsda
            | DayCountFraction::ActActIcma
            | DayCountFraction::ActActAfb
            | DayCountFraction::Bus252
            | DayCountFraction::Act360Inclusive
            | DayCountFraction::Act36525Inclusive
            | DayCountFraction::Act366Inclusive
            | DayCountFraction::Thirty360Italian
            | DayCountFraction::Thirty365
            | DayCountFraction::Simple
            | DayCountFraction::OneInclusive
            | DayCountFraction::OnePerPeriod => None,
        }
    }

    /// The FpML scheme code string (e.g. `"ACT/ACT.ISDA"`).
    pub fn code(self) -> &'static str {
        match self {
            DayCountFraction::Act360 => "ACT/360",
            DayCountFraction::Act365Fixed => "ACT/365.FIXED",
            DayCountFraction::Nl365 => "NL/365",
            DayCountFraction::Thirty360 => "30/360",
            DayCountFraction::Thirty360Us => "30U/360",
            DayCountFraction::ThirtyE360 => "30E/360",
            DayCountFraction::ThirtyE360Isda => "30E/360.ISDA",
            DayCountFraction::ActActIsda => "ACT/ACT.ISDA",
            DayCountFraction::ActActIcma => "ACT/ACT.ICMA",
            DayCountFraction::ActActAfb => "ACT/ACT.AFB",
            DayCountFraction::Bus252 => "BUS/252",
            DayCountFraction::OnePerPeriod => "1/1",
            DayCountFraction::Act364 => "ACT/364",
            DayCountFraction::Act36525 => "ACT/365.25",
            DayCountFraction::Act366 => "ACT/366",
            DayCountFraction::Act360Inclusive => "ACT/360.INC",
            DayCountFraction::Act36525Inclusive => "ACT/365.25.INC",
            DayCountFraction::Act366Inclusive => "ACT/366.INC",
            DayCountFraction::Thirty360Italian => "30/360.ITALIAN",
            DayCountFraction::Thirty365 => "30/365",
            DayCountFraction::Simple => "SIMPLE",
            DayCountFraction::OneInclusive => "1/1.INCLUSIVE",
        }
    }

    /// Whether this convention reads the period context's end-of-month flag
    /// — `30U/360` alone, whose February rules apply to an end-of-month
    /// schedule. A caller measuring outside an accrual period (a yield's time
    /// axis) hands the schedule's flag only to a convention that reads it.
    pub fn reads_end_of_month(self) -> bool {
        matches!(self, DayCountFraction::Thirty360Us)
    }

    /// Whether the context-free fraction splits additively at any interior
    /// date: `year_fraction(a, m) + year_fraction(m, b) = year_fraction(a, b)`
    /// for every `a ≤ m ≤ b`, in exact arithmetic.
    ///
    /// True where each date maps to one day number whichever end of a span it
    /// is — the actual-day counts, `30E/360` and `30E/360.ISDA` (both snap a
    /// 31st to the 30th either way) — and for `ACT/ACT.ISDA` and `BUS/252`,
    /// whose numerators are counts over the span. False for `30/360` and
    /// `30U/360`, where a 31st stays the 31st at the end of a span that did not
    /// start on a 30th, for `ACT/ACT.AFB`, and for `ACT/ACT.ICMA`, whose
    /// denominators are the span's own.
    ///
    /// A bond's yield time axis reads it: where the fraction does not split, a
    /// time is accumulated period by period.
    pub(crate) fn splits_additively(self) -> bool {
        match self {
            DayCountFraction::Act360
            | DayCountFraction::Act365Fixed
            | DayCountFraction::Nl365
            | DayCountFraction::ThirtyE360
            | DayCountFraction::ThirtyE360Isda
            | DayCountFraction::ActActIsda
            | Self::Act364
            | Self::Act36525
            | Self::Act366
            | Self::Thirty365
            | Self::Thirty360Italian
            | DayCountFraction::Bus252 => true,
            DayCountFraction::Thirty360
            | DayCountFraction::Thirty360Us
            | DayCountFraction::ActActIcma
            | DayCountFraction::ActActAfb
            | DayCountFraction::Act360Inclusive
            | DayCountFraction::Act36525Inclusive
            | DayCountFraction::Act366Inclusive
            | DayCountFraction::Simple
            | DayCountFraction::OneInclusive
            | DayCountFraction::OnePerPeriod => false,
        }
    }

    /// The accrual year fraction from `start` to `end`. ISDA and AFB negate reversed spans.
    ///
    /// This is the context-free convenience form: it is exact for all context-free conventions.
    /// `30E/360.ISDA` evaluates without the February-maturity exception (the
    /// common case), and `30U/360` without the end-of-month February rules.
    ///
    /// `ACT/ACT.ICMA` has no reference period here, so the two dates are their
    /// own: a regular
    /// coupon period is exactly its share of a year. A bond's accrual, whose
    /// reference period is the schedule's, supplies a [`PeriodContext::Scheduled`]
    /// through [`DayCountFraction::year_fraction_with_context`].
    ///
    /// For `BUS/252` this counts Brazilian (BRBD) business days, the calendar
    /// the convention belongs to; use
    /// [`DayCountFraction::year_fraction_with_calendar`] to count against
    /// another one.
    #[inline]
    pub fn year_fraction(self, start: Date, end: Date) -> f64 {
        self.year_fraction_with_context(start, end, PeriodContext::Simple)
    }

    /// Signed day numerator before annualization.
    pub fn days_between(self, start: Date, end: Date) -> i64 {
        self.days_between_with_context(start, end, PeriodContext::Simple)
    }

    /// Count with schedule maturity and US month-end adjustments.
    pub fn days_between_with_context(self, start: Date, end: Date, context: PeriodContext) -> i64 {
        match self {
            Self::Thirty360 | Self::Simple => thirty_360(start, end, Thirty360Rule::Us),
            Self::Thirty360Italian => thirty_360(start, end, Thirty360Rule::Italian),
            Self::Thirty360Us => thirty_360_us(start, end, context.end_of_month()),
            Self::ThirtyE360 | Self::Thirty365 => thirty_360(start, end, Thirty360Rule::Euro),
            Self::ThirtyE360Isda => thirty_e_360_isda(start, end, context.schedule_end()),
            Self::Nl365 => no_leap_days(start, end),
            Self::Bus252 => brazil_business_days(start, end),
            Self::OnePerPeriod => i64::from(end.cmp(&start) as i8),
            Self::OneInclusive => {
                if end < start {
                    -1
                } else {
                    1
                }
            }
            Self::Act360Inclusive | Self::Act36525Inclusive | Self::Act366Inclusive => {
                i64::from((end - start).get_days()) + 1
            }
            Self::Act360
            | Self::Act364
            | Self::Act365Fixed
            | Self::Act36525
            | Self::Act366
            | Self::ActActAfb
            | Self::ActActIsda
            | Self::ActActIcma => i64::from((end - start).get_days()),
        }
    }

    /// Count using the supplied holiday calendar for BUS/252.
    pub fn days_between_with_calendar(
        self,
        start: Date,
        end: Date,
        calendar: &dyn Calendar,
    ) -> i64 {
        if self != Self::Bus252 {
            return self.days_between(start, end);
        }
        calendar.business_days_between_inc(start, end, true, false)
    }

    /// The accrual year fraction between `start` and `end`, given the period
    /// `context` a period-aware convention may require.
    ///
    /// The context-free conventions ignore `context`. `ACT/ACT.ICMA`
    /// measures against the context's reference period, and under
    /// [`PeriodContext::Simple`] against the two dates themselves, as
    /// [`year_fraction`](Self::year_fraction) does. `30E/360.ISDA` consults the
    /// context's schedule end to suppress the day-30 collapse at a February
    /// maturity. `30U/360` applies its February rules when the context states
    /// an end-of-month schedule.
    pub fn year_fraction_with_context(self, start: Date, end: Date, context: PeriodContext) -> f64 {
        let count = || days_to_f64(self.days_between_with_context(start, end, context));
        match self {
            Self::ActActIsda => act_act_isda(start, end),
            Self::ActActIcma => act_act_icma(start, end, context),
            Self::ActActAfb => act_act_afb(start, end),
            Self::Simple
                if start.day() == end.day()
                    || (start.day() < end.day() && start.day() == start.days_in_month())
                    || (end.day() < start.day() && end.day() == end.days_in_month()) =>
            {
                f64::from(end.year() - start.year()) + f64::from(end.month() - start.month()) / 12.0
            }
            Self::Act364 => actual_days(start, end) / 364.0,
            Self::Act365Fixed => actual_days(start, end) / 365.0,
            Self::Act360 => actual_days(start, end) / 360.0,
            Self::Act36525 | Self::Act36525Inclusive => count() / 365.25,
            Self::Act366 | Self::Act366Inclusive => count() / 366.0,
            Self::Nl365 | Self::Thirty365 => count() / 365.0,
            Self::OnePerPeriod | Self::OneInclusive => count(),
            Self::Bus252 => count() / 252.0,
            Self::Thirty360
            | Self::Thirty360Us
            | Self::ThirtyE360
            | Self::ThirtyE360Isda
            | Self::Simple
            | Self::Thirty360Italian
            | Self::Act360Inclusive => count() / 360.0,
        }
    }

    /// The accrual year fraction between `start` and `end`, counting `BUS/252`
    /// business days against `calendar` (so jurisdiction holidays are excluded,
    /// not just weekends). Every other convention is a deterministic function of
    /// the two dates and ignores `calendar`, delegating to
    /// [`DayCountFraction::year_fraction`].
    pub fn year_fraction_with_calendar(
        self,
        start: Date,
        end: Date,
        calendar: &dyn Calendar,
    ) -> f64 {
        match self {
            DayCountFraction::Bus252 => {
                days_to_f64(self.days_between_with_calendar(start, end, calendar)) / 252.0
            }
            _ => self.year_fraction(start, end),
        }
    }
}

// The FpML day-count codes. Punctuated by the scheme, so matching folds case
// and nothing else: `ACT/365` is not `ACT/365.FIXED`, and is told so.
impl_code_vocabulary! {
    DayCountFraction, "day count";
    Act360         => "ACT/360";
    Act365Fixed    => "ACT/365.FIXED";
    Nl365          => "NL/365";
    Thirty360      => "30/360", ["NASD","30/360.NASD","30/360 NASD"];
    Thirty360Us    => "30U/360";
    ThirtyE360     => "30E/360";
    ThirtyE360Isda => "30E/360.ISDA";
    ActActIsda     => "ACT/ACT.ISDA";
    ActActIcma     => "ACT/ACT.ICMA";
    ActActAfb      => "ACT/ACT.AFB";
    Bus252         => "BUS/252";
    OnePerPeriod   => "1/1";
    Act364   => "ACT/364";
    Act36525   => "ACT/365.25";
    Act366   => "ACT/366";
    Act360Inclusive   => "ACT/360.INC";
    Act36525Inclusive   => "ACT/365.25.INC";
    Act366Inclusive   => "ACT/366.INC";
    Thirty360Italian   => "30/360.ITALIAN";
    Thirty365   => "30/365";
    Simple   => "SIMPLE";
    OneInclusive   => "1/1.INCLUSIVE";
}

#[inline]
fn actual_days(start: Date, end: Date) -> f64 {
    f64::from(crate::dates::ordinal(end) - crate::dates::ordinal(start))
}

/// `NL/365` day numerator: actual days minus every 29 February `d` with
/// `start < d <= end` — equivalent to mapping both dates onto a 365-day
/// no-leap serial (a leap-day endpoint collapses onto 28 February).
fn no_leap_days(start: Date, end: Date) -> i64 {
    if end < start {
        return -no_leap_days(end, start);
    }
    let mut leap_days = 0;
    for year in start.year()..=end.year() {
        if let Some(feb29) = Date::new(year, 2, 29).ok()
            && start < feb29
            && feb29 <= end
        {
            leap_days += 1;
        }
    }
    i64::from((end - start).get_days()) - leap_days
}

fn is_leap(year: i16) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_year(year: i16) -> f64 {
    if is_leap(year) { 366.0 } else { 365.0 }
}

fn last_day_of_month(d: Date) -> i8 {
    d.days_in_month()
}

#[derive(Clone, Copy)]
enum Thirty360Rule {
    Us,
    Euro,
    Italian,
}

fn thirty_360(start: Date, end: Date, rule: Thirty360Rule) -> i64 {
    let (mut d1, mut d2) = (i32::from(start.day()), i32::from(end.day()));
    let (m1, m2) = (i32::from(start.month()), i32::from(end.month()));
    let (y1, y2) = (start.year(), end.year());
    match rule {
        Thirty360Rule::Us => {
            if d1 == 31 {
                d1 = 30;
            }
            if d2 == 31 && d1 == 30 {
                d2 = 30;
            }
        }
        Thirty360Rule::Italian => {
            d1 = if m1 == 2 && d1 > 27 { 30 } else { d1.min(30) };
            d2 = if m2 == 2 && d2 > 27 { 30 } else { d2.min(30) };
        }
        Thirty360Rule::Euro => {
            if d1 == 31 {
                d1 = 30;
            }
            if d2 == 31 {
                d2 = 30;
            }
        }
    }
    i64::from(360 * i32::from(y2 - y1) + 30 * (m2 - m1) + (d2 - d1))
}

/// `30U/360` — SIFMA's *Standard Securities Calculation Methods* 30/360 US,
/// in its order: with an end-of-month security, both dates the last day of
/// February → D2 = 30; the start the last day of February → D1 = 30; then
/// D2 = 31 with D1 ∈ {30, 31} → D2 = 30; D1 = 31 → D1 = 30. Without the
/// end-of-month statement it is the bond basis.
fn thirty_360_us(start: Date, end: Date, end_of_month: bool) -> i64 {
    let last_of_february = |d: Date| d.month() == 2 && d.day() == last_day_of_month(d);
    let (mut d1, mut d2) = (i32::from(start.day()), i32::from(end.day()));
    let (m1, m2) = (i32::from(start.month()), i32::from(end.month()));
    let (y1, y2) = (start.year(), end.year());
    if end_of_month && last_of_february(start) {
        if last_of_february(end) {
            d2 = 30;
        }
        d1 = 30;
    }
    if d2 == 31 && d1 >= 30 {
        d2 = 30;
    }
    if d1 == 31 {
        d1 = 30;
    }
    i64::from(360 * i32::from(y2 - y1) + 30 * (m2 - m1) + (d2 - d1))
}

/// `30E/360.ISDA`, also quoted as the German convention. The start and end days
/// collapse to 30 on a month-end, with the ISDA exception that an end date which
/// is the last day of February is **not** collapsed when it is the schedule's
/// maturity (`termination`). With `termination == None` the exception cannot
/// fire, so every non-February-maturity date behaves as the standard rule.
fn thirty_e_360_isda(start: Date, end: Date, termination: Option<Date>) -> i64 {
    let (mut d1, mut d2) = (i32::from(start.day()), i32::from(end.day()));
    let (m1, m2) = (i32::from(start.month()), i32::from(end.month()));
    let (y1, y2) = (start.year(), end.year());
    if start.day() == last_day_of_month(start) {
        d1 = 30;
    }
    // End-of-month collapse, suppressed for a February maturity.
    let end_is_feb_maturity = end.month() == 2 && termination == Some(end);
    if end.day() == last_day_of_month(end) && !end_is_feb_maturity {
        d2 = 30;
    }
    i64::from(360 * i32::from(y2 - y1) + 30 * (m2 - m1) + (d2 - d1))
}

/// `ACT/ACT.ICMA` reference-period basis. Requires a [`PeriodContext::Scheduled`]
/// — the accrual days divided by the coupon frequency times the days in the
/// notional reference period that the accrual falls in. The reference period is
/// recovered from the next coupon date (`period_end`) stepped back by one
/// frequency tenor. Without a schedule context the two dates are their own
/// reference period ([`act_act_icma_two_date`]).
///
/// Note: this implements the single-reference-period basis (regular periods and
/// stubs within one reference period). A bond supplies its ICMA context per
/// coupon period, and its multi-period time measure walks the schedule so
/// on-schedule spans never need more than one reference period per call; a
/// fixed-rate leg measures its short stubs against the schedule's own tenor
/// (`cashflows::legs::period_accruals`). Long stubs spanning multiple
/// reference periods within a single accrual period are a known limitation.
fn act_act_icma(start: Date, end: Date, context: PeriodContext) -> f64 {
    if start == end {
        return 0.0;
    }
    match context {
        PeriodContext::Simple => act_act_icma_two_date(start, end),
        PeriodContext::Scheduled {
            period_end,
            frequency,
            reference_days,
            end_of_month,
            ..
        } => {
            // Day-chained markets: the reference period is the exact chain
            // step, which no calendar-tenor step-back can reconstruct.
            let ref_days = if let Some(days) = reference_days {
                f64::from(days.max(1))
            } else {
                let tenor = frequency.to_period();
                let mut ref_start =
                    add_period(period_end, Period::new(-tenor.multiplier, tenor.unit));
                // An end-of-month schedule steps back month end to month end:
                // 28 Feb steps back to 31 Aug, not 28 Aug.
                if end_of_month && period_end.day() == last_day_of_month(period_end) {
                    ref_start = ref_start.last_of_month();
                }
                actual_days(ref_start, period_end)
            };
            actual_days(start, end) / (frequency.periods_per_year() * ref_days)
        }
    }
}

/// `ACT/ACT.ICMA` between two dates with no reference period: the dates are
/// their own reference period. The period is `round(12·days/365)` months,
/// so a regular coupon period is exactly its share of a year; a span shorter
/// than half a month takes a one-year reference instead.
///
/// The general rule also chains whole periods where the second date overruns
/// the reference; with the dates as their own reference it never does.
fn act_act_icma_two_date(start: Date, end: Date) -> f64 {
    if start > end {
        return -act_act_icma_two_date(end, start);
    }
    if start == end {
        return 0.0;
    }
    let days = actual_days(start, end);
    let months = (12.0 * days / 365.0).round();
    if months > 0.0 {
        // `period · days / days(reference)` with the reference the dates
        // themselves: the period alone.
        return months / 12.0;
    }
    let length = start.checked_add(jiff::Span::new().years(1)).map_or_else(
        |_| days_in_year(start.year()),
        |next| actual_days(start, next),
    );
    days / length
}

fn act_act_isda(start: Date, end: Date) -> f64 {
    if end < start {
        return -act_act_isda(end, start);
    }
    if start == end {
        return 0.0;
    }
    let (y1, y2) = (start.year(), end.year());
    if y1 == y2 {
        return f64::from((end - start).get_days()) / days_in_year(y1);
    }
    let start_of_y1_next = Date::new(y1 + 1, 1, 1).unwrap();
    let start_of_y2 = Date::new(y2, 1, 1).unwrap();
    let first = f64::from((start_of_y1_next - start).get_days()) / days_in_year(y1);
    let last = f64::from((end - start_of_y2).get_days()) / days_in_year(y2);
    first + last + f64::from(y2 - y1 - 1)
}

fn act_act_afb(start: Date, end: Date) -> f64 {
    if end < start {
        return -act_act_afb(end, start);
    }
    if start == end {
        return 0.0;
    }
    // Count whole years backward from `end`, then divide the remainder by 366 if
    // a 29 February falls in the residual stub, else 365.
    let mut whole_years = 0i32;
    let mut cursor = end;
    while cursor.year() > start.year() {
        let back = subtract_one_year(cursor);
        if back < start {
            break;
        }
        whole_years += 1;
        cursor = back;
    }
    let denom = if stub_contains_feb29(start, cursor) {
        366.0
    } else {
        365.0
    };
    f64::from(whole_years) + f64::from((cursor - start).get_days()) / denom
}

fn subtract_one_year(d: Date) -> Date {
    let y = d.year() - 1;
    // 28 Feb steps back onto 29 Feb in a leap year, and 29 Feb onto 28 Feb in
    // a common one: the AFB step back a year, which keeps a year whole.
    if d.month() == 2 && d.day() == 28 && is_leap(y) {
        return Date::new(y, 2, 29).unwrap();
    }
    Date::new(y, d.month(), d.day())
        .ok()
        .unwrap_or_else(|| Date::new(y, d.month(), 28).unwrap())
}

fn stub_contains_feb29(start: Date, end: Date) -> bool {
    let mut y = start.year();
    while y <= end.year() {
        if is_leap(y)
            && let Some(feb29) = Date::new(y, 2, 29).ok()
            && feb29 >= start
            && feb29 < end
        {
            return true;
        }
        y += 1;
    }
    false
}

/// Brazilian business days including the original start in either direction, using the calendar BUS/252
/// is defined on. Before 2000 and after the table's last year BRBD keeps only
/// its weekend mask, so the count there is the weekday count.
fn brazil_business_days(start: Date, end: Date) -> i64 {
    use crate::statics::calendars::BusinessCenter;
    BusinessCenter::Brbd
        .calendar()
        .business_days_between_inc(start, end, true, false)
}

#[cfg(test)]
mod tests {
    /// Every day-count convention, for exhaustive round-trip tests.
    const ALL_CONVENTIONS: [DayCountFraction; 22] = [
        DayCountFraction::Act360,
        DayCountFraction::Act365Fixed,
        DayCountFraction::Nl365,
        DayCountFraction::Thirty360,
        DayCountFraction::Thirty360Us,
        DayCountFraction::ThirtyE360,
        DayCountFraction::ThirtyE360Isda,
        DayCountFraction::ActActIsda,
        DayCountFraction::ActActIcma,
        DayCountFraction::ActActAfb,
        DayCountFraction::Bus252,
        DayCountFraction::OnePerPeriod,
        DayCountFraction::Act364,
        DayCountFraction::Act36525,
        DayCountFraction::Act366,
        DayCountFraction::Act360Inclusive,
        DayCountFraction::Act36525Inclusive,
        DayCountFraction::Act366Inclusive,
        DayCountFraction::Thirty360Italian,
        DayCountFraction::Thirty365,
        DayCountFraction::Simple,
        DayCountFraction::OneInclusive,
    ];

    use super::*;

    #[test]
    fn signed_numerators_and_fixed_denominators() {
        use DayCountFraction as D;
        let start = d(2032, 2, 28);
        for (dc, basis, extra) in [
            (D::Act364, 364.0, 0),
            (D::Act36525, 365.25, 0),
            (D::Act366, 366.0, 0),
            (D::Act360Inclusive, 360.0, 1),
            (D::Act36525Inclusive, 365.25, 1),
            (D::Act366Inclusive, 366.0, 1),
        ] {
            for (end, delta) in [
                (d(2032, 2, 27), -1),
                (start, 0),
                (d(2032, 2, 29), 1),
                (d(2032, 3, 1), 2),
            ] {
                assert_eq!(dc.days_between(start, end), delta + extra);
                assert_eq!(
                    dc.year_fraction(start, end),
                    days_to_f64(delta + extra) / basis
                );
            }
            assert_eq!(dc.actual_basis(), (extra == 0).then_some(basis));
        }
    }

    #[test]
    fn canadian_threshold_and_coupon_references() {
        use DayCountFraction as D;
        let a = d(2031, 7, 1);
        let b = d(2032, 1, 1);
        let reference = CanadianReference::new(a, b).unwrap();
        for (days, expected) in [
            (181, 181.0 / 365.0),
            (182, 0.5 - 2.0 / 365.0),
            (184, 0.5),
            (218, 0.5 + 34.0 / 365.0),
        ] {
            assert_eq!(
                reference.year_fraction(a, a + jiff::Span::new().days(days)),
                expected
            );
        }
        assert_eq!(D::canadian_year_fraction(a, a, None, None), Ok(0.0));
        assert!(D::canadian_year_fraction(a, b, None, Some(b)).is_err());
        for end in [a, d(2031, 6, 30), d(2031, 7, 13), d(2032, 9, 1)] {
            assert!(CanadianReference::new(a, end).is_err());
        }
        let amounts =
            D::canadian_accruals(&[a, b, d(2032, 2, 1)], &[a, b], &[b, d(2032, 7, 1)]).unwrap();
        assert_eq!(amounts[0] * 730.0, 365.0);
        assert_eq!(amounts[1] * 730.0, 62.0);
        assert!(D::canadian_accruals(&[a, b], &[], &[]).is_err());
    }

    #[test]
    fn synthetic_and_unit_counts() {
        use DayCountFraction as D;
        let end = d(2032, 3, 31);
        for (day, days) in [(27, 33), (28, 30), (29, 30)] {
            let start = d(2032, 2, day);
            assert_eq!(D::Thirty360Italian.days_between(start, end), days);
            assert_eq!(D::Thirty360Italian.days_between(end, start), -days);
        }
        let a = d(2031, 2, 28);
        let b = d(2031, 3, 31);
        assert_eq!(D::Simple.days_between(a, b), 33);
        assert_eq!(D::Simple.year_fraction(a, b), 1.0 / 12.0);
        assert_eq!(D::Simple.year_fraction(d(2031, 2, 27), b), 34.0 / 360.0);
        assert_eq!(D::Thirty365.year_fraction(a, b), 32.0 / 365.0);
        for alias in ["NASD", "30/360.NASD", "30/360 NASD"] {
            let dc = alias.parse::<D>().unwrap();
            assert_eq!(dc.code(), "30/360");
            assert_eq!(dc.days_between(a, b), dc.days_between(a, d(2031, 4, 1)));
        }
        for (x, y, old, new) in [(a, b, 1, 1), (a, a, 0, 1), (b, a, -1, -1)] {
            assert_eq!(D::OnePerPeriod.days_between(x, y), old);
            assert_eq!(D::OneInclusive.days_between(x, y), new);
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn stable_day_count_bytes() {
        let old = [
            "ACT/360",
            "ACT/365.FIXED",
            "NL/365",
            "30/360",
            "30U/360",
            "30E/360",
            "30E/360.ISDA",
            "ACT/ACT.ISDA",
            "ACT/ACT.ICMA",
            "ACT/ACT.AFB",
            "BUS/252",
            "1/1",
        ];
        for (index, dc) in ALL_CONVENTIONS.into_iter().enumerate() {
            if index < old.len() {
                assert_eq!(dc.code(), old[index]);
            }
            let bytes = postcard::to_allocvec(&dc).unwrap();
            assert_eq!(bytes, [u8::try_from(index).unwrap()]);
            assert_eq!(
                postcard::from_bytes::<DayCountFraction>(&bytes).unwrap(),
                dc
            );
        }
    }

    #[test]
    fn reversed_business_days_include_the_original_start() {
        let monday = d(2032, 3, 1);
        let sunday = d(2032, 2, 29);
        assert_eq!(DayCountFraction::Bus252.days_between(monday, sunday), -1);
        assert_eq!(DayCountFraction::Bus252.days_between(sunday, monday), 0);
    }

    #[test]
    fn bounded_recovery() {
        use DayCountFraction as D;
        let a = d(2032, 3, 1);
        assert_eq!(
            D::Act364.year_fraction_to_date(a, -2.0 / 364.0),
            Ok(d(2032, 2, 28))
        );
        assert_eq!(
            D::Act360.year_fraction_to_date(a, 0.5 / 360.0),
            Ok(d(2032, 3, 2))
        );
        assert_eq!(
            D::Nl365.year_fraction_to_date(a, -1.0 / 365.0),
            Ok(d(2032, 2, 29))
        );
        assert_eq!(
            D::Bus252.year_fraction_to_date(d(2026, 6, 4), 0.0),
            Ok(d(2026, 6, 4))
        );
        assert!(D::Act364.year_fraction_to_date(Date::MAX, 1.0).is_err());
        assert!(D::OneInclusive.year_fraction_to_date(a, 1.0).is_err());
        for t in [f64::NAN, f64::INFINITY, f64::MAX] {
            assert!(D::Act364.year_fraction_to_date(a, t).is_err());
        }
        let context = PeriodContext::Scheduled {
            period_end: d(2032, 7, 1),
            frequency: Frequency::SemiAnnual,
            schedule_end: d(2034, 7, 1),
            end_of_month: false,
            reference_days: Some(183),
        };
        assert_eq!(
            D::ActActIcma.year_fraction_to_date_with_context(a, 31.0 / 366.0, context, None),
            Ok(d(2032, 4, 1))
        );
    }

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    // NL/365 no-leap convention: a leap day
    // strictly inside the window is skipped; leap-free windows equal
    // ACT/365.FIXED; a 29 February endpoint collapses onto 28 February.
    #[test]
    fn nl365_skips_leap_days_and_collapses_leap_endpoints() {
        let yf = |a, b| DayCountFraction::Nl365.year_fraction(a, b);
        // Leap day inside the window: one fewer than the calendar count.
        assert_eq!(yf(d(2027, 12, 20), d(2028, 6, 20)), 182.0 / 365.0);
        // Leap-free window equals ACT/365.FIXED (the JGB accrual window).
        assert_eq!(yf(d(2026, 6, 20), d(2026, 7, 24)), 34.0 / 365.0);
        assert_eq!(
            yf(d(2026, 6, 20), d(2026, 7, 24)),
            DayCountFraction::Act365Fixed.year_fraction(d(2026, 6, 20), d(2026, 7, 24))
        );
        // No-leap boundary semantics: Feb-28 -> Feb-29 counts zero; Feb-29 ->
        // Mar-1 counts one.
        assert_eq!(yf(d(2028, 2, 28), d(2028, 2, 29)), 0.0);
        assert_eq!(yf(d(2028, 2, 29), d(2028, 3, 1)), 1.0 / 365.0);
        // Whole no-leap years are exact multiples: 4 leap-to-leap years and an
        // 11-year window spanning the 2028/2032/2036 leap days.
        assert_eq!(yf(d(2024, 2, 29), d(2028, 2, 29)), 4.0);
        assert_eq!(yf(d(2026, 1, 1), d(2037, 1, 1)), 11.0);
    }

    #[test]
    fn nl365_parses_and_ignores_context() {
        assert_eq!(
            "NL/365".parse::<DayCountFraction>().unwrap(),
            DayCountFraction::Nl365
        );
        assert_eq!(DayCountFraction::Nl365.code(), "NL/365");
        // Context-free: any context yields the bare value, never an error.
        let with_ctx = DayCountFraction::Nl365.year_fraction_with_context(
            d(2027, 12, 20),
            d(2028, 6, 20),
            PeriodContext::Scheduled {
                period_end: d(2028, 6, 20),
                frequency: Frequency::SemiAnnual,
                schedule_end: d(2036, 6, 20),
                end_of_month: false,
                reference_days: None,
            },
        );
        assert_eq!(with_ctx, 182.0 / 365.0);
        // Telescoping: daily fractions sum exactly across the leap day.
        let (a, b, c) = (d(2028, 2, 28), d(2028, 2, 29), d(2028, 3, 1));
        let daily = DayCountFraction::Nl365.year_fraction(a, b)
            + DayCountFraction::Nl365.year_fraction(b, c);
        assert_eq!(daily, DayCountFraction::Nl365.year_fraction(a, c));
    }

    #[test]
    fn context_free_year_fractions_match_golden_values() {
        // Reference fractions for the seven context-free conventions.
        // 30E/360.ISDA is included in its two-arg (no-maturity) form, which
        // differs from the maturity-aware form only at a February maturity.
        let pairs = [
            (d(2025, 1, 1), d(2025, 7, 1)),
            (d(2024, 1, 1), d(2026, 1, 1)),
            (d(2024, 2, 28), d(2024, 3, 31)),
            (d(2026, 1, 31), d(2026, 2, 28)),
            (d(2026, 8, 31), d(2027, 2, 28)),
        ];
        // Expected values, indexed by convention then by the `pairs` order above.
        let expected: &[(DayCountFraction, [f64; 5])] = &[
            (
                DayCountFraction::Act360,
                [
                    0.502777777777778,
                    2.030555555555555,
                    0.088888888888889,
                    0.077777777777778,
                    0.502777777777778,
                ],
            ),
            (
                DayCountFraction::Act365Fixed,
                [
                    0.495890410958904,
                    2.002739726027397,
                    0.087671232876712,
                    0.076712328767123,
                    0.495890410958904,
                ],
            ),
            (
                DayCountFraction::Thirty360,
                [
                    0.5,
                    2.0,
                    0.091666666666667,
                    0.077777777777778,
                    0.494444444444444,
                ],
            ),
            (
                DayCountFraction::ThirtyE360,
                [
                    0.5,
                    2.0,
                    0.088888888888889,
                    0.077777777777778,
                    0.494444444444444,
                ],
            ),
            (
                DayCountFraction::ActActIsda,
                [
                    0.495890410958904,
                    2.0,
                    0.087431693989071,
                    0.076712328767123,
                    0.495890410958904,
                ],
            ),
            (
                DayCountFraction::ActActAfb,
                [
                    0.495890410958904,
                    2.0,
                    0.087431693989071,
                    0.076712328767123,
                    0.495890410958904,
                ],
            ),
            // BUS/252 counts Brazilian (BRBD) business days: 122, 505, 22, 18
            // and 122 days, where the weekday count pinned here before was 129,
            // 523, 23, 20 and 130 — the holidays it ignored.
            (
                DayCountFraction::Bus252,
                [
                    0.484126984126984,
                    2.003968253968254,
                    0.087301587301587,
                    0.071428571428571,
                    0.484126984126984,
                ],
            ),
            (
                DayCountFraction::ThirtyE360Isda,
                [0.5, 2.0, 0.088888888888889, 0.083333333333333, 0.5],
            ),
        ];
        for (dc, vals) in expected {
            for (i, (s, e)) in pairs.iter().enumerate() {
                assert!(
                    (dc.year_fraction(*s, *e) - vals[i]).abs() < 1e-12,
                    "{dc} {s}..{e}: got {}, want {}",
                    dc.year_fraction(*s, *e),
                    vals[i]
                );
            }
        }
    }

    fn sched(period_end: Date, freq: Frequency, schedule_end: Date) -> PeriodContext {
        PeriodContext::Scheduled {
            period_end,
            frequency: freq,
            schedule_end,
            end_of_month: false,
            reference_days: None,
        }
    }

    #[test]
    fn one_per_period_whatever_the_length() {
        let one = DayCountFraction::OnePerPeriod;
        assert_eq!(one.year_fraction(d(2026, 1, 1), d(2036, 1, 1)), 1.0);
        assert_eq!(one.year_fraction(d(2026, 1, 1), d(2026, 1, 2)), 1.0);
        assert_eq!(one.year_fraction(d(2026, 1, 1), d(2026, 1, 1)), 0.0);
        assert_eq!(one.year_fraction(d(2026, 1, 2), d(2026, 1, 1)), -1.0);
        assert_eq!("1/1".parse::<DayCountFraction>(), Ok(one));
    }

    #[test]
    fn context_free_ignores_context_and_never_errors() {
        // Every context-free convention returns the two-arg value under Simple
        // context and never errors regardless of the context supplied.
        let (s, e) = (d(2025, 1, 1), d(2025, 7, 1));
        let ctx = sched(d(2025, 7, 1), Frequency::SemiAnnual, d(2030, 1, 1));
        for dc in [
            DayCountFraction::Act360,
            DayCountFraction::Act365Fixed,
            DayCountFraction::Thirty360,
            DayCountFraction::ThirtyE360,
            DayCountFraction::ActActIsda,
            DayCountFraction::ActActAfb,
            DayCountFraction::Bus252,
        ] {
            let plain = dc.year_fraction(s, e);
            assert_eq!(
                dc.year_fraction_with_context(s, e, PeriodContext::Simple),
                plain
            );
            assert_eq!(dc.year_fraction_with_context(s, e, ctx), plain);
        }
    }

    #[test]
    fn icma_between_two_dates_without_reference_dates() {
        // Independently computed ICMA year fractions with no reference dates:
        // the dates are their own reference period.
        let table = [
            ((2026, 1, 15), (2026, 7, 15), 0.5),
            ((2026, 3, 1), (2026, 4, 20), 0.166_666_666_666_666_63),
            ((2026, 3, 1), (2026, 11, 20), 0.75),
            ((2026, 6, 10), (2026, 6, 16), 0.016_438_356_164_383_56),
            ((2026, 1, 15), (2029, 1, 15), 3.0),
            ((2025, 12, 31), (2026, 6, 30), 0.5),
            ((2024, 2, 1), (2025, 8, 1), 1.5),
            ((2026, 1, 15), (2027, 1, 15), 1.0),
        ];
        for ((y1, m1, d1), (y2, m2, d2), want) in table {
            let (s, e) = (d(y1, m1, d1), d(y2, m2, d2));
            let bare = DayCountFraction::ActActIcma.year_fraction(s, e);
            let simple = DayCountFraction::ActActIcma.year_fraction_with_context(
                s,
                e,
                PeriodContext::Simple,
            );
            assert!(
                (bare - want).abs() < 1e-15,
                "{s}..{e}: {bare} vs the reference {want}"
            );
            assert_eq!(bare, simple, "{s}..{e}: one answer to one question");
        }
        // Not the ISDA split.
        let (s, e) = (d(2026, 1, 15), d(2026, 7, 15));
        assert!((DayCountFraction::ActActIsda.year_fraction(s, e) - 181.0 / 365.0).abs() < 1e-15);
    }

    #[test]
    fn icma_regular_period_reduces_to_inverse_frequency() {
        // A regular semiannual period: start..end == the reference period, so the
        // ICMA basis is exactly 1/2.
        let start = d(2025, 1, 15);
        let end = d(2025, 7, 15);
        let ctx = sched(end, Frequency::SemiAnnual, d(2030, 1, 15));
        let yf = DayCountFraction::ActActIcma.year_fraction_with_context(start, end, ctx);
        assert!((yf - 0.5).abs() < 1e-12, "got {yf}");
        // Quarterly regular period reduces to 1/4.
        let q_end = d(2025, 4, 15);
        let q_ctx = sched(q_end, Frequency::Quarterly, d(2030, 1, 15));
        let q =
            DayCountFraction::ActActIcma.year_fraction_with_context(d(2025, 1, 15), q_end, q_ctx);
        assert!((q - 0.25).abs() < 1e-12, "got {q}");
    }

    #[test]
    fn icma_stub_uses_reference_period_not_accrual() {
        // A short first stub accruing only part of a semiannual reference period.
        // Reference period is [Jan15, Jul15] (181 days); the stub Apr15..Jul15 is
        // 91 days → 91 / (2 · 181), which differs from the ISDA split.
        let start = d(2025, 4, 15);
        let end = d(2025, 7, 15);
        let ctx = sched(end, Frequency::SemiAnnual, d(2030, 1, 15));
        let yf = DayCountFraction::ActActIcma.year_fraction_with_context(start, end, ctx);
        let ref_days = f64::from((d(2025, 7, 15) - d(2025, 1, 15)).get_days());
        let expected = f64::from((end - start).get_days()) / (2.0 * ref_days);
        assert!((yf - expected).abs() < 1e-12, "got {yf}, want {expected}");
        // The reference-period basis is NOT the accrual-only ISDA value.
        assert!((yf - DayCountFraction::ActActIsda.year_fraction(start, end)).abs() > 1e-6);
    }

    #[test]
    fn thirty_e_360_isda_february_maturity_exception() {
        // Period ending on the last day of February.
        let start = d(2025, 8, 31);
        let end = d(2026, 2, 28); // 2026 not leap; 28 is the last day of Feb
        // Regular period end (not maturity): Feb collapses to 30.
        let regular = sched(end, Frequency::SemiAnnual, d(2030, 1, 1));
        let yf_regular =
            DayCountFraction::ThirtyE360Isda.year_fraction_with_context(start, end, regular);
        assert!((yf_regular - 0.5).abs() < 1e-12, "got {yf_regular}"); // d1=30,d2=30
        // Maturity in February: the collapse is suppressed, end day stays 28.
        let at_maturity = sched(end, Frequency::SemiAnnual, end);
        let yf_mat =
            DayCountFraction::ThirtyE360Isda.year_fraction_with_context(start, end, at_maturity);
        // d1 = 30 (Aug 31 collapses), d2 = 28 (Feb maturity NOT collapsed):
        // 360·(2026−2025) + 30·(2−8) + (28−30) = 360 − 180 − 2 = 178.
        let manual = 178.0 / 360.0;
        assert!(
            (yf_mat - manual).abs() < 1e-12,
            "got {yf_mat}, want {manual}"
        );
        assert!(
            yf_mat != yf_regular,
            "maturity exception must change the result"
        );
    }

    #[test]
    fn thirty_e_360_isda_non_february_month_end_unaffected_by_context() {
        // April 30 month-end collapses to 30 whether or not it is the maturity.
        let start = d(2025, 10, 31);
        let end = d(2026, 4, 30);
        let simple = DayCountFraction::ThirtyE360Isda.year_fraction(start, end);
        let as_maturity = DayCountFraction::ThirtyE360Isda.year_fraction_with_context(
            start,
            end,
            sched(end, Frequency::SemiAnnual, end),
        );
        assert_eq!(simple, as_maturity);
        assert!((simple - 0.5).abs() < 1e-12);
    }

    #[test]
    fn thirty360_variants_match_reference_values() {
        // USA / European / German (30E/360 ISDA) conventions over day-31,
        // end-of-February, and end-of-month edge cases.
        // (start, end, expected_year_fraction)
        // USA == helixio Thirty360 (30/360)
        let usa: &[(Date, Date, f64)] = &[
            (d(2026, 1, 30), d(2026, 1, 31), 0.0), // 30->31, both 30: zero
            (d(2026, 1, 15), d(2026, 1, 31), 16.0 / 360.0), // 15->31 (d2 stays 31)
            (d(2026, 8, 31), d(2027, 2, 28), 178.0 / 360.0), // 31->Feb28
        ];
        for &(s, e, exp) in usa {
            assert!(
                (DayCountFraction::Thirty360.year_fraction(s, e) - exp).abs() < 1e-12,
                "USA {s}..{e}"
            );
        }
        // European == helixio ThirtyE360 (30E/360): both 31s clamp to 30.
        let euro: &[(Date, Date, f64)] = &[
            (d(2026, 1, 31), d(2026, 7, 31), 0.5),          // both 31 -> 30
            (d(2026, 1, 15), d(2026, 1, 31), 15.0 / 360.0), // d2 31 -> 30
        ];
        for &(s, e, exp) in euro {
            assert!(
                (DayCountFraction::ThirtyE360.year_fraction(s, e) - exp).abs() < 1e-12,
                "Euro {s}..{e}"
            );
        }
        // German (30E/360.ISDA), no maturity: month-ends (incl Feb) collapse to 30.
        let german: &[(Date, Date, f64)] = &[
            (d(2024, 2, 29), d(2024, 8, 31), 0.5), // leap Feb29 -> 30, Aug31 -> 30
            (d(2026, 1, 31), d(2026, 2, 28), 30.0 / 360.0), // Feb28 -> 30 (no maturity)
        ];
        for &(s, e, exp) in german {
            assert!(
                (DayCountFraction::ThirtyE360Isda.year_fraction(s, e) - exp).abs() < 1e-12,
                "German {s}..{e}: got {}",
                DayCountFraction::ThirtyE360Isda.year_fraction(s, e)
            );
        }
    }

    #[test]
    fn act360_half_year() {
        let start = d(2026, 1, 1);
        let end = start + jiff::Span::new().days(180);
        assert!((DayCountFraction::Act360.year_fraction(start, end) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn codes_match_fpml() {
        assert_eq!(DayCountFraction::ActActIsda.code(), "ACT/ACT.ISDA");
        assert_eq!(DayCountFraction::Act365Fixed.code(), "ACT/365.FIXED");
        assert_eq!(DayCountFraction::ThirtyE360Isda.to_string(), "30E/360.ISDA");
    }

    #[test]
    fn signed_actual_actual() {
        use DayCountFraction::{ActActAfb, ActActIsda};
        for rule in [ActActAfb, ActActIsda] {
            let a = d(2028, 2, 28);
            let b = d(2028, 3, 1);
            assert_eq!(rule.year_fraction(a, a), 0.);
            assert_eq!(rule.year_fraction(a, b), 2. / 366.);
            assert_eq!(rule.year_fraction(b, a), -2. / 366.);
            let c = d(2027, 12, 31);
            let x = d(2028, 1, 2);
            let expected = if rule == ActActAfb {
                2. / 365.
            } else {
                1. / 365. + 1. / 366.
            };
            assert_eq!(
                rule.year_fraction_with_context(x, c, PeriodContext::Simple),
                -expected
            );
        }
    }

    #[test]
    fn act_act_isda_full_non_leap_year() {
        let yf = DayCountFraction::ActActIsda.year_fraction(d(2025, 1, 1), d(2026, 1, 1));
        assert!((yf - 1.0).abs() < 1e-12);
    }

    #[test]
    fn bus252_counts_brazilian_business_days() {
        // Mon 2026-06-01 to Mon 2026-06-08: 5 weekdays, less Corpus Christi
        // (Thu 2026-06-04), a Brazilian holiday.
        let yf = DayCountFraction::Bus252.year_fraction(d(2026, 6, 1), d(2026, 6, 8));
        assert!((yf - 4.0 / 252.0).abs() < 1e-12);
        // A Brazilian year from 8 Oct 2026: 250 business days.
        let year = DayCountFraction::Bus252.year_fraction(d(2026, 10, 8), d(2027, 10, 8));
        assert!((year - 250.0 / 252.0).abs() < 1e-12);
    }

    #[test]
    fn every_code_round_trips() {
        for dc in ALL_CONVENTIONS {
            assert_eq!(dc.code().parse::<DayCountFraction>().unwrap(), dc);
        }
        assert!("NOPE".parse::<DayCountFraction>().is_err());
    }

    #[test]
    fn bus252_with_calendar_excludes_holidays() {
        use crate::statics::calendars::BusinessCenter;

        // 2024-07-01 (Mon) .. 2024-07-08 (Mon): five weekdays, but US federal
        // settlement closes Independence Day (Thu 2024-07-04), so a jurisdiction
        // count is one less than the weekday-only count.
        let start = d(2024, 7, 1);
        let end = d(2024, 7, 8);
        let us = BusinessCenter::Usny.calendar();

        // No Brazilian holiday that week, so the default (BRBD) count is five.
        let brazilian = DayCountFraction::Bus252.year_fraction(start, end);
        let with_cal =
            DayCountFraction::Bus252.year_fraction_with_calendar(start, end, us.as_ref());

        assert!((brazilian - 5.0 / 252.0).abs() < 1e-12);
        assert!((with_cal - 4.0 / 252.0).abs() < 1e-12);

        // A non-BUS/252 convention ignores the calendar argument entirely.
        let euta = BusinessCenter::Euta.calendar();
        assert_eq!(
            DayCountFraction::Act360.year_fraction_with_calendar(start, end, euta.as_ref()),
            DayCountFraction::Act360.year_fraction(start, end),
        );
    }

    /// Direct and context-based day counts must agree bit for bit.
    ///
    /// Bit-equality, not an epsilon: an epsilon test would pass even if the
    /// delegation and the direct arm computed genuinely different things that
    /// happened to land close. The date grid deliberately spans leap days, month
    /// ends, year boundaries and multi-decade spans — the cases where the
    /// day-of-month-normalizing and leap-aware conventions diverge from each other.
    #[test]
    fn convenience_form_is_bit_identical_to_context_delegation() {
        let dates = [
            (2024, 2, 28),
            (2024, 2, 29),
            (2024, 3, 1), // leap day, both sides
            (2023, 2, 28),
            (2023, 3, 1), // non-leap February
            (2026, 1, 31),
            (2026, 2, 28),
            (2026, 4, 30), // month ends
            (2026, 12, 31),
            (2027, 1, 1), // year boundary
            (2026, 5, 20),
            (2031, 6, 1),
            (2046, 8, 15),
            (2066, 5, 20), // long spans
        ];
        let dates: Vec<Date> = dates
            .iter()
            .map(|&(y, m, d)| Date::new(y, m, d).unwrap())
            .collect();

        for dc in ALL_CONVENTIONS {
            for &start in &dates {
                for &end in &dates {
                    if end < start {
                        continue;
                    }
                    let direct = dc.year_fraction(start, end);
                    let delegated =
                        dc.year_fraction_with_context(start, end, PeriodContext::Simple);
                    assert_eq!(
                        direct.to_bits(),
                        delegated.to_bits(),
                        "{dc:?} {start}..{end}: direct {direct} vs delegated {delegated}"
                    );
                }
            }
        }
    }

    /// Adding a convention forces a classification:
    /// the enum's variants are enumerated in one place, so a new variant makes
    /// this list — and the exhaustive matches keyed off it — fail to compile or
    /// fail here rather than silently inheriting a neighbour's behaviour.
    #[test]
    fn all_conventions_covers_every_variant() {
        // Exhaustive match with no wildcard: adding a variant breaks compilation.
        for dc in ALL_CONVENTIONS {
            match dc {
                DayCountFraction::Act360
                | DayCountFraction::Act365Fixed
                | DayCountFraction::Nl365
                | DayCountFraction::Thirty360
                | DayCountFraction::Thirty360Us
                | DayCountFraction::ThirtyE360
                | DayCountFraction::ThirtyE360Isda
                | DayCountFraction::ActActIsda
                | DayCountFraction::ActActIcma
                | DayCountFraction::ActActAfb
                | DayCountFraction::Bus252
                | DayCountFraction::Act364
                | DayCountFraction::Act36525
                | DayCountFraction::Act366
                | DayCountFraction::Act360Inclusive
                | DayCountFraction::Act36525Inclusive
                | DayCountFraction::Act366Inclusive
                | DayCountFraction::Thirty360Italian
                | DayCountFraction::Thirty365
                | DayCountFraction::Simple
                | DayCountFraction::OneInclusive
                | DayCountFraction::OnePerPeriod => {}
            }
        }
        // The match above names every variant; as many distinct entries are
        // then every variant, once each.
        let mut codes: Vec<&str> = ALL_CONVENTIONS.iter().map(|dc| dc.code()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(
            codes.len(),
            22,
            "ALL_CONVENTIONS repeats or omits a variant"
        );
    }

    /// SIFMA 30/360 US: the February rules fire only for an end-of-month
    /// schedule, stated by the period context; values are the 30/360 US
    /// (end-of-month) and the 30/360 bond basis (not).
    #[test]
    fn thirty_us_applies_february_rules_to_an_end_of_month_schedule() {
        let eom = |on: bool| PeriodContext::Scheduled {
            period_end: d(2030, 2, 28),
            frequency: Frequency::SemiAnnual,
            schedule_end: d(2030, 2, 28),
            end_of_month: on,
            reference_days: None,
        };
        let dc = DayCountFraction::Thirty360Us;
        // (start, end, days end-of-month, days not)
        for (s, e, on, off) in [
            (d(2027, 2, 28), d(2027, 8, 31), 180, 183),
            (d(2027, 2, 28), d(2028, 2, 28), 358, 360),
            (d(2028, 2, 29), d(2029, 2, 28), 360, 359),
            (d(2027, 8, 31), d(2028, 2, 28), 178, 178),
            (d(2028, 2, 29), d(2028, 3, 31), 30, 32),
            (d(2027, 2, 27), d(2027, 8, 31), 184, 184),
            (d(2028, 8, 31), d(2029, 2, 28), 178, 178),
        ] {
            assert_eq!(
                dc.year_fraction_with_context(s, e, eom(true)),
                f64::from(on) / 360.0
            );
            assert_eq!(
                dc.year_fraction_with_context(s, e, eom(false)),
                f64::from(off) / 360.0
            );
            // No context states no end-of-month: the bond basis.
            assert_eq!(dc.year_fraction(s, e), f64::from(off) / 360.0);
            assert_eq!(
                dc.year_fraction(s, e),
                DayCountFraction::Thirty360.year_fraction(s, e)
            );
        }
        assert_eq!(dc.code(), "30U/360");
        assert_eq!("30u/360".parse::<DayCountFraction>().unwrap(), dc);
        assert!(dc.reads_end_of_month());
    }

    /// No other convention reads the flag.
    #[test]
    fn only_thirty_us_reads_the_end_of_month_flag() {
        let ctx = |on: bool| PeriodContext::Scheduled {
            period_end: d(2028, 8, 31),
            frequency: Frequency::SemiAnnual,
            schedule_end: d(2031, 2, 28),
            end_of_month: on,
            reference_days: None,
        };
        for dc in ALL_CONVENTIONS {
            let changed = [
                (d(2028, 2, 29), d(2028, 8, 31)),
                (d(2027, 2, 28), d(2027, 8, 31)),
                (d(2029, 2, 28), d(2030, 2, 28)),
            ]
            .iter()
            .any(|&(s, e)| {
                dc.year_fraction_with_context(s, e, ctx(true))
                    != dc.year_fraction_with_context(s, e, ctx(false))
            });
            assert_eq!(changed, dc.reads_end_of_month(), "{dc}");
        }
    }

    /// The additivity predicate is what it says: every additive convention
    /// splits at every interior date of a span that crosses month ends, the
    /// 31st and February's end; every other one fails somewhere.
    #[test]
    fn splits_additively_is_exact_on_month_end_grids() {
        let dates: Vec<Date> = (0..800)
            .step_by(7)
            .map(|k| d(2027, 1, 28) + jiff::Span::new().days(k))
            .chain([
                d(2027, 2, 28),
                d(2027, 3, 31),
                d(2027, 8, 31),
                d(2028, 2, 29),
            ])
            .collect();
        for dc in ALL_CONVENTIONS {
            let mut worst: f64 = 0.0;
            for &a in &dates {
                for &m in &dates {
                    for &b in &dates {
                        if a <= m && m <= b {
                            let split = dc.year_fraction(a, m) + dc.year_fraction(m, b);
                            worst = worst.max((split - dc.year_fraction(a, b)).abs());
                        }
                    }
                }
            }
            if dc.splits_additively() {
                assert!(worst < 1e-12, "{dc} {worst}");
            } else {
                assert!(worst > 1e-4, "{dc} {worst}");
            }
        }
    }

    /// AFB at the leap-day edges:
    /// a 29 February on the stub's first day counts, on its last day it does
    /// not, and a year back from 28 February lands on a leap year's 29th.
    #[test]
    fn afb_matches_the_reference_at_the_leap_day() {
        let afb = |a, b| DayCountFraction::ActActAfb.year_fraction(a, b);
        assert_eq!(afb(d(2024, 2, 29), d(2024, 6, 30)), 122.0 / 366.0);
        assert_eq!(afb(d(2023, 6, 30), d(2024, 2, 29)), 244.0 / 365.0);
        assert_eq!(afb(d(2024, 2, 28), d(2025, 2, 28)), 1.0 + 1.0 / 365.0);
        assert_eq!(afb(d(2024, 2, 29), d(2025, 2, 28)), 1.0);
        assert_eq!(afb(d(2023, 1, 10), d(2026, 7, 10)), 3.0 + 181.0 / 365.0);
    }

    /// An end-of-month schedule's reference period steps back month end to
    /// month end, so a regular period is exactly half a year.
    #[test]
    fn icma_steps_back_month_end_to_month_end() {
        let ctx = PeriodContext::Scheduled {
            period_end: d(2025, 2, 28),
            frequency: Frequency::SemiAnnual,
            schedule_end: d(2030, 2, 28),
            end_of_month: true,
            reference_days: None,
        };
        let yf = DayCountFraction::ActActIcma.year_fraction_with_context(
            d(2024, 8, 31),
            d(2025, 2, 28),
            ctx,
        );
        assert!((yf - 0.5).abs() < 1e-15, "{yf}");
    }
}
