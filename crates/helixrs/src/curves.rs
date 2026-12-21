//! Discount curves: stored passively, evaluated in a mode.
//!
//! A curve is three things kept apart:
//!
//! - **Storage** holds `f64` parameters, dates and configuration. It carries no
//!   AD state — no tape handle, no slot, no active-mode flag — so it is
//!   immutable, cheap to share, and cannot be poisoned by a valuation.
//! - **A view** is storage lifted into one pricing mode. It borrows the storage
//!   and owns only that mode's parameters, so producing one costs nothing for
//!   the value-only path and one small conversion for an active mode.
//! - **[`YieldCurve`](discount::YieldCurve)** is what a pricer sees: a reference
//!   date plus discount and rate queries returning the mode's scalar, and
//!   nothing about tapes or adjoints.
//!
//! Risk read-back is a property of the active view, not of this trait — a curve
//! family does not implement it once per mode.

#[cfg(test)]
mod ad_differential;
pub mod binary;
pub mod discount;
pub mod family;
pub mod fit;
pub mod flat;
pub mod inflation;
pub mod interp;
pub mod parametric;
pub mod spread;
pub mod step;
pub mod survival;
pub mod transform;

/// The lifts of a closed family set, dispatched from one variant list, and the
/// set's inherent surface over [`Family`](family::Family).
///
/// `closed_set!(Stored => View { A, B, … })` generates three items on
/// `Stored`:
///
/// 1. the inherent lifts `view`, `view_with_slice` and `view_seeding`, each
///    matching every variant and wrapping the member's own lift under the same
///    name in `View` — one list, so a family cannot be reachable under the
///    plain lift and missing from the seeded one, and a variant added to the
///    enum but not to the list fails to compile here, once;
/// 2. the [`Lift`](family::Lift) impl, forwarding to those;
/// 3. inherent forwards to every [`Family`](family::Family) method, so a
///    caller reaches the shared walks by method syntax with nothing imported
///    and rustdoc lists them on the set itself.
///
/// The set's own `impl Family` — the four structural facts per variant — is
/// written by hand beside the invocation. Every member — leaves included, even
/// those owning no parameters — provides all three lifts with the signatures
/// below.
macro_rules! closed_set {
    ($stored:ident => $view:ident { $($variant:ident),+ $(,)? }) => {
        impl $stored {
            /// This curve lifted into mode `R`.
            ///
            /// Recursive for a family that reads other curves: lifting one lifts
            /// its parts, borrowing throughout. For the passive mode nothing is
            /// allocated for the parameters at any depth.
            #[must_use]
            pub fn view<R: $crate::core::scalar::Scalar>(&self) -> $view<'_, R> {
                match self {
                    $( $stored::$variant(c) => $view::$variant(c.view::<R>()), )+
                }
            }

            /// One step of a substituted walk: each member takes its own
            /// parameters off the front of `rest`, in `parameter_owners` order.
            pub(crate) fn view_with_slice<'a, R: $crate::core::scalar::Scalar>(
                &'a self,
                rest: &mut &'a [R],
            ) -> $view<'a, R> {
                match self {
                    $( $stored::$variant(c) => $view::$variant(c.view_with_slice(rest)), )+
                }
            }

            /// One step of a seeded walk: each member consumes the seed if it
            /// falls among its own parameters, and passes it on otherwise.
            pub(crate) fn view_seeding<
                R: $crate::core::scalar::Scalar + $crate::curves::discount::Seedable,
            >(
                &self,
                seed: &mut Option<usize>,
            ) -> $view<'_, R> {
                match self {
                    $( $stored::$variant(c) => $view::$variant(c.view_seeding(seed)), )+
                }
            }
        }

        impl $crate::curves::family::Lift for $stored {
            type View<'a, R: $crate::core::scalar::Scalar>
                = $view<'a, R>
            where
                Self: 'a;

            #[inline]
            fn view<R: $crate::core::scalar::Scalar>(&self) -> $view<'_, R> {
                $stored::view(self)
            }

            #[inline]
            fn view_with_slice<'a, R: $crate::core::scalar::Scalar>(
                &'a self,
                rest: &mut &'a [R],
            ) -> $view<'a, R> {
                $stored::view_with_slice(self, rest)
            }

            #[inline]
            fn view_seeding<
                R: $crate::core::scalar::Scalar + $crate::curves::discount::Seedable,
            >(
                &self,
                seed: &mut Option<usize>,
            ) -> $view<'_, R> {
                $stored::view_seeding(self, seed)
            }
        }

        // The shared walks, reachable without importing the trait. Each is
        // the trait method by qualified path, so nothing here can recurse.
        impl $stored {
            /// See [`Family::parameters`]($crate::curves::family::Family::parameters).
            #[inline]
            #[must_use]
            pub fn parameters(&self) -> &[f64] {
                $crate::curves::family::Family::parameters(self)
            }

            /// See [`Family::parts`]($crate::curves::family::Family::parts).
            #[inline]
            #[must_use]
            pub fn parts(&self) -> Vec<&$stored> {
                $crate::curves::family::Family::parts(self)
            }

            /// See [`Family::view_with`]($crate::curves::family::Family::view_with).
            ///
            /// # Errors
            /// As the trait method.
            #[inline]
            pub fn view_with<'a, R: $crate::core::scalar::Scalar>(
                &'a self,
                params: &'a [R],
            ) -> Result<$view<'a, R>, $crate::curves::discount::CurveError> {
                $crate::curves::family::Family::view_with(self, params)
            }

            /// See [`Family::view_seeded`]($crate::curves::family::Family::view_seeded).
            ///
            /// # Errors
            /// As the trait method.
            #[inline]
            pub fn view_seeded<
                R: $crate::core::scalar::Scalar + $crate::curves::discount::Seedable,
            >(
                &self,
                index: usize,
            ) -> Result<$view<'_, R>, $crate::curves::discount::CurveError> {
                $crate::curves::family::Family::view_seeded(self, index)
            }

            /// See [`Family::parameter_count`]($crate::curves::family::Family::parameter_count).
            #[inline]
            #[must_use]
            pub fn parameter_count(&self) -> usize {
                $crate::curves::family::Family::parameter_count(self)
            }

            /// See [`Family::for_each_owner`]($crate::curves::family::Family::for_each_owner).
            #[inline]
            pub fn for_each_owner<'a>(&'a self, f: &mut dyn FnMut(&'a $stored)) {
                $crate::curves::family::Family::for_each_owner(self, f)
            }

            /// See [`Family::parameter_owners`]($crate::curves::family::Family::parameter_owners).
            #[inline]
            #[must_use]
            pub fn parameter_owners(&self) -> Vec<&$stored> {
                $crate::curves::family::Family::parameter_owners(self)
            }

            /// See [`Family::parameter_labels`]($crate::curves::family::Family::parameter_labels).
            #[inline]
            #[must_use]
            pub fn parameter_labels(&self) -> Vec<$crate::curves::family::ParameterLabel> {
                $crate::curves::family::Family::parameter_labels(self)
            }

            /// See [`Family::adjoint_refusal`]($crate::curves::family::Family::adjoint_refusal).
            #[inline]
            #[must_use]
            pub fn adjoint_refusal(&self) -> Option<&'static str> {
                $crate::curves::family::Family::adjoint_refusal(self)
            }
        }
    };
}
// Declared after the modules above so it reaches them by path, not by textual
// scope: each family set imports it explicitly.
pub(crate) use closed_set;
