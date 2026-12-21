//! RON-under-EUR-collateral cross recipe (`{RON, EUR}`).

use super::{CurveRecipe, shipped};

/// The shipped `{RON, EUR}` default: the fixed-float cross on `RON-EUR-CCS`.
/// The quote is the fixed leu rate against 3M EURIBOR, pinning the leu
/// discount from the EUR discount, the EURIBOR projection and EUR/RON spot,
/// with no leu curve of its own. It is the `{TRY, USD}` recipe's shape, on a
/// term index.
pub(super) fn recipe() -> CurveRecipe {
    shipped(CurveRecipe::new("RON").with_fixed_float_xccy("RON-EUR-CCS"))
}
