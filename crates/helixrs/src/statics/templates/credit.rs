//! Credit (CDS) templates — the `credit` group.
//!
//! A CDS convention bundle as data. Standard CDS schedules historically ignore
//! market holidays for accrual, so the calendar is [`WeekendsOnly`]; the coupon
//! roll is the twentieth of the IMM cycle month
//! ([`RollConvention::ImmTwentieth`]) and the schedule is CDS-generated
//! ([`DateGenerationRule::Cds`]).

use std::sync::Arc;

use super::{AnyTemplate, TemplateEntry};
use crate::core::vocabulary::impl_vocabulary;
use crate::statics::calendars::{Calendar, WeekendsOnly};
use crate::statics::conventions::{
    BusinessDayConvention, DateGenerationRule, Frequency, RollConvention,
};
use crate::statics::credit_identity::DocClause;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::securities::Seniority;
use crate::statics::time::period::{Period, PeriodUnit};

/// The conventions of a standard credit default swap.
#[derive(Clone)]
pub struct CdsTemplate {
    /// Template name (doubles as registry code).
    pub name: String,
    /// Coupon-leg calendar (weekend-only for standard CDS accrual).
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention.
    pub business_day_convention: BusinessDayConvention,
    /// Coupon day-count.
    pub day_count: DayCountFraction,
    /// Coupon frequency.
    pub frequency: Frequency,
    /// Schedule date-generation rule (CDS).
    pub date_generation: DateGenerationRule,
    /// Coupon roll (twentieth-IMM).
    pub roll: RollConvention,
    /// Spot lag to the step-in date — the first day of protection — in
    /// **calendar** days, as the ISDA standard model counts it: one for the
    /// standard contract, so a Friday trade is protected from the Saturday.
    pub spot_lag: Period,
    /// Payment lag: accrual end → coupon pay date, in business days on the
    /// payment calendar. Standard CDS pay at accrual end (zero lag); the field
    /// exists for non-standard bilateral terms.
    pub payment_lag: Period,
    /// Calendar the payment lag rolls on; `None` defaults to the schedule
    /// `calendar`.
    pub payment_calendar: Option<Arc<dyn Calendar>>,
    /// Standard fixed running coupon (decimal), the CDS2015 trading convention
    /// (e.g. 100bp for IG). A built CDS defaults to this coupon plus an upfront,
    /// rather than being struck at par.
    pub standard_coupon: f64,
    /// The seniority a standard contract on this template references —
    /// senior unsecured for every shipped template. Required: the identity
    /// a contract is keyed by carries no default, so the template states it.
    pub seniority: Seniority,
    /// The documentation clause a standard contract on this template trades
    /// under: `XR14` for the North American standard, `MM14` for the
    /// European. Required, for the same reason.
    pub doc_clause: DocClause,
}

impl CdsTemplate {
    /// The reference entity a contract on this template names by `spelling`:
    /// a full `ENTITY/SENIORITY/DOCCLAUSE` spelling as given, or a bare entity
    /// on this template's standard seniority and documentation clause — the
    /// template, not the identity, carries the default.
    ///
    /// # Errors
    /// [`CreditIdParseError`](crate::statics::credit_identity::CreditIdParseError)
    /// for a full spelling that does not parse.
    pub fn reference(
        &self,
        spelling: &str,
    ) -> Result<
        crate::statics::credit_identity::ReferenceEntity,
        crate::statics::credit_identity::CreditIdParseError,
    > {
        if spelling.contains('/') {
            spelling.parse()
        } else {
            Ok(crate::statics::credit_identity::ReferenceEntity::new(
                spelling,
                self.seniority,
                self.doc_clause,
            ))
        }
    }

    /// Overrides the spot lag to the step-in date (calendar days) —
    /// builder-style, for booking a non-standard convention set off a
    /// built-in template.
    #[must_use]
    pub fn with_spot_lag(mut self, days: i32) -> Self {
        self.spot_lag = Period::new(days, PeriodUnit::Day);
        self
    }

