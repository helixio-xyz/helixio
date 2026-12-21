//! TRY-under-USD-collateral cross recipe (`{TRY, USD}`).
//!
//! The shipped default is the **directly-observable** fixed-TRY vs
//! float-USD-SOFR cross-currency model: a fixed-float cross segment whose
//! quote is the observable fixed TRY rate, pinning the `{TRY, USD}` discount
//! curve directly from the USD curves and the FX spot — no TRY-own curve
//! required, which is what makes it usable for a thin-rates currency.

use super::{CurveRecipe, shipped};

/// The shipped `{TRY, USD}` default: the fixed-float cross on `TRY-USD-CCS`.
pub(super) fn recipe() -> CurveRecipe {
    shipped(CurveRecipe::new("TRY").with_fixed_float_xccy("TRY-USD-CCS"))
}
