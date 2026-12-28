//! `DataCalendar` — the single data-backed [`Calendar`] implementation.
//!
//! A jurisdiction calendar is a precomputed set of holiday dates plus a weekend
//! mask. All rule logic (Easter, nth-weekday, observed-holiday shifting) lives in
//! the offline generator; at runtime a business-day test is one bit probe into a
//! day-number-indexed grid built once at construction ([`BusinessDayGrid`]), and
//! a business-day count is an O(1) prefix-sum subtraction.
//!
//! Dates outside the generated horizon carry no holiday data, so the calendar
//! degrades to weekend-only behaviour past the horizon — no error path. The grid
//! is built over the fixed generated horizon (2000–2198) widened to cover any
//! explicitly supplied holiday outside it, so every listed holiday is always
//! inside the grid and the out-of-grid fallback is exactly the weekend mask.

use std::collections::HashSet;

use jiff::civil::Date;

use super::Calendar;
use crate::core::convert::{count_to_i64, days_to_index, week_index};

/// First day of the generated holiday horizon.
///
/// `pub(crate)` so a caller reading a calendar's holidays back out (see
/// `super::amended`) bounds the read by the same horizon the grid is built over,
/// rather than restating the dates and drifting from them.
pub(crate) fn horizon_start() -> Date {
    Date::new(2000, 1, 1).expect("valid horizon start")
}

/// Last day of the generated holiday horizon (inclusive). `pub(crate)` for the
/// same reason as [`horizon_start`].
pub(crate) fn horizon_end() -> Date {
    Date::new(2198, 12, 31).expect("valid horizon end")
}

/// Day-number-indexed business-day classification over a fixed date horizon:
/// a bitset (one bit per day, set ⇔ business day) plus a per-word prefix sum
/// making "business days in `[0, i)`" a lookup-and-popcount. Immutable after
/// construction; ~4.6 KB of bits plus ~2.3 KB of prefix per century calendar.
#[derive(Clone, Debug)]
pub(crate) struct BusinessDayGrid {
    start: Date,
    /// Number of days covered, starting at `start`.
    days: u32,
    /// Bit `i` (word `i / 64`, bit `i % 64`) set ⇔ day `i` is a business day.
    business: Vec<u64>,
    /// `prefix[w]` = number of business days in words `[0, w)`.
    prefix: Vec<u32>,
}

impl BusinessDayGrid {
    /// Builds the grid for `[start, start + days)` from a per-day classifier.
    pub(crate) fn build(start: Date, days: u32, mut is_business: impl FnMut(Date) -> bool) -> Self {
        let words = (days as usize).div_ceil(64);
        let mut business = vec![0u64; words];
        let mut d = start;
        for i in 0..days {
            if is_business(d) {
                business[(i / 64) as usize] |= 1u64 << (i % 64);
            }
            d = d.tomorrow().expect("horizon within date range");
        }
        let mut prefix = Vec::with_capacity(words + 1);
        let mut acc = 0u32;
        prefix.push(0);
        for w in &business {
            acc += w.count_ones();
            prefix.push(acc);
        }
        BusinessDayGrid {
            start,
            days,
            business,
            prefix,
        }
    }

    /// Number of days covered.
    pub(crate) fn days(&self) -> u32 {
        self.days
    }

    /// The grid's first covered day.
    pub(crate) fn start(&self) -> Date {
        self.start
    }

    /// The first day *after* the covered horizon.
    pub(crate) fn end_exclusive(&self) -> Date {
        self.start + jiff::Span::new().days(self.days)
    }

    /// The day index of `date`, or `None` outside the horizon.
    pub(crate) fn day_index(&self, date: Date) -> Option<u32> {
        let offset = i64::from(crate::dates::ordinal(date) - crate::dates::ordinal(self.start));
        if (0..i64::from(self.days)).contains(&offset) {
            Some(days_to_index(offset))
        } else {
            None
        }
    }

    /// Whether day `idx` (in range) is a business day.
    pub(crate) fn is_business(&self, idx: u32) -> bool {
        self.business[(idx / 64) as usize] & (1u64 << (idx % 64)) != 0
    }

    /// Number of business days among days `[0, idx)`; `idx` may equal `days`.
    pub(crate) fn rank(&self, idx: u32) -> i64 {
        let w = (idx / 64) as usize;
        let b = idx % 64;
        let partial = if b == 0 {
            0
        } else {
            (self.business[w] & ((1u64 << b) - 1)).count_ones()
        };
        i64::from(self.prefix[w]) + i64::from(partial)
    }

