//! The index registry — the single source for resolving an index code.
//!
//! Resolution unions a fixed set of built-in `static` tables with a
//! process-scoped overlay of indices registered at runtime via [`register_index`].
//! Custom registrations win over the built-ins; the overlay is never persisted.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

use super::{AnyIndex, IndexEntry, overnight, price, term};

/// Every kind's table, unioned. Lookup and enumeration scan these in order.
pub static INDEX_REGISTRY: &[&[IndexEntry]] = &[overnight::OVERNIGHT, term::TERM, price::PRICE];

/// Process-scoped overlay of custom indices, keyed by upper-cased code. Empty
/// unless [`register`] is called; consulted by [`lookup`] before the built-ins.
fn overlay() -> &'static RwLock<HashMap<String, AnyIndex>> {
    static OVERLAY: OnceLock<RwLock<HashMap<String, AnyIndex>>> = OnceLock::new();
    OVERLAY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// The built-in tables hashed by upper-cased code, built once on first use.
/// For duplicate codes the first entry in table order wins.
fn builtins() -> &'static HashMap<String, &'static IndexEntry> {
    static BUILTINS: OnceLock<HashMap<String, &'static IndexEntry>> = OnceLock::new();
    BUILTINS.get_or_init(|| {
        let mut map = HashMap::new();
        for table in INDEX_REGISTRY {
            for entry in *table {
                map.entry(entry.code.to_ascii_uppercase()).or_insert(entry);
            }
        }
        map
    })
}

/// The built-in tables hashed by upper-cased *display* name, built once on first
/// use — the name lives on the constructed index, not on the table row, so this
/// pays one construction per entry once per process rather than one per entry on
/// every lookup. Insertion order follows the table scan order, first entry
/// winning a duplicate name, as a linear scan of the tables would resolve it.
fn builtins_by_name() -> &'static HashMap<String, &'static IndexEntry> {
    static BY_NAME: OnceLock<HashMap<String, &'static IndexEntry>> = OnceLock::new();
    BY_NAME.get_or_init(|| {
        let mut map = HashMap::new();
        for table in INDEX_REGISTRY {
            for entry in *table {
                map.entry((entry.make)().name().to_ascii_uppercase())
                    .or_insert(entry);
            }
        }
        map
    })
}

/// Whether `code` names a built-in (statically registered) index.
fn is_builtin(code: &str) -> bool {
    builtins().contains_key(&code.to_ascii_uppercase())
}

/// Resolves an index `code` (case-insensitive) to its definition. Custom
/// (process-scoped) registrations take precedence over the built-in tables.
pub fn lookup(code: &str) -> Option<AnyIndex> {
    let key = code.to_ascii_uppercase();
    if let Some(found) = overlay().read().ok().and_then(|m| m.get(&key).cloned()) {
        return Some(found);
    }
    builtins().get(&key).map(|entry| (entry.make)())
}

/// Read the convention without allocating an owned index for every fixing.
/// Cache only built-ins. A runtime replacement, including a change of kind,
/// must still take precedence on every call.
pub(crate) fn price_months(
    code: &str,
    date: jiff::civil::Date,
    lag: u32,
    rule: Option<price::IndexInterpolation>,
) -> Option<(jiff::civil::Date, Option<(jiff::civil::Date, f64)>)> {
    static PRICES: OnceLock<HashMap<&'static str, super::PriceIndex>> = OnceLock::new();
    let upper;
    let key = if code.bytes().any(|b| b.is_ascii_lowercase()) {
        upper = code.to_ascii_uppercase();
        upper.as_str()
    } else {
        code
    };
    let months = |p: &super::PriceIndex| {
        p.observation_months_under(date, lag, rule.unwrap_or(p.interpolation))
    };
    if let Ok(custom) = overlay().read()
        && let Some(found) = custom.get(key)
    {
        return match found {
            AnyIndex::Price(p) => Some(months(p)),
            _ => None,
        };
    }
    PRICES
        .get_or_init(|| {
            price::PRICE
                .iter()
                .filter_map(|entry| {
                    let key = entry.code;
                    match (builtins().get(key)?.make)() {
                        AnyIndex::Price(p) => Some((key, p)),
                        _ => None,
                    }
                })
                .collect()
        })
        .get(key)
        .map(months)
}

