//! Product construction: turning a template and a few trade terms into an
//! instrument, and saying what market data it will need.
//!
//! This is the assembly layer. It reaches into every layer below — schedules and
//! conventions from the reference data, legs from the cashflow layer,
//! instruments from theirs — which is why it sits last rather than first.
//!
//! **It takes no scalar type parameter, and that is the point.** Everything
//! it handles is a contract term — a notional, a
//! rate, a spread — and contract terms are passive here, so the layer that
//! assembles them is passive too. A builder that had to know the pricing mode
//! would mean the trade knew it.
//!
//! What a product needs from the market is derived from the product, not
//! declared alongside it: [`market_data_needs`] asks the assembled instrument.
//! Two statements of the same fact would eventually disagree, and the one that
//! resolves the curves is the one that matters.

use jiff::civil::Date;

use crate::calibration::CalibrationInstrument;
use crate::cashflows::coupons::Direction;
use crate::cashflows::legs::{
    Leg, LegTerms, PaymentRule, fixed_rate_leg, ibor_leg, ibor_leg_on_index, overnight_leg,
};
use crate::curves::discount::CurveError;
use crate::instruments::AnyInstrument;
use crate::instruments::credit::{
    AccrualOnDefault, CASH_SETTLEMENT_BUSINESS_DAYS, CreditDefaultSwap, premium_leg,
};
use crate::instruments::money_market::{MoneyMarket, MoneyMarketDirection, MoneyMarketKind};
use crate::instruments::rates::{
    CrossCurrencyError, CrossCurrencySwap, ForwardRateAgreement, OvernightIndexedSwap, RateFuture,
    TenorBasisSwap, VanillaSwap,
};
use crate::market::context::{CollateralSpec, PricingError, PricingRiskFactors, RiskFactors};
use crate::market::store::MarketContext;
use crate::statics::calendars::Calendar;
use crate::statics::conventions::{
    AccrualCompounding, BusinessDayConvention, DateGenerationRule, RollConvention, StubPeriodType,
};
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::meetings::{MeetingId, MeetingSchedule};
use crate::statics::money::Currency;
use crate::statics::schedules::{Schedule, ScheduleError};
use crate::statics::templates::AnyTemplate;
use crate::statics::time::period::{ForwardTenor, Period, PeriodUnit};

/// Which product a builder is assembling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProductFamily {
    /// A fixed-versus-IBOR swap.
    VanillaSwap,
    /// An overnight-indexed swap.
    OvernightIndexedSwap,
    /// A single-name credit default swap.
    CreditDefaultSwap,
}

impl ProductFamily {
    /// The collateral a family defaults to when a trade names none.
    ///
    /// Stated here rather than left implicit at each call site. A rate swap
    /// collateralises in its own currency; so, in this set, does a CDS.
    #[must_use]
    pub fn default_collateral(self, currency: Currency) -> CollateralSpec {
        match self {
            ProductFamily::VanillaSwap
            | ProductFamily::OvernightIndexedSwap
            | ProductFamily::CreditDefaultSwap => CollateralSpec::Currency(currency),
        }
    }
}

/// The schedule conventions a leg is generated under.
#[derive(Clone)]
pub struct ScheduleConventions {
    /// The coupon frequency.
    pub frequency: Period,
    /// The calendar boundaries roll on.
    pub calendar: std::sync::Arc<dyn Calendar>,
    /// The business-day convention.
    pub business_day: BusinessDayConvention,
    /// The roll convention.
    pub roll: RollConvention,
    /// Where a stub falls.
    pub stub: StubPeriodType,
}

impl std::fmt::Debug for ScheduleConventions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScheduleConventions")
            .field("frequency", &self.frequency)
            .field("calendar", &self.calendar.name())
            .field("business_day", &self.business_day)
            .field("roll", &self.roll)
            .field("stub", &self.stub)
            .finish()
    }
}

impl ScheduleConventions {
    /// The schedule these conventions generate between two dates.
    ///
    /// # Errors
    /// [`ScheduleError`] when `termination` is not strictly after `effective`.
    pub fn generate(&self, effective: Date, termination: Date) -> Result<Schedule, ScheduleError> {
        Schedule::builder(
            effective,
            termination,
            self.frequency,
            self.calendar.as_ref(),
        )
        .with_business_day_convention(self.business_day)
        .with_roll_convention(self.roll)
        .with_stub(self.stub)
        .build()
    }
}

/// Assembles one product from its terms.
///
/// Every field is passive. There is no `R` here and there never will be: a trade
/// is data, and the builder that materialises one is data handling.
#[derive(Clone, Debug)]
pub struct ProductBuilder {
    family: ProductFamily,
    currency: Currency,
    effective: Date,
    termination: Date,
    notional: f64,
    /// The fixed rate, once stated. A swap builds only with one; a credit
    /// trade's premium reads it as zero until set.
    rate: Option<f64>,
    day_count: DayCountFraction,
    schedule: ScheduleConventions,
    index: String,
    entity: Option<CreditCurveId>,
    recovery: Option<f64>,
    collateral: Option<CollateralSpec>,
    payment: PaymentRule,
    /// The floating leg’s payment rule. With `None`, both legs use `payment`.
    float_payment: Option<PaymentRule>,
    pays_fixed: bool,
    /// The floating leg's accrual day count, where it differs from the fixed
    /// leg's. `None` means both legs accrue under `day_count`.
    float_day_count: Option<DayCountFraction>,
    /// The fixed leg's coupon frequency, where it differs from the schedule's.
    /// `None` means both legs share one schedule.
    fixed_frequency: Option<Period>,
    /// The fixed leg's schedule convention, where it differs from the
    /// schedule's. `None` means both legs roll alike.
    fixed_business_day: Option<BusinessDayConvention>,
    /// The spread over the floating index, as a decimal.
    spread: f64,
    /// How an overnight floating leg's spread enters the compounding of its
    /// daily prints.
    spread_compounding: crate::statics::conventions::OvernightSpreadCompounding,
    /// The decimal places an overnight coupon's rate is rounded to. `None`
    /// leaves it unrounded.
    rounding_precision: Option<u8>,
    /// How an overnight floating leg accumulates its daily prints. Ignored by
    /// every other family — a term fixing has nothing to accumulate.
    accumulation: AccrualCompounding,
    /// A floating leg resetting more often than it pays: every `tenor`, the
    /// resets compounded straight within each period.
    float_reset: Option<Period>,
    /// Whether a term floating leg's coupons forward over their own accrual
    /// periods (par coupons) rather than their index's window.
    par_coupons: bool,
    /// The trade date a draft was opened on and the template's spot rule, kept
    /// so a tenor given to [`with_termination`](Self::with_termination) can re-date the
    /// swap from the template's spot. Absent on a builder dated by explicit dates.
    dated_from: Option<TenorDating>,
}

/// What a forward tenor is read against: the trade date, and the template's
/// spot rule — its calendar, spot lag and business-day convention.
#[derive(Clone)]
struct TenorDating {
    trade_date: Date,
    calendar: std::sync::Arc<dyn Calendar>,
    spot_lag: Period,
    business_day: crate::statics::conventions::BusinessDayConvention,
}

impl std::fmt::Debug for TenorDating {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TenorDating")
            .field("trade_date", &self.trade_date)
            .field("calendar", &self.calendar.name())
            .field("spot_lag", &self.spot_lag)
            .field("business_day", &self.business_day)
            .finish()
    }
}

impl TenorDating {
    /// The template's spot rule from `template`, or `None` for a family that
    /// dates no swap.
    fn of(template: &AnyTemplate, trade_date: Date) -> Option<Self> {
        let (calendar, spot_lag, business_day) = match template {
            AnyTemplate::Ois(t) => (&t.calendar, t.spot_lag, t.business_day_convention),
            AnyTemplate::Vanilla(t) => (&t.calendar, t.spot_lag, t.business_day_convention),
            _ => return None,
        };
        Some(TenorDating {
            trade_date,
            calendar: std::sync::Arc::clone(calendar),
            spot_lag,
            business_day,
        })
    }

    /// The effective and termination dates `tenor` reads to: spot from the
    /// trade date, advanced by the forward start on the calendar, then the
    /// tenor unadjusted — the schedule rolls it.
    fn dates(&self, tenor: ForwardTenor) -> (Date, Date) {
        use crate::statics::conventions::BusinessDayConvention;
        use crate::statics::templates::spot_effective_date;
        let spot = spot_effective_date(
            &self.calendar,
            self.trade_date,
            self.spot_lag,
            self.business_day,
        );
        // A forward start in days walks business days (`2D` from Wednesday 25
        // November 2026 is Monday 30, over Thanksgiving), as any calibration instrument tenor.
        let effective = match tenor.forward_start {
            Some(start) => crate::statics::templates::advance_tenor(
                &self.calendar,
                spot,
                start,
                self.business_day,
            ),
            None => spot,
        };
        // The termination stays calendar arithmetic, unadjusted: it is a
        // schedule boundary the leg's own convention rolls, not a calibration instrument date.
        let termination = self.calendar.advance(
            effective,
            tenor.tenor,
            BusinessDayConvention::Unadjusted,
            false,
        );
        (effective, termination)
    }
}

/// Where a swap draft ends: a stated date, or a forward tenor such as `5Y` or
/// `2Y2Y` read from the draft's trade date and its template's spot, exactly as
/// [`swap_dates_from_tenor`] reads one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Termination {
    /// The last accrual date, as stated.
    Date(Date),
    /// A forward tenor from the draft's trade date.
    Tenor(ForwardTenor),
}

impl From<Date> for Termination {
    fn from(date: Date) -> Self {
        Termination::Date(date)
    }
}

impl From<ForwardTenor> for Termination {
    fn from(tenor: ForwardTenor) -> Self {
        Termination::Tenor(tenor)
    }
}

impl From<Period> for Termination {
    /// A term of `period` from spot: `5Y` as a period is `5Y` as a tenor.
    fn from(period: Period) -> Self {
        Termination::Tenor(ForwardTenor::spot(period))
    }
}

impl TryFrom<&str> for Termination {
    type Error = TerminationParseError;

    /// As `str::parse`: a `YYYY-MM-DD` date, else a forward tenor.
    fn try_from(spelling: &str) -> Result<Self, Self::Error> {
        spelling.parse()
    }
}

/// Why a spelling is neither a date nor a forward tenor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminationParseError {
    spelling: String,
}

impl std::fmt::Display for TerminationParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} is neither a date (YYYY-MM-DD) nor a forward tenor such as \"5Y\" or \"2Y2Y\"",
            self.spelling
        )
    }
}

impl std::error::Error for TerminationParseError {}

impl std::str::FromStr for Termination {
    type Err = TerminationParseError;

    /// A `YYYY-MM-DD` date, else a forward tenor — the two forms the Python
    /// draft's `with_maturity` takes, so `"5Y".parse()?` is the Rust line.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if let Ok(date) = Date::strptime("%Y-%m-%d", trimmed) {
            return Ok(Termination::Date(date));
        }
        trimmed
            .parse::<ForwardTenor>()
            .map(Termination::Tenor)
            .map_err(|_| TerminationParseError {
                spelling: s.to_owned(),
            })
    }
}

pub use crate::statics::conventions::Side;

impl ProductBuilder {
    /// A builder for `family`, between two dates.
    #[must_use]
    pub fn new(
        family: ProductFamily,
        currency: Currency,
        effective: Date,
        termination: Date,
        schedule: ScheduleConventions,
    ) -> Self {
        Self {
            family,
            currency,
            effective,
            termination,
            notional: 1_000_000.0,
            rate: None,
            day_count: DayCountFraction::Act360,
            schedule,
            index: String::new(),
            entity: None,
            recovery: None,
            collateral: None,
            payment: PaymentRule::none(),
            float_payment: None,
            pays_fixed: false,
            float_day_count: None,
            fixed_frequency: None,
            fixed_business_day: None,
            spread: 0.0,
            spread_compounding: crate::statics::conventions::OvernightSpreadCompounding::Simple,
            rounding_precision: None,
            accumulation: AccrualCompounding::Compounded,
            float_reset: None,
            par_coupons: false,
            dated_from: None,
        }
    }

    /// Sets the fixed leg's coupon frequency, where it differs from the
    /// schedule's — an annual fixed leg against a quarterly float, the shape
    /// most vanilla swap conventions take.
    #[must_use]
    pub fn with_fixed_frequency(mut self, frequency: Period) -> Self {
        self.fixed_frequency = Some(frequency);
        self
    }

    /// This draft on `notional`.
    #[must_use]
    pub fn with_notional(mut self, notional: f64) -> Self {
        self.notional = notional;
        self
    }

    /// This draft at `rate`: the fixed rate, or a CDS's running spread.
    #[must_use]
    pub fn with_fixed_rate(mut self, rate: f64) -> Self {
        self.rate = Some(rate);
        self
    }

    /// This draft ending at `termination`: a stated date, or a forward tenor re-dating
    /// both the effective and the termination date from the draft's trade date
    /// and its template's spot, as the one-shot tenor form dates them.
    /// [`with_maturity`](Self::with_maturity) is the same verb under the desk's word.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a tenor on a builder that was dated by
    /// explicit dates and so has no trade date to read it from; otherwise as
    /// [`swap_dates_from_tenor`].
    pub fn with_termination(
        mut self,
        termination: impl Into<Termination>,
    ) -> Result<Self, CurveError> {
        match termination.into() {
            Termination::Date(date) => self.termination = date,
            Termination::Tenor(tenor) => {
                let dating = self.dated_from.as_ref().ok_or(CurveError::Malformed(
                    "a tenor needs the trade date a draft is opened on; this builder was \
                     dated by explicit dates",
                ))?;
                let (effective, termination) = dating.dates(tenor);
                self.effective = effective;
                self.termination = termination;
            }
        }
        Ok(self)
    }

    /// [`with_termination`](Self::with_termination) under the desk's word: one verb, two
    /// spellings, by decision.
    ///
    /// # Errors
    /// As [`with_termination`](Self::with_termination).
    pub fn with_maturity(self, termination: impl Into<Termination>) -> Result<Self, CurveError> {
        self.with_termination(termination)
    }

    /// Effective and termination dates after applying any tenor overrides.
    #[must_use]
    pub fn dates(&self) -> (Date, Date) {
        (self.effective, self.termination)
    }

    /// The current notional, including the template default on a new draft.
    #[must_use]
    pub fn notional(&self) -> f64 {
        self.notional
    }

    /// The stated rate. An explicit zero is distinct from an unset rate.
    #[must_use]
    pub fn fixed_rate(&self) -> Option<f64> {
        self.rate
    }

    /// The side of the fixed leg.
    #[must_use]
    pub fn side(&self) -> Side {
        if self.pays_fixed {
            Side::Payer
        } else {
            Side::Receiver
        }
    }

    /// The discount key the trade will use, including any CSA override.
    #[must_use]
    pub fn collateral(&self) -> CollateralSpec {
        self.collateral
            .clone()
            .unwrap_or_else(|| self.family.default_collateral(self.currency))
    }

    /// The draft's own terms as `(name, value)` rows: `notional`, `fixed_rate`
    /// (`unset` until stated), `side` (`payer` or `receiver`) and `collateral`.
    /// The conventions the template decided are [`conventions`](Self::conventions).
    #[must_use]
    pub fn terms(&self) -> Vec<(&'static str, String)> {
        vec![
            ("notional", self.notional.to_string()),
            (
                "fixed_rate",
                self.rate
                    .map_or_else(|| "unset".to_owned(), |r| r.to_string()),
            ),
            ("side", self.side().to_string()),
            ("collateral", self.collateral().to_string()),
        ]
    }

