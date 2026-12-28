//! Observed index fixings.
//!
//! A published fixing is a market observation, not a contract term, so it is
//! differentiable like any other market input: a coupon whose reset has already
//! happened still carries a sensitivity to the number that reset *at*. That is
//! the line this layer draws — the trade holds which index it references and on
//! what date, and the market holds what the index printed.

use std::borrow::Cow;
use std::sync::Arc;

use jiff::civil::Date;

use super::{MarketDataError, UnknownFixingIndexError};
use crate::core::scalar::Scalar;

/// What an observation may be keyed under.
///
/// A fixing key is a string in the rate-index namespace — the same namespace a
/// projection curve is keyed by, and it reaches
/// [`FixingStore::from_observations_checked`] the same two ways the market's
/// `ProjectionKey` distinguishes:
///
/// - **A code a caller typed** is where a typo enters. It is checked against
///   the registry, and one that is not a registered code in its registered
///   casing is refused naming the registered set. The casing matters here in a
///   way a *resolving* lookup forgives: the store matches its keys literally,
///   so a spelling the registry would resolve but no coupon carries is still a
///   key nothing will ever read.
/// - **An index value** has already established what it is. There is no typo
///   to catch, so no lookup happens and the observation is stored under the
///   name a leg on that index would carry. This is what lets a caller publish
///   fixings for an index they built rather than resolved, without registering
///   it first.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FixingKey {
    /// A string naming an index, to be checked against the registry.
    Typed(String),
    /// The key of an index that is already in hand.
    Resolved(String),
}

impl FixingKey {
    /// The string this key stores under.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            FixingKey::Typed(s) | FixingKey::Resolved(s) => s,
        }
    }
}

impl From<&str> for FixingKey {
    fn from(s: &str) -> Self {
        FixingKey::Typed(s.to_owned())
    }
}

impl From<String> for FixingKey {
    fn from(s: String) -> Self {
        FixingKey::Typed(s)
    }
}

impl From<&crate::statics::indices::IborIndex> for FixingKey {
    fn from(i: &crate::statics::indices::IborIndex) -> Self {
        FixingKey::Resolved(i.code())
    }
}

impl From<&crate::statics::indices::OvernightIndex> for FixingKey {
    fn from(i: &crate::statics::indices::OvernightIndex) -> Self {
        // `code()`, not `name` — a coupon reads its fixing under the registry
        // code `"USD-SOFR"`, never the bare `"SOFR"`, exactly as the market's
        // `ProjectionKey` keys a curve.
        FixingKey::Resolved(i.code())
    }
}

impl From<&crate::statics::indices::AnyIndex> for FixingKey {
    fn from(i: &crate::statics::indices::AnyIndex) -> Self {
        FixingKey::Resolved(fixing_code(i))
    }
}

/// The key an index's fixings are stored and read under — a coupon's own
/// `index` field, which the two rate kinds write as their registry `code()`.
fn fixing_code(i: &crate::statics::indices::AnyIndex) -> String {
    use crate::statics::indices::AnyIndex;
    match i {
        AnyIndex::Ibor(x) => x.code(),
        AnyIndex::Overnight(x) => x.code(),
        // A price index's prints are this store's fixings too — an inflation
        // swap or linker reads them under the code it was built with — so the
        // registered code is the publishable spelling, as for a rate index.
        AnyIndex::Price(x) => x.code(),
        // An FX index already carries its store key as its name.
        fx @ AnyIndex::Fx(_) => fx.name().to_owned(),
    }
}

/// Whether `key` is a well-formed FX fixing key: `"FX-{BASE}{QUOTE}"` with
/// both halves real currency codes, the spelling
/// [`FxIndex::canonical_name`](crate::statics::indices::fx::FxIndex::canonical_name)
/// produces.
///
/// **The FX namespace rule, stated once.** FX fixings are a distinct namespace
/// with no registry behind it — the index registry holds rate and price
/// indices only — so an FX key is checked for its *shape* rather than for
/// membership. This is a recorded exemption, not an unchecked path: a key that
/// is neither a registered rate index nor of this shape is refused. Retirable
/// the day an FX index registry exists, at which point membership replaces
/// shape here.
fn is_well_formed_fx_key(key: &str) -> bool {
    let Some(pair) = key.strip_prefix("FX-") else {
        return false;
    };
    let (Some(base), Some(quote)) = (pair.get(..3), pair.get(3..)) else {
        return false;
    };
    base.parse::<crate::statics::money::Currency>().is_ok()
        && quote.parse::<crate::statics::money::Currency>().is_ok()
}

/// Clean bond prices per 100 face on a TRS reset date.
pub(crate) fn is_bond_price_key(key: &str) -> bool {
    key.strip_prefix("BOND-")
        .is_some_and(|name| !name.trim().is_empty() && name == name.trim())
}

/// Whether `key` names an equity's price fixing: `EQ-` and
/// the equity's name. Like FX, a namespace with no registry behind it.
fn is_equity_key(key: &str) -> bool {
    key.strip_prefix("EQ-").is_some_and(|name| !name.is_empty())
}

/// The fixing key an equity's historical prices publish under.
#[must_use]
pub(crate) fn equity_key(name: &str) -> String {
    format!("EQ-{name}")
}

/// Whether `key` names an equity's dividends: `DIV-` and the equity's name,
/// each print dated on its ex-date. A namespace with no registry, as `EQ-` is.
fn is_dividend_key(key: &str) -> bool {
    key.strip_prefix("DIV-")
        .is_some_and(|name| !name.is_empty())
}

/// The fixing key an equity's dividends publish under, one print per ex-date.
#[must_use]
pub(crate) fn dividend_key(name: &str) -> String {
    format!("DIV-{name}")
}

/// Whether `key` names a swap index as
/// [`SwapIndex::code`](crate::market::cms::SwapIndex::code) writes it: a
/// registered fixed-versus-IBOR swap template's code in its registered
/// casing, a hyphen, and the tenor in its largest exact unit
/// (`"EUR-EURIBOR-6M-IRS-10Y"`). A CMS coupon reads its print under that
/// key, so membership is checked through the template registry, as a rate
/// index's is through the index registry.
fn is_swap_index_key(key: &str) -> bool {
    use crate::statics::templates::{AnyTemplate, registry};
    let Some((template, tenor)) = key.rsplit_once('-') else {
        return false;
    };
    let Ok(period) = tenor.parse::<crate::statics::time::period::Period>() else {
        return false;
    };
    matches!(registry::lookup(template), Some(AnyTemplate::Vanilla(t)) if t.name == template)
        && period.normalize().to_string() == tenor
}

/// Published fixings, keyed by index and date.
///
/// Keys are held sorted rather than hashed, which buys three things: the free
/// parameters have a stable index a risk ladder can key a row by, two stores
/// built from the same observations compare equal regardless of insertion order,
/// and a lookup binary-searches a borrowed `&str` without allocating one.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FixingStore {
    /// Sorted, index-aligned with `rates`. Shared: a store is never edited in
    /// place, so a copy of a market copies a handle, not the prints.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    keys: Arc<Keys>,
    /// The free parameters, in key order.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    rates: Arc<Vec<f64>>,
}

/// A store's keys: each index's name once, sorted, and per print the name's
/// place in that list beside its date. The names sort as their text does, so
/// the places sort the prints as `(name, date)` would.
///
/// A copy of the keys — the first edit of a store a copied market shares —
/// copies a few names and plain numbers, not one shared name per print.
#[derive(Clone, Debug, Default, PartialEq)]
struct Keys {
    /// Every index holding a print, sorted, each once.
    names: Vec<Arc<str>>,
    /// Per print, its index's place in `names` and its date, sorted.
    at: Vec<(u32, Date)>,
}

