//! The date substrate a Python caller names directly: calendars, schedules,
//! day counts, tenors and the roll families.
//!
//! Every other module here marshals a *market* concept — a curve, a trade, a
//! measure. This one marshals the layer beneath them, the one a caller reaches
//! for without reaching for a market at all: which days a centre is open, what
//! `T+2` lands on, where a schedule's boundaries fall.
//!
//! Two rules shape it. Nothing here computes: every date returned is a date the
//! core produced, so a schedule built here is the schedule an instrument would
//! have accrued on. And nothing here restates a vocabulary: every string
//! argument is parsed by the core's own `FromStr`, and the rejection a caller
//! reads is the core's own message naming the core's own accepted set. A list
//! typed out on this side could disagree with the parser, and eventually would.

use std::sync::Arc;

use jiff::civil::Date;
use pyo3::prelude::*;

use helixrs::cashflows::adjustments::LagAdjustment;
use helixrs::statics::calendars::{amended as core_amended, checked_add_period, lookup};
use helixrs::statics::conventions::{
    BusinessDayConvention, DateGenerationRule, Frequency, RollConvention, StubPeriodType,
};
use helixrs::statics::daycounts::{DayCountFraction, PeriodContext};
use helixrs::statics::imm::checked_cds_standard_maturity_months;
use helixrs::statics::schedules::Schedule;
use helixrs::statics::time::day_of_week::{
    DayOfWeek, checked_next_weekday, nth_weekday as core_nth_weekday,
};
use helixrs::statics::time::period::Period;

use crate::vocab::{Crossing, Named, simple_vocabulary};
// The wrappers below carry the core's own spellings, so each crossing is
// `unchanged` rather than a rename nobody can derive. The core names are
// aliased here to leave those spellings free.
use helixrs::{
    Calendar, DataCalendar, ImmCycle, imm_code_of as core_imm_code_of,
    imm_code_to_dates as core_imm_code_to_dates, imm_date as core_imm_date,
    is_imm_date as core_is_imm_date, last_day_of_month as core_last_day_of_month,
    next_cds_imm_date as core_next_cds_imm_date, next_imm_date as core_next_imm_date,
    prior_cds_imm_date as core_prior_cds_imm_date, prior_imm_date as core_prior_imm_date,
};

use crate::{parse_day_count, value_err};

/// Parses one word of a core vocabulary, forwarding the core's rejection.
///
/// The whole of the binding's convention handling. There is no accepted list on
/// this side because there is no parser on this side: the core's `FromStr`
/// decides, and its error already names what it would have taken.
pub(crate) fn word<T: std::str::FromStr>(spelling: &str) -> PyResult<T>
where
    T::Err: std::fmt::Display,
{
    spelling.parse::<T>().map_err(value_err)
}

/// The weekend mask `weekend` names — days parsed by the core's own
/// day-of-week vocabulary — Saturday and Sunday where it names none.
pub(crate) fn weekmask_of(weekend: Option<Vec<Named<DayOfWeek>>>) -> PyResult<[bool; 7]> {
    let mut weekmask = [false; 7];
    match weekend {
        None => {
            weekmask[usize::from(
                DayOfWeek::Saturday
                    .weekday()
                    .to_monday_zero_offset()
                    .unsigned_abs(),
            )] = true;
            weekmask[usize::from(
                DayOfWeek::Sunday
                    .weekday()
                    .to_monday_zero_offset()
                    .unsigned_abs(),
            )] = true;
        }
        Some(days) => {
            for day in days {
                let day = day.value();
                weekmask[usize::from(day.weekday().to_monday_zero_offset().unsigned_abs())] = true;
            }
        }
    }
    if weekmask.iter().all(|weekend| *weekend) {
        return Err(pyo3::exceptions::PyValueError::new_err(
            "a weekend of every day leaves no business day",
        ));
    }
    Ok(weekmask)
}

/// A business-day calendar, resolved from a lookup expression.
///
/// The expression is a business-centre code (`"GBLO"`) or a comma-separated
/// list joined into the union of its members' holidays (`"GBLO,EUTA"`).
/// `"EVERYDAY"` names the calendar on which every day is a business day and
/// `"WEEKDAYS"` the one on which only weekends are not. A value date that must
/// also be good on a second calendar is stated with `Calendar.settle`'s
/// `settlement`.
///
/// Calendars are immutable. No operation amends the calendar in hand: there is
/// no `add_holiday`, no `remove_holiday`, and nothing a caller does here changes
/// what any other holder resolves for a centre. The one operation that rebinds
/// a code is `dates.ingest_calendars`, which never alters a calendar anyone
/// holds. Two calendars claiming one centre and disagreeing about its holidays
/// would make two prices differ for a reason no ledger records, and that is what
/// the registry exists to prevent.
///
/// **Construction is a different thing from amendment, and is permitted.**
/// `Calendar.from_holidays` builds a calendar from an explicit holiday set,
/// and `Calendar.amended` derives one from a calendar in hand by closing and
/// opening dates. Both return a *new* value the caller passes explicitly, both
/// register nothing, and both leave every other holder's resolution exactly as
/// it was. What keeps the guarantee is the narrower rule that a built or derived
/// calendar never takes a registered centre's name: `from_holidays` refuses one,
/// and a derived calendar's name is one the lookup does not resolve.
#[pyclass(name = "Calendar", frozen, module = "helixio")]
pub(crate) struct PyCalendar {
    inner: Arc<dyn Calendar>,
    expression: String,
}

impl PyCalendar {
    pub(crate) fn handle(&self) -> &Arc<dyn Calendar> {
        &self.inner
    }

    /// Wraps a calendar the core already resolved.
    ///
    /// The handle is shared, not rebuilt: a caller who takes a calendar off a
    /// template holds the same object the template's own schedules are built
    /// on. Its expression is its name wherever the parser resolves that
    /// name — a centre, or a holiday join spelled `A,B` — so `Calendar(...)`
    /// rebuilds it; `label` describes where it came from otherwise, for a
    /// calendar no expression spells (a business-day join, an amended one).
    pub(crate) fn of(inner: Arc<dyn Calendar>, label: &str) -> Self {
        let expression = if lookup(inner.name()).is_ok() {
            inner.name().to_owned()
        } else {
            format!("<{label} template calendar>")
        };
        PyCalendar { inner, expression }
    }
}

#[pymethods]
impl PyCalendar {
    #[new]
    fn new(expression: &str) -> PyResult<Self> {
        Ok(PyCalendar {
            inner: lookup(expression).map_err(value_err)?,
            expression: expression.to_string(),
        })
    }

    /// Builds a calendar from an explicit holiday set, for a market the shipped
    /// registry does not carry.
    ///
    /// **Registers nothing and mutates nothing.** The result is a value the
    /// caller passes explicitly; every registry calendar resolves afterwards to
    /// exactly what it resolved to before, and no other holder can observe that
    /// this was built. That is the distinction the calendar layer actually
    /// draws: shared mutable state is refused, construction is not.
    ///
    /// `weekend` names the days that are not business days, parsed by the core's
    /// own day-of-week vocabulary; it defaults to Saturday and Sunday.
    ///
    /// A registered business centre's name is **refused**. Two calendars
    /// claiming the same centre and disagreeing about its holidays is the
    /// failure the registry exists to prevent, and building one under a name the
    /// lookup already answers would reintroduce it.
    #[staticmethod]
    #[pyo3(signature = (name, holidays, weekend=None))]
    fn from_holidays(
        name: &str,
        #[pyo3(from_py_with = crate::dates_arg::dates)] holidays: Vec<Date>,
        weekend: Option<Vec<Named<DayOfWeek>>>,
    ) -> PyResult<Self> {
        if lookup(name).is_ok() {
            return Err(value_err(format!(
                "{name:?} already names a business centre the registry resolves; \
                 a constructed calendar must take a name of its own so the two \
                 cannot disagree about the same centre. To replace that centre's \
                 holidays for every later lookup, ingest a CalendarSpec under the \
                 code with ingest_calendars"
            )));
        }
        let weekmask = weekmask_of(weekend)?;
        let set: std::collections::HashSet<Date> = holidays.into_iter().collect();
        Ok(PyCalendar {
            inner: Arc::new(DataCalendar::new(name.to_owned(), set, weekmask)),
            expression: format!("<built {name}>"),
        })
    }

