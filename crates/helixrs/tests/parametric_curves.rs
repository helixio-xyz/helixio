//! Parametric discount curves and the fit that produces them.
//!
//! The pillar families fit exactly, one parameter per quote. These are
//! smoothers: a handful of parameters over many bonds, which will not reprice
//! their inputs and report by how much they miss.

use crate::common::d;
use helixrs::YieldCurve;
use helixrs::curves::family::ParameterLabel;
use helixrs::{Curve, DayCountFraction, Family, FixedRateBond, Frequency, fit_bond_curve};
use jiff::civil::Date;

use helixrs::curves::parametric::NelsonSiegel;

use helixrs::market::context::ResolvedCurve;

fn reference() -> Date {
    d(2026, 1, 2)
}
fn tau(date: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(reference(), date)
}

// --- the form ------------------------------------------------------------------

/// With no slope and no curvature the shape is flat at its level — the
/// degeneracy that anchors every other claim about the form.
#[test]
fn a_degenerate_nelson_siegel_is_flat() {
    let ns = NelsonSiegel::new(reference(), 0.035, 0.0, 0.0, 2.5).expect("well formed");
    let view = ns.view::<f64>();
    for date in [d(2027, 1, 2), d(2031, 1, 2), d(2046, 1, 2)] {
        let df: f64 = view.discount(date).expect("prices");
        let expected = (-0.035 * tau(date)).exp();
        assert!((df - expected).abs() < 1e-12, "{date}: {df} vs {expected}");
    }
}

/// The discount factor at the reference date is one — no fitting involved.
#[test]
fn the_discount_at_the_reference_is_one() {
    let ns = NelsonSiegel::new(reference(), 0.03, -0.02, 0.05, 1.8).expect("well formed");
    let df: f64 = ns.view::<f64>().discount(reference()).expect("prices");
    assert_eq!(df, 1.0);
}

/// The level shifts every rate by the same amount; the slope acts at the short
/// end and dies out; the curvature humps in the middle. Each parameter has to
/// do its own job or the form is not the form.
#[test]
fn each_parameter_does_its_own_job() {
    let base = NelsonSiegel::new(reference(), 0.03, 0.0, 0.0, 2.0).expect("well formed");
    let zero = |c: &NelsonSiegel, date: Date| -> f64 {
        let df: f64 = c.view::<f64>().discount(date).expect("prices");
        -df.ln() / tau(date)
    };
    let short = d(2026, 7, 2);
    let long = d(2056, 1, 2);

    // Level: the same shift everywhere.
    let lifted = NelsonSiegel::new(reference(), 0.04, 0.0, 0.0, 2.0).expect("well formed");
    assert!((zero(&lifted, short) - zero(&base, short) - 0.01).abs() < 1e-9);
    assert!((zero(&lifted, long) - zero(&base, long) - 0.01).abs() < 1e-9);

    // Slope: bites at the short end, gone at the long.
    let sloped = NelsonSiegel::new(reference(), 0.03, -0.02, 0.0, 2.0).expect("well formed");
    assert!(zero(&sloped, short) < zero(&base, short) - 0.015);
    assert!((zero(&sloped, long) - zero(&base, long)).abs() < 0.002);

    // Curvature: a hump — near zero at both ends, largest in between.
    let humped = NelsonSiegel::new(reference(), 0.03, 0.0, 0.03, 2.0).expect("well formed");
    let mid = d(2028, 1, 2);
    assert!((zero(&humped, short) - zero(&base, short)).abs() < 0.005);
    assert!((zero(&humped, long) - zero(&base, long)).abs() < 0.002);
    assert!(zero(&humped, mid) > zero(&base, mid) + 0.005);
}

/// The decay is stored squashed into a range, so neither a non-positive one nor
/// a runaway one can be built — and a fit stepping the parameter freely cannot
/// reach either.
///
/// Very long decay times push the slope loading toward one and flatten the
/// hump. The coefficients can then offset each other with almost no change
/// in the fitted curve, making convergence unreliable.
#[test]
fn the_decay_is_bounded_by_construction() {
    for bad in [0.0, -1.0, 0.05, 30.0, 1420.0] {
        assert!(
            NelsonSiegel::new(reference(), 0.03, 0.0, 0.0, bad).is_err(),
            "a decay of {bad} is outside what this form can represent"
        );
    }
    // Inside the range, the stored parameter round-trips exactly.
    for lambda in [0.1_f64, 2.0, 2.5, 29.0] {
        let ns = NelsonSiegel::new(reference(), 0.03, 0.0, 0.0, lambda).expect("well formed");
        assert!(
            (ns.natural().3 - lambda).abs() < 1e-12,
            "{lambda} came back as {}",
            ns.natural().3
        );
    }
}

