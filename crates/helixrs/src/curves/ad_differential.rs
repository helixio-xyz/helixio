//! The curve-level differential harness: every recorded adjoint against a
//! central difference, swept across scheme x curve shape x query point.
//!
//! This exists because a hand-written fixture proves an interpolation scheme
//! correct only on the shape it happens to use. A scheme can carry adjoints
//! wrong by a large factor, with sign flips, on the shapes its one fixture does
//! not cover — and while the value path is right, nothing else catches it.
//!
//! Every scheme that records adjoints matches a central difference, on every
//! shape, at every query point. The matrix has no skip list beyond
//! [`Interpolation::adjoint_refusal`], and no scheme currently refuses, so
//! every scheme is measured. A scheme that starts to refuse leaves the matrix
//! and must come with its own test: a case where its recorded adjoint
//! disagrees with a central difference.

use crate::qad::{Adjoint, Tape};
use jiff::civil::Date;

use super::discount::{PiecewiseDiscount, YieldCurve};
use super::family::Curve;
use super::interp::Interpolation;

fn d(y: i32, m: u32, day: u32) -> Date {
    crate::dates::from_ymd(y, m, day).expect("valid date")
}
fn reference() -> Date {
    d(2026, 1, 1)
}

/// The pillar grid every shape is quoted on.
fn pillar_dates() -> Vec<Date> {
    vec![
        d(2026, 4, 1),
        d(2026, 10, 1),
        d(2027, 1, 1),
        d(2029, 1, 1),
        d(2031, 1, 1),
        d(2036, 1, 1),
    ]
}

/// Curve shapes, as discount factors on the grid above.
///
/// Deliberately more than "a normal upward curve": the schemes differ most where
/// the curve turns, and a humped or inverted shape is where a scheme that reads
/// its neighbours wrongly shows up.
fn shapes() -> Vec<(&'static str, Vec<f64>)> {
    vec![
        (
            "upward",
            vec![0.9925, 0.9800, 0.9740, 0.9200, 0.8600, 0.7100],
        ),
        (
            "inverted",
            vec![0.9880, 0.9700, 0.9640, 0.9350, 0.9100, 0.8600],
        ),
        (
            "humped",
            vec![0.9900, 0.9740, 0.9660, 0.9000, 0.8700, 0.8300],
        ),
        ("flat", vec![0.9950, 0.9900, 0.9875, 0.9700, 0.9550, 0.9150]),
        (
            "steep",
            vec![0.9980, 0.9700, 0.9500, 0.7800, 0.6400, 0.3500],
        ),
    ]
}

/// Query points: inside the first segment, on a pillar, between pillars, and
/// past the last — the four places a scheme's segment arithmetic can go wrong.
fn query_dates() -> Vec<Date> {
    vec![
        d(2026, 2, 15),
        d(2026, 4, 1),
        d(2026, 7, 1),
        d(2027, 1, 1),
        d(2028, 3, 20),
        d(2030, 6, 1),
        d(2033, 9, 9),
        d(2045, 1, 1),
    ]
}

fn build(shape: &[f64], scheme: Interpolation) -> Curve {
    let pillars: Vec<(Date, f64)> = pillar_dates().iter().copied().zip(shape.to_vec()).collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference(), &pillars)
            .expect("well formed")
            .with_interpolation(scheme)
            .expect("scheme parameters are valid"),
    )
}

/// The same, read under two schemes across a changeover pillar.
fn build_mixed(shape: &[f64], short: Interpolation, long: Interpolation) -> Curve {
    let dates = pillar_dates();
    let changeover = dates[dates.len() / 2];
    let pillars: Vec<(Date, f64)> = dates.iter().copied().zip(shape.to_vec()).collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference(), &pillars)
            .expect("well formed")
            .with_interpolation(short)
            .expect("scheme parameters are valid")
            .with_long_interpolation(long, changeover)
            .expect("a pillar of this curve"),
    )
}

/// Representative short/long pairs.
///
/// Not all 144: the property under test is that **composition** behaves, not
/// that every pair does: linear schemes either way round, and a monotone
/// spline — solved in the mode — on each side of the join.
fn mixed_pairs() -> Vec<(Interpolation, Interpolation)> {
    vec![
        (Interpolation::LogLinear, Interpolation::NaturalCubic),
        (Interpolation::NaturalCubic, Interpolation::LinearZero),
        (Interpolation::NotAKnotCubic, Interpolation::LogLinear),
        (Interpolation::LogLinear, Interpolation::MonotoneConvex),
        (Interpolation::Akima, Interpolation::NaturalCubic),
    ]
}