    /// Overrides the payment lag (business days). Standard CDS pay at accrual
    /// end (zero lag); nonzero expresses non-standard bilateral terms.
    #[must_use]
    pub fn with_payment_lag(mut self, days: i32) -> Self {
        self.payment_lag = Period::new(days, PeriodUnit::Day);
        self
    }

    /// Overrides the calendar the payment lag rolls on (default: the schedule
    /// calendar).
    #[must_use]
    pub fn with_payment_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
        self.payment_calendar = Some(calendar);
        self
    }

    /// The calendar the payment lag rolls on: the explicit payment calendar when
    /// set, else the schedule calendar.
    pub fn payment_calendar_or_schedule(&self) -> Arc<dyn Calendar> {
        self.payment_calendar
            .clone()
            .unwrap_or_else(|| self.calendar.clone())
    }
}

/// Standard CDS convention (post-2015): quarterly ACT/360 coupons on the
/// weekend-only calendar, CDS-generated schedule, twentieth-IMM roll; the
/// North American standard contract, senior unsecured under `XR14`.
pub fn cds_standard() -> CdsTemplate {
    CdsTemplate {
        name: "CDS-STANDARD".to_string(),
        calendar: Arc::new(WeekendsOnly),
        business_day_convention: BusinessDayConvention::Following,
        day_count: DayCountFraction::Act360,
        frequency: Frequency::Quarterly,
        date_generation: DateGenerationRule::Cds,
        roll: RollConvention::ImmTwentieth,
        spot_lag: Period::new(1, PeriodUnit::Day),
        payment_lag: Period::new(0, PeriodUnit::Day),
        payment_calendar: None,
        standard_coupon: 0.01,
        seniority: Seniority::SeniorUnSec,
        doc_clause: DocClause::XR14,
    }
}

/// The European standard contract: [`cds_standard`]'s schedule conventions,
/// senior unsecured under `MM14` — what an iTraxx constituent trades under.
pub fn cds_standard_europe() -> CdsTemplate {
    CdsTemplate {
        name: "CDS-STANDARD-EU".to_string(),
        doc_clause: DocClause::MM14,
        ..cds_standard()
    }
}

/// The conventions of a credit index family (CDX / iTraxx): the underlying
/// homogeneous-pool CDS conventions plus the family's standard coupon and
/// standard recovery assumption. Booked through the index CDS builders, which
/// take the family, the series and, for a CDO tranche, the attachment points;
/// also constructible directly on the instruments.
#[derive(Clone)]
pub struct CreditIndexTemplate {
    /// Family name: `"CDX.NA.IG"`, `"CDX.NA.HY"`, `"ITRAXX.EUROPE"` or
    /// `"ITRAXX.XOVER"`.
    pub family: String,
    /// Contract currency (ISO 4217).
    pub currency: String,
    /// Standard fixed running coupon (decimal; 100bp for investment grade,
    /// 500bp for high yield and crossover).
    pub standard_coupon: f64,
    /// The family's standard recovery assumption (market convention).
    pub standard_recovery: f64,
    /// Underlying CDS schedule conventions.
    pub cds: CdsTemplate,
    /// A series the family is known to have rolled, and the nominal date it
    /// rolled on — the anchor every other series' dates count from, six
    /// months a series. Its day is the family's roll day: the 20th, or the
    /// 27th for CDX North America High Yield.
    pub anchor: (u32, jiff::civil::Date),
}

impl CreditIndexTemplate {
    /// The nominal date `series` rolled (or will roll) on: the family's roll
    /// day of March or September, six months a series from its anchor.
    /// Trading in a series opens on the first business day on or after it.
    #[must_use]
    pub fn series_roll(&self, series: u32) -> jiff::civil::Date {
        let (anchor, rolled) = self.anchor;
        let months = (i64::from(series) - i64::from(anchor)) * 6;
        shift_months(rolled, months)
    }