// --- membership of the closed set ----------------------------------------------

/// The family owns four parameters and reports four labels, so a risk lift
/// gives it four distinct rows rather than merging them.
#[test]
fn the_family_owns_four_distinguishable_parameters() {
    let curve = Curve::NelsonSiegel(
        NelsonSiegel::new(reference(), 0.03, -0.01, 0.02, 2.0).expect("well formed"),
    );
    assert_eq!(curve.parameters().len(), 4);
    assert_eq!(curve.own_labels().len(), 4);
    assert!(curve.parts().is_empty(), "a leaf reads no other curve");
    assert!(
        curve.own_refusal().is_none(),
        "the form is linear in nothing it stores"
    );
    // Every label is an undated level; the risk key's node index is what
    // separates them.
    assert!(
        curve
            .own_labels()
            .iter()
            .all(|l| matches!(l, ParameterLabel::Level))
    );
}

/// A parametric curve composes and shocks like any other, and the substituted
/// walk reaches its parameters — which is what lets a fit seed them.
#[test]
fn a_parametric_curve_substitutes_and_composes() {
    let ns = NelsonSiegel::new(reference(), 0.03, -0.01, 0.02, 2.0).expect("well formed");
    let curve = Curve::NelsonSiegel(ns);
    let at = d(2031, 1, 2);

    let plain: f64 = curve.view::<f64>().discount(at).expect("prices");

    // Substituting a lifted parameter vector reproduces the stored curve.
    let params: Vec<f64> = curve.parameters().to_vec();
    let same: f64 = ResolvedCurve::substituted(&curve, &params)
        .expect("the family's own count")
        .discount(at)
        .expect("prices");
    assert_eq!(plain, same);

    // And substituting a *different* vector moves the curve, so the walk is
    // really reading the slice rather than the stored values.
    let bumped: Vec<f64> = params.iter().map(|v| v + 0.001).collect();
    let moved: f64 = ResolvedCurve::substituted(&curve, &bumped)
        .expect("the family's own count")
        .discount(at)
        .expect("prices");
    assert!((moved - plain).abs() > 1e-9, "the slice was not read");
}

// --- the fit -------------------------------------------------------------------

use helixrs::curves::fit::{FitError, FitWeights, FittedForm};

use helixrs::instruments::bonds::curve_npv;

/// A universe of bullets across the curve.
fn universe() -> Vec<FixedRateBond> {
    [
        (d(2028, 1, 2), 0.030),
        (d(2029, 1, 2), 0.032),
        (d(2031, 1, 2), 0.035),
        (d(2033, 1, 2), 0.037),
        (d(2036, 1, 2), 0.040),
        (d(2041, 1, 2), 0.042),
        (d(2046, 1, 2), 0.043),
        (d(2056, 1, 2), 0.044),
    ]
    .into_iter()
    .map(|(maturity, coupon)| {
        FixedRateBond::bullet(
            "USD".parse().expect("a currency"),
            reference(),
            maturity,
            coupon,
            Frequency::SemiAnnual,
            DayCountFraction::Thirty360,
            100.0,
        )
        .expect("well formed")
    })
    .collect()
}

/// Clean prices those bonds take on `curve`.
fn clean_prices(curve: &Curve, bonds: &[FixedRateBond]) -> Vec<f64> {
    let view = curve.view::<f64>();
    bonds
        .iter()
        .map(|b| {
            let money: f64 = curve_npv(b, &view, reference()).expect("prices");
            money / (b.face / 100.0) - b.accrued(reference())
        })
        .collect()
}

/// **The primary check.** Prices generated *from* a Nelson-Siegel curve, fitted
/// back, recover the generating parameters.
///
/// This exercises the functional form, the seeded Jacobian and the
/// least-squares step together, against an answer that is known rather than
/// borrowed — which is what makes it worth more than any single one of them.
#[test]
fn a_fit_recovers_the_curve_its_prices_came_from() {
    let truth = NelsonSiegel::new(reference(), 0.042, -0.015, 0.020, 2.3).expect("well formed");
    let generating = Curve::NelsonSiegel(truth.clone());
    let bonds = universe();
    let prices = clean_prices(&generating, &bonds);
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::NelsonSiegel,
        FitWeights::InverseDuration,
    )
    .expect("the fit converges");

    // The parameters come back.
    let (b0, b1, b2, lambda) = match &fit.curve {
        Curve::NelsonSiegel(c) => c.natural(),
        _ => panic!("a Nelson-Siegel fit returns a Nelson-Siegel curve"),
    };
    let (t0, t1, t2, tl) = truth.natural();
    assert!((b0 - t0).abs() < 1e-6, "level {b0} vs {t0}");
    assert!((b1 - t1).abs() < 1e-6, "slope {b1} vs {t1}");
    assert!((b2 - t2).abs() < 1e-5, "curvature {b2} vs {t2}");
    assert!((lambda - tl).abs() < 1e-4, "decay {lambda} vs {tl}");

    // And the residuals say so.
    assert!(
        fit.residual < 1e-8,
        "an exact universe should fit exactly: {}",
        fit.residual
    );
    for row in &fit.rows {
        assert!(
            row.yield_misfit.abs() < 1e-8,
            "{}: misfit {}",
            row.maturity,
            row.yield_misfit
        );
    }
}

