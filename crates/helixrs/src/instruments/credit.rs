//! Credit instruments.
mod conventions;
pub use conventions::*;

use jiff::civil::Date;

use crate::cashflows::coupons::{AnyCoupon, Direction};
use crate::cashflows::legs::{Leg, LegTerms, PaymentRule, fixed_rate_leg};
use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;
use crate::market::context::CollateralSpec;
use crate::models::credit::{Copula, RecoveryModel};
use crate::statics::conventions::{BusinessDayConvention, DateGenerationRule, StubPeriodType};
use crate::statics::credit_identity::{CreditCurveId, CreditIndexId, ReferenceEntity};
use crate::statics::imm::cds_standard_maturity_months;
use crate::statics::money::Currency;
use crate::statics::schedules::Schedule;
use crate::statics::templates::credit::{CdsTemplate, CreditIndexTemplate};

/// How premium accrued since the last coupon date is settled on default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AccrualOnDefault {
    /// Premium accrued from the last coupon to the default time, integrated
    /// exactly as the ISDA CDS Standard Model does — per coupon, over every
    /// curve node inside it, with the half-day bias — the standard contract's
    /// convention.
    #[default]
    Proportional,
    /// Half a coupon period's accrual on default — the midpoint approximation.
    Halfway,
    /// No accrual on default.
    None,
}

impl_vocabulary! {
    AccrualOnDefault, "accrual on default";
    Proportional => "proportional";
    Halfway => "halfway";
    None => "none";
}

/// When a payment contingent on a default is made, and so discounted from, on
/// a credit-linked swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DefaultPaymentTime {
    /// At the default itself: the integration interval's midpoint stands in
    /// for the default time.
    #[default]
    AtDefault,
    /// On the first scheduled payment date on or after the default.
    AtPeriodEnd,
    /// On the leg's final payment date, whenever the default.
    AtMaturity,
}

impl_vocabulary! {
    DefaultPaymentTime, "default payment time";
    AtDefault   => "at_default";
    AtPeriodEnd => "at_period_end";
    AtMaturity  => "at_maturity";
}

/// A single-name credit default swap.
///
/// The premium leg is an ordinary compiled fixed leg — the running spread is a
/// coupon rate like any other. What makes this a credit product is the
/// protection leg, which is not a leg of cashflows at all: it pays on an event
/// whose timing is a distribution, so it is described by the grid its integral
/// is taken over rather than by dated payments.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditDefaultSwap {
    /// The premium leg, paying the running spread.
    pub premium: Leg,
    /// The notional protected.
    pub notional: f64,
    /// The dates the protection integral steps over, ascending and covering the
    /// protected period. Built once, curve-free.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub protection_grid: Vec<Date>,
    /// The recovery assumed when the contract fixes one. `None` uses the
    /// entity's market recovery, and a trade that needs one says so through its
    /// risk factors.
    pub fixed_recovery: Option<f64>,
    /// The credit curve the contract is valued on — a reference entity in
    /// the contract's currency, or an index.
    pub credit: CreditCurveId,
    /// The contract's currency.
    pub currency: Currency,
    /// What the trade is collateralised against.
    pub collateral: CollateralSpec,
    /// The protection start date. The premium schedule may begin earlier —
    /// a standard contract accrues from the prior IMM date — but no default
    /// before this date is covered.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub effective: Date,
    /// How premium accrued since the last coupon is settled on default.
    pub accrual_on_default: AccrualOnDefault,
    /// The upfront the protection buyer pays at settlement, as a decimal of
    /// the notional.
    pub upfront: f64,
    /// The cash-settlement date the upfront and the accrual rebate are paid
    /// on — T+3 business days for the standard contract, as the ISDA standard
    /// model discounts them. `None` settles at valuation, undiscounted: a
    /// contract built without a trade date has no settlement to discount from.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub cash_settlement: Option<Date>,
}

impl crate::instruments::Product for CreditDefaultSwap {
    /// Re-struck at the running coupon `rate`.
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        Some(crate::instruments::AnyInstrument::Cds(
            self.clone().with_running_coupon(rate),
        ))
    }

    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        vec![("effective", self.effective), ("maturity", self.maturity())]
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // One premium leg; the protection side is not a coupon schedule.
        Some(vec![&self.premium])
    }
}

/// What a credit default swap resolved to when it was priced: each part of its
/// value, signed as it enters that value, and the risky annuity behind its
/// quote.
///
/// The parts sum to `npv`. They are reported signed rather than
/// as magnitudes because a protection buyer's premium leg is a cost and its
/// protection leg is a benefit, and a reader needs to know which is which
/// without inferring it from a side.
///
/// The premium leg here is the **survival-weighted** one the pricer computes.
/// It is not what summing the contract's cashflow leg gives: that leg is a
/// schedule of coupons, and discounting it without weighting each by the
/// probability of surviving to collect it values a bond, not a swap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CdsDiagnostics {
    /// The valuation conventions used to compute these components.
    pub cds_config: IsdaCdsConfig,
    /// The survival-weighted premium leg.
    pub premium: f64,
    /// The premium accrued to the default date, under the contract's
    /// accrual-on-default convention.
    pub accrual: f64,
    /// The accrual the first coupon charges for but protection did not cover,
    /// returned at cash settlement and discounted from it.
    pub rebate: f64,
    /// The upfront, as money rather than as a decimal of the notional,
    /// discounted from the cash-settlement date it is paid on.
    pub upfront: f64,
    /// The protection leg: the default-time integral over the contract's grid.
    pub protection: f64,
    /// The risky annuity at unit coupon, which is what the quote divides by.
    /// Unsigned: it is a per-unit-coupon cost, not a value.
    pub annuity: f64,
}

impl CdsDiagnostics {
    /// The contract's value: its parts, which are already signed, added up.
    #[must_use]
    pub fn npv(&self) -> f64 {
        self.premium + self.accrual + self.rebate + self.upfront + self.protection
    }
}

impl CreditDefaultSwap {
    /// Whether this contract buys protection.
    ///
    /// Derived from the premium leg rather than stored beside it: a protection
    /// buyer pays the premium, so holding both a direction and a side would be
    /// holding one fact twice and inviting the two to disagree.
    #[must_use]
    pub fn buys_protection(&self) -> bool {
        self.premium.direction() == crate::cashflows::coupons::Direction::Pay
    }

    /// Whether this contract needs the entity's market recovery to price.
    #[must_use]
    pub fn needs_market_recovery(&self) -> bool {
        self.fixed_recovery.is_none()
    }

    /// The accrued the buyer is charged for but does not own, at **unit
    /// coupon** — the notional accrued from the premium leg's first accrual
    /// start to the protection start.
    ///
    /// A standard contract accrues from the prior IMM date while protection
    /// begins a spot lag past the trade date, so the first coupon charges the
    /// buyer for days before they were covered. The contract settles that by
    /// rebating those days, and a trade struck late in a coupon period rebates
    /// almost a whole coupon: at unit coupon this is `N · τ(first accrual,
    /// protection start)` on the first coupon's own day count.
    ///
    /// Zero where protection begins on or before the first accrual — which is
    /// every contract whose schedule starts at its own effective date, so a
    /// non-standard build is unaffected.
    #[must_use]
    pub fn accrued_to_effective(&self) -> f64 {
        let Some(first) = self.premium.coupons().first() else {
            return 0.0;
        };
        let (Some(start), Some(day_count)) = (first.accrual_start(), first.day_count()) else {
            return 0.0;
        };
        if self.effective <= start {
            return 0.0;
        }
        first.notional() * day_count.year_fraction(start, self.effective)
    }
}

/// Business days from trade to cash settlement of a standard contract's
/// upfront and accrual rebate (the post-2009 ISDA standard, T+3).
pub(crate) const CASH_SETTLEMENT_BUSINESS_DAYS: i64 = 3;

/// The standard premium leg on `schedule` at `coupon`: a fixed-rate leg whose
/// final period accrues through its end date inclusive — ACT/360 with the
/// last day added, as the ISDA standard model counts it (QuantLib calls the
/// same count its `lastPeriodDayCounter`) — so the
/// last coupon pays one day more than the plain fraction, and which is paid
/// on the maturity rolled to a business day on `calendar` under `convention`,
/// as every earlier coupon is paid on its rolled accrual end: a Sunday
/// maturity pays on the Monday.
///
/// The one place this is written. Both constructors of a
/// [`CreditDefaultSwap`] — [`standard_on`](CreditDefaultSwap::standard_on)
/// and the product builder — call it, so a curve calibrated through one path
/// prices a trade built through the other.
pub(crate) fn premium_leg(
    schedule: &Schedule,
    terms: &LegTerms,
    coupon: f64,
    calendar: &dyn crate::statics::calendars::Calendar,
    convention: BusinessDayConvention,
) -> Leg {
    let premium = fixed_rate_leg(schedule, terms, coupon);
    let direction = premium.direction();
    let mut coupons = premium.coupons().to_vec();
    if let Some(AnyCoupon::Fixed(last)) = coupons.last_mut() {
        last.accrual = last.day_count.year_fraction(
            last.accrual_start,
            last.accrual_end + jiff::Span::new().days(1),
        );
        last.payment_date = calendar.adjust(last.accrual_end, convention);
        last.payment_ordinal = crate::dates::ordinal(last.payment_date);
    }
    Leg::new(coupons, direction)
}

/// How long a standard credit contract runs: a whole number of years, which
/// matures on the CDS2015 roll for that tenor, or a stated maturity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CdsTerm {
    /// A tenor in whole years, maturing on the standard roll.
    Years(u32),
    /// A stated maturity date.
    Maturity(Date),
}

