//! USD default curve recipe: the SOFR sheet's topology.

use super::{CurveRecipe, shipped};

/// USD: a 1D SOFR deposit, the FOMC policy path, the 3M SOFR futures strip
/// and the SOFR OIS par strip on one self-discounting curve; SOFR telescopes.
pub(super) fn recipe() -> CurveRecipe {
    shipped(
        CurveRecipe::new("USD")
            .with_deposit("USD-SOFR-DEPO")
            .and_then(|r| r.with_policy_path("USD-SOFR-MeetingOIS"))
            .and_then(|r| r.with_futures("USD-SOFR-3M-FUT"))
            .and_then(|r| r.with_par_swaps("USD-SOFR-OIS")),
    )
    .with_telescoping("SOFR")
}