/// Every input bond has a row, and each row's model price is the bond repriced
/// on the returned curve — so the report describes the curve it came with.
#[test]
fn the_report_reconciles_to_the_curve() {
    let bonds = universe();
    let truth = Curve::NelsonSiegel(
        NelsonSiegel::new(reference(), 0.04, -0.01, 0.015, 2.0).expect("well formed"),
    );
    let mut prices = clean_prices(&truth, &bonds);
    // Perturb so the universe is not exactly on any Nelson-Siegel shape.
    for (i, p) in prices.iter_mut().enumerate() {
        *p += if i % 2 == 0 { 0.15 } else { -0.15 };
    }
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::NelsonSiegel,
        FitWeights::InverseDuration,
    )
    .expect("converges");
    assert_eq!(fit.rows.len(), bonds.len(), "one row per bond");

    let repriced = clean_prices(&fit.curve, &bonds);
    for (row, model) in fit.rows.iter().zip(&repriced) {
        assert!(
            (row.model_clean - model).abs() < 1e-10,
            "{}: row says {} the curve says {model}",
            row.maturity,
            row.model_clean
        );
    }
    for (row, quoted) in fit.rows.iter().zip(&prices) {
        assert_eq!(row.market_clean, *quoted);
    }
}

/// An overdetermined universe is **not** repriced exactly, and the residuals
/// report it. A caller arriving from the bootstrap ladder will expect exactness
/// and should find this stated rather than reported as a bug.
#[test]
fn an_overdetermined_fit_does_not_reprice_exactly() {
    let bonds = universe();
    let truth = Curve::NelsonSiegel(
        NelsonSiegel::new(reference(), 0.04, -0.01, 0.015, 2.0).expect("well formed"),
    );
    let mut prices = clean_prices(&truth, &bonds);
    for (i, p) in prices.iter_mut().enumerate() {
        *p += if i % 2 == 0 { 0.4 } else { -0.4 };
    }
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::NelsonSiegel,
        FitWeights::Equal,
    )
    .expect("converges");
    assert!(fit.residual > 1e-3, "a noisy universe cannot fit exactly");
    assert!(
        fit.rows.iter().any(|r| r.yield_misfit.abs() > 1e-5),
        "and the rows should say so"
    );
    // Every row is still finite and reported — a miss is not a failure.
    assert!(fit.rows.iter().all(|r| r.yield_misfit.is_finite()));
}

/// The weighting is a modelling choice: it changes the answer.
#[test]
fn the_weighting_changes_the_fit() {
    let bonds = universe();
    let truth = Curve::NelsonSiegel(
        NelsonSiegel::new(reference(), 0.04, -0.01, 0.015, 2.0).expect("well formed"),
    );
    let mut prices = clean_prices(&truth, &bonds);
    for (i, p) in prices.iter_mut().enumerate() {
        *p += if i % 3 == 0 { 0.5 } else { -0.2 };
    }
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let by_duration = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::NelsonSiegel,
        FitWeights::InverseDuration,
    )
    .expect("converges");
    let by_equal = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::NelsonSiegel,
        FitWeights::Equal,
    )
    .expect("converges");

    let a = match &by_duration.curve {
        Curve::NelsonSiegel(c) => c.natural(),
        _ => unreachable!(),
    };
    let b = match &by_equal.curve {
        Curve::NelsonSiegel(c) => c.natural(),
        _ => unreachable!(),
    };
    assert!(
        (a.0 - b.0).abs() > 1e-6 || (a.1 - b.1).abs() > 1e-6,
        "the two weightings should not agree: {a:?} vs {b:?}"
    );
    assert_eq!(by_duration.rows.len(), by_equal.rows.len());
}

/// Fewer bonds than parameters is refused: a fit there would be arbitrary
/// rather than smooth.
#[test]
fn an_underdetermined_universe_is_refused() {
    let bonds: Vec<FixedRateBond> = universe().into_iter().take(3).collect();
    let quotes: Vec<(FixedRateBond, f64)> = bonds.iter().cloned().map(|b| (b, 99.0)).collect();
    match fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::NelsonSiegel,
        FitWeights::Equal,
    ) {
        Err(FitError::Underdetermined { bonds, parameters }) => {
            assert_eq!((bonds, parameters), (3, 4));
        }
        other => panic!("expected an underdetermined refusal, got {other:?}"),
    }
}

