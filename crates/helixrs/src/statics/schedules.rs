//! Calculation-period schedule generation.
//!
//! A [`Schedule`] is the ordered list of business-day-adjusted period boundary
//! dates produced from an effective date, a termination date, a frequency, a
//! calendar, a business-day convention, a roll convention, and a stub type.

use jiff::civil::Date;

use crate::statics::calendars::{Calendar, add_period};
use crate::statics::conventions::{
    BusinessDayConvention, DateGenerationRule, RollConvention, StubPeriodType,
};
use crate::statics::imm::cds_imm_date_on_or_before;
use crate::statics::time::period::{Period, PeriodUnit};

/// Why a stated list of boundary dates is not a schedule.
///
/// Each variant is a way the *list* is ill-formed, never a way it is
/// unconventional: a boundary on a Saturday and periods of unequal length are
/// what stating dates is for, and neither is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleError {
    /// Fewer than two dates were stated. `n` boundaries delimit `n - 1`
    /// periods, so one date delimits none and is not a schedule.
    TooFewDates {
        /// How many dates were stated.
        stated: usize,
    },
    /// Two consecutive dates run backwards.
    OutOfOrder {
        /// The zero-based index of the earlier of the offending pair.
        at: usize,
        /// The date at `at`.
        date: Date,
        /// The date at `at + 1`, which does not follow it.
        next: Date,
    },
    /// The same date was stated twice in a row, which would delimit a period of
    /// zero length.
    RepeatedDate {
        /// The zero-based index of the first of the two.
        at: usize,
        /// The repeated date.
        date: Date,
    },
    /// A stated regular-period date — first regular start or last regular
    /// end — does not fall strictly inside the term.
    StubDateOutsideTerm {
        /// The stated date.
        date: Date,
        /// The schedule's effective date.
        effective: Date,
        /// The schedule's termination date.
        termination: Date,
    },
    /// The first regular period start is not before the last regular period
    /// end, so no regular period lies between them.
    StubDatesOutOfOrder {
        /// The stated first regular period start.
        first_regular_start: Date,
        /// The stated last regular period end.
        last_regular_end: Date,
    },
    /// Stated stub dates on a CDS schedule, which takes its boundaries from
    /// the IMM dates and has no stub to state.
    StubDatesOnCdsSchedule,
}

impl std::fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScheduleError::TooFewDates { stated } => write!(
                f,
                "a schedule needs at least two boundary dates to delimit one period, but {stated} \
                 were stated"
            ),
            ScheduleError::OutOfOrder { at, date, next } => write!(
                f,
                "stated boundary dates must ascend, but the date at position {at} ({date}) is \
                 followed by {next}"
            ),
            ScheduleError::RepeatedDate { at, date } => write!(
                f,
                "the stated boundary date {date} is repeated at positions {at} and {}, which \
                 would delimit a period of zero length",
                at + 1
            ),
            ScheduleError::StubDateOutsideTerm {
                date,
                effective,
                termination,
            } => write!(
                f,
                "a stated regular-period date must fall strictly inside the term, but {date} is \
                 not between {effective} and {termination}"
            ),
            ScheduleError::StubDatesOutOfOrder {
                first_regular_start,
                last_regular_end,
            } => write!(
                f,
                "the first regular period start {first_regular_start} must come before the last \
                 regular period end {last_regular_end}"
            ),
            ScheduleError::StubDatesOnCdsSchedule => write!(
                f,
                "stated stub dates do not combine with date_generation=\"Cds\": a CDS schedule \
                 is anchored on its IMM dates"
            ),
        }
    }
}

impl std::error::Error for ScheduleError {}

/// A schedule's terms, stated a clause at a time: the four every schedule
/// has — its dates, its frequency and its calendar — in
/// [`Schedule::builder`], and each convention that departs from the default
/// by a `with_` method.
///
/// The defaults are the ones Python's `dates.schedule` has: boundaries
/// adjusted modified-following, no roll convention, a short initial stub, no
/// end-of-month rule, the termination adjusted as the interior is, and no
/// date-generation rule.
///
/// ```
/// use helixrs::{BusinessDayConvention, Frequency, Schedule};
/// use helixrs::statics::calendars::WeekendsOnly;
///
/// let day = |y, m, d| helixrs::dates::from_ymd(y, m, d).expect("a real date");
/// let schedule = Schedule::builder(day(2026, 1, 15), day(2028, 1, 15), Frequency::SemiAnnual, &WeekendsOnly)
///     .with_business_day_convention(BusinessDayConvention::Following)
///     .build()?;
/// assert_eq!(schedule.dates.len(), 5);
/// # Ok::<(), helixrs::Error>(())
/// ```
#[derive(Clone, Copy)]
#[must_use = "a builder does nothing until `build` is called"]
pub struct ScheduleBuilder<'a> {
    effective: Date,
    termination: Date,
    frequency: Period,
    calendar: &'a dyn Calendar,
    business_day_convention: BusinessDayConvention,
    roll_convention: RollConvention,
    stub: StubPeriodType,
    end_of_month: bool,
    terminal_convention: Option<BusinessDayConvention>,
    date_generation: Option<DateGenerationRule>,
    first_regular_start: Option<Date>,
    last_regular_end: Option<Date>,
}

impl std::fmt::Debug for ScheduleBuilder<'_> {
    /// The terms, without the calendar: a calendar is a rule, not a value
    /// that prints.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScheduleBuilder")
            .field("effective", &self.effective)
            .field("termination", &self.termination)
            .field("frequency", &self.frequency)
            .field("business_day_convention", &self.business_day_convention)
            .field("roll_convention", &self.roll_convention)
            .field("stub", &self.stub)
            .field("end_of_month", &self.end_of_month)
            .field("terminal_convention", &self.terminal_convention)
            .field("date_generation", &self.date_generation)
            .field("first_regular_start", &self.first_regular_start)
            .field("last_regular_end", &self.last_regular_end)
            .finish_non_exhaustive()
    }
}

impl<'a> ScheduleBuilder<'a> {
    /// A schedule from `effective` to `termination` every `frequency` on
    /// `calendar`, under the default conventions. `frequency` is a
    /// [`Period`] or anything that converts into one, a
    /// [`Frequency`](crate::statics::conventions::Frequency) among them.
    pub fn new(
        effective: Date,
        termination: Date,
        frequency: impl Into<Period>,
        calendar: &'a dyn Calendar,
    ) -> Self {
        ScheduleBuilder {
            effective,
            termination,
            frequency: frequency.into(),
            calendar,
            business_day_convention: BusinessDayConvention::ModifiedFollowing,
            roll_convention: RollConvention::Unadjusted,
            stub: StubPeriodType::ShortInitial,
            end_of_month: false,
            terminal_convention: None,
            date_generation: None,
            first_regular_start: None,
            last_regular_end: None,
        }
    }

    /// Adjust every boundary by `convention`.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_business_day_convention(mut self, convention: BusinessDayConvention) -> Self {
        self.business_day_convention = convention;
        self
    }

    /// Roll every interior boundary by `convention`.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_roll_convention(mut self, convention: RollConvention) -> Self {
        self.roll_convention = convention;
        self
    }

    /// Put the irregular period where `stub` says, which also fixes the
    /// direction the regular periods are measured in.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_stub(mut self, stub: StubPeriodType) -> Self {
        self.stub = stub;
        self
    }

    /// Apply the end-of-month rule: from a seed on or after its month's last
    /// business day, every interior boundary is the calendar month end,
    /// adjusted.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_end_of_month(mut self, end_of_month: bool) -> Self {
        self.end_of_month = end_of_month;
        self
    }

    /// Adjust the termination date by its own convention, where it differs
    /// from the interior's; `None` adjusts it as the interior is.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_terminal_convention(
        mut self,
        convention: impl Into<Option<BusinessDayConvention>>,
    ) -> Self {
        self.terminal_convention = convention.into();
        self
    }

    /// Generate by `rule`: [`DateGenerationRule::Cds`] anchors on the CDS
    /// IMM dates; the others, and `None`, take the direction from the stub.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_date_generation(mut self, rule: impl Into<Option<DateGenerationRule>>) -> Self {
        self.date_generation = rule.into();
        self
    }

    /// State where the first regular period starts: the front stub runs from
    /// the effective date to it.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_first_regular_start(mut self, date: impl Into<Option<Date>>) -> Self {
        self.first_regular_start = date.into();
        self
    }

    /// State where the last regular period ends: the back stub runs from it
    /// to the termination.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_last_regular_end(mut self, date: impl Into<Option<Date>>) -> Self {
        self.last_regular_end = date.into();
        self
    }

    /// The schedule these terms generate.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::RepeatedDate`] when the termination equals the
    /// effective date and [`ScheduleError::OutOfOrder`] when it precedes it;
    /// [`ScheduleError::StubDateOutsideTerm`] and
    /// [`ScheduleError::StubDatesOutOfOrder`] for stated stub dates that do
    /// not sit inside the term in order; and
    /// [`ScheduleError::StubDatesOnCdsSchedule`] for stated stub dates on a
    /// CDS schedule, which is anchored on its IMM dates.
    pub fn build(self) -> Result<Schedule, ScheduleError> {
        if self.first_regular_start.is_none() && self.last_regular_end.is_none() {
            return Schedule::generate(
                self.effective,
                self.termination,
                self.frequency,
                self.calendar,
                self.business_day_convention,
                self.roll_convention,
                self.stub,
                self.end_of_month,
                self.terminal_convention,
                self.date_generation,
            );
        }
        if self.date_generation == Some(DateGenerationRule::Cds) {
            return Err(ScheduleError::StubDatesOnCdsSchedule);
        }
        Schedule::generate_with_stubs(
            self.effective,
            self.first_regular_start,
            self.last_regular_end,
            self.termination,
            self.frequency,
            self.calendar,
            self.business_day_convention,
            self.roll_convention,
            self.stub,
            self.end_of_month,
            self.terminal_convention,
        )
    }
}

