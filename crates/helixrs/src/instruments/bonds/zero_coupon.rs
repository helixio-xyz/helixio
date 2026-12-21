//! The zero-coupon bond: one payment, and three numbers all called "the yield".
//!
//! Valuing a zero is a single discount factor. What a zero *is* is a quote
//! problem: the **discount yield** is taken on the face and the
//! **money-market yield** on the price, so they are different quantities
//! carrying the same word, and a **bond-equivalent yield** is a third — the
//! compounded yield that makes a zero comparable with a coupon note rather than
//! with another discount quote. Getting the valuation right and the conversions
//! absent would close none of what a zero is traded on.
//!
//! # The convention is the security master's
//!
//! A zero takes its quote convention from the registered calculation method for
//! its security, never from a constructor argument. French BTFs quote on simple
//! interest because [`VendorCalcMethod`] code 108 says they do; Japanese JTDBs
//! (127) likewise; Norwegian government zeros (273) quote on an annual compound
//! basis. A zero that took its own convention would let a caller contradict the
//! master and still price.
//!
//! What the method does **not** give is the accrual basis: all three discount rows
//! carry `coupon_day_count: None`, which the registry's own comment says means
//! *the static's own day count is preserved* — the zero-coupon families whose
//! basis is bond-specific. So the day count is per-security data and is passed;
//! the quote convention is not.

use jiff::civil::Date;

use crate::market::context::CollateralSpec;
use crate::statics::calc_methods::{CalcMethodError, VendorCalcMethod, YieldQuoteMethod};
use crate::statics::conventions::{Compounding, Frequency, RateConvention};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// A short-dated zero-coupon government security quoted on a discount basis.
///
/// It holds the discount yield, because that is what the contract is struck on;
/// the price and the other two quotes are read off it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ZeroCouponBond {
    /// The zero's currency.
    pub currency: Currency,
    /// What the zero is discounted against. A zero names no index and no
    /// spread: this is the only curve it reads.
    pub collateral: CollateralSpec,
    /// The date the quote is struck from — the settlement the discount accrues
    /// over.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub settlement: Date,
    /// The date the face is paid.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// The face amount paid at maturity.
    pub face: f64,
    /// The discount yield, as a decimal, **on the face**.
    pub discount_yield: f64,
    /// The accrual day count. Per-security data: the registered method for
    /// every discount row declines to impose one.
    pub day_count: DayCountFraction,
    /// The vendor calc-type code the conventions were resolved from, kept so a
    /// zero can say which row it books under.
    pub calc_method: u16,
    /// The quote convention, **resolved from** `calc_method` rather than
    /// supplied.
    pub quote_method: YieldQuoteMethod,
    /// `+1` holds the zero; `−1` is short.
    pub position: crate::core::sides::Position,
}

impl crate::instruments::Product for ZeroCouponBond {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // A zero pays its face once and accrues no coupon.
        None
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        Some(self.maturity)
    }
}

/// The bond-equivalent yield's own basis: semi-annual compounding on ACT/365F.
///
/// This is the coupon-note convention a zero is compared *against*, and it is
/// deliberately not the zero's own quote convention — a market that quotes its
/// zeros differently is read through [`ZeroCouponBond::quoted_yield`], which comes from
/// the registered method. Both are available because they answer different
/// questions, and naming them apart is what stops one being read as the other.
const BOND_EQUIVALENT: RateConvention = RateConvention {
    day_count: DayCountFraction::Act365Fixed,
    compounding: Compounding::Compounded,
    frequency: Frequency::SemiAnnual,
};

impl ZeroCouponBond {
    /// A zero booked under the registered calculation method `calc_method`.
    ///
    /// # Errors
    /// [`CalcMethodError`] if the code is not in the registry, or if it is a
    /// row that imposes a coupon basis — a zero has no coupon, so a method that
    /// books one is not a zero's method, and the refusal names the code rather
    /// than pricing a note's convention onto a discount security.
    pub fn new(
        currency: Currency,
        calc_method: u16,
        settlement: Date,
        maturity: Date,
        face: f64,
        discount_yield: f64,
        day_count: DayCountFraction,
    ) -> Result<Self, CalcMethodError> {
        let method = VendorCalcMethod::from_code(calc_method)?;
        if method.conventions.coupon_day_count.is_some() {
            return Err(CalcMethodError::UnimplementedCapability {
                instrument_id: method.name.to_owned(),
                capability: "a coupon accrual basis on a zero-coupon bond, which pays no coupon",
            });
        }
        Ok(Self {
            currency,
            collateral: CollateralSpec::Currency(currency),
            settlement,
            maturity,
            face,
            discount_yield,
            day_count,
            calc_method,
            quote_method: method.conventions.quote_method,
            position: crate::core::sides::Position::Long,
        })
    }

