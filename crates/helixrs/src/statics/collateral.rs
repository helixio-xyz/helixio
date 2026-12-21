//! The discount-curve key — a collateral specification (pure reference data).
//!
//! `CollateralSpec` names which discount curve a cashflow is collateralised
//! against. It is a pure value type over [`Currency`] with no state and no
//! `market` dependency, so it lives in `statics` — letting both the curve-recipe
//! registry (which keys recipes by it) and the
//! [`MarketContext`](crate::MarketContext) discount registry (which resolves
//! curves by it) share **one** key without an upward layer edge.
//!
//! # One key, not two
//!
//! A recipe is looked up by the key a trade declares, so the recipe registry
//! keys on this type rather than on a `{cashflow_ccy, collateral_ccy}` pair of
//! currency codes of its own. This type can represent what callers actually pin
//! curves under: `FromStr` here is total, and keys like `CSA-ACME-2026` or
//! `TRY-implied` decompose into no currency pair at all.
//!
//! The two-code question a recipe asks is therefore answered *fallibly*, by
//! [`parts`](CollateralSpec::parts). A key that names no currency pair has no
//! recipe, which is an answer rather than a lost case.
//!
//! Not to be confused with the xccy template
//! [`CsaSpec`](crate::statics::templates::xccy::CsaSpec), which is the CSA
//! *definition* (collateral currency + its overnight index); `CollateralSpec` is
//! the discount *key*.

use std::fmt;

use crate::statics::money::Currency;

/// The infix separating the cashflow currency from its collateral currency in a
/// named cross-collateral key: `"EUR-CSA-USD"` is EUR flows under a USD CSA.
///
/// The one spelling a cross-currency template's foreign leg and a market pin
/// agree on, and the one [`parts`](CollateralSpec::parts) decomposes.
const CSA_INFIX: &str = "-CSA-";

/// A `collateral` argument that is not a currency code: collateral is always
/// the currency posted, never an index or a discount key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotACollateralCurrency {
    /// The argument as given.
    pub given: String,
}

impl fmt::Display for NotACollateralCurrency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "collateral is a currency code such as \"EUR\", not {:?}: a CSA's overnight index \
             goes to with_csa, a discount key to with_discount_key",
            self.given
        )
    }
}

impl std::error::Error for NotACollateralCurrency {}

/// The currency a `collateral` argument names.
///
/// # Errors
/// [`NotACollateralCurrency`] for anything that is not a currency code.
pub fn collateral_currency(code: &str) -> Result<Currency, NotACollateralCurrency> {
    code.parse().map_err(|_| NotACollateralCurrency {
        given: code.to_owned(),
    })
}

/// Which discount curve a product is collateralised against.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CollateralSpec {
    /// The standard curve for a currency — cash collateral in that currency.
    Currency(Currency),
    /// A named curve, for anything the currency default does not describe.
    Named(String),
}

/// A currency is its own standard collateral: cash in that currency. So a
/// verb that takes a collateral takes `Currency::USD` as written.
///
/// ```
/// use helixrs::{CollateralSpec, Currency};
///
/// let usd: CollateralSpec = Currency::USD.into();
/// assert_eq!(usd, CollateralSpec::Currency(Currency::USD));
/// ```
impl From<Currency> for CollateralSpec {
    fn from(currency: Currency) -> Self {
        CollateralSpec::Currency(currency)
    }
}

impl From<&Currency> for CollateralSpec {
    fn from(currency: &Currency) -> Self {
        CollateralSpec::Currency(*currency)
    }
}

/// A borrowed collateral is copied, so a verb taking
/// `impl Into<CollateralSpec>` accepts the one a caller already holds.
impl From<&CollateralSpec> for CollateralSpec {
    fn from(collateral: &CollateralSpec) -> Self {
        collateral.clone()
    }
}