    /// Derives a **new** calendar from this one, closing `closing` and opening
    /// `opening`.
    ///
    /// This is how a caller says "GBLO, plus the closure announced after the
    /// shipped table was generated" without enumerating a century of UK bank
    /// holidays. `from_holidays` takes a whole holiday set; this takes a
    /// difference from a calendar already in hand.
    ///
    /// **The receiver is unchanged.** Nothing is registered, nothing is
    /// amended in place, and every other holder — including a later
    /// `Calendar("GBLO")` — resolves exactly what it resolved before. The
    /// result is a value you pass explicitly.
    ///
    /// The derived calendar takes a name of its own that `Calendar(...)` does
    /// not resolve, so it can never be a second calendar claiming a registered
    /// centre.
    ///
    /// Both sets are taken in **one call**. Each derivation rebuilds the
    /// calendar's grid, so deriving three times to close three dates pays that
    /// cost three times; and taking both together makes the result independent
    /// of the order they are supplied in. A date named in both is refused.
    ///
    /// This rebuilds the calendar — it belongs in setup, not on a pricing path.
    #[pyo3(signature = (closing=None, opening=None))]
    fn amended(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] closing: Option<Vec<Date>>,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] opening: Option<Vec<Date>>,
    ) -> PyResult<Self> {
        let closing = closing.unwrap_or_default();
        let opening = opening.unwrap_or_default();
        let derived = core_amended(self.inner.as_ref(), &closing, &opening).map_err(value_err)?;
        Ok(PyCalendar {
            expression: derived.name().to_string(),
            inner: derived,
        })
    }

    fn __repr__(&self) -> String {
        format!("Calendar({:?})", self.expression)
    }

    /// `calendars` combined under `rule`: `JoinHolidays` (a holiday in any
    /// member is a holiday — what a comma in an expression means) or
    /// `JoinBusinessDays` (a business day in any member is a business day).
    #[staticmethod]
    #[pyo3(signature = (calendars, rule = Named::parsed("join_holidays")))]
    fn join(
        calendars: Vec<PyRef<'_, PyCalendar>>,
        rule: Named<helixrs::JointCalendarRule>,
    ) -> PyResult<Self> {
        if calendars.len() < 2 {
            return Err(value_err("a joint calendar needs at least two members"));
        }
        let rule = rule.value();
        let members: Vec<Arc<dyn Calendar>> =
            calendars.iter().map(|c| Arc::clone(&c.inner)).collect();
        let names: Vec<&str> = calendars.iter().map(|c| c.expression.as_str()).collect();
        Ok(PyCalendar {
            expression: format!("{}({})", rule.code(), names.join(", ")),
            inner: Arc::new(helixrs::JointCalendar::new(members, rule)),
        })
    }

    /// The expression this calendar was resolved from.
    pub(crate) fn expression(&self) -> &str {
        &self.expression
    }

    /// The resolved calendar's own name (diagnostic).
    fn name(&self) -> &str {
        self.inner.name()
    }

    /// Whether `date` falls on the weekend of this calendar's week.
    fn is_weekend(&self, #[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> bool {
        self.inner.is_weekend(date)
    }

    /// Whether `date` is closed for a reason **beyond the weekend** — a listed
    /// closure, not a Saturday.
    ///
    /// A weekend day carrying no listed closure is not a holiday, so
    /// `is_weekend` and `is_holiday` do not overlap and a caller can tell one
    /// from the other. The answer does not depend on the expression the
    /// calendar was resolved from, and it selects exactly the dates
    /// `holidays` returns when weekends are excluded.
    fn is_holiday(&self, #[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> bool {
        self.inner.is_holiday(date)
    }

    /// Whether `date` is a good business day.
    fn is_business_day(&self, #[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> bool {
        self.inner.is_business_day(date)
    }

    /// Rolls `date` to a business day under `business_day_convention`.
    fn adjust(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
        business_day_convention: Named<BusinessDayConvention>,
    ) -> Date {
        self.inner.adjust(date, business_day_convention.value())
    }

    /// Advances `date` by a settlement lag of `n` units and settles the
    /// result — the one primitive behind every value date: `T+2` spot, a
    /// lagged payment, an FX delivery.
    ///
    /// `day_type` counts `business` days on this calendar or `calendar` days
    /// settled afterwards. `business_day_convention` rolls the result onto a
    /// business day of this calendar, or, when `settlement` is given, onto a
    /// day that is a business day of both — the way a value date is stated
    /// over two calendars. The count itself follows this calendar alone.
    #[pyo3(signature = (date, n, day_type = Named::parsed("business"), settlement = None, business_day_convention = Named::parsed("Following")))]
    fn settle(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
        n: i32,
        day_type: Named<helixrs::DayType>,
        settlement: Option<&PyCalendar>,
        business_day_convention: Named<BusinessDayConvention>,
    ) -> PyResult<Date> {
        let lag = helixrs::SettlementLag {
            n,
            unit: day_type.value(),
            business: self.inner.clone(),
            settlement: settlement.map(|s| s.inner.clone()),
            convention: business_day_convention.value(),
        };
        if n.unsigned_abs() > 2_600_000 {
            return Err(value_err(format!(
                "a lag of {n} steps past the years datetime.date holds"
            )));
        }
        representable(lag.apply(date))
    }

    /// Advances `date` by `tenor` (`"3M"`, `"-1Y"`, `"2W"`, `"7D"`), then
    /// adjusts the result under `business_day_convention`. `"4B"` is four good
    /// business days — `add_business_days`, so nothing is left to adjust.
    ///
    /// `end_of_month` is the end-of-month roll rule: when the seed is a
    /// business month-end anchor and the tenor is in months or years, the
    /// result lands on the business month end of the target month rather than
    /// on the clamped day (28 Feb + 6M reaches 31 Aug, not 28 Aug).
    ///
    /// `roll_convention` snaps the advanced date before it is adjusted: a day of the
    /// month from 1 to 30 (`"15"`), `"EOM"` for the month end, or one of the
    /// named conventions.
    /// `end_of_month` supersedes it, as it does in a schedule.
    #[pyo3(signature = (date, tenor, business_day_convention = Named::parsed("ModFollowing"), end_of_month = false, *, roll_convention = None))]
    fn advance(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
        tenor: CalendarTenor,
        business_day_convention: Named<BusinessDayConvention>,
        end_of_month: bool,
        roll_convention: Option<Named<RollConvention>>,
    ) -> PyResult<Date> {
        match (tenor, roll_convention) {
            (CalendarTenor::Business(n), _) => self.add_business_days(date, n),
            (CalendarTenor::Period(period), None) => {
                Ok(self
                    .inner
                    .advance(date, period, business_day_convention.value(), end_of_month))
            }
            (CalendarTenor::Period(period), Some(roll)) => Ok(self.inner.advance_with_roll(
                date,
                period,
                roll.value(),
                business_day_convention.value(),
                end_of_month,
            )),
        }
    }

    /// The last **business** day of `date`'s month. The calendar month end is
    /// the free function `last_day_of_month`, which is blind to holidays.
    fn last_business_day_of_month(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> Date {
        self.inner.last_business_day_of_month(date)
    }

    /// Whether `date` is its month's last business day. Strict: a trailing
    /// weekend day is not, though it does anchor the end-of-month roll.
    fn is_end_of_month(&self, #[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> bool {
        self.inner.is_end_of_month(date)
    }

    /// Whether `date` anchors the end-of-month roll — on or after its month's
    /// last business day, so a month-end falling on a Saturday still fires.
    fn is_month_end_anchor(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> bool {
        self.inner.is_month_end_anchor(date)
    }

    /// The first business day on or after `date`.
    fn next_business_day(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> PyResult<Date> {
        representable(self.inner.next_business_day(date))
    }

    /// The first business day on or before `date`.
    fn previous_business_day(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> PyResult<Date> {
        representable(self.inner.previous_business_day(date))
    }

    /// Steps `date` by `n` good business days. Negative looks backward; zero
    /// returns `date` unchanged even where it is itself a holiday. This is the
    /// primitive a settlement or fixing lag is built on.
    fn add_business_days(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
        n: i64,
    ) -> PyResult<Date> {
        // A step past what `datetime.date` holds is refused before it is
        // walked: about 260 business days a year, so 9999 years bounds it.
        if n.unsigned_abs() > 2_600_000 {
            return Err(value_err(format!(
                "{n} business days steps past the years datetime.date holds"
            )));
        }
        representable(self.inner.add_business_days(date, n))
    }

    /// The number of business days in the half-open interval `[start, end)`,
    /// zero when `start` is not before `end`: what `BUS/252` divides. With
    /// `include_first` or `include_last` stated, each endpoint's inclusion is
    /// as stated (the other taking its half-open default), and reversing the
    /// dates negates the count with the flags swapped.
    #[pyo3(signature = (start, end, *, include_first = None, include_last = None))]
    fn business_days_between(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        include_first: Option<bool>,
        include_last: Option<bool>,
    ) -> i64 {
        if include_first.is_none() && include_last.is_none() {
            return self.inner.business_days_between(start, end);
        }
        self.inner.business_days_between_inc(
            start,
            end,
            include_first.unwrap_or(true),
            include_last.unwrap_or(false),
        )
    }

    /// The non-business days in the inclusive range, ascending. Weekends are
    /// included only when asked for. Both endpoints are required: a calendar
    /// spans a century and an unbounded listing is not a useful answer.
    #[pyo3(signature = (start, end, include_weekends = false))]
    fn holidays(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        include_weekends: bool,
    ) -> Vec<Date> {
        self.inner.holidays(start, end, include_weekends)
    }

    /// The business days in the inclusive range, ascending.
    fn business_days(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    ) -> Vec<Date> {
        self.inner.business_days(start, end)
    }
}

/// A generated set of calculation-period boundary dates.
#[pyclass(name = "Schedule", frozen, module = "helixio.dates")]
pub(crate) struct PySchedule {
    inner: Schedule,
}

impl PySchedule {
    /// This schedule's calculation periods, for a sibling module compiling a
    /// coupon strip from them.
    pub(crate) fn calculation_periods(&self) -> Vec<(Date, Date)> {
        self.inner.periods()
    }

    /// The core schedule, for a sibling module building a leg on it.
    pub(crate) fn core(&self) -> &Schedule {
        &self.inner
    }
}

#[pymethods]
impl PySchedule {
    fn __repr__(&self) -> String {
        format!("Schedule({} boundaries)", self.inner.dates.len())
    }

    fn __len__(&self) -> usize {
        self.inner.dates.len()
    }

    /// The boundary dates, ascending. `n` boundaries delimit `n - 1` periods.
    fn dates(&self) -> Vec<Date> {
        self.inner.dates.clone()
    }

    /// The periods as `(start, end)` pairs.
    fn periods(&self) -> Vec<(Date, Date)> {
        self.inner.periods()
    }

    /// A schedule from boundary dates **stated verbatim** — no calendar, no
    /// roll, no business-day adjustment.
    ///
    /// A stated boundary has already had all three applied by whoever stated
    /// it, so this is the entry point for a schedule read off a confirm or
    /// another system's output, where `schedule()` is the one for a schedule
    /// generated from conventions.
    ///
    /// Unconventional dates are not refused — a boundary on a weekend, or
    /// periods of unequal length, are what stating dates is for. Raises
    /// `ValueError` only where the list is ill-formed: fewer than two dates, a
    /// descending pair, or a repeated date.
    #[staticmethod]
    fn from_dates(
        #[pyo3(from_py_with = crate::dates_arg::dates)] dates: Vec<Date>,
    ) -> PyResult<Self> {
        Ok(PySchedule {
            inner: Schedule::from_dates(dates).map_err(value_err)?,
        })
    }

    /// The payment date of every period under a `lag_days` business-day lag on
    /// `calendar` — one date per period, so one fewer than `dates()`.
    ///
    /// The schedule carries no lag of its own. When a period pays belongs to
    /// the coupon: two legs sharing one schedule may pay under different lags
    /// against different calendars, so the lag is given here rather than
    /// stored. A lag of 0 returns each period's accrual end.
    ///
    /// This is the same operation a leg computes its payment dates by, so these
    /// are the dates an instrument on this schedule and this lag reports in its
    /// cashflow records.
    #[pyo3(signature = (lag_days, calendar, business_day_convention = Named::parsed("Following")))]
    fn payment_dates(
        &self,
        lag_days: i32,
        calendar: &PyCalendar,
        business_day_convention: Named<BusinessDayConvention>,
    ) -> Vec<Date> {
        let lag = LagAdjustment::business_days(
            lag_days,
            business_day_convention.value(),
            Arc::clone(calendar.handle()),
        );
        self.inner.payment_dates(&lag)
    }
}

/// Generates a calculation-period schedule.
///
/// The same generator every instrument's accrual schedule is built by, so the
/// boundaries this returns are the boundaries a trade on these terms accrues on.
///
/// `effective` and `termination` are **unadjusted** anchors, not the adjusted
/// boundaries this returns. One of the two is the seed regular boundaries are
/// measured from and the other is only a boundary, and which is which follows
/// `stub`:
///
/// | stub | seed | boundary only |
/// |---|---|---|
/// | `"ShortFinal"` / `"LongFinal"` | `effective` | `termination` |
/// | `"ShortInitial"` / `"LongInitial"` | `termination` | `effective` |
///
/// Passing an already-adjusted date in place of the seed moves every interior
/// boundary and raises nothing; in place of the other date it is harmless. Note
/// that `Calendar.advance` **adjusts**, so resolving a tenor with it produces an
/// adjusted termination — use the free `add_period` for an unadjusted one.
///
/// Holding only adjusted dates, pass the `roll` that generated them: `roll`
/// snaps interior boundaries after generation and so supersedes the seed's day
/// of month. An adjusted effective of 2000-01-03 under `roll="1"` gives the same
/// dates as the unadjusted 2000-01-01 under `roll="None"`.
///
/// `first_regular_start` and `last_regular_end` state the stub dates (FpML's
/// `firstRegularPeriodStartDate` / `lastRegularPeriodEndDate`): the regular
/// periods run between them, a front stub from `effective` and a back stub to
/// `termination`; state both
/// for a double stub. Either raises `ValueError` outside the term or out of
/// order, and does not combine with `date_generation="Cds"`.
///
/// To state boundary dates outright instead of generating them, use
/// `Schedule.from_dates`, which applies no calendar, roll or adjustment at all.
#[pyfunction]
#[pyo3(signature = (
    effective,
    termination,
    frequency,
    calendar,
    business_day_convention = Named::parsed("ModFollowing"),
    roll_convention = Named::parsed("None"),
    stub = Named::parsed("ShortInitial"),
    end_of_month = false,
    terminal_business_day_convention = None,
    date_generation = None,
    *,
    first_regular_start = None,
    last_regular_end = None,
))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn schedule(
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
    frequency: Named<Period>,
    calendar: &PyCalendar,
    business_day_convention: Named<BusinessDayConvention>,
    roll_convention: Named<RollConvention>,
    stub: Named<StubPeriodType>,
    end_of_month: bool,
    terminal_business_day_convention: Option<Named<BusinessDayConvention>>,
    date_generation: Option<Named<DateGenerationRule>>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] first_regular_start: Option<Date>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] last_regular_end: Option<Date>,
) -> PyResult<PySchedule> {
    // One builder for every form: stated stub dates on a CDS schedule are
    // refused in the core, by the message a Python caller reads.
    Schedule::builder(
        effective,
        termination,
        frequency.value(),
        calendar.handle().as_ref(),
    )
    .with_business_day_convention(business_day_convention.value())
    .with_roll_convention(roll_convention.value())
    .with_stub(stub.value())
    .with_end_of_month(end_of_month)
    .with_terminal_convention(terminal_business_day_convention.map(Named::value))
    .with_date_generation(date_generation.map(Named::value))
    .with_first_regular_start(first_regular_start)
    .with_last_regular_end(last_regular_end)
    .build()
    .map(|inner| PySchedule { inner })
    .map_err(value_err)
}

