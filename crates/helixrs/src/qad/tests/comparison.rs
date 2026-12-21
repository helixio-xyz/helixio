use crate::qad::{
    Adjoint, FirstOrderForward, MultiDirectionForward, Real, SecondOrderForward, Tape,
};

fn check<A: std::fmt::Debug + PartialOrd<B>, B: std::fmt::Debug>(a: A, b: B, x: f64, y: f64) {
    assert_eq!(a.partial_cmp(&b), x.partial_cmp(&y));
    assert_eq!(a == b, x == y);
    assert_eq!(
        (a < b, a > b, a <= b, a >= b),
        (x < y, x > y, x <= y, x >= y)
    );
}
#[test]
fn ordering_depends_only_on_primals() {
    let values = [f64::NEG_INFINITY, -2., -0., 0., 1., f64::INFINITY, f64::NAN];
    let mut tape = Tape::<f64>::empty();
    let _guard = tape.record();
    for x in values {
        for y in values {
            let a = FirstOrderForward::with_derivative(x, 1.);
            check(a, FirstOrderForward::with_derivative(y, -1.), x, y);
            check(a, y, x, y);
            check(
                SecondOrderForward::with_derivatives(x, 1., 3.),
                SecondOrderForward::with_derivatives(y, 0., 0.),
                x,
                y,
            );
            check(
                MultiDirectionForward::with_derivatives(x, [1., 0.]),
                MultiDirectionForward::with_derivatives(y, [0., 1.]),
                x,
                y,
            );
            let u = Adjoint::independent(x, &mut tape);
            let v = Adjoint::independent(y, &mut tape);
            let counts = (tape.statement_count(), tape.variable_count());
            check(u, v, x, y);
            check(u, y, x, y);
            assert_eq!(counts, (tape.statement_count(), tape.variable_count()));
            for z in values {
                let b = FirstOrderForward::constant(y);
                let c = FirstOrderForward::constant(z);
                if a <= b && b <= c {
                    assert!(a <= c);
                }
            }
        }
    }
}
#[test]
fn comparisons_keep_edges() {
    let (p, d) = crate::qad::gradient_reverse(&[2., 3.], |v| {
        assert!(v[0] < v[1]);
        v[0] * v[1]
    });
    assert_eq!((p, d), (6., vec![3., 2.]));
}

fn identities<R: Real<Value = f64> + Copy>(v: &[R]) -> [R; 3] {
    [
        v[0].ln() / 2.,
        (v[1] * -2.).exponential(),
        R::exponential_interpolate(v[2], v[3], 0.25),
    ]
}
#[test]
fn smooth_identities_keep_their_dependence() {
    let x = [1., 0., 0., 0.];
    let expected = [[0.5, 0., 0., 0.], [0., -2., 0., 0.], [0., 0., 0.75, 0.25]];
    let directions =
        std::array::from_fn::<_, 4, _>(|j| MultiDirectionForward::<f64, 4>::variable(x[j], j));
    for (i, row) in expected.iter().enumerate() {
        let (value, g) = crate::qad::gradient_reverse(&x, |v| identities(v)[i]);
        assert_eq!(value, identities(&x)[i]);
        assert_eq!(g, *row);
        assert_eq!(identities(&directions)[i].first_derivatives(), row);
        for j in 0..4 {
            let seeds = std::array::from_fn::<_, 4, _>(|k| {
                FirstOrderForward::with_derivative(x[k], f64::from(k == j))
            });
            let second = std::array::from_fn::<_, 4, _>(|k| {
                SecondOrderForward::with_derivatives(x[k], f64::from(k == j), 0.)
            });
            assert_eq!(identities(&seeds)[i].first_derivative(), row[j]);
            assert_eq!(identities(&second)[i].first_derivative(), row[j]);
        }
    }
}
