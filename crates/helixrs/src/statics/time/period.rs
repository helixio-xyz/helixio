//! Tenor periods — a signed multiplier paired with a time unit.
//!
//! `Period` is the duration value type used to express tenors (`"3M"`, `"1Y"`)
//! and to advance dates. It is pure data; advancing a calendar date by a period
//! lives in `statics::calendars` / `statics::schedules`.
//!
//! ## Algebra
//!
//! Periods support [`Add`]/[`Sub`] within a *unit family* — Month/Year, or
//! Week/Day — returning a normalized result; combining across families (or with
//! `Term`) is an error. [`Period::normalize`] coarsens to the largest exact unit
//! (`12M → 1Y`, `7D → 1W`). Equality and hashing are *semantic*: `12M == 1Y` and
//! `7D == 1W`, and equal tenors hash equally. Ordering ([`PartialOrd`]) uses day
//! bounds and is `None` when undecidable (e.g. `1M` vs `30D`).

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Add, Sub};
use std::str::FromStr;

use crate::core::vocabulary::VocabularyParseError;

/// Time unit of a [`Period`] (FpML `PeriodEnum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PeriodUnit {
    /// Calendar day (`D`).
    Day,
    /// Week (`W`).
    Week,
    /// Month (`M`).
    Month,
    /// Year (`Y`).
    Year,
    /// The whole term as a single period (`T`).
    Term,
}

impl PeriodUnit {
    /// The single-character code for this unit.
    pub fn code(self) -> char {
        match self {
            PeriodUnit::Day => 'D',
            PeriodUnit::Week => 'W',
            PeriodUnit::Month => 'M',
            PeriodUnit::Year => 'Y',
            PeriodUnit::Term => 'T',
        }
    }
}

crate::core::vocabulary::impl_code_vocabulary! {
    PeriodUnit, "period unit";
    Day   => "D", ["day", "days"];
    Week  => "W", ["week", "weeks"];
    Month => "M", ["month", "months"];
    Year  => "Y", ["year", "years"];
    Term  => "T", ["term"];
}

/// A tenor: an integer multiplier and a [`PeriodUnit`] unit.
///
/// Equality, hashing, and ordering are *semantic* (see the module docs), so this
/// type deliberately does **not** derive `PartialEq`/`Eq`/`Hash`/`Ord`. Compare
/// `multiplier` and `unit` directly if you need structural equality.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Period {
    /// The multiplier (may be negative to express a backward tenor).
    pub multiplier: i32,
    /// The time unit.
    pub unit: PeriodUnit,
}

impl Period {
    /// A tenor from its spelling, in any case: `Period::parse("3m")` is `3M`.
    /// The named form of `spelling.parse::<Period>()`.
    ///
    /// # Errors
    ///
    /// A spelling that is not one tenor, naming the form a tenor takes.
    pub fn parse(spelling: &str) -> Result<Self, VocabularyParseError> {
        spelling.parse()
    }

    /// Constructs a period from a multiplier and unit.
    pub fn new(multiplier: i32, unit: PeriodUnit) -> Self {
        Period { multiplier, unit }
    }

    /// Length in whole months for `Month`/`Year` tenors. Returns `None` for
    /// `Day`/`Week`/`Term`, which have no exact month equivalent.
    pub fn in_months(self) -> Option<i32> {
        match self.unit {
            PeriodUnit::Month => Some(self.multiplier),
            PeriodUnit::Year => Some(self.multiplier * 12),
            _ => None,
        }
    }

    /// Length in whole days for `Day`/`Week` tenors. Returns `None` for
    /// `Month`/`Year`/`Term`, which have no exact day equivalent.
    pub fn in_days(self) -> Option<i32> {
        match self.unit {
            PeriodUnit::Day => Some(self.multiplier),
            PeriodUnit::Week => Some(self.multiplier * 7),
            _ => None,
        }
    }