// --- the tenor as a value ------------------------------------------------------

/// A tenor: a signed count of days, weeks, months or years, or the whole term.
///
/// `Period("3M")` or `Period(3, "M")`. Equality and hashing are by duration
/// (`Period("12M") == Period("1Y")`); ordering is by duration where it is
/// decidable and raises where it is not (`1M` against `30D`); `+` and `-`
/// combine tenors of one unit family (days and weeks, months and years).
#[pyclass(name = "Period", frozen, module = "helixio.dates", from_py_object)]
#[derive(Clone)]
pub struct PyPeriod {
    pub(crate) inner: Period,
}

#[pymethods]
impl PyPeriod {
    /// A tenor from its spelling (`"3M"`, `"-1Y"`, `"2W"`), or from a count
    /// and a unit code (`3, "M"`).
    #[new]
    #[pyo3(signature = (spelling_or_count, unit = None))]
    fn new(
        spelling_or_count: &Bound<'_, PyAny>,
        unit: Option<Named<helixrs::PeriodUnit>>,
    ) -> PyResult<Self> {
        let spelling = match unit {
            None => spelling_or_count.extract::<String>()?,
            Some(unit) => format!(
                "{}{}",
                spelling_or_count.extract::<i32>()?,
                unit.value().code()
            ),
        };
        Ok(Self {
            inner: word::<Period>(&spelling)?,
        })
    }

