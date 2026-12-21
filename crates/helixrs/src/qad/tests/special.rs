//! The special functions against reference values.

use super::close;
use crate::qad::special::{erf, erfc, normal_cdf, normal_quantile};

#[test]
fn the_error_function_reproduces_its_reference_values() {
    for (x, reference) in [
        (0.0, 0.0),
        (0.5, 0.520_499_877_813_046_5),
        (1.0, 0.842_700_792_949_714_9),
        (2.0, 0.995_322_265_018_952_7),
        (3.5, 0.999_999_256_901_627_7),
    ] {
        close(&format!("erf({x})"), erf(x), reference, 1e-15);
        close(&format!("erf(-{x})"), erf(-x), -reference, 1e-15);
    }
    assert_eq!(erf(7.0), 1.0);
    assert!(erf(f64::NAN).is_nan());
}

/// The complement keeps its digits where it is small: relative accuracy, not
/// absolute, is the claim, and it holds out to where the tail underflows.
#[test]
fn the_complementary_error_function_keeps_its_tail() {
    for (x, reference) in [
        (0.5, 0.479_500_122_186_953_5),
        (1.0, 0.157_299_207_050_285_13),
        (2.0, 4.677_734_981_047_266e-3),
        (3.0, 2.209_049_699_858_544e-5),
        (5.0, 1.537_459_794_428_035e-12),
        (10.0, 2.088_487_583_762_545e-45),
    ] {
        let got = erfc(x);
        assert!(
            ((got - reference) / reference).abs() < 1e-13,
            "erfc({x}): {got} against {reference}"
        );
        close(&format!("erfc(-{x})"), erfc(-x), 2.0 - reference, 1e-15);
    }
    assert_eq!(erfc(0.0), 1.0);
    assert_eq!(erfc(-7.0), 2.0);
    assert_eq!(erfc(30.0), 0.0);
    assert!(erfc(f64::NAN).is_nan());
    // And erf is still the complement of it where both are read.
    for x in [1.3, 2.0, 4.0] {
        close(
            &format!("erf({x}) + erfc({x})"),
            erf(x) + erfc(x),
            1.0,
            1e-15,
        );
    }
}

#[test]
fn the_normal_distribution_reproduces_its_reference_values() {
    assert_eq!(normal_cdf(0.0), 0.5);
    close("Φ(1)", normal_cdf(1.0), 0.841_344_746_068_542_9, 1e-15);
    close("Φ(1.96)", normal_cdf(1.96), 0.975_002_104_851_779_5, 1e-15);
    close(
        "Φ(-1.96)",
        normal_cdf(-1.96),
        0.024_997_895_148_220_435,
        1e-15,
    );
}

/// The lower tail keeps its digits: relative accuracy out to where the
/// probability underflows, where `1 + erf` had none left by eight.
#[test]
fn the_normal_distribution_keeps_its_lower_tail() {
    for (x, reference) in [
        (-3.0, 1.349_898_031_630_094_5e-3),
        (-5.0, 2.866_515_718_791_939e-7),
        (-8.0, 6.220_960_574_271_785e-16),
        (-10.0, 7.619_853_024_160_527e-24),
        (-20.0, 2.753_624_118_606_233_7e-89),
    ] {
        let got = normal_cdf(x);
        assert!(
            ((got - reference) / reference).abs() < 1e-12,
            "Φ({x}): {got} against {reference}"
        );
    }
    assert_eq!(normal_cdf(-40.0), 0.0);
    assert_eq!(normal_cdf(40.0), 1.0);
    // The two branches meet without a step where they change over.
    let seam = -1.25 * std::f64::consts::SQRT_2;
    let (below, above) = (normal_cdf(seam - 1e-12), normal_cdf(seam + 1e-12));
    assert!(below <= above && above - below < 1e-12, "{below} {above}");
}

/// The quantile is the rational fit polished by one Halley step, so it
/// inverts the distribution to the double's resolution.
#[test]
fn the_normal_quantile_inverts_the_distribution() {
    close("Φ⁻¹(0.5)", normal_quantile(0.5), 0.0, 1e-15);
    close(
        "Φ⁻¹(0.975)",
        normal_quantile(0.975),
        1.959_963_984_540_054,
        1e-14,
    );
    close(
        "Φ⁻¹(0.001)",
        normal_quantile(0.001),
        -3.090_232_306_167_813,
        1e-14,
    );
    for p in [1e-9, 0.001, 0.02, 0.3, 0.5, 0.7, 0.98, 0.999] {
        let back = normal_cdf(normal_quantile(p));
        assert!(((back - p) / p).abs() < 1e-13, "Φ(Φ⁻¹({p})) = {back}");
    }
}

#[test]
fn a_probability_at_or_past_the_ends_is_a_limit_not_a_panic() {
    assert_eq!(normal_quantile(0.0), f64::NEG_INFINITY);
    assert_eq!(normal_quantile(1.0), f64::INFINITY);
    for outside in [-0.1, 1.5, f64::NAN, f64::INFINITY] {
        assert!(normal_quantile(outside).is_nan(), "{outside}");
    }
}