    /// Re-expresses the tenor in the largest unit that represents it exactly,
    /// without changing its meaning. Months that are an exact multiple of 12
    /// become Years; days that are an exact multiple of 7 become Weeks; any
    /// zero-length tenor becomes `0D`; `Term` is returned unchanged.
    pub fn normalize(self) -> Period {
        if self.multiplier == 0 {
            return Period::new(0, PeriodUnit::Day);
        }
        match self.unit {
            PeriodUnit::Month if self.multiplier % 12 == 0 => {
                Period::new(self.multiplier / 12, PeriodUnit::Year)
            }
            PeriodUnit::Day if self.multiplier % 7 == 0 => {
                Period::new(self.multiplier / 7, PeriodUnit::Week)
            }
            _ => self,
        }
    }

    /// The order of two tenors by duration, or [`PeriodError::Unordered`]
    /// where [`PartialOrd`] has none — the refusal a caller that must order
    /// them reports.
    ///
    /// # Errors
    /// [`PeriodError::Unordered`] for overlapping day spans or a `Term`.
    pub fn compare(self, other: Period) -> Result<Ordering, PeriodError> {
        self.partial_cmp(&other).ok_or(PeriodError::Unordered {
            left: self,
            right: other,
        })
    }

    /// Inclusive `[min, max]` span in days, or `None` for `Term` (unbounded).
    /// Months span 28–31 days and years 365–366; `Day`/`Week` are exact. For a
    /// negative multiplier the bounds are negated and reordered so `min <= max`.
    fn day_bounds(self) -> Option<(i64, i64)> {
        let (lo, hi) = match self.unit {
            PeriodUnit::Day => (1, 1),
            PeriodUnit::Week => (7, 7),
            PeriodUnit::Month => (28, 31),
            PeriodUnit::Year => (365, 366),
            PeriodUnit::Term => return None,
        };
        let m = i64::from(self.multiplier);
        if m >= 0 {
            Some((lo * m, hi * m))
        } else {
            Some((hi * m, lo * m))
        }
    }

    /// The canonical `(multiplier, unit-code)` key used for semantic equality
    /// and hashing — two tenors share a key iff they denote the same duration.
    fn key(self) -> (i32, char) {
        let n = self.normalize();
        (n.multiplier, n.unit.code())
    }

    /// Combines two periods (`sign` is `+1` for add, `-1` for subtract). Closed
    /// within the Month/Year and Week/Day families; cross-family or `Term`
    /// operands yield [`PeriodError::IncompatibleUnits`]. The result is
    /// normalized.
    fn combine(self, other: Period, sign: i32) -> Result<Period, PeriodError> {
        if let (Some(a), Some(b)) = (self.in_months(), other.in_months()) {
            Ok(Period::new(a + sign * b, PeriodUnit::Month).normalize())
        } else if let (Some(a), Some(b)) = (self.in_days(), other.in_days()) {
            Ok(Period::new(a + sign * b, PeriodUnit::Day).normalize())
        } else {
            Err(PeriodError::IncompatibleUnits {
                left: self,
                right: other,
            })
        }
    }
}

impl fmt::Display for Period {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.multiplier, self.unit.code())
    }
}

// --- Semantic equality / hashing / ordering --------------------------------

impl PartialEq for Period {
    /// Two tenors are equal when they denote the same duration, regardless of
    /// the unit they are written in (`12M == 1Y`, `7D == 1W`). Never panics.
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Period {}

impl Hash for Period {
    /// Hashes the canonical form, so equal tenors hash equally.
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl PartialOrd for Period {
    /// Orders by duration using day bounds. Returns `None` when the comparison
    /// is undecidable — the day-bound ranges overlap without being equal (e.g.
    /// `1M` vs `30D`), or either operand is `Term`.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        if self.eq(other) {
            return Some(Ordering::Equal);
        }
        let (amin, amax) = self.day_bounds()?;
        let (bmin, bmax) = other.day_bounds()?;
        if amax < bmin {
            Some(Ordering::Less)
        } else if amin > bmax {
            Some(Ordering::Greater)
        } else {
            None
        }
    }
}

impl Add for Period {
    type Output = Result<Period, PeriodError>;
    fn add(self, rhs: Period) -> Self::Output {
        self.combine(rhs, 1)
    }
}

impl Sub for Period {
    type Output = Result<Period, PeriodError>;
    fn sub(self, rhs: Period) -> Self::Output {
        self.combine(rhs, -1)
    }
}