/// An ordered set of adjusted calculation-period boundary dates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// Boundary dates, ascending. `n` boundaries delimit `n - 1` periods.
    pub dates: Vec<Date>,
}

impl Schedule {
    /// A schedule's terms to build from: the dates, the frequency and the
    /// calendar here, each convention that departs from the default by a
    /// `with_` method, then [`build`](ScheduleBuilder::build).
    pub fn builder(
        effective: Date,
        termination: Date,
        frequency: impl Into<Period>,
        calendar: &dyn Calendar,
    ) -> ScheduleBuilder<'_> {
        ScheduleBuilder::new(effective, termination, frequency, calendar)
    }

    /// Generates a schedule between `effective` and `termination`.
    ///
    /// Initial stubs generate backward from `termination`; final stubs generate
    /// forward from `effective`. Interior boundaries are snapped by `roll`, then
    /// every boundary is adjusted by `convention` against `calendar`.
    ///
    /// # Both dates are unadjusted anchors
    ///
    /// `effective` and `termination` are **unadjusted** generation anchors, not
    /// the adjusted boundaries this returns. One of the two is the seed regular
    /// boundaries are measured from; the other is only a boundary:
    ///
    /// | stub | seed | boundary only |
    /// |---|---|---|
    /// | `ShortFinal` / `LongFinal` | `effective` | `termination` |
    /// | `ShortInitial` / `LongInitial` | `termination` | `effective` |
    ///
    /// Passing an already-adjusted date in place of the seed moves every
    /// interior boundary, because they are measured as `seed + k·frequency`.
    /// Passing one in place of the other date is harmless — it is adjusted
    /// again, which is idempotent. So the same substitution is corrupting in one
    /// direction and invisible in the other, and neither raises.
    ///
    /// A caller holding **only** adjusted dates — read off a confirm, say —
    /// recovers the unadjusted schedule by supplying the `roll` that generated
    /// them. `roll` snaps interior boundaries *after*
    /// generation, so it supersedes the seed's day of month: an adjusted
    /// effective of 2000-01-03 under `RollConvention::DayOfMonth(1)` produces
    /// the same dates as the unadjusted 2000-01-01 under
    /// [`RollConvention::Unadjusted`], date for date. Only
    /// [`RollConvention::Unadjusted`] carries no snap and so cannot recover anything;
    /// see `an_adjusted_seed_under_its_roll_is_the_unadjusted_schedule`.
    ///
    /// To state boundary dates outright rather than generate them, use
    /// [`Schedule::from_dates`], which applies no calendar, roll or adjustment
    /// at all.
    ///
    /// Every regular boundary is a whole multiple of `frequency` measured from a
    /// single fixed anchor — `effective` when generating forward, `termination`
    /// when generating backward — never from the previously generated boundary.
    /// Month arithmetic clamps into short months (31 Jan + 1M = 28 Feb), and
    /// anchoring keeps each clamp local to the boundary that incurs it instead of
    /// ratcheting the day-of-month down for every later one — `seed + n·tenor`
    /// rather than a cumulative step; see `scale`.
    ///
    /// A `frequency` that does not carry the cursor toward the far anchor — a
    /// zero multiplier, a `Term` period, or a negative multiplier — yields the
    /// lone `[effective, termination]` period rather than looping (see
    /// `advances`).
    ///
    /// When `end_of_month` is set and the seed anchors a month end (it is on or
    /// after its month's last business day), every interior boundary is rolled
    /// to the **calendar** last day of its month — the end-of-month roll (FpML
    /// `EOM`, [`RollConvention::Eom`]) — and `convention` then adjusts it like
    /// any other boundary. So Following on a Saturday 31 January gives Monday
    /// 2 February, ModifiedFollowing gives Friday 30 January, and `None` keeps
    /// the Saturday. `roll` is not applied in that mode (the flag *is* the
    /// roll). The endpoints are never end-of-month rolled, but they are still
    /// adjusted to business days: the effective date by `convention`, the
    /// termination by `terminal_convention`.
    ///
    /// Whichever roll applies, it is applied to each candidate boundary
    /// **before** the stop test against the far anchor, so a boundary the raw
    /// arithmetic placed inside the schedule cannot be rolled onto or past its
    /// end: the result is strictly ascending, and a long stub merges the two
    /// rolled periods it names.
    ///
    /// This is a different rule from the money-market end/end rule that
    /// [`Calendar::advance`] applies under the same flag, which always lands on
    /// the last *business* day: a deposit or index window from a month end
    /// matures on the last business day whatever the convention, while a
    /// schedule boundary is the calendar month end, adjusted. The two differ
    /// under Following and `None` on a weekend month end.
    ///
    /// `terminal_convention` adjusts the final boundary (the termination date)
    /// independently of `business_day_convention`; `None` adjusts it by `business_day_convention` (the
    /// default), while `Some(BusinessDayConvention::Unadjusted)` keeps the
    /// termination date exactly as passed — the separate end-date business-day
    /// adjustment that market conventions specify independently of the interior.
    ///
    /// When `date_generation` is `Some(DateGenerationRule::Cds)`, the schedule
    /// anchors its start at the prior CDS-IMM date of `effective`, steps forward
    /// quarterly snapping interior boundaries to the 20th (the `ImmTwentieth`
    /// roll, superseding `roll_convention` and `end_of_month`), and—paired with a
    /// `terminal_convention` of `None` business-day adjustment—reproduces the
    /// standard CDS2015 boundary list. `None` and the non-CDS rules infer the
    /// direction from `stub`.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::RepeatedDate`] when `termination` equals `effective`,
    /// and [`ScheduleError::OutOfOrder`] when it precedes it: a term that does
    /// not run forwards delimits no period, and accepting one would produce a
    /// two-date schedule with a single negative-length period.
    #[allow(clippy::too_many_arguments)]
    fn generate(
        effective: Date,
        termination: Date,
        frequency: Period,
        calendar: &dyn Calendar,
        business_day_convention: BusinessDayConvention,
        roll_convention: RollConvention,
        stub: StubPeriodType,
        end_of_month: bool,
        terminal_convention: Option<BusinessDayConvention>,
        date_generation: Option<DateGenerationRule>,
    ) -> Result<Self, ScheduleError> {
        check_term(effective, termination)?;
        let is_cds = matches!(date_generation, Some(DateGenerationRule::Cds));
        // CDS schedules accrue from the prior CDS-IMM date, not the passed
        // effective: the start is pulled back to the prior IMM-20.
        let effective = if is_cds {
            cds_imm_date_on_or_before(effective)
        } else {
            effective
        };

        let pts = unadjusted_boundaries(
            effective,
            termination,
            frequency,
            calendar,
            roll_convention,
            stub,
            end_of_month,
            is_cds,
        );
        Ok(Schedule {
            dates: adjusted(pts, calendar, business_day_convention, terminal_convention),
        })
    }

    /// [`ScheduleBuilder::build`] with **stated stub dates**: FpML's
    /// `firstRegularPeriodStartDate` and `lastRegularPeriodEndDate`.
    ///
    /// The regular periods run between the regular anchors —
    /// `first_regular_start`, else `effective`, and `last_regular_end`, else
    /// `termination` — measured from one fixed anchor in the direction `stub`
    /// names, exactly as `generate` measures them; any irregular period the
    /// anchors leave sits where `stub` says. A stated first regular start adds
    /// the front stub from `effective` to it, a stated last regular end the
    /// back stub from it to `termination`: both give a double stub. Every
    /// boundary is then adjusted as `generate` adjusts them, the last by
    /// `terminal_convention`.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::StubDateOutsideTerm`] for a stated date not strictly
    /// inside `(effective, termination)`, and
    /// [`ScheduleError::StubDatesOutOfOrder`] for a first regular start not
    /// before the last regular end.
    #[allow(clippy::too_many_arguments)]
    fn generate_with_stubs(
        effective: Date,
        first_regular_start: Option<Date>,
        last_regular_end: Option<Date>,
        termination: Date,
        frequency: Period,
        calendar: &dyn Calendar,
        business_day_convention: BusinessDayConvention,
        roll_convention: RollConvention,
        stub: StubPeriodType,
        end_of_month: bool,
        terminal_convention: Option<BusinessDayConvention>,
    ) -> Result<Self, ScheduleError> {
        check_term(effective, termination)?;
        for date in first_regular_start.into_iter().chain(last_regular_end) {
            if date <= effective || date >= termination {
                return Err(ScheduleError::StubDateOutsideTerm {
                    date,
                    effective,
                    termination,
                });
            }
        }
        if let (Some(first), Some(last)) = (first_regular_start, last_regular_end)
            && first >= last
        {
            return Err(ScheduleError::StubDatesOutOfOrder {
                first_regular_start: first,
                last_regular_end: last,
            });
        }
        let regular = unadjusted_boundaries(
            first_regular_start.unwrap_or(effective),
            last_regular_end.unwrap_or(termination),
            frequency,
            calendar,
            roll_convention,
            stub,
            end_of_month,
            false,
        );
        let mut pts = Vec::with_capacity(regular.len() + 2);
        if first_regular_start.is_some() {
            pts.push(effective);
        }
        pts.extend(regular);
        if last_regular_end.is_some() {
            pts.push(termination);
        }
        Ok(Schedule {
            dates: adjusted(pts, calendar, business_day_convention, terminal_convention),
        })
    }

    /// A schedule from boundary dates **stated verbatim**.
    ///
    /// No calendar, no roll convention and no business-day adjustment is
    /// applied: a stated boundary has already had all three applied by whoever
    /// stated it, and applying them again is exactly the double adjustment
    /// [`ScheduleBuilder::build`]'s anchor contract exists to prevent. This is the
    /// entry point for a schedule read off a confirm, or printed by another
    /// system, rather than generated from conventions.
    ///
    /// The result is the same value [`ScheduleBuilder::build`] produces, so a
    /// leg built on stated dates differs from one built on generated dates in
    /// nothing but its dates.
    ///
    /// A stated schedule is *not* refused for being unconventional — a boundary
    /// on a weekend, or periods of unequal length, are what stating dates is
    /// for. Only an ill-formed list is refused.
    ///
    /// # Errors
    ///
    /// [`ScheduleError::TooFewDates`] below two dates,
    /// [`ScheduleError::OutOfOrder`] on a descending pair, and
    /// [`ScheduleError::RepeatedDate`] on a repeat.
    ///
    /// A repeat is refused rather than dropped, where
    /// [`ScheduleBuilder::build`] drops one. The two cases differ in kind: in
    /// generation the collision is produced by the *adjustment*, so dropping one
    /// answers a question the caller never asked, whereas a caller who wrote a
    /// date twice made an error, and returning a schedule with fewer periods
    /// than were enumerated is the silent wrong answer this entry point exists
    /// to avoid.
    pub fn from_dates(dates: Vec<Date>) -> Result<Self, ScheduleError> {
        if dates.len() < 2 {
            return Err(ScheduleError::TooFewDates {
                stated: dates.len(),
            });
        }
        for (at, pair) in dates.windows(2).enumerate() {
            if pair[0] == pair[1] {
                return Err(ScheduleError::RepeatedDate { at, date: pair[0] });
            }
            if pair[0] > pair[1] {
                return Err(ScheduleError::OutOfOrder {
                    at,
                    date: pair[0],
                    next: pair[1],
                });
            }
        }
        Ok(Schedule { dates })
    }

    /// The periods as `(start, end)` pairs. `n` boundaries yield `n - 1`.
    ///
    /// To ask when each of those periods *pays*, see `Schedule::payment_dates`, whose
    /// `impl` block lives in `cashflows::adjustments` — it takes a
    /// `LagAdjustment`, which belongs to the layer above this one, so the method
    /// is written there to keep this layer from importing it.
    #[must_use]
    pub fn periods(&self) -> Vec<(Date, Date)> {
        self.dates.windows(2).map(|w| (w[0], w[1])).collect()
    }
}

