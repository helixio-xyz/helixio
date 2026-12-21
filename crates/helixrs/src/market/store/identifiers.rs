//! Borrowed lookup keys, projection keys and the identities of lifted inputs.

use crate::market::context::CollateralSpec;
use crate::market::risk::{CurveId, MarkId, VolSurfaceId};
use crate::marketdata::fx::CurrencyPair;
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId};
use crate::statics::listed_future::ListedFutureId;
use crate::statics::money::Currency;

/// The input a span of the lifted vector came from: the family identity
/// itself, owned by the span, plus the one span a family contributes beside
/// its identity — a survival term's recovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InputId {
    /// A term structure — rate, survival or inflation curve — by identity.
    Term(CurveId),
    /// The fixing store, whose parameters are its published observations.
    Fixings,
    /// The FX store, whose parameters are its quoted spots.
    Fx,
    /// One vol surface, by identity, whose parameters are its node vols.
    Vol(VolSurfaceId),
    /// One credit's market recovery, a single parameter.
    Recovery(CreditCurveId),
    /// One model mark, by identity, whose parameters are the mark's own.
    Mark(MarkId),
}

/// Where one input's parameters sit in the lifted vector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) source: InputId,
    pub(super) start: usize,
    pub(super) len: usize,
}

impl Span {
    pub(super) fn range(&self) -> std::ops::Range<usize> {
        self.start..self.start + self.len
    }
}