/// The fit never proposes a non-positive decay, from a start far from the
/// optimum — because the parameter it steps is the logarithm.
#[test]
fn the_decay_stays_positive_from_a_poor_start() {
    let bonds = universe();
    // A steeply inverted universe, far from the fit's flat starting shape.
    let truth = Curve::NelsonSiegel(
        NelsonSiegel::new(reference(), 0.02, 0.05, -0.04, 8.0).expect("well formed"),
    );
    let prices = clean_prices(&truth, &bonds);
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::NelsonSiegel,
        FitWeights::InverseDuration,
    )
    .expect("converges");
    let (_, _, _, lambda) = match &fit.curve {
        Curve::NelsonSiegel(c) => c.natural(),
        _ => unreachable!(),
    };
    assert!(lambda > 0.0, "the decay must stay positive: {lambda}");
}

// --- Svensson -------------------------------------------------------------------

use helixrs::curves::parametric::{ExponentialSplines, Svensson};

/// Svensson **nests** Nelson-Siegel: with the second hump at zero weight and
/// the first decay matched, the two shapes are the same curve. That is what
/// makes the extra pair of parameters worth carrying.
#[test]
fn svensson_nests_nelson_siegel() {
    let ns = NelsonSiegel::new(reference(), 0.038, -0.012, 0.022, 2.4).expect("well formed");
    let sv = Svensson::new(reference(), 0.038, -0.012, 0.022, 0.0, 2.4, 7.0).expect("well formed");
    let (a, b) = (ns.view::<f64>(), sv.view::<f64>());
    for date in [d(2027, 1, 2), d(2031, 1, 2), d(2041, 1, 2), d(2056, 1, 2)] {
        let x: f64 = a.discount(date).expect("prices");
        let y: f64 = b.discount(date).expect("prices");
        assert!((x - y).abs() < 1e-14, "{date}: {x} vs {y}");
    }
}

/// The second hump does something — otherwise the form is Nelson-Siegel with
/// two wasted parameters.
#[test]
fn the_second_svensson_hump_bites() {
    let flat = Svensson::new(reference(), 0.038, 0.0, 0.0, 0.0, 2.0, 8.0).expect("well formed");
    let humped = Svensson::new(reference(), 0.038, 0.0, 0.0, 0.03, 2.0, 8.0).expect("well formed");
    // Its own decay puts the hump long, where the first one has died away.
    let long = d(2036, 1, 2);
    let a: f64 = flat.view::<f64>().discount(long).expect("prices");
    let b: f64 = humped.view::<f64>().discount(long).expect("prices");
    assert!(
        (a - b).abs() > 1e-3,
        "the second hump should move the long end"
    );
}

/// Six parameters, six labels, and a fit that recovers them.
#[test]
fn a_svensson_fit_recovers_its_own_curve() {
    let truth =
        Svensson::new(reference(), 0.043, -0.018, 0.021, 0.012, 2.2, 7.5).expect("well formed");
    let generating = Curve::Svensson(truth.clone());
    assert_eq!(generating.parameters().len(), 6);
    assert_eq!(generating.own_labels().len(), 6);

    let bonds = universe();
    let prices = clean_prices(&generating, &bonds);
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::Svensson,
        FitWeights::InverseDuration,
    )
    .expect("converges");
    // A six-parameter fit to eight bonds generated from that very shape should
    // reproduce the prices, whatever route through parameter space it took —
    // the parameters themselves are only weakly identified with two humps.
    assert!(fit.residual < 1e-6, "residual {}", fit.residual);
    for row in &fit.rows {
        assert!(
            row.yield_misfit.abs() < 1e-6,
            "{}: {}",
            row.maturity,
            row.yield_misfit
        );
    }
}

// --- exponential splines --------------------------------------------------------

/// `DF(0) = 1` by construction — by normalisation, so it holds for *any*
/// coefficients rather than only fitted ones.
#[test]
fn the_splines_discount_at_zero_is_exactly_one() {
    for betas in [
        vec![1.0],
        vec![0.6, 0.3, 0.1],
        vec![2.5, -1.0, 0.7, -0.2],
        vec![-3.0, 4.0],
    ] {
        let c = ExponentialSplines::new(reference(), &betas, 0.15).expect("well formed");
        let df: f64 = c.view::<f64>().discount(reference()).expect("prices");
        assert_eq!(df, 1.0, "betas {betas:?}");
    }
}

