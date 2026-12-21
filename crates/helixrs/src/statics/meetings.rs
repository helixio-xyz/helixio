//! Central-bank meeting and turn-of-period knot schedules — pure value types.
//!
//! A *knot* is a dated point where the overnight-index short end is allowed to
//! step: a central-bank policy-decision effective date ([`KnotKind::Meeting`]) or
//! a turn-of-period date such as a year- or quarter-end ([`KnotKind::Turn`]). A
//! step-forward curve (`crate::curves::step`) places a pillar at each knot and
//! holds a piecewise-constant instantaneous forward between consecutive knots, so
//! its risk decomposes onto meeting/turn axes rather than generic tenor pillars.
//!
//! These are pure data: schedules are built from *supplied* decision dates, the
//! days a bank announces, and each bank's rule turns a decision into the date
//! the overnight rate moves ([`CentralBank::effective_date`]): the Fed the next
//! business day, the ECB the following Wednesday, the Bank of England the
//! decision day. A window on a step curve opens on the effective date and is
//! named by the decision. The embedded tables ([`MeetingSchedule::seeded`]) are
//! each bank's published decision days, from 2025 to the last it has
//! published, carried as a convenience seed with their sources beside them,
//! and serve as the default where a market pins no schedule; a schedule
//! beyond them is pinned on the market.

use crate::core::vocabulary::{VocabularyParseError, impl_vocabulary};
use jiff::civil::Date;

/// A central bank whose policy-decision dates anchor meeting knots. `Other` keeps
/// the type open for banks beyond the embedded seed without an enum change.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CentralBank {
    /// US Federal Reserve (FOMC).
    Fed,
    /// European Central Bank (Governing Council monetary-policy meetings).
    Ecb,
    /// Bank of England (Monetary Policy Committee).
    Boe,
    /// Any other bank, identified by a free-form code (e.g. `"BOJ"`, `"SNB"`).
    Other(String),
}

#[cfg(feature = "serde")]
crate::persist::undated!(CentralBank);

impl CentralBank {
    /// A short stable code for the bank — the identity Python and risk readouts
    /// label a meeting by.
    pub fn code(&self) -> &str {
        match self {
            CentralBank::Fed => "FED",
            CentralBank::Ecb => "ECB",
            CentralBank::Boe => "BOE",
            CentralBank::Other(c) => c,
        }
    }
}

impl CentralBank {
    /// The bank a code names — `FED`, `ECB`, `BOE` in any case — and any other
    /// code as [`CentralBank::Other`], upper-cased: the inverse of
    /// [`code`](Self::code).
    #[must_use]
    pub fn from_code(code: &str) -> Self {
        match code.trim().to_ascii_uppercase().as_str() {
            "FED" => CentralBank::Fed,
            "ECB" => CentralBank::Ecb,
            "BOE" => CentralBank::Boe,
            other => CentralBank::Other(other.to_owned()),
        }
    }
}

impl CentralBank {
    /// The banks with a named member and a seeded schedule, in declaration
    /// order. Any other bank is spelled, and read as [`CentralBank::Other`].
    #[must_use]
    pub fn members() -> &'static [Self] {
        &[CentralBank::Fed, CentralBank::Ecb, CentralBank::Boe]
    }

    /// The bank a spelling names: `str::parse` under the name every
    /// vocabulary reads it by.
    ///
    /// # Errors
    /// An empty spelling, which names no bank.
    pub fn parse(spelling: &str) -> Result<Self, VocabularyParseError> {
        spelling.parse()
    }
}

impl std::str::FromStr for CentralBank {
    type Err = VocabularyParseError;

    /// `FED`, `ECB` or `BOE` in any case, and any other code as
    /// [`CentralBank::Other`]: the set is open, so only an empty spelling is
    /// refused.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.trim().is_empty() {
            return Err(
                VocabularyParseError::new("central bank", s, &["FED", "ECB", "BOE"])
                    .with_tail("any other bank's code"),
            );
        }
        Ok(Self::from_code(s))
    }
}