    /// A tenor from its spelling, in any case: `Period.parse("3m")` is
    /// `Period("3M")`. A spelling that is not one tenor is refused.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Ok(Self {
            inner: word::<Period>(spelling)?,
        })
    }

    /// The signed count.
    #[getter]
    fn multiplier(&self) -> i32 {
        self.inner.multiplier
    }

    /// The unit code: `"D"`, `"W"`, `"M"`, `"Y"` or `"T"`.
    #[getter]
    fn unit(&self) -> crate::products::PyPeriodUnit {
        self.inner.unit.into()
    }

    /// The length in whole months, or `None` for days, weeks or the term.
    fn in_months(&self) -> Option<i32> {
        self.inner.in_months()
    }

    /// The length in days, or `None` for months, years or the term — none of
    /// which is a fixed number of days.
    fn in_days(&self) -> Option<i32> {
        self.inner.in_days()
    }

    /// The same tenor in the largest unit that states it exactly (`12M` is
    /// `1Y`, `14D` is `2W`).
    fn normalize(&self) -> Self {
        Self {
            inner: self.inner.normalize(),
        }
    }

    fn __str__(&self) -> String {
        self.inner.to_string()
    }

    /// Formats as its spelling does, so an f-string can pad it.
    fn __format__(&self, py: Python<'_>, spec: &str) -> PyResult<String> {
        crate::vocab::format_spelling(py, &self.__str__(), spec)
    }

    fn __repr__(&self) -> String {
        format!("Period(\"{}\")", self.inner)
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.inner.hash(&mut h);
        h.finish()
    }

    fn __richcmp__(
        &self,
        other: &Bound<'_, PyAny>,
        op: pyo3::basic::CompareOp,
    ) -> PyResult<Py<PyAny>> {
        use pyo3::basic::CompareOp;
        let py = other.py();
        let Ok(other) = other.extract::<PyPeriod>() else {
            return Ok(py.NotImplemented());
        };
        let answer = match op {
            CompareOp::Eq => self.inner == other.inner,
            CompareOp::Ne => self.inner != other.inner,
            _ => {
                let order = self.inner.compare(other.inner).map_err(value_err)?;
                match op {
                    CompareOp::Lt => order.is_lt(),
                    CompareOp::Le => order.is_le(),
                    CompareOp::Gt => order.is_gt(),
                    _ => order.is_ge(),
                }
            }
        };
        crate::to_python(py, answer)
    }

    fn __add__(&self, other: PyPeriod) -> PyResult<Self> {
        Ok(Self {
            inner: (self.inner + other.inner).map_err(value_err)?,
        })
    }

    fn __sub__(&self, other: PyPeriod) -> PyResult<Self> {
        Ok(Self {
            inner: (self.inner - other.inner).map_err(value_err)?,
        })
    }
}

/// A calendar argument: a [`PyCalendar`] or its lookup expression
/// (`"USNY,GBLO"`). An unknown centre is refused naming it.
pub(crate) struct CalendarArg(pub(crate) Arc<dyn helixrs::Calendar>);

impl<'py> FromPyObject<'_, 'py> for CalendarArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(held) = ob.extract::<PyRef<'_, PyCalendar>>() {
            return Ok(Self(Arc::clone(held.handle())));
        }
        let Ok(expression) = ob.extract::<String>() else {
            return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                "a calendar is a Calendar or its expression such as \"USNY,GBLO\", not a {}",
                ob.get_type().name()?
            )));
        };
        helixrs::statics::calendars::lookup(&expression)
            .map(Self)
            .map_err(value_err)
    }
}

/// A tenor argument: a [`PyPeriod`] or its spelling.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tenor(pub(crate) Period);

#[cfg(test)]
impl Tenor {
    /// A tenor a Rust caller states by its spelling.
    ///
    /// # Panics
    /// If `spelling` is not a tenor: a caller in this crate writes it itself.
    pub(crate) fn parsed(spelling: &str) -> Self {
        match spelling.parse() {
            Ok(period) => Tenor(period),
            Err(e) => panic!("{spelling:?} is not a tenor: {e}"),
        }
    }
}

impl<'py> FromPyObject<'_, 'py> for Tenor {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(period) = ob.extract::<PyPeriod>() {
            return Ok(Tenor(period.inner));
        }
        if let Ok(spelling) = ob.extract::<String>() {
            return word::<Period>(&spelling).map(Tenor);
        }
        Err(pyo3::exceptions::PyTypeError::new_err(format!(
            "a tenor is a Period or its spelling, such as \"3M\"; got {}",
            ob.get_type().name()?
        )))
    }
}

/// A tenor a calendar can step: a [`Period`], or `"<n>B"` business days — the
/// unit only a calendar resolves, so it is not a `Period`.
pub(crate) enum CalendarTenor {
    Business(i64),
    Period(Period),
}

impl<'py> FromPyObject<'_, 'py> for CalendarTenor {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(spelling) = ob.extract::<String>() {
            let trimmed = spelling.trim();
            if let Some(count) = trimmed.strip_suffix(['B', 'b']) {
                // not-a-core-error: what is discarded is std's `ParseIntError`
                // on the count; no helixrs message exists to forward.
                return count.parse().map(CalendarTenor::Business).map_err(|_| {
                    value_err(format!(
                        "{spelling:?} is not a business-day tenor such as \"4B\""
                    ))
                });
            }
        }
        Tenor::extract(ob).map(|tenor| CalendarTenor::Period(tenor.0))
    }
}

// --- knot dates ------------------------------------------------------------------

/// A central bank's schedule: its published decision days, with the date each
/// decision takes effect derived by the bank's rule — the Fed the next business
/// day, the ECB the following Wednesday, the Bank of England the decision day.
/// Pinned on a market with `MarketContext.with_meetings`, so a policy window
/// opened on an effective date carries its decision's name; `seeded(bank)` is
/// the embedded 2026 schedule the market uses where none is pinned.
#[pyclass(
    name = "MeetingSchedule",
    frozen,
    module = "helixio.dates",
    from_py_object
)]
#[derive(Clone)]
pub struct PyMeetingSchedule {
    pub(crate) inner: helixrs::MeetingSchedule,
}

#[pymethods]
impl PyMeetingSchedule {
    #[new]
    fn new(
        bank: Named<helixrs::CentralBank>,
        #[pyo3(from_py_with = crate::dates_arg::dates)] decisions: Vec<Date>,
    ) -> Self {
        Self {
            inner: helixrs::MeetingSchedule::new(bank.value(), &decisions),
        }
    }

    /// The embedded schedule of `bank` (`CentralBank.Fed`, `.Ecb`, `.Boe` or
    /// their codes); any other bank raises `ValueError` naming the seeded
    /// ones.
    #[staticmethod]
    fn seeded(bank: Named<helixrs::CentralBank>) -> PyResult<Self> {
        helixrs::MeetingSchedule::seeded_or_refused(bank.value())
            .map(|inner| Self { inner })
            .map_err(value_err)
    }

    /// The deciding bank.
    fn bank(&self) -> PyCentralBank {
        PyCentralBank {
            inner: self.inner.bank().clone(),
        }
    }

    /// The decision days, ascending.
    fn decisions(&self) -> Vec<Date> {
        self.inner.decisions().to_vec()
    }

    /// The date each decision takes effect, ascending.
    fn effective_dates(&self) -> Vec<Date> {
        self.inner.effective_dates().to_vec()
    }

    fn __eq__(&self, other: &Self) -> bool {
        self.inner == other.inner
    }

    fn __repr__(&self) -> String {
        format!(
            "MeetingSchedule({:?}, {} decisions)",
            self.inner.bank().code(),
            self.inner.decisions().len()
        )
    }
}

/// A central bank whose policy decisions date a step curve's meeting knots:
/// `CentralBank.Fed`, `CentralBank.Ecb`, `CentralBank.Boe`, or any other bank
/// by its code, `CentralBank("BOJ")`. The three named banks carry a seeded
/// schedule.
///
/// Written by hand rather than generated, because the set is open: a bank
/// beyond the three is spelled.
#[pyclass(name = "CentralBank", frozen, module = "helixio.dates", from_py_object)]
#[derive(Clone)]
pub struct PyCentralBank {
    pub(crate) inner: helixrs::CentralBank,
}

#[pymethods]
impl PyCentralBank {
    /// The bank a code names: `FED`, `ECB` or `BOE` in any case, and any
    /// other code as that bank.
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        spelling
            .parse()
            .map(|inner| Self { inner })
            .map_err(value_err)
    }

    /// The bank a spelling names; `ValueError` for an empty one.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::new(spelling)
    }

    /// The named banks, each with a seeded schedule.
    #[staticmethod]
    fn members() -> Vec<Self> {
        helixrs::CentralBank::members()
            .iter()
            .cloned()
            .map(|inner| Self { inner })
            .collect()
    }

    #[classattr]
    #[pyo3(name = "Fed")]
    fn fed() -> Self {
        Self {
            inner: helixrs::CentralBank::Fed,
        }
    }

    #[classattr]
    #[pyo3(name = "Ecb")]
    fn ecb() -> Self {
        Self {
            inner: helixrs::CentralBank::Ecb,
        }
    }

    #[classattr]
    #[pyo3(name = "Boe")]
    fn boe() -> Self {
        Self {
            inner: helixrs::CentralBank::Boe,
        }
    }

    /// The bank's code: `FED`, `ECB`, `BOE`, or the code it was spelled by.
    fn code(&self) -> String {
        self.inner.code().to_owned()
    }

    fn __str__(&self) -> String {
        self.inner.code().to_owned()
    }

    fn __repr__(&self) -> String {
        match &self.inner {
            helixrs::CentralBank::Fed => "CentralBank.Fed".to_owned(),
            helixrs::CentralBank::Ecb => "CentralBank.Ecb".to_owned(),
            helixrs::CentralBank::Boe => "CentralBank.Boe".to_owned(),
            other => format!("CentralBank({:?})", other.code()),
        }
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .extract::<PyCentralBank>()
            .is_ok_and(|o| o.inner == self.inner)
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.inner.hash(&mut hasher);
        hasher.finish()
    }
}

