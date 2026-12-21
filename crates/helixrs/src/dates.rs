//! Day numbers shared by curve lookups, stored dates and Python.
use jiff::civil::Date;

const EPOCH: Date = Date::constant(1, 1, 1);

/// Gregorian ordinal of Jiff’s last civil date (9999-12-31).
pub(crate) const MAX_ORDINAL: i32 = 3_652_059;

/// Gregorian ordinal, with 1 representing 0001-01-01 as in Python.
#[inline]
pub fn ordinal(date: Date) -> i32 {
    (date - EPOCH).get_days() + 1
}

/// Decode a stored ordinal, rejecting dates outside Jiff's civil range.
pub fn from_ordinal(day: i32) -> Option<Date> {
    EPOCH
        .checked_add(jiff::Span::new().try_days(i64::from(day) - 1).ok()?)
        .ok()
}

/// Validate a date supplied as wide integer components before narrowing for Jiff.
pub fn from_ymd(year: i32, month: u32, day: u32) -> Option<Date> {
    Date::new(
        year.try_into().ok()?,
        month.try_into().ok()?,
        day.try_into().ok()?,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinals_match_python_and_preserve_signed_stored_days() {
        for (date, day) in [
            (Date::constant(0, 12, 31), 0),
            (Date::constant(1, 1, 1), 1),
            (Date::constant(1970, 1, 1), 719_163),
            (Date::constant(2000, 2, 29), 730_179),
            (Date::MAX, MAX_ORDINAL),
        ] {
            assert_eq!(ordinal(date), day);
            assert_eq!(from_ordinal(day), Some(date));
        }
        assert_eq!(from_ordinal(ordinal(Date::MIN)), Some(Date::MIN));
        for invalid in [
            i32::MIN,
            ordinal(Date::MIN) - 1,
            ordinal(Date::MAX) + 1,
            i32::MAX,
        ] {
            assert_eq!(from_ordinal(invalid), None);
        }
    }

    #[test]
    fn components_are_validated_before_narrowing() {
        assert_eq!(from_ymd(65_537, 1, 1), None);
        assert_eq!(from_ymd(2024, 257, 1), None);
        assert_eq!(from_ymd(2024, 1, 257), None);
        assert_eq!(from_ymd(1900, 2, 29), None);
    }
}
