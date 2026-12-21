//! GBP default curve recipe: the SONIA sheet's topology.

use super::{CurveRecipe, shipped};

/// GBP: a 1D SONIA deposit, the MPC policy path, the 3M SONIA futures strip
/// and the SONIA OIS par strip on one self-discounting curve; SONIA telescopes.
pub(super) fn recipe() -> CurveRecipe {
    shipped(
        CurveRecipe::new("GBP")
            .with_deposit("GBP-SONIA-DEPO")
            .and_then(|r| r.with_policy_path("GBP-SONIA-MeetingOIS"))
            .and_then(|r| r.with_futures("GBP-SONIA-3M-FUT"))
            .and_then(|r| r.with_par_swaps("GBP-SONIA-OIS")),
    )
    .with_telescoping("SONIA")
}
