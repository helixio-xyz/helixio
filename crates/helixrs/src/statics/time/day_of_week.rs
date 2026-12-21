//! Day-of-week primitive, and the weekday-in-month arithmetic the roll
//! families are written in.

use jiff::civil::{Date, Weekday};

use crate::core::vocabulary::impl_vocabulary;

/// A day of the week (FpML `DayOfWeekEnum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DayOfWeek {
    /// Monday.
    Monday,
    /// Tuesday.
    Tuesday,
    /// Wednesday.
    Wednesday,
    /// Thursday.
    Thursday,
    /// Friday.
    Friday,
    /// Saturday.
    Saturday,
    /// Sunday.
    Sunday,
}

// A day of the week is named by a caller wherever a weekday-in-month rule is
// written ("the third Wednesday"), so it carries the same string vocabulary
// every other convention enum does, and a rejection names the seven days.
impl_vocabulary! {
    DayOfWeek, "day of week";
    Monday    => "monday", ["mon"];
    Tuesday   => "tuesday", ["tue", "tues"];
    Wednesday => "wednesday", ["wed", "weds"];
    Thursday  => "thursday", ["thu", "thur", "thurs"];
    Friday    => "friday", ["fri"];
    Saturday  => "saturday", ["sat"];
    Sunday    => "sunday", ["sun"];
}

impl DayOfWeek {
    /// This day as a jiff [`Weekday`].
    #[must_use]
    pub fn weekday(self) -> Weekday {
        match self {
            DayOfWeek::Monday => Weekday::Monday,
            DayOfWeek::Tuesday => Weekday::Tuesday,
            DayOfWeek::Wednesday => Weekday::Wednesday,
            DayOfWeek::Thursday => Weekday::Thursday,
            DayOfWeek::Friday => Weekday::Friday,
            DayOfWeek::Saturday => Weekday::Saturday,
            DayOfWeek::Sunday => Weekday::Sunday,
        }
    }
}

/// The `n`th occurrence of `weekday` in `(year, month)`, counting from one.
///
/// `None` when the month does not contain an `n`th such day — every month holds
/// four of each weekday and some hold a fifth, so `nth_weekday(5, ..)` is a
/// question with a real negative answer rather than an error. `None` also
/// reports an `n` of zero or a `(year, month)` outside the Gregorian range.
///
/// This is the general form of the arithmetic the roll families are written in:
/// an IMM date is the third Wednesday of its cycle month, and an FRN roll the
/// third of the month. Callers wanting a *business* day should adjust the
/// result — this function is calendar-blind.
pub fn nth_weekday(n: u32, weekday: DayOfWeek, year: i32, month: u32) -> Option<Date> {
    Date::new(year.try_into().ok()?, month.try_into().ok()?, 1)
        .ok()?
        .nth_weekday_of_month(n.try_into().ok()?, weekday.weekday())
        .ok()
}

/// The first `weekday` on or after `date`. Returns `date` when it already falls
/// on that day. Calendar-blind: the result may be a holiday.
///
/// # Panics
/// If the requested weekday lies beyond the last representable date.
pub fn next_weekday(date: Date, weekday: DayOfWeek) -> Date {
    checked_next_weekday(date, weekday).expect("weekday outside the calendar")
}

