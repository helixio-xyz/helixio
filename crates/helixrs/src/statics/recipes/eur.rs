//! EUR default curve recipe: the ESTR sheet's topology.

use super::{CurveRecipe, shipped};

/// EUR: a 1D ESTR deposit, the ECB policy path, the 3M ESTR futures strip and
/// the ESTR OIS strip — which also carries the IMM-dated forward windows a
/// sheet quotes — on one self-discounting curve; ESTR telescopes, and
/// 3M EURIBOR projects off its own IRS strip.
pub(super) fn recipe() -> CurveRecipe {
    shipped(
        CurveRecipe::new("EUR")
            .with_deposit("EUR-ESTR-DEPO")
            .and_then(|r| r.with_policy_path("EUR-ESTR-MeetingOIS"))
            .and_then(|r| r.with_futures("EUR-ESTR-3M-FUT"))
            .and_then(|r| r.with_par_swaps("EUR-ESTR-OIS"))
            .and_then(|r| r.with_own_strip("EURIBOR", "EUR-EURIBOR-3M-IRS")),
    )
    .with_telescoping("ESTR")
}
