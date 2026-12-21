//! The credit-curve identity — what a CDS contract references and what the
//! market keys a survival curve by (pure reference data).
//!
//! A credit curve on a desk is identified by more than an entity's name: a
//! single name by the **reference entity**, its **seniority**, its
//! **documentation clause** and the **currency** it is quoted in, an index by
//! its **family**, **series** and **version**. One string holds none of
//! that; with these, an issuer's senior and subordinated curves, its USD and
//! EUR curves, and an index's v1 and v2 after a credit event sit in one market
//! side by side. Three types carry it, each where it comes from:
//!
//! - [`ReferenceEntity`] is what a single-name **contract** references —
//!   entity, seniority, documentation clause. No currency: the contract
//!   already states its own.
//! - [`CreditIndexId`] is what an index **contract** references — family,
//!   series, version. The version is in the key because both versions trade
//!   after a credit event.
//! - [`CreditCurveId`] is what the **market** is keyed by: a reference entity
//!   in a currency, or an index.
//!
//! # No defaults
//!
//! The identity fills nothing in. A market key is always fully spelled, so two
//! curves cannot collide because each assumed a different tier. The standard
//! tier and clause come from the contract template
//! ([`CdsTemplate`](crate::statics::templates::credit::CdsTemplate)), which is
//! where a convention belongs.
//!
//! # One spelling
//!
//! `ENTITY/SENIORITY/DOCCLAUSE/CCY` for a name — `ACME/SeniorUnSec/XR14/USD` —
//! and `FAMILY.SERIESvVERSION` for an index — `CDX.NA.IG.45v1`. Every role
//! that wraps the identity keeps its own wrapping: `credit(…)`,
//! `credit_vol(…)`, `credit_quotes(…)`, `recovery_floor(…)`.
//! [`FromStr`](std::str::FromStr) is the inverse of [`Display`](fmt::Display):
//! it tries the name form first (three separators or more, read from the
//! right), then the index form (no separator), and refuses anything else with
//! a message naming both forms.

use std::fmt;

use crate::core::vocabulary::{VocabularyParseError, impl_vocabulary};
use crate::statics::money::Currency;
use crate::statics::securities::Seniority;

/// The ISDA 2014 documentation clause a single-name contract trades under —
/// which restructuring events are credit events, spelled as the market
/// spells them (`XR14`: no restructuring, the North American standard;
/// `MM14`: modified-modified, the European standard; `MR14`: modified;
/// `CR14`: full restructuring).
///
/// Closed, and open to the earlier clauses when a contract needs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DocClause {
    /// Full restructuring, 2014 definitions.
    CR14,
    /// Modified restructuring, 2014 definitions.
    MR14,
    /// Modified-modified restructuring, 2014 definitions — the European
    /// standard.
    MM14,
    /// No restructuring, 2014 definitions — the North American standard.
    XR14,
}

impl_vocabulary! {
    DocClause, "documentation clause";
    CR14 => "CR14";
    MR14 => "MR14";
    MM14 => "MM14";
    XR14 => "XR14";
}

/// What a single-name credit contract references: the entity, the seniority
/// of the debt it protects and the documentation clause it trades under.
///
/// Spelled `ENTITY/SENIORITY/DOCCLAUSE`, read from the right — the seniority
/// and the clause are closed vocabularies, so the entity may itself hold a
/// `/` and still parse back. Ordered by the three fields in that order, so a
/// market keyed by it enumerates an issuer's tiers together.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReferenceEntity {
    /// The reference entity's name — a free string, as a RED code or an LEI
    /// would be if a registry supplied it.
    pub entity: String,
    /// The repayment seniority of the debt the contract protects.
    pub seniority: Seniority,
    /// The documentation clause the contract trades under.
    pub doc_clause: DocClause,
}

impl ReferenceEntity {
    /// A reference entity, every part stated; the entity's surrounding
    /// whitespace taken off, as its spelling's parser takes it off.
    #[must_use]
    pub fn new(entity: impl Into<String>, seniority: Seniority, doc_clause: DocClause) -> Self {
        let entity: String = entity.into();
        let trimmed = entity.trim();
        Self {
            entity: if trimmed.len() == entity.len() {
                entity
            } else {
                trimmed.to_owned()
            },
            seniority,
            doc_clause,
        }
    }

    /// This reference in `currency`: the identity the market keys its curve
    /// by.
    #[must_use]
    pub fn in_currency(self, currency: Currency) -> CreditCurveId {
        CreditCurveId::Name {
            reference: self,
            currency,
        }
    }
}

