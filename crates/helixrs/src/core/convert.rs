//! Exact numeric conversions for calendar quantities.
//!
//! Jiff's civil dates differ by an `i32` number of days, which converts
//! exactly with `f64::from`. Business-day counts and indices use wider
//! integer types. Their bounds are documented alongside each conversion.

/// Converts a whole-day count to `f64`.
///
/// Exact. `jiff`'s representable date range spans roughly ±9,999 years, so
/// a day count is bounded by about `7.4e6` — nine orders of magnitude inside
/// `f64`'s exact-integer range of `2^53`. No day count arising from two
/// representable dates can lose precision here.
#[inline]
#[allow(
    clippy::cast_precision_loss,
    reason = "bounded by jiff's date range; see the doc comment"
)]
pub(crate) fn days_to_f64(days: i64) -> f64 {
    days as f64
}

/// Converts a non-negative day count to `u32`, for indexing a per-day table.
///
/// # Panics
///
/// Panics if `days` is negative or exceeds `u32::MAX`. Callers index a
/// calendar's own day table, whose span they constructed, so either condition
/// means the index was derived from a date outside that calendar — a bug, not a
/// recoverable input error.
#[inline]
pub(crate) fn days_to_index(days: i64) -> u32 {
    u32::try_from(days).expect("day offset lies inside the calendar's own span")
}

/// A count of periods as a float — a fixed leg has tens of periods, never
/// more than a mantissa holds, so the widening is exact.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn count_to_f64(count: usize) -> f64 {
    count as f64
}

/// Converts a count of elements to `i64`.
///
/// Exact for every caller here: each counts the set days of a seven-element
/// week mask, so the count is `0..=7`.
///
/// # Panics
///
/// Panics if the count exceeds `i64::MAX`, which no fixed-size mask can reach.
#[inline]
pub(crate) fn count_to_i64(count: usize) -> i64 {
    i64::try_from(count).expect("a fixed-size mask counts far inside i64")
}

/// Converts a non-negative weekday offset to an index into a week mask.
///
/// # Panics
///
/// Panics if `offset` is negative. Callers reduce modulo seven first, so the
/// value is `0..=6`.
#[inline]
pub(crate) fn week_index(offset: i64) -> usize {
    usize::try_from(offset).expect("a weekday offset is reduced modulo seven before indexing")
}

#[cfg(test)]
mod tests {
    use super::days_to_f64;
    use jiff::civil::Date;

    // The bound the doc comments claim: the extreme representable dates produce
    // a day count that round-trips through `f64` exactly.
    #[test]
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "the point of the test is that this round trip is exact"
    )]
    fn extreme_day_count_converts_exactly() {
        let lo = Date::MIN;
        let hi = Date::MAX;
        let days = i64::from((hi - lo).get_days());
        let as_f = days_to_f64(days);
        assert_eq!(as_f, days as f64);
        // Exactly representable: the round trip is lossless.
        assert_eq!(as_f as i64, days);
        assert!(as_f.abs() < 9_007_199_254_740_992.0, "inside 2^53");
    }
}
