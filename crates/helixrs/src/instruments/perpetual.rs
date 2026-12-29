//! Perpetual futures: the contract, apart from any trade or account.
//!
//! A perpetual has no expiry. What its P&L is depends on the asset it settles
//! in, with `q` contracts, `m` the multiplier and prices in the quote asset:
//!
//! | Contract | Settles in | `m` is | P&L from `a` to `b` |
//! |---|---|---|---|
//! | [`LinearPerpetual`] | the quote asset | units of the underlying | `q m (b − a)` |
//! | [`InversePerpetual`] | the underlying | units of the quote asset | `q m (1/a − 1/b)` |
//! | [`QuantoPerpetual`] | a third asset | units of the underlying | `q m (b − a) x` |
//!
//! `x` is a rate the contract fixes, in units of the settlement asset per unit
//! of the quote asset. It is no market rate and never moves. The terms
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
    /// A quanto contract settles in its quote asset or its underlying, so it
    /// is not a quanto.
    SettlementNotThird {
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
                 {settlement}; see InversePerpetual and QuantoPerpetual for others"
            ),
            Self::SettlementNotThird { settlement } => write!(
                f,
                "a quanto perpetual settles in an asset other than its quote and underlying, got \
                 {settlement}"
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
        check_terms(
            &[
                ("underlying", &terms.underlying),
                ("quote", &terms.quote),
                ("settlement", &terms.settlement),
            ],
            &[
                ("multiplier", Some(terms.multiplier)),
                ("quantity increment", terms.quantity_increment),
            ],
        )?;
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
        check_increment(quantity, self.terms.quantity_increment)
    }

    /// The signed notional of `quantity` contracts at `price`, in the
    /// settlement asset.
    #[must_use]
    pub fn notional(&self, quantity: f64, price: f64) -> f64 {
        quantity * self.terms.multiplier * price
    }
}

