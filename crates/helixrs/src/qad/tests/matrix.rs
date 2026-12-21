use super::close;
use crate::qad::*;
use std::cell::Cell;

struct Example;
impl Evaluator for Example {
    fn evaluate<R: Real<Value = f64> + Copy>(&self, x: &[R]) -> Vec<R> {
        let p = x[0] * x[1];
        vec![p, 7.0.into(), p]
    }
}
#[test]
fn jacobians_keep_every_axis() {
    for n in [2, 8, 9, 17, 33] {
        let mut x = vec![0.; n];
        x[0] = 2.;
        x[1] = 3.;
        let expected = jacobian_forward(&x, 3, |x| Example.evaluate(x)).unwrap();
        assert_eq!(
            expected,
            jacobian_reverse(&x, 3, |x| Example.evaluate(x)).unwrap()
        );
        assert_eq!(expected, jacobian(&x, 3, &Example).unwrap());
        let (y, m) = expected;
        assert_eq!(y, [6., 7., 6.]);
        assert_eq!(m.shape(), (3, n));
        for (i, row) in m.entries().chunks(n).enumerate() {
            assert_eq!(row[..2], if i == 1 { [0., 0.] } else { [3., 2.] });
            assert!(row[2..].iter().all(|x| *x == 0.));
        }
    }
    for n in [1, 8, 9, 17] {
        let x = vec![2.; n];
        let (_, m) = jacobian_forward(&x, 1, |x| vec![Real::inner_product(x, x)]).unwrap();
        assert_eq!(m.entries(), vec![4.; n]);
    }
    assert_eq!(
        jacobian_reverse(&[2., 3., 4.], 1, |x| vec![x[0]])
            .unwrap()
            .1
            .entries(),
        [1., 0., 0.]
    );
    assert_eq!(
        jacobian_forward(&[], 1, |_| vec![1.0.into()])
            .unwrap()
            .1
            .shape(),
        (1, 0)
    );
    assert_eq!(
        jacobian_reverse(&[1.], 0, |_| vec![]).unwrap().1.shape(),
        (0, 1)
    );
}
#[test]
fn directional_and_reverse_products_are_dual() {
    let x = [2., 3.];
    let v = [1., -2.];
    let w = [2., 3.];
    let (_, jv) = directional_derivative(&x, &v, |x| vec![x[0] * x[1], x[0] + x[1]]).unwrap();
    let (_, jt) = pullback(&x, 2, &w, |x| vec![x[0] * x[1], x[0] + x[1]]).unwrap();
    assert_eq!(jv, [-1., -1.]);
    assert_eq!(jt, [9., 7.]);
    assert_eq!(f64::inner_product(&jv, &w), f64::inner_product(&v, &jt));
    assert_eq!(
        pullback(&x, 2, &w, |x| vec![x[0], x[0]]).unwrap().1,
        [5., 0.]
    );
}
#[test]
fn invalid_shapes_and_busy_tape() {
    let called = Cell::new(false);
    assert!(
        jacobian_forward(&[0.; 9], 1, |_| if called.replace(true) {
            vec![]
        } else {
            vec![1.0.into()]
        })
        .is_err()
    );
    assert_eq!(
        jacobian_reverse(&[0.; 2], usize::MAX, |_| unreachable!()),
        Err(DerivativeError::Capacity)
    );
    assert!(pullback(&[], 1, &[], |_| unreachable!()).is_err());
    assert!(directional_derivative(&[0.], &[], |_| unreachable!()).is_err());
    assert!(hessian_vector_product(&[0.], &[], |_| unreachable!()).is_err());
    assert!(jacobian_reverse(&[], 1, |_| vec![]).is_err());
    let mut t = Tape::empty();
    let _rec = t.record();
    let a = Adjoint::independent(2., &mut t);
    assert_eq!(
        jacobian_reverse(&[], 1, |_| unreachable!()),
        Err(DerivativeError::Occupied)
    );
    assert!(matches!(
        hessian(&[], |_| unreachable!()),
        Err(DerivativeError::Occupied)
    ));
    assert_eq!(
        pullback(&[2.], 1, &[1.], |_| unreachable!()),
        Err(DerivativeError::Occupied)
    );
    assert!(jacobian(&[1.; 33], 3, &Example).is_ok());
    (a * a).set_adjoint(&mut t, 1.);
    t.sweep();
    assert_eq!(a.adjoint(&t), 4.);
}
#[test]
fn curvature_columns_and_product() {
    let calls = Cell::new(0);
    let f = |x: &[SecondOrder]| {
        calls.set(calls.get() + 1);
        x[0] * x[0] * x[1] + x[1].raise_integer(3)
    };
    let p = hessian_vector_product(&[2., 3.], &[1., -2.], f).unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(p.value, 39.);
    assert_eq!(p.gradient, [12., 31.]);
    assert_eq!(p.second, [-2., -32.]);
    assert_eq!(
        hessian(&[2., 3.], f).unwrap().second.entries(),
        [6., 4., 4., 18.]
    );
    assert_eq!(
        hessian_vector_product(&[0.], &[3.], |x| x[0] * x[0])
            .unwrap()
            .second,
        [6.]
    );
    assert_eq!(hessian(&[], |_| 5.0.into()).unwrap().second.shape(), (0, 0));
    assert_eq!(
        hessian(&[2., 3.], |_| 5.0.into()).unwrap().second.entries(),
        [0.; 4]
    );
    // At x=0 the intermediate adjoint of u=x+1 has zero value but nonzero derivative.
    assert_eq!(
        hessian(&[0.], |x| {
            let u = x[0] + 1. - 1.;
            u * u
        })
        .unwrap()
        .second
        .entries(),
        [2.]
    );
}
fn smooth<R: Real<Value = f64> + Copy>(x: &[R]) -> R {
    let (a, b) = (x[0], x[1]);
    let v = [
        a.raise_to(b),
        a.exponential() / b,
        a.normal_cdf(),
        b.raise_to(2.0.into()),
        a.ln(),
    ];
    R::weighted_inner_product(&[1., -1., 2., 0.5, 1.], &v, &v)
        + R::exponential_interpolate(a, b, 0.25)
        + a.max(&b)
        - a.min(&b)
}
#[test]
fn nested_matches_independent_differences() {
    let x = [1.2, 0.8];
    let d = [1., -2.];
    let result = hessian_vector_product(&x, &d, smooth).unwrap();
    let direct = smooth(&[
        SecondOrderForward::with_derivatives(x[0], 1., 0.),
        SecondOrderForward::with_derivatives(x[1], -2., 0.),
    ]);
    close("value", result.value, direct.value(), 1e-12);
    close(
        "curvature",
        f64::inner_product(&d, &result.second),
        direct.second_derivative(),
        1e-11,
    );
    let grad = |h: f64| gradient_reverse(&[x[0] + h, x[1] - 2. * h], smooth).1;
    let (up, down) = (grad(1e-5), grad(-1e-5));
    for i in 0..2 {
        close("gradient", result.gradient[i], grad(0.)[i], 1e-12);
        close("product", result.second[i], (up[i] - down[i]) / 2e-5, 1e-7);
    }
}
