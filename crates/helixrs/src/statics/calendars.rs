//! Business-day calendars and the `Calendar` abstraction.
//!
//! The module root holds the [`Calendar`] trait and its rule-based substrate
//! ([`NullCalendar`], [`WeekendsOnly`], [`JointCalendar`]). Jurisdiction
//! calendars are data-backed [`DataCalendar`] instances built from generated
//! holiday tables and reached through FpML business-center codes
//! ([`BusinessCenter`]) or the lookup DSL ([`lookup`]). A calendar answers for one axis; a value
//! date that must also be good on a second calendar is a [`SettlementLag`].

use jiff::civil::Date;
use std::sync::Arc;

use crate::core::convert::days_to_index;
use crate::core::vocabulary::impl_vocabulary;
use crate::statics::conventions::{BusinessDayConvention, RollConvention};
use crate::statics::time::period::{Period, PeriodUnit};

pub mod data;
mod data_calendar;
mod jurisdictions;
mod lookup;
mod settlement_lag;

pub use data_calendar::DataCalendar;
pub use jurisdictions::{
    BusinessCenter, MarketCalendar, RegisteredCalendar, UnknownBusinessCenter, registered_calendars,
};
pub use lookup::{
    CalendarIngestError, CalendarParseError, CalendarSpec, center, clear_ingested_calendars,
    ingest_calendar, ingest_calendars, ingested_calendars, lookup,
};
pub use settlement_lag::SettlementLag;
pub(crate) use settlement_lag::apply_lag;

