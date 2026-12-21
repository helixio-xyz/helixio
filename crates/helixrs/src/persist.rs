//! Engine state as bytes: a market, an instrument or a book written out
//! whole and read back equal, behind the `serde` feature.
//!
//! Three things the derived impls alone would get wrong, each answered here:
//!
//! - **Shared handles.** A market pins one curve under two roles by sharing
//!   one `Arc`, and its risk, its ladders and its P&L attribution find the
//!   two roles' common curve by that identity. Serde's own `Arc` impl writes
//!   the value at every handle and reads back separate allocations, which
//!   would split them. A field marked [`shared`](crate::persist::shared) writes a handle's value the
//!   first time it is met in one [`to_bytes`](crate::persist::to_bytes) and a back reference after, and
//!   reads it back into one allocation again.
//! - **Static spellings.** A vocabulary code held as `&'static str` cannot be
//!   borrowed from a buffer that is about to be dropped. A field marked
//!   [`interned`](crate::persist::interned) is read into a process-wide set of spellings, each leaked
//!   once however many times it is read.
//! - **Calendars.** A calendar is a trait object. Every calendar the engine
//!   builds is one of four kinds, and [`Calendar::persisted`] states which;
//!   one read back is that kind rebuilt.
//!
//! The bytes open with a header naming the format, this crate's version and
//! the [`FORMAT`](crate::persist::FORMAT) number, and [`from_bytes`](crate::persist::from_bytes) refuses any other: the
//! layout follows the types, so bytes written by another build are not read
//! on trust. The version alone does not tell builds apart — it moves at
//! releases, the types between them — so a change to a saved type's layout
//! bumps the format number.
//!
//! [`Calendar::persisted`]: crate::statics::calendars::Calendar::persisted

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// What the bytes open with: the format, then the version that wrote them.
const MAGIC: &str = "helixrs-state";

/// The layout saved state is written in. Bumped whenever a saved type's
/// layout changes — a field added, removed, reordered or retyped, a variant
/// inserted before another — so bytes an earlier layout wrote are refused
/// rather than misread.
pub const FORMAT: u32 = 26;

/// Who writes the bytes: this crate's version and the layout's number.
fn writer() -> String {
    format!("{} format {FORMAT}", env!("CARGO_PKG_VERSION"))
}

/// Why bytes could not be written or read back.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PersistError {
    /// The bytes do not open with this format's header.
    NotState,
    /// The bytes were written by another version of the crate, or in
    /// another [`FORMAT`].
    OtherVersion {
        /// The version and format that wrote them.
        written_by: String,
    },
    /// The value could not be written, or the bytes do not hold one.
    Malformed(String),
}

impl fmt::Display for PersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotState => f.write_str("these bytes are not saved helixrs state"),
            Self::OtherVersion { written_by } => write!(
                f,
                "this state was saved by helixrs {written_by} and this is {}; \
                 load it with the original build or rebuild it from the inputs",
                writer()
            ),
            Self::Malformed(why) => write!(f, "the saved state does not read back: {why}"),
        }
    }
}

impl std::error::Error for PersistError {}

/// `value` as bytes [`from_bytes`] reads back equal, shared handles shared.
///
/// # Errors
///
/// [`PersistError::Malformed`] where a part of the value has no saved form —
/// a data source a binding supplied, say.
pub fn to_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, PersistError> {
    let _scope = Scope::enter();
    postcard::to_stdvec(&(MAGIC, writer(), value))
        .map_err(|e| PersistError::Malformed(e.to_string()))
}