impl From<u32> for CdsTerm {
    fn from(years: u32) -> Self {
        CdsTerm::Years(years)
    }
}

impl From<Date> for CdsTerm {
    fn from(maturity: Date) -> Self {
        CdsTerm::Maturity(maturity)
    }
}

/// What a single-name contract references: an entity by name, which takes the
/// template's seniority and documentation clause, or a credit curve identity
/// stated in full.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CdsReference {
    /// The entity's name; seniority and clause come from the template.
    Entity(String),
    /// The credit curve's identity, in full.
    Curve(CreditCurveId),
}

impl From<&str> for CdsReference {
    fn from(entity: &str) -> Self {
        CdsReference::Entity(entity.to_owned())
    }
}

impl From<String> for CdsReference {
    fn from(entity: String) -> Self {
        CdsReference::Entity(entity)
    }
}

impl From<&String> for CdsReference {
    fn from(entity: &String) -> Self {
        CdsReference::Entity(entity.clone())
    }
}

impl From<CreditCurveId> for CdsReference {
    fn from(credit: CreditCurveId) -> Self {
        CdsReference::Curve(credit)
    }
}

/// A premium schedule stated on the contract rather than generated from the
/// CDS IMM dates.
#[derive(Clone, Copy, Debug)]
struct StatedSchedule {
    effective: Date,
    first_payment: Option<Date>,
    frequency: crate::statics::time::period::Period,
    roll: crate::statics::conventions::RollConvention,
}

/// A standard single-name CDS, stated a clause at a time: what every contract
/// has in [`CreditDefaultSwap::standard`], and each term that departs from
/// the standard contract by a `with_` method.
///
/// The defaults are the standard contract's: the template's standard running
/// coupon, protection bought, accrual on default
/// [`Proportional`](AccrualOnDefault::Proportional), and the CDS-generated
/// quarterly IMM-20th premium schedule.
#[derive(Clone)]
#[must_use = "a builder does nothing until `build` is called"]
pub struct CdsBuilder<'a> {
    template: &'a CdsTemplate,
    trade_date: Date,
    reference: CdsReference,
    currency: Currency,
    term: CdsTerm,
    notional: f64,
    coupon: f64,
    side: crate::core::sides::ProtectionSide,
    accrual_on_default: AccrualOnDefault,
    stated: Option<StatedSchedule>,
}

impl CdsBuilder<'_> {
    /// Pay `coupon` (a decimal) as the running premium, in place of the
    /// template's standard coupon.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_coupon(mut self, coupon: f64) -> Self {
        self.coupon = coupon;
        self
    }

    /// Take `side` of the protection: the buyer pays the premium leg.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_side(mut self, side: crate::core::sides::ProtectionSide) -> Self {
        self.side = side;
        self
    }

    /// Settle the premium accrued at a default under `rule`.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_accrual_on_default(mut self, rule: AccrualOnDefault) -> Self {
        self.accrual_on_default = rule;
        self
    }

    /// Take the premium dates from the contract rather than the standard
    /// model: protection and accrual from `effective`, a first premium on
    /// `first_payment` where one is stated (a front stub), then every
    /// `frequency` under `roll` to the maturity, which stays unadjusted.
    ///
    /// This is the reading of a confirmation that states its own dates — a
    /// legacy contract, or one booked off the IMM grid. The term must then be
    /// a stated maturity; a tenor in years still matures on the standard
    /// roll.
    #[must_use = "a builder clause returns the builder"]
    pub fn with_stated_schedule(
        mut self,
        effective: Date,
        first_payment: Option<Date>,
        frequency: impl Into<crate::statics::time::period::Period>,
        roll: crate::statics::conventions::RollConvention,
    ) -> Self {
        self.stated = Some(StatedSchedule {
            effective,
            first_payment,
            frequency: frequency.into(),
            roll,
        });
        self
    }

    /// The contract these terms state. Recovery floats (the entity's market
    /// recovery) and there is no upfront; both are set on the contract.
    ///
    /// # Errors
    /// [`CreditError::Schedule`] where the dates give no premium schedule: a
    /// maturity not after the date protection starts, or a stated first
    /// payment outside the term.
    pub fn build(self) -> Result<CreditDefaultSwap, CreditError> {
        let template = self.template;
        let maturity = match self.term {
            CdsTerm::Years(years) => cds_standard_maturity_months(self.trade_date, years * 12),
            CdsTerm::Maturity(maturity) => maturity,
        };
        let credit = match self.reference {
            CdsReference::Entity(entity) => {
                ReferenceEntity::new(entity, template.seniority, template.doc_clause)
                    .in_currency(self.currency)
            }
            CdsReference::Curve(credit) => credit,
        };
        #[allow(clippy::single_match_else, reason = "the two schedules read as a pair")]
        let (effective, schedule) = match self.stated {
            Some(stated) => (
                stated.effective,
                Schedule::builder(
                    stated.effective,
                    maturity,
                    stated.frequency,
                    template.calendar.as_ref(),
                )
                .with_business_day_convention(template.business_day_convention)
                .with_roll_convention(stated.roll)
                .with_terminal_convention(BusinessDayConvention::Unadjusted)
                .with_first_regular_start(stated.first_payment)
                .build()?,
            ),
            None => {
                // The step-in date: the trade date plus the lag in **calendar**
                // days, unadjusted — the ISDA standard model's `stepinDate = T
                // + 1`. Rolling it to a business day would start a Friday
                // trade's protection on the Monday, two days late.
                let effective = self.trade_date
                    + jiff::Span::new().days(i64::from(template.spot_lag.in_days().unwrap_or(1)));
                (
                    effective,
                    Schedule::builder(
                        effective,
                        maturity,
                        template.frequency,
                        template.calendar.as_ref(),
                    )
                    .with_business_day_convention(template.business_day_convention)
                    .with_roll_convention(template.roll)
                    .with_stub(StubPeriodType::ShortFinal)
                    .with_terminal_convention(BusinessDayConvention::Unadjusted)
                    .with_date_generation(DateGenerationRule::Cds)
                    .build()?,
                )
            }
        };
        let mut cds = CreditDefaultSwap::on_schedule(
            template,
            self.trade_date,
            credit,
            self.currency,
            effective,
            &schedule,
            self.notional,
            self.coupon,
            self.side,
        );
        cds.accrual_on_default = self.accrual_on_default;
        Ok(cds)
    }
}

