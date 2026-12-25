//! Linear perpetual futures: the contract, apart from any trade or account.
//!
//! A perpetual has no expiry. A linear one is quoted and settled in the same
//! asset, so its value is linear in the price of its underlying. The terms
//! name no venue and no list of supported underlyings: a perpetual on a coin,
//! a share, a commodity or an index is described the same way.
//!
//! The terms are those a value or P&L is read from, and the step a size is
//! checked against. A venue's own instrument record, such as its symbols, price
//! ticks, trading hours, index sources and funding schedule, stays with the
//! caller, who builds a contract from the definition in force on the date.

use std::fmt;

/// The terms of a [`LinearPerpetual`].
#[derive(Clone, Debug, PartialEq)]
pub struct LinearPerpetualTerms {
    /// What the contract is on, such as `BTC` or `AAPL`.
    pub underlying: String,
    /// The asset prices are quoted in, such as `USDC`.
    pub quote: String,
    /// The asset P&L, funding and fees are paid in. A linear contract settles
    /// in its quote asset.
    pub settlement: String,
    /// Units of the underlying per contract.
    pub multiplier: f64,
    /// The smallest step in size, in contracts, where the venue states one.
    pub quantity_increment: Option<f64>,
}

/// A linear perpetual future with validated terms.
#[derive(Clone, Debug, PartialEq)]
pub struct LinearPerpetual {
    terms: LinearPerpetualTerms,
}

/// Terms or a size a [`LinearPerpetual`] refuses.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PerpetualError {
    /// The underlying, quote or settlement asset is blank.
    BlankName {
        /// The term left blank.
        term: &'static str,
    },
    /// The multiplier or quantity increment is not a positive finite number.
    NotPositive {
        /// The term refused.
        term: &'static str,
        /// The value given.
        value: f64,
    },
    /// The contract settles in an asset other than its quote, so it is not
    /// linear.
    SettlementNotQuote {
        /// The quote asset.
        quote: String,
        /// The settlement asset.
        settlement: String,
    },
    /// A size is not finite.
    QuantityNotFinite {
        /// The size given.
        quantity: f64,
    },
    /// A size is not a whole number of quantity increments.
    OffIncrement {
        /// The size given.
        quantity: f64,
        /// The contract's quantity increment.
        increment: f64,
    },
}

impl fmt::Display for PerpetualError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlankName { term } => write!(f, "a perpetual's {term} must not be blank"),
            Self::NotPositive { term, value } => write!(
                f,
                "a perpetual's {term} must be a positive finite number, got {value}"
            ),
            Self::SettlementNotQuote { quote, settlement } => write!(
                f,
                "a linear perpetual settles in its quote asset, got quote {quote} and settlement \
                 {settlement}; inverse and quanto contracts are not supported"
            ),
            Self::QuantityNotFinite { quantity } => {
                write!(
                    f,
                    "a perpetual quantity must be a finite number, got {quantity}"
                )
            }
            Self::OffIncrement {
                quantity,
                increment,
            } => write!(
                f,
                "quantity {quantity} is not a whole number of increments of {increment}"
            ),
        }
    }
}

impl std::error::Error for PerpetualError {}

impl LinearPerpetual {
    /// The contract described by `terms`.
    ///
    /// # Errors
    ///
    /// [`PerpetualError`] for a blank name, a multiplier or increment that is
    /// not positive and finite, or a settlement asset other than the quote.
    pub fn new(terms: LinearPerpetualTerms) -> Result<Self, PerpetualError> {
        for (term, name) in [
            ("underlying", &terms.underlying),
            ("quote", &terms.quote),
            ("settlement", &terms.settlement),
        ] {
            if name.trim().is_empty() {
                return Err(PerpetualError::BlankName { term });
            }
        }
        for (term, value) in [
            ("multiplier", Some(terms.multiplier)),
            ("quantity increment", terms.quantity_increment),
        ] {
            if let Some(value) = value
                && !(value.is_finite() && value > 0.0)
            {
                return Err(PerpetualError::NotPositive { term, value });
            }
        }
        if terms.quote != terms.settlement {
            return Err(PerpetualError::SettlementNotQuote {
                quote: terms.quote,
                settlement: terms.settlement,
            });
        }
        Ok(Self { terms })
    }

    /// The contract's terms.
    #[must_use]
    pub fn terms(&self) -> &LinearPerpetualTerms {
        &self.terms
    }

    /// Accepts a signed size, positive for long, that is finite and a whole
    /// number of quantity increments.
    ///
    /// # Errors
    ///
    /// [`PerpetualError::QuantityNotFinite`] or [`PerpetualError::OffIncrement`].
    pub fn check_quantity(&self, quantity: f64) -> Result<(), PerpetualError> {
        if !quantity.is_finite() {
            return Err(PerpetualError::QuantityNotFinite { quantity });
        }
        if let Some(increment) = self.terms.quantity_increment {
            let steps = quantity / increment;
            // Decimal sizes are not exact in binary, so allow for the rounding
            // of the division but not for a visible fraction of a step.
            let tolerance = (steps.abs() * 4.0 * f64::EPSILON).max(1e-6);
            if (steps - steps.round()).abs() > tolerance {
                return Err(PerpetualError::OffIncrement {
                    quantity,
                    increment,
                });
            }
        }
        Ok(())
    }

    /// The signed notional of `quantity` contracts at `price`, in the
    /// settlement asset.
    #[must_use]
    pub fn notional(&self, quantity: f64, price: f64) -> f64 {
        quantity * self.terms.multiplier * price
    }
}