/// Degenerate inputs the normalisation cannot survive are refused rather than
/// producing a curve that divides by zero.
#[test]
fn degenerate_splines_inputs_are_refused() {
    assert!(
        ExponentialSplines::new(reference(), &[], 0.1).is_err(),
        "empty basis"
    );
    assert!(
        ExponentialSplines::new(reference(), &[1.0], 0.0).is_err(),
        "zero decay"
    );
    assert!(
        ExponentialSplines::new(reference(), &[1.0, -1.0], 0.1).is_err(),
        "coefficients sum to zero"
    );
}

/// A single basis function is a plain exponential discount curve — the
/// degeneracy that says the basis is what it claims to be.
#[test]
fn one_basis_function_is_a_plain_exponential() {
    let c = ExponentialSplines::new(reference(), &[1.0], 0.03).expect("well formed");
    let view = c.view::<f64>();
    for date in [d(2029, 1, 2), d(2041, 1, 2)] {
        let df: f64 = view.discount(date).expect("prices");
        assert!((df - (-0.03 * tau(date)).exp()).abs() < 1e-12);
    }
}

/// A larger universe, for a fit with more parameters than the small one can
/// determine.
fn wide_universe() -> Vec<FixedRateBond> {
    (1..=24)
        .map(|years| {
            FixedRateBond::bullet(
                "USD".parse().expect("a currency"),
                reference(),
                d(2026 + years, 1, 2),
                0.030 + 0.0006 * f64::from(years),
                Frequency::SemiAnnual,
                DayCountFraction::Thirty360,
                100.0,
            )
            .expect("well formed")
        })
        .collect()
}

/// **The blocking path.** A form wider than one seeding block is fitted, and
/// every parameter must have a Jacobian column — one silently missing would
/// converge somewhere else entirely, and this is the only test that would
/// notice.
#[test]
fn a_fit_wider_than_one_seeding_block_recovers_its_curve() {
    // Ten coefficients plus a decay is eleven parameters, over a seeding width
    // of eight: two blocks.
    let betas: Vec<f64> = (0..10).map(|k| 0.7_f64.powi(k)).collect();
    let truth = ExponentialSplines::new(reference(), &betas, 0.09).expect("well formed");
    assert!(
        truth.parameters().len() > 8,
        "the fixture must span more than one block, or this tests nothing"
    );

    let generating = Curve::ExponentialSplines(truth);
    let bonds = wide_universe();
    assert!(
        bonds.len() > 11,
        "and the universe must determine eleven parameters"
    );
    let prices = clean_prices(&generating, &bonds);
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::ExponentialSplines { basis: 10 },
        FitWeights::Equal,
    )
    .expect("a two-block fit converges");

    // The prices come back. The coefficients themselves are not identified —
    // a normalised exponential basis has many equivalent parameterisations —
    // so the curve is what is checked, which is what a fit is for.
    assert!(fit.residual < 1e-4, "residual {}", fit.residual);
    for row in &fit.rows {
        assert!(
            row.yield_misfit.abs() < 1e-5,
            "{}: misfit {}",
            row.maturity,
            row.yield_misfit
        );
    }
}

/// A universe too small for the form is refused rather than fitted arbitrarily.
#[test]
fn a_wide_form_over_a_small_universe_is_refused() {
    let bonds = universe();
    let quotes: Vec<(FixedRateBond, f64)> = bonds.iter().cloned().map(|b| (b, 99.0)).collect();
    match fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::ExponentialSplines { basis: 10 },
        FitWeights::Equal,
    ) {
        Err(FitError::Underdetermined { bonds, parameters }) => {
            assert_eq!((bonds, parameters), (8, 11));
        }
        other => panic!("expected an underdetermined refusal, got {other:?}"),
    }
}

/// A splines fit that is a discount curve is returned unmodified.
#[test]
fn a_valid_splines_fit_is_returned() {
    let truth = ExponentialSplines::new(reference(), &[1.0, 0.4, 0.15], 0.08).expect("well formed");
    let generating = Curve::ExponentialSplines(truth);
    let bonds = universe();
    let prices = clean_prices(&generating, &bonds);
    let quotes: Vec<(FixedRateBond, f64)> =
        bonds.iter().cloned().zip(prices.iter().copied()).collect();

    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::ExponentialSplines { basis: 3 },
        FitWeights::Equal,
    )
    .expect("a well-posed splines fit converges");
    assert!(matches!(fit.curve, Curve::ExponentialSplines(_)));
    assert_eq!(fit.rows.len(), bonds.len());
    // Its discount factors really are a discount curve.
    let view = fit.curve.view::<f64>();
    let mut previous = 1.0;
    for years in 1..=30 {
        let date = d(2026 + years, 1, 2);
        let df: f64 = view.discount(date).expect("prices");
        assert!(df > 0.0 && df <= previous, "at {date}: {df}");
        previous = df;
    }
}