impl Keys {
    /// `index`'s place among the names, if it holds a print.
    fn id(&self, index: &str) -> Option<u32> {
        self.names
            .binary_search_by(|name| (**name).cmp(index))
            .ok()
            .map(place)
    }

    /// Appends `(index, date)`, which sorts after every key held — how a
    /// build from sorted prints fills the keys.
    fn push(&mut self, index: &str, date: Date) {
        if self.names.last().is_none_or(|last| **last != *index) {
            self.names.push(Arc::from(index));
        }
        self.at.push((place(self.names.len() - 1), date));
    }

    /// Inserts `(index, date)`, not held, where it sorts; where it went.
    fn insert(&mut self, index: &str, date: Date) -> usize {
        let id = match self.names.binary_search_by(|name| (**name).cmp(index)) {
            Ok(id) => place(id),
            Err(id) => {
                // A new name moves the places of the names after it.
                self.names.insert(id, Arc::from(index));
                let id = place(id);
                for (held, _) in &mut self.at {
                    if *held >= id {
                        *held += 1;
                    }
                }
                id
            }
        };
        let at = self.at.partition_point(|key| *key < (id, date));
        self.at.insert(at, (id, date));
        at
    }

    /// Removes the key at `at`, and its index's name with its last print.
    fn remove(&mut self, at: usize) {
        let (id, _) = self.at.remove(at);
        let kept = [at.checked_sub(1), Some(at)]
            .into_iter()
            .flatten()
            .any(|i| self.at.get(i).is_some_and(|(held, _)| *held == id));
        if !kept {
            self.names.remove(id as usize);
            for (held, _) in &mut self.at {
                if *held > id {
                    *held -= 1;
                }
            }
        }
    }

    /// Every key in order, each name as the keys share it.
    fn iter(&self) -> impl Iterator<Item = (&Arc<str>, Date)> {
        self.at
            .iter()
            .map(|(id, date)| (&self.names[*id as usize], *date))
    }
}

/// A place among a store's names as the keys hold it.
fn place(id: usize) -> u32 {
    u32::try_from(id).expect("a store holds fewer than 2³² indices")
}

/// Saved as the `(name, date)` list the keys stand for, the layout a list
/// of shared names beside dates writes; read back from it.
#[cfg(feature = "serde")]
impl crate::persist::Dates for Keys {
    fn write<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        /// One key written as a `(name, date)` pair is.
        struct Pair<'a>(&'a Arc<str>, Date);
        impl serde::Serialize for Pair<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                crate::persist::Dates::write(&(Arc::clone(self.0), self.1), serializer)
            }
        }
        serializer.collect_seq(self.iter().map(|(name, date)| Pair(name, date)))
    }

    fn read<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let pairs = <Vec<(Arc<str>, Date)> as crate::persist::Dates>::read(deserializer)?;
        let mut keys = Self::default();
        for (name, date) in &pairs {
            keys.push(name, *date);
        }
        Ok(keys)
    }
}

impl FixingStore {
    /// An empty store.
    ///
    /// **Empty is not absent.** A valuation carrying an empty store reads no
    /// past fixing and reports one that is missing; a valuation carrying no
    /// store at all cannot tell the two apart. The distinction is what makes a
    /// missing historical reset observable rather than silently projected.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a store from `(index, date, rate)` observations.
    ///
    /// # Errors
    /// [`MarketDataError::Malformed`] if a rate is not finite, or if the same
    /// index and date are supplied twice with different rates — one
    /// observation cannot have printed two numbers.
    pub fn from_observations(observations: &[(&str, Date, f64)]) -> Result<Self, MarketDataError> {
        let mut ordered: std::collections::BTreeMap<(String, Date), f64> =
            std::collections::BTreeMap::new();
        for (index, date, rate) in observations {
            if !rate.is_finite() {
                return Err(MarketDataError::Malformed(
                    "a published fixing must be a finite number",
                ));
            }
            let key = ((*index).to_owned(), *date);
            if let Some(existing) = ordered.get(&key)
                && (existing - rate).abs() > f64::EPSILON
            {
                return Err(MarketDataError::Malformed(
                    "the same index and date were published with two different rates",
                ));
            }
            ordered.insert(key, *rate);
        }
        let mut keys = Keys {
            names: Vec::new(),
            at: Vec::with_capacity(ordered.len()),
        };
        let mut rates = Vec::with_capacity(ordered.len());
        for ((index, date), rate) in ordered {
            keys.push(&index, date);
            rates.push(rate);
        }
        Ok(Self {
            keys: Arc::new(keys),
            rates: Arc::new(rates),
        })
    }

    /// Builds a store from `(key, date, rate)` observations, refusing a typed
    /// key the registry does not carry.
    ///
    /// The checked form of [`from_observations`](Self::from_observations),
    /// mirroring the market's `with_projection_checked` for the same
    /// namespace: a fixing published under a spelling no coupon reads is
    /// accepted, kept, and never matched — the store matches literally — so
    /// the mistype is caught where the observation is published rather than
    /// surfacing much later, elsewhere, as a missing fixing (or, where the
    /// fixing is not required, surfacing never).
    ///
    /// A [`FixingKey::Typed`] spelling must be a registered index code **in
    /// its registered casing**, a well-formed FX key (see
    /// `is_well_formed_fx_key` — FX fixings are a namespace with no registry
    /// behind it, checked for shape), an equity key (`EQ-<NAME>`), a dividend
    /// key (`DIV-<NAME>`), a clean bond price (`BOND-<NAME>`), or a swap index key (see `is_swap_index_key` — a
    /// registered swap template and a tenor). A [`FixingKey::Resolved`] key
    /// came from an index value and no lookup happens: nothing must be
    /// registered to publish a fixing.
    ///
    /// # Errors
    /// [`MarketDataError::UnknownFixingIndex`] naming the offending
    /// observation's key and date and the registered codes;
    /// [`MarketDataError::Malformed`] as
    /// [`from_observations`](Self::from_observations).
    pub fn from_observations_checked(
        observations: &[(FixingKey, Date, f64)],
    ) -> Result<Self, MarketDataError> {
        use crate::statics::indices::registry;
        for (key, date, _) in observations {
            let FixingKey::Typed(spelling) = key else {
                continue;
            };
            // The registry's lookup resolves case-insensitively, but the store
            // matches literally and a coupon carries the registered casing —
            // so only the exact code is a key anything will read.
            let registered =
                registry::lookup(spelling).is_some_and(|ix| fixing_code(&ix) == *spelling);
            if !registered
                && !is_well_formed_fx_key(spelling)
                && !is_bond_price_key(spelling)
                && !is_equity_key(spelling)
                && !is_dividend_key(spelling)
                && !is_swap_index_key(spelling)
            {
                return Err(MarketDataError::UnknownFixingIndex(Box::new(
                    UnknownFixingIndexError {
                        index: spelling.clone(),
                        date: *date,
                        known: registry::index_codes()
                            .into_iter()
                            .map(|(_, _, code)| code.to_owned())
                            .collect(),
                    },
                )));
            }
        }
        let observations: Vec<(&str, Date, f64)> = observations
            .iter()
            .map(|(key, date, rate)| (key.as_str(), *date, *rate))
            .collect();
        Self::from_observations(&observations)
    }