    /// Number of business days in the half-open date range `[from, to)`
    /// intersected with the horizon (`from <= to`).
    pub(crate) fn count_in_horizon(&self, from: Date, to: Date) -> i64 {
        let lo = from.clamp(self.start, self.end_exclusive());
        let hi = to.clamp(self.start, self.end_exclusive());
        if lo >= hi {
            return 0;
        }
        let lo_idx = days_to_index(i64::from((lo - self.start).get_days()));
        let hi_idx = days_to_index(i64::from((hi - self.start).get_days()));
        self.rank(hi_idx) - self.rank(lo_idx)
    }
}

/// Open (non-weekend) days by `weekmask` alone in the half-open date range
/// `[from, to)` (`from <= to`), in O(1): whole weeks contribute the mask's open
/// count, the remainder walks at most six weekdays.
pub(crate) fn weekmask_open_days(from: Date, to: Date, weekmask: [bool; 7]) -> i64 {
    let n = i64::from((to - from).get_days());
    if n <= 0 {
        return 0;
    }
    let open_per_week = count_to_i64(weekmask.iter().filter(|closed| !**closed).count());
    let mut count = (n / 7) * open_per_week;
    let wd0 = i64::from(from.weekday().to_monday_zero_offset());
    for k in 0..(n % 7) {
        if !weekmask[week_index((wd0 + k) % 7)] {
            count += 1;
        }
    }
    count
}

/// A [`Calendar`] backed by a precomputed business-day grid and a weekend mask.
#[derive(Clone, Debug)]
pub struct DataCalendar {
    name: std::borrow::Cow<'static, str>,
    /// Indexed by `Weekday::to_monday_zero_offset()` (Mon=0 .. Sun=6).
    weekmask: [bool; 7],
    grid: BusinessDayGrid,
}

impl DataCalendar {
    /// Builds a calendar from an explicit holiday set and weekend mask. The
    /// name accepts both static strs (generated tables) and owned strings
    /// (calendars built from caller-supplied holiday lists).
    #[allow(
        clippy::needless_pass_by_value,
        reason = "a constructor takes its holidays: every caller builds the set \
                  for this call and has no use for it afterwards, and a reference \
                  would make each one bind a temporary first"
    )]
    pub fn new(
        name: impl Into<std::borrow::Cow<'static, str>>,
        holidays: HashSet<Date>,
        weekmask: [bool; 7],
    ) -> Self {
        let name = name.into();
        // Widen the fixed horizon to cover every supplied holiday, so a listed
        // date is never silently dropped by the grid bounds.
        let mut start = horizon_start();
        let mut last = horizon_end();
        for h in &holidays {
            start = start.min(*h);
            last = last.max(*h);
        }
        let days = days_to_index(i64::from((last - start).get_days()) + 1);
        let grid = BusinessDayGrid::build(start, days, |d| {
            !weekmask[usize::from(d.weekday().to_monday_zero_offset().unsigned_abs())]
                && !holidays.contains(&d)
        });
        DataCalendar {
            name,
            weekmask,
            grid,
        }
    }

    /// Builds a calendar from a generated table: `YYYYMMDD` dates plus a
    /// weekend mask. Panics only if the generated data is malformed, which is a
    /// build-time invariant, not a runtime input.
    pub(crate) fn from_table(name: &'static str, dates: &[u32], weekmask: [bool; 7]) -> Self {
        let holidays: HashSet<Date> = dates
            .iter()
            .map(|&n| {
                let year = i32::try_from(n / 10_000).expect("generated holiday year fits i32");
                crate::dates::from_ymd(year, n / 100 % 100, n % 100)
                    .expect("generated holiday date is valid")
            })
            .collect();
        DataCalendar::new(name, holidays, weekmask)
    }

    /// Business days in the half-open range `[from, to)` (`from <= to`), O(1):
    /// the in-horizon part is a prefix-sum subtraction and any out-of-horizon
    /// spill uses the weekend-only closed form (the documented degradation).
    fn count_half_open(&self, from: Date, to: Date) -> i64 {
        let h0 = self.grid.start();
        let h1 = self.grid.end_exclusive();
        let mut count = self.grid.count_in_horizon(from, to);
        if from < h0 {
            count += weekmask_open_days(from, to.min(h0), self.weekmask);
        }
        if to > h1 {
            count += weekmask_open_days(from.max(h1), to, self.weekmask);
        }
        count
    }

    /// Forward-ordered (`from < to`) count with endpoint-inclusion flags,
    /// expressed off the half-open O(1) count.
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

impl Calendar for DataCalendar {
    fn name(&self) -> &str {
        &self.name
    }