/// The validity guard sees a curve that stops decreasing — checked across the
/// horizon, not only at the fitted points.
#[test]
fn the_validity_guard_catches_a_rising_curve() {
    // Coefficients whose normalised combination turns upward: a large negative
    // fast-decaying term leaves the sum rising once it dies away.
    let bad = ExponentialSplines::new(reference(), &[-1.0, 3.0], 0.5).expect("well formed");
    let horizon = d(2046, 1, 2);
    match bad.validity(horizon) {
        Err(at) => assert!(at > reference() && at <= horizon, "flagged at {at}"),
        Ok(()) => panic!("this shape is not a discount curve; the guard missed it"),
    }

    // And a well-behaved one passes.
    let good = ExponentialSplines::new(reference(), &[1.0, 0.3], 0.05).expect("well formed");
    assert!(good.validity(horizon).is_ok());
}

// --- a real universe ---------------------------------------------------------------

/// Sixty-five government bonds
/// — issue, maturity, coupon in percent, clean price — valued on
/// 2021-09-21. A real universe, where the fixtures above are generated ones:
/// its minimum is not zero, and an ill-conditioned form reaches it slowly.
fn real_universe() -> Vec<(FixedRateBond, f64)> {
    let target = helixrs::statics::calendars::center("TARGET");
    [
        (d(2012, 9, 1), d(2049, 9, 1), 3.85, 150.41),
        (d(2018, 9, 1), d(2036, 9, 1), 2.25, 115.27),
        (d(2006, 9, 15), d(2041, 9, 15), 2.97, 160.42),
        (d(2017, 9, 1), d(2024, 9, 1), 3.75, 111.75),
        (d(2017, 11, 1), d(2022, 11, 1), 5.5, 106.91),
        (d(2008, 12, 1), d(2025, 12, 1), 2.0, 109.07),
        (d(2020, 6, 1), d(2027, 6, 1), 2.2, 111.63),
        (d(2018, 8, 1), d(2034, 8, 1), 5.0, 149.45),
        (d(2012, 9, 1), d(2046, 9, 1), 3.25, 135.1),
        (d(2015, 9, 1), d(2040, 9, 1), 5.0, 162.3),
        (d(2017, 2, 1), d(2037, 2, 1), 4.0, 140.85),
        (d(2021, 3, 1), d(2030, 3, 1), 3.5, 125.21),
        (d(2018, 3, 1), d(2040, 3, 1), 3.1, 128.9),
        (d(2008, 3, 1), d(2025, 3, 1), 5.0, 118.43),
        (d(2010, 3, 1), d(2047, 3, 1), 2.7, 123.23),
        (d(2020, 6, 1), d(2026, 6, 1), 1.6, 107.96),
        (d(2021, 8, 1), d(2023, 8, 1), 4.75, 109.65),
        (d(2021, 5, 15), d(2025, 5, 15), 1.45, 106.09),
        (d(2010, 12, 1), d(2028, 12, 1), 2.8, 117.3),
        (d(2013, 7, 15), d(2026, 7, 15), 2.1, 109.93),
        (d(2013, 3, 1), d(2048, 3, 1), 3.45, 140.06),
        (d(2015, 9, 15), d(2024, 9, 15), 2.53, 113.2),
        (d(2009, 11, 1), d(2026, 11, 1), 7.25, 137.49),
        (d(2016, 4, 1), d(2030, 4, 1), 1.35, 107.11),
        (d(2018, 9, 1), d(2044, 9, 1), 4.75, 163.84),
        (d(2021, 5, 15), d(2028, 5, 15), 1.39, 117.72),
        (d(2017, 7, 1), d(2024, 7, 1), 1.75, 105.96),
        (d(2012, 9, 15), d(2032, 9, 15), 1.33, 123.95),
        (d(2021, 3, 1), d(2032, 3, 1), 1.65, 109.41),
        (d(2020, 3, 1), d(2024, 3, 1), 4.5, 112.1),
        (d(2016, 9, 15), d(2026, 9, 15), 3.52, 124.85),
        (d(2018, 11, 1), d(2023, 11, 1), 9.0, 120.68),
        (d(2016, 2, 1), d(2028, 2, 1), 2.0, 111.43),
        (d(2017, 8, 1), d(2029, 8, 1), 3.0, 119.77),
        (d(2018, 5, 1), d(2031, 5, 1), 6.0, 151.21),
        (d(2017, 9, 15), d(2023, 9, 15), 3.18, 109.61),
        (d(2008, 11, 15), d(2024, 11, 15), 1.45, 105.51),
        (d(2013, 9, 15), d(2035, 9, 15), 3.01, 143.25),
        (d(2005, 11, 1), d(2027, 11, 1), 6.5, 138.74),
        (d(2009, 8, 1), d(2027, 8, 1), 2.05, 111.12),
        (d(2009, 10, 1), d(2023, 10, 1), 2.45, 106.02),
        (d(2019, 9, 1), d(2028, 9, 1), 4.75, 130.95),
        (d(2009, 12, 1), d(2026, 12, 1), 1.25, 106.28),
        (d(2014, 9, 1), d(2038, 9, 1), 2.95, 125.9),
        (d(2006, 6, 1), d(2025, 6, 1), 1.5, 105.91),
        (d(2009, 3, 1), d(2026, 3, 1), 4.5, 120.27),
        (d(2020, 9, 1), d(2033, 9, 1), 2.45, 117.91),
        (d(2007, 8, 1), d(2039, 8, 1), 5.0, 160.49),
        (d(2016, 9, 15), d(2022, 9, 15), 1.45, 102.15),
        (d(2017, 5, 15), d(2024, 5, 15), 1.85, 106.18),
        (d(2008, 12, 1), d(2024, 12, 1), 2.5, 109.19),
        (d(2009, 11, 1), d(2029, 11, 1), 5.25, 138.98),
        (d(2012, 3, 1), d(2035, 3, 1), 3.35, 129.69),
        (d(2012, 5, 1), d(2023, 5, 1), 4.5, 108.22),
        (d(2016, 11, 15), d(2025, 11, 15), 2.5, 110.5),
        (d(2017, 2, 1), d(2033, 2, 1), 5.75, 154.11),
        (d(2016, 3, 1), d(2067, 3, 1), 2.8, 122.41),
        (d(2007, 9, 1), d(2050, 9, 1), 2.45, 117.71),
        (d(2021, 3, 1), d(2036, 3, 1), 1.45, 103.93),
        (d(2012, 7, 1), d(2025, 7, 1), 1.85, 107.46),
        (d(2012, 12, 1), d(2030, 12, 1), 1.65, 109.51),
        (d(2007, 3, 1), d(2041, 3, 1), 1.8, 106.42),
        (d(2007, 9, 1), d(2051, 9, 1), 1.7, 98.715),
        (d(2020, 4, 30), d(2045, 4, 30), 1.5, 97.746),
        (d(2020, 3, 1), d(2072, 3, 1), 2.15, 101.04),
    ]
    .into_iter()
    .map(|(issue, maturity, coupon, clean): (Date, Date, f64, f64)| {
        let bond = FixedRateBond::bullet(
            "EUR".parse().expect("a currency"),
            issue,
            maturity,
            coupon / 100.0,
            Frequency::Annual,
            DayCountFraction::Act360,
            100.0,
        )
        .expect("well formed")
        .with_payment_calendar(
            target.clone(),
            helixrs::statics::conventions::BusinessDayConvention::ModifiedFollowing,
        );
        (bond, clean)
    })
    .collect()
}