    /// The free parameters — one published rate per observation, in key order.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.rates
    }

    /// How many observations the store holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rates.len()
    }

    /// Whether the store holds no observations.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rates.is_empty()
    }

    /// The `(index, date)` each parameter belongs to, in parameter order — how a
    /// risk ladder labels a fixing row.
    #[must_use]
    pub fn parameter_keys(&self) -> Vec<(&str, Date)> {
        self.parameter_key_iter().collect()
    }

    /// [`parameter_keys`](Self::parameter_keys) one at a time, for a walk that
    /// only compares them and so has no list to build.
    pub(crate) fn parameter_key_iter(&self) -> impl Iterator<Item = (&str, Date)> {
        self.keys.iter().map(|(k, d)| (&**k, d))
    }

    /// [`parameter_key_iter`](Self::parameter_key_iter) with each index's
    /// name as the store shares it, so a label takes a handle, not a copy.
    pub(crate) fn shared_key_iter(&self) -> impl Iterator<Item = (&Arc<str>, Date)> {
        self.keys.iter()
    }

    /// Where `(index, date)` sits in the parameter vector, if it was published.
    fn position(&self, index: &str, date: Date) -> Option<usize> {
        let id = self.keys.id(index)?;
        self.keys.at.binary_search(&(id, date)).ok()
    }

    /// [`position`](Self::position) for a walk over consecutive days of one
    /// index: the keys after `cursor` are tried first, and the search runs
    /// only where the cursor cannot answer. The answer is `position`'s, for a
    /// cursor at a key of `index`.
    ///
    /// The keys sort by name then date, so `(index, date)` for a date after
    /// the cursor's is, if held, among the keys just after it. A walk that
    /// skips a printed day — a holiday of the coupon's calendar the store
    /// holds a print for — or asks for a day not printed yet finds the
    /// answer a few keys on instead of searching the whole store by name.
    fn position_from(&self, index: &str, date: Date, cursor: Option<usize>) -> Option<usize> {
        /// How far past the cursor to look before searching.
        const AHEAD: usize = 8;
        if let Some(at) = cursor
            && let Some(&(held, held_date)) = self.keys.at.get(at)
            && held_date < date
        {
            for (step, &(k, d)) in self.keys.at[at + 1..].iter().take(AHEAD).enumerate() {
                // The cursor is the walk's own, so its key is `index`'s, and a
                // key at the same name's place is too, with no text compared.
                // Past the index's last key, or past `date`, the store does
                // not hold it.
                if k != held || d > date {
                    return None;
                }
                if d == date {
                    return Some(at + 1 + step);
                }
            }
        }
        self.position(index, date)
    }

    /// Sets `(index, date)` to read `value`, or removes it for `None`,
    /// keeping the keys sorted. In place when no other copy shares the store;
    /// otherwise the first edit takes a copy of its own.
    pub(crate) fn set(&mut self, index: &str, date: Date, value: Option<f64>) {
        match (self.position(index, date), value) {
            (Some(at), Some(rate)) => Arc::make_mut(&mut self.rates)[at] = rate,
            (Some(at), None) => {
                Arc::make_mut(&mut self.keys).remove(at);
                Arc::make_mut(&mut self.rates).remove(at);
            }
            (None, Some(rate)) => {
                let at = Arc::make_mut(&mut self.keys).insert(index, date);
                Arc::make_mut(&mut self.rates).insert(at, rate);
            }
            (None, None) => {}
        }
    }

    /// This store lifted into mode `R`.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FixingsView<'_, R> {
        FixingsView {
            data: self,
            params: R::lift(&self.rates),
        }
    }

    /// This store lifted into mode `R` over `params`, in place of its stored
    /// ones — the substituted lift a risk pass registers handles through.
    ///
    /// # Errors
    /// [`MarketDataError::ParameterCountMismatch`] if `params` is not exactly as
    /// long as the store's own parameter vector.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<FixingsView<'a, R>, MarketDataError> {
        if params.len() != self.rates.len() {
            return Err(MarketDataError::ParameterCountMismatch {
                expected: self.rates.len(),
                given: params.len(),
            });
        }
        Ok(FixingsView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }
}

/// Every print a market has seen, each with the date it was **known on**.
///
/// A store answers one value per `(index, date)`; a history keeps every
/// version, so a restatement learnt later sits beside the value learnt
/// first rather than in its place. A version learnt by a fetch is known on
/// the fetch's date; a version pinned by hand is known from the market's date
/// when it was pinned, or the print's own date where that is later. What a
/// market at a date reads is [`as_known_on`](Self::as_known_on) that date: the
/// latest pin known by then, else the latest fetched version.
///
/// A fetch that returns a print unchanged adds no version; it marks the
/// version read as confirmed on the fetch's date, so that date does not ask
/// for it again. A confirmation is a note about asking, not about the print:
/// it changes no value, is not part of equality and is not saved.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FixingHistory {
    /// `(index, date)` to its versions, ascending by knowledge date. Shared
    /// until written: a copy of a market copies a handle, and the first
    /// change to either copy takes its own.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    prints: Arc<std::collections::BTreeMap<(String, Date), Vec<Version>>>,
}

/// One version of a print.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Version {
    /// The date it was known on.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    known: Date,
    /// Whether it was pinned by hand, which outranks a fetch.
    pinned: bool,
    value: f64,
    /// The latest date a fetch returned this same value. Not saved: a history
    /// read back has confirmed nothing, and asks once.
    #[cfg_attr(feature = "serde", serde(skip))]
    confirmed: Option<Date>,
}

/// When it was known, how, and its value. Whether a fetch has since confirmed
/// it is not what the version is.
impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.known == other.known && self.pinned == other.pinned && self.value == other.value
    }
}

impl Version {
    /// The latest date the source is known to have answered with this value:
    /// the date it was learnt, or a later fetch that returned it unchanged.
    fn checked(&self) -> Date {
        self.confirmed.map_or(self.known, |on| on.max(self.known))
    }
}

#[cfg(feature = "serde")]
crate::persist::undated!(Version);

impl FixingHistory {
    /// An empty history.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts one version, keeping the versions in knowledge order; a
    /// version already held with the same knowledge date and kind is replaced.
    fn insert(&mut self, index: &str, date: Date, known: Date, pinned: bool, value: f64) {
        let versions = Arc::make_mut(&mut self.prints)
            .entry((index.to_owned(), date))
            .or_default();
        match versions
            .iter_mut()
            .find(|v| v.known == known && v.pinned == pinned)
        {
            Some(slot) => {
                slot.value = value;
                slot.confirmed = None;
            }
            None => versions.push(Version {
                known,
                pinned,
                value,
                confirmed: None,
            }),
        }
        versions.sort_by_key(|v| v.known);
    }

    /// The version a market at `on` reads: the latest pin known by `on`, else
    /// the latest fetched version known by `on`.
    fn pick(versions: &[Version], on: Date) -> Option<Version> {
        let known = || versions.iter().rev().filter(|v| v.known <= on);
        known()
            .find(|v| v.pinned)
            .or_else(|| known().next())
            .copied()
    }

    /// The version of `(index, date)` a market at `on` reads, for a print
    /// dated on or before it.
    fn visible(&self, index: &str, date: Date, on: Date) -> Option<Version> {
        if date > on {
            return None;
        }
        Self::pick(self.prints.get(&(index.to_owned(), date))?, on)
    }

