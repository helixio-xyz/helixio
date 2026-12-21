//! One forward derivative per reverse edge. Only dense assembly repeats the recording.
use super::{
    Adjoint, FirstOrderForward, Real, Tape,
    matrix::{DerivativeError as Error, DerivativeMatrix, width},
    tape::{TapeData, carried},
};
use std::{
    fmt,
    ops::{Add, AddAssign, Div, Mul, Neg, Sub},
};
type J = FirstOrderForward<f64>;

/// Input to a scalar curvature closure. Construct passive values via From.
/// Use Real operations in the closure. Hessians assume twice differentiable expressions.
#[derive(Debug, Clone, Copy)]
pub struct SecondOrder {
    active: Adjoint<f64>,
    forward_value: J,
}
impl SecondOrder {
    fn constant(value: f64) -> Self {
        Self {
            active: Adjoint::constant(value),
            forward_value: J::constant(value),
        }
    }
    fn unary(self, value: f64, slope: f64, second: f64) -> Self {
        let dx = self.forward_value.first_derivative();
        let weight = J::with_derivative(slope, carried(second, dx));
        Self {
            active: TapeData::curved(value, [(self.active, weight)]),
            forward_value: J::with_derivative(value, carried(slope, dx)),
        }
    }
    fn binary(self, rhs: Self, forward_value: J, left: J, right: J) -> Self {
        Self {
            active: TapeData::curved(
                forward_value.value(),
                [(self.active, left), (rhs.active, right)],
            ),
            forward_value,
        }
    }
}
impl From<f64> for SecondOrder {
    fn from(x: f64) -> Self {
        Self::constant(x)
    }
}
impl From<i32> for SecondOrder {
    fn from(x: i32) -> Self {
        Self::constant(x.into())
    }
}
impl fmt::Display for SecondOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.forward_value.value().fmt(f)
    }
}
impl PartialEq for SecondOrder {
    fn eq(&self, rhs: &Self) -> bool {
        self.forward_value == rhs.forward_value
    }
}
impl PartialOrd for SecondOrder {
    fn partial_cmp(&self, rhs: &Self) -> Option<std::cmp::Ordering> {
        self.forward_value.partial_cmp(&rhs.forward_value)
    }
}
impl Neg for SecondOrder {
    type Output = Self;
    fn neg(self) -> Self {
        self.unary(-self.value(), -1., 0.)
    }
}
impl AddAssign for SecondOrder {
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}
macro_rules! arithmetic {
    ($op:ident,$method:ident,|$x:ident,$y:ident|$expr:expr) => {
        impl $op for SecondOrder {
            type Output = Self;
            fn $method(self, rhs: Self) -> Self {
                let ($x, $y) = (self.forward_value, rhs.forward_value);
                let (left, right) = $expr;
                self.binary(rhs, $x.$method($y), left, right)
            }
        }
        impl $op<f64> for SecondOrder {
            type Output = Self;
            fn $method(self, rhs: f64) -> Self {
                self.$method(Self::constant(rhs))
            }
        }
        impl $op<SecondOrder> for f64 {
            type Output = SecondOrder;
            fn $method(self, rhs: SecondOrder) -> SecondOrder {
                SecondOrder::constant(self).$method(rhs)
            }
        }
    };
}
arithmetic!(Add, add, |x, y| (J::constant(1.), J::constant(1.)));
arithmetic!(Sub, sub, |x, y| (J::constant(1.), J::constant(-1.)));
arithmetic!(Mul, mul, |x, y| (y, x));
arithmetic!(Div, div, |x, y| {
    let inv = 1.0_f64 / y;
    (inv, -(x / y) * inv)
});