/// A fit that has stopped improving is converged, not failed.
///
/// Nine exponential-spline functions on the real universe creep along a
/// curved valley: every accepted step improved by more than the relative
/// residual test, so on that test alone the solve runs to its 200-step cap
/// and reports that it has not converged. The first-order test — the
/// residual orthogonal to every Jacobian column — stops it at step 15, and what it has then reached is not
/// a discount curve, which is the refusal it earns and the one the uncapped
/// solve reaches too. Nelson-Siegel and Svensson stop on the same test, at
/// residuals that agree with the relative test's to 1e-7.
#[test]
fn a_fit_that_has_stopped_improving_is_converged() {
    let quotes = real_universe();
    let today = d(2021, 9, 21);
    for (form, level) in [
        (FittedForm::NelsonSiegel, 3.995_533),
        (FittedForm::Svensson, 3.984_935),
    ] {
        let fit = fit_bond_curve(today, &quotes, form.clone(), FitWeights::InverseDuration)
            .unwrap_or_else(|e| panic!("{form:?} converges: {e:?}"));
        assert!(
            (fit.residual - level).abs() < 1e-6,
            "{form:?}: residual {}",
            fit.residual
        );
        assert!(fit.iterations < 20, "{form:?}: {} steps", fit.iterations);
    }
    match fit_bond_curve(
        today,
        &quotes,
        FittedForm::ExponentialSplines { basis: 9 },
        FitWeights::InverseDuration,
    ) {
        Err(FitError::Invalid { basis: 9, .. }) => {}
        other => panic!("nine splines are not a discount curve here, got {other:?}"),
    }
}

