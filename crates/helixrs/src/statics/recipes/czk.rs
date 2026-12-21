//! CZK default curve recipe: one curve off the 6M PRIBOR swaps.

use super::{CurveRecipe, shipped};

/// CZK: the 6M PRIBOR swap strip is the discount curve, and 6M PRIBOR reads
/// that same curve, which is what a koruna swaps sheet marks. The projection
/// is labelled by the index's full code: the bare name PRIBOR is the 3M index.
pub(super) fn recipe() -> CurveRecipe {
    shipped(CurveRecipe::new("CZK").with_par_swaps("CZK-PRIBOR-6M-IRS"))
        .with_telescoping("CZK-PRIBOR-6M")
}
