//! The AD arithmetic's own tests: the elementaries in every mode against each
//! other and against a central difference, the tape's lifecycle, and the
//! special functions against reference values.
//!
//! The pricing suite holds this module to bit-identical values and to
//! bump-and-revalue on whole instruments. What it cannot say is which
//! elementary, or which tape rule, a failure there belongs to.

#![cfg(test)]

mod modes;
mod special;
mod tape;

/// `|a − b|` within `tol`, scaled by the larger magnitude above one.
#[track_caller]
pub(super) fn close(what: &str, a: f64, b: f64, tol: f64) {
    assert!(
        (a - b).abs() <= tol * a.abs().max(b.abs()).max(1.0),
        "{what}: {a} against {b}"
    );
}
mod checkpoint;
mod comparison;
mod cost;
mod matrix;
