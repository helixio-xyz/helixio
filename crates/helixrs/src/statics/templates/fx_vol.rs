//! FX vol templates — the `fx` group's `FX vol` family.
//!
//! An FX vol template holds how one currency pair's interbank options market
//! quotes its smile: which delta it means by "25-delta", which ATM, which
//! butterfly, which numbers it quotes per expiry, how a quoted tenor becomes
//! an expiry and a delivery date, and how option time is counted. A source
//! answers a surface with numbers under `<tenor>:<quote>` locators (`3M:ATM`,
//! `3M:25RR`, `1Y:10BF`); everything that gives those numbers meaning is here,
//! so two sources can never disagree about what a 25-delta option is.
//!
//! **Dating a tenor.** A tenor in months or years is dated from its delivery:
//! the tenor added to the pair's spot date, modified following with the
//! month-end rule, then the expiry the spot lag before it. A tenor in days or
//! weeks is dated from its expiry: the tenor added to the market date,
//! following, then the delivery the spot lag after it. Both on the joint
//! calendar of the pair's two centres.

use std::fmt;
use std::sync::Arc;

use jiff::civil::Date;

use super::{AnyTemplate, TemplateEntry};
use crate::marketdata::fx::CurrencyPair;
use crate::marketdata::fx_vol::{
    DeltaConvention, FxVolError, FxVolQuote, FxVolSmile, smile_from_market_quotes,
};
use crate::statics::calendars::{Calendar, center};
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;
use crate::statics::time::period::{Period, PeriodUnit};

/// Which at-the-money a pair's ATM vol is quoted at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AtmConvention {
    /// The delta-neutral straddle: the strike at which a call's and a put's
    /// deltas cancel under the pair's delta convention.
    DeltaNeutral,
}

crate::core::vocabulary::impl_vocabulary! {
    AtmConvention, "ATM convention";
    DeltaNeutral => "delta_neutral", ["dns"];
}

/// What a pair's butterfly quote measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButterflyForm {
    /// The smile butterfly: the two wing vols' average over ATM.
    Smile,
    /// The broker (market-strangle) butterfly: the single vol at which a
    /// strangle struck at the wings' deltas prices, over ATM.
    Broker,
}

crate::core::vocabulary::impl_vocabulary! {
    ButterflyForm, "butterfly form";
    Smile  => "smile";
    Broker => "broker", ["market_strangle"];
}

/// The conventions under which one currency pair's option vols are quoted.
#[derive(Clone)]
pub struct FxVolTemplate {
    /// Template name.
    pub name: String,
    /// The pair's base currency: an option is a call or a put on it.
    pub base: Currency,
    /// The pair's quote currency.
    pub quote: Currency,
    /// The joint calendar of the pair's two centres, on which every date is
    /// counted.
    pub calendar: Arc<dyn Calendar>,
    /// Business days from trade to spot.
    pub spot_lag: u32,
    /// The delta a quote's wings are placed at.
    pub delta_convention: DeltaConvention,
    /// Which ATM the ATM vol is quoted at.
    pub atm: AtmConvention,
    /// What the butterfly quotes measure.
    pub butterfly: ButterflyForm,
    /// The numbers quoted per expiry, as the market names them.
    pub quotes: Vec<FxVolQuote>,
    /// How option time is counted.
    pub day_count: DayCountFraction,
    /// The expiry cut, as a record: dates are by day, not by hour.
    pub cut: &'static str,
    /// The longest tenor the template's conventions hold for.
    pub max_tenor: Period,
}

/// A locator, a tenor or a quote set an FX vol template does not take.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FxVolTemplateError {
    /// A locator not spelled `<tenor>:<quote>`, or whose parts do not read.
    Locator {
        /// The template.
        template: String,
        /// The locator as given.
        locator: String,
        /// What did not read.
        reason: String,
    },
    /// A tenor beyond the template's reach, or not a positive tenor.
    Tenor {
        /// The template.
        template: String,
        /// The tenor as given.
        tenor: String,
        /// Why it is refused.
        reason: String,
    },
    /// A quote the template does not take.
    Quote {
        /// The template.
        template: String,
        /// The quote as given.
        quote: String,
    },
}