    #[cfg(feature = "serde")]
    fn persisted(&self) -> crate::persist::SavedCalendar {
        if let Some(named) = crate::persist::SavedCalendar::by_name(self) {
            return named;
        }
        let holidays = (0..)
            .map_while(|i| {
                self.grid
                    .start()
                    .checked_add(jiff::Span::new().try_days(i).ok()?)
                    .ok()
            })
            .take_while(|d| *d < self.grid.end_exclusive())
            .filter(|d| self.is_holiday(*d))
            .collect();
        crate::persist::SavedCalendar::Listed {
            name: self.name.to_string(),
            weekmask: self.weekmask,
            holidays,
        }
    }

    fn is_weekend(&self, date: Date) -> bool {
        self.weekmask[usize::from(date.weekday().to_monday_zero_offset().unsigned_abs())]
    }

    fn is_holiday(&self, date: Date) -> bool {
        // Listed-only, per the trait: a closure beyond the weekend. Inside the
        // horizon the negated business bit covers weekends too, so the weekend
        // has to be taken back out; outside it there is no holiday data at all,
        // so there is no listed closure to report. The business-day answer past
        // the horizon still degrades to the weekend mask -- that is
        // `is_business_day`'s documented fallback and is unaffected.
        match self.grid.day_index(date) {
            Some(idx) => !self.grid.is_business(idx) && !self.is_weekend(date),
            None => false,
        }
    }

    /// The trait's walk, reading one running day index inside the horizon
    /// instead of deriving it again for each day.
    fn next_business_day(&self, date: Date) -> Date {
        let mut d = date;
        if let Some(from) = self.grid.day_index(date) {
            for idx in from..self.grid.days() {
                if self.grid.is_business(idx) {
                    return d;
                }
                d = d
                    .tomorrow()
                    .expect("date overflow advancing to business day");
            }
        }
        while !self.is_business_day(d) {
            d = d
                .tomorrow()
                .expect("date overflow advancing to business day");
        }
        d
    }