    /// The value a market at `on` reads for `(index, date)`: the entry
    /// [`as_known_on`](Self::as_known_on) `on` holds for it, if any.
    pub(crate) fn known_on(&self, index: &str, date: Date, on: Date) -> Option<f64> {
        self.visible(index, date, on).map(|v| v.value)
    }

    /// Whether the version of `(index, date)` a market at `on` reads was
    /// pinned by hand: a print a refresh leaves alone.
    pub(crate) fn reads_a_pin(&self, index: &str, date: Date, on: Date) -> bool {
        matches!(self.visible(index, date, on), Some(v) if v.pinned)
    }

    /// What a market at `on` has seen: per print dated on or before `on`, the
    /// version it reads.
    #[must_use]
    pub fn as_known_on(&self, on: Date) -> FixingStore {
        let mut keys = Keys::default();
        let mut rates = Vec::new();
        for ((index, date), versions) in self.prints.iter() {
            if *date > on {
                continue;
            }
            if let Some(v) = Self::pick(versions, on) {
                keys.push(index, *date);
                rates.push(v.value);
            }
        }
        FixingStore {
            keys: Arc::new(keys),
            rates: Arc::new(rates),
        }
    }

    /// Whether the version of `(index, date)` a market at `on` reads was
    /// learnt by a fetch on an earlier date and no fetch on `on` or later has
    /// returned it unchanged — a value that may since have been restated, and
    /// so one a fetch at `on` asks again. A pin is never asked again, and
    /// neither is a value a fetch at `on` or later confirmed: the source's
    /// answer is already the one read.
    #[must_use]
    pub fn learnt_before(&self, index: &str, date: Date, on: Date) -> bool {
        matches!(self.visible(index, date, on), Some(v) if !v.pinned && v.checked() < on)
    }

    /// When a pin of a print dated `date` is known: the market's date `at`, or
    /// the print's own date where that is later or the market is undated.
    fn pinned_on(date: Date, at: Option<Date>) -> Date {
        at.map_or(date, |at| at.max(date))
    }

    /// This history with its prints pinned by hand replaced by `store`'s,
    /// pinned at the market date `at`; versions a fetch returned are kept.
    ///
    /// `store` decides which prints are pinned, not what earlier dates knew:
    /// a print it pins again keeps its pins known before the new one, and a
    /// value equal to the one pinned by then adds no version — so pinning the
    /// full set again on a later date leaves every earlier date as it was.
    #[must_use]
    pub fn with_pinned(mut self, store: FixingStore, at: Option<Date>) -> Self {
        let mut earlier: std::collections::BTreeMap<(String, Date), Vec<Version>> =
            std::collections::BTreeMap::new();
        let prints = Arc::make_mut(&mut self.prints);
        for (key, versions) in prints.iter_mut() {
            let (pins, kept): (Vec<Version>, Vec<Version>) =
                versions.drain(..).partition(|v| v.pinned);
            *versions = kept;
            if !pins.is_empty() {
                earlier.insert(key.clone(), pins);
            }
        }
        prints.retain(|_, versions| !versions.is_empty());
        let rates = Arc::unwrap_or_clone(store.rates);
        for ((index, date), value) in store.keys.iter().zip(rates) {
            let known = Self::pinned_on(date, at);
            let before: Vec<Version> = earlier
                .remove(&(index.to_string(), date))
                .unwrap_or_default()
                .into_iter()
                .filter(|v| v.known < known)
                .collect();
            let unchanged = before.last().is_some_and(|v| v.value == value);
            for v in before {
                self.insert(index, date, v.known, true, v.value);
            }
            if !unchanged {
                self.insert(index, date, known, true, value);
            }
        }
        self
    }

    /// This history with `store`'s prints added as pins at the market date
    /// `at`, a pin already held from that date replaced.
    #[must_use]
    pub fn with_pinned_added(mut self, store: &FixingStore, at: Option<Date>) -> Self {
        for ((index, date), value) in store.keys.iter().zip(store.rates.iter()) {
            self.insert(index, date, Self::pinned_on(date, at), true, *value);
        }
        self
    }

    /// This history with `prints` learnt by a fetch on `on`. A print that
    /// repeats the value a market at `on` already reads adds no version, so a
    /// long-lived market re-asking unchanged prints does not grow: the
    /// version read is marked confirmed on `on` instead, and
    /// [`learnt_before`](Self::learnt_before) no longer asks for it there.
    #[must_use]
    pub fn with_fetched(mut self, prints: &[(String, Date, f64)], on: Date) -> Self {
        for (index, date, value) in prints {
            if let Some(read) = self.visible(index, *date, on)
                && read.value == *value
            {
                self.confirm(index, *date, read, on);
                continue;
            }
            self.insert(index, *date, on, false, *value);
        }
        self
    }

    /// Marks `read`, the version of `(index, date)` a market at `on` reads,
    /// as returned unchanged by a fetch on `on`. A pin is not marked — it is
    /// never asked — and neither is a version already checked by `on`, so a
    /// history that has nothing to note is not copied.
    fn confirm(&mut self, index: &str, date: Date, read: Version, on: Date) {
        if read.pinned || read.checked() >= on {
            return;
        }
        if let Some(versions) = Arc::make_mut(&mut self.prints).get_mut(&(index.to_owned(), date))
            && let Some(slot) = versions
                .iter_mut()
                .find(|v| v.known == read.known && v.pinned == read.pinned)
        {
            slot.confirmed = Some(on);
        }
    }

    /// This history without the versions a fetch on `on` learnt, and without
    /// the confirmations a fetch on `on` made, so a fetch at `on` asks for
    /// those prints again; pins and versions learnt on other dates are kept.
    /// What a same-day re-fetch needs: without it, a print corrected during
    /// the day was never asked for, as the demand re-asks only what an
    /// earlier date learnt and no later fetch confirmed.
    #[must_use]
    pub fn without_fetched_on(mut self, on: Date) -> Self {
        let prints = Arc::make_mut(&mut self.prints);
        for versions in prints.values_mut() {
            versions.retain(|v| v.pinned || v.known != on);
            for version in versions.iter_mut().filter(|v| v.confirmed == Some(on)) {
                version.confirmed = None;
            }
        }
        prints.retain(|_, versions| !versions.is_empty());
        self
    }

    /// Every version: `(index, date, known_on, pinned, value)` in key then
    /// knowledge order.
    #[must_use]
    pub fn versions(&self) -> Vec<(&str, Date, Date, bool, f64)> {
        self.prints
            .iter()
            .flat_map(|((index, date), versions)| {
                versions
                    .iter()
                    .map(move |v| (index.as_str(), *date, v.known, v.pinned, v.value))
            })
            .collect()
    }

    /// Whether the history holds no print at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.prints.is_empty()
    }
}

/// A [`FixingStore`] lifted into one pricing mode.
#[derive(Clone, Debug)]
pub struct FixingsView<'a, R: Scalar> {
    data: &'a FixingStore,
    params: Cow<'a, [R]>,
}