impl fmt::Display for ReferenceEntity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}/{}/{}",
            self.entity,
            self.seniority.code(),
            self.doc_clause.code()
        )
    }
}

impl std::str::FromStr for ReferenceEntity {
    type Err = CreditIdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let parts: Vec<&str> = trimmed.rsplitn(3, '/').collect();
        let [doc_clause, seniority, entity] = parts[..] else {
            return Err(CreditIdParseError::Shape(trimmed.to_owned()));
        };
        parse_reference(entity, seniority, doc_clause, trimmed)
    }
}

/// The three parts of a reference entity's spelling, each refused by its own
/// vocabulary.
fn parse_reference(
    entity: &str,
    seniority: &str,
    doc_clause: &str,
    whole: &str,
) -> Result<ReferenceEntity, CreditIdParseError> {
    let entity = entity.trim();
    if entity.is_empty() {
        return Err(CreditIdParseError::Shape(whole.to_owned()));
    }
    Ok(ReferenceEntity {
        entity: entity.to_owned(),
        seniority: seniority
            .trim()
            .parse()
            .map_err(CreditIdParseError::Seniority)?,
        doc_clause: doc_clause
            .trim()
            .parse()
            .map_err(CreditIdParseError::DocClause)?,
    })
}

/// What an index contract references: the family, the series and the
/// version — the version incremented by each credit event, and part of the
/// identity because both versions trade for a time.
///
/// Spelled `FAMILY.SERIESvVERSION` — `CDX.NA.IG.45v1`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditIndexId {
    /// The index family: `"CDX.NA.IG"`, `"CDX.NA.HY"`, `"ITRAXX.EUROPE"` or
    /// `"ITRAXX.XOVER"`.
    pub family: String,
    /// The series.
    pub series: u32,
    /// The version, 1 at launch.
    pub version: u32,
}

impl CreditIndexId {
    /// An index identity, every part stated.
    #[must_use]
    pub fn new(family: impl Into<String>, series: u32, version: u32) -> Self {
        Self {
            family: family.into(),
            series,
            version,
        }
    }

    /// The identity after a credit event: the next version of the same
    /// series.
    #[must_use]
    pub fn next_version(&self) -> Self {
        Self {
            family: self.family.clone(),
            series: self.series,
            version: self.version + 1,
        }
    }
}

impl fmt::Display for CreditIndexId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}v{}", self.family, self.series, self.version)
    }
}

impl std::str::FromStr for CreditIndexId {
    type Err = CreditIdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        parse_index(trimmed).ok_or_else(|| CreditIdParseError::Shape(trimmed.to_owned()))
    }
}

/// `FAMILY.SERIESvVERSION`, or nothing where the spelling is not that shape.
fn parse_index(s: &str) -> Option<CreditIndexId> {
    let (family, tail) = s.rsplit_once('.')?;
    let (series, version) = tail.split_once('v')?;
    if family.is_empty() || family.contains('/') {
        return None;
    }
    let all_digits = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
    if !(all_digits(series) && all_digits(version)) {
        return None;
    }
    Some(CreditIndexId {
        family: family.to_owned(),
        series: series.parse().ok()?,
        version: version.parse().ok()?,
    })
}

/// What the market keys a credit curve by: a reference entity in a currency,
/// or an index. A single name and an index share no namespace.
///
/// Names sort before indices; within names by reference then currency, so a
/// market enumerates an issuer's curves together.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CreditCurveId {
    /// A single name's curve, quoted in `currency`.
    Name {
        /// What the contract references.
        reference: ReferenceEntity,
        /// The currency the curve is quoted in — the contract's own.
        currency: Currency,
    },
    /// An index's curve; its currency is the family's.
    Index(CreditIndexId),
}

impl CreditCurveId {
    /// The index this identity names, where it names one.
    #[must_use]
    pub fn index(&self) -> Option<&CreditIndexId> {
        match self {
            CreditCurveId::Index(index) => Some(index),
            CreditCurveId::Name { .. } => None,
        }
    }

    /// The reference entity this identity names, where it names one.
    #[must_use]
    pub fn reference(&self) -> Option<&ReferenceEntity> {
        match self {
            CreditCurveId::Name { reference, .. } => Some(reference),
            CreditCurveId::Index(_) => None,
        }
    }
}

impl From<CreditIndexId> for CreditCurveId {
    fn from(index: CreditIndexId) -> Self {
        CreditCurveId::Index(index)
    }
}

impl fmt::Display for CreditCurveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CreditCurveId::Name {
                reference,
                currency,
            } => write!(f, "{reference}/{}", currency.code()),
            CreditCurveId::Index(index) => write!(f, "{index}"),
        }
    }
}