impl std::fmt::Display for CentralBank {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl CentralBank {
    /// The calendar the bank's effective-date rule walks on where the caller
    /// names none: the SOFR publication calendar for the Fed, TARGET for the
    /// ECB, London for the Bank of England, and London for any other bank,
    /// whose rule walks nothing.
    #[must_use]
    pub fn home_calendar(&self) -> std::sync::Arc<dyn crate::statics::calendars::Calendar> {
        use crate::statics::calendars::center;
        match self {
            CentralBank::Fed => center("USNY.SOFR"),
            CentralBank::Ecb => center("EUTA"),
            CentralBank::Boe | CentralBank::Other(_) => center("GBLO"),
        }
    }

    /// The date the overnight rate moves after a decision announced on
    /// `decision`: for the Fed the next business day on `calendar`; for the
    /// ECB the following Wednesday, rolled Following on `calendar`; for the
    /// Bank of England and any other bank the decision day. For example,
    /// a Fed decision of Wednesday 28
    /// October 2026 opens its window on the 29th, an ECB decision of Thursday
    /// 29 October on Wednesday 4 November, a BoE decision of Thursday 5
    /// November on the day.
    #[must_use]
    pub fn effective_date(
        &self,
        decision: Date,
        calendar: &dyn crate::statics::calendars::Calendar,
    ) -> Date {
        use crate::statics::conventions::BusinessDayConvention;
        use jiff::civil::Weekday;
        match self {
            CentralBank::Fed => calendar.add_business_days(decision, 1),
            CentralBank::Ecb => {
                let days_ahead = (Weekday::Wednesday.to_monday_zero_offset() + 7
                    - decision.weekday().to_monday_zero_offset())
                    % 7;
                let days_ahead = if days_ahead == 0 { 7 } else { days_ahead };
                let wednesday = decision + jiff::Span::new().days(i64::from(days_ahead));
                calendar.adjust(wednesday, BusinessDayConvention::Following)
            }
            CentralBank::Boe | CentralBank::Other(_) => decision,
        }
    }
}

/// Identifies a single policy decision: the deciding bank and the day it
/// announced, which is how a desk names the meeting (`FED 2026-10-28`) and the
/// key a `MeetingNode` risk entry is reported under. The window the decision
/// opens starts on its effective date, which the bank's rule derives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MeetingId {
    /// The deciding central bank.
    pub bank: CentralBank,
    /// The decision day: the date the bank announced, by which the meeting is
    /// named. Not the effective date, which [`CentralBank::effective_date`]
    /// derives and which the window opens on.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
}

impl MeetingId {
    /// A meeting identity for `bank` announced on `date`.
    pub fn new(bank: CentralBank, date: Date) -> Self {
        MeetingId { bank, date }
    }
}

impl std::fmt::Display for MeetingId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}", self.bank, self.date)
    }
}

/// The kind of a step-forward knot — what a pillar's adjoint is attributed to.
///
/// A knot is a window's identity, not its pillar. A calibrated step curve puts
/// its pillar at the window **end** — where the meeting-dated swap's accrual
/// ends, not where it pays, and the discount factor the solve moves — and the
/// knot names the window
/// **start**: the meeting that decided the level, or the date the turn begins.
/// The risk row and the ladder label read the knot; the curve's pillar date is
/// the end.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KnotKind {
    /// A central-bank policy decision, named by the decision whose effective
    /// date opens the window; the adjoint is a `MeetingNode`.
    Meeting(MeetingId),
    /// A turn-of-period jump (year-/quarter-end), dated by the window start;
    /// the adjoint is a `TurnNode`.
    Turn(#[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))] Date),
    /// An ordinary pillar with no meeting/turn identity; the adjoint is a `CurveNode`.
    Anonymous,
}

impl KnotKind {
    /// The knot a tag names at `date` — the inverse of [`tag`](Self::tag):
    /// `"meeting:FED"` a meeting of that bank effective on `date`, `"turn"` a
    /// turn on `date`, `"anon"` an ordinary pillar.
    ///
    /// # Errors
    /// [`VocabularyParseError`] for any other spelling, or a meeting tag
    /// naming no bank.
    pub fn from_tag(tag: &str, date: Date) -> Result<Self, VocabularyParseError> {
        let trimmed = tag.trim();
        match trimmed {
            "turn" => Ok(KnotKind::Turn(date)),
            "anon" => Ok(KnotKind::Anonymous),
            _ => match trimmed.strip_prefix("meeting:") {
                Some(bank) if !bank.trim().is_empty() => Ok(KnotKind::Meeting(MeetingId::new(
                    CentralBank::from_code(bank),
                    date,
                ))),
                _ => Err(VocabularyParseError::of_form(
                    "knot tag",
                    tag,
                    "\"meeting:BANK\" (as \"meeting:FED\"), \"turn\" or \"anon\"",
                )),
            },
        }
    }

