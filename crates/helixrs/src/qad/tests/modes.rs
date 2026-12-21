//! Every elementary in every mode, and the edge of a domain.

use super::close;
use crate::qad::{
    Adjoint, FirstOrderForward, MultiDirectionForward, Real, SecondOrderForward, gradient_reverse,
};

/// One elementary at one point, in every mode.
///
/// The value is the passive one to the bit. The first derivative is the same
/// number in the three forward modes and on the tape, and agrees with a
/// central difference of the passive value. The second derivative agrees with
/// a central difference of the first.
macro_rules! elementary {
    ($name:ident, $x:expr) => {{
        let x: f64 = $x;
        let what = stringify!($name);
        let passive = <f64 as Real>::$name(&x);

        let two = Real::$name(&SecondOrderForward::variable(x));
        assert_eq!(
            Real::value(&two).to_bits(),
            passive.to_bits(),
            "{what}: SecondOrderForward value"
        );
        let (d1, d2) = (two.first_derivative(), two.second_derivative());
        let nested =
            crate::qad::hessian_vector_product(&[x], &[1.], |v| Real::$name(&v[0])).unwrap();
        close(what, nested.gradient[0], d1, 1e-12);
        close(what, nested.second[0], d2, 1e-12);

        let one = Real::$name(&FirstOrderForward::with_derivative(x, 1.0));
        assert_eq!(
            Real::value(&one).to_bits(),
            passive.to_bits(),
            "{what}: FirstOrderForward value"
        );
        assert_eq!(
            one.first_derivative().to_bits(),
            d1.to_bits(),
            "{what}: FirstOrderForward against SecondOrderForward"
        );

        let directions = Real::$name(&MultiDirectionForward::<f64, 2>::with_derivatives(
            x,
            [1.0, 0.0],
        ));
        assert_eq!(
            directions.value.to_bits(),
            passive.to_bits(),
            "{what}: MultiDirectionForward value"
        );
        assert_eq!(
            directions.derivatives[0].to_bits(),
            d1.to_bits(),
            "{what}: MultiDirectionForward direction"
        );
        assert_eq!(
            directions.derivatives[1], 0.0,
            "{what}: an unseeded direction stays zero"
        );

        let (value, gradient) = gradient_reverse(&[x], |v: &[Adjoint<f64>]| Real::$name(&v[0]));
        assert_eq!(value.to_bits(), passive.to_bits(), "{what}: Adjoint value");
        assert_eq!(
            gradient[0].to_bits(),
            d1.to_bits(),
            "{what}: adjoint against SecondOrderForward"
        );

        let h = 1e-6;
        let bumped = (<f64 as Real>::$name(&(x + h)) - <f64 as Real>::$name(&(x - h))) / (2.0 * h);
        close(&format!("{what}: first derivative"), d1, bumped, 1e-6);
        let slope =
            |at: f64| Real::$name(&FirstOrderForward::with_derivative(at, 1.0)).first_derivative();
        let bumped = (slope(x + h) - slope(x - h)) / (2.0 * h);
        close(&format!("{what}: second derivative"), d2, bumped, 1e-6);
    }};
}

#[test]
fn every_elementary_agrees_across_modes_and_with_a_central_difference() {
    elementary!(sin, 0.3);
    elementary!(cos, 0.3);
    elementary!(tan, 0.3);
    elementary!(asin, 0.3);
    elementary!(acos, 0.3);
    elementary!(atan, 0.3);
    elementary!(sinh, 0.3);
    elementary!(cosh, 0.3);
    elementary!(tanh, 0.3);
    elementary!(asinh, 0.3);
    elementary!(acosh, 1.7);
    elementary!(atanh, 0.3);
    elementary!(exponential, 0.3);
    elementary!(exp2, 0.3);
    elementary!(ln, 1.7);
    elementary!(log2, 1.7);
    elementary!(log10, 1.7);
    elementary!(ln_1p, 0.3);
    elementary!(exp_m1, 0.3);
    elementary!(sqrt, 1.7);
    elementary!(cbrt, 1.7);
    elementary!(magnitude, -0.7);
    elementary!(erf, 0.3);
    elementary!(erfc, 0.3);
    elementary!(normal_cdf, 0.3);
    elementary!(normal_density, 0.3);
    elementary!(normal_quantile, 0.3);
}