    /// The draft struck at the par rate `market` implies on its own dates: the
    /// instrument built at that rate, worth nothing on `market` to the par
    /// solve's precision, and indistinguishable from the same draft with the
    /// rate stated.
    ///
    /// # Errors
    /// [`PricingError::Curve`] where the draft does not build; otherwise what a
    /// par-rate reading of the built swap on `market` refuses with — a missing
    /// curve, an unpublished fixing.
    pub fn at_par(&self, market: &MarketContext) -> Result<AnyInstrument, PricingError> {
        use crate::market::context::Priceable;
        let probe = self
            .clone()
            .with_fixed_rate(0.0)
            .build()
            .map_err(PricingError::Curve)?;
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted)?;
        let resolved = view.resolve(&probe.risk_factors()?)?;
        let par = Priceable::par_rate(&probe, &resolved)?;
        self.clone()
            .with_fixed_rate(par)
            .build()
            .map_err(PricingError::Curve)
    }

    /// Sets the accrual day count. Both legs accrue under it unless
    /// [`with_float_day_count`](Self::with_float_day_count) says otherwise.
    #[must_use]
    pub fn with_day_count(mut self, day_count: DayCountFraction) -> Self {
        self.day_count = day_count;
        self
    }

    /// Sets the floating leg's own accrual day count, where the market quotes
    /// the two legs on different bases (EUR vanilla: 30E/360 fixed, Act/360
    /// float).
    #[must_use]
    pub fn with_float_day_count(mut self, day_count: DayCountFraction) -> Self {
        self.float_day_count = Some(day_count);
        self
    }

    /// Set the overnight margin as a decimal.
    ///
    /// # Errors
    /// Rejects invalid overnight conventions.
    pub fn with_spread(mut self, spread: f64) -> Result<Self, crate::OvernightSettingsError> {
        if self.family != ProductFamily::OvernightIndexedSwap {
            return Err(crate::OvernightSettingsError::NotAnOisBuilder);
        }
        self.spread = spread;
        self.spread_compounding.validate(
            self.accumulation,
            self.spread,
            self.rounding_precision,
        )?;
        Ok(self)
    }

    /// Apply the margin daily or once per coupon.
    ///
    /// # Errors
    /// Rejects invalid overnight conventions.
    pub fn with_spread_compounding(
        mut self,
        spread_compounding: crate::statics::conventions::OvernightSpreadCompounding,
    ) -> Result<Self, crate::OvernightSettingsError> {
        if self.family != ProductFamily::OvernightIndexedSwap {
            return Err(crate::OvernightSettingsError::NotAnOisBuilder);
        }
        self.spread_compounding = spread_compounding;
        self.spread_compounding.validate(
            self.accumulation,
            self.spread,
            self.rounding_precision,
        )?;
        Ok(self)
    }

    /// Round the payment rate to this many decimal places, or clear rounding.
    ///
    /// # Errors
    /// Rejects invalid overnight conventions.
    pub fn with_rounding_precision(
        mut self,
        rounding_precision: Option<u8>,
    ) -> Result<Self, crate::OvernightSettingsError> {
        if self.family != ProductFamily::OvernightIndexedSwap {
            return Err(crate::OvernightSettingsError::NotAnOisBuilder);
        }
        self.rounding_precision = rounding_precision;
        self.spread_compounding.validate(
            self.accumulation,
            self.spread,
            self.rounding_precision,
        )?;
        Ok(self)
    }
    /// Sets how an overnight floating leg accumulates its daily prints.
    ///
    /// Only an overnight leg reads this. Templates set it from their own
    /// convention, so a caller reaching for this is departing from one
    /// deliberately — a compounded EFFR leg against an averaged one, say.
    #[must_use]
    pub fn with_accumulation(mut self, accumulation: AccrualCompounding) -> Self {
        self.accumulation = accumulation;
        self
    }

    /// This draft's floating leg resetting every `tenor` and compounding the
    /// resets straight within each payment period — the template's
    /// `float_reset`, read for a term index only.
    #[must_use]
    pub fn with_reset_tenor(self, tenor: Period) -> Self {
        self.with_float_reset(Some(tenor))
    }

    /// This draft's floating reset tenor as a template states it: `None`
    /// resets once per period.
    fn with_float_reset(mut self, reset: Option<Period>) -> Self {
        self.float_reset = reset;
        self
    }

    /// This draft's term floating coupons forwarding over their own accrual
    /// periods (par coupons) rather than their index's window.
    #[must_use]
    pub fn with_par_coupons(mut self, par: bool) -> Self {
        self.par_coupons = par;
        self
    }

    /// This draft's fixed leg rolling its schedule under `convention` rather
    /// than the schedule's, where the two legs follow different rules.
    #[must_use]
    pub fn with_fixed_business_day(mut self, convention: Option<BusinessDayConvention>) -> Self {
        self.fixed_business_day = convention;
        self
    }

    /// The conventions this builder will book with, as `(field, value)`
    /// rows: what a template or an index resolves to before a trade is
    /// built on it. Each value is the spelling the field's own vocabulary
    /// parses back, a calendar by its name and a payment lag as
    /// `<offset> <unit> <convention> on <calendar>`.
    #[must_use]
    pub fn conventions(&self) -> Vec<(&'static str, String)> {
        let lag = |rule: &PaymentRule| {
            rule.lag.as_ref().map_or_else(
                || "none".to_owned(),
                |l| {
                    format!(
                        "{} {:?} {} on {}",
                        l.offset,
                        l.unit,
                        l.convention.code(),
                        l.calendar.name()
                    )
                },
            )
        };
        let fixed_frequency = self.fixed_frequency.unwrap_or(self.schedule.frequency);
        let mut rows = vec![
            ("family", format!("{:?}", self.family)),
            ("currency", self.currency.code().to_owned()),
            ("index", self.index.clone()),
            ("effective", self.effective.to_string()),
            ("termination", self.termination.to_string()),
            ("fixed_frequency", fixed_frequency.normalize().to_string()),
            (
                "float_frequency",
                self.schedule.frequency.normalize().to_string(),
            ),
            ("fixed_day_count", self.day_count.code().to_owned()),
            (
                "float_day_count",
                self.float_day_count
                    .unwrap_or(self.day_count)
                    .code()
                    .to_owned(),
            ),
            ("calendar", self.schedule.calendar.name().to_owned()),
            (
                "business_day_convention",
                self.schedule.business_day.code().to_owned(),
            ),
            ("roll", format!("{:?}", self.schedule.roll)),
            ("stub", format!("{:?}", self.schedule.stub)),
            ("payment_lag", lag(&self.payment)),
            (
                "float_payment_lag",
                lag(self.float_payment.as_ref().unwrap_or(&self.payment)),
            ),
        ];
        if self.family == ProductFamily::OvernightIndexedSwap {
            rows.push(("accumulation", self.accumulation.code().to_owned()));
            if self.spread != 0.0 {
                rows.push(("spread", self.spread.to_string()));
            }
            if self.spread_compounding
                == crate::statics::conventions::OvernightSpreadCompounding::Daily
            {
                rows.push(("spread_compounding", "daily".into()));
            }
            if let Some(p) = self.rounding_precision {
                rows.push(("rounding_precision", p.to_string()));
            }
        }
        rows
    }

    /// Sets the floating index.
    #[must_use]
    pub fn with_index(mut self, index: impl Into<String>) -> Self {
        self.index = index.into();
        self
    }

    /// Sets the credit the trade is valued on — a reference entity in a
    /// currency, or an index.
    #[must_use]
    pub fn with_reference(mut self, credit: CreditCurveId) -> Self {
        self.entity = Some(credit);
        self
    }

    /// Fixes the recovery. Absent means the contract needs the market's.
    #[must_use]
    pub fn with_recovery(mut self, recovery: f64) -> Self {
        self.recovery = Some(recovery);
        self
    }

    /// This draft discounting under `collateral`, overriding the family's
    /// default. The collateral is the last stated: this, or a counterparty's
    /// CSA through [`with_counterparty`](Self::with_counterparty), whichever
    /// came later.
    #[must_use]
    pub fn with_discount_key(mut self, collateral: CollateralSpec) -> Self {
        self.collateral = Some(collateral);
        self
    }

    /// This draft under a CSA posting `currency`: its own key where that is
    /// the draft's currency, the draft's currency under `currency` otherwise —
    /// `with_csa(EUR)` on a USD draft discounts on `USD-CSA-EUR`. The desk's
    /// spelling of [`with_discount_key`](Self::with_discount_key); the last stated
    /// wins.
    #[must_use]
    pub fn with_csa(mut self, currency: Currency) -> Self {
        self.collateral = Some(if currency == self.currency {
            CollateralSpec::Currency(self.currency)
        } else {
            CollateralSpec::under_csa(self.currency, currency)
        });
        self
    }

    /// This draft facing `counterparty`: collateralised under its CSA, so a
    /// USD draft facing a EUR-CSA counterparty discounts on `USD-CSA-EUR` and
    /// one facing a USD-CSA counterparty on `USD`. The collateral is the last
    /// stated, as [`with_discount_key`](Self::with_discount_key) says.
    #[must_use]
    pub fn with_counterparty(
        mut self,
        counterparty: &crate::statics::counterparty::Counterparty,
    ) -> Self {
        self.collateral = Some(counterparty.collateral_for(self.currency));
        self
    }

    /// Sets the payment rule, for both legs unless
    /// [`with_float_payment`](Self::with_float_payment) names one for the floating side.
    #[must_use]
    pub fn with_payment(mut self, payment: PaymentRule) -> Self {
        self.payment = payment;
        self
    }

    /// Sets the **floating** leg's payment rule, leaving the fixed leg on the
    /// shared one.
    ///
    /// The seam is the one [`with_float_day_count`](Self::with_float_day_count) already
    /// established: a floating leg differs from the fixed one in what it is
    /// told, not in how it is built.
    #[must_use]
    pub fn with_float_payment(mut self, payment: PaymentRule) -> Self {
        self.float_payment = Some(payment);
        self
    }

    /// This draft on `side`: a [`Side::Payer`] pays fixed, a
    /// [`Side::Receiver`] receives it — the default, restated.
    #[must_use]
    pub fn with_side(mut self, side: Side) -> Self {
        self.pays_fixed = matches!(side, Side::Payer);
        self
    }

    /// The family this builder assembles. A caller setting a convention only
    /// one family reads needs to know which one it got from the registry.
    #[must_use]
    pub fn family(&self) -> ProductFamily {
        self.family
    }

    /// The currency the built trade will pay in.
    #[must_use]
    pub fn currency(&self) -> Currency {
        self.currency
    }

    /// One leg's terms: the shared ones, and for the floating side its own
    /// day count and payment rule where it has been given them.
    ///
    /// A floating leg differs from a fixed one in what it is *told*, not in
    /// how it is built, so the two are one function with a flag rather than
    /// two that could drift apart.
    fn leg_terms(&self, direction: Direction, floating: bool) -> LegTerms {
        LegTerms {
            notional: self.notional,
            day_count: if floating {
                self.float_day_count.unwrap_or(self.day_count)
            } else {
                self.day_count
            },
            currency: self.currency,
            direction,
            // The floating leg's own rule when it has one, else the shared one
            // — so a template that names nothing puts the shared rule on both
            // legs.
            payment: match (floating, &self.float_payment) {
                (true, Some(rule)) => rule.clone(),
                _ => self.payment.clone(),
            },
        }
    }

    /// The rate the instrument is built at. A swap builds only with a stated
    /// rate; a credit trade's premium reads an unset rate as zero.
    fn stated_rate(&self) -> Result<f64, CurveError> {
        match self.family {
            ProductFamily::VanillaSwap | ProductFamily::OvernightIndexedSwap => {
                self.rate.ok_or(CurveError::NoFixedRate)
            }
            ProductFamily::CreditDefaultSwap => Ok(self.rate.unwrap_or(0.0)),
        }
    }

    /// A term-index floating leg over `sched`: a registered term index
    /// projects over its own window — resetting every `float_reset` and
    /// compounding straight where the draft resets more often than it pays —
    /// and a name the registry does not know as a term index projects over the
    /// accrual period.
    fn term_floating_leg(
        &self,
        sched: &crate::statics::schedules::Schedule,
        terms: &crate::cashflows::legs::LegTerms,
    ) -> Result<crate::cashflows::legs::Leg, CurveError> {
        Ok(
            match crate::statics::indices::registry::lookup(&self.index) {
                Some(crate::statics::indices::AnyIndex::Ibor(idx)) => match self.float_reset {
                    Some(tenor) => crate::cashflows::legs::multi_reset_leg(
                        sched,
                        terms,
                        &idx,
                        tenor,
                        1.0,
                        0.0,
                        crate::cashflows::coupons::ResetCompounding::Straight,
                        &crate::cashflows::legs::StubRule::default(),
                    )
                    .map_err(|_| {
                        CurveError::Malformed(
                            "a multi-reset floating leg's final sub-period cannot be stubbed",
                        )
                    })?,
                    None if self.par_coupons => {
                        // The same coupons on the same fixings, each read over
                        // its own accrual rather than the index's window.
                        let on_index = ibor_leg_on_index(sched, terms, &idx, 1.0, 0.0);
                        crate::cashflows::legs::Leg::new(
                            on_index
                                .coupons()
                                .iter()
                                .cloned()
                                .map(|coupon| match coupon {
                                    crate::cashflows::coupons::AnyCoupon::Ibor(c) => {
                                        crate::cashflows::coupons::AnyCoupon::Ibor(
                                            crate::cashflows::coupons::IborCoupon {
                                                fixing_window: Some(
                                                    crate::cashflows::legs::par_fixing_window(
                                                        &idx,
                                                        c.accrual_start,
                                                        c.accrual_end,
                                                    ),
                                                ),
                                                ..c
                                            },
                                        )
                                    }
                                    other => other,
                                })
                                .collect(),
                            on_index.direction(),
                        )
                    }
                    None => ibor_leg_on_index(sched, terms, &idx, 1.0, 0.0),
                },
                _ => ibor_leg(sched, terms, &self.index, 1.0, 0.0),
            },
        )
    }

    /// The floating and fixed schedules: the fixed leg on its own frequency
    /// when one is set, the schedule's otherwise. Same calendar, convention,
    /// roll and stub either way. Infallible once the term is checked, which
    /// [`build`](Self::build) does first.
    fn schedules(&self) -> Result<(Schedule, Schedule), CurveError> {
        let inverted = |_| CurveError::InvertedDates {
            effective: self.effective,
            termination: self.termination,
        };
        let sched = self
            .schedule
            .generate(self.effective, self.termination)
            .map_err(inverted)?;
        let fixed_sched = if self.fixed_frequency.is_some() || self.fixed_business_day.is_some() {
            ScheduleConventions {
                frequency: self.fixed_frequency.unwrap_or(self.schedule.frequency),
                business_day: self
                    .fixed_business_day
                    .unwrap_or(self.schedule.business_day),
                ..self.schedule.clone()
            }
            .generate(self.effective, self.termination)
            .map_err(inverted)?
        } else {
            sched.clone()
        };
        Ok((sched, fixed_sched))
    }

    /// Materialises the instrument.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the terms do not describe the family — a
    /// swap with no index, or a credit trade with no entity.
    /// [`CurveError::InvertedDates`] if the effective date is not strictly
    /// before the termination date, checked here so the draft's own typed
    /// error names both dates rather than the schedule's.
    /// [`CurveError::NoFixedRate`] for a swap whose rate was never stated, and
    /// [`CurveError::Malformed`] for a notional or rate that is not finite.
    pub fn build(&self) -> Result<AnyInstrument, CurveError> {
        if self.effective >= self.termination {
            return Err(CurveError::InvertedDates {
                effective: self.effective,
                termination: self.termination,
            });
        }
        let rate = self.stated_rate()?;
        // A NaN or infinite term prices every value it touches to NaN.
        if !(self.notional.is_finite() && rate.is_finite()) {
            return Err(CurveError::Malformed(
                "a draft's notional and rate must be finite",
            ));
        }
        let (sched, fixed_sched) = self.schedules()?;
        let collateral = self.collateral();

        let (fixed_side, float_side) = if self.pays_fixed {
            (Direction::Pay, Direction::Receive)
        } else {
            (Direction::Receive, Direction::Pay)
        };
        let terms = |direction| self.leg_terms(direction, false);
        let float_terms = |direction| self.leg_terms(direction, true);

        match self.family {
            ProductFamily::VanillaSwap | ProductFamily::OvernightIndexedSwap => {
                if self.index.is_empty() {
                    return Err(CurveError::Malformed(
                        "a floating leg needs an index to project against",
                    ));
                }
                let fixed = fixed_rate_leg(&fixed_sched, &terms(fixed_side), rate);
                // An OIS floating leg compounds daily prints; a term fixing at
                // the period start is a different instrument. The observation
                // strip walks the same calendar the schedule rolled on.
                let floating = match self.family {
                    ProductFamily::OvernightIndexedSwap => overnight_leg(
                        &sched,
                        &float_terms(float_side),
                        &self.index,
                        1.0,
                        self.spread,
                        self.schedule.calendar.as_ref(),
                        self.float_day_count.unwrap_or(self.day_count),
                        self.accumulation,
                    )
                    .with_overnight_conventions(self.spread_compounding, self.rounding_precision)
                    .map_err(|e| CurveError::Malformed(e.message()))?,
                    _ => self.term_floating_leg(&sched, &float_terms(float_side))?,
                };
                Ok(match self.family {
                    ProductFamily::VanillaSwap => AnyInstrument::Vanilla(
                        VanillaSwap::new(
                            fixed,
                            floating,
                            self.currency,
                            self.index.clone(),
                            collateral,
                        )
                        .with_stated_dates(self.effective, self.termination),
                    ),
                    _ => AnyInstrument::Ois(
                        OvernightIndexedSwap::new(
                            fixed,
                            floating,
                            self.currency,
                            self.index.clone(),
                            collateral,
                        )
                        .with_stated_dates(self.effective, self.termination),
                    ),
                })
            }
            ProductFamily::CreditDefaultSwap => {
                let credit = self.entity.clone().ok_or(CurveError::Malformed(
                    "a credit trade needs a reference entity",
                ))?;
                // A protection buyer pays the premium: the standard leg, the
                // one `CreditDefaultSwap::standard_on` builds, so the two
                // paths price the same trade the same.
                let calendar = self.schedule.calendar.as_ref();
                let premium = premium_leg(
                    &sched,
                    &terms(Direction::Pay),
                    rate,
                    calendar,
                    self.schedule.business_day,
                );
                // The standard contract steps in the calendar day after the
                // trade, so the trade date is the day before the effective,
                // and any upfront settles three business days after it.
                let trade_date = self.effective - jiff::Span::new().days(1);
                let cash_settlement =
                    calendar.add_business_days(trade_date, CASH_SETTLEMENT_BUSINESS_DAYS);
                Ok(AnyInstrument::Cds(CreditDefaultSwap {
                    premium,
                    notional: self.notional,
                    effective: sched.dates[0],
                    protection_grid: sched.dates.clone(),
                    fixed_recovery: self.recovery,
                    credit,
                    currency: self.currency,
                    collateral,
                    accrual_on_default: AccrualOnDefault::Proportional,
                    upfront: 0.0,
                    cash_settlement: Some(cash_settlement),
                }))
            }
        }
    }
}

/// A swap builder from a named **template**, for the markets where an index
/// alone does not determine the swap.
///
/// USD EFFR is the case that forces this: `USD-EFFR-OIS` compounds its daily
/// prints and `USD-EFFR-AVERAGED-OIS` averages them, over the same index and
/// the same conventions in every other respect. [`swap_builder_on_index`]
/// cannot choose between them — nothing about the index says which — so a
/// caller who wants the second one names it.
///
/// # Errors
/// [`CurveError::UnknownIndex`] if `template` is not a registered overnight
/// swap template — a vanilla template is reached through
/// [`swap_builder_on_index`] — listing exactly the codes this accepts.
pub fn swap_builder_on_overnight_template(
    effective: Date,
    termination: Date,
    template: &str,
) -> Result<ProductBuilder, CurveError> {
    use crate::statics::indices::{AnyIndex, registry as index_registry};
    use crate::statics::templates::registry as template_registry;

    // The codes this function accepts, and only those: the overnight
    // templates. Listing the whole `irs` group would name vanilla,
    // meeting-OIS, basis and zero-coupon templates as "known" to a caller they
    // are refused to.
    let unknown = |what: &str| {
        CurveError::UnknownIndex(Box::new(crate::curves::discount::UnknownIndexError {
            index: what.to_owned(),
            known: template_registry::codes()
                .into_iter()
                .map(|(_, _, code)| code)
                .filter(|code| matches!(template_registry::lookup(code), Some(AnyTemplate::Ois(_))))
                .map(ToOwned::to_owned)
                .collect(),
        }))
    };

    let Some(AnyTemplate::Ois(t)) = template_registry::lookup(template) else {
        // Only the overnight templates carry a convention an index cannot
        // supply. A vanilla swap is determined by its index and tenor, so
        // `swap_builder_on_index` already reaches every one of them.
        return Err(unknown(template));
    };
    // The registry is keyed by index code and the template holds the index
    // itself, so the code is recovered by matching rather than by rebuilding
    // it from parts — a spelling rule inferred from two examples would break
    // on the third.
    let index = index_registry::index_codes()
        .into_iter()
        .map(|(_, _, code)| code)
        .find(|code| {
            matches!(
                index_registry::lookup(code),
                Some(AnyIndex::Overnight(idx))
                    if idx.name == t.index.name && idx.currency == t.index.currency
            )
        })
        .ok_or_else(|| unknown(&t.index.name))?
        .to_owned();

    // The whole named template goes to the builder, not one field off it, so
    // every convention comes from the named template rather than from the
    // *index's* registered one. `USD-EFFR-OIS` and `USD-EFFR-AVERAGED-OIS`
    // share an index and differ in the accumulation alone.
    swap_builder_on_template(effective, termination, &AnyTemplate::Ois(t), &index)
}

/// The conventions one swap template supplies to a [`ProductBuilder`].
///
/// Named fields distinguish schedule periods and day counts that share
/// a type but apply to different legs.
struct SwapConventions {
    family: ProductFamily,
    /// The template's declared schedule direction.
    generation: DateGenerationRule,
    currency_code: String,
    frequency: Period,
    fixed_frequency: Option<Period>,
    calendar: std::sync::Arc<dyn Calendar>,
    business_day: BusinessDayConvention,
    roll: RollConvention,
    fixed_day_count: DayCountFraction,
    float_day_count: DayCountFraction,
    payment_lag: Period,
    payment_calendar: Option<std::sync::Arc<dyn Calendar>>,
    payment_convention: Option<BusinessDayConvention>,
    /// The floating leg's own three, each `None` meaning *inherit the shared
    /// value* rather than *use the default*.
    float_payment_lag: Option<Period>,
    float_payment_calendar: Option<std::sync::Arc<dyn Calendar>>,
    float_payment_convention: Option<BusinessDayConvention>,
    accumulation: AccrualCompounding,
    float_reset: Option<Period>,
    par_coupons: bool,
    fixed_business_day: Option<BusinessDayConvention>,
}

/// A lag, a convention and a calendar as one payment rule.
///
/// One function rather than two blocks, applied once per leg, so the two legs
/// cannot drift apart in *how* their terms become a rule — only in what they
/// are given.
fn payment_rule(
    lag: Period,
    convention: Option<BusinessDayConvention>,
    calendar: std::sync::Arc<dyn Calendar>,
) -> PaymentRule {
    if lag.multiplier > 0 {
        // A business-day lag already lands on a business day, so a payment
        // convention named beside one has nothing left to move.
        PaymentRule::business_days(lag.multiplier, calendar)
    } else if let Some(convention) = convention {
        // A payment convention is a zero-length lag that rolls: the `Days`
        // unit advances by nothing and then adjusts, where `BusinessDays`
        // walks whole days and never reads a convention.
        PaymentRule::from_lag(Some(crate::cashflows::adjustments::LagAdjustment {
            offset: 0,
            unit: crate::statics::conventions::DayType::Calendar,
            convention,
            calendar,
        }))
    } else {
        PaymentRule::none()
    }
}