/// The unadjusted boundaries from `effective` to `termination`: the regular
/// periods measured from one fixed anchor in the direction `stub` names, the
/// interior roll applied to each before the stop test. [`ScheduleBuilder::build`]'s
/// core, shared with [`ScheduleBuilder::build`].
#[allow(clippy::too_many_arguments)]
fn unadjusted_boundaries(
    effective: Date,
    termination: Date,
    frequency: Period,
    calendar: &dyn Calendar,
    roll: RollConvention,
    stub: StubPeriodType,
    end_of_month: bool,
    is_cds: bool,
) -> Vec<Date> {
    let backward = !is_cds
        && matches!(
            stub,
            StubPeriodType::ShortInitial | StubPeriodType::LongInitial
        );
    // The interior roll, decided once. CDS forces the twentieth-IMM roll.
    // The end-of-month flag on a seed that anchors a month end *is* the
    // end-of-month roll, superseding a passed roll; off an anchor the flag
    // is inert and the passed roll applies. The generators apply it to
    // each candidate before the stop test, so a rolled boundary never
    // lands on or past the far anchor. The flag fires only for a month or
    // year step, the same gate `Calendar::advance_with_roll` applies: a
    // day- or week-stepped grid from a month end is not a month-end grid,
    // and snapping each of its boundaries to a month end would collapse a
    // weekly or 28-day schedule to a monthly one.
    let seed = if backward { termination } else { effective };
    let steps_months = matches!(frequency.unit, PeriodUnit::Month | PeriodUnit::Year);
    let interior_roll = if is_cds {
        RollConvention::ImmTwentieth
    } else if end_of_month && steps_months && calendar.is_month_end_anchor(seed) {
        RollConvention::Eom
    } else {
        roll
    };
    if !advances(frequency) {
        // A frequency that does not carry the cursor toward the far anchor is
        // a single [effective, termination] period. Every directional
        // generator below assumes the cursor advances: a non-advancing step
        // appends the same date forever (an unbounded-memory hang) and a
        // backward-pointing one marches away from the far anchor until the
        // date arithmetic overflows and panics. Short-circuit before they run.
        vec![effective, termination]
    } else if backward {
        generate_backward(effective, termination, frequency, interior_roll, stub)
    } else {
        // CDS marches forward from the prior-IMM anchor; +3M keeps the day on
        // the 20th, so the twentieth roll changes nothing there.
        generate_forward(effective, termination, frequency, interior_roll, stub)
    }
}

/// Business-day-adjusts `pts`: every boundary but the last by `convention`,
/// the last by `terminal_convention` (defaulting to `convention`), then drops
/// the collisions an adjustment produces — an interior boundary rolled onto or
/// past either end merges into that end, as the two conventions can cross.
fn adjusted(
    mut pts: Vec<Date>,
    calendar: &dyn Calendar,
    convention: BusinessDayConvention,
    terminal_convention: Option<BusinessDayConvention>,
) -> Vec<Date> {
    let terminal_conv = terminal_convention.unwrap_or(convention);
    let last = pts.len().saturating_sub(1);
    for (i, d) in pts.iter_mut().enumerate() {
        let conv = if i == last { terminal_conv } else { convention };
        *d = calendar.adjust(*d, conv);
    }
    if let (Some(&first), Some(&end)) = (pts.first(), pts.last())
        && pts.len() > 2
    {
        let interior: Vec<Date> = pts[1..pts.len() - 1]
            .iter()
            .copied()
            .filter(|d| first < *d && *d < end)
            .collect();
        pts = std::iter::once(first)
            .chain(interior)
            .chain([end])
            .collect();
    }
    pts.dedup();
    debug_assert!(
        pts.windows(2).all(|w| w[0] < w[1]),
        "a generated schedule is strictly ascending: {pts:?}"
    );
    pts
}

/// The term runs forwards: `effective` strictly before `termination`. Shared
/// by both generators so a reversed or empty term is refused the same way
/// whichever one is called.
fn check_term(effective: Date, termination: Date) -> Result<(), ScheduleError> {
    if effective == termination {
        return Err(ScheduleError::RepeatedDate {
            at: 0,
            date: effective,
        });
    }
    if effective > termination {
        return Err(ScheduleError::OutOfOrder {
            at: 0,
            date: effective,
            next: termination,
        });
    }
    Ok(())
}

fn negate(p: Period) -> Period {
    Period::new(-p.multiplier, p.unit)
}

/// Whether stepping by `frequency` carries the boundary cursor forward in time.
///
/// Three frequencies do not, and each would break a generator's termination
/// test rather than merely producing odd dates:
/// - a zero multiplier (`Frequency::Once`) leaves the cursor where it is;
/// - a `Term` period is "the whole term as a single period" and advances by
///   nothing, whatever its multiplier;
/// - a negative multiplier carries the cursor *away* from the far anchor, so the
///   test never fires and the date arithmetic eventually overflows.
///
/// All three collapse to the lone `[effective, termination]` period, which is
/// also the correct reading of the first two.
fn advances(frequency: Period) -> bool {
    frequency.multiplier > 0 && !matches!(frequency.unit, PeriodUnit::Term)
}

/// Backward generation, anchored on `termination`. Each regular boundary is
/// `termination − k·frequency` measured from the fixed anchor, never from the
/// previously generated boundary (see [`scale`]).
fn generate_backward(
    effective: Date,
    termination: Date,
    frequency: Period,
    roll: RollConvention,
    stub: StubPeriodType,
) -> Vec<Date> {
    let step = negate(frequency);
    let mut pts = vec![termination];
    let mut k = 1;
    let exact;
    loop {
        // Rolled before the stop test: a roll that moves a date earlier could
        // otherwise carry a boundary the raw date placed after `effective`
        // onto or before it, and a rolled boundary is what the schedule holds.
        let prev = roll.apply(add_period(termination, scale(step, k)));
        if prev <= effective {
            // Landing on `effective` exactly is a whole number of periods:
            // there is no remainder for a long stub to fold in.
            exact = prev == effective;
            break;
        }
        pts.push(prev);
        k += 1;
    }
    pts.push(effective);
    pts.reverse();
    if stub == StubPeriodType::LongInitial && !exact && pts.len() >= 3 {
        pts.remove(1); // merge the first two periods into one long initial period
    }
    pts
}

/// Forward generation, anchored on `effective`. Each regular boundary is
/// `effective + k·frequency` measured from the fixed anchor, never from the
/// previously generated boundary (see [`scale`]).
fn generate_forward(
    effective: Date,
    termination: Date,
    frequency: Period,
    roll: RollConvention,
    stub: StubPeriodType,
) -> Vec<Date> {
    let mut pts = vec![effective];
    let mut k = 1;
    let exact;
    loop {
        // Rolled before the stop test: an end-of-month or IMM roll moves a
        // date later, and the raw date sitting before `termination` says
        // nothing about where the rolled one lands.
        let next = roll.apply(add_period(effective, scale(frequency, k)));
        if next >= termination {
            exact = next == termination;
            break;
        }
        pts.push(next);
        k += 1;
    }
    pts.push(termination);
    if stub == StubPeriodType::LongFinal && !exact && pts.len() >= 3 {
        pts.remove(pts.len() - 2); // merge the last two periods into one long final
    }
    pts
}

