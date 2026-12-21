//! Options on government bond futures — the `futures_option` group, one
//! template per listed option contract.
//!
//! **Sources:**
//!
//! - **CBOT** — the rulebook chapters 18A (Bond), 19A (10-Year), 20A
//!   (5-Year), 21A (2-Year), 26A (Ultra 10-Year) and 40A (Ultra Bond) as filed
//!   with the CFTC on 28 September 2026 (filing 26-435,
//!   <https://www.cftc.gov/filings/orgrules/rules09282630095.pdf>): the point
//!   value and tick (xxA01.C), the strike interval (xxA01.E), American
//!   exercise (xxA01.G), the underlying month (xxA01.D), the last trading day
//!   (xxA01.I.1) and the premium paid in full (xxA05).
//! - **Eurex** — the Options on Euro-Bund Futures product page and the
//!   fixed-income options factsheet (May 2026): futures-style premium,
//!   American exercise, the last trading day, ticks and strike intervals.
//! - **ICE Futures Europe** — Options on Long Gilt Future, contract
//!   specification dated 7 October 2026
//!   (<https://www.ice.com/api/productguide/spec/37650338/pdf>): futures-style
//!   premium ("not paid at the time of purchase … settled-to-market daily"),
//!   American exercise, the last trading day, tick and strike interval.
//!
//! **The calendar stands in for the exchange's.** Exchange trading calendars
//! are not modelled; each template computes its expiry on the registered
//! calendar closest to the venue's (`USNY.GOVBOND`, `DEFR.EUREX`, `GBLO`).
//!
//! **A rule Friday that is a holiday rolls to the business day before, where
//! the exchange says so.** CBOT states one holiday case in the rulebook — the
//! Friday one business day before the month's last business day — and it is
//! implemented as written; for the main rule's Friday being a scheduled
//! holiday (Christmas 2026, Good Friday 2027) the rulebook is silent, and the
//! exchange's own options calendar lists the business day before (TNF27 last
//! trade 24 December 2026, TNJ27 25 March 2027; cmegroup.com, read 6 November
//! 2026). Eurex states it outright: "if this Friday is not an exchange day,
//! the exchange day immediately preceding that Friday is the last trading
//! day" (Options on Euro-Bund Futures contract specification). ICE states no
//! rule at all, so drafting such an expiry on ICE is refused and the caller
//! states it.
//!
//! **Weekly options are drafted on CBOT alone** (xxA01.D.3–7, xxA01.I.2–6):
//! a weekly expires on its designated weekday, never on a day a quarterly,
//! serial or Friday weekly option trades last; a Friday weekly on a scheduled
//! holiday moves to the business day before, while a Monday to Thursday one on
//! a holiday is not listed. It exercises into a March-cycle future after it,
//! and every weekly on a future expires before that future's quarterly option,
//! so the future is the first whose quarterly option expires after the weekly.
//! Eurex lists a weekly on every Friday that is not a monthly expiry
//! (*Any questions on our Weekly Options on Euro-Bund Futures?*, 23 March
//! 2017): a Friday that is not an exchange day moves to the exchange day
//! before, or after where the day before falls in another month, and the
//! weekly exercises into "the next corresponding" future, read as the one the
//! next monthly option to expire exercises into. ICE's weeklies are built by
//! stating the expiry.
//!
//! Not here: JGB options on OSE, Montréal OGB and ASX bond options.

use std::sync::Arc;

use jiff::civil::{Date, Weekday};

use crate::statics::calendars::{Calendar, center};
use crate::statics::listed_future::{
    ExerciseStyle, FuturesExchange, ListedFutureId, ListedFutureIdError, PremiumStyle,
};
use crate::statics::money::Currency;

/// How an option month's last trading day is computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OptionExpiryRule {
    /// CBOT Treasury options (xxA01.I.1): the last Friday that precedes by at
    /// least two business days the last business day of the month before the
    /// option month — unless the Friday one business day before that last
    /// business day is not a business day, when it is the business day before
    /// that Friday. A day the future does not trade moves to the next one it
    /// does (xxA01.I).
    CmeTreasury,
    /// Eurex and ICE: the last Friday before the first calendar day of the
    /// option month that is followed by at least two business days before
    /// that first day, else the Friday before it.
    LastFridayBeforeMonth,
}