    /// The canonical tag spelling (`"meeting:FED"` / `"turn"` / `"anon"`) —
    /// what `knot_tags()` reports and error messages name knots by.
    pub fn tag(&self) -> String {
        match self {
            KnotKind::Meeting(m) => format!("meeting:{}", m.bank.code()),
            KnotKind::Turn(_) => "turn".to_string(),
            KnotKind::Anonymous => "anon".to_string(),
        }
    }
}

/// A knot date paired with its kind, the unit a step-forward curve is built from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KnottedDate {
    /// The knot date (a curve pillar date).
    pub date: Date,
    /// What the knot represents.
    pub kind: KnotKind,
}

impl KnottedDate {
    /// A knot at `date` of `kind`.
    pub fn new(date: Date, kind: KnotKind) -> Self {
        KnottedDate { date, kind }
    }
}

/// Sorts knots ascending by date and drops duplicates (same date), keeping the
/// first-seen kind. Shared by both schedule builders so a curve always sees a
/// strictly-ascending, deduplicated knot set.
fn sort_dedup(mut knots: Vec<KnottedDate>) -> Vec<KnottedDate> {
    knots.sort_by_key(|k| k.date);
    knots.dedup_by_key(|k| k.date);
    knots
}

/// A central bank's schedule: its published decision days, with the effective
/// date each opens a window on derived by the bank's rule on its home
/// calendar. The knots it yields sit on the effective dates and carry the
/// decisions' identities.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MeetingSchedule {
    bank: CentralBank,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    decisions: Vec<Date>,
    /// Each decision's effective date, in step with `decisions` — resolved
    /// once on the bank's home calendar, since every window, knot and
    /// locator reads them.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    effective: Vec<Date>,
}

impl MeetingSchedule {
    /// A schedule for `bank` from its published decision days, sorted with
    /// duplicates collapsed.
    pub fn new(bank: CentralBank, decisions: &[Date]) -> Self {
        let mut decisions = decisions.to_vec();
        decisions.sort_unstable();
        decisions.dedup();
        let calendar = bank.home_calendar();
        let effective = decisions
            .iter()
            .map(|&d| bank.effective_date(d, calendar.as_ref()))
            .collect();
        MeetingSchedule {
            bank,
            decisions,
            effective,
        }
    }

    /// The embedded seed of published decision days for a seeded bank
    /// (`Fed`/`Ecb`/`Boe`), or `None` for any other bank. The seed runs from
    /// 2025 to the last decision each bank had published when it was read
    /// (the read date and sources are beside each table) and is the default
    /// where a market pins no schedule; pin [`new`](Self::new) with the
    /// bank's published dates for anything beyond it.
    ///
    /// # Panics
    ///
    /// Never in practice. The seed tables are `(year, month, day)` literals in
    /// this file; a panic would mean one was edited to a date that does not
    /// exist.
    pub fn seeded(bank: CentralBank) -> Option<Self> {
        let dates: &[(i32, u32, u32)] = match bank {
            CentralBank::Fed => FOMC_DATES,
            CentralBank::Ecb => ECB_DATES,
            CentralBank::Boe => BOE_DATES,
            CentralBank::Other(_) => return None,
        };
        let dates: Vec<Date> = dates
            .iter()
            .map(|&(y, m, d)| crate::dates::from_ymd(y, m, d).expect("valid seed date"))
            .collect();
        Some(MeetingSchedule::new(bank, &dates))
    }

    /// The seeded schedule of `bank`, or the refusal naming the seeded banks
    /// where it has none.
    ///
    /// # Errors
    /// [`VocabularyParseError`] naming the seeded banks, for a bank with no
    /// seeded schedule.
    pub fn seeded_or_refused(bank: CentralBank) -> Result<Self, VocabularyParseError> {
        let code = bank.code().to_owned();
        Self::seeded(bank).ok_or_else(|| {
            VocabularyParseError::new("seeded central bank", &code, &["FED", "ECB", "BOE"])
        })
    }

    /// The deciding bank.
    pub fn bank(&self) -> &CentralBank {
        &self.bank
    }