    /// The series on the run on `date`: the latest to have rolled on or
    /// before it.
    #[must_use]
    pub fn on_the_run(&self, date: jiff::civil::Date) -> u32 {
        let (anchor, rolled) = self.anchor;
        let months = (i64::from(date.year()) - i64::from(rolled.year())) * 12
            + i64::from(date.month())
            - i64::from(rolled.month());
        let mut series = i64::from(anchor) + months.div_euclid(6);
        // A roll month before its roll day still runs the series before.
        while self.series_roll(u32::try_from(series).unwrap_or(0)) > date {
            series -= 1;
        }
        u32::try_from(series.max(1)).unwrap_or(1)
    }

    /// The maturity of `series` at `tenor_years`: the standard CDS date three
    /// months after its roll month and the tenor on — the 20th of June for a
    /// March series, of December for a September one, whatever day of the
    /// month the family rolls on. An off-the-run series keeps the maturity it
    /// was launched with.
    ///
    /// # Panics
    /// Never: every month has a 20th.
    #[must_use]
    pub fn series_maturity(&self, series: u32, tenor_years: u32) -> jiff::civil::Date {
        let roll = self
            .series_roll(series)
            .with()
            .day(20)
            .build()
            .expect("the 20th exists every month");
        shift_months(roll, 3 + 12 * i64::from(tenor_years))
    }
}

/// `date` moved by `months`, its day kept — every date here is a 20th or a
/// 27th, which every month has.
fn shift_months(date: jiff::civil::Date, months: i64) -> jiff::civil::Date {
    date + jiff::Span::new().months(months)
}

/// The credit index families this crate carries a standard template for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreditIndexFamily {
    /// CDX North America Investment Grade.
    CdxNaIg,
    /// CDX North America High Yield.
    CdxNaHy,
    /// iTraxx Europe.
    ItraxxEurope,
    /// iTraxx Crossover.
    ItraxxXover,
}

impl_vocabulary! {
    CreditIndexFamily, "credit index family";
    CdxNaIg      => "CDX.NA.IG";
    CdxNaHy      => "CDX.NA.HY";
    ItraxxEurope => "ITRAXX.EUROPE";
    ItraxxXover  => "ITRAXX.XOVER";
}

impl CreditIndexFamily {
    /// The standard template for this family.
    #[must_use]
    pub fn template(self) -> CreditIndexTemplate {
        match self {
            CreditIndexFamily::CdxNaIg => cdx_na_ig(),
            CreditIndexFamily::CdxNaHy => cdx_na_hy(),
            CreditIndexFamily::ItraxxEurope => itraxx_europe(),
            CreditIndexFamily::ItraxxXover => itraxx_xover(),
        }
    }
}

/// CDX North America Investment Grade: USD, 100bp standard coupon, 40%
/// standard recovery, standard CDS schedule conventions.
///
/// # Panics
/// Never: the anchor is a valid calendar date.
pub fn cdx_na_ig() -> CreditIndexTemplate {
    CreditIndexTemplate {
        family: "CDX.NA.IG".to_string(),
        currency: "USD".to_string(),
        standard_coupon: 0.01,
        standard_recovery: 0.40,
        cds: cds_standard(),
        // Series 45 is taken as the September 2025 roll.
        anchor: (45, jiff::civil::Date::new(2025, 9, 20).expect("a date")),
    }
}

/// iTraxx Europe (Main): EUR, 100bp standard coupon, 40% standard recovery,
/// standard CDS schedule conventions.
///
/// # Panics
/// Never: the anchor is a valid calendar date.
pub fn itraxx_europe() -> CreditIndexTemplate {
    CreditIndexTemplate {
        family: "ITRAXX.EUROPE".to_string(),
        currency: "EUR".to_string(),
        standard_coupon: 0.01,
        standard_recovery: 0.40,
        cds: cds_standard_europe(),
        // Series 44 is taken as the September 2025 roll.
        anchor: (44, jiff::civil::Date::new(2025, 9, 20).expect("a date")),
    }
}

