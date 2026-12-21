//! USD-under-EUR-collateral cross recipe (`{USD, EUR}`).

use super::CurveRecipe;

/// USD cashflows discounted under EUR collateral: derived, not solved. It is
/// the collateral switch through USD, `D(EUR) · D(USD) / D(EUR under USD)`,
/// read off the one curve the EUR/USD collateral market is solved as
/// (`eur_in_usd`). So both directions agree on every FX forward, and the
/// FX swaps and the basis that build the pair's curve price the same under
/// either collateral. It quotes nothing and carries no projection: a USD
/// trade under EUR collateral still projects its index off the USD own curves.
pub(super) fn recipe() -> CurveRecipe {
    CurveRecipe::new("USD").with_discount_via("USD")
}