/// A futures option template that cannot draft a contract.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FutureOptionTemplateError {
    /// The rule's day is not a business day and the source states no rule
    /// for it: state the expiry.
    HolidayExpiry {
        /// The template.
        code: String,
        /// The Friday the rule landed on.
        date: Date,
    },
    /// The year or month names no listed future.
    Month(ListedFutureIdError),
    /// No weekly option expires on the day asked for.
    Weekly {
        /// The template.
        code: String,
        /// The day the weekly was designated to expire.
        date: Date,
        /// Why none is listed for it.
        reason: &'static str,
    },
}

impl std::fmt::Display for FutureOptionTemplateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FutureOptionTemplateError::HolidayExpiry { code, date } => write!(
                f,
                "{code}'s expiry rule lands on {date}, which is not a business day, and the \
                 exchange states no rule for that: state the option's expiry"
            ),
            FutureOptionTemplateError::Month(e) => write!(f, "{e}"),
            FutureOptionTemplateError::Weekly { code, date, reason } => {
                write!(
                    f,
                    "{code} lists no weekly option expiring on {date}: {reason}"
                )
            }
        }
    }
}

impl std::error::Error for FutureOptionTemplateError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Month(error) => Some(error),
            _ => None,
        }
    }
}

/// The terms of one listed option on a bond future.
#[derive(Clone)]
pub struct FutureOptionTemplate {
    /// Template name (doubles as registry code), e.g. `CBOT-OZN`.
    pub name: String,
    /// The exchange the option and its future trade on.
    pub exchange: FuturesExchange,
    /// The root of the future the option exercises into, e.g. `ZN`.
    pub underlying_root: &'static str,
    /// The currency premiums and margin settle in.
    pub currency: Currency,
    /// Futures-style or paid.
    pub premium_style: PremiumStyle,
    /// European or American.
    pub exercise: ExerciseStyle,
    /// The face one contract delivers; a price point is worth a hundredth
    /// of it.
    pub contract_size: f64,
    /// The minimum price fluctuation, in price points; `None` where unsourced.
    pub tick: Option<f64>,
    /// The listed strike interval, in price points; `None` where unsourced.
    pub strike_interval: Option<f64>,
    /// How an option month's expiry is computed.
    pub expiry_rule: OptionExpiryRule,
    /// Calendar expression the expiry is computed on.
    pub calendar_centers: &'static str,
    /// The document the row was taken from.
    pub source: &'static str,
}

impl std::fmt::Debug for FutureOptionTemplate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FutureOptionTemplate")
            .field("name", &self.name)
            .field("underlying_root", &self.underlying_root)
            .field("premium_style", &self.premium_style)
            .field("exercise", &self.exercise)
            .finish_non_exhaustive()
    }
}

impl FutureOptionTemplate {
    /// The calendar the expiry is computed on.
    #[must_use]
    pub fn calendar(&self) -> Arc<dyn Calendar> {
        center(self.calendar_centers)
    }

    /// The future an option of `year`-`month` exercises into: the same month's
    /// for a quarterly month (March, June, September, December), the next
    /// quarterly month's for a serial one.
    ///
    /// # Errors
    /// [`FutureOptionTemplateError::Month`] for a year or month that names no
    /// listed future.
    pub fn underlying(
        &self,
        year: i32,
        month: u32,
    ) -> Result<ListedFutureId, FutureOptionTemplateError> {
        let quarterly = month.div_ceil(3) * 3;
        ListedFutureId::new(self.exchange, self.underlying_root, year, quarterly)
            .map_err(FutureOptionTemplateError::Month)
    }