impl<'a, R: Scalar> FixingsView<'a, R> {
    /// This mode's parameters.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The store this view reads.
    #[must_use]
    pub fn store(&self) -> &'a FixingStore {
        self.data
    }

    /// The fixing published on `date`, if the store holds one — the read a
    /// reset dated **today** makes, falling back to the curve when nothing has
    /// been published yet; a reset before today reads [`fixing`](Self::fixing)
    /// and must be there.
    #[must_use]
    pub fn published(&self, index: &str, date: Date) -> Option<R> {
        self.data
            .position(index, date)
            .map(|i| self.params.as_ref()[i])
    }

    /// The rate `index` fixed at on `date`.
    ///
    /// # Errors
    /// [`MarketDataError::MissingFixing`] naming both, rather than a zero or a
    /// silent fallback to projection — a reset that should have been observed
    /// and was not is a data problem, and pricing through it hides one.
    pub fn fixing(&self, index: &str, date: Date) -> Result<R, MarketDataError> {
        match self.data.position(index, date) {
            Some(i) => Ok(self.params.as_ref()[i]),
            None => Err(MarketDataError::MissingFixing {
                index: index.into(),
                date,
            }),
        }
    }

    /// The rate `index` fixed at on `date`, or `None` if it was never published.
    ///
    /// For callers deciding *whether* a reset has been observed, where absence
    /// is an ordinary answer rather than a failure.
    #[must_use]
    pub fn try_fixing(&self, index: &str, date: Date) -> Option<R> {
        self.published(index, date)
    }

    /// The latest date `index` holds a print for, or `None` when the store
    /// holds none. A print dated after a month shows that month is published,
    /// whatever the store holds for it.
    #[must_use]
    pub fn latest_print(&self, index: &str) -> Option<Date> {
        let keys = &self.data.keys;
        let id = keys.id(index)?;
        let after = keys.at.partition_point(|key| key.0 <= id);
        let (held, date) = *keys.at.get(after.checked_sub(1)?)?;
        (held == id).then_some(date)
    }

    /// The refusal for reading `index` at `month` where no print is held, and
    /// the curve would answer with a level. `curve_base` is the first node of
    /// the curve read.
    ///
    /// A month before the curve's first node was published before the curve
    /// begins, so the curve's flat first node is not what the index printed. A
    /// first-of-month `month` earlier than the store's latest print for `index`
    /// was published before that print, so it is a gap in the data and not a
    /// month to project. Every reader of an index level goes through this
    /// check, so the refusal means one thing across products.
    ///
    /// # Errors
    /// [`MarketDataError::MissingFixing`] naming `index` and `month`.
    pub(crate) fn refuse_unheld(
        &self,
        index: &str,
        month: Date,
        curve_base: Date,
    ) -> Result<(), MarketDataError> {
        let before_curve = month < curve_base.first_of_month();
        let before_latest = month.day() == 1
            && self
                .latest_print(index)
                .is_some_and(|latest| month < latest);
        if before_curve || before_latest {
            return Err(MarketDataError::MissingFixing {
                index: index.into(),
                date: month,
            });
        }
        Ok(())
    }

    /// The sum of `index`'s prints dated in `(after, through]` — zero when
    /// none is published. How an equity's dividends over a period are read.
    #[must_use]
    pub fn sum_between(&self, index: &str, after: Date, through: Date) -> R {
        let keys = &self.data.keys;
        let Some(id) = keys.id(index) else {
            return R::additive_identity();
        };
        let from = keys.at.partition_point(|key| *key <= (id, after));
        let to = keys.at.partition_point(|key| *key <= (id, through));
        self.params.as_ref()[from..to.max(from)]
            .iter()
            .fold(R::additive_identity(), |sum, print| sum + *print)
    }

    /// Whether the reset `index` makes on `date` has been observed as of
    /// `as_of`: `Some(rate)` when it has, `None` when it is to be projected.
    ///
    /// The one rule every product that reads a fixing applies:
    ///
    /// - a reset **before** `as_of` is history and must be in the store —
    ///   [`fixing`](Self::fixing), whose error names the missing day;
    /// - a reset **on** `as_of` reads the print if it has been published and
    ///   is projected otherwise — an overnight rate prints the next morning
    ///   and a term rate may not be out when a spot-starting trade is priced;
    /// - a reset **after** `as_of` is projected, and a value stored against
    ///   it is not read.
    ///
    /// The three cases are keyed on the fixing date. A reset that projects
    /// carries curve risk; once its print is published the exposure moves to
    /// the fixing's own ladder.
    ///
    /// # Errors
    /// [`MarketDataError::MissingFixing`] for a reset before `as_of` the
    /// store does not hold.
    pub fn observe(
        &self,
        index: &str,
        date: Date,
        as_of: Date,
    ) -> Result<Option<R>, MarketDataError> {
        match date.cmp(&as_of) {
            std::cmp::Ordering::Less => self.fixing(index, date).map(Some),
            std::cmp::Ordering::Equal => Ok(self.published(index, date)),
            std::cmp::Ordering::Greater => Ok(None),
        }
    }

    /// [`observe`](Self::observe) for a strip walked in date order: `cursor`
    /// holds where the last print read sits in the store, so the next day's
    /// is found beside it instead of by a search. It answers exactly what
    /// `observe` answers, given a cursor this walk set — one walk, one
    /// index: the key beside the cursor is taken as `index`'s when it shares
    /// the cursor's name, without comparing the text.
    ///
    /// # Errors
    /// As [`observe`](Self::observe).
    pub(crate) fn observe_from(
        &self,
        index: &str,
        date: Date,
        as_of: Date,
        cursor: &mut Option<usize>,
    ) -> Result<Option<R>, MarketDataError> {
        if date > as_of {
            return Ok(None);
        }
        match self.data.position_from(index, date, *cursor) {
            Some(at) => {
                *cursor = Some(at);
                Ok(Some(self.params.as_ref()[at]))
            }
            None if date < as_of => Err(MarketDataError::MissingFixing {
                index: index.into(),
                date,
            }),
            None => Ok(None),
        }
    }

    /// The settlement fixing `source` reads on `date`, as of `as_of`, under
    /// [`observe`](Self::observe)'s rule — `None` before the fixing date or on
    /// it with nothing printed. A single key reads exactly as `observe` does.
    /// A cross reads both keys on the one date and returns reference units
    /// per one settlement unit: each key oriented to units per USD — a key
    /// quoting USD per unit (`FX-EURUSD`) inverted — and the reference divided
    /// by the settlement. This is the one place a settlement fixing is
    /// oriented. A cross prints only once both its series have.
    ///
    /// # Errors
    /// The store's typed gap error, naming the key that is missing.
    pub fn observe_source(
        &self,
        source: &FixingSource,
        date: Date,
        as_of: Date,
    ) -> Result<Option<R>, MarketDataError> {
        match source {
            FixingSource::Single(key) => self.observe(key, date, as_of),
            FixingSource::Cross {
                reference,
                settlement,
            } => {
                let per_usd = |key: &str| -> Result<Option<R>, MarketDataError> {
                    Ok(self.observe(key, date, as_of)?.map(|v| {
                        if usd_is_base(key) {
                            v
                        } else {
                            R::from(1.0) / v
                        }
                    }))
                };
                match (per_usd(reference)?, per_usd(settlement)?) {
                    (Some(r), Some(s)) => Ok(Some(r / s)),
                    _ => Ok(None),
                }
            }
        }
    }

    /// The settlement fixing `source` reads, as quote units per one base unit
    /// of a `base`/`quote` forward: [`observe_source`](Self::observe_source)'s
    /// reading, inverted where the source quotes the pair the other way
    /// round: a single key (`FX-USDKRW` read for a KRW-base forward), or a
    /// cross, whose reading is its reference per its settlement currency,
    /// read for a forward based in the reference currency.
    ///
    /// # Errors
    /// As [`observe_source`](Self::observe_source).
    pub fn observe_for_pair(
        &self,
        source: &FixingSource,
        base: &str,
        quote: &str,
        date: Date,
        as_of: Date,
    ) -> Result<Option<R>, MarketDataError> {
        let read = self.observe_source(source, date, as_of)?;
        let reversed = source.currencies() == Some((quote, base));
        Ok(if reversed {
            read.map(|v| R::from(1.0) / v)
        } else {
            read
        })
    }

    /// This view re-lifted at the passive mode, borrowing the same storage.
    #[must_use]
    pub fn passive(&self) -> FixingsView<'a, f64> {
        self.data.view::<f64>()
    }
}

