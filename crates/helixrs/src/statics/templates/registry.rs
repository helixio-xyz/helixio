//! The template registry — the single source for resolving a template code and
//! for enumerating the available templates (the Python namespace is built from it).

use std::collections::HashMap;
use std::sync::OnceLock;

use super::{
    AnyTemplate, TemplateEntry, bond, credit, futures_option, fx, fx_vol, irs, mm, ndf, ndo, nds,
    repo, swaption, trs, xccy,
};

/// Every group's table, unioned. Lookup and enumeration scan these in order.
pub static REGISTRY: &[&[TemplateEntry]] = &[
    irs::IRS_OIS,
    irs::IRS_MEETING_OIS,
    irs::IRS_IBOR,
    irs::IRS_OIS_FWD,
    irs::IRS_OIS_AVERAGED,
    irs::IRS_IBOR_FWD,
    irs::IRS_TENOR_BASIS,
    irs::IRS_ZCS,
    xccy::XCCY,
    fx::FXSWAP,
    fx_vol::FXVOL,
    credit::CREDIT,
    mm::MM_DEPOSIT,
    mm::MM_FUTURE,
    mm::MM_FRA,
    trs::TRS_TEMPLATES,
    bond::BOND_TEMPLATES,
    swaption::SWAPTIONS,
    ndf::NDF,
    ndf::NDF_CROSS,
    nds::NDS,
    futures_option::FUTURES_OPTIONS,
    ndo::NDO,
    ndo::NDO_STATED,
    repo::REPO,
    super::contingent::FLOAT_FLOAT,
    super::contingent::CONVERTIBLE,
    super::contingent::CATASTROPHE,
];

/// Index the tables by uppercase code on first use. For duplicate codes
/// the first entry in table order wins.
fn entries() -> &'static HashMap<String, &'static TemplateEntry> {
    static ENTRIES: OnceLock<HashMap<String, &'static TemplateEntry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let mut map = HashMap::new();
        for table in REGISTRY {
            for entry in *table {
                map.entry(entry.code.to_ascii_uppercase()).or_insert(entry);
            }
        }
        map
    })
}

/// Resolves a template `code` (case-insensitive) to its template.
pub fn lookup(code: &str) -> Option<AnyTemplate> {
    entries()
        .get(&code.to_ascii_uppercase())
        .map(|entry| (entry.make)())
}

/// A code that resolves to no registered template.
///
/// The message names the code and lists the registered codes, so a caller is
/// told what to pass back in; the Python `template(code)` raises it verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateError {
    code: String,
}

impl TemplateError {
    /// The code that did not resolve.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }
}

impl std::fmt::Display for TemplateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let known: Vec<&str> = codes().into_iter().map(|(_, _, code)| code).collect();
        write!(
            f,
            "{} is not a registered template; known: {}",
            self.code,
            known.join(", ")
        )
    }
}

impl std::error::Error for TemplateError {}

/// The registered template under `code` — the client verb behind the Python
/// `template(code)`, refusing an unknown code by name where [`lookup`] answers
/// `None`.
///
/// # Errors
/// [`TemplateError`] naming the code and the registered codes.
pub fn template(code: &str) -> Result<AnyTemplate, TemplateError> {
    lookup(code).ok_or_else(|| TemplateError {
        code: code.to_owned(),
    })
}

/// Error resolving a template code to its tagged-quote family.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum QuoteFamilyError {
    /// The code resolves in no registry table.
    UnknownCode(String),
    /// The code resolves, but its template kind is not a curve-pillar family
    /// (credit, TRS, bond, meeting-date OIS).
    NotAPillarFamily(String),
}

impl std::fmt::Display for QuoteFamilyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QuoteFamilyError::UnknownCode(code) => {
                write!(f, "unknown template code: {code}")
            }
            QuoteFamilyError::NotAPillarFamily(code) => write!(
                f,
                "template {code} is not a curve-pillar family (its group has no tagged-quote kind)"
            ),
        }
    }
}

impl std::error::Error for QuoteFamilyError {}