// --- Errors ----------------------------------------------------------------

/// Error combining or ordering two [`Period`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PeriodError {
    /// The operands belong to different unit families (e.g. Month and Day), or
    /// one is `Term`, so the result has no well-defined unit.
    IncompatibleUnits {
        /// The left-hand operand.
        left: Period,
        /// The right-hand operand.
        right: Period,
    },
    /// The two tenors have no order: their day spans overlap without being
    /// equal (`1M` against `30D`), or one is `Term`.
    Unordered {
        /// The left-hand operand.
        left: Period,
        /// The right-hand operand.
        right: Period,
    },
}

impl fmt::Display for PeriodError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PeriodError::IncompatibleUnits { left, right } => {
                write!(
                    f,
                    "cannot combine periods {left} and {right}: incompatible units"
                )
            }
            PeriodError::Unordered { left, right } => write!(
                f,
                "periods {left} and {right} have no order: a month is 28 to 31 days and a \
                 year 365 or 366, so neither is surely the longer"
            ),
        }
    }
}

impl std::error::Error for PeriodError {}

/// The shape a tenor code must have, named on rejection.
///
/// Open on the multiplier — any integer is a period — so there is no set to
/// enumerate; what a caller gets wrong is the unit letter or the order.
const PERIOD_FORM: &str = "a count followed by a unit letter D, W, M, Y or T, such as 3M or -1Y, or descending segments of one family such as 1Y3M or 2W3D, spanning at most 200 years";

impl TryFrom<&str> for Period {
    type Error = VocabularyParseError;

    /// As `str::parse`: `Period::try_from("3M")`.
    fn try_from(spelling: &str) -> Result<Self, Self::Error> {
        spelling.parse()
    }
}

impl FromStr for Period {
    type Err = VocabularyParseError;

    /// Parses a compact tenor such as `"3M"`, `"-1Y"`, `"2W"`, `"7D"`, or `"1T"`,
    /// or a compound one in descending units: `"1Y3M"` is
    /// `15M` and `"2W3D"` is `17D`, a leading sign applying to the whole.
    /// Months and days do not combine into one period, so a spelling mixing
    /// the two families is refused, as is a repeated or ascending unit.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let refuse = || VocabularyParseError::of_form("period", s, PERIOD_FORM);
        let mut segments: Vec<&str> = Vec::new();
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if c.is_ascii_alphabetic() {
                segments.push(&s[start..=i]);
                start = i + 1;
            }
        }
        if segments.len() < 2 || start != s.len() {
            return single_period(s);
        }
        let negative = s.starts_with('-');
        let (mut total, mut family_months, mut last_rank) = (0i32, None, u8::MAX);
        for (k, seg) in segments.iter().enumerate() {
            // Only the first segment carries the sign; the rest are counts.
            let body = if k == 0 {
                seg.trim_start_matches('-')
            } else {
                seg
            };
            if !body.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(refuse());
            }
            let p = single_period(body).map_err(|_| refuse())?;
            let (months, rank, per) = match p.unit {
                PeriodUnit::Year => (true, 3, 12),
                PeriodUnit::Month => (true, 2, 1),
                PeriodUnit::Week => (false, 1, 7),
                PeriodUnit::Day => (false, 0, 1),
                PeriodUnit::Term => return Err(refuse()),
            };
            if family_months.is_some_and(|f| f != months) || rank >= last_rank {
                return Err(refuse());
            }
            family_months = Some(months);
            last_rank = rank;
            total += p.multiplier * per;
        }
        let unit = if family_months == Some(true) {
            PeriodUnit::Month
        } else {
            PeriodUnit::Day
        };
        let multiplier = if negative { -total } else { total };
        single_period(&format!(
            "{multiplier}{}",
            if unit == PeriodUnit::Month { 'M' } else { 'D' }
        ))
        .map_err(|_| refuse())
    }
}

