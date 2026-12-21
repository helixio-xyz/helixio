//! IMM and CDS-IMM date generation — pure Gregorian date arithmetic.
//!
//! Two distinct conventions live here:
//!
//! - **IBOR-IMM** dates ([`imm_code_to_dates`]): the third Wednesday of the
//!   cycle month. An IMM code such as `"JUN27"` resolves to the unadjusted
//!   `(start, end)` reference window of the IMM-cycled future it names, which
//!   starts on the coded date.
//! - **CDS-IMM** dates ([`next_cds_imm_date`] / [`cds_standard_maturity`]): the
//!   20th of March / June / September / December (calendar dates, never
//!   business-day-adjusted), per the ISDA 2014 CDS Standard Maturity convention.
//!
//! These are pure functions — no calendar, no holiday math. Callers apply their
//! own business-day adjustment downstream.

use crate::core::vocabulary::impl_vocabulary;
use crate::statics::time::day_of_week::{DayOfWeek, nth_weekday};
use crate::statics::time::period::Period;
use jiff::civil::Date;

/// The IMM reference-period cycle for [`imm_code_to_dates`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ImmCycle {
    /// Quarterly IMM (March / June / September / December). The reference end
    /// is the third Wednesday of the next quarterly IMM month.
    Quarterly,
    /// Monthly IMM (any month). The reference end is the third Wednesday of
    /// the next month.
    Monthly,
}

// A caller names the cycle wherever an IMM roll is asked for, so it carries the
// same string vocabulary every other convention enum does. The period spellings
// are aliases because a cycle is how often the contract rolls, and "3M" is how a
// desk says it.
impl_vocabulary! {
    ImmCycle, "IMM cycle";
    Quarterly => "quarterly", ["3m", "imm3m", "quarter"];
    Monthly => "monthly", ["1m", "imm1m", "month"];
}

/// Error resolving an IMM code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImmCodeError(String);

impl ImmCodeError {
    /// The offending code.
    pub fn code(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ImmCodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unrecognised IMM code: {}", self.0)
    }
}

impl std::error::Error for ImmCodeError {}

/// The exchanges' futures month letters, January first: `"H22"` is March 2022.
const FUTURES_MONTH_LETTERS: &str = "FGHJKMNQUVXZ";

/// Resolves an IMM code (three-letter month + two-digit year, e.g. `"JUN27"`)
/// to its unadjusted `(start, end)` reference-period dates: the period of the
/// futures contract the code names, as a
/// [`FutureTemplate`](crate::statics::templates::FutureTemplate)'s reference
/// period read it.
///
/// `start` is the third Wednesday of the named month-year; `end` is the third
/// Wednesday of the next IMM in `cycle` (3 months later for [`ImmCycle::Quarterly`],
/// 1 month later for [`ImmCycle::Monthly`]). Years resolve in the 2000–2099
/// window. A CME month letter and year (`"H22"`) names the same month as
/// `"MAR22"`. A quarterly code naming a non-cycle month (e.g. `"JAN27"`), or
/// any code outside the `MMM` + `YY` and letter + `YY` shapes, is rejected.
///
/// # Errors
///
/// [`ImmCodeError`] carrying `code` when it is not five bytes, does not split
/// cleanly into a three-letter month and a two-digit year, names no month in
/// the table, or — under [`ImmCycle::Quarterly`] — names a month outside the
/// quarterly cycle.
pub fn imm_code_to_dates(code: &str, cycle: ImmCycle) -> Result<(Date, Date), ImmCodeError> {
    let err = || ImmCodeError(code.to_string());
    // Two spellings: `MMMYY` (`"MAR22"`) and the exchange's month letter and
    // year (`"H22"`, CME's codes F through Z for January through December).
    let (month, year_str) = match code.len() {
        5 => {
            // `len()` counts bytes, so a five-byte code is not necessarily
            // five characters: `"ABéC"` is five bytes with its third character
            // straddling byte 3. `split_at` panics on that boundary, and this
            // is caller input — reachable from Python, where a panic crosses
            // as `PanicException` rather than the `ValueError` a rejected code
            // is documented to raise. Splitting fallibly turns it into the
            // refusal every other malformed code gets.
            let (month_str, year_str) = code.split_at_checked(3).ok_or_else(err)?;
            // Parsed off the same table `imm_code_of` renders from, so the
            // two directions cannot drift into naming different months.
            let month = MONTH_CODES.iter().position(|code| *code == month_str);
            (month, year_str)
        }
        3 => {
            let (letter, year_str) = code.split_at_checked(1).ok_or_else(err)?;
            (FUTURES_MONTH_LETTERS.find(letter), year_str)
        }
        _ => return Err(err()),
    };
    let month: u32 = month
        .and_then(|i| u32::try_from(i + 1).ok())
        .ok_or_else(err)?;
    let yy: i32 = year_str.parse().map_err(|_| err())?;
    if !(0..=99).contains(&yy) {
        return Err(err());
    }
    let year = 2000 + yy;

    // Quarterly cycle only admits March / June / September / December.
    if matches!(cycle, ImmCycle::Quarterly) && !matches!(month, 3 | 6 | 9 | 12) {
        return Err(err());
    }

    let start = third_wednesday(year, month).ok_or_else(err)?;
    let (next_year, next_month) = next_cycle_month(year, month, cycle);
    let end = third_wednesday(next_year, next_month).ok_or_else(err)?;
    Ok((start, end))
}