impl CreditDefaultSwap {
    /// The ISDA standard contract from its template, to build from: on
    /// `reference` — an entity's name, or a credit curve identity — in
    /// `currency`, for `term` — a whole number of years, maturing on the
    /// CDS2015 roll, or a maturity date — on `notional`.
    ///
    /// Built as it stands, the contract buys protection at the template's
    /// standard coupon from the template's spot lag past the trade date, on
    /// a CDS-generated quarterly IMM-20th premium schedule whose first
    /// accrual starts at the prior IMM date and whose terminal date is
    /// unadjusted. Each departure is a `with_` method on the
    /// [`CdsBuilder`].
    pub fn standard(
        template: &CdsTemplate,
        trade_date: Date,
        reference: impl Into<CdsReference>,
        currency: Currency,
        term: impl Into<CdsTerm>,
        notional: f64,
    ) -> CdsBuilder<'_> {
        CdsBuilder {
            template,
            trade_date,
            reference: reference.into(),
            currency,
            term: term.into(),
            notional,
            coupon: template.standard_coupon,
            side: crate::core::sides::ProtectionSide::Buyer,
            accrual_on_default: AccrualOnDefault::Proportional,
            stated: None,
        }
    }

    /// Settles the premium accrued at a default under `rule`.
    #[must_use]
    pub fn with_accrual_on_default(mut self, rule: AccrualOnDefault) -> Self {
        self.accrual_on_default = rule;
        self
    }

    /// The contract on `schedule`, protected from `effective`.
    #[allow(clippy::too_many_arguments)]
    fn on_schedule(
        template: &CdsTemplate,
        trade_date: Date,
        credit: CreditCurveId,
        currency: Currency,
        effective: Date,
        schedule: &Schedule,
        notional: f64,
        coupon: f64,
        side: crate::core::sides::ProtectionSide,
    ) -> Self {
        let terms = LegTerms {
            notional,
            day_count: template.day_count,
            currency,
            direction: match side {
                crate::core::sides::ProtectionSide::Buyer => Direction::Pay,
                crate::core::sides::ProtectionSide::Seller => Direction::Receive,
            },
            payment: PaymentRule::none(),
        };
        let premium = premium_leg(
            schedule,
            &terms,
            coupon,
            template.calendar.as_ref(),
            template.business_day_convention,
        );
        Self {
            premium,
            notional,
            protection_grid: schedule.dates.clone(),
            fixed_recovery: None,
            credit,
            currency,
            collateral: CollateralSpec::Currency(currency),
            effective,
            accrual_on_default: AccrualOnDefault::Proportional,
            upfront: 0.0,
            cash_settlement: Some(
                template
                    .calendar
                    .add_business_days(trade_date, CASH_SETTLEMENT_BUSINESS_DAYS),
            ),
        }
    }

    /// A forward-starting contract: protection from `protection_start`, the
    /// trade's settlement unchanged. The premium
    /// leg keeps the coupons whose accrual ends after the start (a standard
    /// contract accrues from the prior IMM date) and the protection grid
    /// begins with the first of them.
    ///
    /// # Errors
    /// A [`CreditError`] on or after the last coupon's accrual end.
    pub fn with_protection_start(mut self, protection_start: Date) -> Result<Self, CreditError> {
        let coupons: Vec<_> = self
            .premium
            .coupons()
            .iter()
            .filter(|c| c.accrual_end().is_none_or(|end| end > protection_start))
            .cloned()
            .collect();
        let Some(first) = coupons
            .first()
            .and_then(super::super::cashflows::coupons::AnyCoupon::accrual_start)
        else {
            return Err(CreditError::StartAfterMaturity(protection_start));
        };
        self.protection_grid.retain(|d| *d >= first);
        self.premium = Leg::new(coupons, self.premium.direction());
        self.effective = protection_start;
        Ok(self)
    }

    /// Sets the upfront the buyer pays at settlement, as a decimal of notional.
    #[must_use]
    pub fn with_upfront(mut self, upfront: f64) -> Self {
        self.upfront = upfront;
        self
    }

    /// Locks a contractual recovery on the trade.
    #[must_use]
    pub fn with_fixed_recovery(mut self, recovery: f64) -> Self {
        self.fixed_recovery = Some(recovery);
        self
    }

    /// The contract re-struck at the running coupon `coupon`: every fixed
    /// premium coupon's rate replaced, its dates, accruals and side kept —
    /// the contract a par-quoted ladder calibration instrument is at another quote.
    #[must_use]
    pub(crate) fn with_running_coupon(mut self, coupon: f64) -> Self {
        self.premium = self.premium.with_fixed_rate(coupon);
        self
    }

    /// The contract's maturity — the last premium date.
    ///
    /// # Panics
    /// If the contract has no premium dates, which the constructors prevent.
    #[must_use]
    pub fn maturity(&self) -> Date {
        *self.protection_grid.last().expect("a CDS has a maturity")
    }

    /// The day protection is integrated from, under the ISDA standard model:
    /// the effective protection start — the protection start, or the day after
    /// `as_of` if that is later — less one day, because protection covers its
    /// first day from the start of that day. For a standard contract valued on
    /// its trade date this is the trade date itself.
    #[must_use]
    pub fn protection_observed_from(&self, as_of: Date) -> Date {
        self.effective.max(as_of + jiff::Span::new().days(1)) - jiff::Span::new().days(1)
    }

    /// The protection integral's grid from `as_of`: the day protection is
    /// observed from ([`protection_observed_from`](Self::protection_observed_from)),
    /// every premium date and every curve node strictly inside, and the
    /// maturity — so that every interval carries a flat hazard and a flat
    /// forward, which is what the closed-form kernels assume. Empty once
    /// protection has expired.
    ///
    /// `pillars` are the nodes of both curves, discount and survival: a
    /// discount pillar inside an interval would otherwise average two forwards.
    #[must_use]
    pub fn integration_grid(&self, as_of: Date, pillars: &[Date]) -> Vec<Date> {
        let maturity = self.maturity();
        let start = self.protection_observed_from(as_of);
        if start >= maturity {
            return Vec::new();
        }
        // Sized for every candidate, so the filter's unknown length grows
        // nothing.
        let mut grid: Vec<Date> =
            Vec::with_capacity(self.protection_grid.len() + pillars.len() + 2);
        grid.extend(
            std::iter::once(start)
                .chain(self.protection_grid.iter().copied())
                .chain(pillars.iter().copied())
                .filter(|d| *d >= start && *d <= maturity)
                .chain(std::iter::once(maturity)),
        );
        grid.sort_unstable();
        grid.dedup();
        grid
    }

    /// The accrual of the premium period enclosing the midpoint of `[a, b]`
    /// — the `α` of the halfway accrual-on-default convention.
    #[must_use]
    pub fn enclosing_accrual(&self, a: Date, b: Date) -> f64 {
        let mid = a + jiff::Span::new().days((b - a).get_days() / 2);
        let coupons = self.premium.coupons();
        for c in coupons {
            if mid <= c.payment_date() {
                return c.year_fraction();
            }
        }
        coupons
            .last()
            .map_or(0.0, crate::cashflows::coupons::AnyCoupon::year_fraction)
    }
}

/// The ISDA protection kernel over one interval of a flat hazard `h` and flat
/// forward `r`: `h·DF(a)·S(a)·(1 − e^{−kΔ})/k`, `k = r + h`, with the
/// `|kΔ| → 0` series `Δ·(1 − kΔ/2 + k²Δ²/6)`.
#[must_use]
pub fn protection_kernel<R: Scalar>(h: R, df_a: R, s_a: R, r: R, delta: f64) -> R {
    let k = r + h;
    let prefix = h * df_a * s_a;
    if (k.value() * delta).abs() < 1e-8 {
        let k_dt = k * delta;
        let factor = -k_dt * 0.5 + k_dt * k_dt * (1.0 / 6.0) + 1.0;
        prefix * factor * delta
    } else {
        let one_minus_exp = -(-(k * delta)).exponential() + 1.0;
        prefix * (one_minus_exp / k)
    }
}

/// The halfway accrual-on-default kernel at unit coupon: `(α/2)` of the
/// protection kernel, `α` the enclosing coupon's accrual.
#[must_use]
pub(crate) fn accrual_halfway_kernel<R: Scalar>(
    alpha: f64,
    h: R,
    df_a: R,
    s_a: R,
    r: R,
    delta: f64,
) -> R {
    protection_kernel(h, df_a, s_a, r, delta) * (0.5 * alpha)
}

/// The proportional accrual-on-default kernel over one interval `[a, b]` of
/// length `delta` years that starts `lead` years into the coupon's accrual:
/// `∫ₐᵇ (lead + (t − a)) · DF(t) · (−dS(t))` under a flat hazard `h` and a
/// flat forward `r` on the interval, in closed form
/// `h·DF(a)·S(a)·[lead·(1 − e^{−kδ})/k + (1 − e^{−kδ}(1 + kδ))/k²]` with
/// `k = r + h`, by its series where `kδ` is small. Divided by the coupon's
/// whole accrual, it is the fraction of the coupon accrued to the default,
/// weighted and discounted — what a contingent coupon settles under
/// [`AccrualOnDefault::Proportional`].
pub(crate) fn accrual_proportional_kernel<R: Scalar>(
    lead: f64,
    h: R,
    df_a: R,
    s_a: R,
    r: R,
    delta: f64,
) -> R {
    let k = r + h;
    let prefix = h * df_a * s_a;
    let x = k * delta;
    if x.value().abs() < 1e-4 {
        let x2 = x * x;
        let first = (-x * 0.5 + x2 * (1.0 / 6.0) - x2 * x * (1.0 / 24.0) + 1.0) * delta;
        let second =
            (-x * (1.0 / 3.0) + x2 * (1.0 / 8.0) - x2 * x * (1.0 / 30.0) + 0.5) * (delta * delta);
        prefix * (first * lead + second)
    } else {
        let e = (-x).exponential();
        let first = (-e + 1.0) / k;
        let second = (-e * (x + 1.0) + 1.0) / (k * k);
        prefix * (first * lead + second)
    }
}

/// A credit trade that cannot be built as specified.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CreditError {
    /// The dates give no premium schedule: a maturity not after the date
    /// protection starts, or a stated first payment outside the term.
    Schedule(crate::statics::schedules::ScheduleError),
    /// An index factor outside `(0, 1]`: the remaining notional fraction of
    /// an index is a share of what was issued.
    IndexFactor(f64),
    /// A finite pool of no names.
    PoolNames,
    /// Tranche bounds not satisfying `0 ≤ attach < detach ≤ 1`.
    Tranche {
        /// The attachment point.
        attach: f64,
        /// The detachment point.
        detach: f64,
    },
    /// A basket with no constituents.
    EmptyBasket,
    /// A protection start on or after the contract's maturity.
    StartAfterMaturity(Date),
    /// A constituent named twice.
    DuplicateEntity(String),
    /// A trigger rank outside `1..=k`.
    Rank {
        /// The rank asked for.
        n: usize,
        /// The basket size.
        basket: usize,
    },
    /// A correlation outside `[0, 1)`.
    Correlation(f64),
    /// A credit event's weight that is not positive or exceeds the factor
    /// the index has left.
    EventWeight {
        /// The defaulted name's weight.
        weight: f64,
        /// The factor the index had left.
        factor: f64,
    },
    /// An auction recovery outside `[0, 1]`.
    AuctionRecovery(f64),
    /// A stochastic-recovery floor outside `[0, 1)`.
    RecoveryFloor(f64),
    /// A Student-t copula's degree of freedom outside `(2, ∞)`.
    DegreesOfFreedom(f64),
    /// A Student-t copula named by one degree of freedom without the other.
    DegreesOfFreedomPair,
    /// A Student-t copula with one degree of freedom from the contract and
    /// the other from the market: the market marks the pair together.
    DegreesOfFreedomSource,
    /// A spelling that names neither a number nor `"Market"`.
    Mark(String),
    /// A credit event outside the contract's protection.
    EventOutsideProtection(Date),
}

