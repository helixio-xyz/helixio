//! Cash-settled vanilla options with an exact expiry time.
//!
//! An [`EquityOption`](crate::instruments::equity::EquityOption) expires on a
//! date. A [`ListedOption`] expires at an instant, so it keeps its value
//! through its last day. It names no venue.

use std::fmt;

use jiff::Timestamp;

use crate::core::scalar::Scalar;
use crate::models::analytic::{OptionKind, black76};
use crate::qad::SecondOrderForward;

/// Seconds in the 365-day year that option time is measured in.
const YEAR_SECONDS: f64 = 365.0 * 86_400.0;

/// The terms of a [`ListedOption`].
#[derive(Clone, Debug, PartialEq)]
pub struct ListedOptionTerms {
    /// What the option is on, such as `BTC` or `AAPL`.
    pub underlying: String,
    /// The asset premiums, settlement and fees are paid in, and the strike is
    /// quoted in, such as `USDC`.
    pub quote: String,
    /// The strike, per unit of the underlying.
    pub strike: f64,
    /// The instant it expires, as the venue states it.
    pub expiry: Timestamp,
    /// Call or put.
    pub kind: OptionKind,
    /// Units of the underlying per contract.
    pub multiplier: f64,
}

/// A cash-settled call or put with validated terms.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedOption {
    terms: ListedOptionTerms,
}

/// The market an option's model value is read from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionMarket {
    /// When it was observed.
    pub time: Timestamp,
    /// The underlying's forward price for the option's expiry. At expiry, the
    /// price it settles against.
    pub forward: f64,
    /// The lognormal volatility at the option's strike, a decimal per year of
    /// 365 days. Not read at expiry.
    pub vol: f64,
    /// The discount factor to the option's payment.
    pub discount: f64,
}

/// Terms or a market a [`ListedOption`] refuses.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ListedOptionError {
    /// The underlying or quote asset is blank.
    BlankName {
        /// The term left blank.
        term: &'static str,
    },
    /// A term or market input is not a positive finite number. A volatility
    /// may be zero.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// A value was asked for after the option expired.
    Expired {
        /// When it expired.
        expiry: Timestamp,
        /// The time asked for.
        at: Timestamp,
    },
}

impl fmt::Display for ListedOptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlankName { term } => write!(f, "an option's {term} must not be blank"),
            Self::InvalidNumber { input, value } => {
                write!(f, "an option's {input} is not valid, got {value}")
            }
            Self::Expired { expiry, at } => {
                write!(f, "the option expired at {expiry} and has no value at {at}")
            }
        }
    }
}

impl std::error::Error for ListedOptionError {}

impl OptionMarket {
    /// Checks the numbers, not the time.
    pub(crate) fn check(&self) -> Result<(), ListedOptionError> {
        for (input, value, valid) in [
            ("forward", self.forward, self.forward > 0.0),
            ("vol", self.vol, self.vol >= 0.0),
            ("discount", self.discount, self.discount > 0.0),
        ] {
            if !(valid && value.is_finite()) {
                return Err(ListedOptionError::InvalidNumber { input, value });
            }
        }
        Ok(())
    }
}

impl ListedOption {
    /// The option described by `terms`.
    ///
    /// # Errors
    ///
    /// [`ListedOptionError`] for a blank name, or a strike or multiplier that
    /// is not positive and finite.
    pub fn new(terms: ListedOptionTerms) -> Result<Self, ListedOptionError> {
        for (term, name) in [("underlying", &terms.underlying), ("quote", &terms.quote)] {
            if name.trim().is_empty() {
                return Err(ListedOptionError::BlankName { term });
            }
        }
        for (input, value) in [("strike", terms.strike), ("multiplier", terms.multiplier)] {
            if !(value.is_finite() && value > 0.0) {
                return Err(ListedOptionError::InvalidNumber { input, value });
            }
        }
        Ok(Self { terms })
    }

    /// The option's terms.
    #[must_use]
    pub fn terms(&self) -> &ListedOptionTerms {
        &self.terms
    }

    /// The signed value of `quantity` contracts at `price` per unit of the
    /// underlying, in the quote asset.
    #[must_use]
    pub fn notional(&self, quantity: f64, price: f64) -> f64 {
        quantity * self.terms.multiplier * price
    }

    /// Years of 365 days from `at` to expiry, to the nanosecond. Zero at
    /// expiry and negative after it.
    #[must_use]
    pub fn expiry_years(&self, at: Timestamp) -> f64 {
        self.terms.expiry.duration_since(at).as_secs_f64() / YEAR_SECONDS
    }

    /// The Black-76 value of a European option at `at`, per unit of the
    /// underlying. At expiry it is the intrinsic value.
    ///
    /// The time left runs from `at`, not from when `market` was observed.
    ///
    /// # Errors
    ///
    /// [`ListedOptionError::Expired`] after expiry, and
    /// [`ListedOptionError::InvalidNumber`] for a market that is not valid.
    pub fn model_price(
        &self,
        market: &OptionMarket,
        at: Timestamp,
    ) -> Result<f64, ListedOptionError> {
        market.check()?;
        let years = self.expiry_years(at);
        if years < 0.0 {
            return Err(ListedOptionError::Expired {
                expiry: self.terms.expiry,
                at,
            });
        }
        Ok(market.discount * self.undiscounted(market.forward, market.vol, years))
    }

    /// The change in [`model_price`](Self::model_price) per unit change in the
    /// forward. At expiry, where the payoff has a kink, it is the slope on the
    /// side the forward is on.
    ///
    /// # Errors
    ///
    /// As [`model_price`](Self::model_price).
    pub fn delta(&self, market: &OptionMarket, at: Timestamp) -> Result<f64, ListedOptionError> {
        self.model_price(market, at)?;
        let value = self.undiscounted(
            SecondOrderForward::with_derivatives(market.forward, 1.0, 0.0),
            SecondOrderForward::with_derivatives(market.vol, 0.0, 0.0),
            SecondOrderForward::with_derivatives(self.expiry_years(at), 0.0, 0.0),
        );
        Ok(market.discount * value.first_derivative())
    }

    /// Black-76 before discounting, differentiable in the time left too. The
    /// forward must be positive; no time left gives the intrinsic value.
    pub(crate) fn undiscounted<R: Scalar>(&self, forward: R, vol: R, years: R) -> R {
        // √t has no derivative at zero, where no variance is left to lift.
        let deviation = if years.value() > 0.0 {
            vol * years.sqrt()
        } else {
            R::additive_identity()
        };
        black76(forward, self.terms.strike, deviation, 1.0, self.terms.kind)
            .expect("the forward and strike are checked to be positive")
    }
}