/// Third Wednesday of `(year, month)`. `None` only if `(year, month)` is invalid.
///
/// One call to the general weekday-in-month arithmetic: an IMM date has no
/// arithmetic of its own, it is a name for a position in the month.
fn third_wednesday(year: i32, month: u32) -> Option<Date> {
    nth_weekday(3, DayOfWeek::Wednesday, year, month)
}

/// The `(year, month)` one cycle step after `(year, month)` under `cycle`.
fn next_cycle_month(year: i32, month: u32, cycle: ImmCycle) -> (i32, u32) {
    let step = match cycle {
        ImmCycle::Quarterly => 3,
        ImmCycle::Monthly => 1,
    };
    let mut m = month + step;
    let mut y = year;
    while m > 12 {
        m -= 12;
        y += 1;
    }
    (y, m)
}

/// The three-letter month codes an IMM code is written in, indexed by month - 1.
const MONTH_CODES: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// Whether `month` is a cycle month under `cycle`: any month for the monthly
/// cycle, and only March / June / September / December for the quarterly one.
fn is_cycle_month(month: u32, cycle: ImmCycle) -> bool {
    match cycle {
        ImmCycle::Quarterly => matches!(month, 3 | 6 | 9 | 12),
        ImmCycle::Monthly => true,
    }
}

/// Whether `date` is an IBOR-IMM date under `cycle` — the third Wednesday of a
/// cycle month.
///
/// This is the IMM of futures and IMM-dated swaps, not the CDS-IMM twentieth;
/// [`next_cds_imm_date`] carries that one. A quarterly cycle admits only the
/// four cycle months, so the third Wednesday of January is an IMM date under
/// [`ImmCycle::Monthly`] and is not one under [`ImmCycle::Quarterly`].
pub fn is_imm_date(date: Date, cycle: ImmCycle) -> bool {
    imm_date(
        date.year().into(),
        date.month().unsigned_abs().into(),
        cycle,
    ) == Some(date)
}

/// The IBOR-IMM date of `month` in `year` — the third Wednesday — or `None`
/// where `month` is outside `cycle` or not a month. Year comes before month,
/// as it does wherever both are given.
#[must_use]
pub fn imm_date(year: i32, month: u32, cycle: ImmCycle) -> Option<Date> {
    if !(1..=12).contains(&month) || !is_cycle_month(month, cycle) {
        return None;
    }
    third_wednesday(year, month)
}

