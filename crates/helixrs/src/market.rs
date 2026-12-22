//! The pricing seam: what a product declares it needs, and what it is handed.
//!
//! Two halves that deliberately do not mix.
//!
//! **Declaration is mode-free.** [`RiskFactors`](context::RiskFactors) is
//! identifiers only — a discount key, a projection index, a credit entity, a
//! security-spread key, two flags. No scalar, no type parameter, no numeric
//! market value. A product says *what* it is priced against without touching how
//! the answer will be differentiated, so the trait reporting it is the same
//! trait in every mode.
//!
//! **Resolution is parameterized by the mode.**
//! [`PricingView<R>`](context::PricingView) holds the data those identifiers
//! resolved to, lifted into one mode, and [`Priceable<R>`](context::Priceable)
//! returns that mode's scalar. A later market input is a **new field** on the
//! view, never a wider signature — widening the seam must not change the arity
//! of its verbs.
//!
//! The view also knows how to make a derivative-free copy of itself, which is
//! what stands in for suspending the tape at runtime: an iterative kernel whose
//! answer is a passive quantity — a yield solve, a lattice rollback, a model
//! calibration — runs through a projection that borrows the very same storage,
//! and records nothing because there is nothing active in it to record.

pub mod bond_readings;
pub mod cms;
pub mod context;
pub mod frame;
pub mod market_bond;
pub mod pricers;
#[cfg(test)]
pub(crate) mod product_differential;
pub mod records;
pub mod risk;
pub mod security_source;
pub mod source;
pub mod store;
