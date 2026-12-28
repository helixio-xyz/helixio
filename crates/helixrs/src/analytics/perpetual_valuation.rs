//! A perpetual position valued at each kind of price.
//!
//! An index, a spot price, a last trade, a mid, impact prices, a mark, a
//! contractual settlement price and a theoretical price are different inputs.
//! [`PerpetualPrices`] keeps them apart, and no figure reads one in place of
//! another: a figure whose price is missing is unavailable.
//!
//! The theoretical price is the caller's. No model is implied.

use std::fmt;

use jiff::{SignedDuration, Timestamp};

use crate::analytics::funding::{FundingError, funding_premium};
use crate::analytics::perpetual_ledger::PerpetualLedger;
use crate::market::frame::{Column, Records};

/// The hourly rate rise that [`PerpetualValuation::funding_sensitivity`] is
/// for: one basis point.
const RATE_BUMP: f64 = 1e-4;

/// Prices of one contract at one time, by kind, all in its quote asset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerpetualPrices {
    /// When they were observed.
    pub time: Timestamp,
    /// The underlying's index, which funding and basis are measured from.
    pub index: Option<f64>,
    /// The underlying's spot price, where it is not the index.
    pub spot: Option<f64>,
    /// The contract's last trade.
    pub last: Option<f64>,
    /// The middle of the contract's best bid and offer.
    pub mid: Option<f64>,
    /// The average price to sell a set amount.
    pub impact_bid: Option<f64>,
    /// The average price to buy a set amount.
    pub impact_ask: Option<f64>,
    /// The venue's mark, which P&L and margin are measured at.
    pub mark: Option<f64>,
    /// The price a settlement under the contract pays up to.
    pub settlement: Option<f64>,
    /// The caller's fair price of the contract.
    pub theoretical: Option<f64>,
}

impl PerpetualPrices {
    /// No price at `time`, to fill in with `..PerpetualPrices::new(time)`.
    #[must_use]
    pub fn new(time: Timestamp) -> Self {
        Self {
            time,
            index: None,
            spot: None,
            last: None,
            mid: None,
            impact_bid: None,
            impact_ask: None,
            mark: None,
            settlement: None,
            theoretical: None,
        }
    }

    /// The prices given, by name.
    fn given(&self) -> impl Iterator<Item = (&'static str, f64)> {
        [
            ("index", self.index),
            ("spot", self.spot),
            ("last", self.last),
            ("mid", self.mid),
            ("impact_bid", self.impact_bid),
            ("impact_ask", self.impact_ask),
            ("mark", self.mark),
            ("settlement", self.settlement),
            ("theoretical", self.theoretical),
        ]
        .into_iter()
        .filter_map(|(kind, price)| Some((kind, price?)))
    }
}

/// A position at one set of prices. Amounts are in the settlement asset.
#[derive(Clone, Debug, PartialEq)]
pub struct PerpetualValuation {
    /// The prices read.
    pub prices: PerpetualPrices,
    /// The signed size held.
    pub quantity: f64,
    /// The signed notional at the mark.
    pub notional: f64,
    /// The mark-to-market P&L from the average entry to the mark. Part of it
    /// may be settled already.
    pub unrealised: f64,
    /// The P&L from the last settlement price to the mark.
    pub unsettled: f64,
    /// Cash, accrued funding and unsettled P&L together.
    pub equity: f64,
    /// The mark less the index. `None` without both.
    pub mark_basis: Option<f64>,
    /// The theoretical price less the index. `None` without both.
    pub fair_basis: Option<f64>,
    /// The premium of the impact prices to spot, a decimal of spot. `None`
    /// without all three.
    pub premium: Option<f64>,
    /// The change in funding received over the hours asked for if the hourly
    /// rate were one basis point higher, on the notional at the index. It is
    /// negative for a long position. `None` without an index.
    pub funding_sensitivity: Option<f64>,
    /// What a settlement at the settlement price would pay, accrued funding
    /// included. `None` without that price.
    pub settlement_amount: Option<f64>,
    /// The P&L from the average entry to each price given.
    by_price: Vec<(&'static str, f64, f64)>,
}

/// A valuation that was refused.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PerpetualValuationError {
    /// A price that is not positive and finite, or hours that are negative or
    /// not finite.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// A size is held and there is no mark.
    NoMark,
    /// The prices were observed after the ledger's time.
    AfterLedger {
        /// When they were observed.
        observed: Timestamp,
        /// The ledger's time.
        at: Timestamp,
    },
    /// The prices are older than the greatest age allowed.
    Stale {
        /// Their age at the ledger's time.
        age: SignedDuration,
    },
    /// The impact prices give no premium.
    Premium(FundingError),
}