/// The next IBOR-IMM date strictly after `date` under `cycle`: an IMM date
/// rolls to the following one.
///
/// # Panics
/// Only at the last date `jiff` can represent.
#[must_use]
pub fn next_imm_date(date: Date, cycle: ImmCycle) -> Date {
    imm_date_on_or_after(date.tomorrow().expect("a date after this one"), cycle)
}

/// The prior IBOR-IMM date strictly before `date` under `cycle`: an IMM date
/// rolls to the preceding one.
///
/// # Panics
/// Only at the first date `jiff` can represent.
#[must_use]
pub fn prior_imm_date(date: Date, cycle: ImmCycle) -> Date {
    imm_date_on_or_before(date.yesterday().expect("a date before this one"), cycle)
}

/// The first IBOR-IMM date on or after `date` under `cycle` — `date` itself
/// when it is one. The inclusive rule, for an anchor that may be an IMM date.
pub(crate) fn imm_date_on_or_after(date: Date, cycle: ImmCycle) -> Date {
    let (mut year, mut month) = (
        i32::from(date.year()),
        u32::from(date.month().unsigned_abs()),
    );
    // Walks month by month. The answer is at most three months ahead on the
    // quarterly cycle and one on the monthly: a cycle month whose third
    // Wednesday has already passed is skipped, and the following cycle month
    // always answers. The loop bound is a generous cap, never reached.
    for _ in 0..14 {
        if is_cycle_month(month, cycle)
            && let Some(candidate) = third_wednesday(year, month)
            && candidate >= date
        {
            return candidate;
        }
        (year, month) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
    }
    unreachable!("a cycle month is reached within a year")
}

/// The last IBOR-IMM date on or before `date` under `cycle` — `date` itself
/// when it is one.
pub(crate) fn imm_date_on_or_before(date: Date, cycle: ImmCycle) -> Date {
    let (mut year, mut month) = (
        i32::from(date.year()),
        u32::from(date.month().unsigned_abs()),
    );
    for _ in 0..14 {
        if is_cycle_month(month, cycle)
            && let Some(candidate) = third_wednesday(year, month)
            && candidate <= date
        {
            return candidate;
        }
        (year, month) = if month == 1 {
            (year - 1, 12)
        } else {
            (year, month - 1)
        };
    }
    unreachable!("a cycle month is reached within a year")
}

/// The IMM code (`"JUN27"`) naming `date`, the inverse of
/// [`imm_code_to_dates`]'s reference-period **start**.
///
/// `None` where `date` is not the third Wednesday of its month, or where its
/// year is outside the 2000–2099 window a two-digit code can spell — the same
/// window `imm_code_to_dates` resolves in, so the two are inverse over exactly
/// the codes that exist.
///
/// The code names a month, and a month is a monthly-cycle IMM date; a caller
/// wanting the quarterly restriction asks [`is_imm_date`] with
/// [`ImmCycle::Quarterly`] as well.
pub fn imm_code_of(date: Date) -> Option<String> {
    if third_wednesday(date.year().into(), date.month().unsigned_abs().into()) != Some(date) {
        return None;
    }
    let yy = date.year() - 2000;
    if !(0..=99).contains(&yy) {
        return None;
    }
    Some(format!(
        "{}{:02}",
        MONTH_CODES[usize::from((date.month() - 1).unsigned_abs())],
        yy
    ))
}

/// The next CDS-IMM date strictly after `today` — the 20th of the next
/// March / June / September / December (calendar date, not business-day
/// adjusted). A CDS-IMM date rolls to the following one, as
/// `next_semi_annual_roll_date` does.
///
/// # Panics
///
/// Only if `today` sits in the last year `jiff` can represent, where rolling
/// to the following March leaves its range. No market date is near that bound.
#[must_use]
pub fn next_cds_imm_date(today: Date) -> Date {
    cds_imm_date_on_or_after(today.tomorrow().expect("a date after this one"))
}

