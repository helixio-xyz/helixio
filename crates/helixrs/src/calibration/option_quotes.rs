//! From a venue's raw option quotes to a chain a smile can be fitted to.
//!
//! [`prepare_option_chain`] reads one expiry's bids, asks and last prices. It
//! sets aside what [`QuoteRules`] refuse, settles on one price a quote, weighs
//! the out-of-the-money rest, and infers the forward where none is given. The
//! answer's [`OptionChain`] goes to
//! [`calibrate_listed_vols`](super::listed_vol::calibrate_listed_vols).
//!
//! A call less a put at one strike is worth the discounted forward less the
//! strike, so each strike that quotes both states a forward.
//! [`implied_forward`] takes the strikes where the two are closest in price,
//! which are nearest the money, and answers their weighted median. One bad
//! quote cannot move it far.

use std::collections::HashMap;
use std::fmt;

use jiff::{SignedDuration, Timestamp};

use crate::calibration::listed_vol::{
    OptionChain, OptionQuote, RejectedQuote, RejectionReason, rejected_table,
};
use crate::core::vocabulary::impl_vocabulary;
use crate::market::frame::Records;
use crate::marketdata::listed_vol::OptionQuoteConvention;
use crate::models::analytic::OptionKind;

/// The least a quote counts against the best of its chain.
const LEAST_WEIGHT: f64 = 0.01;

/// The tightest spread that still adds weight, against the median spread.
const TIGHTEST: f64 = 0.1;

/// One option's quote as a venue publishes it, in premium per unit of the
/// underlying. A field the venue leaves out is `None`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarketOptionQuote {
    /// The strike.
    pub strike: f64,
    /// Call or put.
    pub kind: OptionKind,
    /// The best bid.
    pub bid: Option<f64>,
    /// The best ask.
    pub ask: Option<f64>,
    /// The last traded price.
    pub last: Option<f64>,
    /// How much traded, in contracts.
    pub volume: Option<f64>,
    /// When the price was last updated.
    pub time: Option<Timestamp>,
}

/// What makes one quote count more than another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuoteWeighting {
    /// Every quote counts the same.
    Equal,
    /// A tighter bid-ask spread counts more, in inverse proportion. A quote
    /// with no spread counts least.
    Spread,
    /// More volume counts more, by its logarithm.
    Volume,
}

impl_vocabulary! {
    QuoteWeighting, "quote weighting";
    Equal  => "equal";
    Spread => "spread";
    Volume => "volume";
}

/// Which quotes to keep, and how to read them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuoteRules {
    /// Read the last traded price even where there is a bid and an ask.
    /// Otherwise it stands in only where the venue states neither.
    pub prefer_last: bool,
    /// What the quotes are weighted by.
    pub weighting: QuoteWeighting,
    /// The oldest a quote may be when the chain is observed. A quote with no
    /// time passes.
    pub max_age: Option<SignedDuration>,
    /// The widest spread to keep, as a fraction of the mid price.
    pub max_relative_spread: Option<f64>,
    /// The least volume to keep. A quote with no volume counts as none.
    pub min_volume: Option<f64>,
    /// How many strikes an inferred forward reads.
    pub forward_strikes: usize,
}

impl Default for QuoteRules {
    /// Mid prices weighted by spread, with no limit on age, spread or volume,
    /// and a forward from seven strikes.
    fn default() -> Self {
        Self {
            prefer_last: false,
            weighting: QuoteWeighting::Spread,
            max_age: None,
            max_relative_spread: None,
            min_volume: None,
            forward_strikes: 7,
        }
    }
}

/// A forward price read from calls and puts at the same strikes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImpliedForward {
    /// The forward price.
    pub forward: f64,
    /// The least forward among the strikes read.
    pub low: f64,
    /// The greatest forward among the strikes read.
    pub high: f64,
    /// How many strikes were read.
    pub strikes: usize,
}

