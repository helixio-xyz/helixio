//! HUF default curve recipe: one curve off the 6M BUBOR swaps.

use super::{CurveRecipe, shipped};

/// HUF: the 6M BUBOR swap strip is the discount curve, and 6M BUBOR reads
/// that same curve, which is what a forint swaps sheet marks. No overnight
/// curve sits under it, so a collateralised trade is discounted at BUBOR and
/// not at the overnight rate.
pub(super) fn recipe() -> CurveRecipe {
    shipped(CurveRecipe::new("HUF").with_par_swaps("HUF-BUBOR-6M-IRS"))
        .with_telescoping("HUF-BUBOR-6M")
}