/// The prior CDS-IMM date strictly before `today`: a CDS-IMM date rolls to the
/// preceding one.
///
/// # Panics
///
/// Only if `today` sits in the first year `jiff` can represent. No market
/// date is near that bound.
#[must_use]
pub fn prior_cds_imm_date(today: Date) -> Date {
    cds_imm_date_on_or_before(today.yesterday().expect("a date before this one"))
}

/// The first CDS-IMM date on or after `today` — `today` itself when it is one.
/// The inclusive rule, for an anchor that may be a CDS-IMM date.
pub(crate) fn cds_imm_date_on_or_after(today: Date) -> Date {
    const IMM_MONTHS: [i8; 4] = [3, 6, 9, 12];
    let (year, month, day) = (today.year(), today.month(), today.day());
    for &m in &IMM_MONTHS {
        if m < month || (m == month && day > 20) {
            continue;
        }
        return Date::new(year, m, 20).expect("(year, IMM month, 20) is valid");
    }
    Date::new(year + 1, 3, 20).expect("(year + 1, 3, 20) is valid")
}

/// The most recent CDS-IMM date on or before `today` — `today` itself when it
/// is one: the anchor a CDS2015 schedule accrues from.
pub(crate) fn cds_imm_date_on_or_before(today: Date) -> Date {
    const IMM_MONTHS_DESC: [i8; 4] = [12, 9, 6, 3];
    let (year, month, day) = (today.year(), today.month(), today.day());
    for &m in &IMM_MONTHS_DESC {
        if m > month || (m == month && day < 20) {
            continue;
        }
        return Date::new(year, m, 20).expect("(year, IMM month, 20) is valid");
    }
    Date::new(year - 1, 12, 20).expect("(year - 1, 12, 20) is valid")
}

/// The next semi-annual CDS roll date — the 20th of the next March or September.
///
/// Distinct from [`next_cds_imm_date`]: the CDS *coupon* schedule rolls
/// quarterly (months `[3, 6, 9, 12]`), but the on-the-run *maturity* rolls
/// semi-annually (months `[3, 9]` only). When `date` is itself a semi-annual
/// roll date the next one is returned (6 months on), per the ISDA semi-annual
/// roll convention.
///
/// Returns `None` when rolling to the following March leaves the calendar.
fn next_semi_annual_roll_date(date: Date) -> Option<Date> {
    let (y, m, d) = (date.year(), date.month(), date.day());
    let on_roll = d == 20 && (m == 3 || m == 9);
    let (ry, rm) = if on_roll {
        // Advance to the other semi-annual roll: Mar → Sep (same year),
        // Sep → Mar (next year).
        if m == 3 { (y, 9) } else { (y + 1, 3) }
    } else if m < 3 || (m == 3 && d < 20) {
        (y, 3)
    } else if m < 9 || (m == 9 && d < 20) {
        (y, 9)
    } else {
        (y + 1, 3)
    };
    Date::new(ry, rm, 20).ok()
}

/// The CDS2015 standard maturity of a CDS of `tenor` traded on `trade_date`,
/// or `None` where `tenor` is not a positive whole number of months or the
/// date falls outside the calendar.
///
/// Per the ISDA CDS2015 convention: roll `trade_date` to the next 20 March or
/// 20 September, advance by the tenor, then take the latest 20 June or 20
/// December on or before that date. A whole-year tenor therefore keeps the
/// roll month, and a sub-annual quote (a 6M point) pins its own pillar.
#[must_use]
pub fn cds_standard_maturity(trade_date: Date, tenor: Period) -> Option<Date> {
    let months = u32::try_from(tenor.in_months()?).ok()?;
    checked_cds_standard_maturity_months(trade_date, months)
}

