// Keep the numerical kernels and their tests subject to all other workspace lints.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::enum_glob_use,
    clippy::excessive_precision,
    clippy::explicit_iter_loop,
    clippy::inline_always,
    clippy::manual_assert,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_inception,
    clippy::needless_pass_by_value,
    clippy::needless_range_loop,
    clippy::redundant_closure_for_method_calls,
    clippy::semicolon_if_nothing_returned,
    clippy::too_many_lines,
    clippy::useless_conversion,
    clippy::wildcard_imports
)]

//! helixrs's own automatic differentiation.
//!
//! Reading order:
//!
//! 1. `real`: what a number is ([`Real`](crate::qad::Real)), so one pricing body
//!    runs in every mode.
//! 2. `elementaries`: the one table of `f`, `f'`, `f''` every mode is stamped from.
//! 3. `tape`: the differentiating numbers. [`FirstOrderForward`](crate::qad::FirstOrderForward),
//!    [`SecondOrderForward`](crate::qad::SecondOrderForward) and [`MultiDirectionForward`](crate::qad::MultiDirectionForward) carry
//!    derivatives forward; [`Adjoint`](crate::qad::Adjoint) records on a
//!    [`Tape`](crate::qad::Tape) and sweeps back.
//! 4. `special`: `erf` and the normal distribution on a plain float.
//! 5. `gradient`: a whole gradient of a closure in one call.
//!
//! ## Choose a forward mode
//!
//! For `x²y` at `(3, 4)`, the first and second derivatives in x are 24 and 8.
//! The first derivatives in x and y are 24 and 9. The same expression works in all three modes.
//!
//! ```rust
#![doc = include_str!("../../examples/qad_forward.rs")]
//! ```
//!
//! ## Active expressions and derivative seeds
//!
//! Use `Real::raise_to` for an active exponent on `SecondOrderForward`. The inherent method takes a passive exponent.
//! Comparisons use the primal only. At smooth identities keep the active expression even when
//! its value is constant at that point. For example, `ln(c)/2` at `c=1` has slope 0.5.
//!
//! ```
//! use helixrs::qad::{FirstOrderForward, Real, special};
//! let x = FirstOrderForward::with_derivative(0., 1.);
//! assert_eq!(x.normal_cdf().first_derivative(), special::normal_density(0.0));
//! ```
//!
//! Use `SecondOrderForward` for two derivative orders along one direction.
//! Use `MultiDirectionForward` for first derivatives along several directions.
//!
//! ```
//! use helixrs::qad::{SecondOrderForward, MultiDirectionForward};
//!
//! let x = SecondOrderForward::variable(3.0_f64);
//! assert_eq!((x * x).second_derivative(), 2.0);
//!
//! let x = MultiDirectionForward::<f64, 2>::variable(3.0, 0);
//! let y = MultiDirectionForward::<f64, 2>::variable(4.0, 1);
//! assert_eq!((x * y).first_derivatives(), &[4.0, 3.0]);
//! ```

mod elementaries;
pub mod gradient;
pub mod real;
pub mod special;
pub mod tape;
mod tests;

pub use real::Real;
pub use tape::adjoint::Adjoint;
pub use tape::first_order_forward::FirstOrderForward;
pub use tape::multi_direction_forward::MultiDirectionForward;
pub use tape::second_order_forward::SecondOrderForward;
pub use tape::{Position, PositionError, Recording, Tape, Taped};

#[doc(hidden)]
pub use gradient::gradient_reverse;
mod comparison;
pub use comparison::{compare_primal, same_primal};
pub mod matrix;
pub use matrix::{
    DerivativeError, DerivativeMatrix, Evaluator, directional_derivative, jacobian,
    jacobian_forward, jacobian_reverse, pullback,
};
mod curvature;
pub use curvature::{Curvature, SecondOrder, hessian, hessian_vector_product};
pub mod checkpoint;
pub use checkpoint::{Recurrence, ReplayBudget, ReplayError, ReplayResult, checkpointed_gradient};