/// A business-day calendar: which dates are good business days, plus the
/// date-rolling helpers built on that predicate.
///
/// Calendars are immutable shared reference data, so the trait requires
/// `Send + Sync` — this lets jurisdiction calendars be cached in statics behind
/// `Arc<dyn Calendar>`.
pub trait Calendar: Send + Sync {
    /// A short name for the calendar (diagnostic).
    #[allow(
        clippy::unnecessary_literal_bound,
        reason = "the default body returns a literal, but implementors return \
                  `&self.name`; a `&'static str` here would not compile for them"
    )]
    fn name(&self) -> &str {
        ""
    }

    /// What this calendar is saved as, where engine state is written out.
    /// Every calendar the crate builds says which of its kinds it is; one
    /// built elsewhere has no saved form, and writing state holding it fails.
    #[cfg(feature = "serde")]
    #[doc(hidden)]
    fn persisted(&self) -> crate::persist::SavedCalendar {
        crate::persist::SavedCalendar::Opaque(self.name().to_owned())
    }

    /// Whether `date` is a weekend (Saturday or Sunday by default).
    fn is_weekend(&self, date: Date) -> bool {
        let wd = date.weekday().to_monday_one_offset();
        wd >= 6
    }

    /// Whether `date` is closed **for a reason beyond the weekend**: a listed
    /// closure, not a Saturday. A weekend day carrying no listed closure is not
    /// a holiday, and the default answers `false` for every date accordingly.
    ///
    /// The trait states the reading rather than leaving it to each impl, because
    /// the two readings differ on roughly 104 days a year: were a data-backed
    /// calendar to answer "not a business day" while a joint one answered
    /// "closed beyond the weekend", the same question put to two calendars over
    /// the same closures would get two answers.
    ///
    /// What settles it is [`Calendar::is_business_day`]'s own default,
    /// `!is_weekend(date) && !is_holiday(date)`: that composition partitions the
    /// closed days into weekend and holiday, and its `!is_weekend` term is only
    /// non-redundant under this reading. It is also what
    /// [`Calendar::holidays`] already means by a holiday when weekends are
    /// excluded.
    fn is_holiday(&self, _date: Date) -> bool {
        false
    }

    /// Whether `date` is a good business day (not a weekend, not a holiday).
    fn is_business_day(&self, date: Date) -> bool {
        !self.is_weekend(date) && !self.is_holiday(date)
    }

    /// Rolls `date` to a business day per `business_day_convention`.
    fn adjust(&self, date: Date, business_day_convention: BusinessDayConvention) -> Date {
        use BusinessDayConvention::{
            Following, HalfMonthModifiedFollowing, ModifiedFollowing, ModifiedPreceding, Nearest,
            Preceding, Unadjusted,
        };
        match business_day_convention {
            Unadjusted => date,
            Following => self.next_business_day(date),
            Preceding => self.previous_business_day(date),
            ModifiedFollowing => {
                let f = self.next_business_day(date);
                if f.month() == date.month() {
                    f
                } else {
                    self.previous_business_day(date)
                }
            }
            ModifiedPreceding => {
                let p = self.previous_business_day(date);
                if p.month() == date.month() {
                    p
                } else {
                    self.next_business_day(date)
                }
            }
            Nearest => {
                if self.is_business_day(date) {
                    date
                } else {
                    let f = self.next_business_day(date);
                    let p = self.previous_business_day(date);
                    let to_f = i64::from((f - date).get_days());
                    let to_p = i64::from((date - p).get_days());
                    if to_f <= to_p { f } else { p }
                }
            }
            HalfMonthModifiedFollowing => {
                let f = self.next_business_day(date);
                // Roll back if the forward roll crosses the month end or, when
                // starting on or before the 15th, crosses the mid-month boundary.
                if f.month() != date.month() || (date.day() <= 15 && f.day() > 15) {
                    self.previous_business_day(date)
                } else {
                    f
                }
            }
        }
    }

    /// Advances `date` by `period` (calendar arithmetic), then adjusts the
    /// result per `business_day_convention`.
    ///
    /// When `end_of_month` is set, the seed is a business end-of-month (see
    /// [`Calendar::is_end_of_month`]), and the period unit is Month or Year, the
    /// result lands on the **business** end-of-month of the target month
    /// (the end-of-month roll rule: `28-Feb +6M → 31-Aug`). Otherwise the
    /// result is the calendar arithmetic adjusted by `business_day_convention`.
    fn advance(
        &self,
        date: Date,
        period: Period,
        business_day_convention: BusinessDayConvention,
        end_of_month: bool,
    ) -> Date {
        self.advance_with_roll(
            date,
            period,
            RollConvention::Unadjusted,
            business_day_convention,
            end_of_month,
        )
    }

    /// Advances `date` by `period`, snaps the result by `roll_convention`, then adjusts it
    /// per `business_day_convention` — the roll-aware form of [`Calendar::advance`], which is
    /// this method under [`RollConvention::Unadjusted`].
    ///
    /// The roll is what makes a tenor advance reproduce a schedule boundary: a
    /// month step clamps into short months (31 Jan + 1M = 28 Feb), and a
    /// day-of-month roll restores the day the schedule anchors on rather than
    /// ratcheting it down. Schedule generation applies
    /// [`RollConvention::apply`], the same operation this does.
    ///
    /// `end_of_month` supersedes `roll_convention`, matching schedule generation: when the
    /// mode fires — the seed is a business month-end anchor and the period unit
    /// is Month or Year — the result is the business end-of-month of the target
    /// month and the roll is not applied.
    fn advance_with_roll(
        &self,
        date: Date,
        period: Period,
        roll_convention: RollConvention,
        business_day_convention: BusinessDayConvention,
        end_of_month: bool,
    ) -> Date {
        if end_of_month
            && matches!(period.unit, PeriodUnit::Month | PeriodUnit::Year)
            && self.is_month_end_anchor(date)
        {
            self.last_business_day_of_month(add_period(date, period))
        } else {
            self.adjust(
                roll_convention.apply(add_period(date, period)),
                business_day_convention,
            )
        }
    }

    /// The last **business** day of `date`'s month — the latest good business
    /// day in the month (weekends and holidays rolled back).
    ///
    /// This is the *business* month end. The *calendar* month end is
    /// [`last_day_of_month`], the day this rolls back from; the two differ
    /// whenever a month ends on a weekend or a holiday.
    fn last_business_day_of_month(&self, date: Date) -> Date {
        self.previous_business_day(last_day_of_month(date))
    }

    /// Whether `date` is the last business day of its month (its business
    /// end-of-month). Strict: a trailing
    /// weekend day after the last business day is *not* end-of-month (use
    /// [`Calendar::is_month_end_anchor`] for the end-of-month *roll* gate, which
    /// also fires on those trailing days).
    fn is_end_of_month(&self, date: Date) -> bool {
        self.is_business_day(date) && date == self.last_business_day_of_month(date)
    }

    /// Whether `date` anchors the end-of-month roll: it is on or after its
    /// month's last business day. This fires for the last business day *and* any
    /// trailing weekend/holiday days (so a month-end falling on a weekend, e.g.
    /// Sat 28-Feb, still anchors the rule), matching the end-of-month advance
    /// behaviour in [`Calendar::advance`].
    fn is_month_end_anchor(&self, date: Date) -> bool {
        date >= self.last_business_day_of_month(date)
    }

    /// The first business day on or after `date`.
    fn next_business_day(&self, date: Date) -> Date {
        let mut d = date;
        while !self.is_business_day(d) {
            d = d
                .tomorrow()
                .expect("date overflow advancing to business day");
        }
        d
    }

    /// The first business day on or before `date`.
    fn previous_business_day(&self, date: Date) -> Date {
        let mut d = date;
        while !self.is_business_day(d) {
            d = d
                .yesterday()
                .expect("date underflow advancing to business day");
        }
        d
    }

    /// Shifts `date` by `n` good business days, skipping weekends and holidays.
    /// Negative `n` looks backward; `n == 0` returns `date` unchanged (even if it
    /// is itself a holiday). Each counted step lands on a business day — this is
    /// the primitive a fixing lag (e.g. `-2` business days off the reset anchor)
    /// is built on.
    fn add_business_days(&self, date: Date, n: i64) -> Date {
        let mut d = date;
        let mut remaining = n.abs();
        while remaining > 0 {
            d = if n >= 0 {
                d.tomorrow().expect("date overflow advancing business days")
            } else {
                d.yesterday()
                    .expect("date underflow advancing business days")
            };
            if self.is_business_day(d) {
                remaining -= 1;
            }
        }
        d
    }

    /// The number of business days in the half-open interval `[start, end)`.
    /// Returns `0` when `start >= end`. This is the count `BUS/252` divides by
    /// 252. The default iterates day by day; the data-backed calendars
    /// ([`DataCalendar`], [`JointCalendar`]) override it with an O(1)
    /// prefix-sum subtraction over their precomputed business-day grid.
    fn business_days_between(&self, start: Date, end: Date) -> i64 {
        if start >= end {
            return 0;
        }
        self.business_days_between_inc(start, end, true, false)
    }

    /// The number of business days between `from` and `to` with caller-controlled
    /// inclusion of each endpoint. When
    /// `to < from` the count is the negation of the forward count with the
    /// inclusion flags swapped; when `to == from` the result is `1` only if both
    /// endpoints are included and the date is a business day. The two-argument
    /// [`Calendar::business_days_between`] is the `[start, end)` case
    /// (`include_first = true`, `include_last = false`).
    fn business_days_between_inc(
        &self,
        from: Date,
        to: Date,
        include_first: bool,
        include_last: bool,
    ) -> i64 {
        use std::cmp::Ordering;
        match from.cmp(&to) {
            Ordering::Less => days_between_impl(self, from, to, include_first, include_last),
            Ordering::Greater => -days_between_impl(self, to, from, include_last, include_first),
            Ordering::Equal => {
                i64::from(include_first && include_last && self.is_business_day(from))
            }
        }
    }

    /// The holidays in the inclusive range `[start, end]`, ascending. Weekends are
    /// included only when `include_weekends` is set; a "holiday" is any
    /// non-business day.
    fn holidays(&self, start: Date, end: Date, include_weekends: bool) -> Vec<Date> {
        let mut result = Vec::new();
        let mut d = start;
        while d <= end {
            if !self.is_business_day(d) && (include_weekends || !self.is_weekend(d)) {
                result.push(d);
            }
            d = match d.tomorrow().ok() {
                Some(n) => n,
                None => break,
            };
        }
        result
    }

    /// The business days in the inclusive range `[start, end]`, ascending.
    fn business_days(&self, start: Date, end: Date) -> Vec<Date> {
        let mut result = Vec::new();
        let mut d = start;
        while d <= end {
            if self.is_business_day(d) {
                result.push(d);
            }
            d = match d.tomorrow().ok() {
                Some(n) => n,
                None => break,
            };
        }
        result
    }
}