/// The inverse of [`Display`](fmt::Display): the name form first (three
/// separators or more, read from the right, so an entity holding a `/` reads
/// back), then the index form (no separator); a spelling that is neither is
/// refused with a message naming both.
impl std::str::FromStr for CreditCurveId {
    type Err = CreditIdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        let parts: Vec<&str> = trimmed.rsplitn(4, '/').collect();
        if let [currency, doc_clause, seniority, entity] = parts[..] {
            let reference = parse_reference(entity, seniority, doc_clause, trimmed)?;
            let currency = currency
                .trim()
                .parse::<Currency>()
                .map_err(|_| CreditIdParseError::Currency(currency.trim().to_owned()))?;
            return Ok(CreditCurveId::Name {
                reference,
                currency,
            });
        }
        if let (1, Some(index)) = (parts.len(), parse_index(trimmed)) {
            return Ok(CreditCurveId::Index(index));
        }
        Err(CreditIdParseError::Shape(trimmed.to_owned()))
    }
}

/// A spelling that names no credit curve.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CreditIdParseError {
    /// Neither `ENTITY/SENIORITY/DOCCLAUSE/CCY` nor `FAMILY.SERIESvVERSION`.
    Shape(String),
    /// The seniority is not one the vocabulary knows.
    Seniority(VocabularyParseError),
    /// The documentation clause is not one the vocabulary knows.
    DocClause(VocabularyParseError),
    /// The currency is not an ISO code.
    Currency(String),
}

impl fmt::Display for CreditIdParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CreditIdParseError::Shape(s) => write!(
                f,
                "{s} is not a credit curve identity; accepted: ENTITY/SENIORITY/DOCCLAUSE/CCY \
                 (a single name, e.g. ACME/SeniorUnSec/XR14/USD) or FAMILY.SERIESvVERSION \
                 (an index, e.g. CDX.NA.IG.45v1)"
            ),
            CreditIdParseError::Seniority(e) | CreditIdParseError::DocClause(e) => write!(f, "{e}"),
            CreditIdParseError::Currency(c) => write!(f, "{c} is not a currency code"),
        }
    }
}