/// The effective and termination dates a template's swap takes from a
/// [`ForwardTenor`], anchored on `trade_date`.
///
/// The effective date is the template's spot date advanced by the forward
/// start under the template's calendar and business-day convention, as the
/// FRA's is. The termination is the effective date plus the tenor,
/// **unadjusted**: the schedule seeds its roll from it and rolls it under the
/// leg's own convention, the rule [`cross_currency_calibration_instruments`] states for a
/// calibration instrument. So `"5Y"` on a valuation is the swap `swap_builder_on_template`
/// builds on spot and spot plus five years, and `"2Y2Y"` starts two years
/// after spot and runs two more.
///
/// # Errors
/// [`CurveError::UnknownIndex`] if `template` is not a swap family.
pub fn swap_dates_from_tenor(
    template: &AnyTemplate,
    trade_date: Date,
    tenor: ForwardTenor,
) -> Result<(Date, Date), CurveError> {
    let Some(dating) = TenorDating::of(template, trade_date) else {
        return Err(CurveError::UnknownIndex(Box::new(
            crate::curves::discount::UnknownIndexError {
                index: tenor.to_string(),
                known: crate::statics::templates::registry::codes()
                    .into_iter()
                    .filter(|(group, _, _)| *group == "irs")
                    .map(|(_, _, code)| code.to_owned())
                    .collect(),
            },
        )));
    };
    Ok(dating.dates(tenor))
}

/// A swap on a template value from a forward tenor: [`swap_dates_from_tenor`]
/// then [`swap_builder_on_template`].
///
/// # Errors
/// As [`swap_builder_on_template`].
pub fn swap_builder_on_tenor(
    trade_date: Date,
    tenor: ForwardTenor,
    template: &AnyTemplate,
    index_code: &str,
) -> Result<ProductBuilder, CurveError> {
    let (effective, termination) = swap_dates_from_tenor(template, trade_date, tenor)?;
    let mut builder = swap_builder_on_template(effective, termination, template, index_code)?;
    builder.dated_from = TenorDating::of(template, trade_date);
    Ok(builder)
}

impl AnyTemplate {
    /// A draft of this template's swap on `trade_date`, every term defaulted:
    /// effective at spot, ten years long, on 10,000,000, receiving fixed, and
    /// **no fixed rate** — stated with [`ProductBuilder::with_fixed_rate`] or
    /// struck with [`ProductBuilder::at_par`] before it builds. Refined by the
    /// builder's verbs, each returning a new draft; the verb the Python
    /// `Template.swap` forwards to.
    ///
    /// # Errors
    /// [`CurveError::NotASwapTemplate`] for a template whose family builds no
    /// swap; otherwise as [`swap_builder_on_tenor`].
    pub fn swap(&self, trade_date: Date) -> Result<ProductBuilder, CurveError> {
        let index = swap_index_code(self).ok_or(CurveError::NotASwapTemplate {
            family: self.family(),
        })?;
        let ten_years = ForwardTenor::spot(Period::new(10, PeriodUnit::Year));
        Ok(swap_builder_on_tenor(trade_date, ten_years, self, &index)?
            .with_notional(10_000_000.0)
            .with_side(Side::Receiver))
    }
}

/// A [`ProductBuilder`] pre-loaded with the conventions of a **resolved swap
/// template value**, rather than of a template named by code.
///
/// This is the form an overridden template reaches a product through. The two
/// code-keyed entry points below resolve a template and then call this; a
/// caller who has modified one — `usd_sofr().with_payment_lag(0)` — calls it
/// directly.
///
/// `index_code` is the projection key the floating leg declares. It is a
/// parameter rather than something recovered here because both callers already
/// hold it, and recovering it means a linear scan of the index registry on
/// every swap construction.
///
/// The currency and the floating day count come from the template's **own**
/// index, not from a second registry lookup. `template_index_matches_the_registry_index`
/// pins that this is the same index the code-keyed path resolved, so routing
/// through here changes no number.
///
/// # Errors
/// [`CurveError::UnknownIndex`] if `template` is not a swap family;
/// [`CurveError::Malformed`] if the index's currency code is not a currency.
#[allow(clippy::too_many_lines)] // one convention arm per swap family
pub fn swap_builder_on_template(
    effective: Date,
    termination: Date,
    template: &AnyTemplate,
    index_code: &str,
) -> Result<ProductBuilder, CurveError> {
    let unknown = || {
        CurveError::UnknownIndex(Box::new(crate::curves::discount::UnknownIndexError {
            index: index_code.to_owned(),
            known: crate::statics::templates::registry::codes()
                .into_iter()
                .filter(|(group, _, _)| *group == "irs")
                .map(|(_, _, code)| code.to_owned())
                .collect(),
        }))
    };

    let terms = match template {
        AnyTemplate::Ois(t) => SwapConventions {
            family: ProductFamily::OvernightIndexedSwap,
            generation: t.date_generation,
            currency_code: t.index.currency.clone(),
            frequency: t.fixed_frequency.to_period(),
            fixed_frequency: None,
            calendar: std::sync::Arc::clone(&t.calendar),
            business_day: t.business_day_convention,
            roll: t.roll,
            fixed_day_count: t.fixed_day_count,
            float_day_count: t.index.day_count,
            payment_lag: t.payment_lag,
            payment_convention: t.payment_convention,
            payment_calendar: t.payment_calendar.clone(),
            float_payment_lag: t.float_payment_lag,
            float_payment_convention: t.float_payment_convention,
            float_payment_calendar: t.float_payment_calendar.clone(),
            accumulation: t.accumulation,
            float_reset: None,
            par_coupons: false,
            fixed_business_day: None,
        },
        AnyTemplate::Vanilla(t) => SwapConventions {
            family: ProductFamily::VanillaSwap,
            generation: t.date_generation,
            currency_code: t.float_index.currency.clone(),
            frequency: t.float_frequency.to_period(),
            fixed_frequency: Some(t.fixed_frequency.to_period()),
            calendar: std::sync::Arc::clone(&t.calendar),
            business_day: t.business_day_convention,
            roll: t.roll,
            fixed_day_count: t.fixed_day_count,
            float_day_count: t.float_index.day_count,
            payment_lag: t.payment_lag,
            payment_convention: t.payment_convention,
            payment_calendar: t.payment_calendar.clone(),
            float_payment_lag: t.float_payment_lag,
            float_payment_convention: t.float_payment_convention,
            float_payment_calendar: t.float_payment_calendar.clone(),
            // A term fixing has no strip to accumulate; the field is carried so
            // the struct has one shape, and read by nothing.
            accumulation: AccrualCompounding::Compounded,
            float_reset: t.float_reset,
            par_coupons: t.float_par_coupons,
            fixed_business_day: t.fixed_business_day_convention,
        },
        _ => return Err(unknown()),
    };

    let currency: Currency = terms
        .currency_code
        .parse()
        .map_err(|_| CurveError::Malformed("an index's currency code is not a currency"))?;
    let payment_calendar = terms
        .payment_calendar
        .clone()
        .unwrap_or_else(|| std::sync::Arc::clone(&terms.calendar));
    let payment = payment_rule(
        terms.payment_lag,
        terms.payment_convention,
        std::sync::Arc::clone(&payment_calendar),
    );
    // The floating side is built only where it has been told something of its
    // own. Building it unconditionally would be equivalent, but this way a
    // template that names nothing leaves `float_payment` as `None` and the
    // floating leg reads the very rule the fixed one does — the same object,
    // not a second one that happens to agree.
    let float_payment = (terms.float_payment_lag.is_some()
        || terms.float_payment_convention.is_some()
        || terms.float_payment_calendar.is_some())
    .then(|| {
        payment_rule(
            terms.float_payment_lag.unwrap_or(terms.payment_lag),
            terms.float_payment_convention.or(terms.payment_convention),
            terms
                .float_payment_calendar
                .clone()
                .unwrap_or_else(|| std::sync::Arc::clone(&payment_calendar)),
        )
    });
    // Generated in the template's declared direction, each regular boundary
    // measured from its anchor by whole periods and adjusted on its own:
    // `Backward` from the termination as given, stub at the front, which is
    // every G10 template; `Forward` from
    // the effective, stub at the back.
    let schedule = ScheduleConventions {
        frequency: terms.frequency,
        calendar: terms.calendar,
        business_day: terms.business_day,
        roll: terms.roll,
        stub: match terms.generation {
            DateGenerationRule::Backward => StubPeriodType::ShortInitial,
            DateGenerationRule::Forward | DateGenerationRule::Cds => StubPeriodType::ShortFinal,
        },
    };
    let builder = ProductBuilder::new(terms.family, currency, effective, termination, schedule)
        .with_day_count(terms.fixed_day_count)
        .with_float_day_count(terms.float_day_count)
        .with_index(index_code)
        .with_payment(payment)
        .with_accumulation(terms.accumulation)
        .with_float_reset(terms.float_reset)
        .with_par_coupons(terms.par_coupons)
        .with_fixed_business_day(terms.fixed_business_day);
    let builder = if let AnyTemplate::Ois(t) = template {
        builder
            .with_spread(t.spread)
            .and_then(|b| b.with_spread_compounding(t.spread_compounding))
            .and_then(|b| b.with_rounding_precision(t.rounding_precision))
            .map_err(|e| CurveError::Malformed(e.message()))?
    } else {
        builder
    };
    let builder = match float_payment {
        Some(rule) => builder.with_float_payment(rule),
        None => builder,
    };
    Ok(match terms.fixed_frequency {
        Some(frequency) => builder.with_fixed_frequency(frequency),
        None => builder,
    })
}

/// A [`ProductBuilder`] pre-loaded with the **registered** conventions for
/// `index`'s standard single-currency swap — calendar, frequency, roll,
/// business-day convention, day counts, and payment lag all come from the
/// template registry, restated nowhere.
///
/// An overnight index resolves to its OIS template and builds the overnight
/// family, accumulating the way that template says; a term (IBOR) index
/// resolves to its vanilla swap template. Where two templates share an index
/// and differ in the accumulation, this reaches the index's registered one —
/// [`swap_builder_on_overnight_template`] names the other. The trade's currency is the
/// index's own.
///
/// # Errors
/// [`CurveError::UnknownIndex`] naming the code and listing the registered
/// rate indices, if `index` resolves to no rate index or no swap template
/// covers it; [`CurveError::Malformed`] if the index's currency code is not a
/// currency.
pub fn swap_builder_on_index(
    effective: Date,
    termination: Date,
    index: &str,
) -> Result<ProductBuilder, CurveError> {
    use crate::statics::indices::{AnyIndex, registry as index_registry};
    use crate::statics::templates::registry as template_registry;

    let unknown = || {
        CurveError::UnknownIndex(Box::new(crate::curves::discount::UnknownIndexError {
            index: index.to_owned(),
            known: index_registry::index_codes()
                .into_iter()
                .filter(|(kind, _, _)| *kind == "Overnight" || *kind == "Ibor")
                .map(|(_, _, code)| code.to_owned())
                .collect(),
        }))
    };

    let code = match index_registry::lookup(index) {
        Some(AnyIndex::Overnight(idx)) => irs_index()
            .iter()
            .find(|e| e.overnight && e.name == idx.name && e.currency == idx.currency)
            .map(|e| e.code),
        Some(AnyIndex::Ibor(idx)) => irs_index()
            .iter()
            .find(|e| {
                !e.overnight
                    && e.name == idx.name
                    && e.currency == idx.currency
                    && e.tenor == Some(idx.tenor)
            })
            .map(|e| e.code),
        _ => return Err(unknown()),
    }
    .ok_or_else(unknown)?;
    let template = template_registry::lookup(code).ok_or_else(unknown)?;
    swap_builder_on_template(effective, termination, &template, index).map_err(|e| match e {
        // The template-valued form names the swap templates; from here the
        // caller asked by index, so the index vocabulary is the useful one.
        CurveError::UnknownIndex(_) => unknown(),
        other => other,
    })
}

/// What an assembled product will need from the market.
///
/// Derived by asking the instrument rather than restated beside it: the
/// declaration that resolves the curves is the one that matters, and a second
/// copy would eventually disagree with it.
///
/// # Errors
/// [`PricingError::UnsupportedForProduct`] where the product's needs exceed the
/// single-curve shape.
pub fn market_data_needs(product: &AnyInstrument) -> Result<RiskFactors<'_>, PricingError> {
    product.risk_factors()
}

/// Whether a valuation on `valuation` still values `coupon` of `leg`, and so
/// still reads its resets. A non-summing leg pays once: every coupon counts
/// until that payment and none after (`Leg::npv`). A summing leg skips a
/// coupon paid on or before the valuation date (`Leg::walk`).
fn still_valued(
    leg: &crate::cashflows::legs::Leg,
    coupon: &crate::cashflows::coupons::AnyCoupon,
    valuation: Date,
) -> bool {
    match leg.accumulation().pays() {
        Some(pays) => pays > valuation,
        None => coupon.payment_date() > valuation,
    }
}

impl AnyInstrument {
    /// The published fixings a valuation of this instrument on `valuation` will
    /// read, as `(index, date)` pairs in store order.
    ///
    /// A **query over the instrument's own compiled resets**, not a valuation: it
    /// takes no market, prices nothing and compiles nothing — it reads the legs
    /// the instrument already holds. It takes a valuation date because which
    /// resets are past is a function of it; there is no such thing as "the
    /// fixings this instrument needs" without one.
    ///
    /// The report is exactly the set of prints whose absence makes the valuation
    /// refuse: every reset dated **strictly before** `valuation` — an IBOR reset
    /// already published, an overnight observation whose day is over. It is the
    /// `Less` arm of [`FixingsView::observe`](crate::marketdata::fixings::FixingsView::observe),
    /// which is where the pricer refuses. A reset dated `valuation` itself is
    /// **not** reported: the pricer reads it when it is published and projects it
    /// off the curve otherwise (an overnight print comes out the next morning, a
    /// term fixing may not be out when a spot-starting trade is priced), so a
    /// store without it refuses nothing. A reset still to come is projected, and
    /// reporting either would invite a caller to publish a fixing nothing needs.
    /// Nor is a reset reported once the valuation no longer values its coupon: a
    /// summing leg's coupon paid on or before `valuation`, or every coupon of a
    /// non-summing leg once its single payment has been made — until then a
    /// zero-coupon leg still owes the growth of every reset behind the valuation,
    /// and they are all reported. The comparison is the same in every arm below.
    ///
    /// Every index spelling is the canonical store key — the coupon's own `index`
    /// field, which is what the pricer reads under — so a reported pair goes
    /// straight back into `MarketContext.with_fixings` and no key is retyped. This is
    /// the discovery half of fixing-key validation.
    ///
    /// An instrument with no floating reset — no legs at all, or legs that carry
    /// none — reports an empty set rather than refusing: unlike a cashflow table,
    /// an empty answer here is meaningful.
    #[must_use]
    pub fn fixings_needed(&self, valuation: Date) -> Vec<(String, Date)> {
        fixings_needed_of(self, valuation)
    }
}

/// A non-deliverable leg reads its FX fixing for every payment still to be
/// valued once the fixing date has passed — the NDF's rule.
fn non_deliverable_fixings(
    leg: &crate::cashflows::legs::Leg,
    valuation: Date,
    needed: &mut std::collections::BTreeSet<(String, Date)>,
) {
    if let Some(nd) = leg.non_deliverable() {
        for (pays, how) in leg.payment_dates().iter().zip(&nd.conversions) {
            if let Some(fixing) = how.fixing_date()
                && *pays > valuation
                && fixing < valuation
            {
                for key in nd.fx_index.keys() {
                    needed.insert((key.to_owned(), fixing));
                }
            }
        }
    }
}

/// A cash-settled FX forward's or option's settlement fixing, every key of
/// it, once the fixing date has passed — the line the pricer reads it at.
fn fx_settlement_fixings(
    product: &AnyInstrument,
    valuation: Date,
    needed: &mut std::collections::BTreeSet<(String, Date)>,
) {
    // A paid coupon can fix FX before its lagged cash payment settles.
    if let AnyInstrument::BondTotalReturnSwap(swap) = product
        && let (Some(fx), Some(lag)) = (&swap.cross_currency, &swap.coupon_payment_lag)
        && (swap.pay_coupons_immediately
            || swap.coupon_treatment == crate::TrsCouponTreatment::Paid)
    {
        for c in &swap.basket.constituents {
            let first = c.bond.settlement_date(swap.reset_schedule[0]);
            let last = c
                .bond
                .settlement_date(swap.reset_schedule[swap.reset_schedule.len() - 1]);
            for (_, day, amount, _) in c
                .bond
                .accrued_coupons_and_principal_per_100(swap.reset_schedule[0])
            {
                if amount != 0.0
                    && day > first
                    && day <= last
                    && day < valuation
                    && lag.apply(day) > valuation
                {
                    for key in fx.index.keys() {
                        needed.insert((key.to_owned(), day));
                    }
                }
            }
        }
    }
    // A non-deliverable forward has no leg, and reads its settlement fixing
    // once the fixing date has passed — the same line the pricer refuses at.
    if let AnyInstrument::FxForward(forward) = product
        && let crate::instruments::fx::Settlement::Cash {
            index, fixing_date, ..
        } = &forward.settlement
        && *fixing_date < valuation
    {
        for key in index.keys() {
            needed.insert((key.to_owned(), *fixing_date));
        }
    }
    // So does a non-deliverable option.
    if let AnyInstrument::FxOption(option) = product
        && let crate::instruments::fx::Settlement::Cash {
            index, fixing_date, ..
        } = &option.settlement
        && *fixing_date < valuation
    {
        for key in index.keys() {
            needed.insert((key.to_owned(), *fixing_date));
        }
    }
}

// Repo funding strips are stored separately from generic coupon legs.
// The opening overnight strip alone misses resets after the first roll.
fn repo_fixings(
    product: &AnyInstrument,
    valuation: Date,
    needed: &mut std::collections::BTreeSet<(String, Date)>,
) {
    let rolled;
    let repo = match product {
        AnyInstrument::Repo(repo) => repo.as_ref(),
        AnyInstrument::TriPartyRepo(tri) => &tri.cash_leg,
        AnyInstrument::SecuritiesLoan(loan) if loan.collateral == crate::LoanCollateral::Cash => {
            &loan.loan
        }
        AnyInstrument::OpenRepo(open)
            if open.repo.floating.is_some() && valuation > open.repo.terms.start =>
        {
            let Ok(dated) = open.on(valuation) else {
                return;
            };
            rolled = dated;
            &rolled
        }
        _ => return,
    };
    for strip in repo.interest_strips.iter().chain(&repo.floating) {
        if strip.payment_date > valuation {
            for obs in &strip.observations {
                if obs.start < valuation {
                    needed.insert((strip.index.clone(), obs.start));
                }
            }
        }
    }
}

// Only the live period needs its historical opening reset.
fn trs_fixings(
    product: &AnyInstrument,
    valuation: Date,
    needed: &mut std::collections::BTreeSet<(String, Date)>,
) {
    if let AnyInstrument::BondTotalReturnSwap(swap) = product
        && !swap.fully_funded()
        && let Some(w) = swap
            .reset_schedule
            .windows(2)
            .find(|w| w[0] < valuation && valuation < w[1])
    {
        if swap.funding_gearing != 0.0
            && let Some(index) = &swap.funding_index
        {
            needed.insert((index.clone(), w[0]));
        }
        if w[0] != swap.reset_schedule[0] && !swap.reset_price_indices.is_empty() {
            for key in &swap.reset_price_indices {
                needed.insert((key.clone(), w[0]));
            }
            if let Some(fx) = &swap.cross_currency {
                for key in fx.index.keys() {
                    needed.insert((key.to_owned(), w[0]));
                }
            }
        }
    }
}

