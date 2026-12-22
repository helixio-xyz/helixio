//! Pricing models: closed-form and short-rate engines.
//!
//! Every engine here is written **once**, against `R: Scalar`. A model is a
//! formula, and a formula does not know which mode it will be evaluated in —
//! that is the whole claim the seam makes, and a model layer is where it is
//! easiest to break by hand-coding derivatives.
//!
//! Notably absent: hand-written greeks. A Black delta is `∂C/∂F`, and the mode
//! computes it. Writing one out would be restating the formula's own derivative
//! in a second place, where it can disagree with the first.
//!
//! Models sit **below** instruments, which is where their traffic says they
//! belong: an instrument reaches for a model far more often than a model reaches
//! for an instrument, and the few places that do are in the Hull-White
//! calibration that belongs to the calibration layer.

pub mod analytic;
pub mod credit;
pub mod fx_barrier;
pub mod fx_option;
pub mod hull_white;
pub mod hw_calibration;
pub mod lattice;
pub mod repack_gap;
pub mod repack_sim;
pub mod sabr;
pub mod short_rate;
pub(crate) mod student_t;