    /// The short side.
    #[must_use]
    pub fn with_position(mut self, position: crate::core::sides::Position) -> Self {
        self.position = position;
        self
    }

    /// The year fraction the discount is taken over, on the zero's own basis.
    #[must_use]
    pub fn year_fraction(&self) -> f64 {
        self.day_count.year_fraction(self.settlement, self.maturity)
    }

    /// The price per unit of face: `1 − d·τ`.
    ///
    /// **On the face**, which is what makes a discount yield not a yield: the
    /// discount is subtracted from what is repaid, not earned on what is paid.
    #[must_use]
    pub fn price(&self) -> f64 {
        1.0 - self.discount_yield * self.year_fraction()
    }

    /// The discount yield a price implies: `(1 − P)/τ`, on the face.
    #[must_use]
    pub fn discount_yield_from_price(&self, price: f64) -> f64 {
        let tau = self.year_fraction();
        if tau <= 0.0 {
            return 0.0;
        }
        (1.0 - price) / tau
    }

    /// The money-market yield at this zero's price: `(1 − P)/(P·τ)`.
    ///
    /// **On the price** — what a lender of `P` earns — which is why it exceeds
    /// the discount yield at the same price whenever the zero trades below par.
    /// Computed through the crate's own rate/discount-factor conversion rather
    /// than by writing the ratio out again.
    #[must_use]
    pub fn money_market_yield(&self) -> f64 {
        self.money_market_yield_from_price(self.price())
    }

    /// The money-market yield a price implies.
    #[must_use]
    pub fn money_market_yield_from_price(&self, price: f64) -> f64 {
        RateConvention::new(self.day_count, Compounding::Simple, Frequency::Annual)
            .rate_from_discount(price, self.year_fraction())
    }

    /// The price a money-market yield implies — the inverse of
    /// [`money_market_yield_from_price`](Self::money_market_yield_from_price).
    #[must_use]
    pub fn price_from_money_market_yield(&self, rate: f64) -> f64 {
        RateConvention::new(self.day_count, Compounding::Simple, Frequency::Annual)
            .discount_from_rate(rate, self.year_fraction())
    }

    /// The bond-equivalent yield: the semi-annually compounded ACT/365F yield
    /// that reprices the zero, so it stands beside a coupon note's yield.
    #[must_use]
    pub fn bond_equivalent_yield(&self) -> f64 {
        self.bond_equivalent_yield_from_price(self.price())
    }

    /// The bond-equivalent yield a price implies.
    #[must_use]
    pub fn bond_equivalent_yield_from_price(&self, price: f64) -> f64 {
        BOND_EQUIVALENT.rate_from_discount(price, self.bond_equivalent_tau())
    }

    /// The price a bond-equivalent yield implies.
    #[must_use]
    pub fn price_from_bond_equivalent_yield(&self, yield_: f64) -> f64 {
        BOND_EQUIVALENT.discount_from_rate(yield_, self.bond_equivalent_tau())
    }

    /// The quoted yield under the **registered** convention: the money-market yield
    /// where the method quotes simple interest, the compounded yield where it
    /// quotes compound.
    ///
    /// This is the number the market prints. It reads the method rather than a
    /// list written here, so a row whose convention is corrected in the registry
    /// changes this without anything in this file moving.
    #[must_use]
    pub fn quoted_yield(&self) -> f64 {
        self.quote_convention()
            .rate_from_discount(self.price(), self.year_fraction())
    }

    /// The price the quoted yield implies, under the same registered
    /// convention.
    #[must_use]
    pub fn price_from_quoted_yield(&self, yield_: f64) -> f64 {
        self.quote_convention()
            .discount_from_rate(yield_, self.year_fraction())
    }

    /// The rate convention the registered method resolves to.
    ///
    /// The three quote methods a discount row can carry map onto compounding; the
    /// two that describe a coupon bond's own kernels are not reachable from a
    /// discount row and compound like the default rather than being turned away
    /// here, where a refusal would be about a row that cannot occur.
    fn quote_convention(&self) -> RateConvention {
        let compounding = match self.quote_method {
            YieldQuoteMethod::SimpleInterest => Compounding::Simple,
            YieldQuoteMethod::Compound
            | YieldQuoteMethod::FinalPeriodSimple
            | YieldQuoteMethod::JapaneseSimple
            | YieldQuoteMethod::TreasuryBill
            | YieldQuoteMethod::StreetFinalSimple
            | YieldQuoteMethod::AnnualCompound => Compounding::Compounded,
        };
        RateConvention::new(self.day_count, compounding, Frequency::Annual)
    }

    /// The year fraction the bond-equivalent yield is annualised over — on its
    /// own ACT/365F basis, never the zero's.
    fn bond_equivalent_tau(&self) -> f64 {
        DayCountFraction::Act365Fixed.year_fraction(self.settlement, self.maturity)
    }
}