macro_rules! curved_unary {
    ($name:ident,$doc:literal,$val:expr,$d1:expr,$d2:expr) => {
        fn $name(&self) -> Self {
            fn derivatives<T: super::real::Primitive>(x: T) -> (T, T, T) {
                let value = ($val)(x);
                let slope = ($d1)(x, value);
                (value, slope, ($d2)(x, value, slope))
            }
            let (value, d, dd) = derivatives(self.value());
            self.unary(value, d, dd)
        }
    };
}
impl Real for SecondOrder {
    type Value = f64;
    fn value(&self) -> f64 {
        self.forward_value.value()
    }
    fn additive_identity() -> Self {
        Self::constant(0.)
    }
    fn multiplicative_identity() -> Self {
        Self::constant(1.)
    }
    fn raise_integer(&self, n: i32) -> Self {
        let x = self.value();
        let power = |k: i32| {
            n.checked_sub(k)
                .map_or_else(|| x.powf(f64::from(n) - f64::from(k)), |p| x.powi(p))
        };
        let e = f64::from(n);
        self.unary(
            x.powi(n),
            if n == 0 { 0. } else { e * power(1) },
            if n == 0 || n == 1 {
                0.
            } else {
                e * (e - 1.) * power(2)
            },
        )
    }
    fn raise_to(&self, e: Self) -> Self {
        let x = self.value();
        let p = e.value();
        let value = x.powf(p);
        let dx = if p == 0. { 0. } else { p * x.powf(p - 1.) };
        let dxx = if p == 0. || p == 1. {
            0.
        } else {
            p * (p - 1.) * x.powf(p - 2.)
        };
        if !e.active.is_recorded() {
            return self.unary(value, dx, dxx);
        }
        let (dp, dxp, dpp) = if x == 0. && p > 1. {
            (0., 0., 0.)
        } else {
            let log = x.ln();
            (
                value * log,
                x.powf(p - 1.) * (1. + p * log),
                value * log * log,
            )
        };
        let (u, v) = (
            self.forward_value.first_derivative(),
            e.forward_value.first_derivative(),
        );
        self.binary(
            e,
            J::with_derivative(value, carried(dx, u) + carried(dp, v)),
            J::with_derivative(dx, carried(dxx, u) + carried(dxp, v)),
            J::with_derivative(dp, carried(dxp, u) + carried(dpp, v)),
        )
    }
    fn max(&self, rhs: &Self) -> Self {
        if self >= rhs { *self } else { *rhs }
    }
    fn min(&self, rhs: &Self) -> Self {
        if self <= rhs { *self } else { *rhs }
    }
    super::real::forward_folds!();
    super::elementaries::for_each_unary_elementary!(curved_unary);
}

/// Value, first derivatives and either a vector product or full second derivatives.
#[derive(Debug)]
pub struct Curvature<H> {
    /// Function value.
    pub value: f64,
    /// Derivatives in input order.
    pub gradient: Vec<f64>,
    /// Unscaled Hessian or its product with the requested direction.
    pub second: H,
}
/// Compute a Hessian-vector product in one function evaluation and one reverse sweep.
///
/// ```
/// use helixrs::qad::hessian_vector_product;
/// let h = hessian_vector_product(&[0.], &[3.], |x| x[0]*x[0])?;
/// assert_eq!(h.second, [6.]);
/// # Ok::<(),helixrs::qad::DerivativeError>(())
/// ```
pub fn hessian_vector_product(
    x: &[f64],
    v: &[f64],
    f: impl FnOnce(&[SecondOrder]) -> SecondOrder,
) -> Result<Curvature<Vec<f64>>, Error> {
    width("direction", x.len(), v.len())?;
    if Tape::<f64>::get_active().is_some() {
        return Err(Error::Occupied);
    }
    let mut tape = Tape::empty();
    let _guard = tape.record();
    tape.start_nested();
    let inputs: Vec<_> = x
        .iter()
        .zip(v)
        .map(|(&a, &b)| SecondOrder {
            active: Adjoint::independent(a, &mut tape),
            forward_value: J::with_derivative(a, b),
        })
        .collect();
    let output = f(&inputs);
    let bars = tape.curvature_sweep(output.active);
    let (gradient, second) = bars[..x.len()]
        .iter()
        .map(|b| (b.value(), b.first_derivative()))
        .unzip();
    Ok(Curvature {
        value: output.value(),
        gradient,
        second,
    })
}
/// Assemble the dense, unscaled Hessian of a deterministic smooth function.
/// Requires quadratic output storage and one product per input (one call for empty input).
pub fn hessian(
    x: &[f64],
    f: impl Fn(&[SecondOrder]) -> SecondOrder,
) -> Result<Curvature<DerivativeMatrix>, Error> {
    let n = x.len();
    let mut matrix = DerivativeMatrix::zeros(n, n)?;
    let mut v = vec![0.; n];
    let mut value = 0.;
    let mut gradient = Vec::new();
    for col in 0..n.max(1) {
        if n > 0 {
            v[col] = 1.;
        }
        let result = hessian_vector_product(x, &v, &f)?;
        if col == 0 {
            value = result.value;
            gradient = result.gradient;
        }
        for (row, d) in result.second.into_iter().enumerate() {
            matrix.put(row, col, d);
        }
        if n > 0 {
            v[col] = 0.;
        }
    }
    Ok(Curvature {
        value,
        gradient,
        second: matrix,
    })
}
