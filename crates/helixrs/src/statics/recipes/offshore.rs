//! The offshore (NDF-implied) curves under USD collateral: each local
//! currency's discount under USD collateral, marked from NDF outrights, for
//! the ten NDS currencies with an EMTA NDF template (THB has none).
//!
//! Every recipe here is a discount and nothing else, as a cross-collateral
//! recipe must be: the projection namespace is index-keyed, and an offshore
//! pin of `INR-MIBOR` would overwrite the onshore `INR` recipe's. NDS par
//! rates do not mark this curve — an NDS's payments all convert by one
//! factor, so its quotes identify the index's projection and barely the
//! discount — and are taken instead by an NDS strip on the index's own
//! recipe ([`CurveRecipe::with_nds_strip`]), solved against this curve held.

use super::{CurveRecipe, shipped};

/// `[ndf <ndf>]` for `currency`.
fn ndf(currency: &str, code: &str) -> CurveRecipe {
    shipped(CurveRecipe::new(currency).with_ndf(code))
}

/// KRW under USD, from KRW NDF outrights.
pub(super) fn krw() -> CurveRecipe {
    ndf("KRW", "KRW-USD-NDF")
}
/// INR under USD, from INR NDF outrights.
pub(super) fn inr() -> CurveRecipe {
    ndf("INR", "INR-USD-NDF")
}
/// CNY under USD, from CNY NDF outrights.
pub(super) fn cny() -> CurveRecipe {
    ndf("CNY", "CNY-USD-NDF")
}
/// TWD under USD, from TWD NDF outrights.
pub(super) fn twd() -> CurveRecipe {
    ndf("TWD", "TWD-USD-NDF")
}
/// CLP under USD, from CLP NDF outrights.
pub(super) fn clp() -> CurveRecipe {
    ndf("CLP", "CLP-USD-NDF")
}
/// COP under USD, from COP NDF outrights.
pub(super) fn cop() -> CurveRecipe {
    ndf("COP", "COP-USD-NDF")
}
/// BRL under USD, from BRL NDF outrights.
pub(super) fn brl() -> CurveRecipe {
    ndf("BRL", "BRL-USD-NDF")
}
/// MYR under USD, from MYR NDF outrights.
pub(super) fn myr() -> CurveRecipe {
    ndf("MYR", "MYR-USD-NDF")
}
/// IDR under USD, from IDR NDF outrights.
pub(super) fn idr() -> CurveRecipe {
    ndf("IDR", "IDR-USD-NDF")
}
/// PHP under USD, from PHP NDF outrights.
pub(super) fn php() -> CurveRecipe {
    ndf("PHP", "PHP-USD-NDF")
}
