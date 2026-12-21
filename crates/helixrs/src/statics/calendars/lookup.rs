//! Calendar lookup DSL.
//!
//! Resolves a code string to a calendar: a business-centre code, or a
//! comma-separated list joined into the union of their holidays. Examples:
//! `"GBLO"`, `"GBLO,EUTA"`. A settlement calendar is not part of the expression: it is an
//! argument of the [`SettlementLag`](super::SettlementLag).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use jiff::civil::Date;

use super::{
    BusinessCenter, Calendar, DataCalendar, JointCalendar, JointCalendarRule, MarketCalendar,
};

/// Error resolving a calendar-lookup string.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CalendarParseError {
    /// The lookup string is malformed: an empty code, or a character outside
    /// letters, digits and dots.
    Malformed(String),
    /// A referenced business center is unknown.
    UnknownCenter(String),
    /// A saved calendar that was held opaquely: it has no form to rebuild.
    Opaque(String),
}

impl std::fmt::Display for CalendarParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalendarParseError::Malformed(s) => write!(f, "malformed calendar lookup: {s}"),
            CalendarParseError::Opaque(name) => {
                write!(f, "the calendar {name:?} has no saved form")
            }
            CalendarParseError::UnknownCenter(s) => {
                // The accepted set is read from the registry and the reserved
                // list, never restated: a rejection cannot advertise a code the
                // lookup would refuse, nor omit one it would take.
                let mut accepted: Vec<&str> = reserved_codes().to_vec();
                accepted.extend(super::jurisdictions::registered_centers());
                let ingested = ingested_calendars();
                accepted.extend(ingested.iter().map(String::as_str));
                write!(
                    f,
                    "unknown business center: {s}; registered centers: {}",
                    accepted.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for CalendarParseError {}

/// The composite-expression cache's storage: expression string → compiled calendar.
type CompositeCache = RwLock<HashMap<Box<str>, Arc<dyn Calendar>>>;

/// The process-wide composite-expression cache. Calendars are immutable, so an
/// entry is invalidated only when a calendar is ingested under a code the
/// expression names; the expression universe is the closed set of template
/// calendar strings, so the map stays small.
fn composite_cache() -> &'static CompositeCache {
    static CACHE: OnceLock<CompositeCache> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Resolves a lookup string to a calendar.
///
/// Comma-joins are memoized
/// process-wide: the joint calendar's business-day grid is built at most once
/// per distinct expression, and subsequent lookups return the shared handle.
/// Single codes resolve through the per-center caches and skip the memo's
/// synchronization entirely.
///
/// # Errors
///
/// [`CalendarParseError::Malformed`] for an empty code or a token with a
/// character outside letters, digits and dots, and the error `resolve_one`
/// reports for a token naming no known center or market.
///
/// # Panics
///
/// If the process-wide memo's lock is poisoned — that is, if another thread
/// panicked while holding it. The memo guards a cache of built calendars and
/// nothing else, so a poisoned lock means an earlier failure elsewhere.
pub fn lookup(s: &str) -> Result<Arc<dyn Calendar>, CalendarParseError> {
    if !s.contains(',') {
        let code = s.trim();
        if !is_well_formed_code(code) {
            return Err(CalendarParseError::Malformed(s.to_string()));
        }
        return resolve_one(code);
    }
    if let Some(hit) = composite_cache()
        .read()
        .expect("calendar cache poisoned")
        .get(s)
    {
        return Ok(Arc::clone(hit));
    }
    // Build outside the lock; a first-sight race builds twice and keeps the
    // first insert (functionally identical calendars either way). An ingest
    // landing during the build may have read past it, so that build is
    // returned but not kept: kept, it would outlive the ingest's eviction.
    let generation = INGEST_GENERATION.load(Ordering::Acquire);
    let built = join(s)?;
    let mut cache = composite_cache().write().expect("calendar cache poisoned");
    if INGEST_GENERATION.load(Ordering::Acquire) != generation {
        return Ok(built);
    }
    Ok(Arc::clone(cache.entry(s.into()).or_insert(built)))
}

/// Resolves a center code to a calendar, panicking on a wiring error.
///
/// For index and template builders whose center codes are compile-time
/// constants. A bad code is a wiring bug, surfaced fast and caught by the
/// registry round-trip tests rather than returned as a recoverable error.
///
/// # Panics
///
/// If `code` names no calendar, quoting it and the underlying error. That is
/// the point of this entry point: callers pass compile-time constants, so a
/// miss is a wiring bug rather than a recoverable input error.
pub fn center(code: &str) -> Arc<dyn Calendar> {
    lookup(code).unwrap_or_else(|e| panic!("unknown calendar center {code:?}: {e}"))
}

/// Resolves a single token to a calendar: a bare FpML code (or alias) yields the
/// jurisdiction settlement calendar; a qualified `BASE.SUFFIX` code (or a market
/// alias such as `nyse`) yields the market calendar. A calendar ingested under
/// the code — or under the canonical code an alias spells — answers first.
fn resolve_one(code: &str) -> Result<Arc<dyn Calendar>, CalendarParseError> {
    if let Some(rule_based) = resolve_reserved(code) {
        return Ok(rule_based);
    }
    // Nothing ingested is the common case, and it costs one atomic load: the
    // binding table's lock is never touched by a process that ingests nothing.
    // A shipped code's override is answered by its enum's own `calendar()`, so
    // only a code no shipped centre spells is looked up here.
    if ANY_INGESTED.load(Ordering::Acquire)
        && let Some(bound) = ingested(&code.to_ascii_uppercase())
    {
        return Ok(bound);
    }
    // A qualified `BASE.SUFFIX` code is never a business center, so it skips
    // that parse — whose miss costs an upper-cased copy and an error string on
    // a path every SOFR template and index constructor walks.
    if !code.contains('.')
        && let Ok(bc) = code.parse::<BusinessCenter>()
    {
        return Ok(bc.calendar());
    }
    if let Ok(mc) = code.parse::<MarketCalendar>() {
        return Ok(mc.calendar());
    }
    Err(CalendarParseError::UnknownCenter(code.to_string()))
}

/// The calendar bindings ingested this process: canonical code → calendar.
type Bindings = RwLock<HashMap<String, Arc<dyn Calendar>>>;

fn bindings() -> &'static Bindings {
    static BINDINGS: OnceLock<Bindings> = OnceLock::new();
    BINDINGS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Whether any calendar has been ingested — the guard that keeps the binding
/// table off the resolution path of a process that never ingests.
static ANY_INGESTED: AtomicBool = AtomicBool::new(false);

/// Bumped, under the composite cache's lock, by every ingest and clear: a
/// composite built across a bump is not cached.
static INGEST_GENERATION: AtomicU64 = AtomicU64::new(0);

/// The calendar ingested under the canonical `code`, if any — what a shipped
/// centre's or market's own `calendar()` answers before its table, so every
/// path that reaches a shipped calendar honours an override.
pub(super) fn bound(code: &str) -> Option<Arc<dyn Calendar>> {
    if ANY_INGESTED.load(Ordering::Acquire) {
        ingested(code)
    } else {
        None
    }
}

fn ingested(code: &str) -> Option<Arc<dyn Calendar>> {
    bindings()
        .read()
        .expect("calendar bindings poisoned")
        .get(code)
        .cloned()
}

/// The canonical code a lookup token resolves under: an alias of a shipped
/// centre or market reads as that centre's code, anything else upper-cased.
fn canonical_code(token: &str) -> String {
    let token = token.trim();
    if !token.contains('.')
        && let Ok(bc) = token.parse::<BusinessCenter>()
    {
        return bc.code().to_owned();
    }
    if let Ok(mc) = token.parse::<MarketCalendar>() {
        return mc.code().to_owned();
    }
    token.to_ascii_uppercase()
}

/// Whether a token is a well-formed calendar code: non-empty after trimming
/// and made only of ASCII letters, digits and dots. This one rule decides what
/// `lookup` accepts as a member and what `ingest_calendar` accepts as a code,
/// so a stray character is refused the same way wherever it appears.
fn is_well_formed_code(token: &str) -> bool {
    let token = token.trim();
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.')
}

/// A calendar stated as data, for ingestion: the code it binds, the holidays
/// it closes, and the weekdays that are not business days.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarSpec {
    /// The code the calendar binds — a new one, or a shipped centre's to
    /// override it.
    pub code: String,
    /// The dates closed beyond the weekend.
    pub holidays: Vec<Date>,
    /// Indexed Monday = 0 .. Sunday = 6; `true` marks a weekend day.
    pub weekmask: [bool; 7],
}

impl CalendarSpec {
    /// A spec closing `holidays` on a Saturday–Sunday weekend.
    #[must_use]
    pub fn new(code: impl Into<String>, holidays: Vec<Date>) -> Self {
        CalendarSpec {
            code: code.into(),
            holidays,
            weekmask: [false, false, false, false, false, true, true],
        }
    }

    /// This spec on another weekend.
    #[must_use]
    pub fn with_weekmask(mut self, weekmask: [bool; 7]) -> Self {
        self.weekmask = weekmask;
        self
    }
}

/// Why a calendar could not be ingested.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CalendarIngestError {
    /// The code is empty or is not one token of letters, digits and dots.
    Malformed(String),
    /// Every day of the week is a weekend, so no day is a business day and
    /// rolling to one never ends.
    NoBusinessDay(String),
    /// The code is one of the reserved rule-based codes, which never rebind.
    Reserved {
        /// The code as given.
        code: String,
        /// The reserved codes.
        reserved: Vec<&'static str>,
    },
}