impl std::fmt::Display for CreditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CreditError::IndexFactor(factor) => {
                write!(f, "index factor {factor} outside (0, 1]")
            }
            CreditError::Schedule(error) => {
                write!(f, "the contract's dates give no premium schedule: {error}")
            }
            CreditError::PoolNames => write!(f, "a finite pool needs at least one name"),
            CreditError::Tranche { attach, detach } => write!(
                f,
                "invalid tranche bounds: need 0 ≤ attach < detach ≤ 1, got [{attach}, {detach}]"
            ),
            CreditError::EmptyBasket => write!(f, "a basket needs at least one constituent"),
            CreditError::StartAfterMaturity(d) => {
                write!(
                    f,
                    "a CDS's protection must start before its maturity, not on {d}"
                )
            }
            CreditError::DuplicateEntity(e) => write!(f, "constituent {e} named twice"),
            CreditError::Rank { n, basket } => write!(f, "trigger rank {n} outside 1..={basket}"),
            CreditError::Correlation(rho) => write!(f, "correlation {rho} outside [0, 1)"),
            CreditError::EventWeight { weight, factor } => write!(
                f,
                "a credit event's weight {weight} must be positive and at most the index's \
                 remaining factor {factor}"
            ),
            CreditError::AuctionRecovery(r) => {
                write!(f, "an auction recovery {r} outside [0, 1]")
            }
            CreditError::RecoveryFloor(floor) => {
                write!(f, "a recovery floor {floor} outside [0, 1)")
            }
            CreditError::DegreesOfFreedom(dof) => write!(
                f,
                "a Student-t copula's degrees of freedom {dof} outside (2, ∞)"
            ),
            CreditError::DegreesOfFreedomPair => write!(
                f,
                "a Student-t copula needs both factor_dof and idiosyncratic_dof"
            ),
            CreditError::DegreesOfFreedomSource => write!(
                f,
                "a Student-t copula takes both degrees of freedom from the contract or both \
                 from the market (\"Market\"), not one of each"
            ),
            CreditError::Mark(spelling) => write!(
                f,
                "{spelling:?} names no tranche model input: give a number (the contract's) or \
                 \"Market\" (the market's mark for the tranche's index)"
            ),
            CreditError::EventOutsideProtection(date) => {
                write!(
                    f,
                    "a credit event on {date} falls outside the contract's protection"
                )
            }
        }
    }
}

impl std::error::Error for CreditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CreditError::Schedule(error) => Some(error),
            _ => None,
        }
    }
}

impl From<crate::statics::schedules::ScheduleError> for CreditError {
    fn from(error: crate::statics::schedules::ScheduleError) -> Self {
        CreditError::Schedule(error)
    }
}

// --- index CDS ---------------------------------------------------------------------

/// A credit event on one constituent of an index: the defaulted entity, its
/// weight in the index (a share of the original notional, 1/125 for CDX IG),
/// the recovery the ISDA auction fixed, and the event date.
#[derive(Clone, Debug, PartialEq)]
pub struct CreditEvent {
    /// The defaulted reference entity.
    pub entity: String,
    /// Its weight, a share of the original index notional.
    pub weight: f64,
    /// The auction's final price, as a recovery rate.
    pub auction_recovery: f64,
    /// The event date.
    pub event_date: Date,
}

/// What a credit event settles on an index position, each amount signed to
/// the holder: the protection on the defaulted weight, `notional·w·(1 − R)`,
/// received by a protection buyer; and the premium accrued on that weight
/// over the running period to the event date, paid by the buyer.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexSettlement {
    /// The defaulted entity.
    pub entity: String,
    /// The event date.
    pub event_date: Date,
    /// The protection, signed to the holder.
    pub protection: f64,
    /// The accrued premium on the defaulted weight, signed to the holder.
    pub accrued: f64,
}

/// Refuses an event `cds` cannot carry at the remaining `factor`: a weight
/// that is not positive or exceeds it, an auction recovery outside `[0, 1]`,
/// or an event date outside the protection.
fn check_event(
    cds: &CreditDefaultSwap,
    event: &CreditEvent,
    factor: f64,
) -> Result<(), CreditError> {
    if !(event.weight > 0.0 && event.weight <= factor + 1e-12) {
        return Err(CreditError::EventWeight {
            weight: event.weight,
            factor,
        });
    }
    if !(0.0..=1.0).contains(&event.auction_recovery) {
        return Err(CreditError::AuctionRecovery(event.auction_recovery));
    }
    let covered = cds.protection_grid.last().copied();
    if event.event_date < cds.effective || covered.is_none_or(|end| event.event_date > end) {
        return Err(CreditError::EventOutsideProtection(event.event_date));
    }
    Ok(())
}

/// `+1` for a protection buyer, `−1` for a seller.
fn holder_sign(cds: &CreditDefaultSwap) -> f64 {
    if cds.buys_protection() { 1.0 } else { -1.0 }
}

/// The premium per unit notional the running period has accrued by `date`:
/// the coupon `c·τ(start, date)` of the period whose accrual holds `date`,
/// zero on a coupon date.
fn running_accrual(cds: &CreditDefaultSwap, date: Date) -> f64 {
    cds.premium
        .coupons()
        .iter()
        .find_map(|coupon| match coupon {
            crate::cashflows::coupons::AnyCoupon::Fixed(c)
                if c.accrual_start <= date && date < c.accrual_end =>
            {
                Some(c.fixed_rate * c.day_count.year_fraction(c.accrual_start, date))
            }
            _ => None,
        })
        .unwrap_or(0.0)
}

/// An index CDS (CDX / iTraxx): the homogeneous-pool product.
///
/// Priced as the single-name decomposition on the **index survival curve** —
/// one curve standing in for every constituent, stored under the index id —
/// scaled by the **index factor**, the remaining notional fraction after
/// credit events (`1.0` on the run). The fair spread is factor-invariant;
/// the value scales linearly with the factor. The contract carries no
/// constituents; given them,
/// [`index_intrinsic`](crate::market::pricers::index_intrinsic) values the
/// replicating single-name portfolio and its duration-weighted spread, from
/// which the index basis follows.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IndexCreditDefaultSwap {
    /// The underlying standard contract on the index identity — family,
    /// series and version, read back through [`index`](Self::index).
    pub cds: CreditDefaultSwap,
    /// The remaining notional fraction, in `(0, 1]`.
    pub index_factor: f64,
}

impl crate::instruments::Product for IndexCreditDefaultSwap {
    /// Re-struck at the running coupon `rate`.
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        let mut index = self.clone();
        index.cds = index.cds.with_running_coupon(rate);
        Some(crate::instruments::AnyInstrument::IndexCds(Box::new(index)))
    }

    fn currency(&self) -> crate::statics::money::Currency {
        self.cds.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl IndexCreditDefaultSwap {
    /// A contract on `series` from its family template: the index id is
    /// `"{family}.{series}"`, the maturity the series' own at `tenor_years`
    /// ([`CreditIndexTemplate::series_maturity`] — an off-the-run series keeps
    /// the maturity it was launched with, whatever the trade date), the
    /// coupon the family's standard coupon, the schedule the standard CDS2015
    /// generation, recovery floating (the family's standard recovery is
    /// market data — store it under the index id), the factor `1.0`.
    ///
    /// # Panics
    /// If the family's currency code is not a currency, which a registered
    /// template's never is.
    #[must_use]
    pub fn standard(
        template: &CreditIndexTemplate,
        trade_date: Date,
        series: u32,
        tenor_years: u32,
        notional: f64,
        buys_protection: bool,
    ) -> Self {
        Self::standard_maturing(
            template,
            trade_date,
            series,
            template.series_maturity(series, tenor_years),
            notional,
            buys_protection,
        )
    }

    /// [`standard`](Self::standard) with the maturity supplied directly.
    ///
    /// The pair mirrors [`CreditDefaultSwap::standard`] and its twin: the
    /// tenor-taking form computes the CDS2015 maturity and delegates, so the
    /// roll rule has one reading and a caller holding a maturity off a confirm
    /// need not reproduce it.
    ///
    /// # Panics
    /// If the family's currency code is not a currency, which a registered
    /// template's never is.
    #[must_use]
    pub fn standard_maturing(
        template: &CreditIndexTemplate,
        trade_date: Date,
        series: u32,
        maturity: Date,
        notional: f64,
        buys_protection: bool,
    ) -> Self {
        let index = CreditIndexId::new(template.family.clone(), series, 1);
        let currency: Currency = template
            .currency
            .parse()
            .expect("an index family carries an ISO currency code");
        let cds = CreditDefaultSwap::standard(
            &template.cds,
            trade_date,
            CreditCurveId::Index(index),
            currency,
            maturity,
            notional,
        )
        .with_coupon(template.standard_coupon)
        .with_side(if buys_protection {
            crate::ProtectionSide::Buyer
        } else {
            crate::ProtectionSide::Seller
        })
        .build()
        .expect("a standard contract matures after its step-in date");
        Self {
            cds,
            index_factor: 1.0,
        }
    }

    /// The index — family, series, version — the curve and marks are keyed
    /// by, or none where the underlying was built on a single name's
    /// identity by hand.
    #[must_use]
    pub fn index(&self) -> Option<&CreditIndexId> {
        self.cds.credit.index()
    }

    /// Sets the index factor, validated to `(0, 1]`.
    ///
    /// # Errors
    /// [`CreditError::IndexFactor`] outside that range.
    pub fn with_index_factor(mut self, factor: f64) -> Result<Self, CreditError> {
        if !(factor > 0.0 && factor <= 1.0) {
            return Err(CreditError::IndexFactor(factor));
        }
        self.index_factor = factor;
        Ok(self)
    }

    /// The contract after `event`: the defaulted name removed, the factor
    /// reduced by its weight and the version incremented, as the index is
    /// re-versioned after an ISDA credit event — with what the event settles.
    ///
    /// # Errors
    /// [`CreditError`] for a weight that is not positive or exceeds the
    /// factor left, an auction recovery outside `[0, 1]`, or an event outside
    /// the contract's protection.
    pub fn after_credit_event(
        &self,
        event: &CreditEvent,
    ) -> Result<(Self, IndexSettlement), CreditError> {
        let factor = self.index_factor;
        check_event(&self.cds, event, factor)?;
        let sign = holder_sign(&self.cds);
        let on_weight = self.cds.notional * event.weight;
        let accrued = running_accrual(&self.cds, event.event_date) * on_weight;
        let remaining = (factor - event.weight).max(0.0);
        let mut after = self.clone();
        after.index_factor = remaining;
        if let CreditCurveId::Index(index) = &self.cds.credit {
            after.cds.credit = CreditCurveId::Index(index.next_version());
        }
        Ok((
            after,
            IndexSettlement {
                entity: event.entity.clone(),
                event_date: event.event_date,
                protection: sign * on_weight * (1.0 - event.auction_recovery),
                accrued: -sign * accrued,
            },
        ))
    }

    /// The contract after each of `events` in turn, and what each settles.
    ///
    /// # Errors
    /// As [`after_credit_event`](Self::after_credit_event), for the first
    /// event refused.
    pub fn after_credit_events(
        &self,
        events: &[CreditEvent],
    ) -> Result<(Self, Vec<IndexSettlement>), CreditError> {
        let mut contract = self.clone();
        let mut settled = Vec::with_capacity(events.len());
        for event in events {
            let (next, settlement) = contract.after_credit_event(event)?;
            contract = next;
            settled.push(settlement);
        }
        Ok((contract, settled))
    }

    /// Sets the version inside the index identity — the contract on another
    /// version of the same series, keyed to that version's curve.
    #[must_use]
    pub fn with_version(mut self, version: u32) -> Self {
        if let CreditCurveId::Index(index) = &self.cds.credit {
            self.cds.credit = CreditCurveId::Index(CreditIndexId::new(
                index.family.clone(),
                index.series,
                version,
            ));
        }
        self
    }

    /// The underlying contract protecting from `protection_start`; see
    /// [`CreditDefaultSwap::with_protection_start`].
    ///
    /// # Errors
    /// As the underlying's.
    pub fn with_protection_start(mut self, protection_start: Date) -> Result<Self, CreditError> {
        self.cds = self.cds.with_protection_start(protection_start)?;
        Ok(self)
    }

    /// Sets the upfront on the underlying contract.
    #[must_use]
    pub fn with_upfront(mut self, upfront: f64) -> Self {
        self.cds = self.cds.with_upfront(upfront);
        self
    }

    /// Locks a contractual recovery on the underlying contract.
    #[must_use]
    pub fn with_fixed_recovery(mut self, recovery: f64) -> Self {
        self.cds = self.cds.with_fixed_recovery(recovery);
        self
    }
}

// --- credit-linked note ------------------------------------------------------------

/// A credit-linked note: the funded single-name credit product.
///
/// The investor pays par at issue and is long credit: while the entity
/// survives they receive the fixed coupons and par at maturity; on default
/// the note redeems at recovery. The value reuses the CDS legs —
/// `coupons + N·DF(T)·S(T) + protection·R/(1−R)` — the premium leg being
/// the survival-weighted fixed leg, the protection integral rescaled from
/// `(1−R)` to `R` of face.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditLinkedNote {
    /// The underlying contract, built from the investor's (protection
    /// seller's) side with the note's coupon as its running spread.
    pub cds: CreditDefaultSwap,
    /// `+1` for the investor, `−1` for the issuer.
    pub position: crate::core::sides::Position,
}