fn check_terms(
    names: &[(&'static str, &String)],
    numbers: &[(&'static str, Option<f64>)],
) -> Result<(), PerpetualError> {
    for &(term, name) in names {
        if name.trim().is_empty() {
            return Err(PerpetualError::BlankName { term });
        }
    }
    for &(term, value) in numbers {
        if let Some(value) = value
            && !(value.is_finite() && value > 0.0)
        {
            return Err(PerpetualError::NotPositive { term, value });
        }
    }
    Ok(())
}

fn check_increment(quantity: f64, increment: Option<f64>) -> Result<(), PerpetualError> {
    if !quantity.is_finite() {
        return Err(PerpetualError::QuantityNotFinite { quantity });
    }
    if let Some(increment) = increment {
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

/// The terms of an [`InversePerpetual`]. It settles in its underlying.
#[derive(Clone, Debug, PartialEq)]
pub struct InversePerpetualTerms {
    /// What the contract is on and pays in, such as `BTC`.
    pub underlying: String,
    /// The asset prices are quoted in, such as `USD`.
    pub quote: String,
    /// Units of the quote asset per contract.
    pub multiplier: f64,
    /// The smallest step in size, in contracts, where the venue states one.
    pub quantity_increment: Option<f64>,
}

/// A perpetual future worth a fixed amount of its quote asset, which pays in
/// its underlying.
///
/// Currency exposure: the P&L is paid in the underlying, so a realised amount
/// in the underlying depends only on the entry and exit prices. An open
/// position's amount in the underlying also moves with its mark, because the
/// mark is the contract's price. A caller who reads it in the quote asset
/// multiplies it by the underlying's price at that time.
#[derive(Clone, Debug, PartialEq)]
pub struct InversePerpetual {
    terms: InversePerpetualTerms,
}

impl InversePerpetual {
    /// The contract described by `terms`.
    ///
    /// # Errors
    ///
    /// [`PerpetualError`] for a blank name, or a multiplier or increment that is
    /// not positive and finite.
    pub fn new(terms: InversePerpetualTerms) -> Result<Self, PerpetualError> {
        check_terms(
            &[("underlying", &terms.underlying), ("quote", &terms.quote)],
            &[
                ("multiplier", Some(terms.multiplier)),
                ("quantity increment", terms.quantity_increment),
            ],
        )?;
        Ok(Self { terms })
    }

    /// The contract's terms.
    #[must_use]
    pub fn terms(&self) -> &InversePerpetualTerms {
        &self.terms
    }

    /// Accepts a signed size as [`LinearPerpetual::check_quantity`] does.
    ///
    /// # Errors
    ///
    /// [`PerpetualError::QuantityNotFinite`] or [`PerpetualError::OffIncrement`].
    pub fn check_quantity(&self, quantity: f64) -> Result<(), PerpetualError> {
        check_increment(quantity, self.terms.quantity_increment)
    }

    /// The signed notional of `quantity` contracts at `price`, in the
    /// underlying. It falls as the price rises.
    #[must_use]
    pub fn notional(&self, quantity: f64, price: f64) -> f64 {
        quantity * self.terms.multiplier / price
    }
}

/// The terms of a [`QuantoPerpetual`].
#[derive(Clone, Debug, PartialEq)]
pub struct QuantoPerpetualTerms {
    /// What the contract is on, such as `ETH`.
    pub underlying: String,
    /// The asset prices are quoted in, such as `USD`.
    pub quote: String,
    /// The asset P&L, funding and fees are paid in, such as `BTC`.
    pub settlement: String,
    /// Units of the underlying per contract.
    pub multiplier: f64,
    /// Units of the settlement asset paid per unit of the quote asset, fixed by
    /// the contract.
    pub conversion_rate: f64,
    /// The smallest step in size, in contracts, where the venue states one.
    pub quantity_increment: Option<f64>,
}

/// A perpetual future that pays in a third asset at a rate the contract fixes.
///
/// Currency exposure: the P&L in the settlement asset is fixed by the contract's
/// rate, so a move in the market rate between the settlement and the quote asset
/// does not change it. A caller who reads it in the quote asset multiplies it by
/// the market rate at that time, and only that value moves with the market rate.
#[derive(Clone, Debug, PartialEq)]
pub struct QuantoPerpetual {
    terms: QuantoPerpetualTerms,
}

impl QuantoPerpetual {
    /// The contract described by `terms`.
    ///
    /// # Errors
    ///
    /// [`PerpetualError`] for a blank name, a multiplier, rate or increment that
    /// is not positive and finite, or a settlement asset that is the quote or
    /// the underlying.
    pub fn new(terms: QuantoPerpetualTerms) -> Result<Self, PerpetualError> {
        check_terms(
            &[
                ("underlying", &terms.underlying),
                ("quote", &terms.quote),
                ("settlement", &terms.settlement),
            ],
            &[
                ("multiplier", Some(terms.multiplier)),
                ("conversion rate", Some(terms.conversion_rate)),
                ("quantity increment", terms.quantity_increment),
            ],
        )?;
        if terms.settlement == terms.quote || terms.settlement == terms.underlying {
            return Err(PerpetualError::SettlementNotThird {
                settlement: terms.settlement,
            });
        }
        Ok(Self { terms })
    }

    /// The contract's terms.
    #[must_use]
    pub fn terms(&self) -> &QuantoPerpetualTerms {
        &self.terms
    }

    /// Accepts a signed size as [`LinearPerpetual::check_quantity`] does.
    ///
    /// # Errors
    ///
    /// [`PerpetualError::QuantityNotFinite`] or [`PerpetualError::OffIncrement`].
    pub fn check_quantity(&self, quantity: f64) -> Result<(), PerpetualError> {
        check_increment(quantity, self.terms.quantity_increment)
    }

    /// The signed notional of `quantity` contracts at `price`, in the
    /// settlement asset at the contract's rate.
    #[must_use]
    pub fn notional(&self, quantity: f64, price: f64) -> f64 {
        quantity * self.terms.multiplier * self.terms.conversion_rate * price
    }
}

/// Any perpetual a [`PerpetualLedger`](crate::PerpetualLedger) can hold.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PerpetualContract {
    /// It settles in its quote asset.
    Linear(LinearPerpetual),
    /// It settles in its underlying.
    Inverse(InversePerpetual),
    /// It settles in a third asset at a fixed rate.
    Quanto(QuantoPerpetual),
}

impl From<LinearPerpetual> for PerpetualContract {
    fn from(contract: LinearPerpetual) -> Self {
        Self::Linear(contract)
    }
}

impl From<InversePerpetual> for PerpetualContract {
    fn from(contract: InversePerpetual) -> Self {
        Self::Inverse(contract)
    }
}

impl From<QuantoPerpetual> for PerpetualContract {
    fn from(contract: QuantoPerpetual) -> Self {
        Self::Quanto(contract)
    }
}

impl PerpetualContract {
    /// The asset P&L, funding and fees are paid in.
    #[must_use]
    pub fn settlement(&self) -> &str {
        match self {
            Self::Linear(c) => &c.terms.settlement,
            Self::Inverse(c) => &c.terms.underlying,
            Self::Quanto(c) => &c.terms.settlement,
        }
    }

    /// What the contract is on, such as `BTC` or `AAPL`.
    #[must_use]
    pub fn underlying(&self) -> &str {
        match self {
            Self::Linear(c) => &c.terms.underlying,
            Self::Inverse(c) => &c.terms.underlying,
            Self::Quanto(c) => &c.terms.underlying,
        }
    }

    /// The contract's multiplier, in the units its kind gives it.
    #[must_use]
    pub fn multiplier(&self) -> f64 {
        match self {
            Self::Linear(c) => c.terms.multiplier,
            Self::Inverse(c) => c.terms.multiplier,
            Self::Quanto(c) => c.terms.multiplier,
        }
    }

    /// The smallest step in size, in contracts, where there is one.
    #[must_use]
    pub fn quantity_increment(&self) -> Option<f64> {
        match self {
            Self::Linear(c) => c.terms.quantity_increment,
            Self::Inverse(c) => c.terms.quantity_increment,
            Self::Quanto(c) => c.terms.quantity_increment,
        }
    }

    /// Accepts a signed size as [`LinearPerpetual::check_quantity`] does.
    ///
    /// # Errors
    ///
    /// [`PerpetualError::QuantityNotFinite`] or [`PerpetualError::OffIncrement`].
    pub fn check_quantity(&self, quantity: f64) -> Result<(), PerpetualError> {
        check_increment(quantity, self.quantity_increment())
    }

    /// The signed notional of `quantity` contracts at `price`, in the
    /// settlement asset.
    #[must_use]
    pub fn notional(&self, quantity: f64, price: f64) -> f64 {
        match self {
            Self::Linear(c) => c.notional(quantity, price),
            Self::Inverse(c) => c.notional(quantity, price),
            Self::Quanto(c) => c.notional(quantity, price),
        }
    }

    /// The quantity whose change over a move is the P&L, in the settlement asset.
    /// It is the notional, except for an inverse contract: its P&L from `a` to
    /// `b` is the fall in its notional, so its value is the notional's negative.
    pub(crate) fn value(&self, quantity: f64, price: f64) -> f64 {
        if quantity == 0.0 {
            // An inverse notional at a zero price is 0/0; a flat size is worth 0.
            return 0.0;
        }
        match self {
            Self::Inverse(_) => -self.notional(quantity, price),
            Self::Linear(_) | Self::Quanto(_) => self.notional(quantity, price),
        }
    }

    /// The P&L of `quantity` contracts as the price moves between two levels, in
    /// the settlement asset.
    #[must_use]
    pub fn gain(&self, quantity: f64, from: f64, to: f64) -> f64 {
        match self {
            Self::Linear(_) | Self::Quanto(_) => self.notional(quantity, to - from),
            Self::Inverse(_) => self.notional(quantity, from) - self.notional(quantity, to),
        }
    }

    /// The one price that `kept` contracts from `old` and `added` from `new`
    /// have the same P&L from. An inverse contract's is a harmonic average.
    pub(crate) fn average(&self, kept: f64, old: f64, added: f64, new: f64) -> f64 {
        match self {
            Self::Linear(_) | Self::Quanto(_) => (kept * old + added * new) / (kept + added),
            Self::Inverse(_) => (kept + added) / (kept / old + added / new),
        }
    }

    /// Settlement asset paid per contract for one unit of a funding index.
    pub(crate) fn funding_multiplier(&self) -> f64 {
        match self {
            Self::Linear(_) | Self::Inverse(_) => self.multiplier(),
            Self::Quanto(c) => c.terms.multiplier * c.terms.conversion_rate,
        }
    }

    /// Whether funding is charged on the reciprocal of the price.
    pub(crate) fn is_inverse(&self) -> bool {
        matches!(self, Self::Inverse(_))
    }
}