    fn is_business_day(&self, date: Date) -> bool {
        match self.grid.day_index(date) {
            Some(idx) => self.grid.is_business(idx),
            None => !self.is_weekend(date),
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

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    fn sample() -> DataCalendar {
        // Sat/Sun weekend, one listed holiday.
        let mut h = HashSet::new();
        h.insert(d(2026, 1, 1));
        DataCalendar::new("TEST", h, [false, false, false, false, false, true, true])
    }

    #[test]
    fn non_default_weekmask_closes_friday_saturday() {
        // Fri+Sat weekend (Mon=0..Sun=6 → indices 4,5), Sunday open.
        let cal = DataCalendar::new(
            "FRISAT",
            HashSet::new(),
            [false, false, false, false, true, true, false],
        );
        assert!(!cal.is_business_day(d(2026, 1, 2))); // Friday closed
        assert!(!cal.is_business_day(d(2026, 1, 3))); // Saturday closed
        assert!(cal.is_business_day(d(2026, 1, 4))); // Sunday open
    }

    #[test]
    fn holiday_outside_fixed_horizon_still_listed() {
        // `new` accepts arbitrary dates; the grid widens to cover them, so a
        // listed holiday before 2000 or after 2198 is still a closure.
        let mut h = HashSet::new();
        h.insert(d(1999, 12, 31)); // Friday, before the fixed horizon
        h.insert(d(2199, 1, 3)); // Thursday, after the fixed horizon
        let cal = DataCalendar::new("WIDE", h, [false, false, false, false, false, true, true]);
        assert!(cal.is_holiday(d(1999, 12, 31)));
        assert!(!cal.is_business_day(d(1999, 12, 31)));
        assert!(cal.is_holiday(d(2199, 1, 3)));
        assert!(!cal.is_business_day(d(2199, 1, 3)));
    }

    /// Reference classification: `HashSet` + weekmask logic, independent of the grid.
    fn reference_is_business_day(
        holidays: &HashSet<Date>,
        weekmask: [bool; 7],
        date: Date,
    ) -> bool {
        let weekend = weekmask[usize::from(date.weekday().to_monday_zero_offset().unsigned_abs())];
        !(weekend || holidays.contains(&date))
    }

    #[test]
    fn grid_matches_hashset_classification_across_and_beyond_horizon() {
        // A pseudo-random holiday scatter across the horizon (deterministic LCG),
        // classified by the grid and a reference HashSet, probing the full
        // horizon plus a margin beyond both edges.
        let mut state = 0x9E3779B97F4A7C15_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state >> 33
        };
        let weekmask = [false, false, false, false, false, true, true];
        let start = d(2000, 1, 1);
        let horizon_days = i64::from((horizon_end() - start).get_days()) + 1;
        let mut holidays = HashSet::new();
        for _ in 0..1200 {
            let offset = next() % u64::try_from(horizon_days).unwrap();
            holidays.insert(start + jiff::Span::new().days(i64::try_from(offset).unwrap()));
        }
        let cal = DataCalendar::new("PROP", holidays.clone(), weekmask);
        // Sweep a margin before the horizon, the horizon itself, and beyond.
        let mut day = d(1999, 11, 1);
        let stop = d(2199, 3, 1);
        while day < stop {
            // Outside the horizon the reference degrades to weekend-only (its
            // holiday set has no entries there), which is the same expression.
            assert_eq!(
                cal.is_business_day(day),
                reference_is_business_day(&holidays, weekmask, day),
                "{day}"
            );
            // Listed-only: a holiday is a closure *beyond the weekend*, so a
            // listed date that falls on a weekend is not one -- the weekend
            // already closed it and the listing adds nothing observable. This
            // matches `JointCalendar::is_holiday` and `holidays` with
            // weekends excluded, both of which are `!business && !weekend`.
            // The assertion above guards the pricing path, which does not
            // depend on this reading.
            let weekend =
                weekmask[usize::from(day.weekday().to_monday_zero_offset().unsigned_abs())];
            assert_eq!(
                cal.is_holiday(day),
                holidays.contains(&day) && !weekend,
                "{day}"
            );
            day = day.tomorrow().unwrap();
        }
    }

    /// Day-stepping reference for `business_days_between_inc`.
    fn reference_between_inc(
        cal: &DataCalendar,
        from: Date,
        to: Date,
        include_first: bool,
        include_last: bool,
    ) -> i64 {
        use std::cmp::Ordering;
        match from.cmp(&to) {
            Ordering::Equal => {
                i64::from(include_first && include_last && cal.is_business_day(from))
            }
            Ordering::Greater => -reference_between_inc(cal, to, from, include_last, include_first),
            Ordering::Less => {
                let mut res = i64::from(include_last && cal.is_business_day(to));
                let mut day = if include_first {
                    from
                } else {
                    from.tomorrow().unwrap()
                };
                while day < to {
                    res += i64::from(cal.is_business_day(day));
                    day = day.tomorrow().unwrap();
                }
                res
            }
        }
    }

    #[test]
    fn prefix_sum_count_matches_day_stepping() {
        let cal = sample();
        let mut state = 0xDEADBEEFCAFEF00D_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state >> 33
        };
        // Random date pairs, including pairs straddling the horizon edges and
        // reversed/equal pairs; anchor set includes the exact edges.
        let anchors = [
            d(1999, 12, 15),
            d(2000, 1, 1),
            d(2000, 1, 2),
            d(2026, 1, 1),
            d(2198, 12, 30),
            d(2198, 12, 31),
            d(2199, 1, 15),
        ];
        let mut dates: Vec<Date> = anchors.to_vec();
        for _ in 0..40 {
            let offset = next() % 40000; // ~1990..2105 span
            dates.push(d(1996, 1, 1) + jiff::Span::new().days(i64::try_from(offset).unwrap()));
        }
        for &a in &dates {
            for &b in &dates {
                assert_eq!(
                    cal.business_days_between(a, b),
                    if a >= b {
                        0
                    } else {
                        reference_between_inc(&cal, a, b, true, false)
                    },
                    "between {a} {b}"
                );
                for include_first in [false, true] {
                    for include_last in [false, true] {
                        assert_eq!(
                            cal.business_days_between_inc(a, b, include_first, include_last),
                            reference_between_inc(&cal, a, b, include_first, include_last),
                            "inc {a} {b} {include_first} {include_last}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn weekmask_open_days_matches_iteration() {
        let masks = [
            [false, false, false, false, false, true, true], // Sat/Sun
            [false, false, false, false, true, true, false], // Fri/Sat
            [false; 7],                                      // no weekend
        ];
        for mask in &masks {
            let base = d(2026, 3, 1);
            for start_off in 0..7u64 {
                let from = base + jiff::Span::new().days(i64::try_from(start_off).unwrap());
                for len in 0..30u64 {
                    let to = from + jiff::Span::new().days(i64::try_from(len).unwrap());
                    let mut expected = 0;
                    let mut day = from;
                    while day < to {
                        if !mask[usize::from(day.weekday().to_monday_zero_offset().unsigned_abs())]
                        {
                            expected += 1;
                        }
                        day = day.tomorrow().unwrap();
                    }
                    assert_eq!(weekmask_open_days(from, to, *mask), expected);
                }
            }
        }
    }
}
