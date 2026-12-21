//! EUR-under-USD-collateral cross recipe (`{EUR, USD}`).

use super::{CurveRecipe, shipped};

/// EUR cashflows discounted under USD collateral: the one curve the EUR/USD
/// collateral market is solved as. Its short end is EUR/USD FX swaps, quoted
/// as outrights in USD per EUR, and its long end the €STR/SOFR MtM basis
/// swap, whose spread is paid on the EUR leg. Every calibration instrument of both segments
/// pins this one curve against the USD and EUR own curves and the spot, so
/// the sheet is one ladder. USD under EUR collateral is derived from it
/// (`usd_in_eur`), never solved. It carries no projection: a EUR trade under
/// USD collateral still projects its index off the EUR own curves.
pub(super) fn recipe() -> CurveRecipe {
    shipped(
        CurveRecipe::new("EUR")
            .with_fx_swaps("EUR-USD-FXSWAP")
            .and_then(|r| r.with_basis("EUR-USD-ESTR-SOFR-BASIS")),
    )
}
