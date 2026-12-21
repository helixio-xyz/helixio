//! Equity options: a call or put on a quoted equity — European, American, or
//! European with a single barrier — valued on the dividend-free forward.

use std::fmt;

use jiff::civil::Date;

use crate::market::context::CollateralSpec;
use crate::models::analytic::{BarrierKind, OptionKind};
use crate::statics::money::Currency;

/// Why an equity option's terms were refused.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum EquityOptionError {
    /// Carry terms given to an option with no barrier.
    CarryWithoutBarrier,
    /// A dividend yield that is not finite.
    CarryYield,
    /// A barrier grid outside 32 to 1024 intervals.
    CarryGrid {
        /// The intervals asked for.
        grid: usize,
    },
    /// A cash dividend dated after the option expires.
    DividendAfterExpiry {
        /// The dividend's date.
        date: Date,
        /// The option's expiry.
        expiry: Date,
    },
    /// A cash dividend that is not a finite, positive amount.
    DividendNotPositive,
    /// A strike that is not finite and strictly positive.
    NonPositiveStrike,
    /// A quantity that is zero or not finite.
    ZeroQuantity,
    /// A barrier level that is not finite and positive, or a rebate that is
    /// negative or not finite.
    MalformedBarrier,
    /// American exercise on a barrier option, which helixio does not value.
    AmericanBarrier,
}

impl fmt::Display for EquityOptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EquityOptionError::CarryWithoutBarrier => {
                write!(
                    f,
                    "carry terms are for a barrier option; this one has no barrier"
                )
            }
            EquityOptionError::CarryYield => write!(f, "a dividend yield must be finite"),
            EquityOptionError::CarryGrid { grid } => {
                write!(f, "a barrier grid has 32 to 1024 intervals, not {grid}")
            }
            EquityOptionError::DividendAfterExpiry { date, expiry } => write!(
                f,
                "a cash dividend on {date} falls after the option's expiry {expiry}"
            ),
            EquityOptionError::DividendNotPositive => {
                write!(f, "a cash dividend must be a finite, positive amount")
            }
            EquityOptionError::NonPositiveStrike => {
                write!(
                    f,
                    "an equity option's strike must be finite and strictly positive"
                )
            }
            EquityOptionError::AmericanBarrier => {
                write!(f, "an equity option is American or has a barrier, not both")
            }
            EquityOptionError::ZeroQuantity => {
                write!(f, "an equity option's quantity must be finite and non-zero")
            }
            EquityOptionError::MalformedBarrier => write!(
                f,
                "an equity option's barrier must be finite and positive and its rebate finite \
                 and non-negative"
            ),
        }
    }
}

impl std::error::Error for EquityOptionError {}

/// A single barrier, monitored continuously from today to expiry.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Barrier {
    /// Where it sits and what touching it does.
    pub kind: BarrierKind,
    /// The barrier level, a price per share.
    pub level: f64,
    /// Paid per share at expiry by a knock-in that never knocked in, or on the
    /// hit by a knock-out.
    pub rebate: f64,
}

/// An option on `quantity` shares of one equity, settled in cash: European
/// (exercised on its expiry, with an optional single barrier) or American.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EquityOption {
    /// The equity's name, as the market quotes its spot and vol surface.
    pub name: String,
    /// The premium and settlement currency.
    pub currency: Currency,
    /// Call or put.
    pub kind: OptionKind,
    /// The strike per share.
    pub strike: f64,
    /// The exercise and payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub expiry: Date,
    /// Shares; negative is short.
    pub quantity: f64,
    /// The discounting collateral.
    pub collateral: CollateralSpec,
    /// A single knock-in or knock-out barrier; `None` is a vanilla.
    pub barrier: Option<Barrier>,
    /// Continuous carry deduction and dated cash dividends for a barrier.
    pub(crate) carry: Option<BarrierCarry>,
    /// European (at expiry) or American (any day to expiry).
    pub exercise: crate::statics::listed_future::ExerciseStyle,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct BarrierCarry {
    pub yield_rate: f64,
    pub dividends: Vec<(i32, f64)>,
    pub grid: usize,
}