/// A derivation that cannot be carried out.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CalendarAmendError {
    /// One date was named as both closing and opening. There is no reading of
    /// that under which the caller gets what they asked for, and resolving it by
    /// argument order would hide the mistake rather than report it.
    Contradictory(Date),
}

impl std::fmt::Display for CalendarAmendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalendarAmendError::Contradictory(date) => write!(
                f,
                "{date} is named as both closing and opening; a date can be one or \
                 the other, and which was meant cannot be inferred"
            ),
        }
    }
}

impl std::error::Error for CalendarAmendError {}

/// Derives a **new** calendar from `base`, closing the dates in `closing` and
/// opening those in `opening`.
///
/// This is how a caller says "GBLO, plus the closure announced after the shipped
/// table was generated" without enumerating a century of UK bank holidays.
/// [`DataCalendar::new`] is the absolute constructor — it takes the whole holiday
/// set; this is the relative one.
///
/// # It derives, it does not amend
///
/// `base` is not modified and cannot be: the `Calendar` trait exposes no
/// mutators. Nothing is registered, no cache is invalidated, and every holder of
/// every calendar — `base` included — resolves afterwards exactly as before. The
/// result is a value the caller passes explicitly.
///
/// The result takes a name of its own (`<GBLO amended>`), which the calendar
/// [`lookup`] refuses. Two calendars claiming one centre and disagreeing about
/// its holidays is the failure the registry exists to prevent; two calendars
/// under two names is just two calendars. To make every *later* lookup of a
/// centre answer with other holidays, ingest a [`CalendarSpec`] under its code
/// with [`ingest_calendar`] instead — the one operation that rebinds a code.
///
/// # Both date sets are taken at once
///
/// Each call rebuilds the calendar's grid, so a chain of single-date calls pays
/// that cost per link. Taking both sets together also makes the result
/// independent of the order the caller supplies them in.
///
/// # Cost
///
/// This is a **setup-time** call, not a per-query one: it reads `base`'s holidays
/// out day by day over the generated horizon and builds a fresh business-day
/// grid — roughly half a millisecond. It buys back the O(1) probe and the O(1)
/// business-day count, which a calendar wrapping `base` and consulting it per
/// query would lose. Derive once and hold the result; do not call this on a
/// pricing path.
///
/// # Errors
///
/// [`CalendarAmendError::Contradictory`] if a date is named in both sets.
///
/// # Panics
///
/// Never. The weekend probe walks seven days from a hard-coded 2024-01-01,
/// which is representable, as are the six days after it; a panic here would mean
/// jiff had produced a date it cannot represent.
pub fn amended(
    base: &dyn Calendar,
    closing: &[Date],
    opening: &[Date],
) -> Result<Arc<dyn Calendar>, CalendarAmendError> {
    // Refuse before doing any work. The earliest contradicting date is reported
    // rather than the first encountered, so the message does not depend on the
    // order the caller happened to list them in.
    let opened: std::collections::HashSet<Date> = opening.iter().copied().collect();
    if let Some(clash) = closing.iter().filter(|d| opened.contains(d)).min() {
        return Err(CalendarAmendError::Contradictory(*clash));
    }

    // The weekend mask is not on the trait, but it is recoverable: every calendar
    // here has a genuinely weekly weekend, so seven consecutive days from a known
    // Monday determine it.
    let mut weekmask = [false; 7];
    let mut probe = Date::new(2024, 1, 1).expect("2024-01-01 is a Monday");
    for _ in 0..7 {
        weekmask[usize::from(probe.weekday().to_monday_zero_offset().unsigned_abs())] =
            base.is_weekend(probe);
        probe = probe
            .tomorrow()
            .expect("seven days from 2024-01-01 are in range");
    }

    // Read the holidays back out over the same horizon the grid is built across,
    // taken from `data_calendar` rather than restated here so the two cannot
    // drift. `include_weekends = false` keeps the set to listed closures: the
    // weekend days are carried by the mask.
    let mut holidays: std::collections::HashSet<Date> = base
        .holidays(
            data_calendar::horizon_start(),
            data_calendar::horizon_end(),
            false,
        )
        .into_iter()
        .collect();
    holidays.extend(closing.iter().copied());
    for date in opening {
        holidays.remove(date);
    }

    let name = format!("<{} amended>", base.name());
    Ok(Arc::new(DataCalendar::new(name, holidays, weekmask)))
}

/// Adds a period, clamping the day to the length of the destination month.
///
/// # Panics
/// If the result is outside Jiff's range. Use [`checked_add_period`] for external inputs.
pub fn add_period(date: Date, period: Period) -> Date {
    checked_add_period(date, period).expect("date arithmetic overflow")
}

/// Calendar arithmetic that rejects an unrepresentable span or result.
pub fn checked_add_period(date: Date, period: Period) -> Option<Date> {
    let n = i64::from(period.multiplier);
    let span = jiff::Span::new();
    let step = match period.unit {
        PeriodUnit::Day => span.try_days(n),
        PeriodUnit::Week => span.try_days(n * 7),
        PeriodUnit::Month => span.try_months(n),
        PeriodUnit::Year => span.try_months(n * 12),
        PeriodUnit::Term => return Some(date),
    }
    .ok()?;
    date.checked_add(step).ok()
}