impl std::fmt::Display for CalendarIngestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalendarIngestError::Malformed(code) => {
                write!(
                    f,
                    "a calendar code is one token of letters, digits and dots: {code:?}"
                )
            }
            CalendarIngestError::NoBusinessDay(code) => {
                write!(f, "{code:?} makes every day of the week a weekend")
            }
            CalendarIngestError::Reserved { code, reserved } => write!(
                f,
                "{code:?} is a reserved calendar code and cannot be ingested; reserved: {}",
                reserved.join(", ")
            ),
        }
    }
}

impl std::error::Error for CalendarIngestError {}

/// Binds `spec.code` to a calendar built from `spec`, process-wide.
///
/// The binding **overrides**: a code already ingested is replaced, and a
/// shipped centre or market of the same code (or one its alias spells) is
/// shadowed — always, with no refusal. Every memoised composite naming the code
/// is dropped, so every resolution afterwards answers with the ingested
/// calendar.
///
/// No calendar anyone holds changes: a product drafted before the ingest keeps
/// the handle it resolved and the dates it rolled. Ingest calendars **before**
/// drafting the trades that should roll on them.
///
/// # Errors
/// [`CalendarIngestError`] for an empty or compound code, or a reserved one.
///
/// # Panics
/// If a calendar lock is poisoned by a panic elsewhere.
pub fn ingest_calendar(spec: &CalendarSpec) -> Result<(), CalendarIngestError> {
    let raw = spec.code.trim();
    if !is_well_formed_code(raw) {
        return Err(CalendarIngestError::Malformed(spec.code.clone()));
    }
    if resolve_reserved(raw).is_some() {
        return Err(CalendarIngestError::Reserved {
            code: spec.code.clone(),
            reserved: reserved_codes().to_vec(),
        });
    }
    if spec.weekmask.iter().all(|weekend| *weekend) {
        return Err(CalendarIngestError::NoBusinessDay(spec.code.clone()));
    }
    let code = canonical_code(raw);
    let holidays: HashSet<Date> = spec.holidays.iter().copied().collect();
    let calendar: Arc<dyn Calendar> =
        Arc::new(DataCalendar::new(code.clone(), holidays, spec.weekmask));
    // Bind first, then drop the composites: a racing reader sees the old joint
    // calendar or a fresh build over the new binding, never a torn one.
    bindings()
        .write()
        .expect("calendar bindings poisoned")
        .insert(code.clone(), calendar);
    ANY_INGESTED.store(true, Ordering::Release);
    let mut cache = composite_cache().write().expect("calendar cache poisoned");
    INGEST_GENERATION.fetch_add(1, Ordering::AcqRel);
    cache.retain(|expression, _| !expression.split(',').any(|t| canonical_code(t) == code));
    Ok(())
}