/// A European option on a CDS: the right at `expiry` to enter `underlying` —
/// the CDS it exercises into, its protection starting after expiry — as a
/// **payer** (buying protection at the `strike` spread) or a **receiver**
/// (selling it), held long or `short`.
///
/// Priced at the vol the market's credit vol surface for the underlying's
/// name quotes at expiry, under one of three [`CdsOptionStyle`]s.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CreditDefaultSwapOption {
    /// The CDS the option exercises into.
    pub underlying: CreditDefaultSwap,
    /// The exercise date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub expiry: Date,
    /// The strike spread, as a decimal.
    pub strike: f64,
    /// A payer (the right to buy protection) or a receiver.
    pub kind: crate::statics::conventions::Side,
    /// The seller's side: the holder's value negated.
    pub short: bool,
    /// What a default before expiry does, and how the option is priced.
    pub style: CdsOptionStyle,
    /// How `strike` is quoted: a spread, or the price the holder enters at.
    pub strike_type: CdsStrikeType,
}

/// What a default before a CDS option's expiry does to it, and the model
/// that follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CdsOptionStyle {
    /// A single-name option **knocks out** on a default before expiry: Black
    /// on the forward spread over the survival-weighted forward annuity.
    #[default]
    SingleName,
    /// No knockout, the default settled as protection: Black as a single
    /// name, a payer carrying its front-end protection `N·(1−R)·(1−Q(T))·P(T)`
    /// on top and a receiver, by parity, the put alone.
    FrontEndProtection,
    /// An index option (Pedersen, 2003): at expiry the payer enters the
    /// index at its fixed coupon `c`, pays the exercise price
    /// `(K − c)·A(K)` and receives the losses to expiry. The payoff per unit
    /// notional is `max(Q(T)·(S − c)·A(S) + (1−R)·(1−Q(T)) − (K − c)·A(K), 0)`
    /// over a lognormal spread `S` at expiry whose mean reprices today's
    /// forward index value; `A(s)` is the risky annuity from expiry at
    /// spread `s` as the ISDA standard model converts a quote to an upfront:
    /// at the flat hazard whose protection is worth `s` times the premium,
    /// accrual on default integrated in proportion to the time accrued.
    Index,
}

impl_vocabulary! {
    CdsOptionStyle, "CDS option style";
    SingleName         => "single_name";
    FrontEndProtection => "front_end_protection";
    Index              => "index";
}

/// How a CDS option's strike is quoted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CdsStrikeType {
    /// A spread: under the index style the exercise upfront is `(K − c)·A(K)`.
    #[default]
    Spread,
    /// A clean price per unit notional the holder enters the index at: the
    /// exercise upfront is `1 − P`. Index style only.
    Price,
}

impl_vocabulary! {
    CdsStrikeType, "CDS option strike type";
    Spread => "spread";
    Price  => "price";
}

/// Why a CDS option could not be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CreditDefaultSwapOptionError {
    /// The underlying's protection starts on or before the expiry.
    UnderlyingNotForward,
    /// The strike is not finite and positive.
    Strike,
    /// A price strike on a style other than the index model.
    PriceStrikeNeedsIndex,
}

impl std::fmt::Display for CreditDefaultSwapOptionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnderlyingNotForward => write!(
                f,
                "a CDS option's underlying must start its protection after the expiry"
            ),
            Self::Strike => write!(f, "a CDS option's strike must be finite and positive"),
            Self::PriceStrikeNeedsIndex => {
                write!(f, "a CDS option's price strike needs the index style")
            }
        }
    }
}

impl std::error::Error for CreditDefaultSwapOptionError {}

impl CreditDefaultSwapOption {
    /// An option at `expiry` on `underlying` struck at `strike`.
    ///
    /// # Errors
    /// [`CreditDefaultSwapOptionError`] for an underlying whose protection does not start
    /// after the expiry, or a strike that is not finite and positive.
    pub fn new(
        underlying: CreditDefaultSwap,
        expiry: Date,
        strike: f64,
        kind: crate::statics::conventions::Side,
        short: bool,
        style: CdsOptionStyle,
    ) -> Result<Self, CreditDefaultSwapOptionError> {
        if underlying.effective <= expiry {
            return Err(CreditDefaultSwapOptionError::UnderlyingNotForward);
        }
        if !(strike.is_finite() && strike > 0.0) {
            return Err(CreditDefaultSwapOptionError::Strike);
        }
        Ok(Self {
            underlying,
            expiry,
            strike,
            kind,
            short,
            style,
            strike_type: CdsStrikeType::Spread,
        })
    }

    /// Read `strike` as a price per unit notional.
    ///
    /// # Errors
    /// [`CreditDefaultSwapOptionError::PriceStrikeNeedsIndex`] off the index style.
    pub fn with_price_strike(mut self) -> Result<Self, CreditDefaultSwapOptionError> {
        if self.style != CdsOptionStyle::Index {
            return Err(CreditDefaultSwapOptionError::PriceStrikeNeedsIndex);
        }
        self.strike_type = CdsStrikeType::Price;
        Ok(self)
    }
}

