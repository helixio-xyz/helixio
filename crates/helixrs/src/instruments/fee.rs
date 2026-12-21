//! A standalone fee: one known amount paid or received on a date — the way an
//! upfront is attached to a structure.

use jiff::civil::Date;

use crate::market::context::CollateralSpec;
use crate::statics::money::Currency;

/// One dated payment of a known amount, positive when received.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Fee {
    /// The payment currency.
    pub currency: Currency,
    /// The payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub payment_date: Date,
    /// The amount, positive received and negative paid.
    pub amount: f64,
    /// The discounting collateral.
    pub collateral: CollateralSpec,
}

impl Fee {
    /// A fee of `amount` (positive received) on `payment_date`, discounted on
    /// the currency's cash collateral.
    #[must_use]
    pub fn new(currency: Currency, payment_date: Date, amount: f64) -> Self {
        Fee {
            currency,
            payment_date,
            amount,
            collateral: CollateralSpec::Currency(currency),
        }
    }

    /// This fee under a CSA posting `collateral`: its own key where that is
    /// the fee's currency, the fee's currency under `collateral` otherwise — a
    /// USD fee under a EUR CSA discounts on `USD-CSA-EUR`, as the trade it is
    /// attached to does.
    #[must_use]
    pub fn with_csa(mut self, collateral: Currency) -> Self {
        self.collateral = CollateralSpec::under_csa(self.currency, collateral);
        self
    }

    /// This fee facing `counterparty`: collateralised under its CSA.
    #[must_use]
    pub fn with_counterparty(
        mut self,
        counterparty: &crate::statics::counterparty::Counterparty,
    ) -> Self {
        self.collateral = counterparty.collateral_for(self.currency);
        self
    }
}

impl crate::instruments::Product for Fee {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("payment", self.payment_date)]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<Date> {
        Some(self.payment_date)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::counterparty::Counterparty;
    use crate::statics::templates::xccy::CsaSpec;

    fn fee() -> Fee {
        let usd: Currency = "USD".parse().expect("a currency");
        let date = Date::new(2027, 3, 15).expect("a date");
        Fee::new(usd, date, -250_000.0)
    }

    #[test]
    fn a_fee_discounts_on_its_currency_unless_a_csa_is_stated() {
        let usd: Currency = "USD".parse().expect("a currency");
        let eur: Currency = "EUR".parse().expect("a currency");
        assert_eq!(fee().collateral, CollateralSpec::Currency(usd));
        assert_eq!(
            fee().with_csa(usd).collateral,
            CollateralSpec::Currency(usd)
        );
        assert_eq!(
            fee().with_csa(eur).collateral,
            CollateralSpec::Named("USD-CSA-EUR".to_owned())
        );
    }

    #[test]
    fn a_fee_facing_a_counterparty_takes_its_csa() {
        let acme = Counterparty::new("ACME", CsaSpec::on("EUR-ESTR").expect("a CSA"));
        assert_eq!(
            fee().with_counterparty(&acme).collateral,
            CollateralSpec::Named("USD-CSA-EUR".to_owned())
        );
    }
}
