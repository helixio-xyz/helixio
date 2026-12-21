//! PLN default curve recipe: POLSTR for the discount, 3M WIBOR over it.

use super::{CurveRecipe, shipped};

/// PLN: the POLSTR OIS strip on one self-discounting curve, POLSTR
/// telescoping, and 3M WIBOR projected off its own swap strip over that
/// discount. A POLSTR book reads the OIS strip alone; a WIBOR swap asks for
/// both.
///
/// Not an `OIS_ONLY` row: the POLSTR strip carries a second projection.
pub(super) fn recipe() -> CurveRecipe {
    shipped(
        CurveRecipe::new("PLN")
            .with_par_swaps("PLN-POLSTR-OIS")
            .and_then(|r| r.with_own_strip("WIBOR", "PLN-WIBOR-3M-IRS")),
    )
    .with_telescoping("POLSTR")
}