    /// The decision days, strictly ascending.
    pub fn decisions(&self) -> &[Date] {
        &self.decisions
    }

    /// The effective date of `decision` under the bank's rule on its home
    /// calendar — read from the schedule for one of its own decisions.
    #[must_use]
    pub fn effective_of(&self, decision: Date) -> Date {
        if let Ok(i) = self.decisions.binary_search(&decision) {
            return self.effective[i];
        }
        self.bank
            .effective_date(decision, self.bank.home_calendar().as_ref())
    }

    /// The effective dates, one per decision, strictly ascending.
    pub fn effective_dates(&self) -> &[Date] {
        &self.effective
    }

    /// The decision whose window opens on `effective`, if one does.
    #[must_use]
    pub fn decision_opening(&self, effective: Date) -> Option<Date> {
        self.effective
            .iter()
            .position(|&e| e == effective)
            .map(|i| self.decisions[i])
    }

    /// The windows the schedule describes: `(effective_i, effective_{i+1},
    /// decision_i)` for each decision but the last, whose window has no end
    /// the schedule knows.
    pub fn windows(&self) -> Vec<(Date, Date, Date)> {
        self.decisions
            .iter()
            .zip(self.effective.iter())
            .zip(self.effective.iter().skip(1))
            .map(|((&decision, &start), &end)| (start, end, decision))
            .collect()
    }

    /// The knots, strictly ascending by date: each decision's effective date
    /// carrying [`KnotKind::Meeting`] named by the decision.
    pub fn knots(&self) -> Vec<KnottedDate> {
        self.knots_where(|_| true)
    }

    /// The knots whose effective date falls in `[start, end]` (inclusive),
    /// retaining order — the window a curve over a finite horizon actually
    /// pillars.
    pub fn between(&self, start: Date, end: Date) -> Vec<KnottedDate> {
        self.knots_where(|date| date >= start && date <= end)
    }

    /// The knots on the effective dates `keep` accepts, strictly ascending.
    fn knots_where(&self, keep: impl Fn(Date) -> bool) -> Vec<KnottedDate> {
        sort_dedup(
            self.decisions
                .iter()
                .zip(&self.effective)
                .filter(|&(_, &effective)| keep(effective))
                .map(|(&decision, &effective)| {
                    KnottedDate::new(
                        effective,
                        KnotKind::Meeting(MeetingId::new(self.bank.clone(), decision)),
                    )
                })
                .collect(),
        )
    }
}

/// Which period boundaries a [`TurnSchedule`] places turn knots on.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TurnPeriod {
    /// Year-end turns (31 Dec of each year in range).
    YearEnd,
    /// Quarter-end turns (31 Mar / 30 Jun / 30 Sep / 31 Dec).
    QuarterEnd,
}

// One parser for the turn schedule and the market-data turn spec: `year_end`
// and `yearend` both normalize to one form here.
impl_vocabulary! {
    TurnPeriod, "turn period";
    YearEnd    => "year_end";
    QuarterEnd => "quarter_end";
}

/// A set of turn-of-period knots over a date range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnSchedule {
    knots: Vec<KnottedDate>,
}

impl TurnSchedule {
    /// Builds turn knots of `period` strictly inside `(start, end]` — one knot per
    /// period boundary that falls after `start` and on or before `end`.
    pub fn new(period: TurnPeriod, start: Date, end: Date) -> Self {
        let mut knots = Vec::new();
        for year in start.year()..=end.year() {
            let boundaries: &[(i8, i8)] = match period {
                TurnPeriod::YearEnd => &[(12, 31)],
                TurnPeriod::QuarterEnd => &[(3, 31), (6, 30), (9, 30), (12, 31)],
            };
            for &(m, d) in boundaries {
                if let Ok(date) = Date::new(year, m, d)
                    && date > start
                    && date <= end
                {
                    knots.push(KnottedDate::new(date, KnotKind::Turn(date)));
                }
            }
        }
        TurnSchedule {
            knots: sort_dedup(knots),
        }
    }

    /// The turn knots, strictly ascending by date.
    pub fn knots(&self) -> &[KnottedDate] {
        &self.knots
    }
}

// --- Embedded seed data (published policy-decision days) ---------------------
// Facts: the day each bank announces a policy decision, from 2025 to the last
// decision it has published, read 2026-11-20 from the banks' own pages (each
// table names its sources). A meeting with no policy decision is not listed.
// The tables are in date order; a test pins each against the published lists
// and another that each strictly increases. Refresh all three together, from
// the same sources, and move the read date.