/// Registers a custom index under `code` for the remainder of the process,
/// resolvable by [`lookup`] wherever a built-in is. Returns an error if `code`
/// already names a built-in index, or a previously registered custom index,
/// unless `replace` is set. Registrations are process-scoped and never persisted.
///
/// # Errors
///
/// A message naming `code` when it already names a built-in index, or an
/// already-registered custom one, and `replace` is not set. Shadowing is
/// possible but never accidental.
///
/// # Panics
///
/// If the overlay's lock is poisoned — that is, if another thread panicked
/// while holding it.
pub fn register_index(code: &str, kind: AnyIndex, replace: bool) -> Result<(), IndexRegistryError> {
    if is_builtin(code) && !replace {
        return Err(IndexRegistryError::BuiltIn(code.to_owned()));
    }
    let key = code.to_ascii_uppercase();
    let mut map = overlay()
        .write()
        .map_err(|_| IndexRegistryError::Poisoned)?;
    if map.contains_key(&key) && !replace {
        return Err(IndexRegistryError::Registered(code.to_owned()));
    }
    map.insert(key, kind);
    Ok(())
}

/// Resolves an index by its display name (case-insensitive) — e.g. `"SOFR"`
/// where [`lookup`] wants the code `"USD-SOFR"`. Custom (process-scoped)
/// registrations take precedence over the built-in tables; within each source
/// the first name match wins. Built for resolution keyed by free-form strings
/// (projection-curve keys) that may carry either a code or a name.
pub fn lookup_by_name(name: &str) -> Option<AnyIndex> {
    if let Ok(map) = overlay().read()
        && let Some(found) = map
            .values()
            .find(|kind| kind.name().eq_ignore_ascii_case(name))
    {
        return Some(found.clone());
    }
    builtins_by_name()
        .get(&name.to_ascii_uppercase())
        .map(|entry| (entry.make)())
}

/// Every registered index as `(kind, name, code)`.
pub fn index_codes() -> Vec<(&'static str, &'static str, &'static str)> {
    INDEX_REGISTRY
        .iter()
        .flat_map(|table| table.iter().map(|e| (e.kind, e.name, e.code)))
        .collect()
}

/// Why an index could not be registered.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IndexRegistryError {
    /// The code names a built-in index and `replace` was not asked for.
    BuiltIn(String),
    /// The code is already registered and `replace` was not asked for.
    Registered(String),
    /// Another thread panicked while holding the registry.
    Poisoned,
}

impl std::fmt::Display for IndexRegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BuiltIn(code) => write!(
                f,
                "index code {code:?} already names a built-in index; pass replace=true to shadow it"
            ),
            Self::Registered(code) => write!(
                f,
                "index code {code:?} is already registered; pass replace=true to replace it"
            ),
            Self::Poisoned => f.write_str("index registry lock poisoned"),
        }
    }
}