    /// The last trading day of the option of `year`-`month`, by the
    /// template's rule on its calendar.
    ///
    /// # Errors
    /// [`FutureOptionTemplateError::HolidayExpiry`] where the rule lands on a
    /// day that is not a business day and the exchange states no roll (ICE);
    /// [`FutureOptionTemplateError::Month`] for a month outside 1–12.
    pub fn expiry(&self, year: i32, month: u32) -> Result<Date, FutureOptionTemplateError> {
        let first = crate::dates::from_ymd(year, month, 1).ok_or_else(|| {
            FutureOptionTemplateError::Month(ListedFutureIdError::Month(month.to_string()))
        })?;
        let calendar = self.calendar();
        let day = match self.expiry_rule {
            OptionExpiryRule::CmeTreasury => cme_treasury_expiry(calendar.as_ref(), first),
            OptionExpiryRule::LastFridayBeforeMonth => {
                last_friday_before_month(calendar.as_ref(), first)
            }
        };
        // Limitation: Eurex's "exchange day" for the two-day count is also a US
        // federal workday, and a day between Christmas and New Year's Eve
        // moves to the Friday before; model them when a book holds a January
        // Eurex option.
        let rolls = matches!(
            self.exchange,
            FuturesExchange::Cbot | FuturesExchange::Eurex
        );
        if calendar.is_business_day(day) {
            Ok(day)
        } else if rolls {
            Ok(calendar.previous_business_day(day))
        } else {
            Err(FutureOptionTemplateError::HolidayExpiry {
                code: self.name.clone(),
                date: day,
            })
        }
    }
}

impl FutureOptionTemplate {
    /// The last trading day of the weekly option designated to expire on
    /// `designated`, and the quarterly future it exercises into (CBOT
    /// xxA01.D.3–7 and xxA01.I.2–6).
    ///
    /// # Errors
    /// [`FutureOptionTemplateError::Weekly`] for a template whose exchange's
    /// weeklies are not drafted, a weekend, a Monday to Thursday holiday, or a
    /// day another option of the contract trades last on;
    /// [`FutureOptionTemplateError::HolidayExpiry`] where the quarterly option
    /// that decides the future lands on a holiday.
    pub fn weekly(
        &self,
        designated: Date,
    ) -> Result<(Date, ListedFutureId), FutureOptionTemplateError> {
        let refuse = |reason| FutureOptionTemplateError::Weekly {
            code: self.name.clone(),
            date: designated,
            reason,
        };
        let eurex = self.exchange == FuturesExchange::Eurex;
        if self.expiry_rule != OptionExpiryRule::CmeTreasury && !eurex {
            return Err(refuse(
                "its exchange's weeklies are built by stating the expiry",
            ));
        }
        let calendar = self.calendar();
        let before = |mut day: Date| {
            day -= jiff::Span::new().days(1);
            while !calendar.is_business_day(day) {
                day -= jiff::Span::new().days(1);
            }
            day
        };
        // The day an option month's option is scheduled to trade last: the
        // rule's Friday, an ICE holiday one included.
        let scheduled = |month: Date| -> Result<Date, FutureOptionTemplateError> {
            match self.expiry(month.year().into(), month.month().unsigned_abs().into()) {
                Err(FutureOptionTemplateError::HolidayExpiry { date, .. }) => Ok(date),
                other => other,
            }
        };
        // The monthly option that trades last in `date`'s month.
        let monthly = |date: Date| scheduled(date + jiff::Span::new().months(1));
        let last = match designated.weekday() {
            Weekday::Saturday | Weekday::Sunday => {
                return Err(refuse("a weekly expires on a weekday"));
            }
            Weekday::Friday if eurex => {
                let day = if calendar.is_business_day(designated) {
                    designated
                } else if before(designated).month() == designated.month() {
                    before(designated)
                } else {
                    let mut after = designated + jiff::Span::new().days(1);
                    while !calendar.is_business_day(after) {
                        after += jiff::Span::new().days(1);
                    }
                    after
                };
                // The monthly rolls the same way, so a holiday Friday's
                // weekly and monthly would end on one day.
                if day == monthly(designated)? {
                    return Err(refuse("a monthly option expires that day"));
                }
                day
            }
            _ if eurex => return Err(refuse("Eurex lists weeklies on Fridays alone")),
            Weekday::Friday => {
                let day = if calendar.is_business_day(designated) {
                    designated
                } else {
                    before(designated)
                };
                if day == monthly(designated)? {
                    return Err(refuse("a quarterly or serial option expires that day"));
                }
                day
            }
            _ => {
                if !calendar.is_business_day(designated) {
                    return Err(refuse("a holiday, on which the weekly is not listed"));
                }
                let friday = designated
                    + jiff::Span::new().days(i64::from(
                        Weekday::Friday.to_monday_zero_offset()
                            - designated.weekday().to_monday_zero_offset(),
                    ));
                let ends = [monthly(designated)?, monthly(friday)?];
                let rolled = !calendar.is_business_day(friday) && before(friday) == designated;
                if ends.contains(&designated) || rolled {
                    return Err(refuse(
                        "a quarterly, serial or Friday weekly option ends then",
                    ));
                }
                designated
            }
        };
        // The future the next monthly option to expire exercises into: on
        // CBOT the first quarterly whose quarterly option expires after the
        // weekly, a serial month's being that quarterly's; on Eurex "the next
        // corresponding" maturity.
        let mut month = last.first_of_month();
        loop {
            month += jiff::Span::new().months(1);
            if scheduled(month)? > last {
                let future =
                    self.underlying(month.year().into(), month.month().unsigned_abs().into())?;
                return Ok((last, future));
            }
        }
    }
}