/// The body of [`AnyInstrument::fixings_needed`]: every past reset of every
/// coupon `product` still values on `valuation`, plus its FX settlement and
/// non-deliverable fixings, sorted and deduplicated.
fn fixings_needed_of(product: &AnyInstrument, valuation: Date) -> Vec<(String, Date)> {
    use crate::cashflows::coupons::AnyCoupon;
    let mut needed = std::collections::BTreeSet::new();
    fx_settlement_fixings(product, valuation, &mut needed);
    repo_fixings(product, valuation, &mut needed);
    trs_fixings(product, valuation, &mut needed);
    // A future on an overnight index reads each day of its reference period
    // that is over, as an overnight coupon does.
    if let AnyInstrument::RateFuture(future) = product {
        match &future.overnight {
            Some(AnyCoupon::Overnight(strip)) => {
                for obs in &strip.observations {
                    if obs.start < valuation {
                        needed.insert((strip.index.clone(), obs.start));
                    }
                }
            }
            Some(AnyCoupon::MultiReset(strip)) => {
                for reset in &strip.resets {
                    if reset.fixing_date < valuation {
                        needed.insert((strip.index.clone(), reset.fixing_date));
                    }
                }
            }
            _ => {}
        }
    }
    for leg in product.legs().unwrap_or_default() {
        non_deliverable_fixings(leg, valuation, &mut needed);
        for coupon in leg.coupons() {
            if !still_valued(leg, coupon, valuation) {
                continue;
            }
            match coupon {
                AnyCoupon::Ibor(c) => {
                    if let Some(reset) = c.fixing_date
                        && reset < valuation
                    {
                        // An interpolated stub reads its two tenors' prints
                        // and not the leg's own index.
                        match &c.interpolation {
                            Some(stub) => {
                                needed.insert((stub.shorter.index.clone(), reset));
                                needed.insert((stub.longer.index.clone(), reset));
                            }
                            None => {
                                needed.insert((c.index.clone(), reset));
                            }
                        }
                    }
                }
                AnyCoupon::MultiReset(c) => {
                    let last = c.resets.len().saturating_sub(1);
                    for (i, reset) in c.resets.iter().enumerate() {
                        if reset.fixing_date >= valuation {
                            continue;
                        }
                        match &c.stub {
                            Some(stub) if i == last => {
                                needed.insert((stub.shorter.index.clone(), reset.fixing_date));
                                needed.insert((stub.longer.index.clone(), reset.fixing_date));
                            }
                            _ => {
                                needed.insert((c.index.clone(), reset.fixing_date));
                            }
                        }
                    }
                }
                AnyCoupon::Overnight(c) => {
                    for obs in &c.observations {
                        if obs.start < valuation {
                            needed.insert((c.index.clone(), obs.start));
                        }
                    }
                }
                AnyCoupon::RangeAccrual(c) => {
                    for obs in &c.observations {
                        if obs.fixing_date < valuation {
                            needed.insert((c.index.clone(), obs.fixing_date));
                        }
                    }
                }
                // A CMS rate fixed strictly before the valuation date is a print
                // under the swap index's own key.
                AnyCoupon::Cms(c) => {
                    if c.fixing_date < valuation {
                        needed.insert((c.fixing_key.clone(), c.fixing_date));
                        if let Some(minus) = &c.spread_against {
                            needed.insert((minus.fixing_key.clone(), c.fixing_date));
                        }
                    }
                }
                // A fixed amount reads no fixing. A price index's past months
                // are served off its level curve where no print is stored:
                // nothing here must be published.
                AnyCoupon::Fixed(_)
                | AnyCoupon::Redemption(_)
                | AnyCoupon::Cpi(_)
                | AnyCoupon::CpiRedemption(_)
                | AnyCoupon::YoyInflation(_) => {}
            }
        }
    }
    needed.into_iter().collect()
}

/// Why two legs do not make a fixed-versus-floating swap.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SwapLegsError {
    /// A leg has no coupons.
    EmptyLeg {
        /// `"fixed"` or `"floating"`.
        leg: &'static str,
    },
    /// A leg accumulates its coupons into one payment: that is a zero-coupon
    /// swap's leg, and a zero-coupon swap is its own product.
    Accumulating {
        /// `"fixed"` or `"floating"`.
        leg: &'static str,
    },
    /// The fixed leg carries a coupon that resets on an index.
    FloatingOnFixedLeg {
        /// The index the coupon resets on.
        index: String,
    },
    /// The floating leg carries a fixed coupon.
    FixedOnFloatingLeg,
    /// A leg carries a coupon scaled by a price index, which a
    /// fixed-versus-floating swap has no side for.
    IndexedCoupon {
        /// The price index the coupon names.
        index: String,
    },
    /// The floating leg carries a range accrual, which pays a fixed rate on
    /// the days its index lies in range rather than the index itself.
    RangeAccrualCoupon {
        /// The index the range is observed on.
        index: String,
    },
    /// The floating leg carries no coupon that resets on an index.
    NoFloatingCoupon,
    /// The floating leg's coupons reset on two indices, or read one index
    /// both as a term rate and as an overnight strip.
    TwoIndices {
        /// The first index read.
        first: String,
        /// The one that disagrees with it.
        second: String,
    },
    /// Two coupons pay in different currencies.
    CurrencyMismatch {
        /// The first currency seen — the fixed leg's.
        first: Currency,
        /// The one that disagrees with it.
        second: Currency,
    },
    /// Both legs are on the same side: nothing is exchanged.
    SameSide {
        /// The side both legs are on.
        direction: Direction,
    },
}

impl std::fmt::Display for SwapLegsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SwapLegsError::EmptyLeg { leg } => write!(f, "the {leg} leg has no coupons"),
            SwapLegsError::Accumulating { leg } => write!(
                f,
                "the {leg} leg accumulates into one payment; that is a zero-coupon swap's leg"
            ),
            SwapLegsError::FloatingOnFixedLeg { index } => {
                write!(f, "the fixed leg carries a coupon resetting on {index}")
            }
            SwapLegsError::FixedOnFloatingLeg => {
                write!(f, "the floating leg carries a fixed coupon")
            }
            SwapLegsError::RangeAccrualCoupon { index } => write!(
                f,
                "the floating leg carries a range accrual on {index}, which pays a fixed \
                 rate on the days in range rather than the index"
            ),
            SwapLegsError::IndexedCoupon { index } => write!(
                f,
                "a leg carries a CPI coupon on {index}, which a fixed-versus-floating \
                 swap has no side for"
            ),
            SwapLegsError::NoFloatingCoupon => {
                write!(
                    f,
                    "the floating leg carries no coupon that resets on an index"
                )
            }
            SwapLegsError::TwoIndices { first, second } => write!(
                f,
                "the floating leg reads `{first}` and `{second}`; a swap projects off one index"
            ),
            SwapLegsError::CurrencyMismatch { first, second } => {
                write!(
                    f,
                    "the legs pay in {first} and {second}; a swap pays in one"
                )
            }
            SwapLegsError::SameSide { direction } => write!(
                f,
                "both legs are on the {} side; one leg must pay and the other receive",
                direction.code()
            ),
        }
    }
}

impl std::error::Error for SwapLegsError {}

/// A fixed-versus-floating swap from two compiled legs.
///
/// The constructor for a swap no template generates — an amortising or
/// accreting notional, a stepped fixed rate, a spread or gearing that changes
/// by period — built coupon by coupon and then booked as one trade: a fixed
/// leg and an IBOR leg with a nominal, rate, gearing and spread per period.
///
/// The currency and the projection index are **read off the coupons**, never
/// restated, so a leg cannot be labelled with an index it does not reset on.
/// Floating coupons on a term index make a [`VanillaSwap`]; overnight coupons
/// make an [`OvernightIndexedSwap`]. Either leg may carry
/// [`Redemption`](crate::cashflows::coupons::AnyCoupon::Redemption) coupons —
/// notional exchanges, which name no index.
///
/// The result's par rate is the one flat fixed rate that values it at zero
/// over the fixed coupons' own notionals and accruals — for a stepped leg, the
/// level rate, not a shift — the rate an amortising swap is quoted at.
///
/// # Errors
/// [`SwapLegsError`] for an empty or accumulating leg, a coupon on the wrong
/// leg, a floating leg with no index or two, legs in two currencies, or legs
/// on the same side.
pub fn swap_from_legs(
    fixed: Leg,
    floating: Leg,
    collateral: CollateralSpec,
) -> Result<AnyInstrument, SwapLegsError> {
    use crate::cashflows::coupons::AnyCoupon;
    for (leg, name) in [(&fixed, "fixed"), (&floating, "floating")] {
        if leg.coupons().is_empty() {
            return Err(SwapLegsError::EmptyLeg { leg: name });
        }
        if leg.accumulation() != crate::cashflows::legs::Accumulation::PerCoupon {
            return Err(SwapLegsError::Accumulating { leg: name });
        }
    }
    if fixed.direction() == floating.direction() {
        return Err(SwapLegsError::SameSide {
            direction: fixed.direction(),
        });
    }
    let currency = fixed.coupons()[0].currency();
    for coupon in fixed.coupons().iter().chain(floating.coupons()) {
        if coupon.currency() != currency {
            return Err(SwapLegsError::CurrencyMismatch {
                first: currency,
                second: coupon.currency(),
            });
        }
    }
    if let Some(index) = fixed
        .coupons()
        .iter()
        .chain(floating.coupons())
        .find_map(AnyCoupon::price_index)
    {
        return Err(SwapLegsError::IndexedCoupon {
            index: index.to_owned(),
        });
    }
    if let Some(index) = fixed.coupons().iter().find_map(AnyCoupon::index) {
        return Err(SwapLegsError::FloatingOnFixedLeg {
            index: index.to_owned(),
        });
    }
    // The index, and whether it is read as a term rate or an overnight strip:
    // the same name read both ways is two projections, not one.
    let mut found: Option<(&str, bool)> = None;
    for coupon in floating.coupons() {
        let read = match coupon {
            AnyCoupon::Ibor(c) => (c.index.as_str(), false),
            AnyCoupon::MultiReset(c) => (c.index.as_str(), false),
            AnyCoupon::Overnight(c) => (c.index.as_str(), true),
            AnyCoupon::Cms(c) => (c.projection.as_str(), false),
            AnyCoupon::Fixed(_) => return Err(SwapLegsError::FixedOnFloatingLeg),
            AnyCoupon::Redemption(_)
            | AnyCoupon::Cpi(_)
            | AnyCoupon::CpiRedemption(_)
            | AnyCoupon::YoyInflation(_) => continue,
            AnyCoupon::RangeAccrual(c) => {
                return Err(SwapLegsError::RangeAccrualCoupon {
                    index: c.index.clone(),
                });
            }
        };
        match found {
            Some(first) if first != read => {
                return Err(SwapLegsError::TwoIndices {
                    first: first.0.to_owned(),
                    second: read.0.to_owned(),
                });
            }
            None => found = Some(read),
            Some(_) => {}
        }
    }
    let Some((index, overnight)) = found else {
        return Err(SwapLegsError::NoFloatingCoupon);
    };
    let index = index.to_owned();
    Ok(if overnight {
        AnyInstrument::Ois(OvernightIndexedSwap::new(
            fixed, floating, currency, index, collateral,
        ))
    } else {
        AnyInstrument::Vanilla(VanillaSwap::new(
            fixed, floating, currency, index, collateral,
        ))
    })
}

/// One irs-group template's floating index, with the code to rebuild it.
struct IrsIndexEntry {
    overnight: bool,
    name: String,
    currency: String,
    tenor: Option<crate::statics::time::period::Period>,
    code: &'static str,
}

/// The irs-group templates indexed by the floating index each references,
/// built **once** per process. The registry is static, so this cannot go
/// stale; a lookup is a scan over a dozen entries comparing names, and exactly
/// one template is then constructed — the one asked for — rather than every
/// template in the group until one matches.
fn irs_index() -> &'static [IrsIndexEntry] {
    use crate::statics::templates::{AnyTemplate, registry as template_registry};
    static INDEX: std::sync::OnceLock<Vec<IrsIndexEntry>> = std::sync::OnceLock::new();
    INDEX.get_or_init(|| {
        template_registry::codes()
            .into_iter()
            .filter(|(group, _, _)| *group == "irs")
            .filter_map(|(_, _, code)| match template_registry::lookup(code)? {
                AnyTemplate::Ois(t) => Some(IrsIndexEntry {
                    overnight: true,
                    name: t.index.name.clone(),
                    currency: t.index.currency.clone(),
                    tenor: None,
                    code,
                }),
                AnyTemplate::Vanilla(t) => Some(IrsIndexEntry {
                    overnight: false,
                    name: t.float_index.name.clone(),
                    currency: t.float_index.currency.clone(),
                    tenor: Some(t.float_index.tenor),
                    code,
                }),
                _ => None,
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::{ProductBuilder, ProductFamily, ScheduleConventions};
    use crate::curves::discount::CurveError;
    use crate::statics::calendars::center;
    use crate::statics::conventions::{BusinessDayConvention, RollConvention, StubPeriodType};
    use crate::statics::time::period::{Period, PeriodUnit};
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    fn schedule() -> ScheduleConventions {
        ScheduleConventions {
            frequency: Period::new(1, PeriodUnit::Year),
            calendar: center("USNY"),
            business_day: BusinessDayConvention::ModifiedFollowing,
            roll: RollConvention::Unadjusted,
            stub: StubPeriodType::ShortInitial,
        }
    }

    #[test]
    fn swapped_dates_are_a_typed_error_naming_both() {
        let err = ProductBuilder::new(
            ProductFamily::VanillaSwap,
            "USD".parse().expect("a currency"),
            d(2031, 1, 1),
            d(2026, 1, 1),
            schedule(),
        )
        .with_index("USD-SOFR")
        .build()
        .expect_err("a descending schedule must not build");
        assert_eq!(
            err,
            CurveError::InvertedDates {
                effective: d(2031, 1, 1),
                termination: d(2026, 1, 1),
            }
        );
    }

    /// The OIS arm compounds overnights: its floating leg is made of
    /// [`OvernightCoupon`]s carrying a daily observation strip, not
    /// term fixings dated at period starts.
    #[test]
    fn the_ois_arm_builds_a_compounded_floating_leg() {
        use crate::cashflows::coupons::AnyCoupon;
        use crate::instruments::AnyInstrument;

        let built = ProductBuilder::new(
            ProductFamily::OvernightIndexedSwap,
            "USD".parse().expect("a currency"),
            d(2026, 1, 1),
            d(2028, 1, 1),
            schedule(),
        )
        .with_index("USD-SOFR")
        .with_fixed_rate(0.03)
        .build()
        .expect("well specified");
        let AnyInstrument::Ois(ois) = built else {
            panic!("the OIS family built something else");
        };
        for c in ois.floating.coupons() {
            let AnyCoupon::Overnight(oc) = c else {
                panic!("an OIS floating coupon is not overnight-compounded: {c:?}");
            };
            assert!(!oc.observations.is_empty(), "a period with no observations");
            assert_eq!(
                oc.observations.first().expect("nonempty").start,
                oc.accrual_start
            );
            assert_eq!(
                oc.observations.last().expect("nonempty").end,
                oc.accrual_end
            );
        }
    }

    /// The registry-resolved builder: conventions come from the
    /// template, the currency from the index, and the family from the index's
    /// kind; an unknown code errors listing the registered indices.
    #[test]
    fn the_index_registry_owns_the_swap_conventions() {
        use super::swap_builder_on_index;
        use crate::instruments::AnyInstrument;

        let b = swap_builder_on_index(d(2026, 1, 1), d(2031, 1, 1), "EUR-ESTR")
            .expect("a registered index");
        assert_eq!(b.currency().code(), "EUR");
        let built = b.with_fixed_rate(0.02).build().expect("well specified");
        assert!(
            matches!(built, AnyInstrument::Ois(_)),
            "an overnight index builds the overnight-compounded family"
        );

        let err = swap_builder_on_index(d(2026, 1, 1), d(2031, 1, 1), "XXX-NOPE")
            .expect_err("an unknown code must not build");
        let CurveError::UnknownIndex(detail) = err else {
            panic!("expected UnknownIndex, got {err:?}");
        };
        let (index, known) = (detail.index, detail.known);
        assert_eq!(index, "XXX-NOPE");
        assert!(known.iter().any(|c| c == "USD-SOFR"), "{known:?}");
        assert!(known.iter().any(|c| c == "EUR-ESTR"), "{known:?}");
    }

    #[test]
    fn equal_dates_are_rejected_too() {
        let err = ProductBuilder::new(
            ProductFamily::VanillaSwap,
            "USD".parse().expect("a currency"),
            d(2026, 1, 1),
            d(2026, 1, 1),
            schedule(),
        )
        .with_index("USD-SOFR")
        .build()
        .expect_err("an empty schedule must not build");
        assert!(matches!(err, CurveError::InvertedDates { .. }));
    }
}

// --- cross-currency basis calibration instruments ---------------------------------------------------

/// Why a basis ladder could not be built from a template.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CalibrationInstrumentBuildError {
    /// No template is registered under the code.
    UnknownTemplate {
        /// The code asked for.
        code: String,
    },
    /// The code names a template of another family.
    NotCrossCurrency {
        /// The code asked for.
        code: String,
        /// The family found.
        family: &'static str,
    },
    /// Tenors and quotes differ in count.
    CountMismatch {
        /// How many tenors were given.
        tenors: usize,
        /// How many quotes were given.
        quotes: usize,
    },
    /// The template builds no basis swap of the requested shape.
    Swap(CrossCurrencyError),
    /// The code names a template of a family that builds no par swap.
    NotSwap {
        /// The code asked for.
        code: String,
        /// The family found.
        family: &'static str,
    },
    /// The template's swap refused to build at one tenor, in its own words.
    Build(String),
    /// A builder was handed a template of another family: `wanted` names the
    /// family the builder reads.
    NotFamily {
        /// The code asked for.
        code: String,
        /// The family found.
        family: &'static str,
        /// The family the builder is for.
        wanted: &'static str,
    },
    /// A futures contract spelling the template cannot date: not an IMM code,
    /// a month off the template's cycle, or a window that does not run forward.
    Contract(String),
}

impl std::fmt::Display for CalibrationInstrumentBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CalibrationInstrumentBuildError::UnknownTemplate { code } => {
                write!(f, "no template is registered under {code}")
            }
            CalibrationInstrumentBuildError::NotCrossCurrency { code, family } => write!(
                f,
                "{code} is a {family} template, not a floating-floating cross-currency swap"
            ),
            CalibrationInstrumentBuildError::CountMismatch { tenors, quotes } => write!(
                f,
                "a basis ladder needs one quote per tenor: {tenors} tenors, {quotes} quotes"
            ),
            CalibrationInstrumentBuildError::Swap(e) => e.fmt(f),
            CalibrationInstrumentBuildError::NotSwap { code, family } => write!(
                f,
                "{code} is a {family} template, not a swap template; par calibration instruments are built on an OIS or vanilla swap template"
            ),
            CalibrationInstrumentBuildError::Build(message) => f.write_str(message),
            CalibrationInstrumentBuildError::NotFamily {
                code,
                family,
                wanted,
            } => write!(
                f,
                "{code} is a {family} template, not a {wanted} template; this calibration instrument is built on one"
            ),
            CalibrationInstrumentBuildError::Contract(message) => {
                write!(f, "a futures contract: {message}")
            }
        }
    }
}

impl std::error::Error for CalibrationInstrumentBuildError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Swap(error) => Some(error),
            _ => None,
        }
    }
}

impl From<CrossCurrencyError> for CalibrationInstrumentBuildError {
    fn from(e: CrossCurrencyError) -> Self {
        CalibrationInstrumentBuildError::Swap(e)
    }
}