/// Where a cash settlement's fixing comes from: one FX series, or the cross
/// of two series through USD — EMTA's Cross Currency Settlement Rate, the
/// reference currency's rate crossed with the settlement currency's, both for
/// the one valuation date.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FixingSource {
    /// The pair's canonical FX key (`FX-USDKRW`).
    Single(String),
    /// Two canonical keys against USD: the reference currency's (`FX-USDKRW`)
    /// and the settlement currency's (`FX-EURUSD`). It fixes reference units
    /// per one settlement unit.
    Cross {
        /// The reference currency's key against USD.
        reference: String,
        /// The settlement currency's key against USD.
        settlement: String,
    },
}

/// Why two keys make no cross.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FixingSourceError {
    /// A key is not an FX key against USD.
    NotAgainstUsd {
        /// The key given.
        key: String,
    },
    /// The two keys name the same currency against USD.
    SameCurrency {
        /// The key given twice over.
        key: String,
    },
}

impl std::fmt::Display for FixingSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAgainstUsd { key } => write!(
                f,
                "{key} is not an FX key against USD, so it cannot be crossed through USD"
            ),
            Self::SameCurrency { key } => {
                write!(f, "a cross needs two currencies; both keys are {key}'s")
            }
        }
    }
}

impl std::error::Error for FixingSourceError {}

impl FixingSource {
    /// The cross of `reference`'s and `settlement`'s keys against USD.
    ///
    /// # Errors
    /// [`FixingSourceError`] when a key is not an FX key against USD, or both
    /// name one currency.
    pub fn cross(
        reference: impl Into<String>,
        settlement: impl Into<String>,
    ) -> Result<Self, FixingSourceError> {
        let (reference, settlement) = (reference.into(), settlement.into());
        let (Some(r), Some(s)) = (non_usd_of(&reference), non_usd_of(&settlement)) else {
            let key = if non_usd_of(&reference).is_none() {
                reference
            } else {
                settlement
            };
            return Err(FixingSourceError::NotAgainstUsd { key });
        };
        if r == s {
            return Err(FixingSourceError::SameCurrency { key: reference });
        }
        Ok(FixingSource::Cross {
            reference,
            settlement,
        })
    }

    /// A currency's FX key against USD as the market quotes it: EUR, GBP, AUD
    /// and NZD are priced in USD per unit (`FX-EURUSD`), every other currency
    /// in units per USD (`FX-USDJPY`, `FX-USDKRW`).
    #[must_use]
    pub fn usd_key(currency: &str) -> String {
        match currency {
            "EUR" | "GBP" | "AUD" | "NZD" => format!("FX-{currency}USD"),
            other => format!("FX-USD{other}"),
        }
    }

    /// The series this source reads, in order.
    #[must_use]
    pub fn keys(&self) -> Vec<&str> {
        match self {
            FixingSource::Single(key) => vec![key.as_str()],
            FixingSource::Cross {
                reference,
                settlement,
            } => vec![reference.as_str(), settlement.as_str()],
        }
    }

    /// The two currency codes the fixing is between, `(settlement,
    /// reference)` as it quotes: a single key's base and quote; a cross's
    /// settlement key's non-USD currency and its reference key's. `None` for a
    /// key that is not `FX-` followed by two three-letter codes.
    #[must_use]
    pub fn currencies(&self) -> Option<(&str, &str)> {
        match self {
            FixingSource::Single(key) => {
                let pair = key.strip_prefix("FX-").filter(|p| p.len() == 6)?;
                Some((&pair[..3], &pair[3..]))
            }
            FixingSource::Cross {
                reference,
                settlement,
            } => Some((non_usd_of(settlement)?, non_usd_of(reference)?)),
        }
    }
}

impl From<String> for FixingSource {
    fn from(key: String) -> Self {
        FixingSource::Single(key)
    }
}

impl From<&str> for FixingSource {
    fn from(key: &str) -> Self {
        FixingSource::Single(key.to_owned())
    }
}

impl From<&String> for FixingSource {
    fn from(key: &String) -> Self {
        FixingSource::Single(key.clone())
    }
}

impl std::fmt::Display for FixingSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FixingSource::Single(key) => f.write_str(key),
            FixingSource::Cross {
                reference,
                settlement,
            } => write!(f, "{reference} x {settlement}"),
        }
    }
}

/// Whether an FX key quotes its pair with USD as base (`FX-USDKRW`).
fn usd_is_base(key: &str) -> bool {
    key.strip_prefix("FX-")
        .is_some_and(|p| p.starts_with("USD"))
}