/// A curve key by reference — what a lookup compares against, so resolving a
/// trade owns no string to name a curve the instrument already names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CurveIdRef<'a> {
    Discount(&'a CollateralSpec),
    Projection(&'a str),
    Credit(&'a CreditCurveId),
    Repo(&'a str),
    SecuritySpread(&'a str),
    Inflation(&'a str),
}

/// A vol surface identity by reference — what a lookup on the resolution
/// path compares against, so resolving a trade owns no string to name a
/// surface the instrument already names. Variants in [`VolSurfaceId`]'s
/// order, so the two compare alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum VolSurfaceIdRef<'a> {
    Fx(CurrencyPair),
    Swaption(Currency),
    Cap(Currency),
    BondYield(&'a str),
    Credit(&'a CreditCurveId),
    YoyInflation(&'a str),
    CpiInflation(&'a str),
    FutureOption(&'a ListedFutureId),
    Equity(&'a str),
}

/// A mark identity by reference, for the same reason. Variants in
/// [`MarkId`]'s order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum MarkIdRef<'a> {
    BaseCorrelation(&'a CreditIndexId),
    CmsSpreadCorrelation(&'a str, &'a str),
    BasketCorrelation(&'a str),
    RecoveryFloor(&'a CreditIndexId),
    CopulaDof(&'a CreditIndexId),
    FuturePrice(&'a ListedFutureId),
    EquitySpot(&'a str),
    Exogenous(&'a str),
}

impl VolSurfaceId {
    pub(super) fn as_ref(&self) -> VolSurfaceIdRef<'_> {
        match self {
            VolSurfaceId::Fx(pair) => VolSurfaceIdRef::Fx(*pair),
            VolSurfaceId::Swaption(c) => VolSurfaceIdRef::Swaption(*c),
            VolSurfaceId::Cap(c) => VolSurfaceIdRef::Cap(*c),
            VolSurfaceId::BondYield(key) => VolSurfaceIdRef::BondYield(key),
            VolSurfaceId::Credit(name) => VolSurfaceIdRef::Credit(name),
            VolSurfaceId::YoyInflation(index) => VolSurfaceIdRef::YoyInflation(index),
            VolSurfaceId::CpiInflation(index) => VolSurfaceIdRef::CpiInflation(index),
            VolSurfaceId::FutureOption(contract) => VolSurfaceIdRef::FutureOption(contract),
            VolSurfaceId::Equity(name) => VolSurfaceIdRef::Equity(name),
        }
    }
}

impl MarkId {
    pub(super) fn as_ref(&self) -> MarkIdRef<'_> {
        match self {
            MarkId::BaseCorrelation(index) => MarkIdRef::BaseCorrelation(index),
            MarkId::CmsSpreadCorrelation(a, b) => MarkIdRef::CmsSpreadCorrelation(a, b),
            MarkId::BasketCorrelation(key) => MarkIdRef::BasketCorrelation(key),
            MarkId::RecoveryFloor(index) => MarkIdRef::RecoveryFloor(index),
            MarkId::CopulaDof(index) => MarkIdRef::CopulaDof(index),
            MarkId::FuturePrice(contract) => MarkIdRef::FuturePrice(contract),
            MarkId::EquitySpot(name) => MarkIdRef::EquitySpot(name),
            MarkId::Exogenous(label) => MarkIdRef::Exogenous(label),
        }
    }
}

impl CurveIdRef<'_> {
    /// Whether `other` names the same role, whatever its key.
    pub(super) fn same_role(self, other: CurveIdRef<'_>) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }

    /// The owned key, for an error message or a risk row.
    pub(super) fn to_owned(self) -> CurveId {
        match self {
            CurveIdRef::Discount(c) => CurveId::Discount(c.clone()),
            CurveIdRef::Projection(k) => CurveId::Projection(k.to_owned()),
            CurveIdRef::Credit(k) => CurveId::Credit((*k).clone()),
            CurveIdRef::Repo(k) => CurveId::Repo(k.to_owned()),
            CurveIdRef::SecuritySpread(k) => CurveId::SecuritySpread(k.to_owned()),
            CurveIdRef::Inflation(k) => CurveId::Inflation(k.to_owned()),
        }
    }
}

impl CurveId {
    pub(super) fn as_ref(&self) -> CurveIdRef<'_> {
        match self {
            CurveId::Discount(c) => CurveIdRef::Discount(c),
            CurveId::Projection(k) => CurveIdRef::Projection(k),
            CurveId::Credit(k) => CurveIdRef::Credit(k),
            CurveId::Repo(k) => CurveIdRef::Repo(k),
            CurveId::SecuritySpread(k) => CurveIdRef::SecuritySpread(k),
            CurveId::Inflation(k) => CurveIdRef::Inflation(k),
        }
    }

    pub(super) fn matches(&self, key: CurveIdRef<'_>) -> bool {
        match (self, key) {
            (CurveId::Discount(a), CurveIdRef::Discount(b)) => a == b,
            (CurveId::Credit(a), CurveIdRef::Credit(b)) => a == b,
            (CurveId::Projection(a), CurveIdRef::Projection(b))
            | (CurveId::Repo(a), CurveIdRef::Repo(b))
            | (CurveId::SecuritySpread(a), CurveIdRef::SecuritySpread(b))
            | (CurveId::Inflation(a), CurveIdRef::Inflation(b)) => a == b,
            _ => false,
        }
    }
}

/// An input identity by reference — what a lookup on the resolution path
/// compares a span against, so resolving a trade owns no key.
#[derive(Clone, Copy, Debug)]
pub(super) enum SourceRef<'a> {
    Term(CurveIdRef<'a>),
    Fx,
    Vol(VolSurfaceIdRef<'a>),
    Recovery(&'a CreditCurveId),
    Mark(MarkIdRef<'a>),
    Fixings,
}

impl InputId {
    pub(super) fn matches(&self, key: SourceRef<'_>) -> bool {
        match (self, key) {
            (InputId::Term(id), SourceRef::Term(k)) => id.matches(k),
            (InputId::Recovery(credit), SourceRef::Recovery(k)) => credit == k,
            (InputId::Vol(id), SourceRef::Vol(k)) => id.as_ref() == k,
            (InputId::Mark(id), SourceRef::Mark(k)) => id.as_ref() == k,
            (InputId::Fixings, SourceRef::Fixings) | (InputId::Fx, SourceRef::Fx) => true,
            _ => false,
        }
    }
}

/// What a projection curve may be keyed under.
///
/// A projection key is a string in the rate-index namespace. It reaches
/// [`MarketContext::with_projection_checked`](super::MarketContext::with_projection_checked) two ways, and they warrant different
/// treatment:
///
/// - **A code a caller typed** is where a typo enters. It is checked against the
///   registry, and an unknown one is refused naming the registered set.
/// - **An index value** has already established what it is. There is no typo to
///   catch, so it is taken at its word and keyed under the name a leg on that
///   index would carry. This is what lets a caller pin a curve for an index they
///   built rather than resolved, without registering it first.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProjectionKey {
    /// A string naming an index, to be checked against the registry.
    Typed(String),
    /// The key of an index that is already in hand.
    Resolved(String),
}

impl ProjectionKey {
    /// The string this key stores under.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            ProjectionKey::Typed(s) | ProjectionKey::Resolved(s) => s,
        }
    }
}

impl From<&str> for ProjectionKey {
    fn from(s: &str) -> Self {
        ProjectionKey::Typed(s.to_owned())
    }
}

impl From<String> for ProjectionKey {
    fn from(s: String) -> Self {
        ProjectionKey::Typed(s)
    }
}

impl From<&crate::statics::indices::IborIndex> for ProjectionKey {
    fn from(i: &crate::statics::indices::IborIndex) -> Self {
        ProjectionKey::Resolved(i.code())
    }
}

impl From<&crate::statics::indices::OvernightIndex> for ProjectionKey {
    fn from(i: &crate::statics::indices::OvernightIndex) -> Self {
        // `code()`, not `name`. An overnight index's name is the bare `"SOFR"`
        // while every product on it projects under the registry code
        // `"USD-SOFR"` — so keying on the name would pin a curve nothing
        // ever resolves, and do it silently, which is the failure
        // `with_projection_checked` exists to prevent.
        ProjectionKey::Resolved(i.code())
    }
}

impl From<&crate::statics::indices::AnyIndex> for ProjectionKey {
    fn from(i: &crate::statics::indices::AnyIndex) -> Self {
        use crate::statics::indices::AnyIndex;
        match i {
            AnyIndex::Ibor(x) => ProjectionKey::from(x),
            AnyIndex::Overnight(x) => ProjectionKey::from(x),
            // The two rate kinds above are the ones a projection curve is for,
            // and each keys on its own `code()`. An FX or price index reaches a
            // market by another door — `with_inflation_curve` takes a plain string
            // key, and an FX rate resolves through the FX conventions — so this
            // arm exists for exhaustiveness rather than as a path either kind
            // travels. It keys on the name, which for a price index is *not*
            // its registry code (`CPURNSA` against `US-CPI-U`) and is not
            // derivable from one; anything that starts routing a price index
            // through here must match the registry rather than extend this.
            other => ProjectionKey::Resolved(other.name().to_owned()),
        }
    }
}