/// A chain ready to fit, from [`prepare_option_chain`].
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedOptionChain {
    /// The quotes kept, as premiums with weights.
    pub chain: OptionChain,
    /// How the forward was inferred, or `None` where it was given.
    pub implied_forward: Option<ImpliedForward>,
    /// The quotes set aside. Their value is the price read, or NaN before
    /// there was one.
    pub rejected: Vec<RejectedQuote>,
}

impl PreparedOptionChain {
    /// One row per quote set aside, and why.
    #[must_use]
    pub fn rejected_records(&self) -> Records {
        rejected_table(&self.rejected)
    }
}

/// Quotes no chain can be made from.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum OptionQuotesError {
    /// A market input or a rule is out of its range.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// No strike has a usable call and put, so there is no forward to infer.
    NoPair {
        /// The expiry.
        expiry: Option<Timestamp>,
    },
}

impl fmt::Display for OptionQuotesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNumber { input, value } => {
                write!(f, "{input} must be positive and finite, got {value}")
            }
            Self::NoPair { expiry } => {
                if let Some(expiry) = expiry {
                    write!(f, "expiry {expiry}: ")?;
                }
                write!(
                    f,
                    "no strike has both a usable call and a usable put, so give the forward"
                )
            }
        }
    }
}

impl std::error::Error for OptionQuotesError {}

fn positive(input: &'static str, value: f64) -> Result<(), OptionQuotesError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(OptionQuotesError::InvalidNumber { input, value })
    }
}

/// A quote with its price settled.
#[derive(Clone, Copy)]
struct Priced {
    strike: f64,
    kind: OptionKind,
    price: f64,
    spread: Option<f64>,
    volume: f64,
}

/// A price a venue did not leave out. Feeds write a missing number as NaN.
fn stated(price: Option<f64>) -> Option<f64> {
    price.filter(|p| !p.is_nan())
}

impl MarketOptionQuote {
    /// The one price `rules` read, or why there is none, with the price seen.
    fn price(&self, time: Timestamp, rules: &QuoteRules) -> Result<Priced, (f64, RejectionReason)> {
        let usable = |p: f64| p.is_finite() && p > 0.0;
        if !usable(self.strike) {
            return Err((f64::NAN, RejectionReason::InvalidStrike));
        }
        let last = stated(self.last);
        let (bid, ask) = (stated(self.bid), stated(self.ask));
        let (price, spread) = match (bid, ask) {
            _ if rules.prefer_last && last.is_some_and(usable) => (last.unwrap_or(f64::NAN), None),
            (None, None) => (last.ok_or((f64::NAN, RejectionReason::NoPrice))?, None),
            (bid, None) => return Err((bid.unwrap_or(f64::NAN), RejectionReason::NoPrice)),
            (None | Some(..=0.0), Some(ask)) => return Err((ask, RejectionReason::NoBid)),
            (Some(bid), Some(ask)) if ask < bid => {
                return Err((f64::midpoint(bid, ask), RejectionReason::Crossed));
            }
            (Some(bid), Some(ask)) => (f64::midpoint(bid, ask), Some(ask - bid)),
        };
        if !usable(price) {
            return Err((price, RejectionReason::InvalidValue));
        }
        let old = |limit| self.time.is_some_and(|at| time.duration_since(at) > limit);
        if rules.max_age.is_some_and(old) {
            return Err((price, RejectionReason::Stale));
        }
        let wide = |limit: f64| spread.is_some_and(|s| s > limit * price);
        if rules.max_relative_spread.is_some_and(wide) {
            return Err((price, RejectionReason::WideSpread));
        }
        let volume = stated(self.volume).unwrap_or(0.0).max(0.0);
        if rules.min_volume.is_some_and(|least| volume < least) {
            return Err((price, RejectionReason::LowVolume));
        }
        Ok(Priced {
            strike: self.strike,
            kind: self.kind,
            price,
            spread,
            volume,
        })
    }
}