/// Ingests every spec in order; a later spec for the same code wins.
///
/// # Errors
/// The first spec refused, naming it; specs before it stay ingested.
pub fn ingest_calendars(specs: &[CalendarSpec]) -> Result<(), CalendarIngestError> {
    specs.iter().try_for_each(ingest_calendar)
}

/// The codes ingested this process, sorted — what a run records to say which
/// calendars it overrode or added.
///
/// # Panics
/// If the binding lock is poisoned by a panic elsewhere.
#[must_use]
pub fn ingested_calendars() -> Vec<String> {
    let mut codes: Vec<String> = bindings()
        .read()
        .expect("calendar bindings poisoned")
        .keys()
        .cloned()
        .collect();
    codes.sort();
    codes
}

/// Drops every ingested binding and every memoised composite — for tests that
/// ingest, which share one process-global table.
#[doc(hidden)]
pub fn clear_ingested_calendars() {
    bindings()
        .write()
        .expect("calendar bindings poisoned")
        .clear();
    ANY_INGESTED.store(false, Ordering::Release);
    let mut cache = composite_cache().write().expect("calendar cache poisoned");
    INGEST_GENERATION.fetch_add(1, Ordering::AcqRel);
    cache.clear();
}

/// The two rule-based calendars, reachable by a reserved code so that the whole
/// substrate is namable in one expression language.
///
/// `EVERYDAY` is the calendar on which every day is a business day; `WEEKDAYS`
/// the one on which only weekends are not. Both are longer than four characters
/// and carry no dot, so neither can collide with the four-character FpML code
/// space or a qualified `BASE.SUFFIX` market code. They join like any other
/// code — `"GBLO,WEEKDAYS"` is London closed on its own holidays and every
/// weekend.
fn resolve_reserved(code: &str) -> Option<Arc<dyn Calendar>> {
    // Compared without normalizing: `normalize` allocates a `String`, and this
    // runs on every single-code resolution — including `center`, which every
    // template constructor walks. A plain word has no separators to strip, so
    // a case-insensitive compare is the whole of the normalization that
    // matters here, and it allocates nothing.
    let [everyday, weekdays] = reserved_codes();
    if code.eq_ignore_ascii_case(everyday) {
        return Some(Arc::new(super::NullCalendar));
    }
    if code.eq_ignore_ascii_case(weekdays) {
        return Some(Arc::new(super::WeekendsOnly));
    }
    None
}