/// Read exactly one value of the type passed to [`to_bytes`]. Trailing bytes
/// are rejected. Types with identical encodings cannot be distinguished.
///
/// # Errors
///
/// [`PersistError::NotState`] for bytes this format did not write,
/// [`PersistError::OtherVersion`] for bytes another version or format wrote, and
/// [`PersistError::Malformed`] for bytes that do not hold a `T`.
pub fn from_bytes<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, PersistError> {
    let _scope = Scope::enter();
    let Ok(((magic, version), rest)) = postcard::take_from_bytes::<(String, String)>(bytes) else {
        return Err(PersistError::NotState);
    };
    if magic != MAGIC {
        return Err(PersistError::NotState);
    }
    if version != writer() {
        return Err(PersistError::OtherVersion {
            written_by: version,
        });
    }
    let (value, trailing) =
        postcard::take_from_bytes(rest).map_err(|e| PersistError::Malformed(e.to_string()))?;
    if !trailing.is_empty() {
        return Err(PersistError::Malformed(
            "trailing bytes after saved value".into(),
        ));
    }
    Ok(value)
}

// ---- shared handles ----------------------------------------------------------

#[derive(Default)]
struct Tables {
    /// Writing: each handle met so far, by its type and address, with its
    /// position in the order first met.
    written: HashMap<(TypeId, usize), u32>,
    /// Reading: each handle read so far, in the order first met.
    read: Vec<Option<Box<dyn Any>>>,
    /// How many [`to_bytes`] / [`from_bytes`] calls are open on this thread.
    depth: usize,
}

thread_local! {
    static TABLES: RefCell<Tables> = RefCell::new(Tables::default());
}

/// One write or read: the handle tables live exactly as long as the
/// outermost one, so two saves never see each other's handles.
struct Scope;

impl Scope {
    fn enter() -> Self {
        TABLES.with_borrow_mut(|t| t.depth += 1);
        Self
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        TABLES.with_borrow_mut(|t| {
            t.depth -= 1;
            if t.depth == 0 {
                t.written.clear();
                t.read.clear();
            }
        });
    }
}

/// A handle on the wire: its value the first time, its position after.
#[derive(Serialize, Deserialize)]
enum Handle<T> {
    New(T),
    Seen(u32),
}

/// Something holding shared handles: an `Arc`, or a container of them. What
/// [`shared`] reads and writes.
pub trait Shares: Sized {
    /// Writes `self`, each handle in it once.
    ///
    /// # Errors
    ///
    /// The serializer's.
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;
    /// Reads what [`write`](Self::write) wrote, each handle into one
    /// allocation.
    ///
    /// # Errors
    ///
    /// The deserializer's.
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error>;
}

/// The position `key` was first written at, or `None` with `key` recorded
/// as written next.
fn seen(key: (TypeId, usize)) -> Option<u32> {
    TABLES.with_borrow_mut(|t| {
        let next = u32::try_from(t.written.len()).unwrap_or(u32::MAX);
        match t.written.entry(key) {
            std::collections::hash_map::Entry::Occupied(at) => Some(*at.get()),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(next);
                None
            }
        }
    })
}

/// The writer numbers a new handle before visiting its children. Reserve
/// that position before decoding the payload, leaving it unavailable to
/// back references until the handle has been built.
struct Reserved<T> {
    slot: usize,
    value: T,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Reserved<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let slot = TABLES.with_borrow_mut(|t| {
            let next = t.read.len();
            t.read.push(None);
            next
        });
        Ok(Self {
            slot,
            value: T::deserialize(deserializer)?,
        })
    }
}

fn read_handle<'de, D, T, H>(
    deserializer: D,
    build: impl FnOnce(T) -> Result<H, D::Error>,
) -> Result<H, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
    H: Any + Clone,
{
    match Handle::<Reserved<T>>::deserialize(deserializer)? {
        Handle::New(Reserved { slot, value }) => {
            let handle = build(value)?;
            TABLES.with_borrow_mut(|t| t.read[slot] = Some(Box::new(handle.clone())));
            Ok(handle)
        }
        Handle::Seen(at) => TABLES.with_borrow(|t| {
            t.read
                .get(at as usize)
                .and_then(Option::as_ref)
                .and_then(|held| held.downcast_ref::<H>())
                .cloned()
                .ok_or_else(|| serde::de::Error::custom(format!("handle {at} was not read before")))
        }),
    }
}

impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> Shares for Arc<T> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match seen((TypeId::of::<T>(), Arc::as_ptr(self) as usize)) {
            Some(at) => Handle::<&T>::Seen(at).serialize(serializer),
            None => Handle::New(&**self).serialize(serializer),
        }
    }

    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_handle(deserializer, |value| Ok(Arc::new(value)))
    }
}

