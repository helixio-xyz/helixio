//! Cross-cutting primitives with no domain content.
//!
//! Layer 0: everything above may depend on this module; it depends on nothing
//! in the crate. Deliberately small — a type earns a place here only when two
//! unrelated layers need it and neither owns it.

pub(crate) mod convert;
pub(crate) mod linear;
pub mod finite_difference;
pub mod scalar;
pub mod sides;
pub(crate) mod solve;
pub(crate) mod vocabulary;