/// The last **calendar** day of `date`'s month — calendar-blind: it ignores
/// weekends and holidays, so it can land on a day no market is open.
///
/// This is the *calendar* month end. The *business* month end is
/// [`Calendar::last_business_day_of_month`], which rolls this day back to the month's last
/// good business day; the two differ whenever a month ends on a weekend or a
/// holiday. Take this one when the month's shape is what matters (a roll
/// convention, a day-of-month clamp) and the business one when a market must
/// be open on the result.
pub fn last_day_of_month(date: Date) -> Date {
    date.last_of_month()
}

/// Counts business days for the forward case (`from < to`) with endpoint
/// inclusion flags. The last endpoint is counted up front when included; the
/// loop covers `[from-or-from+1, to)`.
fn days_between_impl(
    cal: &(impl Calendar + ?Sized),
    from: Date,
    to: Date,
    include_first: bool,
    include_last: bool,
) -> i64 {
    let mut res = i64::from(include_last && cal.is_business_day(to));
    let mut d = if include_first {
        from
    } else {
        from.tomorrow()
            .expect("date overflow counting business days")
    };
    while d < to {
        res += i64::from(cal.is_business_day(d));
        d = d.tomorrow().expect("date overflow counting business days");
    }
    res
}

/// A calendar on which every day is a business day.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullCalendar;

impl Calendar for NullCalendar {
    fn name(&self) -> &'static str {
        "Null"
    }
    #[cfg(feature = "serde")]
    fn persisted(&self) -> crate::persist::SavedCalendar {
        crate::persist::SavedCalendar::Null
    }
    fn is_weekend(&self, _date: Date) -> bool {
        false
    }
    fn is_business_day(&self, _date: Date) -> bool {
        true
    }
    // Every day is a business day, so counting is pure date arithmetic — the
    // default day-by-day walk would make Bus/252 accrual O(span).
    fn business_days_between_inc(
        &self,
        from: Date,
        to: Date,
        include_first: bool,
        include_last: bool,
    ) -> i64 {
        if from == to {
            return i64::from(include_first && include_last);
        }
        let span = i64::from((to - from).get_days()).abs() + 1;
        let counted = span - i64::from(!include_first) - i64::from(!include_last);
        if from < to { counted } else { -counted }
    }
}

/// A calendar whose only closures are Saturdays and Sundays.
#[derive(Clone, Copy, Debug, Default)]
pub struct WeekendsOnly;

impl Calendar for WeekendsOnly {
    fn name(&self) -> &'static str {
        "WeekendsOnly"
    }
    #[cfg(feature = "serde")]
    fn persisted(&self) -> crate::persist::SavedCalendar {
        crate::persist::SavedCalendar::WeekendsOnly
    }
    // Closed-form week arithmetic — the default day-by-day walk would make
    // Bus/252 accrual O(span).
    fn business_days_between_inc(
        &self,
        from: Date,
        to: Date,
        include_first: bool,
        include_last: bool,
    ) -> i64 {
        use std::cmp::Ordering;
        const WEEKEND: [bool; 7] = [false, false, false, false, false, true, true];
        match from.cmp(&to) {
            Ordering::Equal => {
                i64::from(include_first && include_last && self.is_business_day(from))
            }
            Ordering::Less => {
                let start = if include_first {
                    from
                } else {
                    from.tomorrow()
                        .expect("date overflow counting business days")
                };
                i64::from(include_last && self.is_business_day(to))
                    + data_calendar::weekmask_open_days(start, to, WEEKEND)
            }
            Ordering::Greater => {
                -self.business_days_between_inc(to, from, include_last, include_first)
            }
        }
    }
}

/// How a [`JointCalendar`] combines its members.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum JointCalendarRule {
    /// A date is a holiday if it is a holiday in ANY member (union of closures).
    JoinHolidays,
    /// A date is a business day if it is a business day in ANY member
    /// (intersection of closures).
    JoinBusinessDays,
}

impl_vocabulary! {
    JointCalendarRule, "joint calendar rule";
    JoinHolidays     => "join_holidays";
    JoinBusinessDays => "join_business_days";
}

/// A calendar combining several underlying calendars by a [`JointCalendarRule`].
///
/// The member calendars are immutable after construction (the `Calendar` trait
/// exposes no mutators), so [`JointCalendar::new`] materializes the joint
/// classification into a single merged business-day grid over the generated
/// holiday horizon — per-day queries and business-day counts inside the horizon
/// are O(1) and never fan out to the members. Outside the horizon the members
/// are probed directly (each degrades per its own documented fallback), so the
/// joint classification is unchanged everywhere.
#[derive(Clone)]
pub struct JointCalendar {
    members: Vec<Arc<dyn Calendar>>,
    rule: JointCalendarRule,
    /// Merged member classification over the generated horizon; see the type
    /// docs for the members-immutable precondition this build relies on.
    merged: data_calendar::BusinessDayGrid,
    /// The members' names comma-joined where the rule joins holidays — the
    /// spelling the calendar parser builds this join from — else `Joint`.
    name: String,
}