impl Crossing for helixrs::CentralBank {
    type Py = PyCentralBank;
    const LABEL: &'static str = "a central bank";
    const CLASS: &'static str = "CentralBank";
    fn from_class(value: PyCentralBank) -> PyResult<Self> {
        Ok(value.inner)
    }
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        spelling.parse().map_err(value_err)
    }
}

/// The dates `bank`'s policy decisions take effect between `start` and `end`
/// inclusive — the dates a step curve's meeting knots land on — from the seeded
/// schedule (`"FED"`, `"ECB"`, `"BOE"`). A `schedule` states its own bank, so
/// it is given with `None` for `bank`; both together are refused.
#[pyfunction]
#[pyo3(signature = (bank, start, end, *, schedule = None))]
pub(crate) fn meeting_dates(
    bank: Option<Named<helixrs::CentralBank>>,
    #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    schedule: Option<PyRef<'_, PyMeetingSchedule>>,
) -> PyResult<Vec<Date>> {
    let schedule = match (bank.map(Named::value), schedule) {
        (Some(bank), None) => {
            helixrs::MeetingSchedule::seeded_or_refused(bank).map_err(value_err)?
        }
        (None, Some(schedule)) => schedule.inner.clone(),
        (Some(bank), Some(schedule)) => {
            return Err(value_err(format!(
                "meeting_dates takes a bank or a schedule, not both: the schedule states its \
                 bank, {}; pass None for the bank beside it, not {:?}",
                schedule.inner.bank().code(),
                bank.code()
            )));
        }
        (None, None) => {
            return Err(value_err(
                "meeting_dates needs a bank (\"FED\", \"ECB\", \"BOE\") or a schedule",
            ));
        }
    };
    Ok(schedule
        .between(start, end)
        .into_iter()
        .map(|k| k.date)
        .collect())
}

/// The turn-of-period dates after `start` and up to `end`: every 31 December
/// for `"YearEnd"`, every quarter end for `"QuarterEnd"` — the dates a step
/// curve's turn knots land on.
#[pyfunction]
pub(crate) fn turn_dates(
    period: Named<helixrs::TurnPeriod>,
    #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
) -> Vec<Date> {
    let period = period.value();
    helixrs::TurnSchedule::new(period, start, end)
        .knots()
        .iter()
        .map(|k| k.date)
        .collect()
}

// --- calendar-blind date arithmetic ------------------------------------------

/// Adds a tenor to a date by calendar arithmetic — no calendar, no adjustment.
/// Month and year steps clamp into short months (31 Jan + 1M = 28 Feb).
#[pyfunction]
pub(crate) fn add_period(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    tenor: Tenor,
) -> PyResult<Date> {
    checked_date(checked_add_period(date, tenor.0))
}

/// The last **calendar** day of `date`'s month, blind to weekends and holidays.
/// The business month end is `Calendar.last_business_day_of_month`.
#[pyfunction]
pub(crate) fn last_day_of_month(#[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> Date {
    core_last_day_of_month(date)
}

/// Snaps `date` to the day of the month a roll convention names, staying inside
/// `date`'s own month. A day-of-month roll clamps: 31 in February lands on the
/// 28th or 29th.
#[pyfunction]
pub(crate) fn roll(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    roll_convention: Named<RollConvention>,
) -> PyResult<Date> {
    representable(roll_convention.value().apply(date))
}

/// The `n`th `weekday` in a month, counting from one. `None` where the month
/// holds no such day — most months have four of each weekday and some five.
#[pyfunction]
pub(crate) fn nth_weekday(
    n: u32,
    weekday: Named<DayOfWeek>,
    year: i32,
    month: u32,
) -> Option<Date> {
    core_nth_weekday(n, weekday.value(), year, month)
}

/// The first `weekday` on or after `date`. Calendar-blind: may be a holiday.
#[pyfunction]
pub(crate) fn next_weekday(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    weekday: Named<DayOfWeek>,
) -> PyResult<Date> {
    checked_date(checked_next_weekday(date, weekday.value()))
}

// --- the IMM roll families ----------------------------------------------------

/// Whether `date` is an IBOR-IMM date — the third Wednesday of a cycle month.
/// The quarterly cycle admits only March, June, September and December.
#[pyfunction]
#[pyo3(signature = (date, cycle = Named::parsed("Quarterly")))]
pub(crate) fn is_imm_date(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    cycle: Named<ImmCycle>,
) -> bool {
    core_is_imm_date(date, cycle.value())
}

/// The next IBOR-IMM date strictly after `date`: an IMM date rolls to the
/// following one.
#[pyfunction]
#[pyo3(signature = (date, cycle = Named::parsed("Quarterly")))]
pub(crate) fn next_imm_date(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    cycle: Named<ImmCycle>,
) -> PyResult<Date> {
    if date.year() == Date::MAX.year() && date >= core_prior_imm_date(Date::MAX, cycle.value()) {
        return Err(value_err("next IMM date is outside the calendar"));
    }
    representable(core_next_imm_date(date, cycle.value()))
}

/// The IBOR-IMM date of `month` in `year`, the third Wednesday. A month
/// outside `cycle` raises `ValueError`.
#[pyfunction]
#[pyo3(signature = (year, month, cycle = Named::parsed("Quarterly")))]
pub(crate) fn imm_date(year: i32, month: u32, cycle: Named<ImmCycle>) -> PyResult<Date> {
    core_imm_date(year, month, cycle.value()).ok_or_else(|| {
        crate::value_err(format!(
            "month {month} of {year} carries no IMM date on the {} cycle",
            cycle.value().code()
        ))
    })
}

/// The prior IBOR-IMM date strictly before `date`: an IMM date rolls to the
/// preceding one.
#[pyfunction]
#[pyo3(signature = (date, cycle = Named::parsed("Quarterly")))]
pub(crate) fn prior_imm_date(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    cycle: Named<ImmCycle>,
) -> PyResult<Date> {
    representable(core_prior_imm_date(date, cycle.value()))
}