impl fmt::Display for FxVolTemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FxVolTemplateError::Locator {
                template,
                locator,
                reason,
            } => write!(
                f,
                "{template} cannot read the locator {locator:?}: {reason}; \
                 a locator is <tenor>:<quote>, as 3M:25RR"
            ),
            FxVolTemplateError::Tenor {
                template,
                tenor,
                reason,
            } => write!(f, "{template} does not take the tenor {tenor}: {reason}"),
            FxVolTemplateError::Quote { template, quote } => {
                write!(f, "{template} does not take the quote {quote}")
            }
        }
    }
}

impl std::error::Error for FxVolTemplateError {}

impl FxVolTemplate {
    /// The pair, base first.
    #[must_use]
    pub fn pair(&self) -> CurrencyPair {
        CurrencyPair::new(self.base, self.quote)
    }

    /// The tenor and quote a `<tenor>:<quote>` locator addresses.
    ///
    /// # Errors
    /// [`FxVolTemplateError::Locator`] for a locator not of that shape or
    /// whose tenor does not read; [`FxVolTemplateError::Tenor`] for a tenor
    /// not positive or beyond the template's reach;
    /// [`FxVolTemplateError::Quote`] for a quote the template does not take.
    pub fn read_locator(&self, locator: &str) -> Result<(Period, FxVolQuote), FxVolTemplateError> {
        let refuse = |reason: String| FxVolTemplateError::Locator {
            template: self.name.clone(),
            locator: locator.to_owned(),
            reason,
        };
        let (tenor, quote) = locator
            .split_once(':')
            .ok_or_else(|| refuse("there is no ':' between the tenor and the quote".into()))?;
        let tenor: Period = tenor
            .trim()
            .parse()
            .map_err(|e| refuse(format!("the tenor does not read: {e}")))?;
        self.check_tenor(tenor)?;
        let quote = self.read_quote(quote)?;
        Ok((tenor, quote))
    }

    /// The quote `spelling` names, where the template takes it.
    ///
    /// # Errors
    /// [`FxVolTemplateError::Quote`] for a spelling that is no quote, or one
    /// the template does not take.
    pub fn read_quote(&self, spelling: &str) -> Result<FxVolQuote, FxVolTemplateError> {
        spelling
            .trim()
            .parse::<FxVolQuote>()
            .ok()
            .filter(|q| self.quotes.contains(q))
            .ok_or_else(|| FxVolTemplateError::Quote {
                template: self.name.clone(),
                quote: spelling.trim().to_owned(),
            })
    }

    /// Refuses a tenor that is not positive days, weeks, months or years, or
    /// that lies beyond the template's reach.
    ///
    /// # Errors
    /// [`FxVolTemplateError::Tenor`] naming the tenor and the reason.
    pub fn check_tenor(&self, tenor: Period) -> Result<(), FxVolTemplateError> {
        let refuse = |reason: String| FxVolTemplateError::Tenor {
            template: self.name.clone(),
            tenor: tenor.to_string(),
            reason,
        };
        if tenor.multiplier <= 0 || matches!(tenor.unit, PeriodUnit::Term) {
            return Err(refuse(
                "a vol tenor is a positive number of days, weeks, months or years".into(),
            ));
        }
        let max_months = self.max_tenor.in_months().unwrap_or(0);
        let within = match (tenor.in_months(), tenor.in_days()) {
            (Some(months), _) => months <= max_months,
            // Days and weeks: within the reach measured in its shortest form.
            (None, Some(days)) => i64::from(days) <= i64::from(max_months) * 28,
            (None, None) => false,
        };
        if within {
            Ok(())
        } else {
            Err(refuse(format!(
                "its conventions hold to {} only",
                self.max_tenor
            )))
        }
    }

    /// The pair's spot date for a trade on `market_date`.
    #[must_use]
    pub fn spot_date(&self, market_date: Date) -> Date {
        self.calendar
            .add_business_days(market_date, i64::from(self.spot_lag))
    }