/// `&T` written through [`Shares`].
struct Out<'a, T>(&'a T);

impl<T: Shares> Serialize for Out<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.write(serializer)
    }
}

/// `T` read through [`Shares`].
struct In<T>(T);

impl<'de, T: Shares> Deserialize<'de> for In<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::read(deserializer).map(In)
    }
}

impl<T: Shares> Shares for Option<T> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_ref().map(Out).serialize(serializer)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Option::<In<T>>::deserialize(deserializer)?.map(|v| v.0))
    }
}

impl<T: Shares> Shares for Vec<T> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(Out))
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Vec::<In<T>>::deserialize(deserializer)?
            .into_iter()
            .map(|v| v.0)
            .collect())
    }
}

impl<K, T> Shares for BTreeMap<K, T>
where
    K: Serialize + DeserializeOwned + Ord,
    T: Shares,
{
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter().map(|(k, v)| (k, Out(v))))
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(BTreeMap::<K, In<T>>::deserialize(deserializer)?
            .into_iter()
            .map(|(k, v)| (k, v.0))
            .collect())
    }
}

/// A pair whose second member holds handles: `(date, Arc<..>)` and the like.
impl<A, T> Shares for (A, T)
where
    A: Serialize + DeserializeOwned,
    T: Shares,
{
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (&self.0, Out(&self.1)).serialize(serializer)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (a, t) = <(A, In<T>)>::deserialize(deserializer)?;
        Ok((a, t.0))
    }
}

/// `#[serde(with = "crate::persist::shared")]`: a field of shared handles.
pub mod shared {
    use super::Shares;
    use serde::{Deserializer, Serializer};

    /// Writes the field, each handle once.
    ///
    /// # Errors
    ///
    /// The serializer's.
    pub fn serialize<T: Shares, S: Serializer>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.write(serializer)
    }

    /// Reads the field, each handle into one allocation.
    ///
    /// # Errors
    ///
    /// The deserializer's.
    pub fn deserialize<'de, T: Shares, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        T::read(deserializer)
    }
}

/// `#[serde(with = "crate::persist::inline")]`: a handle held to make copies
/// cheap, not to share state, written as the value it holds — the saved form
/// of the unwrapped value, byte for byte — and read back into a handle of its
/// own.
pub mod inline {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    /// Writes the value the handle holds.
    ///
    /// # Errors
    ///
    /// The serializer's.
    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Arc<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        T::serialize(value, serializer)
    }

    /// Reads a value into a handle.
    ///
    /// # Errors
    ///
    /// The deserializer's.
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<T>, D::Error> {
        T::deserialize(deserializer).map(Arc::new)
    }
}

// ---- dates -------------------------------------------------------------------

/// Something holding dates: a date, or a container or tuple of them. What
/// [`dates`] reads and writes, each date as its day number.
pub trait Dates: Sized {
    /// Writes `self`, each date as its day number.
    ///
    /// # Errors
    ///
    /// The serializer's.
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;
    /// Reads what [`write`](Self::write) wrote.
    ///
    /// # Errors
    ///
    /// The deserializer's, or a day number no date has.
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error>;
}

impl Dates for Date {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i32(crate::dates::ordinal(*self))
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let day = i32::deserialize(deserializer)?;
        crate::dates::from_ordinal(day)
            .ok_or_else(|| serde::de::Error::custom(format!("day {day} is no date")))
    }
}

/// What rides beside a date in a tuple or a container, written as it always
/// is: a value whose own dates, if any, its derive already writes as day
/// numbers.
macro_rules! undated {
    ($($t:ty),*) => {$(
        impl $crate::persist::Dates for $t {
            fn write<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serde::Serialize::serialize(self, serializer)
            }
            fn read<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                <$t as serde::Deserialize>::deserialize(deserializer)
            }
        }
    )*};
}
pub(crate) use undated;

undated!(f64, bool, String);