/// Across the changeover: a mixed curve of two recording schemes
/// records exact adjoints on both sides of its join.
#[test]
fn a_mixed_curve_of_recording_schemes_matches_a_central_difference() {
    let mut checked = 0usize;
    for (short, long) in mixed_pairs() {
        let composed = short.adjoint_refusal().or_else(|| long.adjoint_refusal());
        if composed.is_some() {
            continue; // a refusing pair records nothing to compare
        }
        for (name, shape) in shapes() {
            let curve = build_mixed(&shape, short, long);
            for at in query_dates() {
                let adjoints = recorded_adjoints(&curve, at);
                for (i, adjoint) in adjoints.iter().enumerate() {
                    let fd = central_difference_mixed(&shape, short, long, i, at);
                    assert!(
                        agrees(*adjoint, fd),
                        "{short}/{long} / {name} / {at} / pillar {i}: \
                         adjoint {adjoint} vs central difference {fd}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 0, "the mixed matrix covered nothing");
}

/// The recorded adjoints of `discount(at)` with respect to every pillar.
///
/// One forward pass over a registered parameter vector, one seed, one sweep —
/// and the storage is never touched, because the handles live in the view.
fn recorded_adjoints(curve: &Curve, at: Date) -> Vec<f64> {
    let stored: Vec<f64> = curve.parameters().to_vec();
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let mut params: Vec<Adjoint<f64>> = stored.iter().copied().map(Adjoint::from).collect();
    Adjoint::ensure_recorded_all(&mut params, &mut tape);
    let view = curve.view_with(&params).expect("the curve's own count");
    let mut df = view.discount(at).expect("prices");
    Adjoint::ensure_recorded_all(std::slice::from_mut(&mut df), &mut tape);
    df.set_adjoint(&mut tape, 1.0);
    tape.sweep();
    params.iter().map(|p| p.adjoint(&tape)).collect()
}

/// The central difference of `discount(at)` with respect to pillar `i`.
fn central_difference(shape: &[f64], scheme: Interpolation, i: usize, at: Date) -> f64 {
    // Bumped in log-discount space, which is what the parameters are.
    let h = 1e-7;
    let moved = |sign: f64| -> f64 {
        let mut dfs = shape.to_vec();
        dfs[i] = (dfs[i].ln() + sign * h).exp();
        build(&dfs, scheme)
            .view::<f64>()
            .discount(at)
            .expect("prices")
    };
    (moved(1.0) - moved(-1.0)) / (2.0 * h)
}

/// The same, for a curve read under two schemes.
fn central_difference_mixed(
    shape: &[f64],
    short: Interpolation,
    long: Interpolation,
    i: usize,
    at: Date,
) -> f64 {
    let h = 1e-7;
    let moved = |sign: f64| -> f64 {
        let mut dfs = shape.to_vec();
        dfs[i] = (dfs[i].ln() + sign * h).exp();
        build_mixed(&dfs, short, long)
            .view::<f64>()
            .discount(at)
            .expect("prices")
    };
    (moved(1.0) - moved(-1.0)) / (2.0 * h)
}

/// How far a recorded adjoint may sit from its central difference.
///
/// Relative, floored so that a genuinely zero sensitivity — a pillar the query
/// does not reach under a flat scheme — is not compared against noise.
fn agrees(adjoint: f64, fd: f64) -> bool {
    (adjoint - fd).abs() / fd.abs().max(1e-4) < 1e-5
}

/// The whole matrix.
#[test]
fn every_recorded_adjoint_matches_a_central_difference() {
    let mut checked = 0usize;
    for scheme in Interpolation::ALL {
        if scheme.adjoint_refusal().is_some() {
            // A refusing scheme records nothing to compare.
            continue;
        }
        for (name, shape) in shapes() {
            let curve = build(&shape, scheme);
            for at in query_dates() {
                let adjoints = recorded_adjoints(&curve, at);
                for (i, adjoint) in adjoints.iter().enumerate() {
                    let fd = central_difference(&shape, scheme, i, at);
                    assert!(
                        agrees(*adjoint, fd),
                        "{scheme} / {name} / {at} / pillar {i}: \
                         adjoint {adjoint} vs central difference {fd}"
                    );
                    checked += 1;
                }
            }
        }
    }
    // The count is asserted so that a matrix that silently stops iterating —
    // an empty shape list, a scheme set that lost a member — fails rather than
    // passing vacuously.
    let expected = Interpolation::ALL
        .iter()
        .filter(|s| s.adjoint_refusal().is_none())
        .count()
        * shapes().len()
        * query_dates().len()
        * pillar_dates().len();
    assert_eq!(checked, expected, "the matrix did not cover what it claims");
}

/// The registered lift does not touch what it borrows, so there is no AD
/// state to clear afterwards.
#[test]
fn a_registered_lift_leaves_the_stored_curve_unchanged() {
    for scheme in Interpolation::ALL {
        for (name, shape) in shapes() {
            let curve = build(&shape, scheme);
            let before = curve.clone();
            let _ = recorded_adjoints(&curve, d(2030, 6, 1));
            assert_eq!(
                curve, before,
                "{scheme} / {name} was mutated by a risk pass"
            );
        }
    }
}

/// A substituted lift of the wrong length is reported, not silently truncated.
#[test]
fn a_parameter_vector_of_the_wrong_length_is_reported() {
    use super::discount::CurveError;
    let curve = build(&shapes()[0].1, Interpolation::LogLinear);
    let n = curve.parameter_count();
    let short = vec![0.0_f64; n - 1];
    assert_eq!(
        curve.view_with(&short).err(),
        Some(CurveError::ParameterCountMismatch {
            expected: n,
            given: n - 1
        })
    );
}