/// The quote family the pillars on template `code` belong to (`"OIS"`, `"IRS"`,
/// `"MoneyMarket"`, …), named from the template's kind so callers never restate
/// it. An `Xccy` template maps to the basis-spread `"Xccy"` family. Errors on an
/// unknown code and on a template kind that is not a curve pillar.
///
/// # Errors
///
/// [`QuoteFamilyError::UnknownCode`] carrying `code` when the registry holds no
/// template under it, and the not-a-pillar variant when the template it names
/// is of a kind no curve pillar is quoted on.
pub fn quote_family(code: &str) -> Result<&'static str, QuoteFamilyError> {
    match lookup(code) {
        None => Err(QuoteFamilyError::UnknownCode(code.to_string())),
        Some(AnyTemplate::Ois(_)) => Ok("OIS"),
        Some(AnyTemplate::Vanilla(_)) => Ok("IRS"),
        Some(AnyTemplate::Deposit(_)) => Ok("MoneyMarket"),
        Some(AnyTemplate::Future(_)) => Ok("RateFuture"),
        Some(AnyTemplate::FxSwap(_)) => Ok("FxSwap"),
        Some(AnyTemplate::Xccy(_)) => Ok(crate::statics::recipes::XCCY),
        Some(AnyTemplate::Fra(_)) => Ok("FRA"),
        Some(AnyTemplate::TenorBasis(_)) => Ok("TenorBasis"),
        Some(AnyTemplate::MeetingOis(_)) => Ok("MeetingOis"),
        // A swaption is a priceable product, not a curve pillar — it joins the
        // other product families in refusing to name a quote family.
        Some(
            AnyTemplate::Cds(_)
            | AnyTemplate::CreditIndex(_)
            | AnyTemplate::Trs(_)
            | AnyTemplate::Bond(_)
            | AnyTemplate::Zcs(_)
            | AnyTemplate::Swaption(_)
            | AnyTemplate::Ndf(_)
            | AnyTemplate::Nds(_)
            | AnyTemplate::FutureOption(_)
            | AnyTemplate::Ndo(_)
            | AnyTemplate::Repo(_)
            | AnyTemplate::FloatFloatSwaption(_)
            | AnyTemplate::ConvertibleBond(_)
            | AnyTemplate::CatastropheBond(_)
            // A vol strip builds a surface, not a curve: no recipe may name it.
            | AnyTemplate::FxVol(_),
        ) => Err(QuoteFamilyError::NotAPillarFamily(code.to_string())),
    }
}

/// Every registered template as `(group, name, code)` — the enumeration the Python
/// `templates.<group>.<name>` namespace is generated from.
pub fn codes() -> Vec<(&'static str, &'static str, &'static str)> {
    REGISTRY
        .iter()
        .flat_map(|table| table.iter().map(|e| (e.group, e.name, e.code)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A linear scan of the registry: the reference the hashed map is checked against.
    fn scan(code: &str) -> Option<&'static TemplateEntry> {
        for table in REGISTRY {
            for entry in *table {
                if entry.code.eq_ignore_ascii_case(code) {
                    return Some(entry);
                }
            }
        }
        None
    }

    #[test]
    fn hashed_lookup_selects_the_scan_entry_for_every_code_and_case() {
        for (_, _, code) in codes() {
            let expected = scan(code).expect("registered code scans");
            for variant in [
                code.to_ascii_uppercase(),
                code.to_ascii_lowercase(),
                code.to_string(),
            ] {
                let got = entries().get(&variant.to_ascii_uppercase()).copied();
                assert!(
                    got.is_some_and(|e| std::ptr::eq(e, expected)),
                    "code {variant} resolves to a different entry than the scan"
                );
                assert!(lookup(&variant).is_some(), "code {variant} resolves");
            }
        }
        assert!(lookup("no-such-template").is_none());
    }

    #[test]
    fn quote_family_maps_pillar_kinds_and_fails_loud() {
        assert_eq!(quote_family("USD-SOFR-OIS"), Ok("OIS"));
        assert_eq!(quote_family("usd-sofr-ois"), Ok("OIS")); // case-insensitive
        assert_eq!(quote_family("EUR-EURIBOR-3M-IRS"), Ok("IRS"));
        assert_eq!(quote_family("USD-SOFR-DEPO"), Ok("MoneyMarket"));
        assert_eq!(quote_family("USD-SOFR-3M-FUT"), Ok("RateFuture"));
        assert_eq!(quote_family("USD-EUR-FXSWAP"), Ok("FxSwap"));
        assert_eq!(quote_family("EUR-USD-FXSWAP"), Ok("FxSwap"));
        for code in [
            "TRY-USD-FXSWAP",
            "GBP-USD-FXSWAP",
            "JPY-USD-FXSWAP",
            "ZAR-USD-FXSWAP",
        ] {
            assert_eq!(quote_family(code), Ok("FxSwap"), "{code}");
        }
        assert_eq!(
            quote_family("CHF-USD-FXSWAP"),
            Err(QuoteFamilyError::UnknownCode("CHF-USD-FXSWAP".to_string()))
        );
        assert_eq!(lookup("EUR-USD-FXVOL").map(|t| t.family()), Some("FX vol"));
        assert_eq!(
            quote_family("EUR-USD-FXVOL"),
            Err(QuoteFamilyError::NotAPillarFamily(
                "EUR-USD-FXVOL".to_string()
            ))
        );
        assert!(lookup("GBP-USD-FXVOL").is_none());
        assert_eq!(quote_family("TRY-USD-CCS"), Ok("Xccy"));
        assert_eq!(quote_family("EUR-EURIBOR-3M-FRA"), Ok("FRA"));
        assert_eq!(quote_family("EUR-ESTR-EURIBOR-BASIS"), Ok("TenorBasis"));
        assert_eq!(
            quote_family("NO-SUCH-CODE"),
            Err(QuoteFamilyError::UnknownCode("NO-SUCH-CODE".to_string()))
        );
        assert_eq!(
            quote_family("CDS-STANDARD"),
            Err(QuoteFamilyError::NotAPillarFamily(
                "CDS-STANDARD".to_string()
            ))
        );
    }
}
