//! The pricing scalar: which AD modes this crate prices in, and how stored
//! passive parameters are lifted into one.
//!
//! Storage holds `f64`. A view holds the mode's scalar. For the passive mode
//! those are the same type and the view should *borrow* the stored slice; for
//! every active mode it must own a converted copy. Rust cannot express that
//! choice generically — `&[f64]` and `&[R]` unify only when `R = f64` — so the
//! decision is made once per mode here, behind one method.
//!
//! This is what keeps the value-only path free of a per-curve allocation while
//! the same code serves every active mode.

use std::borrow::Cow;

use crate::qad::{Adjoint, FirstOrderForward, MultiDirectionForward, Real, SecondOrderForward};

/// A pricing mode that stored `f64` parameters can be lifted into.
///
/// Public because [`Scalar`] has it as a supertrait, but it is an implementation
/// seam rather than a surface a caller uses: the modes are enumerated below and
/// the set is closed.
pub trait LiftParams: Real + Sized {
    /// This mode's view of `stored`.
    ///
    /// The passive implementation SHALL borrow; every active implementation
    /// converts. A caller reads the result as a slice either way.
    fn lift(stored: &[f64]) -> Cow<'_, [Self]>;
}

impl LiftParams for f64 {
    #[inline]
    fn lift(stored: &[f64]) -> Cow<'_, [Self]> {
        // The whole point: the value-only path allocates nothing per curve.
        Cow::Borrowed(stored)
    }
}

/// Stamp an owning lift for an active mode. Each converts through `From<f64>`,
/// which is where a reverse-mode scalar acquires its (as yet unregistered) slot
/// and a forward-mode dual its zero derivative.
macro_rules! impl_owning_lift {
    ($($mode:ty),+ $(,)?) => {
        $(
            impl LiftParams for $mode {
                #[inline]
                fn lift(stored: &[f64]) -> Cow<'_, [Self]> {
                    Cow::Owned(stored.iter().copied().map(Self::from).collect())
                }
            }
        )+
    };
}

impl_owning_lift!(
    Adjoint<f64>,
    FirstOrderForward<f64>,
    SecondOrderForward<f64>
);

/// The K-direction forward dual, admitted to the scalar set and consumed by two
/// entry points.
///
/// The macro above stamps concrete types; this mode is generic in its direction
/// count, so it is written out. What it does is identical — convert through
/// `From<f64>`, which gives every direction a zero derivative.
///
/// Admission means a generic pricing body *can* be instantiated at it, and that
/// the cross-mode value-identity harness sweeps it. Consumption is separate,
/// and is a decision per entry point: the K-direction mode serves a full gradient
/// over `n` inputs in `⌈n/K⌉` tape-free passes. The calibration Jacobian in
/// `calibration/sensitivity.rs`, the bond-curve fit in `curves/fit.rs` and the
/// piecewise Hull-White fit in `models/hw_calibration.rs` use this shape.
/// Risk stays many-to-one in reverse mode and the pillar solve stays
/// one-to-one in `FirstOrderForward`.
///
/// The mode-routing test checks the manifest of consumers.
///
/// There is no trait seam for direction seeding.
/// [`Seedable`](crate::curves::discount::Seedable) carries one direction, which
/// is the solve's shape; each K-direction consumer seeds its own block of `K`
/// parameters with a unit derivative per direction in a loop it owns, because what is
/// seeded (pillars or coefficients) is the consumer's business.
impl<const K: usize> LiftParams for MultiDirectionForward<f64, K> {
    #[inline]
    fn lift(stored: &[f64]) -> Cow<'_, [Self]> {
        Cow::Owned(stored.iter().copied().map(Self::from).collect())
    }
}