/// The knot vector the constrained fit runs on, in years.
const FIT_KNOTS: [f64; 11] = [
    -30.0, -20.0, 0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 40.0, 50.0,
];

#[test]
fn a_cubic_b_spline_curve_is_one_at_the_origin() {
    use helixrs::curves::parametric::CubicBSplines;
    let c = CubicBSplines::new(reference(), &FIT_KNOTS, &[0.7, 1.3, 0.9, 0.4, 0.2, 0.1])
        .expect("well formed");
    let curve = Curve::CubicBSplines(c);
    let view = curve.view::<f64>();
    assert!((view.discount(reference()).expect("df") - 1.0).abs() < 1e-14);
    // Eleven knots, seven basis functions, one pinned: six free, as the
    // constrained fit has.
    assert_eq!(
        FittedForm::CubicBSplines {
            knots: FIT_KNOTS.to_vec()
        }
        .width(),
        6
    );
    assert!(CubicBSplines::new(reference(), &FIT_KNOTS[..7], &[1.0; 2]).is_err());
    assert!(CubicBSplines::new(reference(), &FIT_KNOTS, &[1.0; 5]).is_err());
}

#[test]
fn a_cubic_b_spline_fit_tracks_a_smooth_curve() {
    let truth = NelsonSiegel::new(reference(), 0.042, -0.015, 0.020, 2.3).expect("well formed");
    // A bond a year to thirty years: the long end determined, as a fitted
    // universe needs it to be for a basis this local.
    let bonds: Vec<FixedRateBond> = (1..=30)
        .map(|years| {
            FixedRateBond::bullet(
                "USD".parse().expect("a currency"),
                reference(),
                d(2026 + years, 1, 2),
                0.04,
                Frequency::SemiAnnual,
                DayCountFraction::Thirty360,
                100.0,
            )
            .expect("well formed")
        })
        .collect();
    let prices = clean_prices(&Curve::NelsonSiegel(truth), &bonds);
    let quotes: Vec<(FixedRateBond, f64)> = bonds.into_iter().zip(prices).collect();
    let fit = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::CubicBSplines {
            knots: FIT_KNOTS.to_vec(),
        },
        FitWeights::InverseDuration,
    )
    .expect("the fit converges and is a discount curve");
    assert!(matches!(fit.curve, Curve::CubicBSplines(_)));
    // The prices are linear in the coefficients, so the fit is the weighted
    // linear least-squares solution, solved independently.
    let expected = [1.3462, 0.6743, 0.5019, 0.4387, 0.3313, 0.2819];
    for (got, want) in fit.curve.parameters().iter().zip(expected) {
        assert!((got - want).abs() < 1e-3, "{:?}", fit.curve.parameters());
    }
    for row in &fit.rows {
        assert!(
            // One cubic piece over the first five years: these knots
            // miss the short end's curvature by up to 35bp.
            row.yield_misfit.abs() < 4e-3,
            "{}: misfit {}",
            row.maturity,
            row.yield_misfit
        );
    }
}

#[test]
fn a_cubic_b_spline_fit_that_turns_up_is_refused() {
    // Eight bonds, three of them past fifteen years, leave the long end free
    // to swing: the fit is not a discount curve, and says where.
    let truth = NelsonSiegel::new(reference(), 0.042, -0.015, 0.020, 2.3).expect("well formed");
    let bonds = universe();
    let prices = clean_prices(&Curve::NelsonSiegel(truth), &bonds);
    let quotes: Vec<(FixedRateBond, f64)> = bonds.into_iter().zip(prices).collect();
    let err = fit_bond_curve(
        reference(),
        &quotes,
        FittedForm::CubicBSplines {
            knots: FIT_KNOTS.to_vec(),
        },
        FitWeights::InverseDuration,
    )
    .unwrap_err();
    assert!(matches!(err, FitError::InvalidKnots { .. }), "{err:?}");
}

/// A finite decay outside its range is refused as out of range; only a NaN or
/// infinite parameter is called not finite.
#[test]
fn a_refused_parameter_is_named_for_what_is_wrong_with_it() {
    let out_of_range = NelsonSiegel::new(reference(), 0.03, 0.0, 0.0, 45.0).unwrap_err();
    assert_eq!(
        out_of_range.to_string(),
        "malformed curve: the Nelson-Siegel decay must lie strictly inside 0.05 … 30 years"
    );
    let not_finite = NelsonSiegel::new(reference(), f64::NAN, 0.0, 0.0, 2.0).unwrap_err();
    assert_eq!(
        not_finite.to_string(),
        "the Nelson-Siegel level is not a finite number"
    );
}