/// A shared name, written as its text — the bytes a `String` writes — and
/// read back as a name of its own.
impl Dates for Arc<str> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Arc::from)
    }
}

/// A shared handle whose value holds dates: each handle written once, as
/// [`shared`] writes it, its dates as day numbers.
impl<T: Dates + Send + Sync + 'static> Dates for Arc<T> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match seen((TypeId::of::<T>(), Arc::as_ptr(self) as usize)) {
            Some(at) => Handle::<DatesOut<'_, T>>::Seen(at).serialize(serializer),
            None => Handle::New(DatesOut(&**self)).serialize(serializer),
        }
    }

    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_handle(deserializer, |value: DatesIn<T>| Ok(Arc::new(value.0)))
    }
}

impl<K: Dates + Ord, V: Dates> Dates for BTreeMap<K, V> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter().map(|(k, v)| (DatesOut(k), DatesOut(v))))
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(
            BTreeMap::<DatesIn<K>, DatesIn<V>>::deserialize(deserializer)?
                .into_iter()
                .map(|(k, v)| (k.0, v.0))
                .collect(),
        )
    }
}

/// `&T` written through [`Dates`].
struct DatesOut<'a, T>(&'a T);

impl<T: Dates> Serialize for DatesOut<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.write(serializer)
    }
}

/// `T` read through [`Dates`].
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct DatesIn<T>(T);

impl<'de, T: Dates> Deserialize<'de> for DatesIn<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::read(deserializer).map(DatesIn)
    }
}

impl<T: Dates> Dates for Option<T> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_ref().map(DatesOut).serialize(serializer)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Option::<DatesIn<T>>::deserialize(deserializer)?.map(|v| v.0))
    }
}

impl<T: Dates> Dates for Vec<T> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(DatesOut))
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Vec::<DatesIn<T>>::deserialize(deserializer)?
            .into_iter()
            .map(|v| v.0)
            .collect())
    }
}

impl<A: Dates, B: Dates> Dates for (A, B) {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (DatesOut(&self.0), DatesOut(&self.1)).serialize(serializer)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (a, b) = <(DatesIn<A>, DatesIn<B>)>::deserialize(deserializer)?;
        Ok((a.0, b.0))
    }
}

impl<A: Dates, B: Dates, C: Dates> Dates for (A, B, C) {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (DatesOut(&self.0), DatesOut(&self.1), DatesOut(&self.2)).serialize(serializer)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (a, b, c) = <(DatesIn<A>, DatesIn<B>, DatesIn<C>)>::deserialize(deserializer)?;
        Ok((a.0, b.0, c.0))
    }
}

/// `#[serde(with = "crate::persist::dates")]`: a field of dates, each
/// written as its day number rather than its ISO text — a schedule is
/// mostly dates, and the text costs eleven bytes and a parse apiece.
pub mod dates {
    use super::Dates;
    use serde::{Deserializer, Serializer};

    /// Writes the field, each date as its day number.
    ///
    /// # Errors
    ///
    /// The serializer's.
    pub fn serialize<T: Dates, S: Serializer>(value: &T, serializer: S) -> Result<S::Ok, S::Error> {
        value.write(serializer)
    }

    /// Reads the field.
    ///
    /// # Errors
    ///
    /// The deserializer's, or a day number no date has.
    pub fn deserialize<'de, T: Dates, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        T::read(deserializer)
    }
}

// ---- static spellings --------------------------------------------------------

/// Every spelling read back as `&'static str`, each leaked once.
static SPELLINGS: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);

/// `text` as a `&'static str`: the one already read, or `text` leaked.
pub(crate) fn intern(text: &str) -> &'static str {
    let mut held = SPELLINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let set = held.get_or_insert_with(HashSet::new);
    if let Some(&known) = set.get(text) {
        return known;
    }
    let leaked: &'static str = Box::leak(text.to_owned().into_boxed_str());
    set.insert(leaked);
    leaked
}

/// Something holding static spellings. What [`interned`] reads.
pub trait Spells: Sized {
    /// Reads the value, each spelling interned.
    ///
    /// # Errors
    ///
    /// The deserializer's.
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error>;
}

