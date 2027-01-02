//! Curve calibration: recovering pillars from quoted instruments.
//!
//! # Why this layer sits above instruments
//!
//! A calibration prices instruments to recover curve parameters, so it depends on
//! everything a valuation depends on. Filed inside `curves`, it would make
//! `curves` reach up into `instruments`, `cashflows` and `analytics`. Hoisting it
//! here is what makes the layer graph acyclic.
//!
//! # The mode is the whole point
//!
//! A sequential calibration solves **one unknown against one residual**, over and
//! over. That is the exact shape forward mode is for: seed the pillar being
//! solved, price once, and the derivative comes back beside the value.
//!
//! Reverse mode would record the entire swap-pricing forward pass onto a tape at
//! each Newton step, sweep the whole tape backwards, and read **one scalar** off
//! the result — a full reverse pass to recover a single one-input, one-output
//! derivative, on a tape that grows with every pillar.
//!
//! Here a solve records nothing at all. Only the provenance Jacobian of a large
//! ladder, built once after the solve, may take a single reverse recording.
//!
//! # A helper is a calibration instrument
//!
//! A [`CalibrationInstrument`] pairs an instrument with a quote and a pillar.
//! The solver uses the same pricing logic as a trade. The builders in
//! [`crate::products`] and [`bond_calibration_instrument`] construct these inputs.
//! [`calibrate_curve_helpers`] groups them by the risk factors they declare,
//! solves interdependent curves jointly, and records each curve's provenance.
//! It identifies both instruments if two require the same pillar.
//! [`calibrate_recipe`] is that verb on a recipe's templates
//! filled from a quote sheet — a swaps-only sheet is the one-template case.

pub(crate) use bootstrap::calibrate_projection_under;
pub use bootstrap::{
    Calibrated, CurveRefit, RefitForm, calibrate_cross_currency_on, calibrate_on,
    calibrate_with_on, check_pillars_ascend,
};
pub(crate) use bootstrap::{calibrate, calibrate_cross_currency, calibrate_with};
pub use calibration_instruments::{
    BondCalibrationInstrumentError, CalibrationInstrument, QuoteKind, bond_calibration_instrument,
};
pub use caplets::{
    CapQuote, StripScheme, strip_caplet_smile, strip_caplet_vols, strip_overnight_caplet_vols,
};
pub use errors::CalibrationError;
pub use helpers::{HelperSolve, calibrate_curve_helpers};
pub(crate) use inflation::calibrate_inflation;
pub use inflation::{CalibratedInflation, calibrate_inflation_on};
pub use joint::{JointCalibration, JointCurve, calibrate_jointly_on};
pub use pricing::Upstream;
pub use provenance::{
    CurveProvenance, JacobianEngine, LadderDependency, Provenance, ProvenanceEntry, ProvenanceShape,
};
pub use recipes::{
    Bound, DroppedQuote, QuoteSheet, RecipeQuoteError, SheetEntry, bind_sheet, calibrate_recipe,
    calibration_instruments_for, recipe_calibration_instruments_at,
};
pub(crate) use smoothed::calibrate_smoothed;
pub use smoothed::{SmoothedCalibration, calibrate_smoothed_on};
pub use solver::{CalibrationOptions, PillarSolve, Tolerance};
pub use survival::{
    CalibratedDensity, CalibratedSurvival, SurvivalFamily, SurvivalRefit,
    calibrate_survival_density_on, calibrate_survival_on,
};
pub(crate) use survival::{calibrate_survival, calibrate_survival_density};
pub use tranches::{CalibratedBaseCorrelation, calibrate_base_correlation};

pub mod listed_vol;
pub mod option_quotes;
pub mod sabr;

mod bootstrap;
mod calibration_instruments;
mod caplets;
mod errors;
mod helpers;
mod inflation;
mod joint;
mod pricing;
mod provenance;
mod recipes;
mod sensitivity;
mod smoothed;
mod solver;
mod survival;
mod tranches;

#[cfg(test)]
mod tests;