/// The Fed: the second day of each FOMC meeting, the day the statement is
/// released. Read 2026-11-20 from
/// <https://www.federalreserve.gov/monetarypolicy/fomccalendars.htm> (2025,
/// 2026) and the Fed's release of 12 November 2026, "revised tentative
/// schedule of Federal Open Market Committee meetings in 2027"
/// (<https://www.federalreserve.gov/newsevents/pressreleases/monetary20261112a.htm>):
/// 2027 and 25-26 January 2028. Each date is tentative until the preceding
/// meeting confirms it.
#[rustfmt::skip]
const FOMC_DATES: &[(i32, u32, u32)] = &[
    (2025, 1, 29), (2025, 3, 19), (2025, 5, 7), (2025, 6, 18),
    (2025, 7, 30), (2025, 9, 17), (2025, 10, 29), (2025, 12, 10),
    (2026, 1, 28), (2026, 3, 18), (2026, 4, 29), (2026, 6, 17),
    (2026, 7, 29), (2026, 9, 16), (2026, 10, 28), (2026, 12, 9),
    // 26-27 October 2027 is not here: the Fed's release says that meeting
    // "will be dedicated to the discussion of broad monetary policy strategy
    // issues", with no policy decision, so the overnight rate cannot step there.
    (2027, 1, 27), (2027, 3, 17), (2027, 4, 28), (2027, 6, 9),
    (2027, 7, 28), (2027, 9, 15), (2027, 11, 17),
    (2028, 1, 26),
];

/// The ECB: the second day of each Governing Council monetary policy meeting,
/// the day of the decision and the press conference. Read 2026-11-20 from the
/// list of monetary policy press conferences
/// (<https://www.ecb.europa.eu/press/press_conference/visual-mps/html/index.en.html>):
/// 2025 and 2026 to October; and the Governing Council meeting calendar
/// (<https://www.ecb.europa.eu/press/calendars/mgcgc/html/index.en.html>):
/// December 2026, 2027 and 2028.
#[rustfmt::skip]
const ECB_DATES: &[(i32, u32, u32)] = &[
    (2025, 1, 30), (2025, 3, 6), (2025, 4, 17), (2025, 6, 5),
    (2025, 7, 24), (2025, 9, 11), (2025, 10, 30), (2025, 12, 18),
    (2026, 2, 5), (2026, 3, 19), (2026, 4, 30), (2026, 6, 11),
    (2026, 7, 23), (2026, 9, 10), (2026, 10, 29), (2026, 12, 17),
    (2027, 2, 4), (2027, 3, 18), (2027, 4, 29), (2027, 6, 10),
    (2027, 7, 22), (2027, 9, 9), (2027, 10, 28), (2027, 12, 16),
    (2028, 2, 3), (2028, 3, 23), (2028, 5, 4), (2028, 6, 8),
    (2028, 7, 20), (2028, 9, 7), (2028, 10, 12), (2028, 12, 7),
];

