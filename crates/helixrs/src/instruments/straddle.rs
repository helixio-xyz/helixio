//! A two-option strategy booked as one product — a straddle, or a strangle
//! when the strikes differ: its value is the options' sum and its quote is the
//! one flat vol that reprices them, the way a straddle is quoted.

use crate::instruments::AnyInstrument;
use crate::statics::money::Currency;

/// Why two options cannot be booked as one strategy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StraddleError {
    /// A leg that is neither an FX option nor a European swaption.
    NotAnOption,
    /// Two legs that do not read the same market — two pairs, two currencies,
    /// or a swaption and an FX option.
    MixedStrategy,
}

impl std::fmt::Display for StraddleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StraddleError::NotAnOption => {
                write!(f, "a straddle's legs are FX options or European swaptions")
            }
            StraddleError::MixedStrategy => write!(
                f,
                "a straddle's two legs must be options of one strategy, reading one market"
            ),
        }
    }
}

impl std::error::Error for StraddleError {}

/// Two options of one strategy, valued as their sum.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Straddle {
    /// The first option.
    pub first: AnyInstrument,
    /// The second option.
    pub second: AnyInstrument,
}

impl Straddle {
    /// The pair as one product.
    ///
    /// # Errors
    /// [`StraddleError`] for a leg that is not an FX option or a European
    /// swaption, or two legs that read different markets.
    pub fn new(first: AnyInstrument, second: AnyInstrument) -> Result<Self, StraddleError> {
        use crate::market::context::PricingRiskFactors;
        let option = |i: &AnyInstrument| {
            matches!(
                i,
                AnyInstrument::FxOption(_) | AnyInstrument::EuropeanSwaption(_)
            )
        };
        if !(option(&first) && option(&second)) {
            return Err(StraddleError::NotAnOption);
        }
        let same = match (first.risk_factors(), second.risk_factors()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same {
            return Err(StraddleError::MixedStrategy);
        }
        Ok(Straddle { first, second })
    }
}

impl crate::instruments::Product for Straddle {
    fn currency(&self) -> Currency {
        self.first.currency()
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}