impl crate::instruments::Product for CreditDefaultSwapOption {
    fn currency(&self) -> crate::statics::money::Currency {
        self.underlying.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl crate::instruments::Product for CreditLinkedNote {
    fn currency(&self) -> crate::statics::money::Currency {
        self.cds.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl CreditLinkedNote {
    /// A standard note: the CDS2015 quarterly schedule from the trade date at
    /// `coupon`, floating recovery, investor perspective.
    #[must_use]
    pub fn standard(
        template: &CdsTemplate,
        trade_date: Date,
        entity: impl Into<String>,
        currency: Currency,
        tenor_years: u32,
        notional: f64,
        coupon: f64,
    ) -> Self {
        Self::standard_maturing(
            template,
            trade_date,
            entity,
            currency,
            cds_standard_maturity_months(trade_date, tenor_years * 12),
            notional,
            coupon,
        )
    }

    /// [`standard`](Self::standard) with the maturity supplied directly.
    ///
    /// The pair mirrors [`CreditDefaultSwap::standard`] and its twin.
    #[must_use]
    pub fn standard_maturing(
        template: &CdsTemplate,
        trade_date: Date,
        entity: impl Into<String>,
        currency: Currency,
        maturity: Date,
        notional: f64,
        coupon: f64,
    ) -> Self {
        let credit = ReferenceEntity::new(entity, template.seniority, template.doc_clause)
            .in_currency(currency);
        Self::standard_on(
            template, trade_date, credit, currency, maturity, notional, coupon,
        )
    }

    /// The standard note on `credit` — a stated identity, so a subordinated
    /// name or another documentation clause is built rather than assigned
    /// afterwards, as [`CreditDefaultSwap::standard`] builds the swap on a
    /// credit curve identity.
    ///
    /// # Panics
    /// If `maturity` is not after the trade date's step-in date.
    #[must_use]
    pub fn standard_on(
        template: &CdsTemplate,
        trade_date: Date,
        credit: CreditCurveId,
        currency: Currency,
        maturity: Date,
        notional: f64,
        coupon: f64,
    ) -> Self {
        Self {
            cds: CreditDefaultSwap::standard(
                template, trade_date, credit, currency, maturity, notional,
            )
            .with_coupon(coupon)
            .with_side(crate::ProtectionSide::Seller)
            .build()
            .expect("a standard contract matures after its step-in date"),
            position: crate::core::sides::Position::Long,
        }
    }

    /// The issuer's side.
    #[must_use]
    pub fn with_position(mut self, position: crate::core::sides::Position) -> Self {
        self.position = position;
        self
    }

    /// Locks a contractual recovery on the note.
    #[must_use]
    pub fn with_fixed_recovery(mut self, recovery: f64) -> Self {
        self.cds = self.cds.with_fixed_recovery(recovery);
        self
    }

    /// The credit the note is valued on.
    #[must_use]
    pub fn credit(&self) -> &CreditCurveId {
        &self.cds.credit
    }

    /// The note's coupon.
    #[must_use]
    pub fn coupon(&self) -> f64 {
        self.cds
            .premium
            .coupons()
            .first()
            .and_then(crate::cashflows::coupons::AnyCoupon::contract_rate)
            .unwrap_or(0.0)
    }
}

// --- CDO tranche -------------------------------------------------------------------

/// A synthetic CDO tranche `[attach, detach]` on an index pool, priced off the
/// large-homogeneous-pool expected tranche loss under base correlation.
///
/// The protection leg pays the tranche's loss increments; the premium leg
/// accrues the running spread on the outstanding tranche notional. Losses come
/// from the one-factor Gaussian LHP model on the index survival curve with a
/// uniform recovery, the correlation read per tranche off the index's
/// base-correlation curve and applied by equity-tranche differencing:
/// `ETL(A, D) = ETL(0, D; ρ(D)) − ETL(0, A; ρ(A))`.
///
/// After credit events on the pool the tranche lives on the surviving
/// portfolio: [`index_factor`](Self::index_factor) is that portfolio's share
/// of the original, and `attach` / `detach` are points on it (see
/// [`after_credit_event`](Self::after_credit_event)).
///
/// The recovery is [`recovery_model`](Self::recovery_model): constant by
/// default, or Amraoui–Hitier stochastic recovery falling with the common
/// factor to a floor (see [`with_recovery_floor`](Self::with_recovery_floor)).
/// The outstanding notional the premium accrues on is eroded by loss from
/// the bottom; the expected recovery's amortisation from the top is not
/// modelled, under either.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CdoTranche {
    /// The standard index contract on the **pool** notional; its premium
    /// schedule, coupon and protection start are the tranche's.
    pub cds: CreditDefaultSwap,
    /// The attachment point, a fraction of the surviving pool.
    pub attach: f64,
    /// The detachment point, a fraction of the surviving pool.
    pub detach: f64,
    /// The upfront the protection buyer pays, as a decimal of the tranche
    /// notional.
    pub upfront: f64,
    /// The surviving pool as a share of the original, in `[0, 1]`: 1 at
    /// booking, reduced by each defaulted name's weight.
    pub index_factor: f64,
    /// How the pool recovers from a default: the model's, not the event's —
    /// a settled event recovers at its auction price. A contract model, or
    /// Amraoui–Hitier on the market's floor for the index.
    pub recovery_model: TrancheRecovery,
    /// The one-factor copula the pool's loss is read under: Gaussian unless
    /// [`with_student_t`](Self::with_student_t), or the double-t on the
    /// market's degrees of freedom for the index.
    pub copula: TrancheCopula,
    /// The pool's number of names, where the tranche is valued on a finite
    /// homogeneous pool — the conditional default count binomial — rather
    /// than in the large-pool limit; `None` is the limit.
    pub names: Option<u32>,
}

/// Where a tranche's recovery model comes from.
///
/// A contract model is data on the trade and carries no risk row. The
/// market model is Amraoui–Hitier on the floor the market marks for the
/// tranche's index
/// ([`MarketContext::with_recovery_floor`](crate::market::store::MarketContext::with_recovery_floor)),
/// read in the pricing mode, so it carries a row on the recovery axis — a
/// base-correlation desk calibrates the floor to the super-senior tranche.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TrancheRecovery {
    /// A recovery model stated on the trade.
    Contract(RecoveryModel),
    /// Amraoui–Hitier on the market's floor for the index.
    Market,
}

impl Default for TrancheRecovery {
    fn default() -> Self {
        TrancheRecovery::Contract(RecoveryModel::Constant)
    }
}

impl From<RecoveryModel> for TrancheRecovery {
    fn from(model: RecoveryModel) -> Self {
        TrancheRecovery::Contract(model)
    }
}

/// Where a tranche's copula comes from.
///
/// A contract copula is data on the trade and carries no risk row. The
/// market copula is the double-t on the degrees of freedom the market marks
/// for the tranche's index
/// ([`MarketContext::with_copula_dof`](crate::market::store::MarketContext::with_copula_dof)),
/// read in the pricing mode, so each carries a row on the correlation axis —
/// a t-copula desk calibrates them to the tranche skew.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TrancheCopula {
    /// A copula stated on the trade.
    Contract(Copula),
    /// The double-t on the market's degrees of freedom for the index.
    Market,
}

impl Default for TrancheCopula {
    fn default() -> Self {
        TrancheCopula::Contract(Copula::Gaussian)
    }
}

impl From<Copula> for TrancheCopula {
    fn from(copula: Copula) -> Self {
        TrancheCopula::Contract(copula)
    }
}

/// A tranche model input as a caller spells it: a number, the contract's,
/// or `"Market"`, the market's mark for the tranche's index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrancheMark {
    /// A value stated on the trade.
    Contract(f64),
    /// The market's mark for the tranche's index.
    Market,
}

impl From<f64> for TrancheMark {
    fn from(value: f64) -> Self {
        TrancheMark::Contract(value)
    }
}

/// `"Market"` in any case, or a number read as a contract value.
impl std::str::FromStr for TrancheMark {
    type Err = CreditError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if crate::core::vocabulary::eq_normalized(s, "Market") {
            return Ok(TrancheMark::Market);
        }
        s.trim()
            .parse::<f64>()
            .map(TrancheMark::Contract)
            .map_err(|_| CreditError::Mark(s.to_owned()))
    }
}

/// A recovery floor checked to `[0, 1)`.
pub(crate) fn check_recovery_floor(floor: f64) -> Result<f64, CreditError> {
    if (0.0..1.0).contains(&floor) {
        Ok(floor)
    } else {
        Err(CreditError::RecoveryFloor(floor))
    }
}

impl TrancheRecovery {
    /// The recovery model an optional floor names: none is constant
    /// recovery, a number Amraoui–Hitier on that floor, `"Market"`
    /// Amraoui–Hitier on the market's.
    ///
    /// # Errors
    /// [`CreditError::RecoveryFloor`] for a contract floor outside `[0, 1)`.
    pub fn from_floor(floor: Option<TrancheMark>) -> Result<Self, CreditError> {
        match floor {
            None => Ok(TrancheRecovery::Contract(RecoveryModel::Constant)),
            Some(TrancheMark::Contract(floor)) => {
                Ok(TrancheRecovery::Contract(RecoveryModel::AmraouiHitier {
                    floor: check_recovery_floor(floor)?,
                }))
            }
            Some(TrancheMark::Market) => Ok(TrancheRecovery::Market),
        }
    }
}

impl TrancheCopula {
    /// The copula a pair of optional degrees of freedom names: neither is
    /// the Gaussian, two numbers the checked double-t, two `"Market"` the
    /// double-t on the market's.
    ///
    /// # Errors
    /// [`CreditError::DegreesOfFreedomPair`] for one without the other,
    /// [`CreditError::DegreesOfFreedomSource`] for one of each source, and as
    /// [`Copula::student_t`].
    pub fn from_degrees_of_freedom(
        factor_dof: Option<TrancheMark>,
        idiosyncratic_dof: Option<TrancheMark>,
    ) -> Result<Self, CreditError> {
        match (factor_dof, idiosyncratic_dof) {
            (None, None) => Ok(TrancheCopula::Contract(Copula::Gaussian)),
            (Some(TrancheMark::Contract(factor)), Some(TrancheMark::Contract(idiosyncratic))) => {
                Ok(TrancheCopula::Contract(Copula::student_t(
                    factor,
                    idiosyncratic,
                )?))
            }
            (Some(TrancheMark::Market), Some(TrancheMark::Market)) => Ok(TrancheCopula::Market),
            (Some(_), Some(_)) => Err(CreditError::DegreesOfFreedomSource),
            _ => Err(CreditError::DegreesOfFreedomPair),
        }
    }
}