/// The last Friday strictly before `date`.
fn friday_before(date: Date) -> Date {
    let back =
        (date.weekday().to_monday_zero_offset() + 7 - Weekday::Friday.to_monday_zero_offset()) % 7;
    date - jiff::Span::new().days(i64::from(if back == 0 { 7 } else { back }))
}

/// Business days in `(from, to)`, both ends excluded.
fn business_days_between(calendar: &dyn Calendar, from: Date, to: Date) -> u32 {
    from.series(jiff::Span::new().days(1))
        .skip(1)
        .take_while(|d| *d < to)
        .map(|d| u32::from(calendar.is_business_day(d)))
        .sum()
}

/// CBOT xxA01.I.1. The main rule's Friday is returned unadjusted: a holiday
/// there is the caller's to resolve.
fn cme_treasury_expiry(calendar: &dyn Calendar, first_of_option_month: Date) -> Date {
    // The last business day of the month before the option month.
    let mut last = first_of_option_month - jiff::Span::new().days(1);
    while !calendar.is_business_day(last) {
        last -= jiff::Span::new().days(1);
    }
    // The day one business day before it, were every day in between a
    // business day: walk back over holidays to the first Friday or business
    // day. A Friday reached that is not a business day is the carve-out.
    let mut day = last - jiff::Span::new().days(1);
    while day.weekday() != Weekday::Friday && !calendar.is_business_day(day) {
        day -= jiff::Span::new().days(1);
    }
    if day.weekday() == Weekday::Friday && !calendar.is_business_day(day) {
        let mut before = day - jiff::Span::new().days(1);
        while !calendar.is_business_day(before) {
            before -= jiff::Span::new().days(1);
        }
        return before;
    }
    // Otherwise the last Friday at least two business days before `last`:
    // `last` itself counts as the second when one lies in between.
    let mut friday = friday_before(last);
    while business_days_between(calendar, friday, last) + 1 < 2 {
        friday -= jiff::Span::new().days(7);
    }
    friday
}

/// Eurex and ICE: the last Friday before the first of the option month that
/// is followed by at least two business days before it, else the Friday
/// before. Not adjusted: a holiday here is the caller's to resolve.
fn last_friday_before_month(calendar: &dyn Calendar, first_of_option_month: Date) -> Date {
    let friday = friday_before(first_of_option_month);
    if business_days_between(calendar, friday, first_of_option_month) >= 2 {
        friday
    } else {
        friday - jiff::Span::new().days(7)
    }
}