/// The IMM code naming `date` (`"JUN27"`), or `None` where `date` is not a
/// third Wednesday or its year is outside the 2000–2099 window a two-digit
/// code can spell.
#[pyfunction]
pub(crate) fn imm_code_of(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> Option<String> {
    core_imm_code_of(date)
}

/// The unadjusted `(start, end)` reference period an IMM code names — the
/// inverse of `imm_code_of`, which renders the `end`.
///
/// `end` is the third Wednesday of the code's own month; `start` is the third
/// Wednesday of the previous IMM in `cycle`. Raises `ValueError` naming the
/// code where it is not `MMM` + `YY`, its year falls outside 2000–2099, or the
/// quarterly cycle is asked for a month it does not admit.
#[pyfunction]
#[pyo3(signature = (code, cycle = Named::parsed("Quarterly")))]
pub(crate) fn imm_code_to_dates(code: &str, cycle: Named<ImmCycle>) -> PyResult<(Date, Date)> {
    core_imm_code_to_dates(code, cycle.value()).map_err(value_err)
}

/// The next CDS-IMM date strictly after `date` — the 20th of the next March,
/// June, September or December; a CDS-IMM date rolls to the following one. A
/// calendar date, never adjusted.
#[pyfunction]
pub(crate) fn next_cds_imm_date(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<Date> {
    if date.year() == Date::MAX.year() && date >= core_prior_cds_imm_date(Date::MAX) {
        return Err(value_err("next CDS date is outside the calendar"));
    }
    representable(core_next_cds_imm_date(date))
}

/// The prior CDS-IMM date strictly before `date`: a CDS-IMM date rolls to the
/// preceding one.
#[pyfunction]
pub(crate) fn prior_cds_imm_date(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<Date> {
    representable(core_prior_cds_imm_date(date))
}

/// The CDS2015 standard maturity of a CDS of `tenor` traded on `trade_date`.
/// `tenor` is a `Period` or its spelling, a positive whole number of months
/// up to 200 years: `"5Y"`, or `"6M"` for a sub-annual point.
#[pyfunction]
pub(crate) fn cds_standard_maturity(
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    tenor: Tenor,
) -> PyResult<Date> {
    let months = tenor
        .0
        .in_months()
        .filter(|months| (1..=2400).contains(months))
        .ok_or_else(|| {
            value_err(format!(
                "a CDS tenor is a whole number of months from 1M to 200Y, not {}",
                tenor.0
            ))
        })?;
    checked_date(checked_cds_standard_maturity_months(
        trade_date,
        months.unsigned_abs(),
    ))
}

fn checked_date(date: Option<Date>) -> PyResult<Date> {
    representable(date.ok_or_else(|| value_err("date outside the calendar"))?)
}

/// `date`, or a `ValueError` where it falls outside the years 1 to 9999 that
/// `datetime.date` holds — returned as it is, the conversion would panic.
pub(crate) fn representable(date: Date) -> PyResult<Date> {
    if (1..=9999).contains(&date.year()) {
        Ok(date)
    } else {
        Err(value_err(format!(
            "{date} is outside the years datetime.date holds (1 to 9999)"
        )))
    }
}

// --- day counts and tenors ----------------------------------------------------

// --- the date vocabularies as values -----------------------------------------
//
// Each class is a *spelling* of a core value a caller could already write as a
// string, never a second vocabulary: a member's `code()` is the string the
// parser takes, and every parameter that names one of these accepts either
// form through `Named<T>`. What the class adds is what a string cannot carry:
// a name the editor completes and a type the checker reads.

simple_vocabulary! {
    /// How a joint calendar combines its members: `JoinHolidays` (a holiday in
    /// any member is a holiday) or `JoinBusinessDays` (a business day in any
    /// member is a business day).
    PyJointCalendarRule, helixrs::JointCalendarRule, "JointCalendarRule", "helixio.dates",
    "a joint calendar rule";
    JoinHolidays,
    JoinBusinessDays,
}

simple_vocabulary! {
    /// How a non-business date rolls to a business date.
    ///
    /// No adjustment is the member `Unadjusted`, as in the core; the strings
    /// `"None"` and `"NONE"` parse to it, and its `code()` is `"NONE"`.
    PyBusinessDayConvention, BusinessDayConvention, "BusinessDayConvention", "helixio.dates",
    "a business-day convention";
    Following,
    ModifiedFollowing,
    Preceding,
    ModifiedPreceding,
    Unadjusted,
    Nearest,
    HalfMonthModifiedFollowing,
}

simple_vocabulary! {
    /// The direction a schedule is generated in: `Backward` from the
    /// termination (any stub at the front), `Forward` from the effective date
    /// (the stub at the back), or `Cds` on the IMM roll dates.
    PyDateGenerationRule, DateGenerationRule, "DateGenerationRule", "helixio.dates",
    "a date generation rule";
    Backward,
    Forward,
    Cds,
}

simple_vocabulary! {
    /// A day of the week, as `nth_weekday` and `next_weekday` take it.
    PyDayOfWeek, DayOfWeek, "DayOfWeek", "helixio.dates", "a day of the week";
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

simple_vocabulary! {
    /// The IMM cycle a contract month belongs to: `Quarterly` (March, June,
    /// September, December) or `Monthly`.
    PyImmCycle, ImmCycle, "ImmCycle", "helixio.dates", "an IMM cycle";
    Quarterly => "Quarterly",
    Monthly => "Monthly",
}

/// A coupon frequency: one of the named members, or a period a caller spells
/// (`Frequency("28D")` for the 28-day markets).
///
/// `Frequency("6M")` is `Frequency.SemiAnnual`; the two are one value. `Once`
/// is a single payment at maturity and has no recurring period, so where a
/// schedule is generated it is refused rather than stepped by.
#[pyclass(
    name = "Frequency",
    frozen,
    eq,
    hash,
    module = "helixio.dates",
    from_py_object
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PyFrequency {
    inner: Frequency,
}

impl PyFrequency {
    /// The member's Python spelling, where the value is a named one.
    fn member(self) -> Option<&'static str> {
        Some(match self.inner {
            Frequency::Annual => "Annual",
            Frequency::SemiAnnual => "SemiAnnual",
            Frequency::Quarterly => "Quarterly",
            Frequency::BiMonthly => "BiMonthly",
            Frequency::Monthly => "Monthly",
            Frequency::Weekly => "Weekly",
            Frequency::Daily => "Daily",
            Frequency::Once => "Once",
            Frequency::Weeks(_) | Frequency::Days(_) => return None,
        })
    }
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "pyo3 receives a method's `self` by reference; the type is Copy for the caller's sake, not for this one"
)]
#[pymethods]
impl PyFrequency {
    /// A frequency from its spelling: a member's name (`"SemiAnnual"`) or a
    /// period code (`"6M"`, `"28D"`).
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        Ok(Self {
            inner: word::<Frequency>(spelling)?,
        })
    }

    fn __repr__(&self) -> String {
        match self.member() {
            Some(name) => format!("Frequency.{name}"),
            None => format!("Frequency({:?})", self.inner.code()),
        }
    }

    fn __str__(&self) -> String {
        self.inner.code()
    }

    /// Formats as its spelling does, so an f-string can pad it.
    fn __format__(&self, py: Python<'_>, spec: &str) -> PyResult<String> {
        crate::vocab::format_spelling(py, &self.__str__(), spec)
    }

    /// The canonical period code (`"6M"`), or `"ONCE"`.
    fn code(&self) -> String {
        self.inner.code()
    }

    /// Every named member, in the core's declaration order.
    #[staticmethod]
    fn members() -> Vec<Self> {
        [
            Frequency::Annual,
            Frequency::SemiAnnual,
            Frequency::Quarterly,
            Frequency::BiMonthly,
            Frequency::Monthly,
            Frequency::Weekly,
            Frequency::Daily,
            Frequency::Once,
        ]
        .into_iter()
        .map(|inner| Self { inner })
        .collect()
    }

    /// The frequency a spelling names — any string the core's parser takes —
    /// or `ValueError` listing the accepted spellings.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::new(spelling)
    }

    #[classattr]
    #[pyo3(name = "Annual")]
    fn annual() -> Self {
        Self {
            inner: Frequency::Annual,
        }
    }
    #[classattr]
    #[pyo3(name = "SemiAnnual")]
    fn semi_annual() -> Self {
        Self {
            inner: Frequency::SemiAnnual,
        }
    }
    #[classattr]
    #[pyo3(name = "Quarterly")]
    fn quarterly() -> Self {
        Self {
            inner: Frequency::Quarterly,
        }
    }
    #[classattr]
    #[pyo3(name = "BiMonthly")]
    fn bi_monthly() -> Self {
        Self {
            inner: Frequency::BiMonthly,
        }
    }
    #[classattr]
    #[pyo3(name = "Monthly")]
    fn monthly() -> Self {
        Self {
            inner: Frequency::Monthly,
        }
    }
    #[classattr]
    #[pyo3(name = "Weekly")]
    fn weekly() -> Self {
        Self {
            inner: Frequency::Weekly,
        }
    }
    #[classattr]
    #[pyo3(name = "Daily")]
    fn daily() -> Self {
        Self {
            inner: Frequency::Daily,
        }
    }
    #[classattr]
    #[pyo3(name = "Once")]
    fn once() -> Self {
        Self {
            inner: Frequency::Once,
        }
    }
}

impl Crossing for Frequency {
    type Py = PyFrequency;
    const LABEL: &'static str = "a frequency";
    const CLASS: &'static str = "Frequency";
    fn from_class(value: PyFrequency) -> PyResult<Self> {
        Ok(value.inner)
    }
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        word(spelling)
    }
}

/// A `Frequency` where the core reads a recurring period: the member's period,
/// a `Period`, or any tenor spelled as a string (`"1Y"`, `"28D"`). `Frequency.Once` has no
/// period and is refused.
impl Crossing for Period {
    type Py = PyFrequency;
    const LABEL: &'static str = "a frequency";
    const CLASS: &'static str = "Frequency";
    fn from_class(value: PyFrequency) -> PyResult<Self> {
        if value.inner == Frequency::Once {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "a schedule needs a recurring frequency; Frequency.Once is a single payment and has no period",
            ));
        }
        Ok(value.inner.to_period())
    }
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        word(spelling)
    }
    fn from_other(ob: &Bound<'_, PyAny>) -> Option<Self> {
        ob.extract::<PyPeriod>().ok().map(|p| p.inner)
    }
}

/// Where a period boundary sits inside its month: one of the named members, or
/// a day of the month from `RollConvention.day(n)`.
///
/// The core's `None` — no roll — is the member `Unadjusted`; the strings
/// `"None"` and `"NONE"` still parse to it.
#[pyclass(
    name = "RollConvention",
    frozen,
    eq,
    hash,
    module = "helixio.dates",
    from_py_object
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PyRollConvention {
    inner: RollConvention,
}

impl PyRollConvention {
    fn member(self) -> Option<&'static str> {
        Some(match self.inner {
            RollConvention::Eom => "Eom",
            RollConvention::Imm => "Imm",
            RollConvention::ImmTwentieth => "ImmTwentieth",
            RollConvention::Frn => "Frn",
            RollConvention::Unadjusted => "Unadjusted",
            RollConvention::DayOfMonth(_) => return None,
        })
    }
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "pyo3 receives a method's `self` by reference; the type is Copy for the caller's sake, not for this one"
)]
#[pymethods]
impl PyRollConvention {
    /// A roll from its spelling: a member's name, or a day of the month
    /// (`"15"`).
    #[new]
    fn new(spelling: &str) -> PyResult<Self> {
        Ok(Self {
            inner: word::<RollConvention>(spelling)?,
        })
    }

