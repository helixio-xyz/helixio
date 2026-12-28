//! Market data that sits *below* curves: observed fixings, FX spot rates,
//! volatility surfaces and correlations.
//!
//! These are inputs a curve reads while calibrating and a coupon reads while
//! projecting, so they cannot live in the seam that owns curves: a `market`
//! layer that straddled `curves` would be acyclic only at submodule granularity,
//! two layers wearing one name. This is the lower one.
//!
//! Everything here follows the same rule as a curve, and for the same reason.
//! Storage holds `f64` and carries no AD state; a lift produces a mode view that
//! borrows it; a substituted lift takes a caller's parameter vector so a risk
//! pass can register handles without touching what it borrowed. **These are
//! market inputs, so they are differentiable** — a fixing and an FX spot each
//! carry their own risk axis, which is precisely what distinguishes them from
//! the contract terms a trade holds.

pub mod base_correlation;
pub mod cms_spread_correlation;
pub mod credit_vol;
pub mod fixings;
pub mod future_option_vol;
pub mod fx;
pub mod fx_vol;
pub mod inflation_vol;
pub mod intraday;
pub mod listed_vol;
pub mod rate_vol;
pub mod sabr;

use std::fmt;

/// A market-data lookup that cannot be answered.
///
/// Distinct from a curve error: this is about a value that was never supplied,
/// not a query a curve could not answer. Both are typed, and neither is a panic.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarketDataError {
    /// No fixing was published for this index on this date.
    ///
    /// The name is a `Box<str>` rather than a `String`: it is never grown,
    /// and the narrower field keeps this enum — and every `Result` carrying
    /// it through a coupon projection — at 24 bytes.
    MissingFixing {
        /// The index asked for.
        index: Box<str>,
        /// The date asked for.
        date: jiff::civil::Date,
    },
    /// No FX rate was supplied for this pair.
    MissingFxRate {
        /// The pair asked for, as `BASE/QUOTE`.
        pair: Box<str>,
    },
    /// A substituted lift was handed a parameter vector of the wrong length.
    ParameterCountMismatch {
        /// How many free parameters the store has.
        expected: usize,
        /// How many were supplied.
        given: usize,
    },
    /// The store was built with contradictory or malformed entries.
    Malformed(&'static str),
    /// An observation was published under a spelling that keys nothing: not a
    /// registered index code in its registered casing, and not a well-formed
    /// FX, equity, dividend or swap-index key. Boxed for the same reason
    /// `MissingFixing` narrows its field —
    /// the enum, and every `Result` carrying it, stays at 24 bytes.
    UnknownFixingIndex(Box<UnknownFixingIndexError>),
}

/// The detail behind [`MarketDataError::UnknownFixingIndex`].
///
/// Carries the offending observation — its key **and** its date — so a caller
/// publishing a series is told which row is wrong rather than that some row
/// is, and the registered codes, so the correction is in the error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownFixingIndexError {
    /// The key the observation was published under.
    pub index: String,
    /// The observation's date.
    pub date: jiff::civil::Date,
    /// The registered rate-index codes a fixing can be published under.
    pub known: Vec<String>,
}

impl fmt::Display for MarketDataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MarketDataError::MissingFixing { index, date } => {
                write!(f, "no fixing published for {index} on {date}")
            }
            MarketDataError::MissingFxRate { pair } => {
                write!(f, "no FX rate supplied for {pair}")
            }
            MarketDataError::ParameterCountMismatch { expected, given } => write!(
                f,
                "this store has {expected} free parameters, but {given} were supplied"
            ),
            MarketDataError::Malformed(why) => write!(f, "malformed market data: {why}"),
            MarketDataError::UnknownFixingIndex(e) => write!(
                f,
                "cannot publish the fixing dated {} under {}: unknown rate index; registered indices: {}",
                e.date,
                e.index,
                e.known.join(", ")
            ),
        }
    }
}

impl std::error::Error for MarketDataError {}

impl MarketDataError {
    /// The value this lookup found missing, as the `(kind, key)` row
    /// [`MarketContext::contents`](crate::market::store::MarketContext::contents)
    /// lists once it is supplied: `("fixing", "INDEX@DATE")` or
    /// `("fx", "BASE/QUOTE")`. `None` for a refusal that is not a missing
    /// value. Exhaustive, so a new variant does not compile until someone
    /// decides.
    #[must_use]
    pub fn missing_input(&self) -> Option<(&'static str, String)> {
        match self {
            MarketDataError::MissingFixing { index, date } => {
                Some(("fixing", format!("{index}@{date}")))
            }
            MarketDataError::MissingFxRate { pair } => Some(("fx", pair.to_string())),
            MarketDataError::ParameterCountMismatch { .. }
            | MarketDataError::Malformed(_)
            | MarketDataError::UnknownFixingIndex(_) => None,
        }
    }
}