/// The spread calibration instruments for a collateral curve, built from a basis-swap template —
/// what a recipe's [`Basis`](crate::statics::recipes::Role::Basis)
/// segment declares, given its quotes.
///
/// Each calibration instrument is the template's swap at one tenor, receiving the quoted leg at
/// `notional` with the basis `quote` on it, dated by the template's own
/// conventions: effective from `valuation` by the template's spot lag on the
/// quoted leg's calendar, termination by advancing the tenor on that calendar
/// under the leg's business-day convention and end-of-month flag; the pillar
/// is the swap's final payment date, as for an OIS calibration instrument. `fx_rate` is units of
/// the other leg's currency per one unit of the quoted leg's, as
/// [`CrossCurrencySwap::from_template`] takes it. The result feeds
/// [`calibrate_cross_currency_on`](crate::calibration::calibrate_cross_currency_on)
/// directly.
///
/// # Errors
/// [`CalibrationInstrumentBuildError`] for an unknown or non-cross-currency template, a tenor and
/// quote count mismatch, or a shape the template does not build.
///
/// # Panics
/// If the template's swap has no paying leg, which a registered template's
/// never does.
pub fn cross_currency_calibration_instruments<'a>(
    template: impl XccyTemplateArg<'a>,
    valuation: Date,
    tenors: &[Period],
    quotes: &[f64],
    notional: f64,
    fx_rate: f64,
) -> Result<Vec<CalibrationInstrument>, CalibrationInstrumentBuildError> {
    if tenors.len() != quotes.len() {
        return Err(CalibrationInstrumentBuildError::CountMismatch {
            tenors: tenors.len(),
            quotes: quotes.len(),
        });
    }
    let template = template.resolve()?;
    cross_currency_calibration_instruments_resolved(
        &template, valuation, tenors, quotes, notional, fx_rate,
    )
}

/// A cross-currency template as [`cross_currency_calibration_instruments`] takes it: a registry
/// code, or a template value, registered or customised.
pub trait XccyTemplateArg<'a> {
    /// The template the code names, or the value itself.
    ///
    /// # Errors
    /// [`CalibrationInstrumentBuildError::UnknownTemplate`] for a code the registry lacks, and
    /// [`CalibrationInstrumentBuildError::NotCrossCurrency`] for one naming another family.
    fn resolve(
        self,
    ) -> Result<
        std::borrow::Cow<'a, crate::statics::templates::xccy::XccySwapTemplate>,
        CalibrationInstrumentBuildError,
    >;
}

impl<'a> XccyTemplateArg<'a> for &'a str {
    fn resolve(
        self,
    ) -> Result<
        std::borrow::Cow<'a, crate::statics::templates::xccy::XccySwapTemplate>,
        CalibrationInstrumentBuildError,
    > {
        use crate::statics::templates::registry;
        match registry::lookup(self) {
            Some(AnyTemplate::Xccy(t)) => Ok(std::borrow::Cow::Owned(t)),
            Some(_) => Err(CalibrationInstrumentBuildError::NotCrossCurrency {
                code: self.to_owned(),
                family: registry::quote_family(self).unwrap_or("another"),
            }),
            None => Err(CalibrationInstrumentBuildError::UnknownTemplate {
                code: self.to_owned(),
            }),
        }
    }
}

impl<'a> XccyTemplateArg<'a> for &'a String {
    fn resolve(
        self,
    ) -> Result<
        std::borrow::Cow<'a, crate::statics::templates::xccy::XccySwapTemplate>,
        CalibrationInstrumentBuildError,
    > {
        XccyTemplateArg::resolve(self.as_str())
    }
}

impl<'a> XccyTemplateArg<'a> for &'a crate::statics::templates::xccy::XccySwapTemplate {
    fn resolve(
        self,
    ) -> Result<
        std::borrow::Cow<'a, crate::statics::templates::xccy::XccySwapTemplate>,
        CalibrationInstrumentBuildError,
    > {
        Ok(std::borrow::Cow::Borrowed(self))
    }
}

/// The registered index code a swap template's floating leg projects on, or
/// `None` for a template that is not a swap.
///
/// An OIS template carries its index by name and currency; the registry is
/// searched for the overnight index that matches. A vanilla template carries
/// the index itself.
#[must_use]
pub fn swap_index_code(template: &AnyTemplate) -> Option<String> {
    use crate::statics::indices::{AnyIndex, registry as index_registry};
    match template {
        AnyTemplate::Ois(t) => index_registry::index_codes()
            .into_iter()
            .map(|(_, _, code)| code)
            .find(|code| {
                matches!(
                    index_registry::lookup(code),
                    Some(AnyIndex::Overnight(i))
                        if i.name == t.index.name && i.currency == t.index.currency
                )
            })
            .map(ToOwned::to_owned),
        AnyTemplate::Vanilla(t) => Some(t.float_index.code()),
        _ => None,
    }
}

/// The par calibration instruments of a single-currency swap ladder, built from a swap template
/// — the sibling of [`cross_currency_calibration_instruments`] for the commonest curve there is.
///
/// Each calibration instrument is the template's swap from its spot date to `tenor`, at the
/// quoted fixed rate on `notional`, dated by the template's own conventions
/// as [`swap_builder_on_tenor`] dates it; the pillar is the swap's final
/// payment date, as for a cross-currency calibration instrument, because an overnight swap's
/// last cashflow pays after its termination and that payment is the node the
/// quote determines. The calibration instruments come back in pillar order whatever order the
/// tenors were given in, so a mapping of quotes needs no ordering of its own.
/// The result feeds [`calibrate_on`](crate::calibration::calibrate_on) directly.
///
/// # Errors
/// [`CalibrationInstrumentBuildError`] for an unknown code, a template that is not a swap
/// template, a tenor and quote count mismatch, or a swap the template refuses
/// to build.
pub fn par_calibration_instruments<'a>(
    template: impl SwapTemplateArg<'a>,
    valuation: Date,
    tenors: &[Period],
    quotes: &[f64],
    notional: f64,
) -> Result<Vec<CalibrationInstrument>, CalibrationInstrumentBuildError> {
    let (code, template) = template.resolve()?;
    par_calibration_instruments_resolved(code, &template, valuation, tenors, quotes, notional)
}

/// A swap template as [`par_calibration_instruments`] takes it: a registry code, or a
/// `(code, &template)` value, registered or customised, `code` the name a
/// refusal calls it by.
pub trait SwapTemplateArg<'a> {
    /// The template's name and value.
    ///
    /// # Errors
    /// [`CalibrationInstrumentBuildError::UnknownTemplate`] for a code the registry lacks.
    fn resolve(
        self,
    ) -> Result<(&'a str, std::borrow::Cow<'a, AnyTemplate>), CalibrationInstrumentBuildError>;
}

impl<'a> SwapTemplateArg<'a> for &'a str {
    fn resolve(
        self,
    ) -> Result<(&'a str, std::borrow::Cow<'a, AnyTemplate>), CalibrationInstrumentBuildError> {
        let template = crate::statics::templates::registry::lookup(self).ok_or_else(|| {
            CalibrationInstrumentBuildError::UnknownTemplate {
                code: self.to_owned(),
            }
        })?;
        Ok((self, std::borrow::Cow::Owned(template)))
    }
}

impl<'a> SwapTemplateArg<'a> for &'a String {
    fn resolve(
        self,
    ) -> Result<(&'a str, std::borrow::Cow<'a, AnyTemplate>), CalibrationInstrumentBuildError> {
        SwapTemplateArg::resolve(self.as_str())
    }
}

impl<'a> SwapTemplateArg<'a> for (&'a String, &'a AnyTemplate) {
    fn resolve(
        self,
    ) -> Result<(&'a str, std::borrow::Cow<'a, AnyTemplate>), CalibrationInstrumentBuildError> {
        SwapTemplateArg::resolve((self.0.as_str(), self.1))
    }
}

impl<'a> SwapTemplateArg<'a> for (&'a str, &'a AnyTemplate) {
    fn resolve(
        self,
    ) -> Result<(&'a str, std::borrow::Cow<'a, AnyTemplate>), CalibrationInstrumentBuildError> {
        Ok((self.0, std::borrow::Cow::Borrowed(self.1)))
    }
}

/// [`par_calibration_instruments`] once its template is resolved.
///
/// # Panics
/// If a swap built on the template has no final payment date, which a swap
/// never lacks.
fn par_calibration_instruments_resolved(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    tenors: &[Period],
    quotes: &[f64],
    notional: f64,
) -> Result<Vec<CalibrationInstrument>, CalibrationInstrumentBuildError> {
    if tenors.len() != quotes.len() {
        return Err(CalibrationInstrumentBuildError::CountMismatch {
            tenors: tenors.len(),
            quotes: quotes.len(),
        });
    }
    let index =
        swap_index_code(template).ok_or_else(|| CalibrationInstrumentBuildError::NotSwap {
            code: code.to_owned(),
            family: template.family(),
        })?;
    let mut calibration_instruments = tenors
        .iter()
        .zip(quotes)
        .map(|(tenor, quote)| {
            let forward = ForwardTenor {
                forward_start: None,
                tenor: *tenor,
            };
            let instrument = swap_builder_on_tenor(valuation, forward, template, &index)
                .map_err(|e| CalibrationInstrumentBuildError::Build(e.to_string()))?
                .with_notional(notional)
                .with_fixed_rate(*quote)
                .build()
                .map_err(|e| CalibrationInstrumentBuildError::Build(e.to_string()))?;
            let pillar = instrument
                .final_payment_date()
                .expect("a swap has a final payment");
            Ok(CalibrationInstrument::par(pillar, instrument, *quote).with_tenor(*tenor))
        })
        .collect::<Result<Vec<_>, CalibrationInstrumentBuildError>>()?;
    calibration_instruments.sort_by_key(|r| r.pillar);
    Ok(calibration_instruments)
}

/// [`cross_currency_calibration_instruments`] once its template is resolved.
///
/// Each swap starts at the template's spot date on its quoted leg's calendar,
/// runs to that date advanced by its tenor, carries its quoted basis on the
/// quoted leg, and is noded at its final payment.
///
/// # Errors
/// [`CalibrationInstrumentBuildError`] for a count mismatch or a template the swap refuses.
///
/// # Panics
/// If a swap built on the template has no paying leg, which a cross-currency
/// swap always has.
fn cross_currency_calibration_instruments_resolved(
    template: &crate::statics::templates::xccy::XccySwapTemplate,
    valuation: Date,
    tenors: &[Period],
    quotes: &[f64],
    notional: f64,
    fx_rate: f64,
) -> Result<Vec<CalibrationInstrument>, CalibrationInstrumentBuildError> {
    use crate::statics::templates::spot_effective_date;
    use crate::statics::templates::xccy::XccyLegSide;
    if tenors.len() != quotes.len() {
        return Err(CalibrationInstrumentBuildError::CountMismatch {
            tenors: tenors.len(),
            quotes: quotes.len(),
        });
    }
    let quoted = match template.quoted_spread_leg {
        XccyLegSide::Leg1 => &template.leg1,
        XccyLegSide::Leg2 => &template.leg2,
    };
    let effective = spot_effective_date(
        &quoted.calendar,
        valuation,
        template.spot_lag,
        quoted.business_day_convention,
    );
    tenors
        .iter()
        .zip(quotes)
        .map(|(tenor, quote)| {
            // The termination is the spot date plus the tenor, UNADJUSTED: the
            // schedule seeds its end-of-month roll from it and adjusts it by the
            // leg's own convention. Two readings are wrong. `Calendar::advance`
            // with the end-of-month flag is the money-market end/end rule,
            // which lands a month-end swap on the target month's last business
            // day (Friday 28 April 2028) whatever the convention. And an
            // already-rolled date (Tuesday 2 May under Following) is not a
            // month-end anchor, so the schedule rolls every boundary on the
            // 2nd and opens with a two-day stub. From 30 April the schedule
            // runs on month ends and rolls its last date to 2 May. Under Modified Following both readings coincide.
            let termination = quoted.calendar.advance(
                effective,
                *tenor,
                crate::statics::conventions::BusinessDayConvention::Unadjusted,
                false,
            );
            let swap = CrossCurrencySwap::from_template(
                template,
                effective,
                termination,
                notional,
                fx_rate,
                *quote,
            )?;
            let instrument = AnyInstrument::CrossCurrency(Box::new(swap));
            let pillar = instrument
                .final_payment_date()
                .expect("a cross-currency swap has two paying legs");
            // A fixed quoted leg quotes a rate, a floating one a spread; the
            // calibration instrument declares which, and the solve verifies it.
            let calibration_instrument = if matches!(
                quoted.kind,
                crate::statics::templates::xccy::XccyLegKind::Fixed
            ) {
                CalibrationInstrument::par(pillar, instrument, *quote)
            } else {
                CalibrationInstrument::spread(pillar, instrument, *quote)
            };
            Ok(calibration_instrument.with_tenor(*tenor))
        })
        .collect()
}

// --- pillar calibration instruments from their templates -----------------------------------------
//
// A helper is a calibration instrument: a real instrument, dated the way its template dates it,
// with its quote declared. These are the template-dated builders for the
// pillar kinds the recipe layer names — the deposit, the FRA, the listed
// future and the tenor basis swap — beside `par_calibration_instruments` for swaps,
// `cross_currency_calibration_instruments` for a collateral ladder and `bond_calibration_instrument` for a
// priced bond.

/// Which listed contract a futures calibration instrument is quoted on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FutureContract {
    /// The contract delivering in `year`-`month`, its reference window read
    /// off the template's rule (IMM quarter or calendar month).
    Month {
        /// The delivery year.
        year: i32,
        /// The delivery month, 1 to 12.
        month: u32,
    },
    /// An explicit reference window, for a contract the template's rule does
    /// not describe.
    Window {
        /// The accrual start.
        start: Date,
        /// The accrual end, strictly after the start.
        end: Date,
    },
}

impl FutureContract {
    /// A contract from its IMM code — the month letters and two-digit year a
    /// quote sheet prints, `DEC26` — or a `YYYY-MM` spelling.
    ///
    /// # Errors
    /// [`CalibrationInstrumentBuildError::Contract`] naming the spelling.
    pub fn parse(code: &str) -> Result<Self, CalibrationInstrumentBuildError> {
        use crate::statics::imm::{ImmCycle, imm_code_to_dates};
        let trimmed = code.trim();
        if let Some((year, month)) = trimmed.split_once('-')
            && let (Ok(year), Ok(month)) = (year.parse::<i32>(), month.parse::<u32>())
            && (1..=12).contains(&month)
        {
            return Ok(FutureContract::Month { year, month });
        }
        let (coded, _) = imm_code_to_dates(&trimmed.to_ascii_uppercase(), ImmCycle::Monthly)
            .map_err(|_| {
                CalibrationInstrumentBuildError::Contract(format!(
                    "{code} is neither an IMM code such as DEC26 nor a YYYY-MM month"
                ))
            })?;
        Ok(FutureContract::Month {
            year: coded.year().into(),
            month: coded.month().unsigned_abs().into(),
        })
    }

    /// The spelling a ladder labels this contract by: its IMM code for a
    /// delivery month (`DEC26`), the window's dates otherwise.
    #[must_use]
    pub fn label(&self) -> String {
        use crate::statics::imm::{ImmCycle, imm_code_of, next_imm_date};
        match self {
            FutureContract::Month { year, month } => crate::dates::from_ymd(*year, *month, 1)
                .and_then(|first| first.yesterday().ok())
                .map(|eve| next_imm_date(eve, ImmCycle::Monthly))
                .filter(|wednesday| u32::from(wednesday.month().unsigned_abs()) == *month)
                .and_then(imm_code_of)
                .unwrap_or_else(|| format!("{year}-{month:02}")),
            FutureContract::Window { start, end } => format!("{start}..{end}"),
        }
    }
}

/// One end of a window locator: a date, or a quarterly IMM contract code
/// standing for its third Wednesday.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum WindowEnd {
    /// A calendar date.
    Date(#[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))] Date),
    /// A quarterly IMM code such as `SEP27`: the third Wednesday of that month.
    Contract(String),
}

impl WindowEnd {
    /// The date this end stands for.
    ///
    /// # Errors
    /// [`CalibrationInstrumentBuildError::Contract`] for a code naming no quarterly IMM month.
    pub fn date(&self) -> Result<Date, CalibrationInstrumentBuildError> {
        use crate::statics::imm::{ImmCycle, imm_code_to_dates};
        match self {
            WindowEnd::Date(d) => Ok(*d),
            WindowEnd::Contract(code) => imm_code_to_dates(code, ImmCycle::Quarterly)
                .map(|(third_wednesday, _)| third_wednesday)
                .map_err(|_| {
                    CalibrationInstrumentBuildError::Contract(format!(
                        "{code} is not a quarterly IMM code such as SEP27"
                    ))
                }),
        }
    }
}

/// Where a quote sits on its curve, in the spellings a quote sheet uses: a
/// tenor (`4Y`), a date (`2027-03-18`), a contract code (`SEP27`), or a window
/// of two dates or two codes (`2026-10-29 - 2026-12-10`, `SEP27 - DEC27`, also
/// spelled with `..`). The sheet binder and the helpers dispatch on its shape.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Locator {
    /// A tenor from the template's start.
    Tenor(Period),
    /// An exact date.
    Date(#[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))] Date),
    /// A futures contract code or `YYYY-MM` month.
    Contract(String),
    /// A window from one end to the other.
    Window(WindowEnd, WindowEnd),
}

impl Locator {
    /// Parses a sheet spelling.
    ///
    /// # Errors
    /// [`CalibrationInstrumentBuildError::Contract`] when the spelling is none of the four shapes.
    pub fn parse(spelling: &str) -> Result<Self, CalibrationInstrumentBuildError> {
        let trimmed = spelling.trim();
        let halves = trimmed
            .split_once(" - ")
            .or_else(|| trimmed.split_once(".."));
        if let Some((a, b)) = halves {
            return Ok(Locator::Window(Self::window_end(a)?, Self::window_end(b)?));
        }
        if let Ok(date) = trimmed.parse::<Date>() {
            return Ok(Locator::Date(date));
        }
        if let Ok(tenor) = trimmed.parse::<Period>() {
            return Ok(Locator::Tenor(tenor));
        }
        if FutureContract::parse(trimmed).is_ok() {
            return Ok(Locator::Contract(trimmed.to_ascii_uppercase()));
        }
        Err(CalibrationInstrumentBuildError::Contract(format!(
            "{spelling} is not a tenor, a date, a contract code, or a window such as \
             2026-10-29 - 2026-12-10 or SEP27 - DEC27"
        )))
    }

    fn window_end(spelling: &str) -> Result<WindowEnd, CalibrationInstrumentBuildError> {
        let trimmed = spelling.trim();
        if let Ok(date) = trimmed.parse::<Date>() {
            return Ok(WindowEnd::Date(date));
        }
        let code = trimmed.to_ascii_uppercase();
        WindowEnd::Contract(code)
            .date()
            .map(|_| WindowEnd::Contract(trimmed.to_ascii_uppercase()))
    }

    /// The shape's name, for a refusal.
    #[must_use]
    pub fn shape(&self) -> &'static str {
        match self {
            Locator::Tenor(_) => "tenor",
            Locator::Date(_) => "date",
            Locator::Contract(_) => "contract code",
            Locator::Window(..) => "window",
        }
    }
}

impl std::fmt::Display for Locator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Locator::Tenor(t) => write!(f, "{t}"),
            Locator::Date(d) => write!(f, "{d}"),
            Locator::Contract(c) => write!(f, "{c}"),
            Locator::Window(a, b) => {
                let end = |e: &WindowEnd| match e {
                    WindowEnd::Date(d) => d.to_string(),
                    WindowEnd::Contract(c) => c.clone(),
                };
                write!(f, "{}..{}", end(a), end(b))
            }
        }
    }
}

fn not_family(
    template: &AnyTemplate,
    code: &str,
    wanted: &'static str,
) -> CalibrationInstrumentBuildError {
    CalibrationInstrumentBuildError::NotFamily {
        code: code.to_owned(),
        family: template.family(),
        wanted,
    }
}