impl std::error::Error for CreditIdParseError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Seniority(error) | Self::DocClause(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd() -> Currency {
        "USD".parse().expect("a currency")
    }

    fn acme() -> ReferenceEntity {
        ReferenceEntity::new("ACME", Seniority::SeniorUnSec, DocClause::XR14)
    }

    /// The four example spellings print as written and parse back to the
    /// same identity, through every parser that accepts them.
    #[test]
    fn the_spellings_round_trip() {
        let cases: [(&str, CreditCurveId); 4] = [
            ("ACME/SeniorUnSec/XR14/USD", acme().in_currency(usd())),
            (
                "ACME/SubTier2/MM14/EUR",
                ReferenceEntity::new("ACME", Seniority::SubTier2, DocClause::MM14)
                    .in_currency("EUR".parse().expect("a currency")),
            ),
            (
                "CDX.NA.IG.45v1",
                CreditCurveId::Index(CreditIndexId::new("CDX.NA.IG", 45, 1)),
            ),
            (
                "ITRAXX.EUROPE.44v2",
                CreditCurveId::Index(CreditIndexId::new("ITRAXX.EUROPE", 44, 2)),
            ),
        ];
        for (spelling, id) in cases {
            assert_eq!(id.to_string(), spelling);
            assert_eq!(spelling.parse::<CreditCurveId>().expect("parses"), id);
        }
        assert_eq!(
            "ACME/SeniorUnSec/XR14"
                .parse::<ReferenceEntity>()
                .expect("parses"),
            acme()
        );
        assert_eq!(acme().to_string(), "ACME/SeniorUnSec/XR14");
        assert_eq!(
            "CDX.NA.IG.45v1".parse::<CreditIndexId>().expect("parses"),
            CreditIndexId::new("CDX.NA.IG", 45, 1)
        );
    }

    /// Every identity `new` builds prints a spelling that parses back to it:
    /// an entity holding a `/` reads from the right, and one stated with
    /// surrounding spaces is held without them, as the parser holds it.
    #[test]
    fn every_built_identity_parses_back() {
        for entity in ["Moet/Hennessy", " ACME ", "A/B/C/D"] {
            let reference = ReferenceEntity::new(entity, Seniority::SeniorUnSec, DocClause::MR14);
            assert_eq!(reference.entity, entity.trim());
            assert_eq!(
                reference.to_string().parse::<ReferenceEntity>(),
                Ok(reference.clone()),
                "{entity:?}"
            );
            let id = reference.in_currency(usd());
            assert_eq!(id.to_string().parse::<CreditCurveId>(), Ok(id.clone()));
        }
    }

    /// A bare entity is neither form: the identity has no defaults to fill,
    /// and the refusal names both forms.
    #[test]
    fn a_bare_entity_is_refused_naming_both_forms() {
        let err = "ACME".parse::<CreditCurveId>().expect_err("no defaults");
        assert!(matches!(err, CreditIdParseError::Shape(_)));
        let text = err.to_string();
        assert!(text.contains("ENTITY/SENIORITY/DOCCLAUSE/CCY"), "{text}");
        assert!(text.contains("FAMILY.SERIESvVERSION"), "{text}");
        // Two or three parts are not a name either, and an index spelling
        // with a tier bolted on is not an index.
        for s in [
            "ACME/SeniorUnSec",
            "ACME/SeniorUnSec/XR14",
            "CDX.NA.IG.45v1/USD",
            "",
        ] {
            assert!(
                matches!(
                    s.parse::<CreditCurveId>(),
                    Err(CreditIdParseError::Shape(_))
                ),
                "{s:?}"
            );
        }
    }

    /// An unknown clause or tier is refused by its own vocabulary, which
    /// lists what it accepts.
    #[test]
    fn an_unknown_clause_or_tier_is_refused_by_its_vocabulary() {
        let err = "ACME/SeniorUnSec/XR03/USD"
            .parse::<CreditCurveId>()
            .expect_err("no such clause");
        assert!(matches!(err, CreditIdParseError::DocClause(_)), "{err:?}");
        assert!(err.to_string().contains("XR14"), "{err}");
        let err = "ACME/Junior/XR14/USD"
            .parse::<CreditCurveId>()
            .expect_err("no such tier");
        assert!(matches!(err, CreditIdParseError::Seniority(_)), "{err:?}");
        assert!(err.to_string().contains("SeniorUnSec"), "{err}");
        let err = "ACME/SeniorUnSec/XR14/US"
            .parse::<CreditCurveId>()
            .expect_err("no such currency");
        assert!(matches!(err, CreditIdParseError::Currency(_)), "{err:?}");
    }

    /// A name and an index are told apart by shape, never by content: a
    /// family spelled like a name, or a name spelled like an index, is
    /// refused rather than read as the other.
    #[test]
    fn a_name_and_an_index_cannot_collide() {
        assert!(matches!(
            "CDX.NA.IG.45v1".parse::<CreditCurveId>(),
            Ok(CreditCurveId::Index(_))
        ));
        assert!(matches!(
            "ACME/SeniorUnSec/XR14/USD".parse::<CreditCurveId>(),
            Ok(CreditCurveId::Name { .. })
        ));
        // An index whose family carries a separator is not an index.
        assert!("A/B.45v1".parse::<CreditIndexId>().is_err());
        // A series or version that is not a number is not an index.
        for s in [
            "CDX.NA.IG.45",
            "CDX.NA.IG.v1",
            "CDX.NA.IG.45vX",
            "CDX.NA.IG.45v",
        ] {
            assert!(s.parse::<CreditCurveId>().is_err(), "{s}");
        }
    }

    /// The next version keeps the family and series.
    #[test]
    fn a_credit_event_moves_to_the_next_version() {
        let v1 = CreditIndexId::new("CDX.NA.IG", 45, 1);
        assert_eq!(v1.next_version(), CreditIndexId::new("CDX.NA.IG", 45, 2));
        assert_ne!(
            CreditCurveId::Index(v1.clone()),
            CreditCurveId::Index(v1.next_version()),
            "two versions are two curves"
        );
    }

    /// Names sort before indices, and an issuer's tiers sort together.
    #[test]
    fn names_sort_before_indices_and_tiers_together() {
        let mut ids = [
            CreditCurveId::Index(CreditIndexId::new("CDX.NA.IG", 45, 1)),
            ReferenceEntity::new("ACME", Seniority::SubTier2, DocClause::XR14).in_currency(usd()),
            ReferenceEntity::new("ZED", Seniority::SeniorUnSec, DocClause::XR14).in_currency(usd()),
            acme().in_currency(usd()),
        ];
        ids.sort();
        let spelled: Vec<String> = ids.iter().map(ToString::to_string).collect();
        assert_eq!(
            spelled,
            [
                "ACME/SeniorUnSec/XR14/USD",
                "ACME/SubTier2/XR14/USD",
                "ZED/SeniorUnSec/XR14/USD",
                "CDX.NA.IG.45v1",
            ]
        );
    }
}