/// [`cds_standard_maturity`] over a tenor already counted in months.
///
/// # Panics
///
/// Panics if `months == 0` (a 0-tenor CDS is not a meaningful contract).
pub(crate) fn cds_standard_maturity_months(trade_date: Date, months: u32) -> Date {
    assert!(
        months > 0,
        "cds_standard_maturity_months: months must be > 0"
    );
    checked_cds_standard_maturity_months(trade_date, months)
        .expect("CDS maturity outside the calendar")
}

/// Standard maturity for a positive month tenor if the roll and target fit the calendar.
pub fn checked_cds_standard_maturity_months(trade_date: Date, months: u32) -> Option<Date> {
    if months == 0 {
        return None;
    }
    let roll = next_semi_annual_roll_date(trade_date)?;
    let target = roll
        .checked_add(jiff::Span::new().try_months(months).ok()?)
        .ok()?;
    Some(preceding_standard_maturity(target))
}

/// The standard CDS maturity — a 20-Jun or 20-Dec — on or before `date`.
fn preceding_standard_maturity(date: Date) -> Date {
    let at = |y: i16, m: i8| Date::new(y, m, 20).expect("20th is valid");
    let y = date.year();
    if date >= at(y, 12) {
        at(y, 12)
    } else if date >= at(y, 6) {
        at(y, 6)
    } else {
        at(y - 1, 12)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::time::period::PeriodUnit;

    /// The exchange's letter codes name the months `MMMYY` does.
    #[test]
    fn a_letter_code_is_its_month() {
        let q = ImmCycle::Quarterly;
        assert_eq!(
            super::imm_code_to_dates("H22", q),
            super::imm_code_to_dates("MAR22", q)
        );
        assert_eq!(
            super::imm_code_to_dates("Z27", q),
            super::imm_code_to_dates("DEC27", q)
        );
        assert!(
            super::imm_code_to_dates("F22", q).is_err(),
            "January is off the quarterly cycle"
        );
        assert_eq!(
            super::imm_code_to_dates("F22", ImmCycle::Monthly),
            super::imm_code_to_dates("JAN22", ImmCycle::Monthly)
        );
        for bad in ["I22", "h22", "H2", "é2"] {
            assert!(super::imm_code_to_dates(bad, q).is_err(), "{bad}");
        }
    }

    /// The two directions are inverse over every code that exists, not over a
    /// sample: 12 months x 100 years, both cycles.
    #[test]
    fn the_code_and_the_date_are_inverse_over_the_whole_window() {
        let mut checked = 0;
        for yy in 0..=99u32 {
            for month in 1..=12u32 {
                let code = format!("{}{:02}", MONTH_CODES[(month - 1) as usize], yy);
                for cycle in [ImmCycle::Monthly, ImmCycle::Quarterly] {
                    match imm_code_to_dates(&code, cycle) {
                        Ok((start, _)) => {
                            assert_eq!(
                                imm_code_of(start).as_deref(),
                                Some(code.as_str()),
                                "{code} under {cycle:?} did not round-trip"
                            );
                            checked += 1;
                        }
                        // The quarterly cycle refuses a non-cycle month; that is
                        // the only admitted refusal in this window.
                        Err(_) => assert!(
                            cycle == ImmCycle::Quarterly && !matches!(month, 3 | 6 | 9 | 12),
                            "{code} under {cycle:?} was refused for the wrong reason"
                        ),
                    }
                }
            }
        }
        // 1200 monthly + 400 quarterly.
        assert_eq!(checked, 1600);
    }

    /// A date outside the window, and a date that is not a third Wednesday,
    /// have no code — the inverse refuses rather than inventing one.
    #[test]
    fn a_date_that_is_not_an_imm_date_has_no_code() {
        // 2026-06-17 is the third Wednesday of June 2026.
        let imm = Date::new(2026, 6, 17).unwrap();
        assert_eq!(imm_code_of(imm).as_deref(), Some("JUN26"));
        // The Tuesday before it, and the Wednesday after, are not.
        assert_eq!(imm_code_of(Date::new(2026, 6, 16).unwrap()), None);
        assert_eq!(imm_code_of(Date::new(2026, 6, 24).unwrap()), None);
        // A third Wednesday outside the two-digit year window has no code.
        let outside = third_wednesday(1999, 6).unwrap();
        assert_eq!(imm_code_of(outside), None);
    }

    /// The predicate agrees with the roll everywhere between two cycle dates,
    /// not merely at the endpoints — a predicate that returned true for every
    /// Wednesday would pass an endpoint-only check.
    #[test]
    fn the_predicate_holds_at_the_roll_and_nowhere_between() {
        for cycle in [ImmCycle::Monthly, ImmCycle::Quarterly] {
            let start = Date::new(2026, 1, 1).unwrap();
            let mut d = next_imm_date(start, cycle);
            assert!(is_imm_date(d, cycle), "{d} under {cycle:?}");
            for _ in 0..8 {
                let following = next_imm_date(d.tomorrow().unwrap(), cycle);
                assert!(is_imm_date(following, cycle), "{following} under {cycle:?}");
                // Every date strictly between two consecutive IMM dates fails
                // the predicate.
                let mut between = d.tomorrow().unwrap();
                while between < following {
                    assert!(
                        !is_imm_date(between, cycle),
                        "{between} passed between {d} and {following} under {cycle:?}"
                    );
                    between = between.tomorrow().unwrap();
                }
                d = following;
            }
        }
    }

    /// The two directions of the roll strictly bracket a date — an IMM date
    /// rolls to its neighbours — and the
    /// crate's inclusive forms return the date itself when it is one.
    #[test]
    fn the_rolls_strictly_bracket_a_date() {
        for cycle in [ImmCycle::Monthly, ImmCycle::Quarterly] {
            let mut d = Date::new(2026, 2, 3).unwrap();
            for _ in 0..400 {
                let next = next_imm_date(d, cycle);
                let prior = prior_imm_date(d, cycle);
                assert!(prior < d && d < next, "{prior} < {d} < {next}");
                assert!(is_imm_date(next, cycle) && is_imm_date(prior, cycle));
                if is_imm_date(d, cycle) {
                    assert_eq!(super::imm_date_on_or_after(d, cycle), d);
                    assert_eq!(super::imm_date_on_or_before(d, cycle), d);
                    assert_eq!(
                        prior_imm_date(next, cycle),
                        d,
                        "the rolls are inverse on an IMM date"
                    );
                }
                d = d.tomorrow().unwrap();
            }
        }
    }

    /// A quarterly cycle admits four months; a monthly one admits twelve.
    #[test]
    fn the_cycle_decides_which_months_carry_an_imm_date() {
        for month in 1..=12u32 {
            let third_wed = third_wednesday(2026, month).unwrap();
            assert!(is_imm_date(third_wed, ImmCycle::Monthly), "month {month}");
            assert_eq!(
                is_imm_date(third_wed, ImmCycle::Quarterly),
                matches!(month, 3 | 6 | 9 | 12),
                "month {month}"
            );
        }
    }

    /// The months-based roll must *be* the whole-year one, not merely agree with
    /// it on the cases someone thought to check.
    #[test]
    fn month_roll_reduces_to_the_whole_year_roll() {
        let mut day = Date::new(2024, 1, 1).unwrap();
        while day < Date::new(2026, 1, 1).unwrap() {
            for years in 1..=10u32 {
                assert_eq!(
                    cds_years(day, years),
                    cds_standard_maturity_months(day, years * 12),
                    "{day} @ {years}Y"
                );
            }
            day = day.tomorrow().unwrap();
        }
    }

    /// A 6M quote must pin a pillar of its own, distinct
    /// from the 1Y one, or it cannot enter a calibration alongside it.
    #[test]
    fn six_month_maturity_is_distinct_from_one_year() {
        for (y, m, d) in [(2024, 1, 15), (2024, 4, 15), (2024, 7, 1), (2024, 11, 30)] {
            let today = Date::new(y, m, d).unwrap();
            let six = cds_standard_maturity_months(today, 6);
            let one = cds_years(today, 1);
            assert!(six < one, "{today}: 6M {six} should precede 1Y {one}");
            assert!(six > today, "{today}: 6M {six} must be in the future");
            assert!(
                matches!(six.month(), 6 | 12) && six.day() == 20,
                "{today}: {six} is not a standard maturity"
            );
        }
    }

    /// The standard maturity of a whole-year tenor.
    fn cds_years(trade_date: Date, years: u32) -> Date {
        let years = i32::try_from(years).expect("a small tenor");
        cds_standard_maturity(trade_date, Period::new(years, PeriodUnit::Year))
            .expect("a standard maturity")
    }

    /// Only a positive whole number of months is a CDS tenor.
    #[test]
    fn a_tenor_that_is_not_whole_months_has_no_standard_maturity() {
        let trade = d(2026, 4, 15);
        assert_eq!(
            cds_standard_maturity(trade, Period::new(6, PeriodUnit::Month)),
            Some(cds_standard_maturity_months(trade, 6))
        );
        assert_eq!(
            cds_standard_maturity(trade, Period::new(60, PeriodUnit::Month)),
            Some(cds_years(trade, 5))
        );
        for refused in [
            Period::new(0, PeriodUnit::Year),
            Period::new(-1, PeriodUnit::Year),
            Period::new(90, PeriodUnit::Day),
            Period::new(2, PeriodUnit::Week),
        ] {
            assert_eq!(cds_standard_maturity(trade, refused), None, "{refused}");
        }
    }

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn quarterly_code_resolves_to_third_wednesday_bounds() {
        let (start, end) = imm_code_to_dates("JUN27", ImmCycle::Quarterly).unwrap();
        assert_eq!(start, d(2027, 6, 16)); // third Wednesday of June 2027
        assert_eq!(end, d(2027, 9, 15)); // third Wednesday of the next IMM (Sep)
        let (start, end) = imm_code_to_dates("MAR27", ImmCycle::Quarterly).unwrap();
        assert_eq!((start, end), (d(2027, 3, 17), d(2027, 6, 16)));
    }

    #[test]
    fn monthly_code_steps_one_month() {
        let (start, end) = imm_code_to_dates("JAN26", ImmCycle::Monthly).unwrap();
        assert_eq!(start, d(2026, 1, 21));
        assert_eq!(end, d(2026, 2, 18));
    }

    #[test]
    fn non_cycle_month_rejected_for_quarterly() {
        assert!(imm_code_to_dates("JAN27", ImmCycle::Quarterly).is_err());
        // The same month is fine on the monthly cycle.
        assert!(imm_code_to_dates("JAN27", ImmCycle::Monthly).is_ok());
    }

    #[test]
    fn malformed_code_rejected() {
        assert!(imm_code_to_dates("JUNE27", ImmCycle::Quarterly).is_err());
        assert!(imm_code_to_dates("FOO", ImmCycle::Quarterly).is_err());
    }

    /// A five-**byte** code that is not five characters is refused, not a panic.
    ///
    /// The length guard counts bytes, so a multibyte character can sit across
    /// byte 3 — the very index the code is split at. This is caller input and
    /// reaches Python, where a panic crosses as `PanicException` instead of the
    /// documented `ValueError`, so the refusal has to be a refusal.
    #[test]
    fn a_five_byte_code_that_is_not_five_characters_is_refused() {
        for code in [
            "ABéC", // 5 bytes, 4 chars — 'é' occupies bytes 2–3, so 3 splits it
            "é☺",   // 5 bytes, 2 chars — '☺' occupies bytes 2–4
            "aéBC", // 5 bytes, 4 chars — byte 3 *is* a boundary; refused as a code
        ] {
            assert_eq!(
                code.len(),
                5,
                "{code:?} must be five bytes to test anything"
            );
            assert!(code.chars().count() < 5, "{code:?} must not be five chars");
            for cycle in [ImmCycle::Quarterly, ImmCycle::Monthly] {
                let outcome = imm_code_to_dates(code, cycle);
                assert!(outcome.is_err(), "{code:?} under {cycle:?}");
                // The refusal names what was passed, as every other one does.
                assert!(
                    outcome.unwrap_err().to_string().contains(code),
                    "the refusal must name {code:?}"
                );
            }
        }
        // The valid five-byte, five-character case still resolves, so the guard
        // rejects only what it is meant to.
        assert!(imm_code_to_dates("JUN27", ImmCycle::Quarterly).is_ok());
    }

    #[test]
    fn next_cds_imm_skips_to_upcoming_twentieth() {
        assert_eq!(next_cds_imm_date(d(2026, 4, 15)), d(2026, 6, 20));
        // On a CDS-IMM date: the next one, strictly after — and the prior one
        // strictly before; the crate's inclusive anchor keeps the date.
        assert_eq!(next_cds_imm_date(d(2026, 3, 20)), d(2026, 6, 20));
        assert_eq!(super::prior_cds_imm_date(d(2026, 3, 20)), d(2025, 12, 20));
        assert_eq!(
            super::cds_imm_date_on_or_after(d(2026, 3, 20)),
            d(2026, 3, 20)
        );
        assert_eq!(
            super::cds_imm_date_on_or_before(d(2026, 3, 20)),
            d(2026, 3, 20)
        );
        // After December's: rolls to next March.
        assert_eq!(next_cds_imm_date(d(2026, 12, 21)), d(2027, 3, 20));
    }

    #[test]
    fn next_semi_annual_roll_lands_on_march_or_september() {
        // Before the March roll → this March.
        assert_eq!(
            next_semi_annual_roll_date(d(2021, 3, 11)).unwrap(),
            d(2021, 3, 20)
        );
        // On the March roll → advances to September.
        assert_eq!(
            next_semi_annual_roll_date(d(2021, 3, 20)).unwrap(),
            d(2021, 9, 20)
        );
        // On the September roll → advances to next March.
        assert_eq!(
            next_semi_annual_roll_date(d(2021, 9, 20)).unwrap(),
            d(2022, 3, 20)
        );
        // After September → next March.
        assert_eq!(
            next_semi_annual_roll_date(d(2021, 11, 1)).unwrap(),
            d(2022, 3, 20)
        );
        // Between March and September (a quarterly IMM month) → September.
        assert_eq!(
            next_semi_annual_roll_date(d(2021, 6, 20)).unwrap(),
            d(2021, 9, 20)
        );
        // Before any roll in the year → March.
        assert_eq!(
            next_semi_annual_roll_date(d(2021, 1, 5)).unwrap(),
            d(2021, 3, 20)
        );
    }

    #[test]
    fn cds2015_maturity_follows_isda_semi_annual_roll() {
        // CDS2015: next_semi_annual_roll(trade) + tenor − 3M, landing on Jun/Dec.
        // Before the March roll → 20-Dec.
        assert_eq!(cds_years(d(2021, 3, 11), 5), d(2025, 12, 20));
        // On the March roll → 20-Jun.
        assert_eq!(cds_years(d(2021, 3, 20), 5), d(2026, 6, 20));
        // In the March/September half → 20-Jun.
        assert_eq!(cds_years(d(2020, 3, 25), 5), d(2025, 6, 20));
        // Traded on a quarterly CDS-IMM date that is not a semi-annual roll
        // (20-Jun → next semi-annual roll is 20-Sep → +5Y−3M = 20-Jun).
        assert_eq!(cds_years(d(2026, 6, 20), 5), d(2031, 6, 20));
        // Whole-year tenors always land on a 20-Jun or 20-Dec.
        let mat = cds_years(d(2026, 4, 15), 5);
        assert_eq!(mat, d(2031, 6, 20));
        assert_eq!(mat.day(), 20);
        assert!(matches!(mat.month(), 6 | 12));
    }
}
