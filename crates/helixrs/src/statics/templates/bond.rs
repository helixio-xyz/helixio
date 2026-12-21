//! Outright-bond templates — the `bond` group.
//!
//! A bond template is a **market-convention bundle**, not a security: coupon,
//! schedule, day-count, and callability all come from the [`BondStatic`] the
//! product resolves by ISIN through the context's `Securities`. The template
//! supplies only what the static does not carry — the settlement calendar, the
//! settlement lag, and the market's quote units.
//!
//! [`BondStatic`]: crate::statics::securities::BondStatic

use std::sync::Arc;

use crate::statics::calendars::{BusinessCenter, Calendar, MarketCalendar};
use crate::statics::securities::QuoteUnits;

/// The market conventions of an outright-bond product: how a resolved security
/// settles and quotes in its market. Builder-style overrides for non-standard
/// bilateral terms.
#[derive(Clone)]
pub struct BondTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// Settlement calendar (the bond market's, not the currency's trading one).
    pub calendar: Arc<dyn Calendar>,
    /// Settlement lag in business days on `calendar` (e.g. T+1 UST, T+2 EGB).
    pub settlement_days: u16,
    /// The market's price quote units (per 100 face for cash bonds).
    pub quote_units: QuoteUnits,
}

impl BondTemplate {
    /// Overrides the settlement lag (business days).
    #[must_use]
    pub fn with_settlement_days(mut self, days: u16) -> Self {
        self.settlement_days = days;
        self
    }

    /// Overrides the settlement calendar.
    #[must_use]
    pub fn with_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
        self.calendar = calendar;
        self
    }
}

/// Builds a `bond` template. `name` doubles as the registry code.
fn bond_template(name: &str, calendar: Arc<dyn Calendar>, settlement_days: u16) -> BondTemplate {
    BondTemplate {
        name: name.to_string(),
        calendar,
        settlement_days,
        quote_units: QuoteUnits::PercentOfPar,
    }
}

templates! {
    group = "bond",
    variant = Bond,
    ty = BondTemplate,
    builder = bond_template,
    table = BOND_TEMPLATES,
    {
        // Regular-way Treasury settlement is the next business day on the
        // SIFMA government-securities calendar (SIFMA holiday recommendations).
        ust = "BOND-UST" => (MarketCalendar::UsnyGovbond.calendar(), 1),
        // EU CSDR (Regulation (EU) No 909/2014) Art. 5(2): T+2 at the latest
        // for transferable securities traded on a trading venue.
        eur_govt = "BOND-EUR-GOVT" => (BusinessCenter::Euta.calendar(), 2),
        // SEC Exchange Act Rule 15c6-1 as amended (Release 34-96930): T+1 for
        // corporate bonds from its compliance date, 28 May 2024.
        corp_us = "BOND-CORP-US" => (BusinessCenter::Usny.calendar(), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::Date;

    #[test]
    fn variants_carry_settlement_conventions() {
        let t = ust();
        assert_eq!(t.name, "BOND-UST");
        assert_eq!(t.settlement_days, 1);
        assert_eq!(t.quote_units, QuoteUnits::PercentOfPar);
        assert_eq!(eur_govt().settlement_days, 2);
        assert_eq!(corp_us().settlement_days, 1);
        for (t, calendar) in [
            (ust(), "USNY.GOVBOND"),
            (eur_govt(), "EUTA"),
            (corp_us(), "USNY"),
        ] {
            assert_eq!(t.calendar.name(), calendar, "{}", t.name);
        }
    }

    #[test]
    fn corporate_trade_settles_next_new_york_business_day() {
        let t = corp_us();
        let friday = Date::new(2026, 10, 9).unwrap();
        // Monday 2026-10-12 is Columbus Day on USNY.
        let settles = t
            .calendar
            .add_business_days(friday, i64::from(t.settlement_days));
        assert_eq!(settles, Date::new(2026, 10, 13).unwrap());
    }
}
