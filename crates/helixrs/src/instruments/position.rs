//! The contract a position or a package leg holds.

use crate::instruments::listed_option::ListedOption;
use crate::instruments::perpetual::LinearPerpetual;
use crate::instruments::spot::SpotPair;

/// What a position holds: a contract worth its size times its price.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PositionContract {
    /// A linear perpetual future, long or short.
    Perpetual(LinearPerpetual),
    /// An asset owned outright.
    Spot(SpotPair),
    /// A cash-settled option, bought or written.
    Option(ListedOption),
}

impl From<LinearPerpetual> for PositionContract {
    fn from(contract: LinearPerpetual) -> Self {
        Self::Perpetual(contract)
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
            Self::Perpetual(contract) => &contract.terms().settlement,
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

    /// What the contract is on: the base asset for spot.
    pub(crate) fn underlying(&self) -> &str {
        match self {
            Self::Perpetual(contract) => &contract.terms().underlying,
            Self::Spot(pair) => pair.base(),
            Self::Option(option) => &option.terms().underlying,
        }
    }

    /// Units of the underlying per contract.
    pub(crate) fn multiplier(&self) -> f64 {
        match self {
            Self::Perpetual(contract) => contract.terms().multiplier,
            Self::Spot(_) => 1.0,
            Self::Option(option) => option.terms().multiplier,
        }
    }
}
