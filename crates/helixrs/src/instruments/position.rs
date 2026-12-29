//! The contract a position or a package leg holds.

use crate::instruments::listed_option::ListedOption;
use crate::instruments::perpetual::{
    InversePerpetual, LinearPerpetual, PerpetualContract, QuantoPerpetual,
};
use crate::instruments::spot::SpotPair;

/// What a position holds: a contract whose value moves with its size and price.
/// For a linear perpetual, spot or option that is size times price; an inverse
/// perpetual is valued at minus its notional, so its P&L is the change in value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PositionContract {
    /// A perpetual future, linear, inverse or quanto, long or short.
    Perpetual(PerpetualContract),
    /// An asset owned outright.
    Spot(SpotPair),
    /// A cash-settled option, bought or written.
    Option(ListedOption),
}

impl From<PerpetualContract> for PositionContract {
    fn from(contract: PerpetualContract) -> Self {
        Self::Perpetual(contract)
    }
}

impl From<LinearPerpetual> for PositionContract {
    fn from(contract: LinearPerpetual) -> Self {
        Self::Perpetual(contract.into())
    }
}

impl From<InversePerpetual> for PositionContract {
    fn from(contract: InversePerpetual) -> Self {
        Self::Perpetual(contract.into())
    }
}

impl From<QuantoPerpetual> for PositionContract {
    fn from(contract: QuantoPerpetual) -> Self {
        Self::Perpetual(contract.into())
    }
}

impl From<SpotPair> for PositionContract {
    fn from(pair: SpotPair) -> Self {
        Self::Spot(pair)
    }
}

impl From<ListedOption> for PositionContract {
    fn from(option: ListedOption) -> Self {
        Self::Option(option)
    }
}

impl PositionContract {
    /// The asset P&L is in.
    pub(crate) fn settlement(&self) -> &str {
        match self {
            Self::Perpetual(contract) => contract.settlement(),
            Self::Spot(pair) => pair.quote(),
            Self::Option(option) => &option.terms().quote,
        }
    }

    /// The option held, if it is one.
    pub(crate) fn option(&self) -> Option<&ListedOption> {
        match self {
            Self::Option(option) => Some(option),
            Self::Perpetual(_) | Self::Spot(_) => None,
        }
    }

    /// The signed notional of `quantity` at `price`.
    pub(crate) fn notional(&self, quantity: f64, price: f64) -> f64 {
        match self {
            Self::Perpetual(contract) => contract.notional(quantity, price),
            Self::Spot(_) => quantity * price,
            Self::Option(option) => option.notional(quantity, price),
        }
    }

    /// The value whose change over a move is the P&L; see
    /// [`PerpetualContract::value`]. Equal to the notional for everything but an
    /// inverse perpetual.
    pub(crate) fn value(&self, quantity: f64, price: f64) -> f64 {
        match self {
            Self::Perpetual(contract) => contract.value(quantity, price),
            Self::Spot(_) | Self::Option(_) => self.notional(quantity, price),
        }
    }

    /// The P&L of `quantity` as the price moves from `from` to `to`, in the
    /// settlement asset. An inverse perpetual's is not linear in price, so it
    /// is read from the two notionals.
    pub(crate) fn gain(&self, quantity: f64, from: f64, to: f64) -> f64 {
        if quantity == 0.0 {
            return 0.0;
        }
        match self {
            Self::Perpetual(contract) => contract.gain(quantity, from, to),
            Self::Spot(_) | Self::Option(_) => self.notional(quantity, to - from),
        }
    }

    /// The one price that `kept` units at `old` and `added` units at `new` have
    /// the same P&L from. An inverse perpetual's is a harmonic average.
    pub(crate) fn blend(&self, kept: f64, old: f64, added: f64, new: f64) -> f64 {
        match self {
            // Nothing kept: the new price stands, and no blend is defined.
            Self::Perpetual(_) if kept == 0.0 => new,
            Self::Perpetual(contract) => contract.average(kept, old, added, new),
            Self::Spot(_) | Self::Option(_) => (kept * old + added * new) / (kept + added),
        }
    }

    /// What the contract is on: the base asset for spot.
    pub(crate) fn underlying(&self) -> &str {
        match self {
            Self::Perpetual(contract) => contract.underlying(),
            Self::Spot(pair) => pair.base(),
            Self::Option(option) => &option.terms().underlying,
        }
    }

    /// Units of the underlying per contract.
    pub(crate) fn multiplier(&self) -> f64 {
        match self {
            Self::Perpetual(contract) => contract.multiplier(),
            Self::Spot(_) => 1.0,
            Self::Option(option) => option.terms().multiplier,
        }
    }
}