/// Each quote's weight, the best being one.
fn weights(quotes: &[Priced], weighting: QuoteWeighting) -> Vec<f64> {
    let raw: Vec<f64> = match weighting {
        QuoteWeighting::Equal => return vec![1.0; quotes.len()],
        QuoteWeighting::Spread => {
            let mut spreads: Vec<f64> = quotes.iter().filter_map(|q| q.spread).collect();
            if spreads.is_empty() {
                return vec![1.0; quotes.len()];
            }
            spreads.sort_by(f64::total_cmp);
            // A locked market is not infinitely sure.
            let floor = (TIGHTEST * spreads[spreads.len() / 2]).max(f64::MIN_POSITIVE);
            let weight = |spread: f64| floor / spread.max(floor);
            quotes
                .iter()
                .map(|q| q.spread.map_or(0.0, weight))
                .collect()
        }
        QuoteWeighting::Volume => quotes.iter().map(|q| q.volume.ln_1p()).collect(),
    };
    let most = raw.iter().fold(0.0_f64, |m, &w| m.max(w));
    if most <= 0.0 {
        return vec![1.0; quotes.len()];
    }
    raw.iter().map(|w| (w / most).max(LEAST_WEIGHT)).collect()
}

/// The forward `quotes` state, from up to `strikes` strikes.
fn forward_of(
    quotes: &[Priced],
    discount: f64,
    strikes: usize,
) -> Result<ImpliedForward, OptionQuotesError> {
    struct Pair {
        gap: f64,
        forward: f64,
        spread: Option<f64>,
    }
    let puts: HashMap<u64, &Priced> = quotes
        .iter()
        .rev()
        .filter(|q| q.kind == OptionKind::Put)
        .map(|q| (q.strike.to_bits(), q))
        .collect();
    let mut pairs: Vec<Pair> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for call in quotes.iter().filter(|q| q.kind == OptionKind::Call) {
        let bits = call.strike.to_bits();
        if let Some(put) = puts.get(&bits)
            && seen.insert(bits)
        {
            let gap = call.price - put.price;
            pairs.push(Pair {
                gap: gap.abs(),
                forward: call.strike + gap / discount,
                spread: call.spread.zip(put.spread).map(|(x, y)| x + y),
            });
        }
    }
    pairs.sort_by(|x, y| x.gap.total_cmp(&y.gap));
    pairs.truncate(strikes);
    pairs.retain(|p| p.forward > 0.0);
    if pairs.is_empty() {
        return Err(OptionQuotesError::NoPair { expiry: None });
    }
    pairs.sort_by(|x, y| x.forward.total_cmp(&y.forward));
    let widest = pairs
        .iter()
        .filter_map(|p| p.spread)
        .fold(0.0_f64, f64::max);
    let weight = |p: &Pair| match p.spread {
        Some(spread) if widest > 0.0 => widest / spread.max(TIGHTEST * widest),
        _ => 1.0,
    };
    // The middle of the steps either side of half the weight.
    let half = 0.5 * pairs.iter().map(weight).sum::<f64>();
    let mut below = 0.0;
    let mut forward = pairs[pairs.len() - 1].forward;
    for (i, pair) in pairs.iter().enumerate() {
        below += weight(pair);
        if below > half * (1.0 + 1e-12) {
            forward = pair.forward;
            break;
        }
        if below >= half * (1.0 - 1e-12) {
            forward = f64::midpoint(pair.forward, pairs[(i + 1).min(pairs.len() - 1)].forward);
            break;
        }
    }
    Ok(ImpliedForward {
        forward,
        low: pairs[0].forward,
        high: pairs[pairs.len() - 1].forward,
        strikes: pairs.len(),
    })
}