/// The par calibration instrument of a money-market deposit on a deposit template value: lent
/// on `valuation`, maturing `tenor` on under the template's calendar and
/// convention, on the template's day count, quoted at `rate`. Noded at the
/// maturity, which is where a deposit pays, and labelled by its tenor.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family.
pub fn deposit_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    tenor: Period,
    rate: f64,
    notional: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    let AnyTemplate::Deposit(t) = template else {
        return Err(not_family(template, code, "deposit"));
    };
    // A day tenor walks business days (a `1D` deposit on Friday 30 October
    // 2026 matures on Monday 2 November, not back on the Friday).
    let maturity = crate::statics::templates::advance_tenor(
        &t.calendar,
        valuation,
        tenor,
        t.business_day_convention,
    );
    let currency: Currency = t.currency.parse().map_err(|_| {
        CalibrationInstrumentBuildError::Build(format!("{code}: {} is not a currency", t.currency))
    })?;
    let deposit = MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        currency,
        valuation,
        maturity,
        t.day_count,
        notional,
        rate,
    );
    Ok(CalibrationInstrument::par(
        maturity,
        AnyInstrument::MoneyMarket(Box::new(deposit)),
        rate,
    )
    .with_tenor(tenor))
}

/// The par calibration instrument of a forward-rate agreement on a FRA template value: the
/// accrual starts `start` after the index's spot date and runs one index
/// period, fixing on the index's lag, quoted at `rate`. Noded at the accrual
/// end and labelled `<start>x<end>` in months (`3x6`) where both are whole
/// months, else by its start tenor.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family.
pub fn fra_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    start: Period,
    rate: f64,
    notional: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    let AnyTemplate::Fra(t) = template else {
        return Err(not_family(template, code, "FRA"));
    };
    let fra = ForwardRateAgreement::from_template(t, valuation, Some(start), notional, rate);
    let pillar = fra.accrual_end;
    let label = match (start.unit, t.index_period().unit) {
        (PeriodUnit::Month, PeriodUnit::Month) => format!(
            "{}x{}",
            start.multiplier,
            start.multiplier + t.index_period().multiplier
        ),
        _ => start.to_string(),
    };
    Ok(CalibrationInstrument::par(pillar, AnyInstrument::Fra(fra), rate).with_label(label))
}

/// The par calibration instrument of a listed rate future on a future template value, quoted at
/// its **price** (`95.90`): the calibration instrument's quote is the futures rate
/// `(100 − price)/100`, so the ladder's residual is rate-scaled like its
/// neighbours, and the instrument carries `convexity` as its adjustment — the
/// curve fits the futures rate less the adjustment. Zero is a statement that
/// future and forward coincide, not a neutral default. Noded at the contract's
/// accrual end and labelled by the contract.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family;
/// [`CalibrationInstrumentBuildError::Contract`] for a month off the template's cycle or a
/// window that does not run forward.
pub fn future_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    contract: FutureContract,
    price: f64,
    convexity: f64,
    contracts: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    let AnyTemplate::Future(t) = template else {
        return Err(not_family(template, code, "rate future"));
    };
    let future = match contract {
        FutureContract::Month { year, month } => {
            RateFuture::for_contract(t, year, month, contracts, price)
                .map_err(|e| CalibrationInstrumentBuildError::Contract(e.to_string()))?
        }
        FutureContract::Window { start, end } => {
            if end <= start {
                return Err(CalibrationInstrumentBuildError::Contract(format!(
                    "the window {start}..{end} does not run forward"
                )));
            }
            RateFuture::between(t, start, end, contracts, price)
        }
    }
    .with_convexity_adjustment(convexity);
    let pillar = future.accrual_end;
    let rate = (100.0 - price) / 100.0;
    Ok(
        CalibrationInstrument::par(pillar, AnyInstrument::RateFuture(future), rate)
            .with_label(contract.label()),
    )
}

/// How an FX-swap pillar is quoted: the far outright, or forward points over
/// the spot, both in the pair's quoting units (collateral per one foreign).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum FxSwapQuote {
    /// The far leg's outright.
    Outright(f64),
    /// The far outright less the spot.
    Points(f64),
}

impl FxSwapQuote {
    /// The outright this quote spells at `spot`.
    #[must_use]
    pub fn outright(self, spot: f64) -> f64 {
        match self {
            FxSwapQuote::Outright(f) => f,
            FxSwapQuote::Points(p) => spot + p,
        }
    }
}

/// An FX calibration instrument's outright, refused where it cannot be one: not finite and
/// positive; more than three times spot or under a third of it — forward
/// points, or a quote in other units; or more than 10% from spot and nearer
/// `1/spot` than spot — the pair quoted the other way round. A curve solved
/// on either is nonsense, and both are unmistakable against spot, so the calibration instrument
/// is refused before anything is solved.
fn check_outright(
    code: &str,
    tenor: Period,
    outright: f64,
    spot: f64,
) -> Result<(), CalibrationInstrumentBuildError> {
    let refuse = |what: &str| {
        Err(CalibrationInstrumentBuildError::Build(format!(
            "{code} {tenor}: the outright {outright} at spot {spot} {what}"
        )))
    };
    if !(outright.is_finite() && outright > 0.0) {
        return refuse("is not a rate");
    }
    let away = (outright / spot).ln().abs();
    if away > 3.0_f64.ln() {
        return refuse("is not an outright — forward points, or another unit?");
    }
    if away > 1.1_f64.ln() && (outright * spot).ln().abs() < away {
        return refuse("is nearer 1/spot than spot — the pair quoted the other way round?");
    }
    Ok(())
}

/// The par calibration instrument of an FX swap on an FX-swap template value: the near leg on
/// the valuation date at `spot` — where both discount factors are one, so the
/// near exchange is worth exactly zero whatever the two curves — and the far
/// leg on `tenor` advanced from the pair's spot date (the pair's spot lag in
/// business days on the template's calendar: two, or one for USD/TRY) under
/// its convention, at the quoted outright. The
/// foreign leg's collateral is the foreign currency under the template's
/// collateral currency, so the calibration instrument solves `discount(<foreign>-CSA-<coll>)`;
/// its quote is the outright, which the swap's fair far rate verifies, and
/// its residual is covered interest parity on the far date anchored at the
/// valuation date — `FxImplied`'s reading from the same spot and outrights.
///
/// helixio's stored spot is the valuation-date rate (the pricer discounts a
/// spot-settled leg as a two-day forward), which is why the near leg is dated
/// today; a desk's spot-settled points differ from this by the two-day stub.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family;
/// [`CalibrationInstrumentBuildError::Build`] for a currency the template names that is not
/// one, or a swap the pair refuses.
pub fn fx_swap_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    tenor: Period,
    quote: FxSwapQuote,
    notional: f64,
    spot: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    use crate::instruments::fx::{FxForward, FxSwap};
    let AnyTemplate::FxSwap(t) = template else {
        return Err(not_family(template, code, "FX swap"));
    };
    let currency_of = |name: &str| -> Result<Currency, CalibrationInstrumentBuildError> {
        name.parse().map_err(|_| {
            CalibrationInstrumentBuildError::Build(format!("{code}: {name} is not a currency"))
        })
    };
    let foreign = currency_of(&t.foreign_ccy)?;
    let collateral = currency_of(&t.collateral_ccy)?;
    let spot_lag = crate::statics::indices::FxIndex::spot_lag_days(foreign, collateral);
    // The spot lag walks business days: T+2 from a Friday is the Tuesday.
    let spot_date = crate::statics::templates::advance_tenor(
        &t.calendar,
        valuation,
        Period::new(i32::from(spot_lag), PeriodUnit::Day),
        t.business_day_convention,
    );
    let far_date = t
        .calendar
        .advance(spot_date, tenor, t.business_day_convention, false);
    let outright = quote.outright(spot);
    check_outright(code, tenor, outright, spot)?;
    let csa = CollateralSpec::under_csa(foreign, collateral);
    let near = FxForward::new(foreign, collateral, notional, spot, valuation)
        .with_collateral(csa.clone(), CollateralSpec::Currency(collateral));
    let far = FxForward::new(foreign, collateral, -notional, outright, far_date)
        .with_collateral(csa, CollateralSpec::Currency(collateral));
    let swap = FxSwap::new(near, far)
        .map_err(|e| CalibrationInstrumentBuildError::Build(e.to_string()))?;
    Ok(
        CalibrationInstrument::par(far_date, AnyInstrument::FxSwap(swap), outright)
            .with_tenor(tenor),
    )
}

/// The par calibration instrument of an NDF on an NDF template value: an FX swap whose far leg
/// is the cash-settled forward [`AnyTemplate::ndf`] drafts at the quoted
/// outright — spot, value and fixing dates from the template's own calendars
/// and lag — turned to quote the reference currency as base, and whose near
/// leg is the physical opposite on the valuation date at `spot`, where both
/// discount factors are one, as [`fx_swap_calibration_instrument`]'s is. The calibration instrument's quote is
/// the swap's own far rate, settlement units per reference unit: the
/// reciprocal of the sheet's outright. The reference currency's leg discounts under the
/// settlement currency's collateral, so the calibration instrument solves
/// `discount(<ref>-CSA-<settle>)`: the NDF-implied curve. Before its fixing a
/// cash-settled forward values as the physical one, so the residual is
/// covered interest parity at the value date, and the swap's fair far rate
/// verifies the quote. Quoted, as the template is, in reference units per
/// settlement unit (KRW per USD).
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family;
/// [`CalibrationInstrumentBuildError::Build`] where the NDF does not draft or the swap is
/// refused.
pub fn ndf_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    tenor: Period,
    quote: FxSwapQuote,
    notional: f64,
    spot: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    use crate::instruments::fx::{FxForward, FxSwap};
    let AnyTemplate::Ndf(t) = template else {
        return Err(not_family(template, code, "NDF"));
    };
    let outright = quote.outright(spot);
    check_outright(code, tenor, outright, spot)?;
    let settle = CollateralSpec::Currency(t.settlement_ccy);
    let csa = CollateralSpec::under_csa(t.reference_ccy, t.settlement_ccy);
    // Quoted reference-currency first, as an FX-swap calibration instrument's foreign leg is:
    // the reference leg is the base, so the curve under solve is the swap's
    // foreign discount. The far leg keeps the NDF's cash settlement, its key
    // read inverted for the turned pair.
    let far = template
        .ndf(valuation, tenor, notional, outright, false)
        .map_err(|e| CalibrationInstrumentBuildError::Build(format!("{code}: {e}")))?
        .with_collateral(settle, csa)
        .reoriented();
    let near = FxForward::new(
        t.reference_ccy,
        t.settlement_ccy,
        -far.base_amount,
        1.0 / spot,
        valuation,
    )
    .with_collateral(far.base_collateral.clone(), far.quote_collateral.clone());
    let value_date = far.value_date;
    let swap = FxSwap::new(near, far)
        .map_err(|e| CalibrationInstrumentBuildError::Build(e.to_string()))?;
    // The swap verifies its far rate in its own terms, settlement units per
    // reference unit; the sheet quotes the reciprocal.
    Ok(
        CalibrationInstrument::par(value_date, AnyInstrument::FxSwap(swap), 1.0 / outright)
            .with_tenor(tenor),
    )
}

/// The par calibration instrument of an NDS on an NDS template value: the swap
/// [`AnyTemplate::nds`] drafts at `par_rate`, receiving fixed, noded at its
/// last payment. It discounts in the settlement currency and reads the local
/// currency's curve under that collateral for its conversions, so it solves
/// `discount(<ref>-CSA-<settle>)` past the forward market's reach, against
/// the floating index's projection the market already holds.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family;
/// [`CalibrationInstrumentBuildError::Build`] where the swap does not draft.
pub fn nds_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    tenor: Period,
    par_rate: f64,
    notional: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    let AnyTemplate::Nds(_) = template else {
        return Err(not_family(template, code, "NDS"));
    };
    let swap = template
        .nds(valuation, tenor, notional, par_rate, false)
        .map_err(|e| CalibrationInstrumentBuildError::Build(format!("{code}: {e}")))?;
    let pillar = swap.final_payment_date().ok_or_else(|| {
        CalibrationInstrumentBuildError::Build(format!("{code}: the swap pays nothing"))
    })?;
    Ok(CalibrationInstrument::par(pillar, swap, par_rate).with_tenor(tenor))
}

/// Why a non-deliverable forward could not be drafted from a template.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum NdfError {
    /// The template is of another family.
    NotNdf {
        /// The family found.
        family: &'static str,
    },
    /// The tenor puts the fixing on or before the trade date.
    FixingNotAfterTrade {
        /// The template drafted from.
        code: String,
        /// The trade date.
        trade_date: Date,
        /// The fixing date the tenor gives.
        fixing_date: Date,
    },
    /// The forward itself refused to build.
    Fx(crate::instruments::fx::FxError),
    /// A cross row's two keys make no cross.
    Fixing(crate::marketdata::fixings::FixingSourceError),
}

/// The fixing an NDF row settles on: the pair's canonical key, settlement
/// currency first (`FX-USDKRW`, `FX-EURXOF`); on a cross-currency row, the
/// cross of the reference currency's key against USD and the settlement
/// currency's (`FX-USDKRW` × `FX-EURUSD`).
///
/// # Errors
/// [`FixingSourceError`](crate::marketdata::fixings::FixingSourceError) where
/// a cross row's keys do not both name USD.
pub(crate) fn ndf_fixing_source(
    t: &crate::statics::templates::ndf::NdfTemplate,
) -> Result<crate::marketdata::fixings::FixingSource, crate::marketdata::fixings::FixingSourceError>
{
    use crate::marketdata::fixings::FixingSource;
    use crate::statics::indices::FxIndex;
    if !t.crosses_usd {
        return Ok(FxIndex::canonical_name(&t.settlement_ccy, &t.reference_ccy).into());
    }
    FixingSource::cross(
        FixingSource::usd_key(t.reference_ccy.code()),
        FixingSource::usd_key(t.settlement_ccy.code()),
    )
}

impl std::fmt::Display for NdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NdfError::NotNdf { family } => write!(
                f,
                "a {family} template drafts no NDF; draft one from a template of the NDF \
                 family"
            ),
            NdfError::FixingNotAfterTrade {
                code,
                trade_date,
                fixing_date,
            } => write!(
                f,
                "{code}: the tenor fixes on {fixing_date}, not after the trade date \
                 {trade_date}"
            ),
            NdfError::Fx(e) => write!(f, "{e}"),
            NdfError::Fixing(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for NdfError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Fx(error) => Some(error),
            Self::Fixing(error) => Some(error),
            _ => None,
        }
    }
}

impl AnyTemplate {
    /// A non-deliverable forward drafted from this NDF template: `notional`
    /// of the settlement currency bought (sold when `short`) against the
    /// reference currency at `forward_rate`, for a `tenor` forward traded on
    /// `trade_date`.
    ///
    /// Spot is the template's spot lag in business days of the joint
    /// (valuation and settlement) calendar, the value date spot plus the tenor
    /// rolled by the template's convention and end-of-month rule, and the
    /// fixing date the template's fixing date for that value date. The forward
    /// is cash-settled in the settlement currency on the pair's canonical FX
    /// key, settlement currency as base (`FX-USDKRW`), so the stored fixing is
    /// reference per settlement as every Annex A rate quotes.
    ///
    /// # Errors
    ///
    /// [`NdfError::NotNdf`] for a template of another family, naming it;
    /// [`NdfError::FixingNotAfterTrade`] when the fixing would fall on or
    /// before the trade date.
    pub fn ndf(
        &self,
        trade_date: Date,
        tenor: Period,
        notional: f64,
        forward_rate: f64,
        short: bool,
    ) -> Result<crate::instruments::fx::FxForward, NdfError> {
        use crate::instruments::fx::FxForward;
        let AnyTemplate::Ndf(t) = self else {
            return Err(NdfError::NotNdf {
                family: self.family(),
            });
        };
        let value_date = t.settlement_date(trade_date, tenor);
        let fixing_date = t.fixing_date(value_date);
        if fixing_date <= trade_date {
            return Err(NdfError::FixingNotAfterTrade {
                code: t.name.clone(),
                trade_date,
                fixing_date,
            });
        }
        let base_amount = if short { -notional } else { notional };
        FxForward::new(
            t.settlement_ccy,
            t.reference_ccy,
            base_amount,
            forward_rate,
            value_date,
        )
        .cash_settled(
            ndf_fixing_source(t).map_err(NdfError::Fixing)?,
            fixing_date,
            t.settlement_ccy,
        )
        .map_err(NdfError::Fx)
    }
}

/// What an NDS row settles in, the fixing it converts at, and the local swap
/// a `tenor` trade draws on: the source's own, or — under a settlement
/// override — the cross through USD into it, the swap paying on its
/// settlement centre's days too.
fn nds_settlement(
    t: &crate::statics::templates::nds::NdsTemplate,
    tenor: Period,
) -> Result<
    (
        Currency,
        crate::marketdata::fixings::FixingSource,
        AnyTemplate,
    ),
    NdsError,
> {
    let terms = t.fx_terms();
    let reference = t.reference_ccy();
    Ok(match &t.settlement_override {
        None => (terms.settlement, t.fx_index().into(), t.swap_for(tenor)),
        Some(code) => {
            let no_cross = || NdsError::NoUsdCross {
                currency: code.clone(),
            };
            let settlement: Currency = code.parse().map_err(|_| no_cross())?;
            if settlement == reference {
                return Err(NdsError::SettlesInItsOwnCurrency {
                    currency: code.clone(),
                });
            }
            let centre = settlement.settlement_center().ok_or_else(no_cross)?;
            let source = if settlement == terms.settlement {
                crate::marketdata::fixings::FixingSource::from(t.fx_index())
            } else if terms.settlement.code() == "USD" {
                crate::marketdata::fixings::FixingSource::cross(
                    crate::marketdata::fixings::FixingSource::usd_key(reference.code()),
                    crate::marketdata::fixings::FixingSource::usd_key(settlement.code()),
                )
                .map_err(|_| no_cross())?
            } else {
                return Err(no_cross());
            };
            // Payments fall on days the settlement currency settles too.
            let settles = |calendar: &std::sync::Arc<dyn crate::statics::calendars::Calendar>| {
                std::sync::Arc::new(crate::statics::calendars::JointCalendar::new(
                    vec![
                        std::sync::Arc::clone(calendar),
                        crate::statics::calendars::center(centre.code()),
                    ],
                    crate::statics::calendars::JointCalendarRule::JoinHolidays,
                )) as std::sync::Arc<dyn crate::statics::calendars::Calendar>
            };
            let inner = match t.swap_for(tenor) {
                AnyTemplate::Ois(o) => {
                    let calendar = settles(&o.calendar);
                    AnyTemplate::Ois(o.with_calendar(calendar))
                }
                AnyTemplate::Vanilla(v) => {
                    let calendar = settles(&v.calendar);
                    AnyTemplate::Vanilla(v.with_calendar(calendar))
                }
                other => other,
            };
            (settlement, source, inner)
        }
    })
}

/// Why a non-deliverable option could not be drafted from a template.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum NdoError {
    /// The template is of another family.
    NotNdo {
        /// The family found.
        family: &'static str,
    },
    /// The tenor puts the fixing on or before the trade date.
    FixingNotAfterTrade {
        /// The template drafted from.
        code: String,
        /// The trade date.
        trade_date: Date,
        /// The fixing date the tenor gives.
        fixing_date: Date,
    },
    /// The option itself refused to build.
    Fx(crate::instruments::fx::FxError),
    /// A cross row's two keys make no cross.
    Fixing(crate::marketdata::fixings::FixingSourceError),
}

