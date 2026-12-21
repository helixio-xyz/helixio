//! Counterparties: the static whose credit support annex decides which curve
//! discounts a trade, and the master a market carries by choice.
//!
//! A desk books against a counterparty, and the counterparty's CSA says what
//! collateral its trades post. A USD swap facing a bank under a EUR CSA
//! discounts on `discount(USD-CSA-EUR)`; the same swap facing a cleared house
//! on `discount(USD)`. The counterparty carries exactly that: an acronym and a
//! [`CsaSpec`]. Nothing a pricing path does not read is carried — a rating or
//! a parent would be a field no verb consults.

use std::collections::BTreeMap;

use crate::statics::collateral::CollateralSpec;
use crate::statics::money::Currency;
use crate::statics::templates::xccy::CsaSpec;

/// A trading counterparty: its acronym and the CSA governing its trades.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Counterparty {
    acronym: String,
    csa: CsaSpec,
}

impl Counterparty {
    /// A counterparty `acronym` whose trades are collateralised under `csa`.
    #[must_use]
    pub fn new(acronym: impl Into<String>, csa: CsaSpec) -> Self {
        Self {
            acronym: acronym.into(),
            csa,
        }
    }

    /// The counterparty's short identifier — the master's key.
    #[must_use]
    pub fn acronym(&self) -> &str {
        &self.acronym
    }

    /// The CSA governing this counterparty's trades.
    #[must_use]
    pub fn csa(&self) -> &CsaSpec {
        &self.csa
    }

    /// The currency the CSA posts collateral in.
    #[must_use]
    pub fn collateral_currency(&self) -> &str {
        &self.csa.currency
    }

    /// The discount key a trade in `currency` facing this counterparty
    /// declares: the currency's own key where it is the CSA's, the currency
    /// under the CSA's otherwise.
    #[must_use]
    pub fn collateral_for(&self, currency: Currency) -> CollateralSpec {
        match self.csa.currency.parse::<Currency>() {
            Ok(collateral) if collateral != currency => {
                CollateralSpec::under_csa(currency, collateral)
            }
            _ => CollateralSpec::Currency(currency),
        }
    }
}

impl std::fmt::Debug for Counterparty {
    /// Acronym and CSA index: a `CsaSpec` holds a calendar that is not `Debug`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Counterparty")
            .field("acronym", &self.acronym)
            .field("csa", &self.csa.overnight_index.code())
            .finish()
    }
}

/// An acronym-keyed master of counterparties, in acronym order.
#[derive(Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Counterparties {
    by_acronym: BTreeMap<String, Counterparty>,
}

impl Counterparties {
    /// An empty master.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// This master with `counterparty` under its acronym, replacing one it held.
    #[must_use]
    pub fn with(mut self, counterparty: Counterparty) -> Self {
        self.insert(counterparty);
        self
    }

    /// Adds `counterparty` under its acronym, replacing one it held.
    pub fn insert(&mut self, counterparty: Counterparty) {
        self.by_acronym
            .insert(counterparty.acronym.clone(), counterparty);
    }

    /// The counterparty under `acronym`, or `None` where the master holds none.
    #[must_use]
    pub fn resolve(&self, acronym: &str) -> Option<&Counterparty> {
        self.by_acronym.get(acronym)
    }

    /// The acronyms held, in order.
    #[must_use]
    pub fn acronyms(&self) -> Vec<&str> {
        self.by_acronym.keys().map(String::as_str).collect()
    }
}

impl std::fmt::Debug for Counterparties {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Counterparties")
            .field("acronyms", &self.acronyms())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eur_csa() -> Counterparty {
        Counterparty::new(
            "MEGABANK",
            CsaSpec::on("EUR-ESTR").expect("an overnight index"),
        )
    }

    #[test]
    fn the_key_is_own_where_the_csa_matches_and_cross_otherwise() {
        let cpty = eur_csa();
        let usd: Currency = "USD".parse().unwrap();
        let eur: Currency = "EUR".parse().unwrap();
        assert_eq!(cpty.collateral_currency(), "EUR");
        assert_eq!(cpty.collateral_for(usd).to_string(), "USD-CSA-EUR");
        assert_eq!(cpty.collateral_for(eur).to_string(), "EUR");
    }

    #[test]
    fn the_master_resolves_by_acronym_and_lists_in_order() {
        let master = Counterparties::new()
            .with(eur_csa())
            .with(Counterparty::new("ACME", CsaSpec::on("USD-SOFR").unwrap()));
        assert_eq!(master.acronyms(), vec!["ACME", "MEGABANK"]);
        assert_eq!(master.resolve("ACME").unwrap().collateral_currency(), "USD");
        assert!(master.resolve("NOBODY").is_none());
        assert_eq!(
            format!("{:?}", master.resolve("MEGABANK").unwrap()),
            "Counterparty { acronym: \"MEGABANK\", csa: \"EUR-ESTR\" }"
        );
    }
}