impl CollateralSpec {
    /// The discount key for cash flows in `currency` collateralised in
    /// `collateral`: the currency's own key when the two coincide, the named
    /// key `"{currency}-CSA-{collateral}"` otherwise. The one spelling a
    /// cross-currency template's foreign leg and a market pin agree on.
    #[must_use]
    pub fn under_csa(currency: Currency, collateral: Currency) -> Self {
        if currency == collateral {
            CollateralSpec::Currency(currency)
        } else {
            CollateralSpec::Named(format!(
                "{}{CSA_INFIX}{}",
                currency.code(),
                collateral.code()
            ))
        }
    }

    /// The cashflow and collateral currency codes this key names, or `None`
    /// where it names no pair.
    ///
    /// `Currency(c)` is own-currency cash collateral and answers `(c, c)`; a
    /// `Named` key of the form `"X-CSA-Y"` decomposes to `(X, Y)`. Anything
    /// else — a CSA agreement name, an implied-curve label, any string a caller
    /// chose to pin under — answers `None`, because it names no pair.
    ///
    /// This is the fallible half of the key: the recipe registry is keyed by
    /// currency pairs, and a key outside that space simply has no recipe.
    #[must_use]
    pub fn parts(&self) -> Option<(&str, &str)> {
        match self {
            CollateralSpec::Currency(c) => Some((c.code(), c.code())),
            CollateralSpec::Named(n) => n
                .split_once(CSA_INFIX)
                .filter(|(a, b)| a.parse::<Currency>().is_ok() && b.parse::<Currency>().is_ok()),
        }
    }

    /// The cashflow currency code — the currency a trade pays in — where this
    /// key names a currency pair.
    #[must_use]
    pub fn cashflow_ccy(&self) -> Option<&str> {
        self.parts().map(|(cashflow, _)| cashflow)
    }

    /// The collateral currency code — the currency the CSA posts in — where
    /// this key names a currency pair.
    #[must_use]
    pub fn collateral_ccy(&self) -> Option<&str> {
        self.parts().map(|(_, collateral)| collateral)
    }

    /// Whether this is own-currency cash collateral — the cashflow currency and
    /// the collateral currency are the same.
    ///
    /// A key naming no currency pair is not own-collateral: it is not a
    /// statement about collateral currencies at all.
    #[must_use]
    pub fn is_own_collateral(&self) -> bool {
        matches!(self.parts(), Some((cashflow, collateral)) if cashflow == collateral)
    }

    /// The spelling a store keys and sorts this by.
    fn key(&self) -> (u8, &str) {
        match self {
            CollateralSpec::Currency(c) => (0, c.code()),
            CollateralSpec::Named(n) => (1, n.as_str()),
        }
    }
}

/// Ordered by the arm and then the code, the way [`CurrencyPair`] is, and for
/// the same reason: a market keyed by collateral must enumerate its curves in a
/// fixed order so two risk vectors over the same market compare row by row.
/// Every currency arm sorts before every named arm.
///
/// [`CurrencyPair`]: crate::marketdata::fx::CurrencyPair
impl Ord for CollateralSpec {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Two currencies compare by their codes' bytes: ASCII orders as its
        // text does, and the text is not validated again per comparison —
        // which every search over curve keys makes, many times.
        if let (CollateralSpec::Currency(a), CollateralSpec::Currency(b)) = (self, other) {
            return a.code_bytes().cmp(b.code_bytes());
        }
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for CollateralSpec {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for CollateralSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CollateralSpec::Currency(c) => write!(f, "{}", c.code()),
            CollateralSpec::Named(n) => write!(f, "{n}"),
        }
    }
}