impl std::fmt::Display for NdoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NdoError::NotNdo { family } => write!(
                f,
                "a {family} template drafts no NDO; draft one from a template of the NDO family"
            ),
            NdoError::FixingNotAfterTrade {
                code,
                trade_date,
                fixing_date,
            } => write!(
                f,
                "{code}: the tenor fixes on {fixing_date}, not after the trade date {trade_date}"
            ),
            NdoError::Fx(e) => write!(f, "{e}"),
            NdoError::Fixing(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for NdoError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Fx(error) => Some(error),
            Self::Fixing(error) => Some(error),
            _ => None,
        }
    }
}

impl AnyTemplate {
    /// A repo drafted on this repo template: its currency, money-market day
    /// count and margin basis, with the caller's side, dates, rate, collateral
    /// and amount — [`RepoTemplate::floating`](crate::statics::templates::repo::RepoTemplate::floating)
    /// for a rate on the market's overnight index.
    ///
    /// # Errors
    /// [`RepoError::NotARepoTemplate`](crate::instruments::repo::RepoError::NotARepoTemplate)
    /// for a template of another family; otherwise as the repo's constructors.
    #[allow(clippy::too_many_arguments)]
    pub fn repo(
        &self,
        side: crate::instruments::repo::RepoSide,
        start: Date,
        end: Date,
        rate: crate::instruments::repo::RepoRate,
        collateral: crate::instruments::bonds::FixedRateBond,
        amount: crate::instruments::repo::RepoAmount,
        price: f64,
        margin_ratio: f64,
    ) -> Result<crate::instruments::repo::Repo, crate::instruments::repo::RepoError> {
        use crate::instruments::repo::{Repo, RepoAmount, RepoError, RepoTerms};
        let AnyTemplate::Repo(t) = self else {
            return Err(RepoError::NotARepoTemplate {
                family: self.family(),
            });
        };
        let terms = RepoTerms::from_template(t, side, start, end, rate, margin_ratio)?;
        match amount {
            RepoAmount::Nominal(n) => {
                Repo::new(terms, collateral, crate::RepoAmount::Nominal(n), price)
            }
            RepoAmount::Cash(c) => Repo::new(terms, collateral, crate::RepoAmount::Cash(c), price),
        }
    }

    /// A securities loan drafted on this repo template: `nominal` face of
    /// `security` lent or borrowed at `price` (per 100, on the template's
    /// margin basis) for `fee` a year on its dirty value. With a `rebate`
    /// the loan is against cash at that rate, the repo at the rebate; without
    /// one it is against other securities. The loan's builders
    /// ([`financed_on`](crate::instruments::repo::SecuritiesLoan::financed_on),
    /// [`with_interest_dates`](crate::instruments::repo::SecuritiesLoan::with_interest_dates))
    /// state what the draft leaves at its defaults.
    ///
    /// # Errors
    /// [`RepoError::NotARepoTemplate`](crate::instruments::repo::RepoError::NotARepoTemplate)
    /// for a template of another family; otherwise as [`repo`](Self::repo) and
    /// [`SecuritiesLoan::new`](crate::instruments::repo::SecuritiesLoan::new).
    #[allow(clippy::too_many_arguments)]
    pub fn securities_loan(
        &self,
        side: crate::instruments::repo::LoanSide,
        start: Date,
        end: Date,
        security: crate::instruments::bonds::FixedRateBond,
        nominal: f64,
        price: f64,
        fee: f64,
        rebate: Option<f64>,
        margin_ratio: f64,
    ) -> Result<crate::instruments::repo::SecuritiesLoan, crate::instruments::repo::RepoError> {
        use crate::instruments::repo::{RepoAmount, RepoRate, SecuritiesLoan};
        let carrier = self.repo(
            side.repo_side(),
            start,
            end,
            RepoRate::Fixed(rebate.unwrap_or(0.0)),
            security,
            RepoAmount::Nominal(nominal),
            price,
            margin_ratio,
        )?;
        SecuritiesLoan::new(
            carrier,
            fee,
            if rebate.is_some() {
                crate::LoanCollateral::Cash
            } else {
                crate::LoanCollateral::Securities
            },
        )
    }

    /// A tri-party repo drafted on this repo template: `cash` lent or
    /// borrowed at `rate` under the collateral `schedule` (its repo curve
    /// key), against the `allocation` the agent has made.
    ///
    /// # Errors
    /// [`RepoError::NotARepoTemplate`](crate::instruments::repo::RepoError::NotARepoTemplate)
    /// for a template of another family; otherwise as
    /// [`TriPartyRepo::new`](crate::instruments::repo::TriPartyRepo::new).
    #[allow(clippy::too_many_arguments)]
    pub fn tri_party_repo(
        &self,
        side: crate::instruments::repo::RepoSide,
        start: Date,
        end: Date,
        rate: crate::instruments::repo::RepoRate,
        cash: f64,
        schedule: &str,
        allocation: Vec<crate::instruments::repo::TriPartyAllocation>,
    ) -> Result<crate::instruments::repo::TriPartyRepo, crate::instruments::repo::RepoError> {
        use crate::instruments::repo::{RepoError, RepoTerms, TriPartyRepo};
        let AnyTemplate::Repo(t) = self else {
            return Err(RepoError::NotARepoTemplate {
                family: self.family(),
            });
        };
        let terms = RepoTerms::from_template(t, side, start, end, rate, 1.0)?;
        TriPartyRepo::new(terms, cash, schedule, allocation)
    }

    /// A non-deliverable option drafted from this NDO template: a European
    /// `kind` on `notional` of the settlement currency against the reference
    /// currency at the absolute `strike` (reference per settlement), settled
    /// as the NDF terms date it — settlement `tenor` from spot on the joint
    /// calendar, the fixing the lag before it — expiring on the fixing date
    /// (the EMTA templates' Expiration Date is the Valuation Date), its payoff
    /// paid in cash in the settlement currency on the settlement date.
    ///
    /// # Errors
    /// [`NdoError::NotNdo`] for a template of another family, naming it;
    /// [`NdoError::FixingNotAfterTrade`] when the fixing would fall on or
    /// before the trade date.
    pub fn ndo(
        &self,
        trade_date: Date,
        tenor: Period,
        notional: f64,
        strike: f64,
        kind: crate::models::analytic::OptionKind,
    ) -> Result<crate::instruments::fx::FxOption, NdoError> {
        use crate::instruments::fx::{FxOption, Strike};
        let AnyTemplate::Ndo(o) = self else {
            return Err(NdoError::NotNdo {
                family: self.family(),
            });
        };
        let t = o.ndf();
        let delivery = t.settlement_date(trade_date, tenor);
        let fixing_date = t.fixing_date(delivery);
        if fixing_date <= trade_date {
            return Err(NdoError::FixingNotAfterTrade {
                code: o.name.clone(),
                trade_date,
                fixing_date,
            });
        }
        FxOption::new(
            t.settlement_ccy,
            t.reference_ccy,
            notional,
            kind,
            fixing_date,
            delivery,
            Strike::Absolute(strike),
        )
        .cash_settled(
            ndf_fixing_source(&t).map_err(NdoError::Fixing)?,
            fixing_date,
            t.settlement_ccy,
        )
        .map_err(NdoError::Fx)
    }
}

/// Why a non-deliverable swap could not be drafted from a template.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum NdsError {
    /// The template is of another family.
    NotNds {
        /// The family found.
        family: &'static str,
    },
    /// The local swap would not draft.
    Swap(CurveError),
    /// The local swap's legs refused the conversion.
    Settlement(crate::cashflows::legs::NonDeliverableError),
    /// The settlement currency names no currency with a settlement centre
    /// and an FX key against USD to cross through.
    NoUsdCross {
        /// The code as stated.
        currency: String,
    },
    /// The swap would settle in the currency it accrues in.
    SettlesInItsOwnCurrency {
        /// The currency.
        currency: String,
    },
}

impl std::fmt::Display for NdsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NdsError::NotNds { family } => write!(
                f,
                "a {family} template drafts no NDS; draft one from a template of the NDS family"
            ),
            NdsError::Swap(e) => write!(f, "{e}"),
            NdsError::Settlement(e) => write!(f, "{e}"),
            NdsError::NoUsdCross { currency } => write!(
                f,
                "{currency} has no settlement centre or FX key against USD, so no fixing can be crossed into it"
            ),
            NdsError::SettlesInItsOwnCurrency { currency } => write!(
                f,
                "a swap accruing in {currency} cannot settle non-deliverably in {currency}"
            ),
        }
    }
}

impl std::error::Error for NdsError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Swap(error) => Some(error),
            Self::Settlement(error) => Some(error),
            _ => None,
        }
    }
}

impl AnyTemplate {
    /// A non-deliverable swap drafted from this NDS template: the local swap
    /// its market trades, `tenor` long from spot on `trade_date`, on
    /// `notional` at `fixed_rate` — paying fixed when `pays_fixed` — with every
    /// payment of both legs settling in the template's settlement currency at
    /// the FX fixing its NDF terms date, the payment adjusted Preceding onto
    /// the fixing calendar and stepped back the lag.
    ///
    /// A tenor within the template's zero-coupon limit pays once at maturity
    /// on both legs; a template whose fixed leg compounds (BRL) accrues
    /// `(1 + K)^τ` into its single payment.
    ///
    /// # Errors
    /// [`NdsError::NotNds`] for a template of another family, naming it;
    /// [`NdsError::Swap`] where the local swap does not draft;
    /// [`NdsError::Settlement`] where its legs refuse the conversion.
    pub fn nds(
        &self,
        trade_date: Date,
        tenor: Period,
        notional: f64,
        fixed_rate: f64,
        pays_fixed: bool,
    ) -> Result<AnyInstrument, NdsError> {
        use crate::cashflows::legs::{Accumulation, Leg};
        let AnyTemplate::Nds(t) = self else {
            return Err(NdsError::NotNds {
                family: self.family(),
            });
        };
        let (settlement, fx_index, inner) = nds_settlement(t, tenor)?;
        let index = swap_index_code(&inner).ok_or(NdsError::Swap(CurveError::Malformed(
            "an NDS row's swap names no registered index",
        )))?;
        let mut builder =
            swap_builder_on_tenor(trade_date, ForwardTenor::spot(tenor), &inner, &index)
                .map_err(NdsError::Swap)?
                .with_notional(notional)
                .with_fixed_rate(fixed_rate);
        if pays_fixed {
            builder = builder.with_side(Side::Payer);
        }
        let swap = builder.build().map_err(NdsError::Swap)?;
        // BRL's fixed leg compounds its rate into its one payment.
        let compounded = |fixed: Leg| -> Leg {
            if !t.fixed_compounds {
                return fixed;
            }
            let pays = fixed.payment_dates().last().copied();
            match pays {
                Some(pays) => Leg::accumulating(
                    fixed.coupons().to_vec(),
                    fixed.direction(),
                    Accumulation::AccruedRate {
                        pays,
                        compounding: AccrualCompounding::Compounded,
                    },
                ),
                None => fixed,
            }
        };
        let fixings = |leg: &Leg| -> Vec<crate::cashflows::legs::Conversion> {
            leg.payment_dates()
                .into_iter()
                .map(|p| {
                    let (fixing, value) = t.fixing_for_payment(p);
                    crate::cashflows::legs::Conversion::Fixing { fixing, value }
                })
                .collect()
        };
        match swap {
            AnyInstrument::Vanilla(mut s) => {
                s.fixed = compounded(s.fixed);
                let (ff, fl) = (fixings(&s.fixed), fixings(&s.floating));
                Ok(AnyInstrument::Vanilla(
                    s.settled_in(settlement, fx_index.clone(), ff, fl)
                        .map_err(NdsError::Settlement)?,
                ))
            }
            AnyInstrument::Ois(mut s) => {
                s.fixed = compounded(s.fixed);
                let (ff, fl) = (fixings(&s.fixed), fixings(&s.floating));
                Ok(AnyInstrument::Ois(
                    s.settled_in(settlement, fx_index.clone(), ff, fl)
                        .map_err(NdsError::Settlement)?,
                ))
            }
            _ => Err(NdsError::Swap(CurveError::Malformed(
                "an NDS row's swap drafts neither a vanilla swap nor an OIS",
            ))),
        }
    }
}

/// Which window a meeting-dated swap covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MeetingLocator {
    /// An explicit window, start to end.
    Window {
        /// The window's first accrual date — the deciding meeting.
        start: Date,
        /// Its last accrual date, where the swap pays.
        end: Date,
    },
    /// The `n`-th seeded meeting strictly after the valuation date (1-based),
    /// closing at the next.
    Ordinal(u32),
    /// The seeded meeting on `date`, closing at the next.
    Meeting(Date),
}

/// The window a locator names on a meeting-OIS template, resolved against
/// `schedule` — the bank's seeded schedule where none is given — as
/// `(start, end, meeting)`: `Window { start, end }` as given, stamped with the
/// decision whose effective date `start` is where the schedule has one;
/// `Ordinal(n)` from the effective date of the n-th decision strictly after
/// `valuation` to the effective date of the next; `Meeting(decision)` from
/// that decision's effective date to the next's.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::Build`] for a bank with neither a given nor a seeded
/// schedule, an ordinal or decision the schedule does not reach, or a window
/// that does not run forward.
pub fn meeting_window(
    template: &crate::statics::templates::MeetingOisTemplate,
    locator: MeetingLocator,
    valuation: Date,
    schedule: Option<&MeetingSchedule>,
) -> Result<
    (Date, Date, Option<crate::statics::meetings::MeetingId>),
    CalibrationInstrumentBuildError,
> {
    let bank = template.central_bank.clone();
    let seeded = MeetingSchedule::seeded(bank.clone());
    let schedule = schedule.or(seeded.as_ref());
    let unseeded = || {
        CalibrationInstrumentBuildError::Build(format!(
            "{}: {} has no seeded meeting schedule; pin one on the market or give the window as dates",
            template.name, bank
        ))
    };
    let exhausted = || {
        CalibrationInstrumentBuildError::Build(format!(
            "{}: the {} schedule has no meeting there",
            template.name, bank
        ))
    };
    let window_of = |schedule: &MeetingSchedule, at: usize| {
        let decisions = schedule.decisions();
        let decision = *decisions.get(at).ok_or_else(exhausted)?;
        let next = *decisions.get(at + 1).ok_or_else(exhausted)?;
        Ok::<_, CalibrationInstrumentBuildError>((
            schedule.effective_of(decision),
            schedule.effective_of(next),
            Some(MeetingId::new(bank.clone(), decision)),
        ))
    };
    match locator {
        MeetingLocator::Window { start, end } => {
            if end <= start {
                return Err(CalibrationInstrumentBuildError::Build(format!(
                    "{}: the window {start}..{end} does not run forward",
                    template.name
                )));
            }
            let meeting = schedule
                .and_then(|s| s.decision_opening(start))
                .map(|decision| MeetingId::new(bank.clone(), decision));
            Ok((start, end, meeting))
        }
        MeetingLocator::Ordinal(n) => {
            let schedule = schedule.ok_or_else(unseeded)?;
            let first_after = schedule
                .decisions()
                .iter()
                .position(|d| *d > valuation)
                .ok_or_else(exhausted)?;
            let offset = usize::try_from(n)
                .ok()
                .and_then(|n| n.checked_sub(1))
                .ok_or_else(exhausted)?;
            window_of(schedule, first_after + offset)
        }
        MeetingLocator::Meeting(decision) => {
            let schedule = schedule.ok_or_else(unseeded)?;
            let at = schedule
                .decisions()
                .iter()
                .position(|d| *d == decision)
                .ok_or_else(exhausted)?;
            window_of(schedule, at)
        }
    }
}

/// A meeting-dated overnight swap: one fixed coupon on the template's fixed
/// day count against one compounded overnight coupon over the window
/// `locator` resolves to, both paid the template's payment lag after the
/// window end (two business days for USD, as its OIS pays). It is an
/// [`OvernightIndexedSwap`] — the product the family already prices, quotes
/// and risks — over a single meeting-to-meeting period.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family; the
/// window's own refusals as [`meeting_window`].
pub fn meeting_overnight_swap(
    code: &str,
    template: &AnyTemplate,
    trade_date: Date,
    locator: MeetingLocator,
    rate: f64,
    notional: f64,
    schedule: Option<&MeetingSchedule>,
) -> Result<OvernightIndexedSwap, CalibrationInstrumentBuildError> {
    let AnyTemplate::MeetingOis(t) = template else {
        return Err(not_family(template, code, "meeting OIS"));
    };
    let (start, end, _) = meeting_window(t, locator, trade_date, schedule)?;
    window_swap(code, &WindowTerms::meeting(t), start, end, rate, notional)
}

/// What a one-period window swap is built from, read off either overnight
/// template: the meeting template and the plain OIS template differ in what
/// they know about a window's identity, not in how the swap over it is built.
struct WindowTerms<'a> {
    ois: Option<&'a crate::statics::templates::OisTemplate>,
    index: &'a crate::statics::indices::OvernightIndex,
    fixed_day_count: crate::statics::daycounts::DayCountFraction,
    calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
    payment_lag_days: i32,
}

impl<'a> WindowTerms<'a> {
    fn meeting(t: &'a crate::statics::templates::MeetingOisTemplate) -> Self {
        WindowTerms {
            index: &t.index,
            fixed_day_count: t.fixed_day_count,
            calendar: std::sync::Arc::clone(&t.calendar),
            ois: None,
            payment_lag_days: t.payment_lag_days,
        }
    }

    fn ois(t: &'a crate::statics::templates::OisTemplate) -> Self {
        WindowTerms {
            index: &t.index,
            fixed_day_count: t.fixed_day_count,
            calendar: t
                .payment_calendar
                .clone()
                .unwrap_or_else(|| std::sync::Arc::clone(&t.calendar)),
            ois: Some(t),
            payment_lag_days: t.payment_lag.multiplier,
        }
    }
}

/// The single-period swap over `[start, end]` on an overnight template's
/// terms: one fixed coupon against one compounded overnight coupon, both
/// paid the template's lag after the window end.
fn window_swap(
    code: &str,
    t: &WindowTerms<'_>,
    start: Date,
    end: Date,
    rate: f64,
    notional: f64,
) -> Result<OvernightIndexedSwap, CalibrationInstrumentBuildError> {
    use crate::cashflows::legs::{LegTerms, fixed_rate_leg, overnight_leg};
    let currency: Currency = t.index.currency.parse().map_err(|_| {
        CalibrationInstrumentBuildError::Build(format!(
            "{code}: {} is not a currency",
            t.index.currency
        ))
    })?;
    let schedule = Schedule::from_dates(vec![start, end])
        .map_err(|e| CalibrationInstrumentBuildError::Build(format!("{code}: {e}")))?;
    // One rule for both coupons, as the OIS path builds it: the template's
    // lag walked in business days on its calendar, or same-day for none.
    let payment = payment_rule(
        Period::new(t.payment_lag_days, PeriodUnit::Day),
        None,
        std::sync::Arc::clone(&t.calendar),
    );
    let fixed = fixed_rate_leg(
        &schedule,
        &LegTerms {
            notional,
            day_count: t.fixed_day_count,
            currency,
            direction: Direction::Receive,
            payment: payment.clone(),
        },
        rate,
    );
    let floating = overnight_leg(
        &schedule,
        &LegTerms {
            notional,
            day_count: t.index.day_count,
            currency,
            direction: Direction::Pay,
            payment,
        },
        &t.index.code(),
        1.0,
        t.ois.map_or(0.0, |o| o.spread),
        t.calendar.as_ref(),
        t.index.day_count,
        t.ois
            .map_or(AccrualCompounding::Compounded, |o| o.accumulation),
    );
    let floating = if let Some(o) = t.ois {
        floating
            .with_overnight_conventions(o.spread_compounding, o.rounding_precision)
            .map_err(|e| CalibrationInstrumentBuildError::Build(e.to_string()))?
    } else {
        floating
    };
    Ok(OvernightIndexedSwap::new(
        fixed,
        floating,
        currency,
        t.index.code(),
        CollateralSpec::Currency(currency),
    )
    .with_stated_dates(start, end))
}

