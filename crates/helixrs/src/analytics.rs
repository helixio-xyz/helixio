//! Measures and attribution: what a book's value is made of, and why it moved.
//!
//! Nothing here is a container — trades, books, lenses and scenarios live in
//! [`trading`](crate::trading), and this layer only *reads* them. That is the
//! division between the two modules: `analytics` answers questions about a
//! book against markets; it never holds one.
//!
//! Every quantity here is built from things the market seam already
//! produces — parameter vectors, risk vectors, lifted views in a chosen mode.
//! A predicted P&L seeds a second-order mode along the actual move rather
//! than bumping; the sequential explain revalues the book as each axis group
//! moves.

pub mod account_margin;
pub mod crypto_option;
pub mod delta_hedge;
pub mod exposure;
pub mod funding;
/// Discretely monitored currency option analytics.
pub mod fx_paths;
pub mod intraday;
pub mod liquidation;
pub mod listed_vol;
pub mod option_move;
pub mod perpetual_attribution;
pub mod perpetual_definition;
pub mod perpetual_ledger;
pub mod perpetual_marks;
pub mod perpetual_valuation;
pub mod pnl;
pub mod portfolio_margin;
pub mod standard_margin;
pub mod price_distribution;
pub mod swap_credit;
pub mod settlement_window;