/// CDX North America High Yield: USD, 500bp standard coupon, 30% standard
/// recovery, standard CDS schedule conventions. It rolls a week after the
/// investment-grade index, on the 27th of March and September, and matures
/// with it on the 20th of June and December.
///
/// # Panics
/// Never: the anchor is a valid calendar date.
pub fn cdx_na_hy() -> CreditIndexTemplate {
    CreditIndexTemplate {
        family: "CDX.NA.HY".to_string(),
        currency: "USD".to_string(),
        standard_coupon: 0.05,
        standard_recovery: 0.30,
        cds: cds_standard(),
        // Series 45 rolled in September 2025, numbered with CDX.NA.IG. The
        // S&P CDX rules set the high-yield roll on the 27th; series 46 and 47
        // first traded on 27 March and 28 September 2026 (the 27th a Sunday).
        anchor: (45, jiff::civil::Date::new(2025, 9, 27).expect("a date")),
    }
}

/// iTraxx Crossover: EUR, 500bp standard coupon, 40% standard recovery, the
/// European standard CDS conventions. It rolls and matures with iTraxx
/// Europe, series for series.
///
/// # Panics
/// Never: the anchor is a valid calendar date.
pub fn itraxx_xover() -> CreditIndexTemplate {
    CreditIndexTemplate {
        family: "ITRAXX.XOVER".to_string(),
        currency: "EUR".to_string(),
        standard_coupon: 0.05,
        standard_recovery: 0.40,
        cds: cds_standard_europe(),
        // Numbered with iTraxx Europe: series 44 rolled in September 2025.
        anchor: (44, jiff::civil::Date::new(2025, 9, 20).expect("a date")),
    }
}

/// Registry rows for the credit group.
pub static CREDIT: &[TemplateEntry] = &[
    TemplateEntry {
        group: "credit",
        name: "cds_standard",
        code: "CDS-STANDARD",
        make: || AnyTemplate::Cds(cds_standard()),
    },
    TemplateEntry {
        group: "credit",
        name: "cds_standard_europe",
        code: "CDS-STANDARD-EU",
        make: || AnyTemplate::Cds(cds_standard_europe()),
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::templates::registry;

    #[test]
    fn cds_standard_resolves_with_imm_twentieth_roll() {
        match registry::lookup("CDS-STANDARD") {
            Some(AnyTemplate::Cds(t)) => {
                assert_eq!(t.name, cds_standard().name);
                assert_eq!(t.frequency, Frequency::Quarterly);
                assert_eq!(t.roll, RollConvention::ImmTwentieth);
                assert_eq!(t.date_generation, DateGenerationRule::Cds);
            }
            _ => panic!("CDS-STANDARD did not resolve to a CDS template"),
        }
    }

    /// The two standard templates state the tier and clause a contract on
    /// them references; the European one differs only in its clause.
    #[test]
    fn the_standard_templates_state_their_tier_and_clause() {
        let na = cds_standard();
        let eu = cds_standard_europe();
        assert_eq!(
            (na.seniority, na.doc_clause),
            (Seniority::SeniorUnSec, DocClause::XR14)
        );
        assert_eq!(
            (eu.seniority, eu.doc_clause),
            (Seniority::SeniorUnSec, DocClause::MM14)
        );
        assert_eq!(eu.frequency, na.frequency);
        assert_eq!(eu.roll, na.roll);
        assert_eq!(itraxx_europe().cds.doc_clause, DocClause::MM14);
        assert_eq!(cdx_na_ig().cds.doc_clause, DocClause::XR14);
        assert!(matches!(
            registry::lookup("CDS-STANDARD-EU"),
            Some(AnyTemplate::Cds(t)) if t.doc_clause == DocClause::MM14
        ));
    }
}
