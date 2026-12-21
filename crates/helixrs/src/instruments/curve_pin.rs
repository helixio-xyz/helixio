//! A calibration target on a curve's own reading.
//!
//! Every other calibration instrument is a trade whose value the ladder drives to its quote; a
//! curve pin is the curve itself asked to take a stated reading at a date
//! — a discount factor, or a continuously compounded zero rate. It is quoted
//! as a **price** whose money per quote is one: the ladder solves the pillar
//! so the reading equals the quote, and the provenance Jacobian is then the
//! identity row a pinned node has.

use jiff::civil::Date;

use crate::core::vocabulary::impl_vocabulary;
use crate::statics::money::Currency;

/// Which reading of the curve a [`CurvePin`] states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CurveReading {
    /// The discount factor to the date.
    DiscountFactor,
    /// The continuously compounded zero rate to the date, on the curve's own
    /// year fraction; zero at or before the reference date.
    ZeroRate,
}

impl_vocabulary! {
    CurveReading, "curve reading";
    DiscountFactor => "discount_factor", ["df"];
    ZeroRate       => "zero_rate", ["zero"];
}

/// A curve's reading at a date, as an instrument: its value *is* the reading
/// on the discount curve pinned under `currency`'s cash collateral.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CurvePin {
    /// The currency whose cash-collateral discount curve is read.
    pub currency: Currency,
    /// The date the reading is taken at.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// Which reading.
    pub reading: CurveReading,
}

impl crate::instruments::Product for CurvePin {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // A reading of a curve pays nothing at all.
        None
    }
}

impl CurvePin {
    /// The `reading` of `currency`'s discount curve at `date`.
    #[must_use]
    pub fn new(currency: Currency, date: Date, reading: CurveReading) -> Self {
        CurvePin {
            currency,
            date,
            reading,
        }
    }
}
