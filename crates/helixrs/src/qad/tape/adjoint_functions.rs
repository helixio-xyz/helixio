//! The elementary functions and the folds on an [`Adjoint`].

use super::{
    Adjoint, record_binary, record_nary_op_bounded, record_nary_unit_op_bounded, record_unary,
    record_unary_unit,
};
use crate::qad::elementaries::{pow_d_base, pow_d_exp, powi_d};
use crate::qad::tape::Taped;

macro_rules! stamp_adjoint_unary {
    ($name:ident, $doc:literal, $val:expr, $d1:expr, $d2:expr) => {
        #[doc = $doc]
        #[inline]
        pub fn $name<T: Taped>(x: &Adjoint<T>) -> Adjoint<T> {
            let v = x.value();
            let result = ($val)(v);
            let deriv = ($d1)(v, result);
            record_unary(result, x.slot(), deriv)
        }
    };
}

crate::qad::elementaries::for_each_unary_elementary!(stamp_adjoint_unary);

/// `base` raised to `exponent`, recorded on the active tape.
#[inline]
pub fn raise_to<T: Taped>(base: &Adjoint<T>, exponent: &Adjoint<T>) -> Adjoint<T> {
    let bv = base.value();
    let ev = exponent.value();
    let result = bv.powf(ev);
    let d_base = pow_d_base(bv, ev, result);
    if !exponent.is_recorded() {
        return record_unary(result, base.slot(), d_base);
    }
    let d_exp = pow_d_exp(bv, result);
    record_binary(result, base.slot(), d_base, exponent.slot(), d_exp)
}

/// `base` raised to the integer `exponent`, recorded on the active tape.
#[inline]
pub fn raise_integer<T: Taped>(base: &Adjoint<T>, exponent: i32) -> Adjoint<T> {
    let bv = base.value();
    let result = bv.powi(exponent);
    let deriv = powi_d(bv, exponent);
    record_unary(result, base.slot(), deriv)
}

/// `x·scale + shift` as one statement where the chain records two. The
/// value is the chain's; the chain's second statement adds a constant, a
/// unit operand that passes the adjoint through exactly, so `x`'s adjoint is
/// `scale·A` either way.
#[inline]
pub fn affine<T: Taped>(x: &Adjoint<T>, scale: T, shift: T) -> Adjoint<T> {
    record_unary(x.value() * scale + shift, x.slot(), scale)
}

/// `exp(y0 + (y1 − y0)·w)` in two statements where the chain records four:
/// the line, with operands `y0`, `y1·w` and `y0·(−w)`, then its exponential.
///
/// Values and adjoints are both the chain's, bit for bit. The value is the
/// chained expression evaluated as written. In the sweep the line's adjoint
/// `X̄` is `e·A` as before, and its three operands add `X̄`, `w·X̄` and
/// `(−w)·X̄` into the same slots, in the order the chain's statements added
/// `c̄`, `ā = w·b̄` and `−ā`. A single statement would be shorter still but
/// would form `(e·w)·A` where the chain forms `w·(e·A)`, moving risk by ulps.
#[inline]
pub fn exponential_interpolate<T: Taped>(y0: &Adjoint<T>, y1: &Adjoint<T>, w: T) -> Adjoint<T> {
    let (v0, v1) = (y0.value(), y1.value());
    let line = v0 + (v1 - v0) * w;
    let e = line.exp();
    if !y0.is_recorded() && !y1.is_recorded() {
        return Adjoint::constant(e);
    }
    let x = record_nary_op_bounded(
        line,
        3,
        [(T::one(), y0.slot()), (w, y1.slot()), (-w, y0.slot())].into_iter(),
    );
    record_unary(e, x.slot(), e)
}

/// The larger of `a` and `b` by value, recorded as a copy of that operand.
#[inline]
pub fn max<T: Taped>(a: &Adjoint<T>, b: &Adjoint<T>) -> Adjoint<T> {
    let _ = (a.slot(), b.slot());
    if a.value() >= b.value() {
        record_unary_unit(a.value(), a.slot(), false)
    } else {
        record_unary_unit(b.value(), b.slot(), false)
    }
}

/// The smaller of `a` and `b` by value, recorded as a copy of that operand.
#[inline]
pub fn min<T: Taped>(a: &Adjoint<T>, b: &Adjoint<T>) -> Adjoint<T> {
    let _ = (a.slot(), b.slot());
    if a.value() <= b.value() {
        record_unary_unit(a.value(), a.slot(), false)
    } else {
        record_unary_unit(b.value(), b.slot(), false)
    }
}

/// The sum of `xs`, recorded as one statement.
pub fn accumulate<T: Taped>(xs: &[Adjoint<T>]) -> Adjoint<T> {
    let mut value = T::zero();
    for x in xs {
        let _ = x.slot();
        value += x.value();
    }
    if xs.is_empty() {
        return Adjoint::constant(value);
    }

    record_nary_unit_op_bounded(value, xs.len(), xs.iter().map(|x| (x.slot, false)))
}

/// The dot product of `xs` and `ys`, recorded as one statement.
pub fn inner_product<T: Taped>(xs: &[Adjoint<T>], ys: &[Adjoint<T>]) -> Adjoint<T> {
    assert_eq!(xs.len(), ys.len(), "inner_product: slice length mismatch");
    let mut value = T::zero();
    for (x, y) in xs.iter().zip(ys) {
        let _ = (x.slot(), y.slot());
        value += x.value() * y.value();
    }
    if xs.is_empty() {
        return Adjoint::constant(value);
    }
    record_nary_op_bounded(
        value,
        2 * xs.len(),
        xs.iter()
            .zip(ys)
            .flat_map(|(x, y)| [(y.value(), x.slot), (x.value(), y.slot)]),
    )
}

/// The sum of `ws[i]·xs[i]` for constant weights, recorded as one statement.
pub fn weighted_accumulate<T: Taped>(ws: &[T], xs: &[Adjoint<T>]) -> Adjoint<T> {
    assert_eq!(
        ws.len(),
        xs.len(),
        "weighted_accumulate: slice length mismatch"
    );
    if xs.is_empty() {
        return Adjoint::constant(T::zero());
    }
    let mut value = T::zero();
    for (&w, x) in ws.iter().zip(xs) {
        let _ = x.slot();
        value += w * x.value();
    }
    record_nary_op_bounded(
        value,
        xs.len(),
        ws.iter().zip(xs).map(|(&w, x)| (w, x.slot)),
    )
}

/// The sum of `ws[i]·xs[i]·ys[i]` for constant weights, recorded as one statement.
pub fn weighted_inner_product<T: Taped>(
    ws: &[T],
    xs: &[Adjoint<T>],
    ys: &[Adjoint<T>],
) -> Adjoint<T> {
    assert_eq!(
        ws.len(),
        xs.len(),
        "weighted_inner_product: slice length mismatch"
    );
    assert_eq!(
        xs.len(),
        ys.len(),
        "weighted_inner_product: slice length mismatch"
    );
    if xs.is_empty() {
        return Adjoint::constant(T::zero());
    }
    let mut value = T::zero();
    for ((&w, x), y) in ws.iter().zip(xs).zip(ys) {
        let _ = (x.slot(), y.slot());
        value += w * x.value() * y.value();
    }
    record_nary_op_bounded(
        value,
        2 * xs.len(),
        ws.iter()
            .zip(xs)
            .zip(ys)
            .flat_map(|((&w, x), y)| [(w * y.value(), x.slot), (w * x.value(), y.slot)]),
    )
}
