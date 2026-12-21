//! The FpML floating-rate-index scheme value, resolved to a registered term
//! or overnight index.
//!
//! Two closed tables. FpML names a term index by its publisher (`-BBA`,
//! `-Telerate`, `-Reuters`) and carries the tenor separately, so a term row
//! maps a scheme value to the family the registry spells and the tenor
//! completes the code. An overnight row maps a scheme value straight to its
//! registered code: an overnight rate has no tenor, and FpML spells one
//! index several ways across the 2006 (`-OIS-COMPOUND`) and 2021
//! (`-OIS Compound`, or the bare name with `calculationParameters`)
//! definitions. Every scheme value is a value of the FpML
//! `floating-rate-index` coding scheme, version 3-14
//! (`codelist/floating-rate-index-3-14.xml` of the 5.14 distribution).

use super::document::FpmlError;
use crate::statics::indices::{AnyIndex, IborIndex, OvernightIndex, registry};
use crate::statics::time::period::{Period, PeriodUnit};

/// FpML scheme value to helixio term family.
const FAMILIES: &[(&str, &str)] = &[
    ("EUR-EURIBOR-Telerate", "EUR-EURIBOR"),
    ("EUR-EURIBOR-Reuters", "EUR-EURIBOR"),
    ("JPY-TIBOR-DTIBOR01", "JPY-TIBOR"),
    ("SEK-STIBOR-SIDE", "SEK-STIBOR"),
    ("ZAR-JIBAR-SAFEX", "ZAR-JIBAR"),
    // the registry's FR007 is the 2021 FRO
    // "CNY-CNREPOFIX" (statics/indices/term.rs)
    ("CNY-CNREPOFIX=CFXS-Reuters", "CNY-FR007"),
];

/// FpML scheme value to helixio overnight code.
const OVERNIGHT: &[(&str, &str)] = &[
    ("USD-SOFR", "USD-SOFR"),
    ("USD-SOFR-COMPOUND", "USD-SOFR"),
    ("USD-SOFR-OIS Compound", "USD-SOFR"),
    ("EUR-EONIA", "EUR-EONIA"),
    ("EUR-EONIA-OIS-COMPOUND", "EUR-EONIA"),
    ("EUR-EONIA-OIS Compound", "EUR-EONIA"),
    ("GBP-SONIA-OIS Compound", "GBP-SONIA"),
    ("GBP-WMBA-SONIA-COMPOUND", "GBP-SONIA"),
    ("GBP-SONIA Compounded Index", "GBP-SONIA"),
    ("JPY-TONA-OIS Compound", "JPY-TONA"),
    ("USD-Federal Funds-H.15", "USD-EFFR"),
    ("USD-Federal Funds-H.15-OIS-COMPOUND", "USD-EFFR"),
    ("USD-Federal Funds-OIS Compound", "USD-EFFR"),
    ("EUR-EuroSTR", "EUR-ESTR"),
    ("EUR-EuroSTR-COMPOUND", "EUR-ESTR"),
    ("EUR-EuroSTR-OIS Compound", "EUR-ESTR"),
    ("GBP-SONIA", "GBP-SONIA"),
    ("GBP-SONIA-COMPOUND", "GBP-SONIA"),
    ("JPY-TONA", "JPY-TONA"),
    ("JPY-TONA-OIS-COMPOUND", "JPY-TONA"),
    ("CHF-SARON", "CHF-SARON"),
    ("CHF-SARON-OIS-COMPOUND", "CHF-SARON"),
    ("CHF-SARON-OIS Compound", "CHF-SARON"),
    ("BRL-CDI", "BRL-CDI"),
    ("CLP-ICP", "CLP-ICP"),
];

/// FpML inflation index (`inflation-index-description` scheme 2-3,
/// `codelist/inflation-index-description-2-3.xml`) to helixio price index.
const INFLATION: &[(&str, &str)] = &[
    // "United Kingdom: GBP - Non-revised Retail Price Index (UKRPI)"
    ("UK-RPI", "UK-RPI"),
    // "United States: USA - Non-revised Consumer Price Index - Urban (CPI-U)"
    ("USA-CPI-U", "US-CPI-U"),
    // "European Union: EUR - Excluding Tobacco-Non-revised Consumer Price Index"
    ("EUR-EXT-CPI", "EUR-HICPXT"),
];

/// The registered price index `scheme` names, or `None`.
#[must_use]
pub fn inflation(scheme: &str) -> Option<crate::statics::indices::PriceIndex> {
    let code = INFLATION
        .iter()
        .find(|(fpml, _)| *fpml == scheme)
        .map(|(_, code)| *code)?;
    match registry::lookup(code) {
        Some(AnyIndex::Price(index)) => Some(index),
        _ => None,
    }
}