/// The forward price that calls and puts at the same strikes imply, from
/// `(strike, call, put)` premiums and the `discount` factor to the payment.
/// It reads up to `strikes` strikes, those nearest the money.
///
/// # Errors
///
/// [`OptionQuotesError`] for a discount factor that is not positive, or no
/// strike with two positive premiums.
pub fn implied_forward(
    pairs: &[(f64, f64, f64)],
    discount: f64,
    strikes: usize,
) -> Result<ImpliedForward, OptionQuotesError> {
    positive("the discount factor", discount)?;
    let quote = |strike, kind, price| Priced {
        strike,
        kind,
        price,
        spread: None,
        volume: 0.0,
    };
    let usable = |x: f64| x.is_finite() && x > 0.0;
    let quotes: Vec<Priced> = pairs
        .iter()
        .filter(|(strike, call, put)| usable(*strike) && usable(*call) && usable(*put))
        .flat_map(|&(strike, call, put)| {
            [
                quote(strike, OptionKind::Call, call),
                quote(strike, OptionKind::Put, put),
            ]
        })
        .collect();
    forward_of(&quotes, discount, strikes)
}

/// One expiry's chain from the quotes a venue published at `time`. With no
/// `forward`, calls and puts at the same strikes imply it.
///
/// `discount` is the factor from `time` to the payment.
///
/// # Errors
///
/// [`OptionQuotesError`] for a market input or rule out of range, or no
/// `forward` and no strike with a usable call and put.
pub fn prepare_option_chain(
    expiry: Timestamp,
    time: Timestamp,
    forward: Option<f64>,
    discount: f64,
    quotes: &[MarketOptionQuote],
    rules: &QuoteRules,
) -> Result<PreparedOptionChain, OptionQuotesError> {
    positive("the discount factor", discount)?;
    if let Some(forward) = forward {
        positive("the forward", forward)?;
    }
    if let Some(limit) = rules.max_relative_spread {
        positive("the widest relative spread", limit)?;
    }
    // Limitation: the early-exercise premium of an American option is not
    // removed. It is small near the money, where the forward is read, and out
    // of the money, where the smile is. It matters for a large dividend or a
    // high rate over a long expiry.
    let (mut kept, mut rejected) = (Vec::with_capacity(quotes.len()), Vec::new());
    for quote in quotes {
        match quote.price(time, rules) {
            Ok(priced) => kept.push(priced),
            Err((value, reason)) => rejected.push(RejectedQuote {
                expiry,
                strike: quote.strike,
                kind: quote.kind,
                value,
                reason,
            }),
        }
    }
    let inferred = match forward {
        Some(_) => None,
        None => Some(
            forward_of(&kept, discount, rules.forward_strikes).map_err(|e| match e {
                OptionQuotesError::NoPair { .. } => OptionQuotesError::NoPair {
                    expiry: Some(expiry),
                },
                other => other,
            })?,
        ),
    };
    let forward = forward.unwrap_or_else(|| inferred.map_or(f64::NAN, |f| f.forward));
    // An in-the-money premium is mostly intrinsic value, so its volatility is
    // mostly spread. It is read only where the venue quotes nothing else.
    let listed = |kind| quotes.iter().any(|q| q.kind == kind);
    if listed(OptionKind::Call) && listed(OptionKind::Put) {
        kept.retain(|q| {
            let inside = q.kind.sign() * (forward - q.strike) > 0.0;
            if inside {
                rejected.push(RejectedQuote {
                    expiry,
                    strike: q.strike,
                    kind: q.kind,
                    value: q.price,
                    reason: RejectionReason::InTheMoney,
                });
            }
            !inside
        });
    }
    let quotes = kept
        .iter()
        .zip(weights(&kept, rules.weighting))
        .map(|(q, weight)| OptionQuote {
            strike: q.strike,
            kind: q.kind,
            value: q.price,
            weight,
        })
        .collect();
    Ok(PreparedOptionChain {
        chain: OptionChain {
            expiry,
            time,
            forward,
            discount,
            quote_convention: OptionQuoteConvention::Premium,
            quotes,
        },
        implied_forward: inferred,
        rejected,
    })
}