impl fmt::Display for PerpetualValuationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNumber { input, value } => write!(f, "{input} is not valid, got {value}"),
            Self::NoMark => write!(
                f,
                "a size is held and no mark is given; another price is not used in its place"
            ),
            Self::AfterLedger { observed, at } => write!(
                f,
                "the prices were observed at {observed}, after the ledger's time, {at}"
            ),
            Self::Stale { age } => write!(f, "the prices are stale, {age:#} old"),
            Self::Premium(cause) => write!(f, "{cause}"),
        }
    }
}

impl std::error::Error for PerpetualValuationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Premium(cause) => Some(cause),
            _ => None,
        }
    }
}

/// Values the position in `ledger` at `prices`, which may be up to
/// `max_price_age` old at the ledger's time. `funding_hours` is how long the
/// size is held for in the funding sensitivity.
///
/// # Errors
///
/// [`PerpetualValuationError`] for a price that is not valid, too old or later
/// than the ledger, or a size held without a mark.
pub fn value_perpetual(
    ledger: &PerpetualLedger,
    prices: &PerpetualPrices,
    funding_hours: f64,
    max_price_age: SignedDuration,
) -> Result<PerpetualValuation, PerpetualValuationError> {
    for (input, value) in prices.given() {
        if !(value.is_finite() && value > 0.0) {
            return Err(PerpetualValuationError::InvalidNumber { input, value });
        }
    }
    if !(funding_hours.is_finite() && funding_hours >= 0.0) {
        return Err(PerpetualValuationError::InvalidNumber {
            input: "funding_hours",
            value: funding_hours,
        });
    }
    let age = ledger.time().duration_since(prices.time);
    if age.is_negative() {
        return Err(PerpetualValuationError::AfterLedger {
            observed: prices.time,
            at: ledger.time(),
        });
    }
    if age > max_price_age {
        return Err(PerpetualValuationError::Stale { age });
    }
    let balance = ledger.balance();
    let quantity = balance.quantity;
    if quantity != 0.0 && prices.mark.is_none() {
        return Err(PerpetualValuationError::NoMark);
    }
    let at_mark = |read: &dyn Fn(f64) -> f64| prices.mark.map_or(0.0, read);
    let unsettled = at_mark(&|mark| ledger.unsettled(mark));
    let less_index = |price: Option<f64>| Some(price? - prices.index?);
    let premium = match (prices.impact_bid, prices.impact_ask, prices.spot) {
        (Some(bid), Some(ask), Some(spot)) => {
            Some(funding_premium(bid, ask, spot).map_err(PerpetualValuationError::Premium)?)
        }
        _ => None,
    };
    let notional = |price: f64| ledger.contract().notional(quantity, price);
    Ok(PerpetualValuation {
        prices: *prices,
        quantity,
        notional: at_mark(&notional),
        unrealised: at_mark(&|mark| ledger.unrealised(mark)),
        unsettled,
        equity: balance.cash + balance.pending_funding + unsettled,
        mark_basis: less_index(prices.mark),
        fair_basis: less_index(prices.theoretical),
        premium,
        funding_sensitivity: prices
            .index
            .map(|index| -notional(index) * RATE_BUMP * funding_hours + 0.0),
        settlement_amount: prices
            .settlement
            .map(|price| ledger.unsettled(price) + balance.pending_funding),
        by_price: prices
            .given()
            .map(|(kind, price)| (kind, price, ledger.unrealised(price)))
            .collect(),
    })
}

impl PerpetualValuation {
    /// One row per price given: its `kind`, the `price`, its `basis` to the
    /// index and the `unrealised` P&L it gives. The basis is `nan` without an
    /// index.
    #[must_use]
    pub fn records(&self) -> Records {
        let index = self.prices.index.unwrap_or(f64::NAN);
        let rows = &self.by_price;
        Records::new(vec![
            (
                "kind",
                Column::Text(rows.iter().map(|r| r.0.to_owned()).collect()),
            ),
            ("price", Column::Number(rows.iter().map(|r| r.1).collect())),
            (
                "basis",
                Column::Number(rows.iter().map(|r| r.1 - index).collect()),
            ),
            (
                "unrealised",
                Column::Number(rows.iter().map(|r| r.2).collect()),
            ),
        ])
    }
}