/// The non-USD currency of an FX key against USD, or `None` for a key that is
/// not one.
fn non_usd_of(key: &str) -> Option<&str> {
    let pair = key.strip_prefix("FX-").filter(|p| p.len() == 6)?;
    match (&pair[..3], &pair[3..]) {
        ("USD", other) | (other, "USD") if other != "USD" => Some(other),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{FixingKey, FixingStore};
    use crate::marketdata::MarketDataError;
    use crate::qad::{Adjoint, FirstOrderForward, Tape};
    use jiff::civil::Date;
    use std::borrow::Cow;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    fn store() -> FixingStore {
        FixingStore::from_observations(&[
            ("USD-SOFR", d(2026, 1, 2), 0.0431),
            ("USD-SOFR", d(2026, 1, 5), 0.0429),
            ("EUR-EURIBOR-3M", d(2026, 1, 2), 0.0265),
        ])
        .expect("well formed")
    }

    /// A NaN or infinite print would value every coupon reading it as NaN;
    /// it is refused where it is published, through the checked form too.
    #[test]
    fn a_print_that_is_not_finite_is_refused() {
        for rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                matches!(
                    FixingStore::from_observations(&[("USD-SOFR", d(2026, 1, 2), rate)]),
                    Err(MarketDataError::Malformed(_))
                ),
                "{rate}"
            );
            assert!(
                matches!(
                    FixingStore::from_observations_checked(&[(
                        FixingKey::Typed("USD-SOFR".to_owned()),
                        d(2026, 1, 2),
                        rate
                    )]),
                    Err(MarketDataError::Malformed(_))
                ),
                "{rate}"
            );
        }
    }

    #[test]
    fn a_published_fixing_reads_back() {
        let s = store();
        let v = s.view::<f64>();
        assert_eq!(
            v.fixing("USD-SOFR", d(2026, 1, 2)).expect("published"),
            0.0431
        );
        assert_eq!(
            v.fixing("EUR-EURIBOR-3M", d(2026, 1, 2))
                .expect("published"),
            0.0265
        );
    }

    #[test]
    fn a_missing_fixing_names_the_index_and_the_date() {
        let v = store();
        let v = v.view::<f64>();
        let err = v
            .fixing("USD-SOFR", d(2026, 1, 3))
            .expect_err("not published");
        assert_eq!(
            err,
            MarketDataError::MissingFixing {
                index: "USD-SOFR".into(),
                date: d(2026, 1, 3)
            }
        );
        // And absence is an ordinary answer where a caller asks for one.
        assert!(v.try_fixing("USD-SOFR", d(2026, 1, 3)).is_none());
    }

    /// Before the valuation date a reset must be there; on it, the print is
    /// read if published and projected if not; after it, nothing is read.
    #[test]
    fn observe_draws_the_three_lines() {
        let s = store();
        let v = s.view::<f64>();
        // Past, published.
        assert_eq!(
            v.observe("USD-SOFR", d(2026, 1, 2), d(2026, 1, 5)),
            Ok(Some(0.0431))
        );
        // Past, missing: the error names the day.
        assert_eq!(
            v.observe("USD-SOFR", d(2026, 1, 3), d(2026, 1, 5)),
            Err(MarketDataError::MissingFixing {
                index: "USD-SOFR".into(),
                date: d(2026, 1, 3)
            })
        );
        // Today, published and not.
        assert_eq!(
            v.observe("USD-SOFR", d(2026, 1, 5), d(2026, 1, 5)),
            Ok(Some(0.0429))
        );
        assert_eq!(
            v.observe("USD-SOFR", d(2026, 1, 6), d(2026, 1, 6)),
            Ok(None)
        );
        // Future: a stored value is not read.
        assert_eq!(
            v.observe("USD-SOFR", d(2026, 1, 5), d(2026, 1, 2)),
            Ok(None)
        );
    }

    /// An empty store is not the absence of a store: it reads no fixing and
    /// *reports* the ones it does not have.
    #[test]
    fn an_empty_store_reports_rather_than_stays_silent() {
        let s = FixingStore::new();
        assert!(s.is_empty());
        let v = s.view::<f64>();
        assert!(v.fixing("USD-SOFR", d(2026, 1, 2)).is_err());
    }

    #[test]
    fn the_passive_lift_borrows_its_parameters() {
        let s = store();
        let v = s.view::<f64>();
        assert!(matches!(v.params, Cow::Borrowed(_)));
        assert!(std::ptr::eq(
            v.parameters().as_ptr(),
            s.parameters().as_ptr()
        ));
    }

    #[test]
    fn ordering_is_insertion_independent() {
        let a = store();
        let b = FixingStore::from_observations(&[
            ("EUR-EURIBOR-3M", d(2026, 1, 2), 0.0265),
            ("USD-SOFR", d(2026, 1, 5), 0.0429),
            ("USD-SOFR", d(2026, 1, 2), 0.0431),
        ])
        .expect("well formed");
        assert_eq!(a, b);
        assert_eq!(a.parameters(), b.parameters());
    }

    /// The registry would resolve `"EUR-EURIBOR-3m"` — its lookup is
    /// case-insensitive — but the store matches literally and every coupon
    /// carries the registered casing, so the near-miss keys nothing and is
    /// refused naming the offending row and the registered set.
    #[test]
    fn a_typed_near_miss_is_refused_naming_the_row() {
        let err = FixingStore::from_observations_checked(&[
            (FixingKey::from("USD-SOFR"), d(2026, 1, 2), 0.0431),
            (FixingKey::from("EUR-EURIBOR-3m"), d(2026, 1, 2), 0.0265),
        ])
        .expect_err("a case near-miss keys nothing");
        match err {
            MarketDataError::UnknownFixingIndex(e) => {
                assert_eq!(e.index, "EUR-EURIBOR-3m");
                assert_eq!(e.date, d(2026, 1, 2));
                assert!(e.known.iter().any(|c| c == "EUR-EURIBOR-3M"));
            }
            other => panic!("wrong error: {other:?}"),
        }
    }

    #[test]
    fn a_registered_code_publishes_as_the_unchecked_form_does() {
        let checked = FixingStore::from_observations_checked(&[
            (FixingKey::from("USD-SOFR"), d(2026, 1, 2), 0.0431),
            (FixingKey::from("EUR-EURIBOR-3M"), d(2026, 1, 2), 0.0265),
        ])
        .expect("registered codes");
        let unchecked = FixingStore::from_observations(&[
            ("USD-SOFR", d(2026, 1, 2), 0.0431),
            ("EUR-EURIBOR-3M", d(2026, 1, 2), 0.0265),
        ])
        .expect("well formed");
        assert_eq!(checked, unchecked);
    }

    /// An index value publishes without a lookup: the key came from an index
    /// in hand, so there is no typo to catch and nothing must be registered.
    #[test]
    fn a_resolved_key_skips_the_registry() {
        use crate::statics::indices::registry;
        let key = FixingKey::Resolved("BESPOKE-INDEX-1M".to_owned());
        let store = FixingStore::from_observations_checked(&[(key, d(2026, 1, 2), 0.031)])
            .expect("a value is taken at its word");
        assert_eq!(
            store
                .view::<f64>()
                .fixing("BESPOKE-INDEX-1M", d(2026, 1, 2))
                .expect("published"),
            0.031
        );
        // And the registry was not consulted into learning it.
        assert!(registry::lookup("BESPOKE-INDEX-1M").is_none());
    }

    /// FX fixings are a namespace with no registry behind it, so an FX key is
    /// checked for shape: `"FX-{BASE}{QUOTE}"` over real currency codes.
    #[test]
    fn an_fx_key_is_checked_for_shape_not_membership() {
        // Shape, not membership: `Currency` is deliberately open to any
        // ISO-shaped code, so an unheard-of pair passes as long as it is
        // spelled as one.
        for well_formed in ["FX-EURUSD", "FX-QQQZZZ"] {
            let ok = FixingStore::from_observations_checked(&[(
                FixingKey::from(well_formed),
                d(2026, 1, 2),
                1.10,
            )]);
            assert!(ok.is_ok(), "{well_formed}");
        }
        for malformed in ["FX-EURUS", "FX-eurusd", "EURUSD", "FX-EURUSD-SPOT"] {
            let err = FixingStore::from_observations_checked(&[(
                FixingKey::from(malformed),
                d(2026, 1, 2),
                1.10,
            )])
            .expect_err("neither a registered index nor a well-formed FX key");
            assert!(
                matches!(err, MarketDataError::UnknownFixingIndex(_)),
                "{malformed}"
            );
        }
    }

    #[test]
    fn one_observation_cannot_have_printed_two_numbers() {
        let err = FixingStore::from_observations(&[
            ("USD-SOFR", d(2026, 1, 2), 0.0431),
            ("USD-SOFR", d(2026, 1, 2), 0.0500),
        ])
        .expect_err("contradictory");
        assert!(matches!(err, MarketDataError::Malformed(_)));
    }

    /// An edit that adds an index — sorting before, between or after the
    /// held ones — or removes an index's last print leaves the store a
    /// build from the same prints makes: the same keys in the same order, the
    /// same rates, and reads that agree.
    #[test]
    fn an_edit_that_adds_or_drops_an_index_is_the_store_built_so() {
        let built = |prints: &[(&str, Date, f64)]| {
            FixingStore::from_observations(prints).expect("well formed")
        };
        let mut s = store();
        s.set("AUD-BBSW-3M", d(2026, 1, 3), Some(0.041));
        s.set("GBP-SONIA", d(2026, 1, 4), Some(0.047));
        s.set("ZAR-JIBAR-3M", d(2026, 1, 1), Some(0.072));
        let all = [
            ("USD-SOFR", d(2026, 1, 2), 0.0431),
            ("USD-SOFR", d(2026, 1, 5), 0.0429),
            ("EUR-EURIBOR-3M", d(2026, 1, 2), 0.0265),
            ("AUD-BBSW-3M", d(2026, 1, 3), 0.041),
            ("GBP-SONIA", d(2026, 1, 4), 0.047),
            ("ZAR-JIBAR-3M", d(2026, 1, 1), 0.072),
        ];
        assert_eq!(s, built(&all));
        assert_eq!(s.parameter_keys(), built(&all).parameter_keys());
        s.set("GBP-SONIA", d(2026, 1, 4), None);
        s.set("AUD-BBSW-3M", d(2026, 1, 3), None);
        s.set("USD-SOFR", d(2026, 1, 2), None);
        let kept = [all[1], all[2], all[5]];
        assert_eq!(s, built(&kept));
        let view = s.view::<f64>();
        for (index, date, rate) in kept {
            assert_eq!(view.fixing(index, date).expect("held"), rate);
        }
        assert_eq!(view.try_fixing("GBP-SONIA", d(2026, 1, 4)), None);
        assert_eq!(
            view.sum_between("USD-SOFR", d(2026, 1, 1), d(2026, 1, 31)),
            0.0429
        );
        assert_eq!(
            view.sum_between("GBP-SONIA", d(2026, 1, 1), d(2026, 1, 31)),
            0.0
        );
    }

    /// A store holds one name per index — built, added to beside a print of
    /// the same index, and rebuilt from a history — so a label takes a handle
    /// and a walk's next key is matched by its name's identity.
    #[test]
    fn a_store_shares_one_name_per_index() {
        let names = |s: &FixingStore| -> Vec<usize> {
            let mut seen: Vec<*const u8> = s.keys.iter().map(|(k, _)| k.as_ptr()).collect();
            seen.dedup();
            assert_eq!(seen.len(), s.keys.names.len(), "one name per index");
            vec![seen.len(), s.keys.at.len()]
        };
        let mut s = store();
        assert_eq!(names(&s), [2, 3], "two indices, three prints");
        s.set("USD-SOFR", d(2026, 1, 6), Some(0.0428));
        s.set("USD-SOFR", d(2026, 1, 1), Some(0.0430));
        assert_eq!(
            names(&s),
            [2, 5],
            "an added print takes its neighbour's name"
        );
        let rebuilt = super::FixingHistory::new()
            .with_pinned(s.clone(), None)
            .as_known_on(d(2026, 2, 1));
        assert_eq!(rebuilt, s);
        assert_eq!(names(&rebuilt), [2, 5]);
        // A walk reads what a search reads, from any print of the index.
        let view = s.view::<f64>();
        let mut cursor = None;
        for day in [1, 2, 5, 6] {
            assert_eq!(
                view.observe_from("USD-SOFR", d(2026, 1, day), d(2026, 2, 1), &mut cursor)
                    .expect("published"),
                Some(view.fixing("USD-SOFR", d(2026, 1, day)).expect("published"))
            );
        }
    }

    #[test]
    fn a_cursor_finds_what_the_search_finds() {
        // Three indices, each printed on most days of two months with gaps
        // of one, two and a dozen days, so a walk meets keys just ahead,
        // keys beyond its look-ahead, the end of its index and dates past
        // the last print.
        let start = d(2026, 1, 1);
        let mut prints: Vec<(&str, Date, f64)> = Vec::new();
        for (n, name) in [(0_u32, "A-ON"), (1, "B-ON"), (2, "C-ON")] {
            for day in 0..60_u32 {
                let gap = day % 7 == 3 || day % 11 == n || (20..32).contains(&day);
                if !gap {
                    let date = start + jiff::Span::new().days(i64::from(day));
                    prints.push((name, date, 0.01 + f64::from(day) * 1e-5));
                }
            }
        }
        let s = FixingStore::from_observations(&prints).expect("prints");
        let mut checked = 0;
        for name in ["A-ON", "B-ON", "C-ON"] {
            let cursors: Vec<Option<usize>> = std::iter::once(None)
                .chain(
                    s.keys
                        .iter()
                        .enumerate()
                        .filter(|(_, (k, _))| &***k == name)
                        .map(|(at, _)| Some(at)),
                )
                .collect();
            for cursor in cursors {
                for day in -3..66_i64 {
                    let date = start + jiff::Span::new().days(day);
                    assert_eq!(
                        s.position_from(name, date, cursor),
                        s.position(name, date),
                        "{name} {date} from {cursor:?}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 7000, "{checked}");
    }

    #[test]
    fn parameter_keys_line_up_with_parameters() {
        let s = store();
        let keys = s.parameter_keys();
        assert_eq!(keys.len(), s.parameters().len());
        let v = s.view::<f64>();
        for (i, (index, date)) in keys.iter().enumerate() {
            assert_eq!(
                v.fixing(index, *date).expect("published"),
                s.parameters()[i]
            );
        }
    }

    /// A fixing is market data, so it carries a sensitivity.
    #[test]
    fn a_fixing_carries_its_own_risk_axis() {
        let s = store();
        let mut tape = Tape::<f64>::empty();
        let adjoints: Vec<f64> = {
            let _rec = tape.record();
            let mut params: Vec<Adjoint<f64>> =
                s.parameters().iter().copied().map(Adjoint::from).collect();
            Adjoint::ensure_recorded_all(&mut params, &mut tape);
            let v = s.view_with(&params).expect("the store's own count");
            // A trivial "portfolio": twice the first fixing plus the third.
            let mut out = v.fixing("USD-SOFR", d(2026, 1, 2)).expect("published")
                * Adjoint::from(2.0)
                + v.fixing("EUR-EURIBOR-3M", d(2026, 1, 2))
                    .expect("published");
            Adjoint::ensure_recorded_all(std::slice::from_mut(&mut out), &mut tape);
            out.set_adjoint(&mut tape, 1.0);
            tape.sweep();
            params.iter().map(|p| p.adjoint(&tape)).collect()
        };
        let keys = s.parameter_keys();
        for (i, (index, date)) in keys.iter().enumerate() {
            let expected = match (*index, *date) {
                ("USD-SOFR", x) if x == d(2026, 1, 2) => 2.0,
                ("EUR-EURIBOR-3M", x) if x == d(2026, 1, 2) => 1.0,
                _ => 0.0,
            };
            assert_eq!(adjoints[i], expected, "{index} {date}");
        }
    }

    #[test]
    fn a_substituted_lift_of_the_wrong_length_is_reported() {
        let s = store();
        let short = vec![0.0_f64; s.len() - 1];
        assert_eq!(
            s.view_with(&short).err(),
            Some(MarketDataError::ParameterCountMismatch {
                expected: s.len(),
                given: s.len() - 1
            })
        );
    }

    #[test]
    fn values_agree_across_modes() {
        let s = store();
        let at = d(2026, 1, 5);
        let passive = s.view::<f64>().fixing("USD-SOFR", at).expect("published");
        let mut tape = Tape::<f64>::empty();
        let active = {
            let _rec = tape.record();
            s.view::<Adjoint<f64>>()
                .fixing("USD-SOFR", at)
                .expect("published")
                .value()
        };
        assert_eq!(passive, active);
        assert_eq!(
            passive,
            s.view::<FirstOrderForward<f64>>()
                .fixing("USD-SOFR", at)
                .expect("published")
                .value()
        );
    }
}
