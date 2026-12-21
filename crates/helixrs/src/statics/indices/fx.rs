//! FX fixing-index definition — a currency pair plus its fixing conventions.
//!
//! [`FxIndex`] carries only conventions (pair, fixing lag, fixing calendar);
//! observed fixings are market state, stored on the
//! `MarketContext` fixing store under the index's `name` through the same feed
//! pattern as rate fixings. Resolution — a published fixing for elapsed dates,
//! a covered-interest-parity forecast for future dates — is a context concern.
//!
//! For the settlement set the fixing lag equals the pair's spot lag: the rate
//! observed on the fixing date settles on the spot value date. An index is
//! built with [`FxIndex::new`] (Python `Index.fx`); no pair table registers
//! one. A non-deliverable forward names its fixing series by
//! [`FxIndex::canonical_name`] and takes its fixing date from its
//! [`NdfTemplate`](crate::statics::templates::ndf::NdfTemplate), which carries
//! the market's own valuation calendar and fixing lag.

use std::sync::Arc;

use jiff::civil::Date;

use crate::statics::conventions::DayType;

use crate::statics::calendars::Calendar;
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::money::Currency;

/// An FX fixing index: the pair it observes and its settlement (spot)
/// conventions — `fixing_calendar` / `fixing_lag_days`, dating when a spot or
/// forward trade's cash moves, the lag between a fixing and its value date.
#[derive(Clone)]
pub struct FxIndex {
    /// Index identifier — the fixing-store key (canonically `"FX-EURUSD"`).
    pub name: String,
    /// Base currency of the pair (fixings are *quote per 1 base*).
    pub base: Currency,
    /// Quote currency of the pair.
    pub quote: Currency,
    /// The calendar the fixing lag is counted on.
    pub fixing_calendar: Arc<dyn Calendar>,
    /// A second calendar the value date must also be a business day of (the
    /// USD spot rule: count on the pair's centres, settle on a New York
    /// business day). `None` settles on `fixing_calendar` alone.
    pub settlement_calendar: Option<Arc<dyn Calendar>>,
    /// Settlement (spot) lag in business days between fixing date and value
    /// date.
    pub fixing_lag_days: u8,
}

impl std::fmt::Debug for FxIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FxIndex")
            .field("name", &self.name)
            .field("base", &self.base)
            .field("quote", &self.quote)
            .field("fixing_calendar", &self.fixing_calendar.name())
            .field(
                "settlement_calendar",
                &self.settlement_calendar.as_ref().map(|c| c.name()),
            )
            .field("fixing_lag_days", &self.fixing_lag_days)
            .finish()
    }
}

impl FxIndex {
    /// The canonical index identifier for a pair: `"FX-{BASE}{QUOTE}"`.
    pub fn canonical_name(base: &Currency, quote: &Currency) -> String {
        format!("FX-{}{}", base.code(), quote.code())
    }

    /// An index with explicit settlement conventions and the canonical name.
    pub fn new(
        base: Currency,
        quote: Currency,
        fixing_calendar: Arc<dyn Calendar>,
        fixing_lag_days: u8,
    ) -> Self {
        FxIndex {
            name: Self::canonical_name(&base, &quote),
            base,
            quote,
            fixing_calendar,
            settlement_calendar: None,
            fixing_lag_days,
        }
    }

    /// The same index, its value dates also good on `settlement`.
    #[must_use]
    pub fn with_settlement_calendar(mut self, settlement: Arc<dyn Calendar>) -> Self {
        self.settlement_calendar = Some(settlement);
        self
    }

    /// The business days between trade and spot for a pair, either way
    /// round: one for USD/TRY, which the market settles the next day, and
    /// two for every other pair. The one statement of it: the spot store's
    /// dating and an FX-swap pillar's far date both read it.
    #[must_use]
    pub fn spot_lag_days(base: Currency, quote: Currency) -> u8 {
        let codes = [base.code(), quote.code()];
        if codes.contains(&"USD") && codes.contains(&"TRY") {
            1
        } else {
            2
        }
    }

    /// The market's own spot rule for a pair no index was registered for:
    /// the pair's spot lag ([`spot_lag_days`](Self::spot_lag_days)) in
    /// business days counted on the base currency's settlement centre,
    /// settling on a business day of the quote currency's too. `None` where
    /// either currency has no modelled centre.
    #[must_use]
    pub fn market_default(base: Currency, quote: Currency) -> Option<Self> {
        let base_centre = base.settlement_center()?.calendar();
        let quote_centre = quote.settlement_center()?.calendar();
        let lag = Self::spot_lag_days(base, quote);
        Some(Self::new(base, quote, base_centre, lag).with_settlement_calendar(quote_centre))
    }