/// First matching weekday on or after a date, if representable.
pub fn checked_next_weekday(date: Date, weekday: DayOfWeek) -> Option<Date> {
    let offset = weekday.weekday().since(date.weekday());
    date.checked_add(jiff::Span::new().days(offset)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nth occurrence resolves, and the fifth is a real negative answer
    /// where the month has only four.
    #[test]
    fn the_nth_weekday_resolves_and_refuses() {
        // June 2026 begins on a Monday, so its Wednesdays are the 3rd, 10th,
        // 17th and 24th — four of them, and no fifth.
        let june = |n| nth_weekday(n, DayOfWeek::Wednesday, 2026, 6);
        assert_eq!(june(1), Date::new(2026, 6, 3).ok());
        assert_eq!(june(3), Date::new(2026, 6, 17).ok());
        assert_eq!(june(4), Date::new(2026, 6, 24).ok());
        assert_eq!(june(5), None, "June 2026 has four Wednesdays, not five");
        // A month that does hold a fifth answers with it.
        assert_eq!(
            nth_weekday(5, DayOfWeek::Monday, 2026, 6),
            Date::new(2026, 6, 29).ok()
        );
        // Zero is not an occurrence.
        assert_eq!(nth_weekday(0, DayOfWeek::Monday, 2026, 6), None);
    }

    /// Every month holds four or five of each weekday, the nth is that weekday,
    /// and it stays inside the month.
    #[test]
    fn every_month_holds_four_or_five_of_each_weekday() {
        for year in [2026, 2028] {
            for month in 1..=12u32 {
                for day in [
                    DayOfWeek::Monday,
                    DayOfWeek::Tuesday,
                    DayOfWeek::Wednesday,
                    DayOfWeek::Thursday,
                    DayOfWeek::Friday,
                    DayOfWeek::Saturday,
                    DayOfWeek::Sunday,
                ] {
                    let found: Vec<_> = (1..=6)
                        .filter_map(|n| nth_weekday(n, day, year, month))
                        .collect();
                    assert!(
                        found.len() == 4 || found.len() == 5,
                        "{year}-{month} {day:?}: {} occurrences",
                        found.len()
                    );
                    for date in found {
                        assert_eq!(date.weekday(), day.weekday());
                        assert_eq!(u32::from(date.month().unsigned_abs()), month);
                        assert_eq!(i32::from(date.year()), year);
                    }
                }
            }
        }
    }

    /// `next_weekday` returns the date itself when it already falls on the day,
    /// and otherwise the first later one — never more than six days out.
    #[test]
    fn the_next_weekday_is_on_or_after_the_date() {
        let monday = Date::new(2026, 6, 1).unwrap();
        assert_eq!(next_weekday(monday, DayOfWeek::Monday), monday);
        for offset in 0..21 {
            let from = monday + jiff::Span::new().days(offset);
            for day in [DayOfWeek::Wednesday, DayOfWeek::Sunday, DayOfWeek::Friday] {
                let hit = next_weekday(from, day);
                assert!(hit >= from);
                assert!(i64::from((hit - from).get_days()) <= 6);
                assert_eq!(hit.weekday(), day.weekday());
            }
        }
    }

    /// A day of the week is namable by string, and a rejection names the seven.
    #[test]
    fn day_names_parse_and_round_trip() {
        assert_eq!(
            "Wednesday".parse::<DayOfWeek>().unwrap(),
            DayOfWeek::Wednesday
        );
        assert_eq!("wed".parse::<DayOfWeek>().unwrap(), DayOfWeek::Wednesday);
        assert_eq!(
            "WEDNESDAY".parse::<DayOfWeek>().unwrap(),
            DayOfWeek::Wednesday
        );
        for day in [
            DayOfWeek::Monday,
            DayOfWeek::Tuesday,
            DayOfWeek::Wednesday,
            DayOfWeek::Thursday,
            DayOfWeek::Friday,
            DayOfWeek::Saturday,
            DayOfWeek::Sunday,
        ] {
            assert_eq!(day.code().parse::<DayOfWeek>().unwrap(), day);
        }
        // The rejection names the accepted set: the seven canonical spellings
        // and the abbreviations, so a caller reads back a word they can use.
        let err = "Wodensday".parse::<DayOfWeek>().unwrap_err();
        let accepted = err.accepted();
        for name in [
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
        ] {
            assert!(accepted.contains(&name), "{name} missing from {accepted:?}");
        }
        for spelling in accepted {
            assert!(
                spelling.parse::<DayOfWeek>().is_ok(),
                "{spelling} is advertised and refused"
            );
        }
    }
}