/// One segment, `"3M"` or `"-1Y"`: a signed count and a unit letter, bounded
/// to two centuries.
fn single_period(s: &str) -> Result<Period, VocabularyParseError> {
    let unit_char = s
        .chars()
        .next_back()
        .ok_or_else(|| VocabularyParseError::of_form("period", s, PERIOD_FORM))?;
    let unit = match unit_char.to_ascii_uppercase() {
        'D' => PeriodUnit::Day,
        'W' => PeriodUnit::Week,
        'M' => PeriodUnit::Month,
        'Y' => PeriodUnit::Year,
        'T' => PeriodUnit::Term,
        _ => return Err(VocabularyParseError::of_form("period", s, PERIOD_FORM)),
    };
    let num = &s[..s.len() - unit_char.len_utf8()];
    let multiplier = num
        .parse::<i32>()
        .map_err(|_| VocabularyParseError::of_form("period", s, PERIOD_FORM))?;
    // No tenor spans more than two centuries; past that the date
    // arithmetic overflows, so a span that long is refused here.
    let most = match unit {
        PeriodUnit::Day => 200 * 366,
        PeriodUnit::Week => 200 * 53,
        PeriodUnit::Month => 200 * 12,
        PeriodUnit::Year | PeriodUnit::Term => 200,
    };
    if multiplier.unsigned_abs() > most {
        return Err(VocabularyParseError::of_form("period", s, PERIOD_FORM));
    }
    Ok(Period { multiplier, unit })
}

// --- Forward tenors --------------------------------------------------------

/// The shape a forward-tenor spelling must have, named on rejection.
const FORWARD_TENOR_FORM: &str =
    "a tenor such as 5Y, or a forward start followed by a tenor such as 2Y2Y or 6M5Y";

/// A tenor with an optional forward start: `"5Y"` is a five-year term from
/// spot, and `"2Y2Y"` is a two-year term starting two years after spot — the
/// `<forward-start><tenor>` spelling a forward swap or a swaption is quoted in.
///
/// This is the one parser for the two-segment spelling. The swap builder's
/// tenor form reads it, and a swaption's expiry is its forward start, so no
/// builder splits the segments for itself. A [`Period`] is one segment; the
/// FRA's forward start is a bare `Period` because its term comes from the
/// index rather than the spelling.
///
/// Two forward tenors are equal when both segments are, under [`Period`]'s
/// semantic equality (`24M2Y == 2Y2Y`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ForwardTenor {
    /// How far after spot the term starts; `None` for a term from spot.
    pub forward_start: Option<Period>,
    /// The term's length.
    pub tenor: Period,
}

impl ForwardTenor {
    /// A forward tenor from its spelling: `ForwardTenor::parse("2y2y")` starts
    /// two years after spot and runs two years. The named form of
    /// `spelling.parse::<ForwardTenor>()`.
    ///
    /// # Errors
    ///
    /// A spelling that is not one or two tenors.
    pub fn parse(spelling: &str) -> Result<Self, <Self as FromStr>::Err> {
        spelling.parse()
    }

    /// A term from spot.
    pub fn spot(tenor: Period) -> Self {
        ForwardTenor {
            forward_start: None,
            tenor,
        }
    }

    /// A term starting `forward_start` after spot.
    pub fn forward(forward_start: Period, tenor: Period) -> Self {
        ForwardTenor {
            forward_start: Some(forward_start),
            tenor,
        }
    }
}

impl fmt::Display for ForwardTenor {
    /// The compact spelling: `2Y2Y`, or `5Y` for a term from spot.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(start) = self.forward_start {
            write!(f, "{start}")?;
        }
        write!(f, "{}", self.tenor)
    }
}

impl FromStr for ForwardTenor {
    type Err = VocabularyParseError;