impl JointCalendar {
    /// Combines `members` under the given `rule`.
    ///
    /// # Panics
    ///
    /// Never in practice. The grid spans the data calendars' own fixed horizon
    /// (`data_calendar::horizon_start` to `horizon_end`), whose bounds are date
    /// literals `jiff` accepts.
    pub fn new(members: Vec<Arc<dyn Calendar>>, rule: JointCalendarRule) -> Self {
        let (start, end) = (data_calendar::horizon_start(), data_calendar::horizon_end());
        let days = days_to_index(i64::from((end - start).get_days()) + 1);
        let merged = data_calendar::BusinessDayGrid::build(start, days, |d| {
            joint_is_business_day(&members, rule, d)
        });
        // Commas for the holiday join a lookup expression spells; `+` for the
        // business-day join, which no expression spells, so the two names
        // never read alike.
        let separator = match rule {
            JointCalendarRule::JoinHolidays => ",",
            JointCalendarRule::JoinBusinessDays => "+",
        };
        let name = members
            .iter()
            .map(|c| c.name())
            .collect::<Vec<_>>()
            .join(separator);
        JointCalendar {
            members,
            rule,
            merged,
            name,
        }
    }

    /// Business days in the half-open range `[from, to)` (`from <= to`): the
    /// in-horizon part is an O(1) prefix-sum subtraction on the merged grid;
    /// any out-of-horizon spill steps by day against the members (no holiday
    /// data exists there, so the spill is rare and short in practice).
    fn count_half_open(&self, from: Date, to: Date) -> i64 {
        let h0 = self.merged.start();
        let h1 = self.merged.end_exclusive();
        let mut count = self.merged.count_in_horizon(from, to);
        let spill = |mut day: Date, stop: Date| {
            let mut n = 0;
            while day < stop {
                n += i64::from(self.is_business_day(day));
                day = day
                    .tomorrow()
                    .expect("date overflow counting business days");
            }
            n
        };
        if from < h0 {
            count += spill(from, to.min(h0));
        }
        if to > h1 {
            count += spill(from.max(h1), to);
        }
        count
    }

    /// Forward-ordered (`from < to`) count with endpoint-inclusion flags.
    fn count_forward(&self, from: Date, to: Date, include_first: bool, include_last: bool) -> i64 {
        let mut res = self.count_half_open(from, to);
        if !include_first {
            res -= i64::from(self.is_business_day(from));
        }
        if include_last {
            res += i64::from(self.is_business_day(to));
        }
        res
    }
}

/// The joint per-day classification straight off the members.
fn joint_is_business_day(
    members: &[Arc<dyn Calendar>],
    rule: JointCalendarRule,
    date: Date,
) -> bool {
    match rule {
        JointCalendarRule::JoinHolidays => members.iter().all(|c| c.is_business_day(date)),
        JointCalendarRule::JoinBusinessDays => members.iter().any(|c| c.is_business_day(date)),
    }
}

impl Calendar for JointCalendar {
    fn name(&self) -> &str {
        &self.name
    }

    #[cfg(feature = "serde")]
    fn persisted(&self) -> crate::persist::SavedCalendar {
        if let Some(named) = crate::persist::SavedCalendar::by_name(self) {
            return named;
        }
        crate::persist::SavedCalendar::Joint {
            members: self.members.iter().map(|m| m.persisted()).collect(),
            rule: self.rule,
        }
    }

    // is_weekend/is_holiday are overridden alongside is_business_day so the
    // three stay mutually consistent: wrappers that derive business days from
    // the weekend/holiday pair (e.g. `amended`, reading the holidays back out) must see
    // the joint closures, not the trait defaults (which would silently drop
    // every member holiday).
    fn is_weekend(&self, date: Date) -> bool {
        match self.rule {
            JointCalendarRule::JoinHolidays => self.members.iter().any(|c| c.is_weekend(date)),
            JointCalendarRule::JoinBusinessDays => self.members.iter().all(|c| c.is_weekend(date)),
        }
    }

    fn is_holiday(&self, date: Date) -> bool {
        !self.is_business_day(date) && !self.is_weekend(date)
    }

    fn is_business_day(&self, date: Date) -> bool {
        match self.merged.day_index(date) {
            Some(idx) => self.merged.is_business(idx),
            None => joint_is_business_day(&self.members, self.rule, date),
        }
    }

    fn business_days_between(&self, start: Date, end: Date) -> i64 {
        if start >= end {
            return 0;
        }
        self.count_forward(start, end, true, false)
    }