/// What a credit event settles on a tranche position, and where it leaves
/// the tranche.
///
/// The event's loss `w·(1 − R)` reduces the capital structure from the
/// bottom and its recovered amount `w·R` from the top: the tranche absorbs
/// the part of the loss that falls in it, which the protection seller pays,
/// and is written down by the part of the recovery that falls in it.
#[derive(Clone, Debug, PartialEq)]
pub struct TrancheSettlement {
    /// The defaulted entity.
    pub entity: String,
    /// The event date.
    pub event_date: Date,
    /// The loss the tranche absorbs, signed to the holder: received by a
    /// protection buyer.
    pub protection: f64,
    /// The recovered amount written off the tranche's notional from the
    /// top, unsigned: a notional reduction with no cash.
    pub write_down: f64,
    /// The premium accrued over the running period on the notional the event
    /// removed (the loss and the write-down), signed to the holder.
    pub accrued: f64,
    /// The attachment after the event, on the surviving pool.
    pub attach: f64,
    /// The detachment after the event, on the surviving pool.
    pub detach: f64,
}

impl crate::instruments::Product for CdoTranche {
    fn currency(&self) -> crate::statics::money::Currency {
        self.cds.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn model_nodes(&self, _as_of: jiff::civil::Date) -> usize {
        // Two caps on a 128-node factor grid at every premium date, a default
        // count recording about a fifth of what a lattice node does.
        self.names.map_or(0, |names| {
            let dates = self.cds.premium.coupons().len();
            2 * 128 * (names as usize + 1) * dates / 5
        })
    }
}

impl CdoTranche {
    /// The tranche valued on a finite homogeneous pool of `names` identical
    /// constituents rather than in the
    /// large-pool limit. Gaussian copula and the contract's constant
    /// recovery only; the pricer refuses the rest by name.
    ///
    /// # Errors
    /// [`CreditError::PoolNames`] for zero names.
    pub fn with_names(mut self, names: u32) -> Result<Self, CreditError> {
        if names == 0 {
            return Err(CreditError::PoolNames);
        }
        self.names = Some(names);
        Ok(self)
    }

    /// A tranche on the standard index contract at `spread`.
    ///
    /// # Errors
    /// [`CreditError::Tranche`] unless `0 ≤ attach < detach ≤ 1`.
    ///
    /// # Panics
    /// If the family's currency code is not a currency, which a registered
    /// template's never is.
    #[allow(clippy::too_many_arguments)]
    pub fn standard(
        template: &CreditIndexTemplate,
        trade_date: Date,
        series: u32,
        tenor_years: u32,
        pool_notional: f64,
        attach: f64,
        detach: f64,
        spread: f64,
        buys_protection: bool,
    ) -> Result<Self, CreditError> {
        Self::standard_maturing(
            template,
            trade_date,
            series,
            template.series_maturity(series, tenor_years),
            pool_notional,
            attach,
            detach,
            spread,
            buys_protection,
        )
    }

    /// [`standard`](Self::standard) with the maturity supplied directly.
    ///
    /// The pair mirrors [`CreditDefaultSwap::standard`] and its twin. The
    /// attachment check stays here, on the constructor that builds, so the
    /// tenor-taking form cannot skip it.
    ///
    /// # Panics
    /// If the family's currency code is not a currency, which a registered
    /// template's never is.
    ///
    /// # Errors
    /// [`CreditError::Tranche`] for attachments outside `0 <= A < D <= 1`.
    #[allow(clippy::too_many_arguments)]
    pub fn standard_maturing(
        template: &CreditIndexTemplate,
        trade_date: Date,
        series: u32,
        maturity: Date,
        pool_notional: f64,
        attach: f64,
        detach: f64,
        spread: f64,
        buys_protection: bool,
    ) -> Result<Self, CreditError> {
        if !((0.0..=1.0).contains(&attach) && attach < detach && detach <= 1.0) {
            return Err(CreditError::Tranche { attach, detach });
        }
        let index = CreditIndexId::new(template.family.clone(), series, 1);
        let currency: Currency = template
            .currency
            .parse()
            .expect("an index family carries an ISO currency code");
        let cds = CreditDefaultSwap::standard(
            &template.cds,
            trade_date,
            CreditCurveId::Index(index),
            currency,
            maturity,
            pool_notional,
        )
        .with_coupon(spread)
        .with_side(if buys_protection {
            crate::ProtectionSide::Buyer
        } else {
            crate::ProtectionSide::Seller
        })
        .build()?;
        Ok(Self {
            cds,
            attach,
            detach,
            upfront: 0.0,
            index_factor: 1.0,
            recovery_model: TrancheRecovery::default(),
            copula: TrancheCopula::default(),
            names: None,
        })
    }

    /// The index the tranche's curve and marks are keyed by, or none where
    /// the underlying was built on a single name's identity by hand.
    #[must_use]
    pub fn index(&self) -> Option<&CreditIndexId> {
        self.cds.credit.index()
    }

    /// The tranche width, `detach − attach`.
    #[must_use]
    pub fn width(&self) -> f64 {
        self.detach - self.attach
    }

    /// The tranche notional, `width · pool notional · index factor`: the
    /// notional outstanding on the surviving pool.
    #[must_use]
    pub fn tranche_notional(&self) -> f64 {
        self.width() * self.cds.notional * self.index_factor
    }

    /// Sets the index factor, validated to `(0, 1]`: the tranche booked on a
    /// pool that has already lost names, its points on the survivors.
    ///
    /// # Errors
    /// [`CreditError::IndexFactor`] outside that range.
    pub fn with_index_factor(mut self, factor: f64) -> Result<Self, CreditError> {
        if !(factor > 0.0 && factor <= 1.0) {
            return Err(CreditError::IndexFactor(factor));
        }
        self.index_factor = factor;
        Ok(self)
    }

    /// The tranche after `event` on its pool, and what the event settles.
    ///
    /// In the surviving pool's terms the name weighs `w/f`; its loss
    /// `l = w(1 − R)/f` fills the pool from the bottom and its recovery
    /// `r = wR/f` from the top. The tranche `[a, d]` absorbs
    /// `N·f·(clamp(l, a, d) − a)`, is written down by
    /// `N·f·(d − clamp(1 − r, a, d))`, and lands on the new pool
    /// `[l, 1 − r]`, renormalised: `a' = (clamp(a, l, 1 − r) − l)/(1 − l − r)`,
    /// likewise `d'`. Applied in turn, the events give the cumulative
    /// `A' = (clamp(A, Lc, 1 − Rc) − Lc)/f`, `D' = (clamp(D, Lc, 1 − Rc) − Lc)/f`.
    /// The factor falls by `w`, and the premium accrued on the removed
    /// notional over the running period is owed by the protection buyer. A
    /// tranche the event exhausts ends with `attach == detach` and is worth
    /// nothing.
    ///
    /// # Errors
    /// [`CreditError`] as for the index: a weight that is not positive or
    /// exceeds the factor left, an auction recovery outside `[0, 1]`, or an
    /// event outside the contract's protection.
    pub fn after_credit_event(
        &self,
        event: &CreditEvent,
    ) -> Result<(Self, TrancheSettlement), CreditError> {
        let factor = self.index_factor;
        check_event(&self.cds, event, factor)?;
        let pool = self.cds.notional * factor;
        let share = event.weight / factor;
        let loss = share * (1.0 - event.auction_recovery);
        let top = 1.0 - share * event.auction_recovery;
        let (a, d) = (self.attach, self.detach);
        let absorbed = pool * (loss.clamp(a, d) - a);
        let write_down = pool * (d - top.clamp(a, d));
        let remaining = (factor - event.weight).max(0.0);
        let (attach, detach) = if remaining > 0.0 {
            let span = top - loss;
            let point = |x: f64| ((x.clamp(loss, top) - loss) / span).clamp(0.0, 1.0);
            (point(a), point(d))
        } else {
            (0.0, 0.0)
        };
        let sign = holder_sign(&self.cds);
        let accrued = running_accrual(&self.cds, event.event_date) * (absorbed + write_down);
        let mut after = self.clone();
        after.attach = attach;
        after.detach = detach.max(attach);
        after.index_factor = remaining;
        Ok((
            after,
            TrancheSettlement {
                entity: event.entity.clone(),
                event_date: event.event_date,
                protection: sign * absorbed,
                write_down,
                accrued: -sign * accrued,
                attach,
                detach: detach.max(attach),
            },
        ))
    }

    /// The tranche after each of `events` in turn, and what each settles.
    ///
    /// # Errors
    /// As [`after_credit_event`](Self::after_credit_event), for the first
    /// event refused.
    pub fn after_credit_events(
        &self,
        events: &[CreditEvent],
    ) -> Result<(Self, Vec<TrancheSettlement>), CreditError> {
        let mut tranche = self.clone();
        let mut settled = Vec::with_capacity(events.len());
        for event in events {
            let (next, settlement) = tranche.after_credit_event(event)?;
            tranche = next;
            settled.push(settlement);
        }
        Ok((tranche, settled))
    }

    /// Sets the upfront, as a decimal of the tranche notional.
    #[must_use]
    pub fn with_upfront(mut self, upfront: f64) -> Self {
        self.upfront = upfront;
        self
    }

    /// Locks a contractual uniform recovery.
    #[must_use]
    pub fn with_fixed_recovery(mut self, recovery: f64) -> Self {
        self.cds = self.cds.with_fixed_recovery(recovery);
        self
    }

    /// Reads recovery under `model`: a fixed rate, a stochastic recovery the
    /// contract states, or the market's.
    #[must_use]
    pub fn with_recovery_model(mut self, model: impl Into<TrancheRecovery>) -> Self {
        self.recovery_model = model.into();
        self
    }