impl Spells for &'static str {
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(intern(&String::deserialize(deserializer)?))
    }
}

/// `T` read through [`Spells`].
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Spelt<T>(T);

impl<'de, T: Spells> Deserialize<'de> for Spelt<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::read(deserializer).map(Spelt)
    }
}

/// A key pairing a spelling with an owned text: `(store, key)`.
impl Spells for (&'static str, String) {
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (a, b) = <(String, String)>::deserialize(deserializer)?;
        Ok((intern(&a), b))
    }
}

impl<K: Spells + Ord, V: DeserializeOwned> Spells for BTreeMap<K, V> {
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(BTreeMap::<Spelt<K>, V>::deserialize(deserializer)?
            .into_iter()
            .map(|(k, v)| (k.0, v))
            .collect())
    }
}

/// `#[serde(deserialize_with = "crate::persist::interned")]`: a field of
/// static spellings, read into the interned set.
///
/// # Errors
///
/// The deserializer's.
pub fn interned<'de, T: Spells, D: Deserializer<'de>>(deserializer: D) -> Result<T, D::Error> {
    T::read(deserializer)
}

// ---- calendars ----------------------------------------------------------------

use crate::statics::calendars::{
    Calendar, DataCalendar, JointCalendar, JointCalendarRule, NullCalendar, WeekendsOnly,
};
use jiff::civil::Date;

/// A calendar as it is saved: by the code that names it in the registry, or
/// by its closures where no code rebuilds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SavedCalendar {
    /// Every day open.
    Null,
    /// Closed on Saturdays and Sundays only.
    WeekendsOnly,
    /// The registry's calendar under this code: shipped data, the same in
    /// every process.
    Named(String),
    /// A calendar of its own: its weekend and its listed closures.
    Listed {
        /// The calendar's name.
        name: String,
        /// Closed weekdays, Monday first.
        weekmask: [bool; 7],
        /// Its closures beyond the weekend.
        #[serde(with = "dates")]
        holidays: Vec<Date>,
    },
    /// Members joined under a rule.
    Joint {
        /// The members, each saved.
        members: Vec<SavedCalendar>,
        /// How they combine.
        rule: JointCalendarRule,
    },
    /// A calendar this crate did not build, which has no saved form. Writing
    /// it fails, naming it.
    Opaque(String),
}

impl SavedCalendar {
    /// `calendar` by its code, where the registry's calendar under its name
    /// is this very calendar and was not ingested at run time — a code another
    /// process reads back the same.
    pub(crate) fn by_name(calendar: &(impl Calendar + ?Sized)) -> Option<Self> {
        let name = calendar.name();
        if name.is_empty()
            || crate::statics::calendars::ingested_calendars()
                .iter()
                .any(|code| name.split(',').any(|part| part.trim() == code))
        {
            return None;
        }
        let found = crate::statics::calendars::lookup(name).ok()?;
        std::ptr::addr_eq(std::ptr::from_ref(calendar), Arc::as_ptr(&found))
            .then(|| Self::Named(name.to_owned()))
    }

    /// The calendar this saves.
    ///
    /// # Errors
    ///
    /// Where a code no longer names a calendar, or the saved calendar was
    /// opaque.
    pub fn rebuild(
        self,
    ) -> Result<Arc<dyn Calendar>, crate::statics::calendars::CalendarParseError> {
        Ok(match self {
            Self::Null => Arc::new(NullCalendar),
            Self::WeekendsOnly => Arc::new(WeekendsOnly),
            Self::Named(code) => crate::statics::calendars::lookup(&code)?,
            Self::Listed {
                name,
                weekmask,
                holidays,
            } => Arc::new(DataCalendar::new(
                name,
                holidays.into_iter().collect(),
                weekmask,
            )),
            Self::Joint { members, rule } => Arc::new(JointCalendar::new(
                members
                    .into_iter()
                    .map(Self::rebuild)
                    .collect::<Result<_, _>>()?,
                rule,
            )),
            Self::Opaque(name) => {
                return Err(crate::statics::calendars::CalendarParseError::Opaque(name));
            }
        })
    }
}