    /// The expiry and delivery date of an option quoted at `tenor` on
    /// `market_date`: delivery first for months and years, expiry first for
    /// days and weeks (see the module docs).
    #[must_use]
    pub fn dates(&self, market_date: Date, tenor: Period) -> (Date, Date) {
        let lag = i64::from(self.spot_lag);
        if let Some(days) = tenor.in_days() {
            let expiry = self.calendar.adjust(
                market_date + jiff::Span::new().days(i64::from(days)),
                BusinessDayConvention::Following,
            );
            (expiry, self.calendar.add_business_days(expiry, lag))
        } else {
            let delivery = self.calendar.advance(
                self.spot_date(market_date),
                tenor,
                BusinessDayConvention::ModifiedFollowing,
                true,
            );
            (self.calendar.add_business_days(delivery, -lag), delivery)
        }
    }

    /// The smile one tenor's quotes give under the template's butterfly
    /// form.
    ///
    /// # Errors
    /// [`FxVolError::Malformed`] where the template's butterflies are broker
    /// butterflies, which are not converted yet, or as
    /// [`smile_from_market_quotes`].
    pub fn smile(&self, quotes: &[(FxVolQuote, f64)]) -> Result<FxVolSmile, FxVolError> {
        match self.butterfly {
            ButterflyForm::Smile => smile_from_market_quotes(quotes),
            ButterflyForm::Broker => Err(FxVolError::Malformed(
                "broker butterflies are not converted to smile butterflies yet",
            )),
        }
    }
}

/// EUR/USD as the interbank market quotes it to one year: spot delta,
/// premium unadjusted (the premium is paid in dollars), a delta-neutral
/// straddle at the money, smile butterflies, ATM and the 25- and 10-delta
/// risk reversals and butterflies, ACT/365 fixed, NY 10:00 cut, two-day spot
/// on TARGET and New York.
///
/// Beyond one year the pair quotes forward delta, which a surface cannot yet
/// hold beside spot delta, so the template stops at one year. Check that
/// input quotes use smile butterflies. Broker butterflies can differ at the wings.
pub(crate) fn eur_usd_fxvol() -> FxVolTemplate {
    FxVolTemplate {
        name: "EUR-USD-FXVOL".to_owned(),
        base: "EUR".parse().expect("an ISO currency"),
        quote: "USD".parse().expect("an ISO currency"),
        calendar: center("EUTA,USNY"),
        spot_lag: 2,
        delta_convention: DeltaConvention::Spot,
        atm: AtmConvention::DeltaNeutral,
        butterfly: ButterflyForm::Smile,
        quotes: vec![
            FxVolQuote::Atm,
            FxVolQuote::RiskReversal(25),
            FxVolQuote::Butterfly(25),
            FxVolQuote::RiskReversal(10),
            FxVolQuote::Butterfly(10),
        ],
        day_count: DayCountFraction::Act365Fixed,
        cut: "NY 10:00",
        max_tenor: Period::new(1, PeriodUnit::Year),
    }
}

/// The registered FX vol templates.
pub static FXVOL: &[TemplateEntry] = &[TemplateEntry {
    group: "fx",
    name: "eur_usd_fxvol",
    code: "EUR-USD-FXVOL",
    make: || AnyTemplate::FxVol(eur_usd_fxvol()),
}];