    /// A roll on the `day`th of the month, from 1 to 30.
    #[staticmethod]
    fn day(day: u8) -> PyResult<Self> {
        Ok(Self {
            inner: word::<RollConvention>(&day.to_string())?,
        })
    }

    fn __repr__(&self) -> String {
        match (self.member(), self.inner) {
            (Some(name), _) => format!("RollConvention.{name}"),
            (None, RollConvention::DayOfMonth(n)) => format!("RollConvention.day({n})"),
            (None, other) => format!("RollConvention({:?})", other.code()),
        }
    }

    fn __str__(&self) -> String {
        self.inner.code()
    }

    /// The roll code (`"EOM"`, `"15"`).
    fn code(&self) -> String {
        self.inner.code()
    }

    /// Every named member, in the core's declaration order.
    #[staticmethod]
    fn members() -> Vec<Self> {
        [
            RollConvention::Eom,
            RollConvention::Imm,
            RollConvention::ImmTwentieth,
            RollConvention::Frn,
            RollConvention::Unadjusted,
        ]
        .into_iter()
        .map(|inner| Self { inner })
        .collect()
    }

    /// The roll convention a spelling names — any string the core's parser takes —
    /// or `ValueError` listing the accepted spellings.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::new(spelling)
    }

    #[classattr]
    #[pyo3(name = "Eom")]
    fn eom() -> Self {
        Self {
            inner: RollConvention::Eom,
        }
    }
    #[classattr]
    #[pyo3(name = "Imm")]
    fn imm() -> Self {
        Self {
            inner: RollConvention::Imm,
        }
    }
    #[classattr]
    #[pyo3(name = "ImmTwentieth")]
    fn imm_twentieth() -> Self {
        Self {
            inner: RollConvention::ImmTwentieth,
        }
    }
    #[classattr]
    #[pyo3(name = "Frn")]
    fn frn() -> Self {
        Self {
            inner: RollConvention::Frn,
        }
    }
    #[classattr]
    #[pyo3(name = "Unadjusted")]
    fn unadjusted() -> Self {
        Self {
            inner: RollConvention::Unadjusted,
        }
    }
}

impl Crossing for RollConvention {
    type Py = PyRollConvention;
    const LABEL: &'static str = "a roll convention";
    const CLASS: &'static str = "RollConvention";
    fn from_class(value: PyRollConvention) -> PyResult<Self> {
        Ok(value.inner)
    }
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        word(spelling)
    }
}

/// A day-count convention, named once and measured with repeatedly.
///
/// There is no free `year_fraction`: the convention is named first and the
/// measure is read off it, so a call always says which convention it used.
#[pyclass(
    name = "DayCountFraction",
    frozen,
    eq,
    hash,
    module = "helixio.dates",
    from_py_object
)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PyDayCountFraction {
    inner: DayCountFraction,
}

/// A day count prints as its code, as `str()` does in Python.
impl std::fmt::Display for PyDayCountFraction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.inner.code())
    }
}

impl PyDayCountFraction {
    /// The member's Python spelling: the Rust variant's name.
    fn member(self) -> &'static str {
        match self.inner {
            DayCountFraction::Act360 => "Act360",
            DayCountFraction::Act365Fixed => "Act365Fixed",
            DayCountFraction::Nl365 => "Nl365",
            DayCountFraction::Thirty360 => "Thirty360",
            DayCountFraction::Thirty360Us => "Thirty360Us",
            DayCountFraction::ThirtyE360 => "ThirtyE360",
            DayCountFraction::ThirtyE360Isda => "ThirtyE360Isda",
            DayCountFraction::ActActIsda => "ActActIsda",
            DayCountFraction::ActActIcma => "ActActIcma",
            DayCountFraction::ActActAfb => "ActActAfb",
            DayCountFraction::Bus252 => "Bus252",
            DayCountFraction::OnePerPeriod => "OnePerPeriod",
            DayCountFraction::Act364 => "Act364",
            DayCountFraction::Act36525 => "Act36525",
            DayCountFraction::Act366 => "Act366",
            DayCountFraction::Act360Inclusive => "Act360Inclusive",
            DayCountFraction::Act36525Inclusive => "Act36525Inclusive",
            DayCountFraction::Act366Inclusive => "Act366Inclusive",
            DayCountFraction::Thirty360Italian => "Thirty360Italian",
            DayCountFraction::Thirty365 => "Thirty365",
            DayCountFraction::Simple => "Simple",
            DayCountFraction::OneInclusive => "OneInclusive",
        }
    }
}

/// A day count as a Python caller names it: a spelling, or a value in hand.
///
/// The one instance of [`Named`] that predates the shape; the methods below keep
/// its callers reading as they did.
pub(crate) type DayCount = Named<DayCountFraction>;

impl Named<DayCountFraction> {
    /// The convention this names.
    pub(crate) fn convention(self) -> DayCountFraction {
        self.0
    }
}

/// The typed spelling of a frequency, for a repr that reads back:
/// `Frequency.SemiAnnual`, or `Frequency("28D")` where no member names it.
pub(crate) fn frequency_spelling(frequency: Frequency) -> String {
    PyFrequency { inner: frequency }.__repr__()
}

impl From<Frequency> for PyFrequency {
    fn from(inner: Frequency) -> Self {
        PyFrequency { inner }
    }
}

impl From<DayCountFraction> for PyDayCountFraction {
    fn from(inner: DayCountFraction) -> Self {
        PyDayCountFraction { inner }
    }
}

/// The typed spelling of a day count, for a repr that reads back:
/// `DayCountFraction.ActActIcma`.
pub(crate) fn day_count_spelling(day_count: DayCountFraction) -> String {
    PyDayCountFraction { inner: day_count }.__repr__()
}

impl Crossing for DayCountFraction {
    type Py = PyDayCountFraction;
    const LABEL: &'static str = "a day count";
    const CLASS: &'static str = "DayCountFraction";
    fn from_class(value: PyDayCountFraction) -> PyResult<Self> {
        Ok(value.inner)
    }
    fn from_spelling(spelling: &str) -> PyResult<Self> {
        parse_day_count(spelling)
    }
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "pyo3 receives a method's `self` by reference; the type is Copy for the caller's sake, not for this one"
)]
#[pymethods]
impl PyDayCountFraction {
    #[new]
    fn new(code: &str) -> PyResult<Self> {
        Ok(PyDayCountFraction {
            inner: parse_day_count(code)?,
        })
    }

    fn __repr__(&self) -> String {
        format!("DayCountFraction.{}", self.member())
    }