/// The inverse of [`Display`](fmt::Display), so an emitted key round-trips: a
/// valid currency code reads as currency collateral, anything else as a named
/// curve. Total — every string names *some* collateral — which is why the
/// error is [`Infallible`](std::convert::Infallible).
impl std::str::FromStr for CollateralSpec {
    type Err = std::convert::Infallible;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.parse::<Currency>() {
            Ok(c) => CollateralSpec::Currency(c),
            Err(_) => CollateralSpec::Named(s.to_owned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::CollateralSpec;
    use crate::statics::money::Currency;

    fn ccy(code: &str) -> Currency {
        code.parse().expect("a currency")
    }

    /// Two currencies order by their codes' bytes exactly as by their text,
    /// and a currency still sorts before every named collateral.
    #[test]
    fn currencies_order_by_bytes_as_by_text() {
        let codes = ["AUD", "EUR", "EUA", "GBP", "USD", "USN", "ZAR"];
        for a in codes {
            for b in codes {
                assert_eq!(
                    CollateralSpec::Currency(ccy(a)).cmp(&CollateralSpec::Currency(ccy(b))),
                    a.cmp(b),
                    "{a} against {b}"
                );
            }
        }
        let named = CollateralSpec::Named("AAA".to_owned());
        assert!(CollateralSpec::Currency(ccy("ZAR")) < named);
        assert!(named > CollateralSpec::Currency(ccy("AUD")));
    }

    /// Own-currency cash collateral answers its own code on both sides.
    #[test]
    fn own_collateral_answers_one_code_twice() {
        let usd = CollateralSpec::Currency(ccy("USD"));
        assert_eq!(usd.parts(), Some(("USD", "USD")));
        assert!(usd.is_own_collateral());
        assert_eq!(CollateralSpec::under_csa(ccy("USD"), ccy("USD")), usd);
    }

    /// A cross-collateral key decomposes into the pair `under_csa` built it from.
    #[test]
    fn a_cross_key_decomposes_into_its_pair() {
        let key = CollateralSpec::under_csa(ccy("EUR"), ccy("USD"));
        assert_eq!(key, CollateralSpec::Named("EUR-CSA-USD".to_owned()));
        assert_eq!(key.to_string(), "EUR-CSA-USD");
        assert_eq!(key.parts(), Some(("EUR", "USD")));
        assert_eq!(key.cashflow_ccy(), Some("EUR"));
        assert_eq!(key.collateral_ccy(), Some("USD"));
        assert!(!key.is_own_collateral());
    }

    /// A label naming no currency pair decomposes to nothing, and still parses:
    /// every string names some collateral, and a key outside the currency-pair
    /// space simply has no recipe.
    #[test]
    fn a_label_naming_no_pair_decomposes_to_nothing() {
        for label in ["CSA-ACME-2026", "TRY-implied", "EUR-CSA-NOTACCY"] {
            let key: CollateralSpec = label.parse().expect("total");
            assert_eq!(key, CollateralSpec::Named(label.to_owned()), "{label}");
            assert_eq!(key.parts(), None, "{label}");
            assert_eq!(key.cashflow_ccy(), None, "{label}");
            assert!(!key.is_own_collateral(), "{label}");
        }
    }

    /// The key round-trips through its own spelling, both arms.
    #[test]
    fn the_key_round_trips_through_its_spelling() {
        for key in [
            CollateralSpec::Currency(ccy("USD")),
            CollateralSpec::under_csa(ccy("EUR"), ccy("USD")),
            CollateralSpec::Named("CSA-ACME-2026".to_owned()),
        ] {
            let spelled = key.to_string();
            assert_eq!(spelled.parse::<CollateralSpec>().expect("total"), key);
        }
    }

    /// Currency collateral sorts before named collateral, so a market
    /// enumerates its curves in one fixed order.
    #[test]
    fn currency_collateral_sorts_before_named() {
        let mut keys = vec![
            CollateralSpec::Named("AAA".to_owned()),
            CollateralSpec::Currency(ccy("ZAR")),
            CollateralSpec::Currency(ccy("EUR")),
        ];
        keys.sort();
        assert_eq!(
            keys,
            vec![
                CollateralSpec::Currency(ccy("EUR")),
                CollateralSpec::Currency(ccy("ZAR")),
                CollateralSpec::Named("AAA".to_owned()),
            ]
        );
    }
}
