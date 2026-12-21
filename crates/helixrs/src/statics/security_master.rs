//! Security master — an identifier-keyed registry of quote-less [`BondStatic`] definitions.
//!
//! The bond-world sibling of [`CurveRecipes`](crate::statics::recipes::CurveRecipes): it
//! resolves an `instrument_id` (ISIN) to a `BondStatic`. Unlike `CurveRecipes`,
//! which ships a base of market conventions, a security master ships nothing:
//! every bond is loaded at runtime, and an identifier nobody inserted is
//! absent. A `BondStatic` is materialised into a priceable bond one layer up
//! via `FixedRateBond::from_static`.
//!
//! A security has one **canonical** identifier — its static's `instrument_id` —
//! and any number of aliases (a FIGI, a ticker). The master resolves each to the
//! same static. Every identifier is an opaque string: nothing here parses one or
//! infers what kind it is.

use std::collections::BTreeMap;
use std::fmt;

use crate::statics::securities::BondStatic;

/// An identifier is already another security's: binding it again would leave
/// one string naming two securities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityConflict {
    /// The identifier or alias both securities claim.
    pub identifier: String,
    /// The canonical identifier of the security that holds it.
    pub held: String,
    /// The canonical identifier of the security being bound.
    pub bound: String,
}

impl fmt::Display for SecurityConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "security {} cannot be bound as {}: that identifier is held by security {}",
            self.bound, self.identifier, self.held
        )
    }
}

impl std::error::Error for SecurityConflict {}

/// An identifier-keyed registry resolving a security id to its quote-less static.
///
/// Holds one overlay of fixed [`BondStatic`]s, each under its canonical
/// identifier, and the aliases that resolve to them. Resolution is the
/// identifier, then an alias, then absence.
#[derive(Clone, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Securities {
    overlay: BTreeMap<String, BondStatic>,
    /// Alias to canonical identifier. Never holds a canonical identifier as
    /// its key, and every value is an overlay key.
    aliases: BTreeMap<String, String>,
}

impl Securities {
    /// Adds a fixed bond under `isin`. Another master is unaffected.
    ///
    /// The entry is keyed by `isin` as given and registers none of the static's
    /// aliases; [`bind`](Self::bind) is the checked form that does.
    pub fn insert(&mut self, isin: impl Into<String>, bond: BondStatic) {
        let isin = isin.into();
        // A canonical identifier is never also an alias.
        self.aliases.remove(&isin);
        self.overlay.insert(isin, bond);
    }

    /// Binds `bond` under its own `instrument_id`, with its aliases resolving
    /// to it. A security already held under that identifier is replaced, its
    /// former aliases with it.
    ///
    /// # Errors
    /// [`SecurityConflict`] where the identifier or an alias already names a
    /// different security; the master is left as it was.
    pub fn bind(&mut self, bond: BondStatic) -> Result<(), SecurityConflict> {
        let canonical = bond.instrument_id.clone();
        for name in std::iter::once(&canonical).chain(&bond.aliases) {
            if let Some(held) = self.canonical(name)
                && held != canonical
            {
                return Err(SecurityConflict {
                    identifier: name.clone(),
                    held: held.to_owned(),
                    bound: canonical,
                });
            }
        }
        self.aliases.retain(|_, target| *target != canonical);
        for alias in &bond.aliases {
            if *alias != canonical {
                self.aliases.insert(alias.clone(), canonical.clone());
            }
        }
        self.overlay.insert(canonical, bond);
        Ok(())
    }

    /// The canonical identifier of the security held under `id` — `id` itself
    /// where it is one, the identifier it aliases otherwise — or `None` where
    /// the overlay holds no such security.
    #[must_use]
    pub fn canonical(&self, id: &str) -> Option<&str> {
        match self.overlay.get_key_value(id) {
            Some((key, _)) => Some(key.as_str()),
            None => self.aliases.get(id).map(String::as_str),
        }
    }

    /// The effective fixed [`BondStatic`] for `isin`: the overlay entry under
    /// that identifier or the one it aliases, otherwise `None` (the caller
    /// fails loud by id).
    pub fn resolve(&self, isin: &str) -> Option<BondStatic> {
        self.canonical(isin)
            .and_then(|key| self.overlay.get(key))
            .cloned()
    }