/// The par calibration instrument of a meeting-dated swap: the swap `locator` resolves to at
/// `rate`, noded at the window's end — where its accrual ends, not where it
/// pays: the knot is the decision — its pillar carrying the deciding
/// meeting's identity where the window starts on one, and labelled by bank
/// and meeting date (`FED 2026-12-09`).
///
/// # Errors
/// As [`meeting_overnight_swap`].
pub fn meeting_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    locator: MeetingLocator,
    rate: f64,
    notional: f64,
    schedule: Option<&MeetingSchedule>,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    use crate::statics::meetings::KnotKind;
    let AnyTemplate::MeetingOis(t) = template else {
        return Err(not_family(template, code, "meeting OIS"));
    };
    let (start, end, meeting) = meeting_window(t, locator, valuation, schedule)?;
    let swap = window_swap(code, &WindowTerms::meeting(t), start, end, rate, notional)?;
    let label = match &meeting {
        Some(m) => format!("{} {}", m.bank, m.date),
        None => format!("{start}..{end}"),
    };
    let instrument = AnyInstrument::Ois(swap);
    let node = match t.node {
        crate::statics::templates::MeetingNode::WindowEnd => end,
        // The swap's own payment date, so the lag, calendar and roll are the
        // swap's and not recomputed here.
        crate::statics::templates::MeetingNode::PaymentDate => {
            instrument.final_payment_date().unwrap_or(end)
        }
    };
    let calibration_instrument =
        CalibrationInstrument::par(node, instrument, rate).with_label(label);
    Ok(match meeting {
        Some(m) => calibration_instrument.with_knot(KnotKind::Meeting(m)),
        // Unnamed here; a market pinning the bank's schedule names it at the pin.
        None => calibration_instrument.awaiting_meeting(t.central_bank.clone(), start),
    })
}

/// The par calibration instrument of a one-period forward swap over `[start, end]` on an OIS
/// template — the IMM-dated forward the market quotes as `SEP27 - DEC27`,
/// or any forward-starting window — built as the meeting-dated swap is, with
/// the template's payment lag, noded at the window end, labelled
/// `<start>..<end>`, carrying no knot. A window on a meeting template is
/// [`meeting_calibration_instrument`].
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family;
/// [`CalibrationInstrumentBuildError::Build`] for a window that does not run forward.
pub fn window_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    start: Date,
    end: Date,
    rate: f64,
    notional: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    let AnyTemplate::Ois(t) = template else {
        return Err(not_family(template, code, "OIS"));
    };
    if end <= start {
        return Err(CalibrationInstrumentBuildError::Build(format!(
            "{code}: the window {start}..{end} does not run forward"
        )));
    }
    let swap = window_swap(code, &WindowTerms::ois(t), start, end, rate, notional)?;
    Ok(
        CalibrationInstrument::par(end, AnyInstrument::Ois(swap), rate)
            .with_label(format!("{start}..{end}")),
    )
}

/// The par calibration instrument of a turn-of-period window `[start, end]` on a meeting-OIS
/// template, quoted at the simple forward over the window — the surrounding
/// level plus the jump, as a desk states a year-end turn — noded at `end` and
/// carrying `KnotKind::Turn(start)`; labelled `turn <start>`. A turn is a
/// window, not an instant: the curve needs a pillar at `start` too, which a
/// meeting calibration instrument or a plain window calibration instrument ending there supplies.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family;
/// [`CalibrationInstrumentBuildError::Build`] for a window that does not run forward.
pub fn turn_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    start: Date,
    end: Date,
    segment_rate: f64,
    notional: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    use crate::statics::meetings::KnotKind;
    let AnyTemplate::MeetingOis(t) = template else {
        return Err(not_family(template, code, "meeting OIS"));
    };
    if end <= start {
        return Err(CalibrationInstrumentBuildError::Build(format!(
            "{code}: the turn window {start}..{end} does not run forward"
        )));
    }
    if t.node == crate::statics::templates::MeetingNode::PaymentDate {
        return Err(CalibrationInstrumentBuildError::Build(format!(
            "{code}: a turn cannot be noded at the payment date — a turn shorter than \
             the payment lag would node inside the previous window's segment; use the \
             window_end node for a ladder with a turn"
        )));
    }
    let swap = window_swap(
        code,
        &WindowTerms::meeting(t),
        start,
        end,
        segment_rate,
        notional,
    )?;
    Ok(
        CalibrationInstrument::par(end, AnyInstrument::Ois(swap), segment_rate)
            .with_label(format!("turn {start}"))
            .with_knot(KnotKind::Turn(start)),
    )
}

/// The spread calibration instrument of a tenor basis swap on a tenor-basis template value: the
/// swap from spot — the term leg's fixing lag where a leg is a term index, two
/// business days otherwise — to `tenor` on, carrying `spread` on its spread
/// leg, noded at its final payment and labelled by tenor.
///
/// # Errors
/// [`CalibrationInstrumentBuildError::NotFamily`] for a template of another family.
pub fn tenor_basis_calibration_instrument(
    code: &str,
    template: &AnyTemplate,
    valuation: Date,
    tenor: Period,
    spread: f64,
    notional: f64,
) -> Result<CalibrationInstrument, CalibrationInstrumentBuildError> {
    use crate::statics::indices::{AnyIndex, registry as index_registry};
    use crate::statics::templates::spot_effective_date;
    let AnyTemplate::TenorBasis(t) = template else {
        return Err(not_family(template, code, "tenor basis"));
    };
    let lag_days = [&t.spread, &t.base]
        .into_iter()
        .find_map(|leg| match index_registry::lookup(&leg.index_code) {
            Some(AnyIndex::Ibor(i)) => Some(i32::from(i.fixing_lag_days)),
            _ => None,
        })
        .unwrap_or(2);
    let effective = spot_effective_date(
        &t.spread.calendar,
        valuation,
        Period::new(lag_days, PeriodUnit::Day),
        t.spread.business_day_convention,
    );
    // Calendar arithmetic, unadjusted: a schedule boundary the legs roll by
    // their own convention, as a swap's termination is; not a calibration instrument date.
    let termination = t.spread.calendar.advance(
        effective,
        tenor,
        crate::statics::conventions::BusinessDayConvention::Unadjusted,
        false,
    );
    let swap = TenorBasisSwap::from_template(t, effective, termination, notional, spread)
        .map_err(|e| CalibrationInstrumentBuildError::Build(format!("{code}: {e}")))?;
    let instrument = AnyInstrument::TenorBasis(Box::new(swap));
    let pillar = instrument.final_payment_date().ok_or_else(|| {
        CalibrationInstrumentBuildError::Build(format!(
            "{code}: the basis swap at {tenor} pays nothing"
        ))
    })?;
    Ok(CalibrationInstrument::spread(pillar, instrument, spread).with_tenor(tenor))
}

#[cfg(test)]
mod par_calibration_instruments_tests {
    use super::*;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn the_calibration_instruments_are_the_hand_built_ladder_in_pillar_order() {
        let valuation = d(2026, 1, 2);
        let tenors: Vec<Period> = ["5Y", "1Y", "2Y"]
            .iter()
            .map(|t| t.parse().unwrap())
            .collect();
        let quotes = [0.0262, 0.0230, 0.0245];
        let calibration_instruments =
            par_calibration_instruments("EUR-ESTR-OIS", valuation, &tenors, &quotes, 1.0)
                .expect("builds");
        assert_eq!(calibration_instruments.len(), 3);
        assert!(
            calibration_instruments
                .windows(2)
                .all(|w| w[0].pillar < w[1].pillar),
            "pillars ascend"
        );
        // Each calibration instrument is the template's swap at the quote, noded at its final payment.
        let template = crate::statics::templates::registry::lookup("EUR-ESTR-OIS").unwrap();
        let index = swap_index_code(&template).unwrap();
        for (tenor, quote) in tenors.iter().zip(quotes) {
            let by_hand = swap_builder_on_tenor(
                valuation,
                ForwardTenor {
                    forward_start: None,
                    tenor: *tenor,
                },
                &template,
                &index,
            )
            .unwrap()
            .with_notional(1.0)
            .with_fixed_rate(quote)
            .build()
            .unwrap();
            let pillar = by_hand.final_payment_date().unwrap();
            let calibration_instrument = calibration_instruments
                .iter()
                .find(|r| r.pillar == pillar)
                .expect("the tenor's calibration instrument");
            assert_eq!(calibration_instrument.quote, quote);
            assert_eq!(
                calibration_instrument.instrument.final_payment_date(),
                Some(pillar)
            );
            assert_eq!(
                calibration_instrument.tenor,
                Some(*tenor),
                "the calibration instrument states its tenor"
            );
        }
    }

    #[test]
    fn a_ladder_that_cannot_be_built_is_refused_by_name() {
        let valuation = d(2026, 1, 2);
        let tenors: Vec<Period> = vec!["5Y".parse().unwrap()];
        let err =
            par_calibration_instruments("EUR-EURIBOR-3M-FRA", valuation, &tenors, &[0.01], 1.0)
                .unwrap_err();
        assert!(
            matches!(err, CalibrationInstrumentBuildError::NotSwap { .. }),
            "{err}"
        );
        assert!(err.to_string().contains("EUR-EURIBOR-3M-FRA"), "{err}");
        let err = par_calibration_instruments("NO-SUCH-TEMPLATE", valuation, &tenors, &[0.01], 1.0)
            .unwrap_err();
        assert!(
            matches!(err, CalibrationInstrumentBuildError::UnknownTemplate { .. }),
            "{err}"
        );
        let err =
            par_calibration_instruments("EUR-ESTR-OIS", valuation, &tenors, &[0.01, 0.02], 1.0)
                .unwrap_err();
        assert!(
            matches!(err, CalibrationInstrumentBuildError::CountMismatch { .. }),
            "{err}"
        );
    }
}

impl AnyTemplate {
    fn contingent_error(&self, product: &'static str) -> PricingError {
        PricingError::MalformedDeclaration {
            product,
            detail: format!("incompatible {} template", self.family()),
        }
    }

    /// Deliver a tenor basis swap at European exercise. The contractual spread
    /// and annual normal volatility are decimals.
    ///
    /// # Errors
    /// Rejects other template families, invalid schedules, amounts and option terms.
    #[allow(clippy::too_many_arguments)]
    pub fn float_float_swaption(
        &self,
        expiry: Date,
        effective: Date,
        termination: Date,
        notional: f64,
        spread: f64,
        normal_vol: f64,
        receive_spread: bool,
    ) -> Result<crate::FloatFloatSwaption, PricingError> {
        let Self::FloatFloatSwaption(t) = self else {
            return Err(self.contingent_error("FloatFloatSwaption"));
        };
        if !notional.is_finite() || notional <= 0.0 || effective >= termination {
            return Err(PricingError::MalformedDeclaration {
                product: "FloatFloatSwaption",
                detail: "require positive finite notional and effective before termination".into(),
            });
        }
        crate::FloatFloatSwaption::new(
            TenorBasisSwap::from_template(t, effective, termination, notional, spread)?,
            expiry,
            normal_vol,
            receive_spread,
        )
    }
    /// A bullet convertible into shares per 100 face at redemption.
    ///
    /// # Errors
    /// Rejects incompatible templates, invalid bond terms and conversion rights.
    pub fn convertible_bond(
        &self,
        issue: Date,
        maturity: Date,
        coupon: f64,
        face: f64,
        equity: &str,
        conversion_ratio: f64,
    ) -> Result<crate::ConvertibleBond, PricingError> {
        let Self::ConvertibleBond(t) = self else {
            return Err(self.contingent_error("ConvertibleBond"));
        };
        crate::ConvertibleBond::new(
            t.note(issue, maturity, coupon, face)?,
            equity,
            conversion_ratio,
        )
    }
    /// A first-event loss note with annual intensity and fractional loss.
    ///
    /// # Errors
    /// Rejects incompatible templates, invalid bond terms and loss parameters.
    pub fn catastrophe_bond(
        &self,
        issue: Date,
        maturity: Date,
        coupon: f64,
        face: f64,
        intensity: f64,
        loss_fraction: f64,
    ) -> Result<crate::CatastropheBond, PricingError> {
        let Self::CatastropheBond(t) = self else {
            return Err(self.contingent_error("CatastropheBond"));
        };
        crate::CatastropheBond::new(
            t.note(issue, maturity, coupon, face)?,
            intensity,
            loss_fraction,
        )
    }
}
impl crate::statics::templates::contingent::ContingentBondTemplate {
    fn note(
        &self,
        issue: Date,
        maturity: Date,
        coupon: f64,
        face: f64,
    ) -> Result<crate::FixedRateBond, PricingError> {
        let ccy = self
            .currency
            .parse()
            .map_err(|_| PricingError::MalformedDeclaration {
                product: "FixedRateBond",
                detail: "invalid template currency".into(),
            })?;
        Ok(crate::FixedRateBond::bullet(
            ccy,
            issue,
            maturity,
            coupon,
            self.frequency,
            self.day_count,
            face,
        )?)
    }
}

pub(crate) mod scheduled;

#[cfg(test)]
mod termination_conversions {
    use super::*;

    #[test]
    fn a_termination_is_a_date_a_period_a_forward_tenor_or_text() {
        let five_years = Period::new(5, PeriodUnit::Year);
        let spot = Termination::Tenor(ForwardTenor::spot(five_years));
        assert_eq!(Termination::from(five_years), spot);
        assert_eq!(Termination::from(ForwardTenor::spot(five_years)), spot);
        assert_eq!(Termination::try_from("5Y").unwrap(), spot);
        let date = Date::constant(2031, 1, 5);
        assert_eq!(Termination::from(date), Termination::Date(date));
        assert_eq!(
            Termination::try_from("2031-01-05").unwrap(),
            Termination::Date(date)
        );
        assert!(Termination::try_from("soon").is_err());
    }
}

#[cfg(test)]
mod repo_template_tests {
    use super::*;
    use crate::instruments::bonds::FixedRateBond;
    use crate::instruments::repo::{
        LoanSide, Repo, RepoError, RepoRate, RepoSide, RepoTerms, SecuritiesLoan,
        TriPartyAllocation, TriPartyRepo,
    };
    use crate::statics::daycounts::DayCountFraction;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    fn gc() -> AnyTemplate {
        crate::statics::templates::registry::lookup("USD-GC-REPO").unwrap()
    }

    fn note(maturity: Date) -> FixedRateBond {
        FixedRateBond::bullet(
            "USD".parse().unwrap(),
            d(2024, 2, 15),
            maturity,
            0.04,
            crate::statics::conventions::Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
        )
        .unwrap()
    }

    fn terms(side: RepoSide, rate: RepoRate) -> RepoTerms {
        let AnyTemplate::Repo(t) = gc() else {
            unreachable!("a repo template")
        };
        RepoTerms::from_template(&t, side, d(2026, 11, 2), d(2027, 2, 2), rate, 1.0).unwrap()
    }

    fn basket() -> Vec<TriPartyAllocation> {
        vec![
            TriPartyAllocation {
                bond: note(d(2034, 2, 15)),
                face: 6_000_000.0,
                haircut: 0.02,
            },
            TriPartyAllocation {
                bond: note(d(2031, 2, 15)),
                face: 5_000_000.0,
                haircut: 0.03,
            },
        ]
    }

    #[test]
    fn a_tri_party_repo_drafted_on_the_template_is_the_one_built_on_its_terms() {
        for rate in [
            RepoRate::Fixed(0.0375),
            RepoRate::Floating {
                index: "USD-SOFR".into(),
                spread: 0.0005,
            },
        ] {
            let drafted = gc()
                .tri_party_repo(
                    RepoSide::ReverseRepo,
                    d(2026, 11, 2),
                    d(2027, 2, 2),
                    rate.clone(),
                    10_000_000.0,
                    "USGC",
                    basket(),
                )
                .unwrap();
            let by_hand = TriPartyRepo::new(
                terms(RepoSide::ReverseRepo, rate),
                10_000_000.0,
                "USGC",
                basket(),
            )
            .unwrap();
            assert_eq!(drafted, by_hand);
        }
    }

    #[test]
    fn a_tri_party_repo_needs_a_repo_template_and_an_allocation() {
        let draft = |template: AnyTemplate, allocation| {
            template.tri_party_repo(
                RepoSide::Repo,
                d(2026, 11, 2),
                d(2027, 2, 2),
                RepoRate::Fixed(0.0375),
                10_000_000.0,
                "USGC",
                allocation,
            )
        };
        let swap = crate::statics::templates::registry::lookup("EUR-ESTR-OIS").unwrap();
        let family = swap.family();
        assert_eq!(
            draft(swap, basket()),
            Err(RepoError::NotARepoTemplate { family })
        );
        assert_eq!(
            draft(gc(), Vec::new()),
            Err(RepoError::Malformed("a tri-party repo needs an allocation"))
        );
    }

    #[test]
    fn a_securities_loan_drafted_on_the_template_is_the_one_built_on_its_repo() {
        for (side, rebate) in [(LoanSide::Lend, None), (LoanSide::Borrow, Some(0.035))] {
            let drafted = gc()
                .securities_loan(
                    side,
                    d(2026, 11, 2),
                    d(2027, 2, 2),
                    note(d(2034, 2, 15)),
                    10_000_000.0,
                    98.5,
                    0.0025,
                    rebate,
                    1.02,
                )
                .unwrap();
            let AnyTemplate::Repo(t) = gc() else {
                unreachable!("a repo template")
            };
            let carrier = Repo::new(
                RepoTerms::from_template(
                    &t,
                    side.repo_side(),
                    d(2026, 11, 2),
                    d(2027, 2, 2),
                    RepoRate::Fixed(rebate.unwrap_or(0.0)),
                    1.02,
                )
                .unwrap(),
                note(d(2034, 2, 15)),
                crate::instruments::repo::RepoAmount::Nominal(10_000_000.0),
                98.5,
            )
            .unwrap();
            let collateral = if rebate.is_some() {
                crate::LoanCollateral::Cash
            } else {
                crate::LoanCollateral::Securities
            };
            let by_hand = SecuritiesLoan::new(carrier, 0.0025, collateral).unwrap();
            assert_eq!(drafted, by_hand);
            assert_eq!(drafted.collateral, collateral);
        }
    }

    #[test]
    fn a_securities_loan_needs_a_repo_template() {
        let swap = crate::statics::templates::registry::lookup("EUR-ESTR-OIS").unwrap();
        let family = swap.family();
        let refused = swap.securities_loan(
            LoanSide::Lend,
            d(2026, 11, 2),
            d(2027, 2, 2),
            note(d(2034, 2, 15)),
            10_000_000.0,
            98.5,
            0.0025,
            None,
            1.0,
        );
        assert_eq!(refused, Err(RepoError::NotARepoTemplate { family }));
    }

    #[test]
    fn a_loans_builders_are_its_carriers() {
        let draft = || {
            gc().securities_loan(
                LoanSide::Lend,
                d(2026, 11, 2),
                d(2027, 2, 2),
                note(d(2034, 2, 15)),
                10_000_000.0,
                98.5,
                0.0025,
                Some(0.035),
                1.0,
            )
            .unwrap()
        };
        let carrier = draft().loan;
        let dates = vec![d(2026, 12, 2), d(2027, 1, 4)];
        assert_eq!(
            draft().financed_on("USGC").loan,
            carrier.clone().financed_on("USGC")
        );
        assert_eq!(
            draft()
                .financed_on_security("US91282CJZ59", Some("UST10"))
                .loan,
            carrier
                .clone()
                .financed_on_security("US91282CJZ59", Some("UST10"))
        );
        assert_eq!(
            draft().with_interest_dates(dates.clone()).unwrap().loan,
            carrier.with_interest_dates(dates).unwrap()
        );
        assert!(
            draft().with_interest_dates(vec![d(2027, 3, 1)]).is_err(),
            "a date outside the term is refused as the carrier refuses it"
        );
    }
}