/// A value that does not depend on the seeded input has a zero derivative
/// through an elementary whose own derivative is infinite there, in every
/// forward mode, as the reverse sweep already gives.
#[test]
fn a_constant_at_the_edge_of_a_domain_carries_a_zero_derivative_not_a_nan() {
    let zero = 0.0_f64;
    for (what, one, two, directions) in [
        (
            "sqrt",
            Real::sqrt(&FirstOrderForward::constant(zero)),
            Real::sqrt(&SecondOrderForward::constant(zero)),
            Real::sqrt(&MultiDirectionForward::<f64, 2>::constant(zero)),
        ),
        (
            "ln",
            Real::ln(&FirstOrderForward::constant(zero)),
            Real::ln(&SecondOrderForward::constant(zero)),
            Real::ln(&MultiDirectionForward::<f64, 2>::constant(zero)),
        ),
        (
            "cbrt",
            Real::cbrt(&FirstOrderForward::constant(zero)),
            Real::cbrt(&SecondOrderForward::constant(zero)),
            Real::cbrt(&MultiDirectionForward::<f64, 2>::constant(zero)),
        ),
        (
            "powf",
            Real::raise_to(
                &FirstOrderForward::constant(zero),
                FirstOrderForward::constant(0.5),
            ),
            Real::raise_to(
                &SecondOrderForward::constant(zero),
                SecondOrderForward::constant(0.5),
            ),
            Real::raise_to(
                &MultiDirectionForward::<f64, 2>::constant(zero),
                MultiDirectionForward::constant(0.5),
            ),
        ),
    ] {
        assert_eq!(one.first_derivative(), 0.0, "{what}: FirstOrderForward");
        assert_eq!(
            two.first_derivative(),
            0.0,
            "{what}: SecondOrderForward first"
        );
        assert_eq!(
            two.second_derivative(),
            0.0,
            "{what}: SecondOrderForward second"
        );
        assert_eq!(
            directions.derivatives,
            [0.0, 0.0],
            "{what}: MultiDirectionForward"
        );
    }
    let (_, gradient) = gradient_reverse(&[1.0], |v: &[Adjoint<f64>]| {
        v[0] + Real::sqrt(&Adjoint::constant(zero))
    });
    assert_eq!(gradient[0], 1.0, "the reverse sweep");
}

/// The rule is for a zero derivative only: a seeded input at the same point
/// still reports the infinite slope that is there.
#[test]
fn a_seeded_input_at_the_edge_of_a_domain_keeps_its_infinite_slope() {
    assert_eq!(
        Real::sqrt(&FirstOrderForward::with_derivative(0.0, 1.0)).first_derivative(),
        f64::INFINITY
    );
    assert_eq!(
        Real::sqrt(&SecondOrderForward::variable(0.0)).first_derivative(),
        f64::INFINITY
    );
    let directions = Real::sqrt(&MultiDirectionForward::<f64, 2>::with_derivatives(
        0.0,
        [1.0, 0.0],
    ));
    assert_eq!(directions.derivatives, [f64::INFINITY, 0.0]);
}

#[test]
fn affine_preserves_two_roundings_and_zero_curvature() {
    // The exact product is halfway between 1 and its predecessor.
    let eps = 2_f64.powi(-27);
    for (x, a, b, expected) in [
        (1. + eps, 1. - eps, -1., 0.0_f64),
        (0., 0.25, 1., 1.),
        (-0., 3., -0., -0.),
        (2., 0., 1., 1.),
    ] {
        let one = FirstOrderForward::with_derivative(x, 1.).affine(a, b);
        let two = SecondOrderForward::variable(x).affine(a, b);
        let directions = MultiDirectionForward::with_derivatives(x, [1., -2.]).affine(a, b);
        let (value, g) = gradient_reverse(&[x], |v| v[0].affine(a, b));
        let nested =
            crate::qad::hessian_vector_product(&[x], &[1.], |v| v[0].affine(a, b)).unwrap();
        for v in [
            x.affine(a, b),
            one.value(),
            two.value(),
            directions.value(),
            value,
            nested.value,
        ] {
            assert_eq!(v.to_bits(), expected.to_bits());
        }
        assert_eq!(directions.first_derivatives(), &[a, -2. * a]);
        assert_eq!(
            [
                one.first_derivative(),
                two.first_derivative(),
                g[0],
                nested.gradient[0]
            ],
            [a; 4]
        );
        assert_eq!((two.second_derivative(), nested.second[0]), (0., 0.));
    }
}