/// The reserved codes [`lookup`] resolves ahead of the registry, for a
/// rejection to name alongside the registered centres. The one place the
/// spellings are written: [`resolve_reserved`] and the ingestion guard both
/// read them from here, so what is advertised is what resolves.
pub(crate) fn reserved_codes() -> [&'static str; 2] {
    ["EVERYDAY", "WEEKDAYS"]
}

/// Resolves a comma-separated list to a single calendar (joining by union of
/// holidays when there is more than one member).
fn join(s: &str) -> Result<Arc<dyn Calendar>, CalendarParseError> {
    let mut members: Vec<Arc<dyn Calendar>> = Vec::new();
    for code in s.split(',') {
        let code = code.trim();
        if !is_well_formed_code(code) {
            return Err(CalendarParseError::Malformed(s.to_string()));
        }
        members.push(resolve_one(code)?);
    }
    if members.len() == 1 {
        return Ok(members.into_iter().next().unwrap());
    }
    Ok(Arc::new(JointCalendar::new(
        members,
        JointCalendarRule::JoinHolidays,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::Date;

    /// The two rule-based calendars are namable, and they join like any
    /// registry code.
    #[test]
    fn the_reserved_codes_resolve_and_compose() {
        let saturday = jiff::civil::Date::new(2026, 5, 30).unwrap();
        let christmas = jiff::civil::Date::new(2026, 12, 25).unwrap();

        // EVERYDAY: every day is a business day, weekend and holiday alike.
        let everyday = lookup("EVERYDAY").unwrap();
        assert!(everyday.is_business_day(saturday));
        assert!(everyday.is_business_day(christmas));

        // WEEKDAYS: only weekends are not.
        let weekdays = lookup("WEEKDAYS").unwrap();
        assert!(!weekdays.is_business_day(saturday));
        assert!(weekdays.is_business_day(christmas));

        // Case-insensitive, like every other code in the DSL.
        assert!(lookup("everyday").is_ok() && lookup("weekdays").is_ok());

        // They compose: a join with a jurisdiction takes that jurisdiction's
        // holidays.
        let joined = lookup("GBLO,EVERYDAY").unwrap();
        assert!(!joined.is_business_day(christmas));
        let joined = lookup("GBLO,WEEKDAYS").unwrap();
        assert!(!joined.is_business_day(christmas));
        assert!(!joined.is_business_day(saturday));
    }

    /// A rejection names what it would have taken — the reserved codes and
    /// every registered centre, read from the registry rather than restated.
    #[test]
    fn an_unknown_centre_names_the_accepted_set() {
        let Err(err) = lookup("XXZZ") else {
            panic!("an unregistered code resolved to a calendar")
        };
        let message = err.to_string();
        assert!(message.contains("XXZZ"), "{message}");
        for code in ["EVERYDAY", "WEEKDAYS", "GBLO", "USNY", "EUTA"] {
            assert!(message.contains(code), "{code} missing from {message}");
        }
        // Every advertised code is one the lookup accepts: the list cannot
        // promise something the resolver refuses.
        let mut accepted: Vec<&str> = reserved_codes().to_vec();
        accepted.extend(super::super::jurisdictions::registered_centers());
        for code in accepted {
            assert!(lookup(code).is_ok(), "{code} is advertised and refused");
        }
    }

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn single_code_resolves() {
        let cal = lookup("EUTA").unwrap();
        assert_eq!(cal.name(), "EUTA");
    }

    #[test]
    fn center_resolves_a_valid_code() {
        assert_eq!(center("USNY").name(), "USNY");
    }

    #[test]
    #[should_panic(expected = "unknown calendar center")]
    fn center_panics_on_unknown_code() {
        // Builders pass compile-time-constant center codes; a bad one is a wiring
        // bug surfaced fast rather than silently degrading to weekend-only.
        let _ = center("NOPE");
    }

    #[test]
    fn comma_unions_holidays() {
        // USNY closes Columbus Day 2024-10-14; EUTA does not. The join closes it.
        let joined = lookup("EUTA,USNY").unwrap();
        assert!(!joined.is_business_day(d(2024, 10, 14)));
        // EUTA closes 26 Dec (St Stephen's); USNY does not. Still closed.
        assert!(!joined.is_business_day(d(2024, 12, 26)));
    }

    #[test]
    fn malformed_strings_error() {
        // A code is one token of letters, digits and dots; the refusal names
        // the string as given.
        assert_eq!(
            lookup("GBLO/USNY").err(),
            Some(CalendarParseError::Malformed("GBLO/USNY".to_string()))
        );
        assert_eq!(
            lookup("GBLO USNY").err(),
            Some(CalendarParseError::Malformed("GBLO USNY".to_string()))
        );
        assert!(lookup("EUTA,,GBLO").is_err()); // empty member
        assert!(lookup("NOPE").is_err()); // unknown center
    }

    /// The shape rule is one function, applied to a single code, to each
    /// member of a join, and to an ingested code alike.
    #[test]
    fn the_code_shape_rule_is_one_rule() {
        for ok in ["GBLO", "USNY.NYSE", "xglf", " EUTA "] {
            assert!(is_well_formed_code(ok), "{ok:?}");
        }
        for bad in ["", "   ", "GBLO/USNY", "GBLO USNY", "GB-LO"] {
            assert!(!is_well_formed_code(bad), "{bad:?}");
        }
        // A bad member fails the join by the same rule, naming the expression.
        assert_eq!(
            lookup("EUTA,GB/LO").err(),
            Some(CalendarParseError::Malformed("EUTA,GB/LO".to_string()))
        );
        assert!(lookup("EUTA,USNY").is_ok());
    }

    #[test]
    fn qualified_market_code_resolves() {
        // A qualified BASE.SUFFIX resolves to the market calendar: NYSE closes
        // Good Friday 2024-03-29; bare USNY (settlement) does not.
        let nyse = lookup("USNY.NYSE").unwrap();
        assert_eq!(nyse.name(), "USNY.NYSE");
        assert!(!nyse.is_business_day(d(2024, 3, 29)));
        assert!(lookup("USNY").unwrap().is_business_day(d(2024, 3, 29)));
    }

    #[test]
    fn fpml_centres_without_their_own_data_resolve_to_their_market() {
        // FpML USGS is the government securities business day; CNBE, Beijing,
        // reads as the national interbank calendar.
        assert_eq!(lookup("USGS").unwrap().name(), "USNY.GOVBOND");
        assert_eq!(lookup("CNBE").unwrap().name(), "CNSH.IB");
        assert!(!lookup("CNBE,USNY").unwrap().is_business_day(d(2024, 10, 1)));
    }

    #[test]
    fn composite_lookup_is_memoized_to_a_shared_handle() {
        // Repeated composite lookups return the same Arc — the grid is built
        // at most once per expression — and classify identically to a fresh
        // (uncached) build.
        let a = lookup("EUTA,USNY").unwrap();
        let b = lookup("EUTA,USNY").unwrap();
        assert!(
            Arc::ptr_eq(&a, &b),
            "composite lookup must share its handle"
        );

        let fresh = join("EUTA,USNY").unwrap();
        let mut day = d(2024, 1, 1);
        while day < d(2026, 1, 1) {
            assert_eq!(a.is_business_day(day), fresh.is_business_day(day), "{day}");
            day = day.tomorrow().unwrap();
        }
    }

    #[test]
    fn concurrent_composite_lookups_are_consistent() {
        // Many threads resolving the same expression all receive functionally
        // identical calendars; no deadlock or panic.
        let handles: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    let cal = lookup("GBLO,USNY.NYSE").unwrap();
                    // Good Friday 2024 closes NYSE; the join must close it.
                    assert!(!cal.is_business_day(d(2024, 3, 29)));
                    cal.is_business_day(d(2024, 4, 1))
                })
            })
            .collect();
        let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(results.windows(2).all(|w| w[0] == w[1]));
    }

    #[test]
    fn qualified_code_composes_in_join() {
        // Qualified codes compose in a comma-join: NYSE ∪ EUTA closes both
        // Good Friday (NYSE) and 26 Dec (EUTA).
        let joined = lookup("USNY.NYSE,EUTA").unwrap();
        assert!(!joined.is_business_day(d(2024, 3, 29)));
        assert!(!joined.is_business_day(d(2024, 12, 26)));
    }
}
