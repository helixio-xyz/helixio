//! The differentiation modes are helixrs's own exports.

use helixrs::Scalar;
use helixrs::qad::{
    Adjoint, FirstOrderForward, MultiDirectionForward, Real, Recording, SecondOrderForward, Tape,
};

/// A body generic over the crate's own re-exported bound prices in every
/// mode the crate routes, and the re-exported types satisfy `Scalar`, so a
/// caller can write a mode-generic function naming nothing but helixrs.
#[test]
fn the_modes_are_reachable_through_the_crate() {
    fn doubled<R: Real>(x: R) -> R {
        x.clone() + x
    }
    fn admits<R: Scalar>() {}

    let first_order = doubled(FirstOrderForward::<f64>::from(1.5));
    assert_eq!(first_order.value(), 3.0);
    let second_order = doubled(SecondOrderForward::<f64>::from(2.0));
    assert_eq!(second_order.value(), 4.0);
    // Eight directions is what both consumers run; the count is not part of the
    // export, only the type is.
    let multi_direction = doubled(MultiDirectionForward::<f64, 8>::from(1.5));
    assert_eq!(multi_direction.value(), 3.0);

    admits::<FirstOrderForward<f64>>();
    admits::<SecondOrderForward<f64>>();
    admits::<Adjoint<f64>>();
    admits::<MultiDirectionForward<f64, 8>>();

    // The tape types ride along: `Adjoint` is unusable without one, and naming
    // them here is what pins that they are exported.
    let _ = std::any::type_name::<Tape<f64>>();
    let _ = std::any::type_name::<Recording<f64>>();
}

#[test]
fn seeds_and_reductions() {
    let x = SecondOrderForward::with_derivatives(4., 3., 2.);
    assert_eq!(
        (x.value(), x.first_derivative(), x.second_derivative()),
        (4., 3., 2.)
    );
    assert_eq!(
        FirstOrderForward::with_derivative(0., 1.)
            .magnitude()
            .first_derivative(),
        1.
    );
    assert_eq!(FirstOrderForward::from(2_f64).first_derivative(), 0.);
    assert_eq!(
        MultiDirectionForward::with_derivatives(1_f64, [2., 3.]).first_derivatives(),
        &[2., 3.]
    );
    let mut tape = Tape::<f64>::empty();
    assert_eq!(tape.variable_count(), 0);
    let _guard = tape.record();
    let a = Adjoint::independent(2., &mut tape);
    let mut xs = [a, a, Adjoint::from(3.)];
    Adjoint::ensure_recorded_all(&mut xs, &mut tape);
    assert_eq!(tape.variable_count(), 2);
    let n = tape.statement_count();
    let y = Adjoint::accumulate(&xs);
    assert_eq!(tape.statement_count(), n + 1);
    assert_eq!(y.value(), 7.);
    assert_eq!(Adjoint::<f64>::accumulate(&[]).value(), 0.);
    let w = [1., 2., 3.];
    let z = Adjoint::weighted_inner_product(&w, &xs, &xs)
        + Adjoint::weighted_accumulate(&w, &xs)
        + Adjoint::inner_product(&xs, &xs);
    z.set_adjoint(&mut tape, 1.);
    tape.sweep();
    assert_eq!(a.adjoint(&tape), 23.);
    assert_eq!(xs[2].adjoint(&tape), 27.);
}

#[test]
fn forward_methods_are_available_to_downstream_callers() {
    use helixrs::qad::real::Primitive;

    let zero = 0.5_f64.normal_quantile_value();
    assert_eq!(zero, 0.0);
    let left = MultiDirectionForward::<f64, 2>::variable(zero, 1);
    let right = MultiDirectionForward::<f64, 2>::variable(zero, 0);
    let interpolated = Real::exponential_interpolate(left, right, 0.25);
    assert_eq!(interpolated.value(), 1.0);
    assert_eq!(interpolated.first_derivatives(), &[0.25, 0.75]);
}