impl EquityOption {
    /// Continuous dividend yield (or foreign rate), cash dividends and grid size.
    /// # Errors
    /// [`EquityOptionError`], one variant per cause: no barrier, a yield
    /// that is not finite, a grid outside 32 to 1024 intervals, a dividend
    /// dated after expiry, or one that is not a positive amount.
    pub fn with_barrier_carry(
        mut self,
        yield_rate: f64,
        dividends: Vec<(Date, f64)>,
        grid: usize,
    ) -> Result<Self, EquityOptionError> {
        if self.barrier.is_none() {
            return Err(EquityOptionError::CarryWithoutBarrier);
        }
        if !yield_rate.is_finite() {
            return Err(EquityOptionError::CarryYield);
        }
        if !(32..=1024).contains(&grid) {
            return Err(EquityOptionError::CarryGrid { grid });
        }
        if let Some((date, _)) = dividends.iter().find(|(d, _)| *d > self.expiry) {
            return Err(EquityOptionError::DividendAfterExpiry {
                date: *date,
                expiry: self.expiry,
            });
        }
        if dividends.iter().any(|(_, a)| !a.is_finite() || *a <= 0.) {
            return Err(EquityOptionError::DividendNotPositive);
        }
        let mut dividends: Vec<_> = dividends
            .into_iter()
            .map(|(d, a)| (crate::dates::ordinal(d), a))
            .collect();
        dividends.sort_by_key(|x| x.0);
        self.carry = Some(BarrierCarry {
            yield_rate,
            dividends,
            grid,
        });
        Ok(self)
    }
}

impl EquityOption {
    /// A long or short option on `quantity` shares of `name`, discounted on
    /// the currency's cash collateral.
    ///
    /// # Errors
    /// [`EquityOptionError`] for a non-positive strike or a zero quantity.
    pub fn new(
        name: impl Into<String>,
        currency: Currency,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
        quantity: f64,
    ) -> Result<Self, EquityOptionError> {
        if !(strike.is_finite() && strike > 0.0) {
            return Err(EquityOptionError::NonPositiveStrike);
        }
        if !quantity.is_finite() || quantity == 0.0 {
            return Err(EquityOptionError::ZeroQuantity);
        }
        Ok(EquityOption {
            name: name.into(),
            currency,
            kind,
            strike,
            expiry,
            quantity,
            collateral: CollateralSpec::Currency(currency),
            carry: None,
            barrier: None,
            exercise: crate::statics::listed_future::ExerciseStyle::European,
        })
    }

    /// This option exercisable on any day to expiry.
    ///
    /// # Errors
    /// [`EquityOptionError::AmericanBarrier`] on a barrier option.
    pub fn american(mut self) -> Result<Self, EquityOptionError> {
        if self.barrier.is_some() {
            return Err(EquityOptionError::AmericanBarrier);
        }
        self.exercise = crate::statics::listed_future::ExerciseStyle::American;
        Ok(self)
    }

    /// This option with a single continuously monitored barrier.
    ///
    /// # Errors
    /// [`EquityOptionError::MalformedBarrier`] for a level that is not finite
    /// and positive or a rebate that is negative or not finite;
    /// [`EquityOptionError::AmericanBarrier`] on an American option.
    pub fn with_barrier(
        mut self,
        kind: BarrierKind,
        level: f64,
        rebate: f64,
    ) -> Result<Self, EquityOptionError> {
        if !(level.is_finite() && level > 0.0 && rebate.is_finite() && rebate >= 0.0) {
            return Err(EquityOptionError::MalformedBarrier);
        }
        if self.exercise == crate::statics::listed_future::ExerciseStyle::American {
            return Err(EquityOptionError::AmericanBarrier);
        }
        self.barrier = Some(Barrier {
            kind,
            level,
            rebate,
        });
        Ok(self)
    }
}

impl crate::instruments::Product for EquityOption {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("expiry", self.expiry)]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}