/// Builds one row.
#[allow(clippy::too_many_arguments)]
fn option_template(
    name: &str,
    exchange: FuturesExchange,
    underlying_root: &'static str,
    currency: &str,
    premium_style: PremiumStyle,
    contract_size: f64,
    tick: Option<f64>,
    strike_interval: Option<f64>,
    expiry_rule: OptionExpiryRule,
    calendar_centers: &'static str,
    source: &'static str,
) -> FutureOptionTemplate {
    FutureOptionTemplate {
        name: name.to_string(),
        exchange,
        underlying_root,
        currency: currency.parse().expect("an ISO currency"),
        premium_style,
        exercise: ExerciseStyle::American,
        contract_size,
        tick,
        strike_interval,
        expiry_rule,
        calendar_centers,
        source,
    }
}

const CBOT: &str = "CBOT rulebook, CFTC filing 26-435 (28 Sep 2026)";
const EUREX: &str = "Eurex fixed-income options factsheet (May 2026) and product pages";
const ICE: &str = "ICE Futures Europe, Options on Long Gilt Future specification (7 Oct 2026)";

/// One sixty-fourth of a point.
const SIXTY_FOURTH: f64 = 1.0 / 64.0;

templates! {
    group = "futures_option",
    variant = FutureOption,
    ty = FutureOptionTemplate,
    builder = option_template,
    table = FUTURES_OPTIONS,
    {
        // CBOT: premium paid in full (xxA05), American (xxA01.G).
        cbot_2y = "CBOT-OZT" => (FuturesExchange::Cbot, "ZT", "USD", PremiumStyle::Paid,
            200_000.0, Some(SIXTY_FOURTH / 2.0), Some(0.125), OptionExpiryRule::CmeTreasury,
            "USNY.GOVBOND", CBOT),
        cbot_5y = "CBOT-OZF" => (FuturesExchange::Cbot, "ZF", "USD", PremiumStyle::Paid,
            100_000.0, Some(SIXTY_FOURTH / 2.0), Some(0.25), OptionExpiryRule::CmeTreasury,
            "USNY.GOVBOND", CBOT),
        cbot_10y = "CBOT-OZN" => (FuturesExchange::Cbot, "ZN", "USD", PremiumStyle::Paid,
            100_000.0, Some(SIXTY_FOURTH), Some(0.5), OptionExpiryRule::CmeTreasury,
            "USNY.GOVBOND", CBOT),
        cbot_ultra_10y = "CBOT-OTN" => (FuturesExchange::Cbot, "TN", "USD", PremiumStyle::Paid,
            100_000.0, Some(SIXTY_FOURTH), Some(0.5), OptionExpiryRule::CmeTreasury,
            "USNY.GOVBOND", CBOT),
        cbot_bond = "CBOT-OZB" => (FuturesExchange::Cbot, "ZB", "USD", PremiumStyle::Paid,
            100_000.0, Some(SIXTY_FOURTH), Some(1.0), OptionExpiryRule::CmeTreasury,
            "USNY.GOVBOND", CBOT),
        cbot_ultra_bond = "CBOT-OUB" => (FuturesExchange::Cbot, "UB", "USD", PremiumStyle::Paid,
            100_000.0, Some(SIXTY_FOURTH), Some(1.0), OptionExpiryRule::CmeTreasury,
            "USNY.GOVBOND", CBOT),
        // Eurex: futures-style premium, American.
        eurex_schatz = "EUREX-OGBS" => (FuturesExchange::Eurex, "FGBS", "EUR",
            PremiumStyle::FuturesStyle, 100_000.0, Some(0.005), Some(0.10),
            OptionExpiryRule::LastFridayBeforeMonth, "DEFR.EUREX", EUREX),
        eurex_bobl = "EUREX-OGBM" => (FuturesExchange::Eurex, "FGBM", "EUR",
            PremiumStyle::FuturesStyle, 100_000.0, Some(0.005), Some(0.25),
            OptionExpiryRule::LastFridayBeforeMonth, "DEFR.EUREX", EUREX),
        eurex_bund = "EUREX-OGBL" => (FuturesExchange::Eurex, "FGBL", "EUR",
            PremiumStyle::FuturesStyle, 100_000.0, Some(0.01), Some(0.5),
            OptionExpiryRule::LastFridayBeforeMonth, "DEFR.EUREX", EUREX),
        eurex_buxl = "EUREX-OGBX" => (FuturesExchange::Eurex, "FGBX", "EUR",
            PremiumStyle::FuturesStyle, 100_000.0, Some(0.02), Some(1.0),
            OptionExpiryRule::LastFridayBeforeMonth, "DEFR.EUREX", EUREX),
        eurex_oat = "EUREX-OOAT" => (FuturesExchange::Eurex, "FOAT", "EUR",
            PremiumStyle::FuturesStyle, 100_000.0, Some(0.01), Some(0.25),
            OptionExpiryRule::LastFridayBeforeMonth, "DEFR.EUREX", EUREX),
        eurex_btp = "EUREX-OBTP" => (FuturesExchange::Eurex, "FBTP", "EUR",
            PremiumStyle::FuturesStyle, 100_000.0, Some(0.01), Some(0.5),
            OptionExpiryRule::LastFridayBeforeMonth, "DEFR.EUREX", EUREX),
        // ICE: futures-style premium, American.
        ice_long_gilt = "ICE-R-OPT" => (FuturesExchange::Ice, "R", "GBP",
            PremiumStyle::FuturesStyle, 100_000.0, Some(0.01), Some(0.5),
            OptionExpiryRule::LastFridayBeforeMonth, "GBLO", ICE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    #[test]
    fn a_serial_option_exercises_into_the_next_quarterly_future() {
        let t = cbot_10y();
        assert_eq!(
            t.underlying(2027, 1).unwrap().to_string(),
            "CBOT-ZN-2027-03"
        );
        assert_eq!(
            t.underlying(2027, 3).unwrap().to_string(),
            "CBOT-ZN-2027-03"
        );
        assert_eq!(
            t.underlying(2026, 11).unwrap().to_string(),
            "CBOT-ZN-2026-12"
        );
        assert_eq!(
            eurex_bund().underlying(2026, 10).unwrap().to_string(),
            "EUREX-FGBL-2026-12"
        );
    }

    #[test]
    fn the_premium_style_follows_the_venue() {
        for t in [
            cbot_2y(),
            cbot_5y(),
            cbot_10y(),
            cbot_ultra_10y(),
            cbot_bond(),
            cbot_ultra_bond(),
        ] {
            assert_eq!(t.premium_style, PremiumStyle::Paid, "{}", t.name);
        }
        for t in [
            eurex_schatz(),
            eurex_bobl(),
            eurex_bund(),
            eurex_buxl(),
            eurex_oat(),
            eurex_btp(),
            ice_long_gilt(),
        ] {
            assert_eq!(t.premium_style, PremiumStyle::FuturesStyle, "{}", t.name);
        }
        assert_eq!(FUTURES_OPTIONS.len(), 13);
    }

    /// CME expiries for option months in 2027, each worked by hand from
    /// xxA01.I.1 on the US government-bond calendar: the last Friday with at
    /// least one business day between it and the prior month's last business
    /// day.
    #[test]
    fn cme_expiries_follow_the_rule() {
        let t = cbot_10y();
        for (month, date) in [
            (2, d(2027, 1, 22)),   // last bd Fri 29 Jan
            (3, d(2027, 2, 19)),   // last bd Fri 26 Feb
            (5, d(2027, 4, 23)),   // last bd Fri 30 Apr
            (6, d(2027, 5, 21)),   // Mon 31 May is Memorial Day: last bd Fri 28 May
            (7, d(2027, 6, 25)),   // last bd Wed 30 Jun: Mon 28, Tue 29 between
            (8, d(2027, 7, 23)),   // last bd Fri 30 Jul
            (9, d(2027, 8, 27)),   // last bd Tue 31 Aug: Mon 30 between
            (10, d(2027, 9, 24)),  // last bd Thu 30 Sep
            (11, d(2027, 10, 22)), // last bd Fri 29 Oct
            (12, d(2027, 11, 26)), // last bd Tue 30 Nov: Mon 29 between
        ] {
            assert_eq!(
                t.expiry(2027, month).expect("an expiry"),
                date,
                "month {month}"
            );
        }
        // The December 2026 options: last bd Mon 30 Nov; Fri 27 Nov is one
        // business day before it, so the Friday before, 20 Nov.
        assert_eq!(t.expiry(2026, 12).unwrap(), d(2026, 11, 20));
    }

    /// The main rule's Friday on a scheduled holiday rolls to the business
    /// day before, as CBOT's options calendar lists it: Christmas 2026 for the
    /// January 2027 options (last bd Thu 31 Dec, three business days after
    /// Fri 25 Dec) trades last on Thu 24 Dec, and Good Friday 2027 for the
    /// April options on Thu 25 Mar.
    #[test]
    fn a_cme_holiday_friday_rolls_to_the_business_day_before() {
        let t = cbot_10y();
        for (month, last) in [(1, d(2026, 12, 24)), (4, d(2027, 3, 25))] {
            assert_eq!(t.expiry(2027, month), Ok(last), "month {month}");
        }
    }

    /// The carve-out as written, on a calendar where it fires: the month's
    /// last business day is a Monday and the Friday before it a holiday, so
    /// the expiry is the business day before that Friday.
    #[test]
    fn the_cme_carve_out_takes_the_business_day_before_the_holiday_friday() {
        let cal = center("USNY.GOVBOND");
        let mut found = 0;
        for year in 2026..2080 {
            for month in 1..=12_u32 {
                let first = crate::dates::from_ymd(year, month, 1).unwrap();
                let mut last = first - jiff::Span::new().days(1);
                while !cal.is_business_day(last) {
                    last -= jiff::Span::new().days(1);
                }
                let mut day = last - jiff::Span::new().days(1);
                while day.weekday() != Weekday::Friday && !cal.is_business_day(day) {
                    day -= jiff::Span::new().days(1);
                }
                if day.weekday() == Weekday::Friday && !cal.is_business_day(day) {
                    let got = cme_treasury_expiry(cal.as_ref(), first);
                    assert!(got < day && cal.is_business_day(got));
                    assert_eq!(business_days_between(cal.as_ref(), got, day), 0);
                    found += 1;
                }
            }
        }
        assert!(found > 0, "the carve-out never fires on this calendar");
    }

    #[test]
    fn a_weekly_expires_on_its_day_into_the_next_quarterly_future() {
        let t = cbot_10y();
        let weekly = |date| {
            t.weekly(date)
                .map(|(last, future)| (last, future.to_string()))
        };
        // A plain Friday, before the March options trade last (19 Feb).
        assert_eq!(
            weekly(d(2027, 1, 8)).unwrap(),
            (d(2027, 1, 8), "CBOT-ZN-2027-03".to_owned())
        );
        // After the December options (20 Nov 2026), into March.
        assert_eq!(
            weekly(d(2026, 11, 13)).unwrap(),
            (d(2026, 11, 13), "CBOT-ZN-2026-12".to_owned())
        );
        assert_eq!(
            weekly(d(2026, 11, 27)).unwrap(),
            (d(2026, 11, 27), "CBOT-ZN-2027-03".to_owned())
        );
        // A Wednesday weekly.
        assert_eq!(
            weekly(d(2026, 11, 18)).unwrap(),
            (d(2026, 11, 18), "CBOT-ZN-2026-12".to_owned())
        );
        // Fri 3 Jul 2026 observes Independence Day: the Thursday before.
        assert_eq!(
            weekly(d(2026, 7, 3)).unwrap(),
            (d(2026, 7, 2), "CBOT-ZN-2026-09".to_owned())
        );
    }

    #[test]
    fn no_weekly_is_listed_where_the_rulebook_says_none_is() {
        let t = cbot_10y();
        let refused = |date| {
            matches!(
                t.weekly(date),
                Err(FutureOptionTemplateError::Weekly { .. })
            )
        };
        assert!(refused(d(2026, 11, 20)), "the December options' Friday");
        assert!(
            refused(d(2026, 12, 25)),
            "the January options' holiday Friday"
        );
        assert!(refused(d(2026, 9, 7)), "Labor Day, a Monday");
        assert!(refused(d(2026, 7, 2)), "the Friday weekly's rolled day");
        assert!(refused(d(2026, 11, 21)), "a Saturday");
        assert!(matches!(
            ice_long_gilt().weekly(d(2027, 1, 8)),
            Err(FutureOptionTemplateError::Weekly { .. })
        ));
    }

    #[test]
    fn a_eurex_weekly_expires_on_its_friday_or_the_exchange_day_beside_it() {
        let t = eurex_bund();
        let weekly = |date| {
            t.weekly(date)
                .map(|(last, future)| (last, future.to_string()))
        };
        assert_eq!(
            weekly(d(2027, 1, 8)).unwrap(),
            (d(2027, 1, 8), "EUREX-FGBL-2027-03".to_owned())
        );
        // After the December options (20 Nov 2026), into March.
        assert_eq!(
            weekly(d(2026, 11, 27)).unwrap(),
            (d(2026, 11, 27), "EUREX-FGBL-2027-03".to_owned())
        );
        // Good Friday 2026, 3 April: Thursday 2 April.
        assert_eq!(weekly(d(2026, 4, 3)).unwrap().0, d(2026, 4, 2));
        // Fri 1 Jan 2027, whose exchange day before is in December: the
        // exchange day after, Monday 4 January.
        assert_eq!(weekly(d(2027, 1, 1)).unwrap().0, d(2027, 1, 4));
        // No weekly on the December options' Friday, nor on a Wednesday.
        for refused in [d(2026, 11, 20), d(2026, 11, 18)] {
            assert!(matches!(
                t.weekly(refused),
                Err(FutureOptionTemplateError::Weekly { .. })
            ));
        }
    }

    #[test]
    fn a_eurex_option_skips_a_friday_too_close_to_the_month_end() {
        let t = eurex_bund();
        // November 2026 options: the last Friday before 1 Nov is 30 Oct,
        // followed by no exchange day in October → the Friday before, 23 Oct.
        assert_eq!(t.expiry(2026, 11).unwrap(), d(2026, 10, 23));
        // December 2026 options: Fri 27 Nov is followed by Mon 30 → only one
        // exchange day → Fri 20 Nov.
        assert_eq!(t.expiry(2026, 12).unwrap(), d(2026, 11, 20));
        // January 2027 options: Fri 25 Dec 2026, a Eurex holiday, is followed
        // by Mon 28, Tue 29 and Wed 30 → it is the rule's Friday, and rolls to
        // the exchange day before: Wed 23 Dec, Christmas Eve being a holiday
        // too. April 2027: Good Friday, 26 March, rolls to Thu 25 March.
        for (month, last) in [(1, d(2026, 12, 23)), (4, d(2027, 3, 25))] {
            assert_eq!(t.expiry(2027, month), Ok(last), "month {month}");
        }
        // ICE states no roll, so the Long Gilt's holiday Friday is refused.
        assert!(matches!(
            ice_long_gilt().expiry(2027, 1),
            Err(FutureOptionTemplateError::HolidayExpiry { date, .. }) if date == d(2026, 12, 25)
        ));
        // February 2027: Fri 29 Jan, then nothing in January → Fri 22 Jan.
        assert_eq!(t.expiry(2027, 2).unwrap(), d(2027, 1, 22));
        // The Long Gilt option on the London calendar: November 2026 as Eurex.
        assert_eq!(ice_long_gilt().expiry(2026, 11).unwrap(), d(2026, 10, 23));
        // March 2027 options: Fri 26 Feb, then no exchange day in Feb →
        // Fri 19 Feb.
        assert_eq!(t.expiry(2027, 3).unwrap(), d(2027, 2, 19));
    }

    #[test]
    fn a_month_outside_the_year_is_refused() {
        assert!(matches!(
            cbot_10y().expiry(2027, 13),
            Err(FutureOptionTemplateError::Month(_))
        ));
    }
}
