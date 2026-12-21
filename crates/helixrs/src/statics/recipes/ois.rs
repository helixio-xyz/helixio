//! Own-currency recipes that are a par OIS strip and nothing else: one per
//! currency with a registered OIS template and no richer recipe of its own.
//!
//! Each is the template's par swaps on one self-discounting curve, the
//! overnight index telescoping onto it — what a swaps-only sheet marks. A
//! currency whose desk quotes a deposit, a policy path or futures gets a file
//! of its own instead, as USD, EUR and GBP have.

use super::{CurveRecipe, shipped};

/// `(currency, OIS template, telescoping index)`: the index is the label the
/// recipe table prints, the template's index code without its currency.
pub(super) const OIS_ONLY: [(&str, &str, &str); 16] = [
    ("JPY", "JPY-TONA-OIS", "TONA"),
    ("CHF", "CHF-SARON-OIS", "SARON"),
    ("CAD", "CAD-CORRA-OIS", "CORRA"),
    ("AUD", "AUD-AONIA-OIS", "AONIA"),
    ("NZD", "NZD-NZIONA-OIS", "NZIONA"),
    ("TRY", "TRY-TLREF-OIS", "TLREF"),
    ("ZAR", "ZAR-ZARONIA-OIS", "ZARONIA"),
    ("ILS", "ILS-SHIR-OIS", "SHIR"),
    ("INR", "INR-MIBOR-OIS", "MIBOR"),
    ("NOK", "NOK-NOWA-OIS", "NOWA"),
    ("SEK", "SEK-SWESTR-OIS", "SWESTR"),
    ("MXN", "MXN-F-TIIE-OIS", "F-TIIE"),
    ("HKD", "HKD-HONIA-OIS", "HONIA"),
    ("SGD", "SGD-SORA-OIS", "SORA"),
    ("DKK", "DKK-DESTR-OIS", "DESTR"),
    ("THB", "THB-THOR-OIS", "THOR"),
];

/// The par-OIS-only recipe for `currency` on `template`, `index` telescoping.
fn ois_only(currency: &str, template: &str, index: &str) -> CurveRecipe {
    shipped(CurveRecipe::new(currency).with_par_swaps(template)).with_telescoping(index)
}

/// The recipe of the `OIS_ONLY` row for `currency`.
fn row(currency: &str) -> CurveRecipe {
    let (ccy, template, index) = OIS_ONLY
        .iter()
        .find(|(ccy, _, _)| *ccy == currency)
        .copied()
        .unwrap_or_else(|| unreachable!("{currency} has an OIS_ONLY row"));
    ois_only(ccy, template, index)
}

pub(super) fn jpy() -> CurveRecipe {
    row("JPY")
}
pub(super) fn chf() -> CurveRecipe {
    row("CHF")
}
pub(super) fn cad() -> CurveRecipe {
    row("CAD")
}
pub(super) fn aud() -> CurveRecipe {
    row("AUD")
}
pub(super) fn nzd() -> CurveRecipe {
    row("NZD")
}
pub(super) fn try_() -> CurveRecipe {
    row("TRY")
}
pub(super) fn zar() -> CurveRecipe {
    row("ZAR")
}
pub(super) fn ils() -> CurveRecipe {
    row("ILS")
}
pub(super) fn inr() -> CurveRecipe {
    row("INR")
}
pub(super) fn nok() -> CurveRecipe {
    row("NOK")
}
pub(super) fn sek() -> CurveRecipe {
    row("SEK")
}
pub(super) fn mxn() -> CurveRecipe {
    row("MXN")
}
pub(super) fn hkd() -> CurveRecipe {
    row("HKD")
}
pub(super) fn sgd() -> CurveRecipe {
    row("SGD")
}
pub(super) fn dkk() -> CurveRecipe {
    row("DKK")
}
pub(super) fn thb() -> CurveRecipe {
    row("THB")
}
/// KRW's KOFR curve, and the CD projection its NDS par rates mark against
/// the held dollar and offshore won curves: the one NDS term index whose
/// currency has an own-currency recipe to carry it.
/// Not an `OIS_ONLY` row: the KOFR strip carries a second projection.
pub(super) fn krw() -> CurveRecipe {
    shipped(ois_only("KRW", "KRW-KOFR-OIS", "KOFR").with_nds_strip("KRW-CD-3M", "KRW-CD-NDS"))
}
