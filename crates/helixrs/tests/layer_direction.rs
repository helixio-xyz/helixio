//! The reference-data layer does not import the layers above it.
//!
//! `statics` is the bottom of the stack: declared reference data — calendars,
//! conventions, templates, schedules — that everything else is built from. The
//! rule it holds is that its dependency edges point *down*, into `core` and
//! within itself, never up into `cashflows`, `instruments`, `market` or the
//! pricing layers.
//!
//! `Schedule::payment_dates` takes a `LagAdjustment` from the cashflow layer.
//! Its implementation lives in `cashflows::adjustments` so callers can use
//! `schedule.payment_dates(&lag)` without adding a dependency from `statics`.
//!
//! # What this does not claim
//!
//! `statics` is **not** free of upward imports in general: `statics::indices`
//! imports `curves::discount` for `CurveError` and `YieldCurve`. That edge
//! predates this test and is left alone rather than quietly widened into a rule
//! it would break. What is asserted here is the narrower fact that holds today
//! and is worth keeping: no code in `statics` imports `cashflows`.

use std::path::{Path, PathBuf};

/// Every `.rs` file under `crates/helixrs/src/statics`, recursively.
fn statics_sources() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/statics");
    let mut out = Vec::new();
    walk(&root, &mut out);
    out.sort();
    out
}

/// Whether `source` carries a **code** reference to the cashflow layer.
///
/// Comment lines are skipped: `statics` names cashflow types in doc links —
/// `[`IborCoupon`](crate::cashflows::coupons::IborCoupon)` — and a doc link is
/// not a dependency. Only what the compiler reads counts.
///
/// Returns the 1-based line numbers of the offending lines, so a failure names
/// where to look rather than only that something is wrong.
fn cashflow_references(source: &str) -> Vec<usize> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            let trimmed = line.trim_start();
            !trimmed.starts_with("//") && trimmed.contains("crate::cashflows")
        })
        .map(|(i, _)| i + 1)
        .collect()
}

#[test]
fn the_statics_layer_does_not_import_the_cashflow_layer() {
    let sources = statics_sources();

    // Catch an incomplete source walk before checking its imports.
    assert!(
        sources.len() > 80,
        "the walk reached only {} files under src/statics — it is not covering the layer",
        sources.len()
    );

    let mut offenders = Vec::new();
    for path in &sources {
        let source = std::fs::read_to_string(path).expect("a source file is readable");
        for line in cashflow_references(&source) {
            offenders.push(format!("{}:{line}", path.display()));
        }
    }

    assert!(
        offenders.is_empty(),
        "the reference-data layer imports the cashflow layer above it, at:\n  {}\n\n\
         An inherent method on a statics type that needs a cashflow type belongs in an \
         `impl` block in the cashflow layer — see `Schedule::payment_dates` in \
         `cashflows::adjustments`.",
        offenders.join("\n  ")
    );
}

#[test]
fn the_detector_bites() {
    // The assertion above is only worth its runtime if it can fail. Prove the
    // detector fires on a real import and stays quiet on the doc link that is
    // the whole reason it skips comments.
    assert_eq!(
        cashflow_references("use crate::cashflows::adjustments::LagAdjustment;\n"),
        vec![1],
        "a plain import went unnoticed"
    );
    assert_eq!(
        cashflow_references("    let _ = crate::cashflows::legs::fixed_rate_leg;\n"),
        vec![1],
        "a fully-qualified path went unnoticed"
    );
    assert!(
        cashflow_references("/// [`IborCoupon`](crate::cashflows::coupons::IborCoupon)\n")
            .is_empty(),
        "a doc link was counted as a dependency"
    );
    assert!(
        cashflow_references("//! see crate::cashflows for the coupon types\n").is_empty(),
        "a module doc line was counted as a dependency"
    );
}

#[test]
fn the_schedule_projection_lives_in_the_cashflow_layer() {
    // The positive half: `payment_dates` is where this test says it is. A future
    // refactor that moves it back into `statics::schedules` would fail the
    // import assertion above, but only if the method still exists — this pins
    // that it does, so the pair cannot both quietly disappear.
    let adjustments = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cashflows/adjustments.rs"),
    )
    .expect("readable");
    assert!(
        adjustments.contains("impl Schedule {") && adjustments.contains("pub fn payment_dates"),
        "Schedule::payment_dates is not in cashflows::adjustments — if it moved, this rule moved with it"
    );
}