/// Whether `scheme` names a compounding the scheme value itself states
/// (`-COMPOUND`, `OIS Compound`, `Compounded Index`), as opposed to a bare
/// rate whose `calculationParameters` say how it accumulates.
#[must_use]
pub(crate) fn compounds_by_name(scheme: &str) -> bool {
    scheme.ends_with("-COMPOUND")
        || scheme.ends_with("OIS Compound")
        || scheme.ends_with("Compounded Index")
}

/// The registered overnight index `scheme` names, or `None` where it names no
/// overnight index.
#[must_use]
pub fn overnight(scheme: &str) -> Option<OvernightIndex> {
    let code = OVERNIGHT
        .iter()
        .find(|(fpml, _)| *fpml == scheme)
        .map(|(_, code)| *code)?;
    match registry::lookup(code) {
        Some(AnyIndex::Overnight(index)) => Some(index),
        _ => None,
    }
}

/// The tenor as the registry spells it in a code: `6M`, `1Y`, `1W`.
pub(crate) fn tenor_code(tenor: Period) -> String {
    let unit = match tenor.unit {
        PeriodUnit::Day => "D",
        PeriodUnit::Week => "W",
        PeriodUnit::Month => "M",
        PeriodUnit::Year => "Y",
        PeriodUnit::Term => "T",
    };
    format!("{}{unit}", tenor.multiplier)
}

/// The registered term index for `scheme` at `tenor`.
///
/// # Errors
/// [`FpmlError::UnknownIndex`] when the pair matches no row or the registry
/// does not carry the code the row spells.
pub fn resolve(scheme: &str, tenor: &Period) -> Result<IborIndex, FpmlError> {
    let unknown = || FpmlError::UnknownIndex {
        scheme: scheme.to_string(),
        tenor: tenor_code(*tenor),
    };
    let family = FAMILIES
        .iter()
        .find(|(fpml, _)| *fpml == scheme)
        .map(|(_, family)| *family)
        .ok_or_else(unknown)?;
    match registry::lookup(&format!("{family}-{}", tenor_code(*tenor))) {
        Some(AnyIndex::Ibor(index)) => Ok(index),
        _ => Err(unknown()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn months(n: i32) -> Period {
        Period::new(n, PeriodUnit::Month)
    }

    #[test]
    fn term_scheme_values_resolve_with_their_tenor() {
        for (scheme, n, code) in [
            ("EUR-EURIBOR-Telerate", 6, "EUR-EURIBOR-6M"),
            ("EUR-EURIBOR-Reuters", 3, "EUR-EURIBOR-3M"),
            ("SEK-STIBOR-SIDE", 3, "SEK-STIBOR-3M"),
            ("ZAR-JIBAR-SAFEX", 3, "ZAR-JIBAR-3M"),
            ("JPY-TIBOR-DTIBOR01", 6, "JPY-TIBOR-6M"),
        ] {
            assert_eq!(resolve(scheme, &months(n)).unwrap().code(), code);
        }
    }

    #[test]
    fn an_unknown_pair_is_refused_naming_scheme_and_tenor() {
        let err = resolve("XAU-GOLD-LBMA", &months(3)).unwrap_err();
        assert_eq!(
            err,
            FpmlError::UnknownIndex {
                scheme: "XAU-GOLD-LBMA".to_string(),
                tenor: "3M".to_string()
            }
        );
        // A known family at a tenor the registry does not carry.
        let err = resolve("EUR-EURIBOR-Telerate", &months(7)).unwrap_err();
        assert!(err.to_string().contains("EUR-EURIBOR-Telerate") && err.to_string().contains("7M"));
    }

    #[test]
    fn every_overnight_row_resolves_to_a_registered_index() {
        for (scheme, code) in OVERNIGHT {
            let index = overnight(scheme).unwrap_or_else(|| panic!("{scheme}"));
            assert_eq!(index.code(), *code, "{scheme}");
        }
        assert!(overnight("EUR-EONIA-Average").is_none());
        assert!(matches!(
            resolve("ILS-TELBOR", &months(3)),
            Err(FpmlError::UnknownIndex { .. })
        ));
        assert!(compounds_by_name("USD-SOFR-OIS Compound"));
        assert!(compounds_by_name("EUR-EONIA-OIS-COMPOUND"));
        assert!(!compounds_by_name("USD-SOFR"));
    }

    #[test]
    fn every_inflation_row_resolves_to_a_registered_price_index() {
        for (scheme, code) in INFLATION {
            let index = inflation(scheme).unwrap_or_else(|| panic!("{scheme}"));
            assert_eq!(index.code(), *code, "{scheme}");
        }
        assert!(inflation("BRL-IPCA").is_none());
    }

    #[test]
    fn every_term_row_names_a_registered_family() {
        for (scheme, family) in FAMILIES {
            assert!(
                registry::index_codes()
                    .iter()
                    .any(|(_, _, code)| code.starts_with(&format!("{family}-"))),
                "{scheme} maps to {family}, which the registry does not carry"
            );
        }
    }
}