    /// The canonical identifier of every security the overlay holds, sorted.
    pub fn identifiers(&self) -> impl Iterator<Item = &str> {
        self.overlay.keys().map(String::as_str)
    }

    /// Whether the overlay holds no security.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.overlay.is_empty()
    }
}

impl std::fmt::Debug for Securities {
    /// Keys only: the master prints its overlay ISINs rather than the full statics.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Securities")
            .field("fixed", &self.overlay.keys().collect::<Vec<_>>())
            .field("aliases", &self.aliases)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::conventions::Frequency;
    use crate::statics::daycounts::DayCountFraction;
    use crate::statics::securities::CouponType;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    fn sample(isin: &str) -> BondStatic {
        BondStatic::new(crate::BondStaticTerms {
            instrument_id: isin.into(),
            currency: crate::Currency::USD,
            coupon_rate: 0.05,
            coupon_type: CouponType::Fixed,
            day_count: DayCountFraction::Thirty360,
            payment_frequency: Frequency::Annual,
            face_amount: 100.0,
            issue: d(2026, 1, 1),
            maturity: d(2031, 1, 1),
        })
    }

    #[test]
    fn insert_and_resolve_by_isin() {
        let mut m = Securities::default();
        m.insert("US0000000001", sample("US0000000001"));
        let got = m.resolve("US0000000001").unwrap();
        assert_eq!(got.instrument_id, "US0000000001");
        assert_eq!(got.coupon_rate, 0.05);
    }

    #[test]
    fn overlay_does_not_mutate_other_books() {
        let mut m = Securities::default();
        m.insert("US0000000001", sample("US0000000001"));
        // A separately constructed master is unaffected.
        let fresh = Securities::default();
        assert!(fresh.resolve("US0000000001").is_none());
    }

    #[test]
    fn a_security_resolves_by_each_alias() {
        let mut m = Securities::default();
        let bond = sample("US0000000001").with_aliases(["TEST-ALIAS", "UST 5 2031"]);
        m.bind(bond.clone()).expect("no conflict");
        for id in ["US0000000001", "TEST-ALIAS", "UST 5 2031"] {
            assert_eq!(m.resolve(id).as_ref(), Some(&bond), "{id}");
            assert_eq!(m.canonical(id), Some("US0000000001"), "{id}");
        }
        assert_eq!(m.identifiers().collect::<Vec<_>>(), ["US0000000001"]);
    }

    #[test]
    fn rebinding_replaces_the_aliases() {
        let mut m = Securities::default();
        m.bind(sample("US0000000001").with_aliases(["OLD"]))
            .expect("no conflict");
        m.bind(sample("US0000000001").with_aliases(["NEW"]))
            .expect("the same security");
        assert!(m.resolve("OLD").is_none());
        assert!(m.resolve("NEW").is_some());
    }

    #[test]
    fn an_identifier_owned_by_another_security_is_refused() {
        let mut m = Securities::default();
        m.bind(sample("US0000000001").with_aliases(["SHARED"]))
            .expect("no conflict");
        let before = m.clone();

        // An alias another security holds.
        let by_alias = m.bind(sample("US0000000002").with_aliases(["SHARED"]));
        assert_eq!(
            by_alias,
            Err(SecurityConflict {
                identifier: "SHARED".to_owned(),
                held: "US0000000001".to_owned(),
                bound: "US0000000002".to_owned(),
            })
        );
        // An alias that is another security's canonical identifier.
        assert!(
            m.bind(sample("US0000000002").with_aliases(["US0000000001"]))
                .is_err()
        );
        // A canonical identifier that is another security's alias.
        assert!(m.bind(sample("SHARED")).is_err());
        assert!(m == before, "a refused bind leaves the master as it was");
    }

    #[test]
    fn identifiers_are_opaque() {
        // Nothing reads an identifier's shape: a ticker with spaces and an
        // ISIN-shaped alias are both just strings.
        let mut m = Securities::default();
        m.bind(sample("BUND 2.6 2033").with_aliases(["DE0000000003"]))
            .expect("no conflict");
        assert_eq!(m.canonical("DE0000000003"), Some("BUND 2.6 2033"));
    }
}