    fn __str__(&self) -> &'static str {
        self.inner.code()
    }

    /// Formats as its spelling does, so an f-string can pad it.
    fn __format__(&self, py: Python<'_>, spec: &str) -> PyResult<String> {
        crate::vocab::format_spelling(py, self.__str__(), spec)
    }

    /// The convention's canonical code.
    fn code(&self) -> &'static str {
        self.inner.code()
    }

    /// Every named member, in the core's declaration order.
    #[staticmethod]
    fn members() -> Vec<Self> {
        [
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
        ]
        .into_iter()
        .map(|inner| Self { inner })
        .collect()
    }

    /// The day count a spelling names — any string the core's parser takes —
    /// or `ValueError` listing the accepted spellings.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::new(spelling)
    }

    // The conventions as named members: `DayCountFraction.ActActIcma` is
    // `DayCountFraction("ACT/ACT.ICMA")` with a spelling a notebook completes.
    #[classattr]
    #[pyo3(name = "Act360")]
    fn act_360() -> Self {
        Self {
            inner: DayCountFraction::Act360,
        }
    }
    #[classattr]
    #[pyo3(name = "Act365Fixed")]
    fn act_365_fixed() -> Self {
        Self {
            inner: DayCountFraction::Act365Fixed,
        }
    }
    #[classattr]
    #[pyo3(name = "Nl365")]
    fn nl_365() -> Self {
        Self {
            inner: DayCountFraction::Nl365,
        }
    }
    #[classattr]
    #[pyo3(name = "Thirty360")]
    fn thirty_360() -> Self {
        Self {
            inner: DayCountFraction::Thirty360,
        }
    }
    #[classattr]
    #[pyo3(name = "Thirty360Us")]
    fn thirty_360_us() -> Self {
        Self {
            inner: DayCountFraction::Thirty360Us,
        }
    }
    #[classattr]
    #[pyo3(name = "ThirtyE360")]
    fn thirty_e_360() -> Self {
        Self {
            inner: DayCountFraction::ThirtyE360,
        }
    }
    #[classattr]
    #[pyo3(name = "ThirtyE360Isda")]
    fn thirty_e_360_isda() -> Self {
        Self {
            inner: DayCountFraction::ThirtyE360Isda,
        }
    }
    #[classattr]
    #[pyo3(name = "ActActIsda")]
    fn act_act_isda() -> Self {
        Self {
            inner: DayCountFraction::ActActIsda,
        }
    }
    #[classattr]
    #[pyo3(name = "ActActIcma")]
    fn act_act_icma() -> Self {
        Self {
            inner: DayCountFraction::ActActIcma,
        }
    }
    #[classattr]
    #[pyo3(name = "ActActAfb")]
    fn act_act_afb() -> Self {
        Self {
            inner: DayCountFraction::ActActAfb,
        }
    }
    #[classattr]
    #[pyo3(name = "Bus252")]
    fn bus_252() -> Self {
        Self {
            inner: DayCountFraction::Bus252,
        }
    }
    #[classattr]
    #[pyo3(name = "Act364")]
    fn member_act364() -> Self {
        Self {
            inner: DayCountFraction::Act364,
        }
    }
    #[classattr]
    #[pyo3(name = "Act36525")]
    fn member_act36525() -> Self {
        Self {
            inner: DayCountFraction::Act36525,
        }
    }
    #[classattr]
    #[pyo3(name = "Act366")]
    fn member_act366() -> Self {
        Self {
            inner: DayCountFraction::Act366,
        }
    }
    #[classattr]
    #[pyo3(name = "Act360Inclusive")]
    fn member_act360inclusive() -> Self {
        Self {
            inner: DayCountFraction::Act360Inclusive,
        }
    }
    #[classattr]
    #[pyo3(name = "Act36525Inclusive")]
    fn member_act36525inclusive() -> Self {
        Self {
            inner: DayCountFraction::Act36525Inclusive,
        }
    }
    #[classattr]
    #[pyo3(name = "Act366Inclusive")]
    fn member_act366inclusive() -> Self {
        Self {
            inner: DayCountFraction::Act366Inclusive,
        }
    }
    #[classattr]
    #[pyo3(name = "Thirty360Italian")]
    fn member_thirty360italian() -> Self {
        Self {
            inner: DayCountFraction::Thirty360Italian,
        }
    }
    #[classattr]
    #[pyo3(name = "Thirty365")]
    fn member_thirty365() -> Self {
        Self {
            inner: DayCountFraction::Thirty365,
        }
    }
    #[classattr]
    #[pyo3(name = "Simple")]
    fn member_simple() -> Self {
        Self {
            inner: DayCountFraction::Simple,
        }
    }
    #[classattr]
    #[pyo3(name = "OneInclusive")]
    fn member_oneinclusive() -> Self {
        Self {
            inner: DayCountFraction::OneInclusive,
        }
    }
    #[classattr]
    #[pyo3(name = "OnePerPeriod")]
    fn one_per_period() -> Self {
        Self {
            inner: DayCountFraction::OnePerPeriod,
        }
    }

    /// Signed day count before annualization.
    ///
    /// Signed day count before annualization.
    fn days_between(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    ) -> i64 {
        self.inner.days_between(start, end)
    }

    /// Signed day count before annualization.
    ///
    /// Signed day count before annualization.
    #[pyo3(signature = (
        start, end, period_end, frequency, schedule_end,
        end_of_month = false, reference_days = None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn days_between_with_context(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] period_end: Date,
        frequency: Named<Frequency>,
        #[pyo3(from_py_with = crate::dates_arg::date)] schedule_end: Date,
        end_of_month: bool,
        reference_days: Option<u16>,
    ) -> i64 {
        self.inner.days_between_with_context(
            start,
            end,
            PeriodContext::Scheduled {
                period_end,
                frequency: frequency.value(),
                schedule_end,
                end_of_month,
                reference_days,
            },
        )
    }

    /// Signed day count before annualization.
    fn days_between_with_calendar(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        calendar: &PyCalendar,
    ) -> i64 {
        self.inner
            .days_between_with_calendar(start, end, calendar.handle().as_ref())
    }
    /// ACT/365.CANADIAN requires explicit coupon reference dates for nonzero spans.
    #[staticmethod]
    #[pyo3(signature=(start,end,reference_start=None,reference_end=None))]
    fn canadian_year_fraction(
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] reference_start: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] reference_end: Option<Date>,
    ) -> PyResult<f64> {
        DayCountFraction::canadian_year_fraction(start, end, reference_start, reference_end)
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
    }

    /// Canadian fractions for adjacent coupon dates and one reference pair per coupon.
    #[staticmethod]
    fn canadian_accruals(
        #[pyo3(from_py_with = crate::dates_arg::dates)] dates: Vec<Date>,
        #[pyo3(from_py_with = crate::dates_arg::dates)] reference_starts: Vec<Date>,
        #[pyo3(from_py_with = crate::dates_arg::dates)] reference_ends: Vec<Date>,
    ) -> PyResult<Vec<f64>> {
        DayCountFraction::canadian_accruals(&dates, &reference_starts, &reference_ends)
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
    }

    /// Nearest date. A corrected exact hit wins on a plateau, otherwise ties follow the search.
    #[pyo3(signature=(start,target,*,calendar=None,period_end=None,frequency=None,schedule_end=None,end_of_month=false,reference_days=None))]
    #[allow(clippy::too_many_arguments)]
    fn year_fraction_to_date(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        target: f64,
        calendar: Option<&PyCalendar>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] period_end: Option<Date>,
        frequency: Option<Named<Frequency>>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] schedule_end: Option<Date>,
        end_of_month: bool,
        reference_days: Option<u16>,
    ) -> PyResult<Date> {
        let context = match (period_end, frequency, schedule_end) {
            (None, None, None) if !end_of_month && reference_days.is_none() => {
                PeriodContext::Simple
            }
            (Some(period_end), Some(frequency), Some(schedule_end)) => PeriodContext::Scheduled {
                period_end,
                frequency: frequency.value(),
                schedule_end,
                end_of_month,
                reference_days,
            },
            _ => {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "supply period_end, frequency and schedule_end together",
                ));
            }
        };
        self.inner
            .year_fraction_to_date_with_context(
                start,
                target,
                context,
                calendar.map(|c| c.handle().as_ref()),
            )
            .map_err(|e| pyo3::exceptions::PyValueError::new_err(e.to_string()))
    }

    /// The year fraction between two dates. ISDA and AFB negate reversed intervals.
    ///
    /// A convention that wants period context or a business calendar —
    /// `ACT/ACT.ICMA`, `30E/360.ISDA`, `30U/360`, `BUS/252` — is answered under
    /// its context-free reading here: `ACT/ACT.ICMA` measures the two dates as
    /// their own reference period, and `30U/360` applies no end-of-month February
    /// rule. The two methods below give each what it wants.
    fn year_fraction(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    ) -> f64 {
        self.inner.year_fraction(start, end)
    }

    /// The year fraction with the schedule context the period-aware
    /// conventions read: the containing period's end, the coupon frequency,
    /// the schedule's maturity, and whether it rolls on month end.
    ///
    /// `reference_days` states an explicit ICMA reference-period length for the
    /// markets whose coupons chain in exact day steps (91/182/364); omitting it
    /// recovers the reference period by stepping back one frequency tenor,
    /// which is what a calendar-month market wants.
    #[pyo3(signature = (
        start, end, period_end, frequency, schedule_end,
        end_of_month = false, reference_days = None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn year_fraction_with_context(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] period_end: Date,
        frequency: Named<Frequency>,
        #[pyo3(from_py_with = crate::dates_arg::date)] schedule_end: Date,
        end_of_month: bool,
        reference_days: Option<u16>,
    ) -> f64 {
        self.inner.year_fraction_with_context(
            start,
            end,
            PeriodContext::Scheduled {
                period_end,
                frequency: frequency.value(),
                schedule_end,
                end_of_month,
                reference_days,
            },
        )
    }

    /// The year fraction measured against a business calendar — what `BUS/252`
    /// divides its business-day count by. Conventions that ignore the calendar
    /// return what they would have returned without one.
    fn year_fraction_with_calendar(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        calendar: &PyCalendar,
    ) -> f64 {
        self.inner
            .year_fraction_with_calendar(start, end, calendar.handle().as_ref())
    }
}

/// A forward tenor split into its segments: the forward start, or `None`
/// for a term from spot, and the tenor. `"2y2y"` is `(Period("2Y"),
/// Period("2Y"))`; `"10Y"` is `(None, Period("10Y"))`. Three segments are
/// refused.
#[pyfunction]
pub(crate) fn parse_forward_tenor(spelling: &str) -> PyResult<(Option<PyPeriod>, PyPeriod)> {
    let t = word::<helixrs::ForwardTenor>(spelling)?;
    Ok((
        t.forward_start.map(|inner| PyPeriod { inner }),
        PyPeriod { inner: t.tenor },
    ))
}
