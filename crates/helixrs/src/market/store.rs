//! The stored market, the lift that turns it into a mode view, and the risk
//! read-back that comes off the lift.
//!
//! # A market is lifted, never mutated
//!
//! [`MarketContext`] is passive, immutable, shareable data — term structures,
//! vol surfaces, observations and model marks, four families by shape, all
//! holding `f64`. Nothing in it knows about a tape.
//! Taking risk against it is [`MarketContext::lift`] — one flat vector of the mode's
//! scalars, registered once, handed to a [`MarketView`] that **borrows** both
//! the vector and the storage.
//!
//! There is no second registry of duplicated market objects, no lock guarding
//! one, no per-curve deep copy, and no AD state to clear afterwards: the
//! handles live in the vector the caller owns, so dropping the view is the
//! whole of the cleanup and the stored market is never touched.
//! Two threads may lift the same market at the same time, because neither writes
//! to it.
//!
//! # One vector, one order
//!
//! The lift lays every free parameter of every stored input end to end, in a
//! fixed order the market itself defines. A `Span` records where each input's
//! parameters begin and how many there are, and the read-back walks the same
//! spans to label each adjoint. One walk, so a risk row cannot be labelled with
//! a pillar the lift installed somewhere else.
//!
//! # The pass
//!
//! [`risk_with`] runs one forward pass and one reverse sweep, then collects
//! the labelled adjoints. Repeated valuations can reuse the same tape.

pub use bindings::SigmaPin;
pub use context::{DegenerateHub, MarketContext, MarketKind, ReferenceDateMismatch};
pub use diagnostics::Diagnostics;
pub(crate) use diagnostics::collateral_currency_of;
pub use identifiers::ProjectionKey;
pub use lift::{LiftedMarket, npv, risk_with};
pub use pinned::{PinnedCurve, PinnedInflation, PinnedSurvival, ProvenanceMismatch};
pub use view::MarketView;

mod bindings;
mod context;
mod diagnostics;
mod identifiers;
mod inputs;
mod lift;
mod pinned;
mod readers;
mod refresh;
mod snapshots;
mod state;
mod view;

#[cfg(test)]
mod tests;