    fn business_days_between_inc(
        &self,
        from: Date,
        to: Date,
        include_first: bool,
        include_last: bool,
    ) -> i64 {
        use std::cmp::Ordering;
        match from.cmp(&to) {
            Ordering::Less => self.count_forward(from, to, include_first, include_last),
            Ordering::Greater => -self.count_forward(to, from, include_last, include_first),
            Ordering::Equal => {
                i64::from(include_first && include_last && self.is_business_day(from))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A calendar closed on Mondays beyond the weekend.
    #[derive(Debug)]
    struct MondaysClosed;
    impl Calendar for MondaysClosed {
        fn is_holiday(&self, date: Date) -> bool {
            date.weekday().to_monday_one_offset() == 1
        }
    }

    /// A roll changes the advanced date where the month step clamped, and
    /// leaves it alone where there was nothing to restore.
    #[test]
    fn a_roll_restores_the_day_a_month_step_clamped() {
        let cal = WeekendsOnly;
        let one_month = Period::new(1, PeriodUnit::Month);
        // 31 Jan + 1M clamps to 28 Feb. A day-of-month roll of 31 cannot undo
        // that within February — but the *next* step off 28 Feb shows the
        // difference: unrolled it clamps onward to 28 Mar, rolled it restores
        // the 31st.
        let end_feb = Date::new(2026, 2, 28).unwrap();
        let unrolled = cal.advance(end_feb, one_month, BusinessDayConvention::Unadjusted, false);
        let rolled = cal.advance_with_roll(
            end_feb,
            one_month,
            RollConvention::DayOfMonth(31),
            BusinessDayConvention::Unadjusted,
            false,
        );
        assert_eq!(unrolled, Date::new(2026, 3, 28).unwrap());
        assert_eq!(rolled, Date::new(2026, 3, 31).unwrap());
        assert_ne!(unrolled, rolled);

        // Where the seed's day already matches the roll, the roll is inert.
        let mid = Date::new(2026, 3, 15).unwrap();
        assert_eq!(
            cal.advance(mid, one_month, BusinessDayConvention::Following, false),
            cal.advance_with_roll(
                mid,
                one_month,
                RollConvention::DayOfMonth(15),
                BusinessDayConvention::Following,
                false
            )
        );
    }

    /// The end-of-month mode supersedes the roll in the advance, exactly as it
    /// does in schedule generation.
    #[test]
    fn the_end_of_month_mode_supersedes_the_roll_in_an_advance() {
        let cal = WeekendsOnly;
        let one_month = Period::new(1, PeriodUnit::Month);
        // 2026-05-29 is the last business day of May (the 31st is a Sunday), so
        // it anchors the roll.
        let anchor = Date::new(2026, 5, 29).unwrap();
        assert!(cal.is_month_end_anchor(anchor));
        let under_mode = cal.advance_with_roll(
            anchor,
            one_month,
            RollConvention::DayOfMonth(15),
            BusinessDayConvention::Unadjusted,
            true,
        );
        // June's business month end, not the 15th the roll names.
        assert_eq!(under_mode, Date::new(2026, 6, 30).unwrap());
        assert_ne!(under_mode.day(), 15);
    }

    /// The calendar month end and the business month end are different dates
    /// wherever a month ends on a non-business day, and each is reachable.
    #[test]
    fn the_two_month_ends_differ_across_a_weekend() {
        let cal = WeekendsOnly;
        // May 2026 ends on Sunday the 31st.
        let mid_may = Date::new(2026, 5, 11).unwrap();
        let calendar_end = last_day_of_month(mid_may);
        let business_end = cal.last_business_day_of_month(mid_may);
        assert_eq!(calendar_end, Date::new(2026, 5, 31).unwrap());
        assert_eq!(business_end, Date::new(2026, 5, 29).unwrap());
        assert_ne!(calendar_end, business_end);
        // And they coincide where the month ends on a business day: June 2026
        // ends on Tuesday the 30th.
        let mid_june = Date::new(2026, 6, 11).unwrap();
        assert_eq!(
            last_day_of_month(mid_june),
            cal.last_business_day_of_month(mid_june)
        );
    }

    /// The strict month-end predicate and the end-of-month *roll* anchor are
    /// not the same question: a trailing weekend day anchors the roll and is
    /// not itself the business month end.
    #[test]
    fn a_trailing_weekend_day_anchors_the_roll_without_being_month_end() {
        let cal = WeekendsOnly;
        let friday = Date::new(2026, 5, 29).unwrap();
        let saturday = Date::new(2026, 5, 30).unwrap();
        let sunday = Date::new(2026, 5, 31).unwrap();

        assert!(cal.is_end_of_month(friday));
        assert!(cal.is_month_end_anchor(friday));

        for trailing in [saturday, sunday] {
            assert!(
                !cal.is_end_of_month(trailing),
                "{trailing} is not a business day and cannot be the business month end"
            );
            assert!(
                cal.is_month_end_anchor(trailing),
                "{trailing} still anchors the end-of-month roll"
            );
        }

        // A day before the last business day is neither.
        let thursday = Date::new(2026, 5, 28).unwrap();
        assert!(!cal.is_end_of_month(thursday));
        assert!(!cal.is_month_end_anchor(thursday));
    }

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn following_lands_on_business_day() {
        let cal = WeekendsOnly;
        // Saturday adjusts Following to Monday.
        assert_eq!(
            cal.adjust(d(2026, 5, 30), BusinessDayConvention::Following),
            d(2026, 6, 1)
        );
    }

    #[test]
    fn modified_following_rolls_back_across_month() {
        let cal = WeekendsOnly;
        // 2026-05-31 is a Sunday; Following would go to Mon 2026-06-01 (next
        // month), so ModifiedFollowing rolls back to Fri 2026-05-29.
        assert_eq!(
            cal.adjust(d(2026, 5, 31), BusinessDayConvention::ModifiedFollowing),
            d(2026, 5, 29)
        );
    }

    #[test]
    fn joint_unions_closures() {
        // A calendar closed on Mondays, joined with WeekendsOnly.
        let joint = JointCalendar::new(
            vec![Arc::new(WeekendsOnly), Arc::new(MondaysClosed)],
            JointCalendarRule::JoinHolidays,
        );
        assert!(!joint.is_business_day(d(2026, 6, 1))); // Monday closed by member
        assert!(joint.is_business_day(d(2026, 6, 2))); // Tuesday open
    }

    #[test]
    fn joint_weekend_holiday_business_stay_consistent() {
        // A wrapper deriving business days from the weekend/holiday pair (as
        // `amended` does) must classify identically to the
        // joint's own is_business_day — the joint must not fall back to the
        // trait-default is_holiday (always false).
        let joint = JointCalendar::new(
            vec![Arc::new(WeekendsOnly), Arc::new(MondaysClosed)],
            JointCalendarRule::JoinHolidays,
        );
        // Mon 2026-06-01: member holiday, not a weekend.
        assert!(joint.is_holiday(d(2026, 6, 1)));
        assert!(!joint.is_weekend(d(2026, 6, 1)));
        // Sat 2026-05-30: weekend, not a holiday.
        assert!(joint.is_weekend(d(2026, 5, 30)));
        assert!(!joint.is_holiday(d(2026, 5, 30)));
        // Derived classification equals the direct one across a full week.
        let mut day = d(2026, 5, 30);
        while day <= d(2026, 6, 5) {
            assert_eq!(
                joint.is_business_day(day),
                !joint.is_weekend(day) && !joint.is_holiday(day),
                "inconsistent classification on {day}"
            );
            day = day.tomorrow().unwrap();
        }
    }

    #[test]
    fn advance_adds_period_and_adjusts() {
        let cal = WeekendsOnly;
        // 2026-06-01 (Mon) + 3M = 2026-09-01 (Tue), a business day.
        assert_eq!(
            cal.advance(
                d(2026, 6, 1),
                Period::new(3, PeriodUnit::Month),
                BusinessDayConvention::Following,
                false,
            ),
            d(2026, 9, 1)
        );
    }

    #[test]
    fn add_business_days_skips_weekends() {
        let cal = WeekendsOnly;
        // Mon 2026-06-01: −2 business days lands on Thu 2026-05-28 (skipping the
        // weekend), +1 lands on Tue 2026-06-02, and 0 is a no-op.
        assert_eq!(cal.add_business_days(d(2026, 6, 1), -2), d(2026, 5, 28));
        assert_eq!(cal.add_business_days(d(2026, 6, 1), 1), d(2026, 6, 2));
        assert_eq!(cal.add_business_days(d(2026, 6, 1), 0), d(2026, 6, 1));
    }

    #[test]
    fn half_month_modified_following_rolls_forward_within_half_month() {
        let cal = WeekendsOnly;
        // Sat 2026-08-08 → next business day Mon 2026-08-10; both on/before the
        // 15th, so it rolls forward.
        assert_eq!(
            cal.adjust(
                d(2026, 8, 8),
                BusinessDayConvention::HalfMonthModifiedFollowing
            ),
            d(2026, 8, 10)
        );
    }

    #[test]
    fn half_month_modified_following_rolls_back_across_mid_month() {
        let cal = WeekendsOnly;
        // Sat 2026-08-15 → Following would reach Mon 2026-08-17 (past the 15th),
        // so it rolls back to Fri 2026-08-14.
        assert_eq!(
            cal.adjust(
                d(2026, 8, 15),
                BusinessDayConvention::HalfMonthModifiedFollowing
            ),
            d(2026, 8, 14)
        );
    }

    #[test]
    fn half_month_modified_following_rolls_back_across_month_end() {
        let cal = WeekendsOnly;
        // Sat 2026-05-30 → Following would reach Mon 2026-06-01 (next month), so
        // it rolls back to Fri 2026-05-29.
        assert_eq!(
            cal.adjust(
                d(2026, 5, 30),
                BusinessDayConvention::HalfMonthModifiedFollowing
            ),
            d(2026, 5, 29)
        );
    }

    #[test]
    fn business_days_between_inclusive_endpoints() {
        let cal = WeekendsOnly;
        // Mon 2026-06-01 .. Fri 2026-06-05, all business days.
        let mon = d(2026, 6, 1);
        let fri = d(2026, 6, 5);
        // [Mon, Fri): Mon..Thu = 4.
        assert_eq!(cal.business_days_between_inc(mon, fri, true, false), 4);
        // Both endpoints included: Mon..Fri = 5.
        assert_eq!(cal.business_days_between_inc(mon, fri, true, true), 5);
        // Neither endpoint: Tue..Thu = 3.
        assert_eq!(cal.business_days_between_inc(mon, fri, false, false), 3);
        // Last only: Tue..Fri = 4.
        assert_eq!(cal.business_days_between_inc(mon, fri, false, true), 4);
    }

    #[test]
    fn business_days_between_two_arg_is_half_open() {
        let cal = WeekendsOnly;
        let mon = d(2026, 6, 1);
        let fri = d(2026, 6, 5);
        // Two-arg form equals (include_first = true, include_last = false).
        assert_eq!(
            cal.business_days_between(mon, fri),
            cal.business_days_between_inc(mon, fri, true, false)
        );
        // A reversed range is 0 for the two-arg form.
        assert_eq!(cal.business_days_between(fri, mon), 0);
    }

    #[test]
    fn business_days_between_reversed_negates() {
        let cal = WeekendsOnly;
        let mon = d(2026, 6, 1);
        let fri = d(2026, 6, 5);
        let fwd = cal.business_days_between_inc(mon, fri, true, false);
        // Reversed with swapped flags negates the forward count.
        assert_eq!(cal.business_days_between_inc(fri, mon, false, true), -fwd);
        // Equal endpoints: 1 only when both included and it's a business day.
        assert_eq!(cal.business_days_between_inc(mon, mon, true, true), 1);
        assert_eq!(cal.business_days_between_inc(mon, mon, true, false), 0);
    }

    #[test]
    fn holiday_and_business_day_lists() {
        let cal = WeekendsOnly;
        let from = d(2026, 6, 1); // Mon
        let to = d(2026, 6, 7); // Sun
        // Business days Mon..Fri, ascending.
        let bdays = cal.business_days(from, to);
        assert_eq!(
            bdays,
            vec![
                d(2026, 6, 1),
                d(2026, 6, 2),
                d(2026, 6, 3),
                d(2026, 6, 4),
                d(2026, 6, 5),
            ]
        );
        assert!(bdays.windows(2).all(|w| w[0] < w[1]));
        // Weekends excluded by default: no holidays in a weekends-only calendar.
        assert!(cal.holidays(from, to, false).is_empty());
        // Weekends included: Sat + Sun.
        assert_eq!(
            cal.holidays(from, to, true),
            vec![d(2026, 6, 6), d(2026, 6, 7)]
        );
    }

    #[test]
    fn advance_end_of_month_promotes_and_clamps() {
        let cal = NullCalendar; // every day a business day: isolate the promote rule
        let bdc = BusinessDayConvention::Unadjusted;
        let m = |n| Period::new(n, PeriodUnit::Month);
        // 28-Feb (a month-end) +6M promotes to 31-Aug, not 28-Aug.
        assert_eq!(cal.advance(d(2026, 2, 28), m(6), bdc, true), d(2026, 8, 31));
        // 31-Jan +3M clamps to 30-Apr (April has 30 days).
        assert_eq!(cal.advance(d(2026, 1, 31), m(3), bdc, true), d(2026, 4, 30));
    }

    #[test]
    fn advance_end_of_month_is_inert_off_anchor_or_short_units() {
        let cal = NullCalendar;
        let bdc = BusinessDayConvention::Unadjusted;
        let m = |n| Period::new(n, PeriodUnit::Month);
        // A non-month-end seed is unaffected by the flag.
        assert_eq!(
            cal.advance(d(2026, 6, 15), m(3), bdc, true),
            cal.advance(d(2026, 6, 15), m(3), bdc, false),
        );
        // Day/Week units never promote, even from a month-end seed.
        let wk = Period::new(2, PeriodUnit::Week);
        assert_eq!(
            cal.advance(d(2026, 1, 31), wk, bdc, true),
            cal.advance(d(2026, 1, 31), wk, bdc, false),
        );
    }

    #[test]
    fn joint_merged_grid_matches_per_member_probing() {
        // Two real jurisdiction calendars under both join rules: the merged
        // grid must reproduce the per-member fan-out for every day across the
        // horizon (sampled) and exactly at/beyond both horizon edges.
        let members: Vec<Arc<dyn Calendar>> = vec![
            BusinessCenter::Usny.calendar(),
            BusinessCenter::Gblo.calendar(),
        ];
        for rule in [
            JointCalendarRule::JoinHolidays,
            JointCalendarRule::JoinBusinessDays,
        ] {
            let joint = JointCalendar::new(members.clone(), rule);
            let fan_out = |date: Date| match rule {
                JointCalendarRule::JoinHolidays => members.iter().all(|c| c.is_business_day(date)),
                JointCalendarRule::JoinBusinessDays => {
                    members.iter().any(|c| c.is_business_day(date))
                }
            };
            // Dense sweep over a few representative years plus the horizon edges.
            let mut spans = vec![
                (d(1999, 12, 1), d(2000, 2, 1)),
                (d(2026, 1, 1), d(2027, 1, 1)),
                (d(2063, 1, 1), d(2063, 7, 1)),
                (d(2198, 11, 1), d(2199, 2, 1)),
            ];
            for (from, to) in spans.drain(..) {
                let mut day = from;
                while day < to {
                    assert_eq!(joint.is_business_day(day), fan_out(day), "{rule:?} {day}");
                    day = day.tomorrow().unwrap();
                }
            }
            // Counting: prefix-sum result equals day-stepping over the members.
            let pairs = [
                (d(2026, 1, 1), d(2036, 1, 1)),
                (d(1999, 12, 15), d(2000, 1, 15)),
                (d(2198, 12, 1), d(2199, 1, 15)),
                (d(2030, 6, 5), d(2030, 6, 5)),
                (d(2036, 1, 1), d(2026, 1, 1)),
            ];
            for (a, b) in pairs {
                let mut expected = 0;
                if a < b {
                    let mut day = a;
                    while day < b {
                        expected += i64::from(fan_out(day));
                        day = day.tomorrow().unwrap();
                    }
                } else {
                    expected = 0;
                }
                assert_eq!(
                    joint.business_days_between(a, b),
                    expected,
                    "{rule:?} {a} {b}"
                );
            }
        }
    }

    #[test]
    fn advance_end_of_month_business_day_under_weekends() {
        // Under weekends-only, promoting into a month whose calendar end is a
        // weekend lands on the last business day. May 2026 ends Sun 31 → Fri 29.
        let cal = WeekendsOnly;
        let bdc = BusinessDayConvention::Unadjusted;
        let m = |n| Period::new(n, PeriodUnit::Month);
        // 30-Apr-2026 (Thu, month-end) +1M → business end of May = Fri 29.
        assert_eq!(cal.advance(d(2026, 4, 30), m(1), bdc, true), d(2026, 5, 29));
    }

    /// The default day-by-day count every O(1) override must reproduce, spelled
    /// out here so the oracle stays the walking implementation even if the
    /// trait default later changes.
    fn walked_count(
        cal: &dyn Calendar,
        from: Date,
        to: Date,
        include_first: bool,
        include_last: bool,
    ) -> i64 {
        use std::cmp::Ordering;
        match from.cmp(&to) {
            Ordering::Less => days_between_impl(cal, from, to, include_first, include_last),
            Ordering::Greater => -days_between_impl(cal, to, from, include_last, include_first),
            Ordering::Equal => {
                i64::from(include_first && include_last && cal.is_business_day(from))
            }
        }
    }

    #[test]
    fn closed_form_counts_match_the_walk() {
        // Null and WeekendsOnly count in O(1); each must equal the
        // day-by-day walk for every span shape, direction, weekday phase, and
        // endpoint-inclusion combination (Bus/252 relies on the half-open case).
        let cals: [&dyn Calendar; 2] = [&NullCalendar, &WeekendsOnly];
        let anchors = [
            d(2026, 1, 5),  // Mon
            d(2026, 1, 9),  // Fri
            d(2026, 1, 10), // Sat
            d(2026, 1, 11), // Sun
        ];
        let offsets = [0i64, 1, 2, 6, 7, 13, 365, 3652];
        for cal in cals {
            for &a in &anchors {
                for &off in &offsets {
                    let b = a + jiff::Span::new().days(off);
                    for (inc_f, inc_l) in
                        [(true, false), (true, true), (false, false), (false, true)]
                    {
                        for (from, to) in [(a, b), (b, a)] {
                            assert_eq!(
                                cal.business_days_between_inc(from, to, inc_f, inc_l),
                                walked_count(cal, from, to, inc_f, inc_l),
                                "{} {from}..{to} if={inc_f} il={inc_l}",
                                cal.name()
                            );
                        }
                    }
                    assert_eq!(
                        cal.business_days_between(a, b),
                        walked_count(cal, a, b, true, false).max(0),
                        "{} half-open {a}..{b}",
                        cal.name()
                    );
                }
            }
        }
    }
}