/// The bound every pricing body in this crate is written against.
///
/// `Real` alone is not enough. Its `Value` associated type is not pinned, so
/// generic code cannot hand a `&[f64]` of contract data to `Real::weighted_accumulate`,
/// whose weights are `&[Self::Value]` — the compiler has no reason to believe
/// the two are the same type. Every mode this crate prices in wraps `f64`, so
/// pinning it here says that once instead of at every signature, and carries the
/// lift along with it.
///
/// `Copy` is part of the bound so a generic body can use an operand twice
/// without cloning it. Every mode that can implement `Real` today is `Copy`;
/// the heap-storage mode that would not be is held out of `Real` upstream,
/// so this excludes nothing until the backend itself admits such a mode —
/// at which point this one line is the place to revisit.
///
/// The blanket implementation means a mode becomes a `Scalar` by implementing
/// [`LiftParams`]; there is nothing else to write.
pub trait Scalar: Real<Value = f64> + LiftParams + Copy {}

impl<R: Real<Value = f64> + LiftParams + Copy> Scalar for R {}

#[cfg(test)]
mod tests {
    use super::{LiftParams, Scalar};
    use crate::qad::{Adjoint, FirstOrderForward, MultiDirectionForward};
    use std::borrow::Cow;

    #[test]
    fn passive_lift_borrows() {
        let stored = vec![0.0, -0.01, -0.025];
        let lifted = <f64 as LiftParams>::lift(&stored);
        assert!(
            matches!(lifted, Cow::Borrowed(_)),
            "the value-only path must not allocate per curve"
        );
        assert!(std::ptr::eq(lifted.as_ref(), stored.as_slice()));
    }

    #[test]
    fn active_lift_owns_and_preserves_values() {
        let stored = vec![0.0, -0.01, -0.025];
        let lifted = <Adjoint<f64> as LiftParams>::lift(&stored);
        assert!(matches!(lifted, Cow::Owned(_)));
        for (a, b) in lifted.iter().zip(&stored) {
            assert_eq!(a.value(), *b, "lifting must not perturb a value");
        }
    }

    // The bound exists so a generic body can aggregate over passive weights.
    #[test]
    fn scalar_pins_the_passive_type_so_weights_typecheck() {
        fn weighted<R: Scalar>(ws: &[f64], xs: &[R]) -> R {
            R::weighted_accumulate(ws, xs)
        }
        let xs = [2.0_f64, 3.0];
        assert_eq!(weighted(&[10.0, 100.0], &xs), 320.0);
    }

    #[test]
    fn forward_lift_carries_zero_derivatives() {
        let stored = vec![0.0, -0.01];
        let lifted = <FirstOrderForward<f64> as LiftParams>::lift(&stored);
        // A lifted constant is not yet a seeded direction.
        for x in lifted.iter() {
            assert_eq!(x.first_derivative(), 0.0);
        }
    }

    /// Admission is by the blanket impl and nothing else: implementing
    /// [`LiftParams`] is the whole of what makes a mode a [`Scalar`]. This
    /// holds for every direction count, so it is asserted at three.
    #[test]
    fn the_multi_direction_mode_is_admitted_to_the_scalar_set() {
        const fn admits<R: Scalar>() {}
        admits::<MultiDirectionForward<f64, 4>>();
        admits::<MultiDirectionForward<f64, 8>>();
        admits::<MultiDirectionForward<f64, 16>>();
    }

    #[test]
    fn the_multi_direction_lift_owns_and_carries_zero_derivatives_in_every_direction() {
        let stored = vec![0.0, -0.01, -0.025];
        let lifted = <MultiDirectionForward<f64, 4> as LiftParams>::lift(&stored);
        assert!(matches!(lifted, Cow::Owned(_)));
        for (x, want) in lifted.iter().zip(&stored) {
            assert_eq!(x.value, *want, "lifting must not perturb a value");
            // A lifted constant is not yet a seeded direction — in any direction.
            for (direction, t) in x.first_derivatives().iter().enumerate() {
                assert_eq!(*t, 0.0, "direction {direction} arrived seeded");
            }
        }
    }
}