/// A calendar handle: saved as its [`SavedCalendar`], once per handle as any
/// shared handle is, and read back as the registry's own handle where it was
/// one.
impl Shares for Arc<dyn Calendar> {
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let key = (
            TypeId::of::<dyn Calendar>(),
            Arc::as_ptr(self).cast::<()>() as usize,
        );
        if let Some(at) = seen(key) {
            return Handle::<SavedCalendar>::Seen(at).serialize(serializer);
        }
        match self.persisted() {
            SavedCalendar::Opaque(name) => Err(serde::ser::Error::custom(format!(
                "the calendar {name:?} was not built by helixrs and has no saved form"
            ))),
            saved => Handle::New(saved).serialize(serializer),
        }
    }

    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_handle(deserializer, |saved: SavedCalendar| {
            saved.rebuild().map_err(serde::de::Error::custom)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A static spelling under a name: serde's derive borrows any field
    /// written `&str` from the input, and an alias keeps it to the
    /// `interned` reader.
    type Spelling = &'static str;

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Pair {
        #[serde(with = "shared")]
        a: Arc<Vec<f64>>,
        #[serde(with = "shared")]
        b: Option<Arc<Vec<f64>>>,
        #[serde(deserialize_with = "interned")]
        code: Spelling,
    }

    /// The three roots a binding saves.
    #[test]
    fn the_roots_persist() {
        fn persists<T: Serialize + DeserializeOwned>() {}
        persists::<crate::instruments::AnyInstrument>();
        persists::<crate::market::store::MarketContext>();
        persists::<crate::trading::Book>();
    }

    #[test]
    fn a_handle_shared_by_two_fields_reads_back_shared() {
        let one = Arc::new(vec![1.0, 2.0]);
        let pair = Pair {
            a: Arc::clone(&one),
            b: Some(Arc::clone(&one)),
            code: "USD-SOFR",
        };
        let back: Pair = from_bytes(&to_bytes(&pair).expect("writes")).expect("reads");
        assert_eq!(back, pair);
        assert!(Arc::ptr_eq(&back.a, back.b.as_ref().expect("held")));
    }

    #[test]
    fn nested_handles_keep_both_positions() {
        #[derive(Serialize, Deserialize)]
        struct Nested {
            #[serde(with = "shared")]
            pairs: Vec<Arc<Pair>>,
            #[serde(with = "shared")]
            inner: Arc<Vec<f64>>,
        }
        let inner = Arc::new(vec![1.0]);
        let outer = Arc::new(Pair {
            a: Arc::clone(&inner),
            b: Some(Arc::clone(&inner)),
            code: "USD-SOFR",
        });
        let value = Nested {
            pairs: vec![Arc::clone(&outer), outer],
            inner,
        };
        let back: Nested = from_bytes(&to_bytes(&value).unwrap()).unwrap();
        assert!(Arc::ptr_eq(&back.pairs[0], &back.pairs[1]));
        assert!(Arc::ptr_eq(&back.pairs[0].a, &back.inner));
        assert!(Arc::ptr_eq(back.pairs[0].b.as_ref().unwrap(), &back.inner));
    }

    #[test]
    fn a_valid_prefix_is_not_a_complete_state() {
        let mut bytes = to_bytes(&42u32).unwrap();
        bytes.push(99);
        assert!(matches!(
            from_bytes::<u32>(&bytes),
            Err(PersistError::Malformed(_))
        ));
        let pair = to_bytes(&(42u32, 99u32)).unwrap();
        assert!(matches!(
            from_bytes::<u32>(&pair),
            Err(PersistError::Malformed(_))
        ));
        assert_eq!(from_bytes::<(u32, u32)>(&pair).unwrap(), (42, 99));
    }

    #[test]
    fn two_reads_share_nothing_but_their_spellings() {
        let pair = Pair {
            a: Arc::new(vec![1.0]),
            b: None,
            code: "EUR-ESTR",
        };
        let bytes = to_bytes(&pair).expect("writes");
        let x: Pair = from_bytes(&bytes).expect("reads");
        let y: Pair = from_bytes(&bytes).expect("reads");
        assert!(!Arc::ptr_eq(&x.a, &y.a));
        assert!(std::ptr::eq(x.code, y.code));
    }

    /// Fixings by index and date, as a fixing history holds them.
    type Prints = Arc<BTreeMap<(String, Date), Vec<f64>>>;

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Dated {
        #[serde(with = "dates")]
        on: Date,
        #[serde(with = "dates")]
        prints: Prints,
        #[serde(with = "dates")]
        again: Option<(Date, Prints)>,
    }

    #[test]
    fn a_date_is_saved_as_its_day_number() {
        let day = |y, m, d| Date::new(y, m, d).expect("a date");
        let bare = |on| {
            #[derive(Serialize)]
            struct One(#[serde(with = "dates")] Date);
            postcard::to_stdvec(&One(on)).expect("writes")
        };
        // a varint day number, not eleven bytes of ISO text
        assert_eq!(bare(day(2026, 1, 1)).len(), 3);

        let prints = Arc::new(BTreeMap::from([
            (("USD-SOFR".to_owned(), day(2026, 10, 19)), vec![0.043]),
            (
                ("USD-SOFR".to_owned(), day(2026, 10, 20)),
                vec![0.0431, 0.0432],
            ),
        ]));
        for on in [
            Date::MIN,
            day(1, 1, 1),
            day(1970, 1, 1),
            day(2026, 2, 28),
            Date::MAX,
        ] {
            let value = Dated {
                on,
                prints: Arc::clone(&prints),
                again: Some((on, Arc::clone(&prints))),
            };
            let bytes = to_bytes(&value).expect("writes");
            assert!(!bytes.windows(4).any(|w| w == b"2026"), "no text dates");
            let back: Dated = from_bytes(&bytes).expect("reads");
            assert_eq!(back, value);
            let (_, again) = back.again.as_ref().expect("held");
            assert!(Arc::ptr_eq(&back.prints, again), "one handle, still shared");
        }
    }

    #[test]
    fn a_day_number_no_date_has_is_refused() {
        #[derive(Serialize)]
        struct Day(i32);
        #[derive(Deserialize, Debug)]
        struct One(
            #[serde(with = "dates")]
            #[allow(dead_code, reason = "only read")]
            Date,
        );
        let bytes = to_bytes(&Day(i32::MAX)).expect("writes");
        let refused = from_bytes::<One>(&bytes).expect_err("no such date");
        // postcard keeps a custom message to itself: refused as malformed
        assert!(matches!(refused, PersistError::Malformed(_)), "{refused}");
    }

    #[derive(Serialize, Deserialize)]
    struct Calendars(#[serde(with = "shared")] Vec<Arc<dyn Calendar>>);

    fn round_trip(calendars: Vec<Arc<dyn Calendar>>) -> Vec<Arc<dyn Calendar>> {
        let bytes = to_bytes(&Calendars(calendars)).expect("writes");
        from_bytes::<Calendars>(&bytes).expect("reads").0
    }

    fn same_days(a: &dyn Calendar, b: &dyn Calendar) {
        let mut day = Date::new(2020, 1, 1).expect("a date");
        let end = Date::new(2032, 1, 1).expect("a date");
        while day < end {
            assert_eq!(a.is_business_day(day), b.is_business_day(day), "{day}");
            assert_eq!(a.is_holiday(day), b.is_holiday(day), "{day}");
            day = day.tomorrow().expect("a date");
        }
        assert_eq!(a.name(), b.name());
    }

    /// A registry calendar is saved by its code and read back as the
    /// registry's own handle — the shipped data is not copied per read.
    #[test]
    fn a_registry_calendar_reads_back_as_the_registry_handle() {
        let gblo = crate::statics::calendars::lookup("GBLO").expect("shipped");
        let joint = crate::statics::calendars::lookup("GBLO,USNY").expect("shipped");
        let back = round_trip(vec![
            Arc::clone(&gblo),
            Arc::clone(&joint),
            Arc::clone(&gblo),
        ]);
        assert!(Arc::ptr_eq(&back[0], &gblo));
        assert!(Arc::ptr_eq(&back[1], &joint));
        assert!(Arc::ptr_eq(&back[2], &gblo));
        assert_eq!(gblo.persisted(), SavedCalendar::Named("GBLO".into()));
    }

    /// A calendar of the caller's own — amended, joined by hand, or the two
    /// fixed kinds — is saved by its closures and reads back closing the same
    /// days, and one handle held twice is still one handle.
    #[test]
    fn a_calendar_of_its_own_reads_back_closing_the_same_days() {
        let gblo = crate::statics::calendars::lookup("GBLO").expect("shipped");
        let usny = crate::statics::calendars::lookup("USNY").expect("shipped");
        let christmas_eve = Date::new(2027, 12, 24).expect("a date");
        let amended =
            crate::statics::calendars::amended(&*gblo, &[christmas_eve], &[]).expect("amends");
        let joint: Arc<dyn Calendar> = Arc::new(JointCalendar::new(
            vec![Arc::clone(&amended), usny],
            JointCalendarRule::JoinBusinessDays,
        ));
        let null: Arc<dyn Calendar> = Arc::new(NullCalendar);
        let weekends: Arc<dyn Calendar> = Arc::new(WeekendsOnly);
        assert!(matches!(amended.persisted(), SavedCalendar::Listed { .. }));
        assert!(matches!(joint.persisted(), SavedCalendar::Joint { .. }));

        let before = vec![amended, joint, null, weekends];
        let mut twice = before.clone();
        twice.push(Arc::clone(&before[0]));
        let back = round_trip(twice);
        for (a, b) in before.iter().zip(&back) {
            same_days(&**a, &**b);
        }
        assert!(!back[0].is_business_day(christmas_eve));
        assert!(Arc::ptr_eq(&back[0], &back[4]));
    }

    #[test]
    fn bytes_from_another_version_or_format_are_refused() {
        let other = postcard::to_stdvec(&(MAGIC, "0.0.0-elsewhere", 1u8)).expect("writes");
        assert_eq!(
            from_bytes::<u8>(&other),
            Err(PersistError::OtherVersion {
                written_by: "0.0.0-elsewhere".into()
            })
        );
        assert_eq!(from_bytes::<u8>(b"\x03abc"), Err(PersistError::NotState));
    }

    /// Saved enum discriminants depend on declaration order. Reordering
    /// variants requires a new serialization format.
    #[test]
    fn saved_enum_discriminants_match_the_wire_format() {
        use crate::statics::conventions::{BusinessDayConvention, RollConvention};
        use crate::statics::time::period::PeriodUnit;
        let saved = |bytes: &[u8]| bytes.to_vec();
        assert_eq!(
            postcard::to_stdvec(&BusinessDayConvention::Unadjusted).expect("writes"),
            saved(&[4])
        );
        assert_eq!(
            postcard::to_stdvec(&RollConvention::Unadjusted).expect("writes"),
            saved(&[5])
        );
        assert_eq!(
            postcard::to_stdvec(&PeriodUnit::Term).expect("writes"),
            saved(&[4])
        );
        assert_eq!(
            postcard::from_bytes::<PeriodUnit>(&[2]).expect("reads"),
            PeriodUnit::Month
        );
    }

    /// State this version wrote under the format before is refused, and the
    /// refusal names the format that wrote it and this one.
    #[test]
    fn state_saved_under_the_format_before_is_refused_naming_both() {
        let earlier = format!("{} format {}", env!("CARGO_PKG_VERSION"), FORMAT - 1);
        let bytes = postcard::to_stdvec(&(MAGIC, &earlier, 1u8)).expect("writes");
        let refused = from_bytes::<u8>(&bytes).expect_err("another format");
        assert_eq!(
            refused,
            PersistError::OtherVersion {
                written_by: earlier
            }
        );
        let message = refused.to_string();
        assert!(
            message.contains(&format!("format {}", FORMAT - 1))
                && message.contains(&format!("format {FORMAT}")),
            "{message}"
        );
    }
}