    /// Parses one or two period segments, each a count and a unit letter, in
    /// either case: `"5Y"`, `"2y2y"`, `"6M5Y"`. A segment ends at its unit
    /// letter, so the split needs no separator. Three or more segments, an
    /// empty spelling, or a segment that is not a period are refused naming
    /// the form.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let refuse = || VocabularyParseError::of_form("forward tenor", s, FORWARD_TENOR_FORM);
        // The segments touch: a space between them is not a spelling the
        // market uses, and a segment's own parser would otherwise trim it away.
        if s.chars().any(char::is_whitespace) {
            return Err(refuse());
        }
        let mut segments: Vec<&str> = Vec::with_capacity(2);
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if c.is_ascii_alphabetic() {
                let end = i + c.len_utf8();
                segments.push(&s[start..end]);
                start = end;
            }
        }
        if start != s.len() {
            return Err(refuse());
        }
        let periods = segments
            .iter()
            .map(|seg| seg.parse::<Period>().map_err(|_| refuse()))
            .collect::<Result<Vec<Period>, _>>()?;
        match periods.as_slice() {
            [tenor] => Ok(ForwardTenor::spot(*tenor)),
            [forward_start, tenor] => Ok(ForwardTenor::forward(*forward_start, *tenor)),
            _ => Err(refuse()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// A compound tenor is one period in its family's finest unit; a forward
    /// tenor still splits the same spelling into a start and a term.
    #[test]
    fn a_compound_tenor_is_one_period() {
        let p = |s: &str| s.parse::<Period>();
        assert_eq!(p("1Y3M"), Ok(Period::new(15, PeriodUnit::Month)));
        assert_eq!(p("2w3d"), Ok(Period::new(17, PeriodUnit::Day)));
        assert_eq!(p("-1Y6M"), Ok(Period::new(-18, PeriodUnit::Month)));
        for bad in ["1M2D", "3M1Y", "1Y1Y", "1Y1T", "1Y-3M", "1Y3", "199Y13M"] {
            assert!(p(bad).is_err(), "{bad} must be refused");
        }
        let fwd: ForwardTenor = "1Y3M".parse().expect("a forward tenor");
        assert_eq!(
            fwd,
            ForwardTenor::forward(
                Period::new(1, PeriodUnit::Year),
                Period::new(3, PeriodUnit::Month)
            )
        );
    }

    /// `compare` is the partial order with its refusal named: decidable pairs
    /// order, an overlapping pair is refused with both tenors in the text.
    #[test]
    fn compare_orders_or_names_the_undecidable_pair() {
        let p = |s: &str| s.parse::<Period>().expect("a tenor");
        assert_eq!(p("6M").compare(p("1Y")), Ok(Ordering::Less));
        assert_eq!(p("12M").compare(p("1Y")), Ok(Ordering::Equal));
        let err = p("1M").compare(p("30D")).expect_err("undecidable");
        assert!(matches!(err, PeriodError::Unordered { .. }));
        assert!(
            err.to_string().contains("1M") && err.to_string().contains("30D"),
            "{err}"
        );
    }

    fn p(s: &str) -> Period {
        s.parse().unwrap()
    }

    #[test]
    fn parses_and_round_trips() {
        let parsed: Period = "3M".parse().unwrap();
        assert_eq!(parsed, Period::new(3, PeriodUnit::Month));
        assert_eq!(parsed.to_string(), "3M");
        assert_eq!(
            "-1Y".parse::<Period>().unwrap(),
            Period::new(-1, PeriodUnit::Year)
        );
    }

    #[test]
    fn rejects_malformed() {
        assert!("3X".parse::<Period>().is_err());
        assert!("M".parse::<Period>().is_err());
        assert!("".parse::<Period>().is_err());
    }

    #[test]
    fn months_equivalent() {
        assert_eq!(p("1Y").in_months(), Some(12));
        assert_eq!(p("5M").in_months(), Some(5));
        assert_eq!(p("7D").in_months(), None);
        assert_eq!(p("2W").in_months(), None);
        assert_eq!(p("1T").in_months(), None);
    }

    #[test]
    fn days_equivalent() {
        assert_eq!(p("2W").in_days(), Some(14));
        assert_eq!(p("7D").in_days(), Some(7));
        assert_eq!(p("3M").in_days(), None);
        assert_eq!(p("1Y").in_days(), None);
        assert_eq!(p("1T").in_days(), None);
    }

    #[test]
    fn normalize_coarsens() {
        assert_eq!(p("12M").normalize().to_string(), "1Y");
        assert_eq!(p("24M").normalize().to_string(), "2Y");
        assert_eq!(p("18M").normalize().to_string(), "18M");
        assert_eq!(p("5M").normalize().to_string(), "5M");
        assert_eq!(p("14D").normalize().to_string(), "2W");
        assert_eq!(p("10D").normalize().to_string(), "10D");
        assert_eq!(p("0M").normalize().to_string(), "0D");
        assert_eq!(p("-12M").normalize().to_string(), "-1Y");
        assert_eq!(p("1T").normalize().to_string(), "1T");
    }

    #[test]
    fn add_and_sub() {
        assert_eq!((p("3M") + p("2M")).unwrap().to_string(), "5M");
        assert_eq!((p("6M") + p("6M")).unwrap().to_string(), "1Y");
        assert_eq!((p("7D") + p("7D")).unwrap().to_string(), "2W");
        assert_eq!((p("1Y") - p("8M")).unwrap().to_string(), "4M");
        assert!((p("1M") + p("7D")).is_err());
        assert!((p("1T") + p("1M")).is_err());
        assert!((p("3M") - p("1W")).is_err());
    }

    #[test]
    fn equality_is_semantic() {
        assert_eq!(p("12M"), p("1Y"));
        assert_eq!(p("7D"), p("1W"));
        assert_ne!(p("5M"), p("6M"));
        assert_ne!(p("1M"), p("30D"));
        // All zero-length tenors collapse.
        assert_eq!(p("0M"), p("0D"));
    }

    #[test]
    fn equal_tenors_hash_equally() {
        let mut set = HashSet::new();
        set.insert(p("12M"));
        set.insert(p("1Y"));
        set.insert(p("1W"));
        set.insert(p("7D"));
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn ordering_decidable_and_undecidable() {
        assert!(p("3M") < p("1Y"));
        assert!(p("1Y") > p("5D"));
        assert_eq!(p("12M").partial_cmp(&p("1Y")), Some(Ordering::Equal));
        // 1M ∈ [28,31] days overlaps 30D → undecidable.
        assert_eq!(p("1M").partial_cmp(&p("30D")), None);
        // Term has no day bounds.
        assert_eq!(p("1T").partial_cmp(&p("1Y")), None);
    }

    #[test]
    fn a_tenor_past_two_centuries_is_refused() {
        assert!("200Y".parse::<Period>().is_ok() && "-2400M".parse::<Period>().is_ok());
        for spelling in ["201Y", "99999999Y", "1000000Y", "2401M", "73201D"] {
            assert!(spelling.parse::<Period>().is_err(), "{spelling}");
        }
    }
}

#[cfg(test)]
mod forward_tenor_tests {
    use super::*;

    fn p(s: &str) -> Period {
        s.parse().unwrap()
    }

    #[test]
    fn two_segments_split_at_the_first_unit_letter() {
        let t: ForwardTenor = "2Y2Y".parse().unwrap();
        assert_eq!(t, ForwardTenor::forward(p("2Y"), p("2Y")));
        assert_eq!(t.to_string(), "2Y2Y");
    }

    #[test]
    fn mixed_units_and_lower_case_round_trip() {
        let t: ForwardTenor = "6m5y".parse().unwrap();
        assert_eq!(t.forward_start, Some(p("6M")));
        assert_eq!(t.tenor, p("5Y"));
        assert_eq!(t.to_string(), "6M5Y");
    }

    #[test]
    fn one_segment_has_no_forward_start() {
        let t: ForwardTenor = "5Y".parse().unwrap();
        assert_eq!(t, ForwardTenor::spot(p("5Y")));
        assert_eq!(t.to_string(), "5Y");
    }

    #[test]
    fn three_segments_and_malformed_spellings_are_refused() {
        for bad in ["1Y2Y3Y", "", "2Y2", "2X2Y", "Y", "2Y 2Y"] {
            let err = bad.parse::<ForwardTenor>().unwrap_err();
            assert!(
                err.to_string().contains("2Y2Y"),
                "{bad:?} refused without naming the form: {err}"
            );
        }
    }

    #[test]
    fn equality_is_semantic_per_segment() {
        assert_eq!(
            "24M2Y".parse::<ForwardTenor>().unwrap(),
            "2Y24M".parse::<ForwardTenor>().unwrap()
        );
    }

    #[test]
    fn a_period_converts_from_text() {
        assert_eq!(
            Period::try_from("3M").unwrap(),
            Period::new(3, PeriodUnit::Month)
        );
        assert!(Period::try_from("three months").is_err());
    }
}