impl std::error::Error for IndexRegistryError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monthly_reads_follow_the_registry_and_runtime_replacements() {
        let date = jiff::civil::Date::constant(2028, 5, 15);
        for entry in price::PRICE {
            let AnyIndex::Price(p) = lookup(entry.code).unwrap() else {
                unreachable!()
            };
            for rule in [
                None,
                Some(price::IndexInterpolation::Month),
                Some(price::IndexInterpolation::Interpolated),
            ] {
                assert_eq!(
                    price_months(&entry.code.to_ascii_lowercase(), date, 3, rule),
                    Some(p.observation_months_under(date, 3, rule.unwrap_or(p.interpolation)))
                );
            }
        }
        let code = "ZZZ-OBSERVATION-TEST";
        register_index(code, lookup("EUR-HICPXT").unwrap(), false).unwrap();
        assert!(price_months(code, date, 3, None).unwrap().1.is_some());
        register_index(code, lookup("CHF-SARON").unwrap(), true).unwrap();
        assert!(price_months(code, date, 3, None).is_none());
    }

    /// A registered custom code resolves (case-insensitively) before falling
    /// through to the built-in tables.
    #[test]
    fn registered_custom_code_resolves() {
        // SARON's overnight definition stands in for a bespoke index.
        let kind = lookup("CHF-SARON").expect("built-in resolves");
        register_index("ZZZ-TEST-RFR", kind, false).expect("fresh code registers");
        assert!(matches!(
            lookup("zzz-test-rfr"),
            Some(AnyIndex::Overnight(_))
        ));
    }

    /// The hashed built-in map selects the same entry as the linear scan for
    /// every registered code in every case variant.
    #[test]
    fn hashed_builtins_match_the_scan_for_every_code_and_case() {
        let scan = |code: &str| -> Option<&'static IndexEntry> {
            for table in INDEX_REGISTRY {
                for entry in *table {
                    if entry.code.eq_ignore_ascii_case(code) {
                        return Some(entry);
                    }
                }
            }
            None
        };
        for (_, _, code) in index_codes() {
            let expected = scan(code).expect("registered code scans");
            for variant in [code.to_ascii_uppercase(), code.to_ascii_lowercase()] {
                let got = builtins().get(&variant.to_ascii_uppercase()).copied();
                assert!(
                    got.is_some_and(|e| std::ptr::eq(e, expected)),
                    "code {variant} resolves to a different entry than the scan"
                );
                assert!(is_builtin(&variant), "code {variant} is built-in");
                assert!(lookup(&variant).is_some(), "code {variant} resolves");
            }
        }
        assert!(lookup("no-such-index").is_none());
        assert!(!is_builtin("no-such-index"));
    }

    /// A bare index *name* is the forward-curve key, and several tenors share
    /// one: `lookup_by_name` keeps the first row carrying the name, so the
    /// benchmark tenor must be the first row of its family. Adding a tenor above
    /// it re-tenors every bare-name consumer with no error — the symptom is a
    /// plausible non-zero tenor basis between two legs that should coincide.
    #[test]
    fn a_bare_name_resolves_to_its_benchmark_tenor() {
        // EURIBOR is the family with several rows, so it is the one that
        // exercises first-row-wins; the others pin that a bare name resolves.
        assert!(lookup("EUR-EURIBOR-1M").is_some() && lookup("EUR-EURIBOR-6M").is_some());
        for (name, tenor) in [("EURIBOR", 3), ("STIBOR", 3), ("SOFR-TERM", 3)] {
            let Some(AnyIndex::Ibor(i)) = lookup_by_name(name) else {
                panic!("bare name {name:?} resolves to a term index");
            };
            assert_eq!(
                (i.tenor.multiplier, i.tenor.unit),
                (tenor, crate::statics::time::period::PeriodUnit::Month),
                "bare name {name:?} must resolve to its benchmark tenor; a row \
                 added above it in the table silently re-tenors every consumer"
            );
        }
    }

    /// EONIA resolves, historical as it is, on its published conventions.
    #[test]
    fn eonia_resolves_as_a_historical_overnight_index() {
        let Some(AnyIndex::Overnight(eonia)) = lookup("EUR-EONIA") else {
            panic!("EUR-EONIA is an overnight index")
        };
        assert_eq!(eonia.name, "EONIA");
        assert_eq!(eonia.currency, "EUR");
        assert_eq!(
            eonia.day_count,
            crate::statics::daycounts::DayCountFraction::Act360
        );
        assert_eq!(eonia.publication_lag_days, 0);
    }

    /// Registering over a built-in code is rejected unless `replace` is set.
    #[test]
    fn shadowing_a_builtin_is_rejected_without_replace() {
        let kind = lookup("EUR-ESTR").expect("built-in resolves");
        assert!(register_index("USD-SOFR", kind.clone(), false).is_err());
        // Re-registering a fresh custom code twice needs `replace` the second time.
        register_index("ZZZ-DUP-RFR", kind.clone(), false).expect("first registration");
        assert!(register_index("ZZZ-DUP-RFR", kind.clone(), false).is_err());
        register_index("ZZZ-DUP-RFR", kind, true).expect("replace succeeds");
    }
}