/// The Bank of England: the MPC announcement days, as the Bank confirmed
/// them. Read 2026-11-20 from "Monetary Policy Committee dates for 2025"
/// (confirmed 19 September 2024,
/// <https://www.bankofengland.co.uk/news/2024/september/monetary-policy-committee-dates-for-2025>),
/// "... for 2026" (confirmed 18 September 2025,
/// <https://www.bankofengland.co.uk/news/2025/september/monetary-policy-committee-dates-for-2026>)
/// and "... for 2027" (confirmed 17 September 2026,
/// <https://www.bankofengland.co.uk/news/2026/september/mpc-dates-for-2027>).
/// The Bank had published no 2028 dates.
#[rustfmt::skip]
const BOE_DATES: &[(i32, u32, u32)] = &[
    (2025, 2, 6), (2025, 3, 20), (2025, 5, 8), (2025, 6, 19),
    (2025, 8, 7), (2025, 9, 18), (2025, 11, 6), (2025, 12, 18),
    (2026, 2, 5), (2026, 3, 19), (2026, 4, 30), (2026, 6, 18),
    (2026, 7, 30), (2026, 9, 17), (2026, 11, 5), (2026, 12, 17),
    (2027, 2, 4), (2027, 3, 18), (2027, 4, 29), (2027, 6, 17),
    (2027, 7, 29), (2027, 9, 16), (2027, 11, 4), (2027, 12, 16),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A knot's tag reads back as the knot: `from_tag` inverts `tag` for every
    /// kind, a bank is named by its code in any case, and a malformed tag or an
    /// unseeded bank is refused naming what it accepts.
    #[test]
    fn a_knot_tag_and_a_bank_code_read_back() {
        let date = Date::new(2026, 3, 18).expect("date");
        for kind in [
            KnotKind::Meeting(MeetingId::new(CentralBank::Fed, date)),
            KnotKind::Meeting(MeetingId::new(CentralBank::Other("BOJ".into()), date)),
            KnotKind::Turn(date),
            KnotKind::Anonymous,
        ] {
            assert_eq!(KnotKind::from_tag(&kind.tag(), date), Ok(kind));
        }
        assert_eq!(CentralBank::from_code("ecb"), CentralBank::Ecb);
        assert!(KnotKind::from_tag("meeting:", date).is_err());
        let err = MeetingSchedule::seeded_or_refused(CentralBank::from_code("BOJ"))
            .expect_err("unseeded");
        assert!(err.to_string().contains("FED"), "{err}");
        assert_eq!(
            MeetingSchedule::seeded_or_refused("fed".parse().expect("a bank"))
                .map(|s| s.knots().len()),
            MeetingSchedule::seeded(CentralBank::Fed)
                .map(|s| s.knots().len())
                .ok_or(err)
        );
    }

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn meeting_schedule_sorts_and_dedups() {
        let sched = MeetingSchedule::new(
            CentralBank::Fed,
            &[d(2026, 6, 17), d(2026, 1, 28), d(2026, 1, 28)],
        );
        assert_eq!(sched.decisions(), &[d(2026, 1, 28), d(2026, 6, 17)]);
        // Knots sit on the effective dates — the Fed's next business day —
        // strictly ascending, each named by its decision.
        let knots = sched.knots();
        let dates: Vec<Date> = knots.iter().map(|k| k.date).collect();
        assert_eq!(dates, vec![d(2026, 1, 29), d(2026, 6, 18)]);
        for (k, decision) in knots.iter().zip(sched.decisions()) {
            match &k.kind {
                KnotKind::Meeting(id) => {
                    assert_eq!(id.bank, CentralBank::Fed);
                    assert_eq!(id.date, *decision);
                }
                other => panic!("expected Meeting, got {other:?}"),
            }
        }
        assert_eq!(sched.decision_opening(d(2026, 6, 18)), Some(d(2026, 6, 17)));
        assert_eq!(sched.decision_opening(d(2026, 6, 17)), None);
    }

    /// The seed runs from each bank's first 2025 decision to the last it has
    /// published, so a year's last decision opens a window ending at the next
    /// year's first effective date, and a backtest in 2025 finds its meetings.
    #[test]
    fn the_seed_runs_from_2025_to_the_last_published_decision() {
        for (bank, first, last) in [
            (CentralBank::Fed, d(2025, 1, 29), d(2028, 1, 26)),
            (CentralBank::Ecb, d(2025, 1, 30), d(2028, 12, 7)),
            (CentralBank::Boe, d(2025, 2, 6), d(2027, 12, 16)),
        ] {
            let s = MeetingSchedule::seeded(bank.clone()).unwrap();
            assert_eq!(s.decisions().first(), Some(&first), "{bank:?}");
            assert_eq!(s.decisions().last(), Some(&last), "{bank:?}");
        }
        let fed = MeetingSchedule::seeded(CentralBank::Fed).unwrap();
        assert!(
            fed.windows()
                .contains(&(d(2026, 12, 10), d(2027, 1, 28), d(2026, 12, 9)))
        );
        assert!(
            fed.windows()
                .contains(&(d(2025, 12, 11), d(2026, 1, 29), d(2025, 12, 10)))
        );
    }

    /// The decision days each bank published, year by year, written out
    /// here rather than read from the tables: a table edit fails this until
    /// the list is changed too, against the bank's own calendar. Sources and
    /// the date they were read are beside each table.
    #[rustfmt::skip]
    fn published(bank: &CentralBank) -> Vec<Date> {
        let days: &[(i32, &[(u32, u32)])] = match bank {
            CentralBank::Fed => &[
                (2025, &[(1, 29), (3, 19), (5, 7), (6, 18), (7, 30), (9, 17), (10, 29), (12, 10)]),
                (2026, &[(1, 28), (3, 18), (4, 29), (6, 17), (7, 29), (9, 16), (10, 28), (12, 9)]),
                // 26-27 October 2027 is a strategy meeting: no decision.
                (2027, &[(1, 27), (3, 17), (4, 28), (6, 9), (7, 28), (9, 15), (11, 17)]),
                (2028, &[(1, 26)]),
            ],
            CentralBank::Ecb => &[
                (2025, &[(1, 30), (3, 6), (4, 17), (6, 5), (7, 24), (9, 11), (10, 30), (12, 18)]),
                (2026, &[(2, 5), (3, 19), (4, 30), (6, 11), (7, 23), (9, 10), (10, 29), (12, 17)]),
                (2027, &[(2, 4), (3, 18), (4, 29), (6, 10), (7, 22), (9, 9), (10, 28), (12, 16)]),
                (2028, &[(2, 3), (3, 23), (5, 4), (6, 8), (7, 20), (9, 7), (10, 12), (12, 7)]),
            ],
            CentralBank::Boe => &[
                (2025, &[(2, 6), (3, 20), (5, 8), (6, 19), (8, 7), (9, 18), (11, 6), (12, 18)]),
                (2026, &[(2, 5), (3, 19), (4, 30), (6, 18), (7, 30), (9, 17), (11, 5), (12, 17)]),
                (2027, &[(2, 4), (3, 18), (4, 29), (6, 17), (7, 29), (9, 16), (11, 4), (12, 16)]),
            ],
            CentralBank::Other(_) => &[],
        };
        days.iter()
            .flat_map(|&(y, md)| md.iter().map(move |&(m, day)| d(y, m, day)))
            .collect()
    }

    #[test]
    fn the_seeded_decisions_are_the_banks_published_days() {
        for bank in [CentralBank::Fed, CentralBank::Ecb, CentralBank::Boe] {
            let seeded = MeetingSchedule::seeded(bank.clone()).unwrap();
            assert_eq!(seeded.decisions(), published(&bank).as_slice(), "{bank:?}");
        }
    }

    /// Each table is written in date order, so a typo that swaps two dates
    /// fails here rather than being sorted away by `MeetingSchedule::new`.
    #[test]
    fn each_seed_table_strictly_increases() {
        for (name, table) in [("FOMC", FOMC_DATES), ("ECB", ECB_DATES), ("BOE", BOE_DATES)] {
            for pair in table.windows(2) {
                assert!(
                    pair[0] < pair[1],
                    "{name}: {:?} then {:?}",
                    pair[0],
                    pair[1]
                );
            }
        }
    }

    /// The Fed's 26-27 October 2027 meeting is dedicated to strategy, with no
    /// policy decision: no window opens or closes on it, and the window after
    /// 15 September runs to the 17 November decision's effective date.
    #[test]
    fn the_feds_2027_strategy_meeting_is_not_a_decision() {
        let fed = MeetingSchedule::seeded(CentralBank::Fed).unwrap();
        for strategy in [d(2027, 10, 26), d(2027, 10, 27)] {
            assert!(
                !fed.decisions().contains(&strategy),
                "{strategy} is seeded as a decision"
            );
        }
        let windows = fed.windows();
        assert!(windows.contains(&(d(2027, 9, 16), d(2027, 11, 18), d(2027, 9, 15))));
        for strategy in [d(2027, 10, 27), d(2027, 10, 28)] {
            assert!(
                windows.iter().all(|w| w.0 != strategy && w.1 != strategy),
                "a window touches {strategy}"
            );
        }
    }

    /// The three rules: the Fed opens its window the
    /// next business day, the ECB the following Wednesday, the Bank of
    /// England on the decision day.
    #[test]
    fn the_effective_date_follows_the_banks_rule() {
        let fed = MeetingSchedule::seeded(CentralBank::Fed).unwrap();
        let ecb = MeetingSchedule::seeded(CentralBank::Ecb).unwrap();
        let boe = MeetingSchedule::seeded(CentralBank::Boe).unwrap();
        assert_eq!(fed.effective_of(d(2026, 10, 28)), d(2026, 10, 29));
        assert_eq!(fed.effective_of(d(2026, 12, 9)), d(2026, 12, 10));
        assert_eq!(ecb.effective_of(d(2026, 10, 29)), d(2026, 11, 4));
        assert_eq!(ecb.effective_of(d(2026, 12, 17)), d(2026, 12, 23));
        assert_eq!(boe.effective_of(d(2026, 11, 5)), d(2026, 11, 5));
        // A Wednesday decision for the ECB still opens the *following* Wednesday.
        let other = CentralBank::Other("BOJ".into());
        assert_eq!(
            other.effective_date(d(2026, 10, 28), other.home_calendar().as_ref()),
            d(2026, 10, 28)
        );
        assert_eq!(
            CentralBank::Ecb
                .effective_date(d(2026, 11, 4), CentralBank::Ecb.home_calendar().as_ref()),
            d(2026, 11, 11)
        );
        let windows = fed.windows();
        assert_eq!(
            windows.iter().find(|w| w.2 == d(2026, 10, 28)),
            Some(&(d(2026, 10, 29), d(2026, 12, 10), d(2026, 10, 28)))
        );
    }

    /// The effective dates resolved once at construction are the bank's
    /// rule on its home calendar, decision by decision, and every reader —
    /// knots, windows, the locator — reads them; a date that is not one of
    /// the schedule's decisions still resolves under the rule.
    #[test]
    fn the_resolved_effective_dates_are_the_rule() {
        for bank in [CentralBank::Fed, CentralBank::Ecb, CentralBank::Boe] {
            let sched = MeetingSchedule::seeded(bank.clone()).expect("seeded");
            let calendar = bank.home_calendar();
            let rule: Vec<Date> = sched
                .decisions()
                .iter()
                .map(|&d| bank.effective_date(d, calendar.as_ref()))
                .collect();
            assert_eq!(sched.effective_dates(), rule.as_slice());
            for (knot, (&decision, &effective)) in sched
                .knots()
                .iter()
                .zip(sched.decisions().iter().zip(&rule))
            {
                assert_eq!(knot.date, effective);
                assert_eq!(sched.decision_opening(effective), Some(decision));
                assert_eq!(sched.effective_of(decision), effective);
            }
            let (lo, hi) = (rule[1], rule[rule.len() - 2]);
            assert_eq!(sched.between(lo, hi).len(), rule.len() - 2);
            assert_eq!(sched.windows().len(), rule.len() - 1);
        }
        let fed = MeetingSchedule::seeded(CentralBank::Fed).expect("seeded");
        assert_eq!(fed.effective_of(d(2026, 10, 27)), d(2026, 10, 28));
    }

    #[test]
    fn seeded_banks_present_others_absent() {
        for bank in [CentralBank::Fed, CentralBank::Ecb, CentralBank::Boe] {
            let s = MeetingSchedule::seeded(bank.clone()).expect("seeded");
            assert!(!s.knots().is_empty());
            assert_eq!(s.bank(), &bank);
        }
        assert!(MeetingSchedule::seeded(CentralBank::Other("BOJ".into())).is_none());
    }

    #[test]
    fn turn_schedule_year_end_one_per_year() {
        let s = TurnSchedule::new(TurnPeriod::YearEnd, d(2026, 1, 1), d(2028, 6, 1));
        let dates: Vec<Date> = s.knots().iter().map(|k| k.date).collect();
        // Year-ends after start and on/before end: 2026-12-31, 2027-12-31 (2028 is past end).
        assert_eq!(dates, vec![d(2026, 12, 31), d(2027, 12, 31)]);
        for k in s.knots() {
            assert_eq!(k.kind, KnotKind::Turn(k.date));
        }
    }

    #[test]
    fn turn_schedule_quarter_end_four_per_year() {
        let s = TurnSchedule::new(TurnPeriod::QuarterEnd, d(2026, 1, 1), d(2026, 12, 31));
        assert_eq!(s.knots().len(), 4);
    }

    #[test]
    fn between_windows_the_knots() {
        let s = MeetingSchedule::seeded(CentralBank::Fed).unwrap();
        let win = s.between(d(2026, 3, 1), d(2026, 7, 1));
        assert!(
            win.iter()
                .all(|k| k.date >= d(2026, 3, 1) && k.date <= d(2026, 7, 1))
        );
        assert!(!win.is_empty());
    }
}