    /// Prices under Amraoui–Hitier stochastic recovery floored at `floor`
    /// ([`RecoveryModel::AmraouiHitier`]): recovery falls towards the floor
    /// in the bad states of the common factor, each name's expected loss
    /// staying its CDS's. Pricing refuses a floor above the mean recovery.
    ///
    /// # Errors
    /// [`CreditError::RecoveryFloor`] outside `[0, 1)`.
    pub fn with_recovery_floor(mut self, floor: f64) -> Result<Self, CreditError> {
        self.recovery_model = TrancheRecovery::Contract(RecoveryModel::AmraouiHitier {
            floor: check_recovery_floor(floor)?,
        });
        Ok(self)
    }

    /// Prices under Amraoui–Hitier stochastic recovery on the floor the
    /// market marks for this tranche's index
    /// ([`index`](Self::index)), so the floor carries a risk row on the
    /// recovery axis. A market without it is refused by name, as is a floor
    /// above the mean recovery.
    #[must_use]
    pub fn on_market_recovery_floor(mut self) -> Self {
        self.recovery_model = TrancheRecovery::Market;
        self
    }

    /// Prices under the double-t copula on the degrees of freedom the market
    /// marks for this tranche's index, so each carries a risk row on the
    /// correlation axis. A market without them is refused by name.
    #[must_use]
    pub fn on_market_copula_dof(mut self) -> Self {
        self.copula = TrancheCopula::Market;
        self
    }

    /// Prices under the double-t copula ([`Copula::StudentT`]): the factor
    /// and each name Student-t with `factor_dof` and `idiosyncratic_dof`
    /// degrees of freedom, scaled to unit variance. Composes with a recovery
    /// floor.
    ///
    /// # Errors
    /// [`CreditError::DegreesOfFreedom`] for a degree of freedom not in
    /// `(2, ∞)`.
    pub fn with_student_t(
        mut self,
        factor_dof: f64,
        idiosyncratic_dof: f64,
    ) -> Result<Self, CreditError> {
        self.copula = TrancheCopula::Contract(Copula::student_t(factor_dof, idiosyncratic_dof)?);
        Ok(self)
    }
}

impl Copula {
    /// The double-t copula, checked: each degree of freedom above 2 (the
    /// unit-variance scaling needs a variance) and finite (the Gaussian is
    /// [`Copula::Gaussian`]).
    ///
    /// # Errors
    /// [`CreditError::DegreesOfFreedom`] naming the first offending value.
    pub fn student_t(factor_dof: f64, idiosyncratic_dof: f64) -> Result<Self, CreditError> {
        for dof in [factor_dof, idiosyncratic_dof] {
            if !(dof > 2.0 && dof.is_finite()) {
                return Err(CreditError::DegreesOfFreedom(dof));
            }
        }
        Ok(Copula::StudentT {
            factor_dof,
            idiosyncratic_dof,
        })
    }

    /// The copula a pair of optional degrees of freedom names: neither is
    /// the Gaussian, both the checked double-t.
    ///
    /// # Errors
    /// [`CreditError::DegreesOfFreedomPair`] for one without the other, and
    /// as [`student_t`](Self::student_t).
    pub fn from_degrees_of_freedom(
        factor_dof: Option<f64>,
        idiosyncratic_dof: Option<f64>,
    ) -> Result<Self, CreditError> {
        match (factor_dof, idiosyncratic_dof) {
            (None, None) => Ok(Copula::Gaussian),
            (Some(factor), Some(idiosyncratic)) => Copula::student_t(factor, idiosyncratic),
            _ => Err(CreditError::DegreesOfFreedomPair),
        }
    }
}

// --- nth-to-default basket -------------------------------------------------------

/// An nth-to-default basket swap: premium accrues while fewer than `n`
/// constituents have defaulted; protection pays `(1 − R̄)·N` on the nth
/// default. The trigger survival `Q(t) = P(N(t) < n)` comes from the
/// one-factor Gaussian copula's count distribution with each constituent's
/// default probability read off **its own** survival curve — a product
/// declaring a basket of entities.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NthToDefaultSwap {
    /// The standard contract shape (schedule, coupon, notional, protection
    /// start), labelled `NTD:n/k` — the label is not a credit entity.
    pub cds: CreditDefaultSwap,
    /// The constituents, in declaration order.
    pub entities: Vec<CreditCurveId>,
    /// The trigger rank, `1..=k`.
    pub n: usize,
    /// The basket's asset correlation: a contract term, or a market input.
    pub correlation: BasketCorrelation,
    /// The one-factor copula the count distribution is read under: Gaussian
    /// unless [`with_student_t`](Self::with_student_t).
    pub copula: Copula,
    /// The credit index whose market double-t degrees of freedom the basket
    /// reads in place of [`copula`](Self::copula), each with a risk row on the
    /// correlation axis; see [`on_market_copula_dof`](Self::on_market_copula_dof).
    pub copula_dof: Option<CreditIndexId>,
}

/// Where a basket's asset correlation comes from.
///
/// A contract correlation is a term of the trade and has no risk row; a
/// market correlation is read from [`MarketContext::with_basket_correlation`]
/// under its key and carries one on the correlation axis — as a contractual
/// recovery and a market recovery differ.
///
/// [`MarketContext::with_basket_correlation`]: crate::market::store::MarketContext::with_basket_correlation
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BasketCorrelation {
    /// A correlation in `[0, 1)` stated on the trade.
    Contract(f64),
    /// The market's basket correlation under this key.
    Market(String),
}

impl crate::instruments::Product for NthToDefaultSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.cds.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl NthToDefaultSwap {
    /// A standard basket swap.
    ///
    /// # Errors
    /// [`CreditError`] for an empty or duplicated basket, a rank outside
    /// `1..=k`, or a correlation outside `[0, 1)`.
    #[allow(clippy::too_many_arguments)]
    pub fn standard(
        template: &CdsTemplate,
        trade_date: Date,
        entities: Vec<CreditCurveId>,
        n: usize,
        currency: Currency,
        tenor_years: u32,
        notional: f64,
        spread: f64,
        correlation: f64,
        buys_protection: bool,
    ) -> Result<Self, CreditError> {
        Self::standard_maturing(
            template,
            trade_date,
            entities,
            n,
            currency,
            cds_standard_maturity_months(trade_date, tenor_years * 12),
            notional,
            spread,
            correlation,
            buys_protection,
        )
    }

    /// [`standard`](Self::standard) with the maturity supplied directly.
    ///
    /// The pair mirrors [`CreditDefaultSwap::standard`] and its twin. Every
    /// basket check stays here, on the constructor that builds, so the
    /// tenor-taking form cannot skip one.
    ///
    /// # Errors
    /// As [`standard`](Self::standard).
    #[allow(clippy::too_many_arguments)]
    pub fn standard_maturing(
        template: &CdsTemplate,
        trade_date: Date,
        entities: Vec<CreditCurveId>,
        n: usize,
        currency: Currency,
        maturity: Date,
        notional: f64,
        spread: f64,
        correlation: f64,
        buys_protection: bool,
    ) -> Result<Self, CreditError> {
        if entities.is_empty() {
            return Err(CreditError::EmptyBasket);
        }
        for (i, e) in entities.iter().enumerate() {
            if entities[..i].contains(e) {
                return Err(CreditError::DuplicateEntity(e.to_string()));
            }
        }
        if n == 0 || n > entities.len() {
            return Err(CreditError::Rank {
                n,
                basket: entities.len(),
            });
        }
        if !(0.0..1.0).contains(&correlation) {
            return Err(CreditError::Correlation(correlation));
        }
        let label = format!("NTD:{n}/{}", entities.len());
        let cds =
            CreditDefaultSwap::standard(template, trade_date, label, currency, maturity, notional)
                .with_coupon(spread)
                .with_side(if buys_protection {
                    crate::ProtectionSide::Buyer
                } else {
                    crate::ProtectionSide::Seller
                })
                .build()?;
        Ok(Self {
            cds,
            entities,
            n,
            correlation: BasketCorrelation::Contract(correlation),
            copula: Copula::Gaussian,
            copula_dof: None,
        })
    }

    /// Locks a contractual uniform recovery.
    #[must_use]
    pub fn with_fixed_recovery(mut self, recovery: f64) -> Self {
        self.cds = self.cds.with_fixed_recovery(recovery);
        self
    }

    /// Reads the correlation from the market's basket correlation under
    /// `key` rather than the contract's, so it carries a risk row on the
    /// correlation axis. A market without it is refused by name.
    #[must_use]
    pub fn on_market_correlation(mut self, key: impl Into<String>) -> Self {
        self.correlation = BasketCorrelation::Market(key.into());
        self
    }

    /// Prices under the double-t copula on the degrees of freedom the market
    /// marks for the credit index `index`
    /// ([`MarketContext::with_copula_dof`](crate::market::store::MarketContext::with_copula_dof)),
    /// as a tranche's [`on_market_copula_dof`](CdoTranche::on_market_copula_dof)
    /// does, so each carries a risk row on the correlation axis. A market
    /// without them is refused by name.
    #[must_use]
    pub fn on_market_copula_dof(mut self, index: CreditIndexId) -> Self {
        self.copula_dof = Some(index);
        self
    }

    /// Prices under the double-t copula ([`Copula::StudentT`]): the factor
    /// and each constituent Student-t with `factor_dof` and
    /// `idiosyncratic_dof` degrees of freedom, scaled to unit variance, each
    /// constituent's threshold solved against its own default probability.
    ///
    /// # Errors
    /// [`CreditError::DegreesOfFreedom`] for a degree of freedom not in
    /// `(2, ∞)`.
    pub fn with_student_t(
        mut self,
        factor_dof: f64,
        idiosyncratic_dof: f64,
    ) -> Result<Self, CreditError> {
        self.copula = Copula::student_t(factor_dof, idiosyncratic_dof)?;
        Ok(self)
    }
}