    /// The six-letter pair symbol, e.g. `"EURUSD"`.
    pub fn pair_code(&self) -> String {
        format!("{}{}", self.base.code(), self.quote.code())
    }

    /// The value (settlement) date for a fixing observed on `fixing_date`: the
    /// fixing lag counted in business days on the fixing calendar, rolled
    /// following onto a business day of that calendar and, when one is set, of
    /// the settlement calendar.
    pub fn value_date(&self, fixing_date: Date) -> Date {
        crate::statics::calendars::apply_lag(
            i32::from(self.fixing_lag_days),
            DayType::Business,
            &*self.fixing_calendar,
            self.settlement_calendar.as_deref(),
            BusinessDayConvention::Following,
            fixing_date,
        )
    }

    /// The **settlement-convention** fixing date for a settlement on
    /// `value_date`: the value date (adjusted preceding onto the fixing
    /// calendar if needed) rolled back the spot lag in business days. Inverse
    /// of [`value_date`](Self::value_date) up to that roll.
    /// This dates a *settlement* fixing (an NDF's netting observation).
    pub fn spot_fixing_date(&self, value_date: Date) -> Date {
        let anchored = self
            .fixing_calendar
            .adjust(value_date, BusinessDayConvention::Preceding);
        self.fixing_calendar
            .add_business_days(anchored, -i64::from(self.fixing_lag_days))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::calendars::lookup;

    /// The market's own rule: EUR/USD off a Wednesday settles the Friday,
    /// and off a Thursday the following Monday.
    #[test]
    fn the_market_default_settles_two_days_on_both_centres() {
        let eurusd = FxIndex::market_default(
            "EUR".parse::<Currency>().unwrap(),
            "USD".parse::<Currency>().unwrap(),
        )
        .expect("both centres modelled");
        assert_eq!(
            eurusd.value_date(Date::new(2025, 1, 15).unwrap()),
            Date::new(2025, 1, 17).unwrap()
        );
        assert_eq!(
            eurusd.value_date(Date::new(2025, 1, 16).unwrap()),
            Date::new(2025, 1, 21).unwrap(),
            "Saturday rolls past the weekend and Martin Luther King Day"
        );
    }

    /// USD/TRY settles the next business day, whichever way the pair is
    /// spelled; every other pair keeps two.
    #[test]
    fn usd_try_settles_one_day_after_trade() {
        let (usd, lira, eur) = (
            "USD".parse::<Currency>().unwrap(),
            "TRY".parse::<Currency>().unwrap(),
            "EUR".parse::<Currency>().unwrap(),
        );
        assert_eq!(FxIndex::spot_lag_days(usd, lira), 1);
        assert_eq!(FxIndex::spot_lag_days(lira, usd), 1);
        assert_eq!(FxIndex::spot_lag_days(eur, usd), 2);
        assert_eq!(FxIndex::spot_lag_days(eur, lira), 2);
        let wednesday = Date::new(2026, 11, 18).unwrap();
        for (base, quote) in [(usd, lira), (lira, usd)] {
            let index = FxIndex::market_default(base, quote).expect("both centres modelled");
            assert_eq!(
                index.value_date(wednesday),
                Date::new(2026, 11, 19).unwrap()
            );
        }
    }

    #[test]
    fn a_settlement_calendar_rolls_the_value_date_past_its_holiday() {
        // EUR/USD fixing Wed 2026-07-01, T+2 on TARGET is Fri 2026-07-03, the
        // observed US Independence Day: settling on New York too rolls to Mon.
        let fixing = Date::new(2026, 7, 1).unwrap();
        let index = FxIndex::new(
            "EUR".parse::<Currency>().unwrap(),
            "USD".parse::<Currency>().unwrap(),
            lookup("EUTA").unwrap(),
            2,
        );
        assert_eq!(index.value_date(fixing), Date::new(2026, 7, 3).unwrap());
        let usd_rule = index.with_settlement_calendar(lookup("USNY").unwrap());
        assert_eq!(usd_rule.value_date(fixing), Date::new(2026, 7, 6).unwrap());
    }
}