/// The FX vol template registered for `pair`, in either orientation.
#[must_use]
pub fn for_pair(pair: CurrencyPair) -> Option<FxVolTemplate> {
    FXVOL.iter().find_map(|entry| match (entry.make)() {
        AnyTemplate::FxVol(t) if t.pair() == pair || t.pair() == pair.inverse() => Some(t),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> Date {
        crate::dates::from_ymd(y, m, d).expect("a date")
    }

    #[test]
    fn three_months_counts_back_over_a_us_holiday() {
        let t = eur_usd_fxvol();
        let market = date(2026, 10, 15);
        assert_eq!(t.spot_date(market), date(2026, 10, 19));
        let (expiry, delivery) = t.dates(market, "3M".parse().expect("a tenor"));
        assert_eq!((expiry, delivery), (date(2027, 1, 14), date(2027, 1, 19)));
    }

    #[test]
    fn two_weeks_is_dated_from_its_expiry() {
        let t = eur_usd_fxvol();
        let (expiry, delivery) = t.dates(date(2026, 10, 15), "2W".parse().expect("a tenor"));
        assert_eq!((expiry, delivery), (date(2026, 10, 29), date(2026, 11, 2)));
    }

    /// A one-week expiry on US Thanksgiving rolls forward to Friday.
    #[test]
    fn one_week_over_thanksgiving_rolls_on_the_joint_calendar() {
        let t = eur_usd_fxvol();
        let (expiry, delivery) = t.dates(date(2025, 11, 20), "1W".parse().expect("a tenor"));
        assert_eq!(expiry, date(2025, 11, 28));
        assert_eq!(delivery, date(2025, 12, 2));
    }

    #[test]
    fn locators_read_and_refuse_by_name() {
        let t = eur_usd_fxvol();
        assert_eq!(
            t.read_locator("3M:25RR"),
            Ok(("3M".parse().expect("a tenor"), FxVolQuote::RiskReversal(25)))
        );
        assert_eq!(
            t.read_locator("1y:atm"),
            Ok(("1Y".parse().expect("a tenor"), FxVolQuote::Atm))
        );
        let unknown = t.read_locator("3M:15RR").expect_err("15RR is not taken");
        assert!(unknown.to_string().contains("EUR-USD-FXVOL"), "{unknown}");
        assert!(unknown.to_string().contains("15RR"), "{unknown}");
        let far = t.read_locator("2Y:ATM").expect_err("2Y is beyond reach");
        assert!(matches!(far, FxVolTemplateError::Tenor { ref tenor, .. } if tenor == "2Y"));
        assert!(t.read_locator("3M").is_err());
        assert!(t.read_locator("3Q:ATM").is_err());
        assert!(t.read_locator("0M:ATM").is_err());
    }

    #[test]
    fn the_twenty_five_delta_quotes_give_the_smile() {
        let t = eur_usd_fxvol();
        let smile = t
            .smile(&[
                (FxVolQuote::Atm, 0.062),
                (FxVolQuote::RiskReversal(25), -0.006),
                (FxVolQuote::Butterfly(25), 0.0022),
            ])
            .expect("a smile");
        let vols = smile.vols();
        assert_eq!(smile.quotes().len(), 3);
        assert!((vols[0] - 0.0672).abs() < 1e-12, "25P {}", vols[0]);
        assert!((vols[1] - 0.062).abs() < 1e-15);
        assert!((vols[2] - 0.0612).abs() < 1e-12, "25C {}", vols[2]);
    }

    #[test]
    fn the_ten_delta_wings_join_when_both_are_quoted() {
        let t = eur_usd_fxvol();
        let quotes = [
            (FxVolQuote::Atm, 0.062),
            (FxVolQuote::RiskReversal(25), -0.006),
            (FxVolQuote::Butterfly(25), 0.0022),
            (FxVolQuote::RiskReversal(10), -0.011),
            (FxVolQuote::Butterfly(10), 0.0075),
        ];
        let smile = t.smile(&quotes).expect("a smile");
        assert_eq!(smile.quotes().len(), 5);
        assert!((smile.vols()[0] - 0.075).abs() < 1e-12);
        assert!(t.smile(&quotes[..4]).is_err(), "10RR without 10BF");
    }

    #[test]
    fn the_template_is_found_by_its_pair() {
        let eurusd = CurrencyPair::new(
            "EUR".parse().expect("a currency"),
            "USD".parse().expect("a currency"),
        );
        assert!(for_pair(eurusd).is_some());
        assert!(for_pair(eurusd.inverse()).is_some());
        let gbpusd = CurrencyPair::new(
            "GBP".parse().expect("a currency"),
            "USD".parse().expect("a currency"),
        );
        assert!(for_pair(gbpusd).is_none());
    }
}