/// `frequency` scaled by `k` (e.g. `6M`, `k=2` → `12M`), so a generator can
/// march from its fixed anchor by `k` whole periods rather than from the
/// previous (possibly clamped) boundary.
///
/// Month and year arithmetic clamps into short months (31 Jan + 1M = 28 Feb).
/// Stepping cumulatively absorbs that clamp into the cursor, so one short month
/// permanently ratchets the day-of-month down for every later boundary; measuring
/// from an anchor that is never overwritten keeps each clamp local to the
/// boundary that incurs it. Measuring as `seed + n·tenor` is why an end-of-month
/// seed does not drift onto a fixed day-of-month. The forward and the backward
/// generator both step this way.
fn scale(frequency: Period, k: i32) -> Period {
    Period::new(frequency.multiplier * k, frequency.unit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::calendars::WeekendsOnly;
    use crate::statics::calendars::last_day_of_month;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    /// The cumulative stepping rule: the cursor advances
    /// from the *previously generated* boundary rather than from the anchor.
    ///
    /// This exists solely to pin the day 1–28 partition. No month is shorter
    /// than 28 days, so an anchor on days 1–28 can never provoke a month-length
    /// clamp, and cumulative and anchor-relative stepping are provably equal
    /// there. Any divergence in that partition is a bug in the generator, not a
    /// stale expectation.
    fn cumulative_reference(
        effective: Date,
        termination: Date,
        frequency: Period,
        stub: StubPeriodType,
    ) -> Vec<Date> {
        let backward = matches!(
            stub,
            StubPeriodType::ShortInitial | StubPeriodType::LongInitial
        );
        if backward {
            let step = negate(frequency);
            let mut pts = vec![termination];
            let mut cursor = termination;
            let exact;
            loop {
                let prev = add_period(cursor, step);
                if prev <= effective {
                    exact = prev == effective;
                    break;
                }
                pts.push(prev);
                cursor = prev;
            }
            pts.push(effective);
            pts.reverse();
            if stub == StubPeriodType::LongInitial && !exact && pts.len() >= 3 {
                pts.remove(1);
            }
            pts
        } else {
            let mut pts = vec![effective];
            let mut cursor = effective;
            let exact;
            loop {
                let next = add_period(cursor, frequency);
                if next >= termination {
                    exact = next == termination;
                    break;
                }
                pts.push(next);
                cursor = next;
            }
            pts.push(termination);
            if stub == StubPeriodType::LongFinal && !exact && pts.len() >= 3 {
                pts.remove(pts.len() - 2);
            }
            pts
        }
    }

    #[test]
    fn anchors_on_days_1_to_28_are_bit_identical_to_cumulative_stepping() {
        use crate::statics::calendars::NullCalendar;

        // NullCalendar with BusinessDayConvention::Unadjusted makes the roll and
        // business-day-adjustment layers the identity, so this compares
        // generation and nothing else.
        //
        // It is the *anchor* whose day-of-month defines the partition: forward
        // generation steps from `effective`, backward from `termination`. The
        // far endpoint never feeds the stepping — it only appears in the break
        // test and as a pushed boundary — so it is deliberately left irregular
        // (and free to land past day 28) to force real stubs.
        let five_years: Period = "5Y".parse().unwrap();
        let ten_days: Period = "10D".parse().unwrap();
        for month in 1..=12u32 {
            for day in 1..=28u32 {
                let anchor = d(2024, month, day);
                for freq in ["1M", "3M", "6M", "1Y"] {
                    let period: Period = freq.parse().unwrap();
                    for stub in [
                        StubPeriodType::ShortFinal,
                        StubPeriodType::LongFinal,
                        StubPeriodType::ShortInitial,
                        StubPeriodType::LongInitial,
                    ] {
                        let backward = matches!(
                            stub,
                            StubPeriodType::ShortInitial | StubPeriodType::LongInitial
                        );
                        // A regular span (a whole multiple of every frequency
                        // above) and an irregular one that forces a stub.
                        for far_offset in [None, Some(ten_days)] {
                            let (effective, termination) = if backward {
                                let termination = anchor;
                                let mut effective = add_period(termination, negate(five_years));
                                if let Some(o) = far_offset {
                                    effective = add_period(effective, negate(o));
                                }
                                (effective, termination)
                            } else {
                                let effective = anchor;
                                let mut termination = add_period(effective, five_years);
                                if let Some(o) = far_offset {
                                    termination = add_period(termination, o);
                                }
                                (effective, termination)
                            };
                            let got =
                                Schedule::builder(effective, termination, period, &NullCalendar)
                                    .with_business_day_convention(BusinessDayConvention::Unadjusted)
                                    .with_stub(stub)
                                    .build()
                                    .expect("a schedule");
                            let want = cumulative_reference(effective, termination, period, stub);
                            assert_eq!(
                                got.dates, want,
                                "day <= 28 partition moved: anchor={anchor} \
                                 effective={effective} termination={termination} \
                                 freq={freq} stub={stub:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn end_of_month_boundaries_are_the_calendar_month_end() {
        use crate::statics::calendars::NullCalendar;

        // With the end-of-month flag set the generator steps from the anchor
        // and emits the calendar last day of each month; under
        // `BusinessDayConvention::Unadjusted` (which `eom_schedule` passes) that day
        // is kept even on a weekend. Pinned as an explicit invariant so any
        // drift is caught directly rather than inferred from a downstream failure.
        assert_eq!(
            eom_schedule(d(2026, 2, 28), d(2027, 2, 28), "6M", &NullCalendar),
            vec![d(2026, 2, 28), d(2026, 8, 31), d(2027, 2, 28)]
        );
        assert_eq!(
            eom_schedule(d(2026, 1, 31), d(2027, 1, 31), "3M", &NullCalendar),
            vec![
                d(2026, 1, 31),
                d(2026, 4, 30),
                d(2026, 7, 31),
                d(2026, 10, 31),
                d(2027, 1, 31),
            ]
        );
        assert_eq!(
            eom_schedule(d(2026, 1, 31), d(2027, 1, 31), "1M", &NullCalendar),
            vec![
                d(2026, 1, 31),
                d(2026, 2, 28),
                d(2026, 3, 31),
                d(2026, 4, 30),
                d(2026, 5, 31),
                d(2026, 6, 30),
                d(2026, 7, 31),
                d(2026, 8, 31),
                d(2026, 9, 30),
                d(2026, 10, 31),
                d(2026, 11, 30),
                d(2026, 12, 31),
                d(2027, 1, 31),
            ]
        );
        // Under weekends-only and no adjustment the boundary is still the
        // calendar month end: Sun 31 May and Sat 31 Oct 2020 are kept, as an
        // unadjusted accrual asks. The last
        // *business* day is what ModifiedFollowing gives, not the flag.
        assert_eq!(
            eom_schedule(d(2020, 1, 31), d(2021, 1, 31), "1M", &WeekendsOnly),
            vec![
                d(2020, 1, 31),
                d(2020, 2, 29),
                d(2020, 3, 31),
                d(2020, 4, 30),
                d(2020, 5, 31),
                d(2020, 6, 30),
                d(2020, 7, 31),
                d(2020, 8, 31),
                d(2020, 9, 30),
                d(2020, 10, 31),
                d(2020, 11, 30),
                d(2020, 12, 31),
                d(2021, 1, 31),
            ]
        );
    }

    /// Plain (non-end-of-month, no-roll) generation on an all-business-days
    /// calendar with no adjustment — isolates the stepping rule.
    fn plain_schedule(
        effective: Date,
        termination: Date,
        freq: &str,
        stub: StubPeriodType,
    ) -> Vec<Date> {
        use crate::statics::calendars::NullCalendar;
        Schedule::builder(
            effective,
            termination,
            freq.parse::<Period>().unwrap(),
            &NullCalendar,
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_stub(stub)
        .build()
        .expect("a schedule")
        .dates
    }

    #[test]
    fn forward_clamp_does_not_propagate_to_later_boundaries() {
        // 31 Mar + 6M clamps to 30 Sep. Measured from the anchor the next
        // boundary is 31 Mar + 12M = 31 Mar, so the clamp must not pull it back
        // to 30 Mar. Stepping `seed + n·tenor` keeps the clamp local.
        let dates = plain_schedule(
            d(2025, 3, 31),
            d(2028, 3, 31),
            "6M",
            StubPeriodType::ShortFinal,
        );
        assert_eq!(
            dates,
            vec![
                d(2025, 3, 31),
                d(2025, 9, 30),
                d(2026, 3, 31),
                d(2026, 9, 30),
                d(2027, 3, 31),
                d(2027, 9, 30),
                d(2028, 3, 31),
            ]
        );
    }

    #[test]
    fn backward_clamp_does_not_propagate_to_earlier_boundaries() {
        // Backward from 31 May: the first step clamps to 28 Feb. Measured from
        // the anchor the next is 31 May − 6M = 30 Nov, not 28 Nov. The 2024 leap
        // day appears where the anchor lands on a February in a leap year.
        let dates = plain_schedule(
            d(2022, 5, 31),
            d(2025, 5, 31),
            "3M",
            StubPeriodType::ShortInitial,
        );
        assert_eq!(
            dates,
            vec![
                d(2022, 5, 31),
                d(2022, 8, 31),
                d(2022, 11, 30),
                d(2023, 2, 28),
                d(2023, 5, 31),
                d(2023, 8, 31),
                d(2023, 11, 30),
                d(2024, 2, 29),
                d(2024, 5, 31),
                d(2024, 8, 31),
                d(2024, 11, 30),
                d(2025, 2, 28),
                d(2025, 5, 31),
            ]
        );
    }

    #[test]
    fn month_end_anchor_holds_its_day_across_short_months_without_the_flag() {
        // No end-of-month flag and no roll convention: the 30 Apr clamp must not
        // reduce the later 31 Jul and 31 Oct boundaries to day 30.
        let dates = plain_schedule(
            d(2025, 1, 31),
            d(2026, 1, 31),
            "3M",
            StubPeriodType::ShortFinal,
        );
        assert_eq!(
            dates,
            vec![
                d(2025, 1, 31),
                d(2025, 4, 30),
                d(2025, 7, 31),
                d(2025, 10, 31),
                d(2026, 1, 31),
            ]
        );
    }

    #[test]
    fn non_advancing_frequencies_collapse_to_a_single_period() {
        // A `Term` period is "the whole term as a single period" — it advances by
        // nothing, so the generators would append the same date forever. A
        // negative multiplier marches away from the far anchor until the date
        // arithmetic overflows and panics. Both must terminate as one period.
        for freq in ["1T", "-3M", "0M"] {
            let dates = plain_schedule(
                d(2025, 1, 31),
                d(2026, 1, 31),
                freq,
                StubPeriodType::ShortFinal,
            );
            assert_eq!(
                dates,
                vec![d(2025, 1, 31), d(2026, 1, 31)],
                "frequency {freq} did not collapse to a single period"
            );
        }
    }

    /// The generator's roll and a caller's roll are one operation.
    ///
    /// Generated unadjusted (null calendar, no business-day convention) so that
    /// nothing but the roll can move a boundary: every interior boundary must
    /// then already be a fixed point of the same `apply` a caller would call.
    /// The second half proves the check is not vacuous — the rolled schedule
    /// differs from the unrolled one, so the fixed-point property was earned
    /// rather than trivially true.
    #[test]
    fn the_generator_and_a_caller_roll_identically() {
        let cal = crate::statics::calendars::NullCalendar;
        let effective = d(2026, 1, 31);
        let termination = d(2027, 1, 31);
        let quarterly = Period::new(3, PeriodUnit::Month);

        for roll in [
            RollConvention::DayOfMonth(15),
            RollConvention::DayOfMonth(31),
            RollConvention::Eom,
            RollConvention::ImmTwentieth,
            RollConvention::Imm,
            RollConvention::Frn,
            RollConvention::Unadjusted,
        ] {
            let sched = Schedule::builder(effective, termination, quarterly, &cal)
                .with_business_day_convention(BusinessDayConvention::Unadjusted)
                .with_roll_convention(roll)
                .build()
                .expect("a schedule");
            let last = sched.dates.len() - 1;
            for (i, boundary) in sched.dates.iter().enumerate() {
                if i == 0 || i == last {
                    continue;
                }
                assert_eq!(
                    roll.apply(*boundary),
                    *boundary,
                    "{roll:?} boundary {i} of {:?} is not a fixed point of the caller's roll",
                    sched.dates
                );
            }
        }

        // The fixed-point assertion above would hold for a generator that
        // applied no roll at all. It does apply one: a day-of-month roll of 15
        // moves boundaries that no roll leaves on the 30th/31st.
        let rolled = Schedule::builder(effective, termination, quarterly, &cal)
            .with_business_day_convention(BusinessDayConvention::Unadjusted)
            .with_roll_convention(RollConvention::DayOfMonth(15))
            .build()
            .expect("a schedule");
        let unrolled = Schedule::builder(effective, termination, quarterly, &cal)
            .with_business_day_convention(BusinessDayConvention::Unadjusted)
            .build()
            .expect("a schedule");
        assert_ne!(
            rolled.dates, unrolled.dates,
            "the roll changed nothing, so the fixed-point check proves nothing"
        );
    }

    /// The end-of-month mode supersedes the roll convention.
    ///
    /// `generate`'s documentation states this; without a test it is only a
    /// claim. Here a day-of-month roll of 15 would move every interior boundary
    /// to the 15th, and does so when the mode is off — under the mode the
    /// boundaries are month ends instead, and the roll is not applied.
    #[test]
    fn the_end_of_month_mode_supersedes_the_roll() {
        let cal = crate::statics::calendars::WeekendsOnly;
        let effective = d(2026, 1, 30);
        let termination = d(2027, 1, 29);
        let quarterly = Period::new(3, PeriodUnit::Month);
        let mid_month = RollConvention::DayOfMonth(15);

        let generate = |end_of_month: bool| {
            Schedule::builder(effective, termination, quarterly, &cal)
                .with_roll_convention(mid_month)
                .with_stub(StubPeriodType::ShortFinal)
                .with_end_of_month(end_of_month)
                .build()
                .expect("a schedule")
                .dates
        };

        let without_mode = generate(false);
        let with_mode = generate(true);
        let interior = |dates: &[Date]| dates[1..dates.len() - 1].to_vec();

        // Off: the roll lands every interior boundary on the 15th.
        assert!(
            interior(&without_mode).iter().all(|b| b.day() == 15),
            "the roll did not apply with the mode off: {without_mode:?}"
        );
        // On: the roll is not applied — the boundaries are business month ends,
        // and not one of them is the 15th the roll would have produced.
        assert!(
            interior(&with_mode)
                .iter()
                .all(|b| *b == cal.last_business_day_of_month(*b)),
            "the mode did not produce business month ends: {with_mode:?}"
        );
        assert!(
            interior(&with_mode).iter().all(|b| b.day() != 15),
            "the roll was applied under the end-of-month mode: {with_mode:?}"
        );
    }

    #[test]
    fn imm_twentieth_roll_lands_on_the_20th() {
        // The CDS coupon roll snaps any date to the 20th of its month.
        assert_eq!(
            RollConvention::ImmTwentieth.apply(d(2026, 3, 11)),
            d(2026, 3, 20)
        );
        assert_eq!(
            RollConvention::ImmTwentieth.apply(d(2026, 9, 30)),
            d(2026, 9, 20)
        );
    }

    #[test]
    fn once_frequency_is_a_single_period_not_an_infinite_loop() {
        // `Frequency::Once` maps to a zero-length period. Stepping by it never
        // advances the cursor, so the directional generators would append the seed
        // date forever (an unbounded-memory hang). It must collapse to the lone
        // [effective, termination] period.
        let zero: Period = crate::statics::conventions::Frequency::Once.to_period();
        assert_eq!(zero.multiplier, 0);
        let s = Schedule::builder(d(2026, 6, 1), d(2031, 6, 1), zero, &WeekendsOnly)
            .with_stub(StubPeriodType::ShortFinal)
            .build()
            .expect("a schedule");
        // Exactly one period: the two boundaries, ascending, business-day-adjusted
        // from the contractual effective/termination (no interior coupon dates).
        assert_eq!(s.dates.len(), 2);
        assert!(s.dates[0] < s.dates[1]);
        assert_eq!(s.dates[0], d(2026, 6, 1)); // a Monday — unadjusted
        assert!(WeekendsOnly.is_business_day(s.dates[1]));
    }

    #[test]
    fn regular_quarterly_year() {
        let s = Schedule::builder(
            d(2026, 6, 1),
            d(2027, 6, 1),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        assert_eq!(s.dates.len(), 5);
        // Strictly ascending, all on business days.
        for w in s.dates.windows(2) {
            assert!(w[0] < w[1]);
        }
        for date in &s.dates {
            assert!(WeekendsOnly.is_business_day(*date));
        }
    }

    #[test]
    fn short_initial_stub_is_first() {
        let s = Schedule::builder(
            d(2026, 7, 15),
            d(2027, 6, 1),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .build()
        .expect("a schedule");
        // First period (effective -> first regular boundary) is shorter than 3M.
        let first_len = i64::from((s.dates[1] - s.dates[0]).get_days());
        let second_len = i64::from((s.dates[2] - s.dates[1]).get_days());
        assert!(first_len < second_len);
    }

    #[test]
    fn rolls_off_jurisdiction_holidays() {
        use crate::statics::calendars::BusinessCenter;

        // A quarterly schedule whose 2024-07-04 boundary is a weekday but a US
        // federal holiday: Following must roll it to Fri 2024-07-05, which a
        // weekday-only calendar would have left untouched.
        let us = BusinessCenter::Usny.calendar();
        let s = Schedule::builder(
            d(2024, 1, 4),
            d(2024, 10, 4),
            "3M".parse::<Period>().unwrap(),
            us.as_ref(),
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        assert!(s.dates.contains(&d(2024, 7, 5)));
        assert!(!s.dates.contains(&d(2024, 7, 4)));
        for date in &s.dates {
            assert!(us.is_business_day(*date), "{date} not a US business day");
        }

        // The same schedule on a calendar without US holidays keeps 2024-07-04.
        let euta = BusinessCenter::Euta.calendar();
        let s_euta = Schedule::builder(
            d(2024, 1, 4),
            d(2024, 10, 4),
            "3M".parse::<Period>().unwrap(),
            euta.as_ref(),
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        assert!(s_euta.dates.contains(&d(2024, 7, 4)));
    }

    #[test]
    fn eom_lands_on_month_ends() {
        let s = Schedule::builder(
            d(2026, 1, 31),
            d(2027, 1, 31),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_roll_convention(RollConvention::Eom)
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        for date in &s.dates {
            assert_eq!(*date, last_day_of_month(*date), "{date} not month-end");
        }
    }

    fn eom_schedule(
        effective: Date,
        termination: Date,
        freq: &str,
        calendar: &dyn Calendar,
    ) -> Vec<Date> {
        Schedule::builder(
            effective,
            termination,
            freq.parse::<Period>().unwrap(),
            calendar,
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_stub(StubPeriodType::ShortFinal)
        .with_end_of_month(true)
        .build()
        .expect("a schedule")
        .dates
    }

    #[test]
    fn end_of_month_boundary_is_last_business_day_under_weekends() {
        // Under weekends-only, the Oct-2026 boundary is the calendar end, Sat 31,
        // which ModifiedFollowing — not the flag — rolls back to Fri 30. The
        // endpoints adjust to business days too, and re-adjusting every boundary
        // is a no-op.
        let dates = Schedule::builder(
            d(2026, 1, 31),
            d(2027, 1, 31),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_stub(StubPeriodType::ShortFinal)
        .with_end_of_month(true)
        .build()
        .expect("a schedule")
        .dates;
        assert!(dates.contains(&d(2026, 10, 30)));
        assert!(!dates.contains(&d(2026, 10, 31)));
        for date in &dates {
            assert!(
                WeekendsOnly.is_business_day(*date),
                "{date} not a business day"
            );
            assert_eq!(
                WeekendsOnly.adjust(*date, BusinessDayConvention::ModifiedFollowing),
                *date
            );
        }
    }

    #[test]
    fn end_of_month_initial_stub_keeps_endpoints() {
        use crate::statics::calendars::NullCalendar;
        // Backward (initial-stub) generation with a short stub: interior regular
        // boundaries are month-end, the stub endpoint (effective) is kept as passed.
        let s = Schedule::builder(
            d(2026, 3, 15),
            d(2027, 2, 28),
            "3M".parse::<Period>().unwrap(),
            &NullCalendar,
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_end_of_month(true)
        .build()
        .expect("a schedule");
        assert_eq!(*s.dates.first().unwrap(), d(2026, 3, 15)); // stub endpoint kept
        assert_eq!(*s.dates.last().unwrap(), d(2027, 2, 28));
        // The regular boundary right after the stub is a month-end.
        assert_eq!(s.dates[1], d(2026, 5, 31));
    }

    /// The quarterly end-of-month schedule from Fri 31-Oct-2025 to
    /// Fri 31-Jul-2026 under `convention`, forward or backward. Its one
    /// contested boundary is Saturday 31-Jan-2026.
    fn eom_quarterly(convention: BusinessDayConvention, stub: StubPeriodType) -> Vec<Date> {
        Schedule::builder(
            d(2025, 10, 31),
            d(2026, 7, 31),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(convention)
        .with_stub(stub)
        .with_end_of_month(true)
        .build()
        .expect("a schedule")
        .dates
    }

    /// The end-of-month roll places the unadjusted boundary on the calendar
    /// month end; the convention then decides where a weekend goes. Following
    /// crosses into February, ModifiedFollowing stays in January, and `None`
    /// keeps the Saturday.
    #[test]
    fn end_of_month_boundary_is_the_calendar_month_end_then_adjusted() {
        for stub in [StubPeriodType::ShortFinal, StubPeriodType::ShortInitial] {
            let want =
                |january: Date| vec![d(2025, 10, 31), january, d(2026, 4, 30), d(2026, 7, 31)];
            assert_eq!(
                eom_quarterly(BusinessDayConvention::Following, stub),
                want(d(2026, 2, 2)),
                "Following {stub:?}"
            );
            assert_eq!(
                eom_quarterly(BusinessDayConvention::ModifiedFollowing, stub),
                want(d(2026, 1, 30)),
                "ModifiedFollowing {stub:?}"
            );
            assert_eq!(
                eom_quarterly(BusinessDayConvention::Unadjusted, stub),
                want(d(2026, 1, 31)),
                "None {stub:?}"
            );
        }
    }

    /// The schedule roll and the calendar's tenor advance are two different
    /// rules under the same flag. The advance is the money-market end/end rule
    /// (a deposit from a month end matures on the last *business* day, whatever
    /// the convention); the schedule boundary is the calendar month end,
    /// adjusted. Under Following on a weekend month end they differ, and both
    /// are right.
    #[test]
    fn the_schedule_roll_and_the_calendar_advance_differ_under_following() {
        let advanced = WeekendsOnly.advance(
            d(2025, 10, 31),
            "3M".parse().unwrap(),
            BusinessDayConvention::Following,
            true,
        );
        assert_eq!(advanced, d(2026, 1, 30));
        let boundary =
            eom_quarterly(BusinessDayConvention::Following, StubPeriodType::ShortFinal)[1];
        assert_eq!(boundary, d(2026, 2, 2));
    }

    /// The endpoints are never end-of-month rolled: a weekend termination is
    /// adjusted by the terminal convention (Following → Mon 1-Feb-2027) or kept
    /// (`None` → Sun 31-Jan-2027), and the interior boundary before it follows
    /// the same convention from the calendar month end.
    #[test]
    fn end_of_month_termination_is_adjusted_not_rolled() {
        let generate = |convention| {
            Schedule::builder(
                d(2025, 10, 31),
                d(2027, 1, 31),
                "3M".parse::<Period>().unwrap(),
                &WeekendsOnly,
            )
            .with_business_day_convention(convention)
            .with_stub(StubPeriodType::ShortFinal)
            .with_end_of_month(true)
            .build()
            .expect("a schedule")
            .dates
        };
        let following = generate(BusinessDayConvention::Following);
        assert_eq!(*following.last().unwrap(), d(2027, 2, 1));
        assert_eq!(following[following.len() - 2], d(2026, 11, 2));
        let unadjusted = generate(BusinessDayConvention::Unadjusted);
        assert_eq!(*unadjusted.last().unwrap(), d(2027, 1, 31));
        assert_eq!(unadjusted[unadjusted.len() - 2], d(2026, 10, 31));
    }

    /// A seed that does not anchor a month end leaves the flag inert: the
    /// schedule is the one generated with the flag clear.
    #[test]
    fn end_of_month_is_inert_off_a_month_end_anchor() {
        let generate = |end_of_month| {
            Schedule::builder(
                d(2026, 3, 15),
                d(2027, 3, 15),
                "3M".parse::<Period>().unwrap(),
                &WeekendsOnly,
            )
            .with_business_day_convention(BusinessDayConvention::Following)
            .with_stub(StubPeriodType::ShortFinal)
            .with_end_of_month(end_of_month)
            .build()
            .expect("a schedule")
            .dates
        };
        assert_eq!(generate(true), generate(false));
    }

    /// A schedule under `roll` on the all-days calendar, unadjusted, so the
    /// roll alone decides the dates.
    fn rolled(
        effective: Date,
        termination: Date,
        freq: &str,
        roll: RollConvention,
        stub: StubPeriodType,
        end_of_month: bool,
    ) -> Vec<Date> {
        use crate::statics::calendars::NullCalendar;
        Schedule::builder(
            effective,
            termination,
            freq.parse::<Period>().unwrap(),
            &NullCalendar,
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_roll_convention(roll)
        .with_stub(stub)
        .with_end_of_month(end_of_month)
        .build()
        .expect("a schedule")
        .dates
    }

    fn ascending(dates: &[Date]) -> bool {
        dates.windows(2).all(|w| w[0] < w[1])
    }

    /// The roll is applied before the stop test, so a boundary whose raw date
    /// sits before the termination cannot be rolled past it; one rolled *onto*
    /// it is an exact fit, so a long final stub has nothing to fold in and the
    /// three regular periods stand.
    #[test]
    fn a_rolled_boundary_on_the_termination_is_not_produced() {
        let long = rolled(
            d(2025, 11, 30),
            d(2027, 5, 31),
            "6M",
            RollConvention::Eom,
            StubPeriodType::LongFinal,
            false,
        );
        assert_eq!(
            long,
            vec![
                d(2025, 11, 30),
                d(2026, 5, 31),
                d(2026, 11, 30),
                d(2027, 5, 31)
            ]
        );
        let short = rolled(
            d(2025, 11, 30),
            d(2027, 5, 31),
            "6M",
            RollConvention::Eom,
            StubPeriodType::ShortFinal,
            false,
        );
        assert_eq!(
            short,
            vec![
                d(2025, 11, 30),
                d(2026, 5, 31),
                d(2026, 11, 30),
                d(2027, 5, 31)
            ]
        );
    }

    /// A long stub folds in a remainder; a term of whole periods has none, so
    /// it keeps every regular period, exactly as the short stub does.
    #[test]
    fn a_long_stub_folds_in_only_a_remainder() {
        let quarterly = vec![
            d(2026, 1, 15),
            d(2026, 4, 15),
            d(2026, 7, 15),
            d(2026, 10, 15),
            d(2027, 1, 15),
        ];
        for stub in [
            StubPeriodType::LongFinal,
            StubPeriodType::LongInitial,
            StubPeriodType::ShortFinal,
            StubPeriodType::ShortInitial,
        ] {
            let got = rolled(
                d(2026, 1, 15),
                d(2027, 1, 15),
                "3M",
                RollConvention::Unadjusted,
                stub,
                false,
            );
            assert_eq!(got, quarterly, "{stub:?}");
        }
        let long_final = rolled(
            d(2026, 1, 15),
            d(2027, 2, 15),
            "3M",
            RollConvention::Unadjusted,
            StubPeriodType::LongFinal,
            false,
        );
        assert_eq!(
            long_final,
            vec![
                d(2026, 1, 15),
                d(2026, 4, 15),
                d(2026, 7, 15),
                d(2026, 10, 15),
                d(2027, 2, 15)
            ]
        );
        let long_initial = rolled(
            d(2025, 12, 15),
            d(2027, 1, 15),
            "3M",
            RollConvention::Unadjusted,
            StubPeriodType::LongInitial,
            false,
        );
        assert_eq!(
            long_initial,
            vec![
                d(2025, 12, 15),
                d(2026, 4, 15),
                d(2026, 7, 15),
                d(2026, 10, 15),
                d(2027, 1, 15)
            ]
        );
    }

    /// Nor past it: 29-Nov + 18M = 29-May sits before a 30-May termination and
    /// rolls to 31-May, past it, which would leave a descending pair.
    #[test]
    fn a_rolled_boundary_past_the_termination_is_not_produced() {
        let eom = rolled(
            d(2025, 11, 29),
            d(2027, 5, 30),
            "6M",
            RollConvention::Eom,
            StubPeriodType::ShortFinal,
            false,
        );
        assert_eq!(
            eom,
            vec![
                d(2025, 11, 29),
                d(2026, 5, 31),
                d(2026, 11, 30),
                d(2027, 5, 30)
            ]
        );
        assert!(ascending(&eom));
        // The IMM roll: 10-Dec + 3M = 10-Mar rolls to Wed 18-Mar-2026, past a
        // 12-Mar termination.
        let imm = rolled(
            d(2025, 12, 10),
            d(2026, 3, 12),
            "3M",
            RollConvention::Imm,
            StubPeriodType::ShortFinal,
            false,
        );
        assert_eq!(imm, vec![d(2025, 12, 10), d(2026, 3, 12)]);
    }

    /// Backward, a roll that moves a date earlier is the mirror: 28-Nov − 6M =
    /// 28-May sits after a 15-May effective and rolls to 1-May, before it.
    #[test]
    fn a_backward_roll_past_the_effective_is_not_produced() {
        for stub in [StubPeriodType::ShortInitial, StubPeriodType::LongInitial] {
            let dates = rolled(
                d(2026, 5, 15),
                d(2026, 11, 28),
                "6M",
                RollConvention::DayOfMonth(1),
                stub,
                false,
            );
            assert_eq!(dates, vec![d(2026, 5, 15), d(2026, 11, 28)], "{stub:?}");
        }
        // With room for one rolled boundary, the long initial stub merges the
        // two rolled periods it names.
        let long = rolled(
            d(2025, 5, 15),
            d(2026, 11, 28),
            "6M",
            RollConvention::DayOfMonth(1),
            StubPeriodType::LongInitial,
            false,
        );
        assert_eq!(long, vec![d(2025, 5, 15), d(2026, 5, 1), d(2026, 11, 28)]);
        assert!(ascending(&long));
    }

    /// The end-of-month flag on an anchored seed is the end-of-month roll:
    /// the two generate the same dates, forward and backward, under each stub.
    #[test]
    fn the_flag_is_the_end_of_month_roll() {
        for stub in [
            StubPeriodType::ShortFinal,
            StubPeriodType::LongFinal,
            StubPeriodType::ShortInitial,
            StubPeriodType::LongInitial,
        ] {
            let (eff, term) = (d(2025, 11, 30), d(2027, 5, 31));
            let flagged = rolled(eff, term, "6M", RollConvention::Unadjusted, stub, true);
            let by_roll = rolled(eff, term, "6M", RollConvention::Eom, stub, false);
            assert_eq!(flagged, by_roll, "{stub:?}");
            assert!(ascending(&flagged));
        }
    }

    #[test]
    fn terminal_convention_none_keeps_weekend_terminal_unadjusted() {
        // 20 Dec 2025 is a Saturday under weekends-only. With the terminal
        // convention "none" the terminal is kept; interior boundaries still adjust.
        let s = Schedule::builder(
            d(2025, 6, 20),
            d(2025, 12, 20),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .with_terminal_convention(BusinessDayConvention::Unadjusted)
        .build()
        .expect("a schedule");
        // Terminal unadjusted even though it is a weekend.
        assert_eq!(*s.dates.last().unwrap(), d(2025, 12, 20));
        // Interior 20 Sep 2025 (Saturday) is still rolled by Following to Mon 22.
        assert!(s.dates.contains(&d(2025, 9, 22)));
    }

    #[test]
    fn default_terminal_convention_adjusts_terminal_by_the_general_convention() {
        // Same schedule with no terminal convention: the terminal (a Saturday) is
        // adjusted by the general convention.
        let s = Schedule::builder(
            d(2025, 6, 20),
            d(2025, 12, 20),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        assert_eq!(*s.dates.last().unwrap(), d(2025, 12, 22));
    }

    #[test]
    fn cds_rule_schedule_matches_cds2015_boundaries() {
        // 5Y CDS traded 2021-03-11: start pulled to prior CDS-IMM 2020-12-20,
        // maturity (cds_standard_maturity) 2025-12-20. Reproduces the standard
        // CDS2015 boundary list (terminal unadjusted).
        let s = Schedule::builder(
            d(2021, 3, 11),
            d(2025, 12, 20),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .with_terminal_convention(BusinessDayConvention::Unadjusted)
        .with_date_generation(DateGenerationRule::Cds)
        .build()
        .expect("a schedule");
        let expected = vec![
            d(2020, 12, 21), // prior CDS-IMM 2020-12-20 (Sun) → Following Mon 21
            d(2021, 3, 22),
            d(2021, 6, 21),
            d(2021, 9, 20),
            d(2021, 12, 20),
            d(2022, 3, 21),
            d(2022, 6, 20),
            d(2022, 9, 20),
            d(2022, 12, 20),
            d(2023, 3, 20),
            d(2023, 6, 20),
            d(2023, 9, 20),
            d(2023, 12, 20),
            d(2024, 3, 20),
            d(2024, 6, 20),
            d(2024, 9, 20),
            d(2024, 12, 20),
            d(2025, 3, 20),
            d(2025, 6, 20),
            d(2025, 9, 22),
            d(2025, 12, 20), // maturity, unadjusted (a Saturday)
        ];
        assert_eq!(s.dates, expected);
    }

    /// A term that does not run forwards is refused by name, in every
    /// direction and generation rule: a reversed term would otherwise give a
    /// two-date schedule with one negative-length period.
    #[test]
    fn reversed_or_empty_term_is_refused() {
        let build = |effective: Date, termination: Date, stub, rule| {
            Schedule::builder(
                effective,
                termination,
                "6M".parse::<Period>().unwrap(),
                &WeekendsOnly,
            )
            .with_stub(stub)
            .with_date_generation(rule)
            .build()
        };
        let (lo, hi) = (d(2026, 2, 10), d(2031, 2, 10));
        for stub in [StubPeriodType::ShortInitial, StubPeriodType::ShortFinal] {
            for rule in [None, Some(DateGenerationRule::Cds)] {
                assert_eq!(
                    build(hi, lo, stub, rule),
                    Err(ScheduleError::OutOfOrder {
                        at: 0,
                        date: hi,
                        next: lo
                    })
                );
                assert_eq!(
                    build(lo, lo, stub, rule),
                    Err(ScheduleError::RepeatedDate { at: 0, date: lo })
                );
            }
        }
        assert!(build(lo, hi, StubPeriodType::ShortInitial, None).is_ok());
    }

    /// A stated stub date outside the term, or a first regular start not
    /// before the last regular end, is refused by name; stating neither is
    /// `generate` itself.
    #[test]
    fn stated_stub_dates_are_placed_or_refused() {
        let build = |first: Option<Date>, last: Option<Date>| {
            Schedule::builder(
                d(2026, 2, 10),
                d(2030, 11, 25),
                "6M".parse::<Period>().unwrap(),
                &WeekendsOnly,
            )
            .with_first_regular_start(first)
            .with_last_regular_end(last)
            .build()
        };
        assert!(matches!(
            build(Some(d(2026, 2, 10)), None),
            Err(ScheduleError::StubDateOutsideTerm { .. })
        ));
        assert!(matches!(
            build(None, Some(d(2031, 1, 1))),
            Err(ScheduleError::StubDateOutsideTerm { .. })
        ));
        let err = build(Some(d(2030, 6, 15)), Some(d(2026, 6, 15))).unwrap_err();
        assert!(matches!(err, ScheduleError::StubDatesOutOfOrder { .. }));
        assert!(err.to_string().contains("2030-06-15"), "{err}");
        let plain = Schedule::builder(
            d(2026, 2, 10),
            d(2030, 11, 25),
            "6M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .build()
        .expect("a schedule");
        assert_eq!(build(None, None).unwrap(), plain);
    }

    #[test]
    fn cds_rule_anchors_start_at_prior_cds_imm_date() {
        // An effective date that is not a CDS-IMM date is pulled back to the
        // prior CDS-IMM date for the first boundary.
        let s = Schedule::builder(
            d(2021, 5, 7),
            d(2024, 6, 20),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .with_terminal_convention(BusinessDayConvention::Unadjusted)
        .with_date_generation(DateGenerationRule::Cds)
        .build()
        .expect("a schedule");
        // First boundary derives from prior CDS-IMM 2021-03-20 (Sat) → Mon 22.
        assert_eq!(*s.dates.first().unwrap(), d(2021, 3, 22));
        // An effective date that *is* a CDS-IMM date anchors on itself — the
        // inclusive rule, not the public strict `prior_cds_imm_date`.
        let on = Schedule::builder(
            d(2026, 3, 20),
            d(2031, 6, 20),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .with_terminal_convention(BusinessDayConvention::Unadjusted)
        .with_date_generation(DateGenerationRule::Cds)
        .build()
        .expect("a schedule");
        assert_eq!(*on.dates.first().unwrap(), d(2026, 3, 20));
    }

    #[test]
    fn multi_day_frequency_tiles_exactly_and_matches_multi_week() {
        // A year of 28D periods under an unadjusted
        // convention has every interior boundary exactly 28 days after the
        // previous one, and "4W" generates the identical boundary list.
        use crate::statics::conventions::Frequency;
        let days = Schedule::builder(
            d(2026, 1, 5),
            d(2027, 1, 4),
            Frequency::Days(28),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        for w in days.dates.windows(2).take(days.dates.len() - 2) {
            assert_eq!(
                i64::from((w[1] - w[0]).get_days()),
                28,
                "interior periods tile at 28d"
            );
        }
        let weeks = Schedule::builder(
            d(2026, 1, 5),
            d(2027, 1, 4),
            Frequency::Weeks(4),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        assert_eq!(days.dates, weeks.dates, "4W and 28D step identically");
    }

    /// The end-of-month flag is inert on a day- or week-stepped schedule,
    /// as it is in `Calendar::advance_with_roll`: a weekly grid seeded on a
    /// month end keeps every weekly boundary rather than snapping each to a
    /// month end and collapsing to a monthly grid.
    #[test]
    fn end_of_month_flag_is_inert_on_day_and_week_steps() {
        use crate::statics::conventions::Frequency;
        let build = |period: Period, end_of_month: bool| {
            Schedule::builder(d(2026, 1, 31), d(2026, 5, 31), period, &WeekendsOnly)
                .with_business_day_convention(BusinessDayConvention::Unadjusted)
                .with_stub(StubPeriodType::ShortFinal)
                .with_end_of_month(end_of_month)
                .build()
                .expect("a schedule")
                .dates
        };
        for period in [
            Frequency::Weeks(1).to_period(),
            Frequency::Days(28).to_period(),
        ] {
            let flagged = build(period, true);
            assert_eq!(
                flagged,
                build(period, false),
                "{period:?}: the flag changes nothing"
            );
            assert!(
                flagged.len() > 5,
                "{period:?}: not collapsed to a monthly grid"
            );
        }
        // The month step from the same seed is a month-end grid under the flag.
        assert_eq!(
            build(Period::new(1, PeriodUnit::Month), true),
            vec![
                d(2026, 1, 31),
                d(2026, 2, 28),
                d(2026, 3, 31),
                d(2026, 4, 30),
                d(2026, 5, 31)
            ]
        );
    }

    /// Generation on `WeekendsOnly` under `ModifiedFollowing`, so the anchor
    /// tests below depend on no holiday data.
    fn anchored(
        effective: Date,
        termination: Date,
        roll: RollConvention,
        stub: StubPeriodType,
    ) -> Vec<Date> {
        Schedule::builder(
            effective,
            termination,
            Period::new(6, PeriodUnit::Month),
            &WeekendsOnly,
        )
        .with_roll_convention(roll)
        .with_stub(stub)
        .build()
        .expect("a schedule")
        .dates
    }

    /// A caller holding only the adjusted seed recovers the unadjusted schedule
    /// by supplying the roll that generated it — and does **not** without it.
    ///
    /// The second half is what makes the first mean anything. Without it the
    /// assertion passes on any schedule whose seed already falls on a business
    /// day, which is most of them, and the test would go on passing if `roll`
    /// stopped being applied at all.
    #[test]
    fn an_adjusted_seed_under_its_roll_is_the_unadjusted_schedule() {
        // A final stub generates forward, so the *effective* date is the seed.
        let stub = StubPeriodType::ShortFinal;
        let effective = d(2000, 1, 1); // a Saturday
        let termination = d(2003, 1, 4);
        let adjusted = WeekendsOnly.adjust(effective, BusinessDayConvention::ModifiedFollowing);
        assert_ne!(
            adjusted, effective,
            "the seed must actually move under adjustment, or nothing below is tested"
        );

        let reference = anchored(effective, termination, RollConvention::Unadjusted, stub);

        // The roll naming the unadjusted seed's day of month recovers it,
        // because interior boundaries are snapped after generation and so
        // supersede the seed's own day.
        assert_eq!(
            anchored(
                adjusted,
                termination,
                RollConvention::DayOfMonth(u8::try_from(effective.day()).expect("1..=31")),
                stub,
            ),
            reference,
            "the roll did not recover the unadjusted schedule"
        );

        // Without the roll it does not: this is the 8.3e-04 silent wrong answer.
        assert_ne!(
            anchored(adjusted, termination, RollConvention::Unadjusted, stub),
            reference,
            "the adjusted seed produced the reference anyway, so the recovery above was vacuous"
        );
    }

    /// Which of the two dates has to be unadjusted follows the stub.
    ///
    /// Only the seed anchors the interior boundaries; the other date is a
    /// boundary and is adjusted on its own. So substituting an adjusted date
    /// moves the interior in one direction and is inert in the other — the
    /// coupling that makes the misreading fatal or invisible depending on an
    /// argument the caller may not connect to it.
    #[test]
    fn only_the_seed_carries_the_interior_boundaries() {
        let effective = d(2000, 1, 1); // a Saturday
        let termination = d(2003, 1, 4); // also a Saturday
        let mf = BusinessDayConvention::ModifiedFollowing;
        let eff_adj = WeekendsOnly.adjust(effective, mf);
        let term_adj = WeekendsOnly.adjust(termination, mf);
        assert_ne!(eff_adj, effective);
        assert_ne!(term_adj, termination);

        // The interior is what the seed anchors; the endpoints are adjusted
        // whatever was passed, so they are excluded from the comparison.
        let interior = |v: &[Date]| v[1..v.len() - 1].to_vec();

        for (stub, seed_is_effective) in [
            (StubPeriodType::ShortFinal, true),
            (StubPeriodType::ShortInitial, false),
        ] {
            let reference = anchored(effective, termination, RollConvention::Unadjusted, stub);
            let by_effective = anchored(eff_adj, termination, RollConvention::Unadjusted, stub);
            let by_termination = anchored(effective, term_adj, RollConvention::Unadjusted, stub);

            assert_eq!(
                interior(&by_effective) != interior(&reference),
                seed_is_effective,
                "{stub:?}: an adjusted effective moved the interior iff it is the seed"
            );
            assert_eq!(
                interior(&by_termination) != interior(&reference),
                !seed_is_effective,
                "{stub:?}: an adjusted termination moved the interior iff it is the seed"
            );
        }
    }

    /// Stated dates are taken exactly as written — no calendar, no roll, no
    /// adjustment — including a boundary a generator would never produce.
    #[test]
    fn stated_dates_are_taken_verbatim() {
        // The 4th and the 11th of January 2026 are Sundays. A generated
        // schedule under any real convention would have rolled both off the
        // weekend; a stated one keeps them, because stating is how a caller
        // says "these, not what your conventions would have made".
        let stated = vec![d(2026, 1, 4), d(2026, 1, 11), d(2026, 3, 2)];
        assert_eq!(stated[0].weekday(), jiff::civil::Weekday::Sunday);
        assert_eq!(stated[1].weekday(), jiff::civil::Weekday::Sunday);

        let schedule = Schedule::from_dates(stated.clone()).expect("well formed");
        assert_eq!(schedule.dates, stated);
        assert_eq!(
            schedule.periods(),
            vec![
                (d(2026, 1, 4), d(2026, 1, 11)),
                (d(2026, 1, 11), d(2026, 3, 2)),
            ]
        );
        // Periods of unequal length are not refused either: one week, then
        // seven. Irregularity is not ill-formedness.
        assert_eq!(i64::from((stated[1] - stated[0]).get_days()), 7);
        assert_eq!(i64::from((stated[2] - stated[1]).get_days()), 50);
    }

    /// Each of the three refusals fires on its own case, and the message says
    /// which one it was.
    ///
    /// Asserted separately rather than as "construction failed", because a
    /// single refusal covering all three would pass a test that only checked
    /// for an error.
    #[test]
    fn an_ill_formed_date_list_is_refused_naming_the_fault() {
        // Too few: one date delimits no period, and neither does none.
        for stated in [vec![], vec![d(2026, 1, 5)]] {
            let n = stated.len();
            let err = Schedule::from_dates(stated).expect_err("not a schedule");
            assert_eq!(err, ScheduleError::TooFewDates { stated: n });
            assert!(err.to_string().contains("at least two"), "{err}");
        }

        // Out of order.
        let err = Schedule::from_dates(vec![d(2026, 1, 5), d(2026, 4, 6), d(2026, 3, 2)])
            .expect_err("descending");
        assert_eq!(
            err,
            ScheduleError::OutOfOrder {
                at: 1,
                date: d(2026, 4, 6),
                next: d(2026, 3, 2),
            }
        );
        assert!(err.to_string().contains("must ascend"), "{err}");

        // Repeated — refused, *not* deduped the way generation dedups a
        // collision the adjustment produced.
        let repeated = vec![d(2026, 1, 5), d(2026, 4, 6), d(2026, 4, 6), d(2026, 7, 6)];
        let err = Schedule::from_dates(repeated).expect_err("repeated");
        assert_eq!(
            err,
            ScheduleError::RepeatedDate {
                at: 1,
                date: d(2026, 4, 6),
            }
        );
        assert!(err.to_string().contains("repeated"), "{err}");

        // The three messages are distinguishable from one another, which is
        // what "naming the fault" has to mean for a caller reading one.
        let messages = [
            ScheduleError::TooFewDates { stated: 1 }.to_string(),
            ScheduleError::OutOfOrder {
                at: 0,
                date: d(2026, 4, 6),
                next: d(2026, 3, 2),
            }
            .to_string(),
            ScheduleError::RepeatedDate {
                at: 0,
                date: d(2026, 4, 6),
            }
            .to_string(),
        ];
        for (i, a) in messages.iter().enumerate() {
            for b in messages.iter().skip(i + 1) {
                assert_ne!(a, b);
            }
        }
    }

    /// A schedule stated from a generated schedule's own dates *is* that
    /// schedule — the property that makes a stated one the same kind of value
    /// rather than a lookalike.
    #[test]
    fn a_stated_schedule_equals_the_generated_one_it_restates() {
        let generated = Schedule::builder(
            d(2026, 1, 5),
            d(2031, 1, 6),
            Period::new(6, PeriodUnit::Month),
            &WeekendsOnly,
        )
        .with_stub(StubPeriodType::ShortFinal)
        .build()
        .expect("a schedule");
        let stated = Schedule::from_dates(generated.dates.clone()).expect("well formed");
        assert_eq!(stated, generated);
        assert_eq!(stated.periods(), generated.periods());
    }

    #[test]
    fn a_cds_maturing_on_a_sunday_stays_ascending() {
        // The 2026-06-20 boundary is a Saturday and rolls to Monday 06-22,
        // past the unadjusted Sunday maturity; it merges into the maturity.
        let s = Schedule::builder(
            d(2026, 1, 5),
            d(2026, 6, 21),
            "3M".parse::<Period>().unwrap(),
            &WeekendsOnly,
        )
        .with_business_day_convention(BusinessDayConvention::Following)
        .with_stub(StubPeriodType::ShortFinal)
        .with_terminal_convention(BusinessDayConvention::Unadjusted)
        .with_date_generation(DateGenerationRule::Cds)
        .build()
        .expect("a schedule");
        assert_eq!(
            s.dates,
            vec![d(2025, 12, 22), d(2026, 3, 20), d(2026, 6, 21)]
        );
    }

    #[test]
    fn stub_generation_refuses_an_empty_or_reversed_term() {
        let build = |effective, termination| {
            Schedule::builder(
                effective,
                termination,
                "6M".parse::<Period>().unwrap(),
                &WeekendsOnly,
            )
            .with_business_day_convention(BusinessDayConvention::Following)
            .with_stub(StubPeriodType::ShortFinal)
            .build()
        };
        assert!(matches!(
            build(d(2026, 1, 5), d(2026, 1, 5)),
            Err(ScheduleError::RepeatedDate { .. })
        ));
        assert!(matches!(
            build(d(2027, 1, 5), d(2026, 1, 5)),
            Err(ScheduleError::OutOfOrder { .. })
        ));
    }
}
