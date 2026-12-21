//! Convention-bundle templates — the conventions of a standard product, as data,
//! plus the template **registry**.
//!
//! Templates carry data only; the builders that consume them live in the
//! instruments/products layers, so `statics` never depends on `instruments`. Named
//! templates are declared through the `templates!` macro, which emits a typed
//! accessor and a registry row from one declaration; [`registry`] unions the
//! per-group tables and resolves a template by code. The [`irs`] group covers
//! every single-currency rate swap (OIS + vanilla IBOR); [`xccy`], [`fx`] and
//! [`credit`] hold the cross-currency, FX-swap and credit templates.

use std::sync::Arc;

use crate::core::vocabulary::impl_vocabulary;
use crate::statics::calendars::Calendar;
use crate::statics::conventions::{
    AccrualCompounding, BusinessDayConvention, DateGenerationRule, Frequency, RollConvention,
};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{IborIndex, OvernightIndex};
use crate::statics::meetings::CentralBank;
use crate::statics::time::period::Period;

/// The template-convention spot (default effective) date: `valuation` advanced by
/// `spot_lag` on `cal` — the **one seam** both the product builders and the
/// calibration helpers resolve a swap's effective date through, so a helper and a
/// `Product` from the same template always describe the same instrument. A
/// `Day`-unit lag advances in business days (a zero-day lag rolls forward to the
/// next business day on or after `valuation`); other units advance by calendar
/// arithmetic under `bdc`.
pub fn spot_effective_date(
    cal: &Arc<dyn Calendar>,
    valuation: jiff::civil::Date,
    spot_lag: Period,
    bdc: BusinessDayConvention,
) -> jiff::civil::Date {
    advance_tenor(cal, valuation, spot_lag, bdc)
}

/// `date` advanced by a calibration instrument's `tenor` or spot lag on `cal`, as QuantLib's
/// `Calendar::advance` reads a period: a `Day`-unit tenor walks that many
/// business days, landing on a business day so `bdc` has nothing to move
/// (a zero-day tenor rolls forward to the first business day on or after
/// `date`); any other unit advances by calendar arithmetic under `bdc`.
///
/// [`Calendar::advance`] itself moves days by calendar arithmetic, then
/// adjusts. That is wrong for a calibration instrument's day tenor: a `1D` deposit on the last
/// business day of a month that ends on a weekend lands on the Saturday, and
/// Modified Following rolls it back to `date` itself; a `2D` FX spot from a
/// Friday lands on the Monday rather than the Tuesday. Every calibration instrument date reached
/// from a quoted tenor or lag goes through here, and [`spot_effective_date`]
/// is this function.
pub(crate) fn advance_tenor(
    cal: &Arc<dyn Calendar>,
    date: jiff::civil::Date,
    tenor: Period,
    bdc: BusinessDayConvention,
) -> jiff::civil::Date {
    use crate::statics::calendars::SettlementLag;
    match tenor.unit {
        crate::statics::time::period::PeriodUnit::Day => SettlementLag::business_days(
            tenor.multiplier,
            cal.clone(),
            BusinessDayConvention::Following,
        )
        .apply(date),
        _ => cal.advance(date, tenor, bdc, false),
    }
}

/// The conventions of a standard overnight-indexed swap (fixed vs compounded RFR).
#[derive(Clone)]
pub struct OisTemplate {
    /// Template name.
    pub name: String,
    /// Fixed-leg day-count.
    pub fixed_day_count: DayCountFraction,
    /// Fixed-leg frequency.
    pub fixed_frequency: Frequency,
    /// The overnight index of the floating leg.
    pub index: OvernightIndex,
    /// Schedule calendar.
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention.
    pub business_day_convention: BusinessDayConvention,
    /// Roll convention.
    pub roll: RollConvention,
    /// Spot lag: valuation → default effective date (a `Day`-unit lag is resolved
    /// in business days at spot time).
    pub spot_lag: Period,
    /// Payment lag: accrual end → coupon pay date, in business days on the
    /// payment calendar (zero ⇒ pay at accrual end).
    /// The standard market convention for e.g. USD SOFR OIS is 2bd.
    pub payment_lag: Period,
    /// Calendar the payment lag rolls on; `None` defaults to the schedule
    /// `calendar` (the common case; keeping them separate preserves the seam for
    /// conventions whose payment calendar differs from the schedule's).
    pub payment_calendar: Option<Arc<dyn Calendar>>,
    /// Business-day convention the **payment** date rolls under, separate from
    /// the convention the schedule is generated with. `None` — every template
    /// the registry carries — leaves the payment on the unadjusted accrual end.
    ///
    /// A payment lag above zero already lands on a business day, so a
    /// convention named beside one has no further effect.
    pub payment_convention: Option<BusinessDayConvention>,
    /// The convention, lag and calendar the **floating** leg's payments roll
    /// under, where that side follows a different market's agreement.
    ///
    /// `None` means *inherit the single value above*, not *use the default*:
    /// an unset floating side follows whatever the fixed side was given, which
    /// is why `with_payment_convention` sets both sides. Every registered
    /// template leaves all three
    /// unset, so both legs pay alike unless a caller says otherwise.
    pub float_payment_convention: Option<BusinessDayConvention>,
    /// The floating leg's own payment lag; `None` inherits `payment_lag`.
    pub float_payment_lag: Option<Period>,
    /// The floating leg's own payment calendar; `None` inherits whatever
    /// `payment_calendar` resolves to.
    pub float_payment_calendar: Option<Arc<dyn Calendar>>,
    /// Whether schedule boundaries snap to month-ends.
    pub end_of_month: bool,
    /// Schedule date-generation direction, which the swap builder generates
    /// in: `Backward` from the termination, any stub at the front, on every
    /// registered G10 template; `Forward` from the effective date, the stub at
    /// the back, on the onshore CNY templates.
    pub date_generation: DateGenerationRule,
    /// How the floating leg's daily prints combine into a coupon rate.
    ///
    /// This belongs to the *template*, not to the index. USD EFFR is quoted
    /// both ways — the standard Fed Funds OIS averages, while a compounded
    /// EFFR leg trades as the other side of a basis — so an index cannot say
    /// which convention a swap on it follows. A template can, because that is
    /// what a template is: one market's agreement about one instrument.
    pub accumulation: AccrualCompounding,
    /// Annual decimal overnight margin.
    pub spread: f64,
    /// Apply the margin daily or after accumulation.
    pub spread_compounding: crate::statics::conventions::OvernightSpreadCompounding,
    /// Decimal places in the final settlement rate.
    pub rounding_precision: Option<u8>,
}

impl OisTemplate {
    /// Set the overnight margin as a decimal.
    ///
    /// # Errors
    /// Rejects invalid overnight conventions.
    pub fn with_spread(mut self, spread: f64) -> Result<Self, crate::OvernightSettingsError> {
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
        self.rounding_precision = rounding_precision;
        self.spread_compounding.validate(
            self.accumulation,
            self.spread,
            self.rounding_precision,
        )?;
        Ok(self)
    }
}

// Both swap families expose the same schedule and payment overrides.
macro_rules! swap_conventions {
    ($template:ident) => {
        impl $template {
            /// Overrides the spot lag (business days) — builder-style, for booking a
            /// non-standard convention set off a built-in template.
            #[must_use]
            pub fn with_spot_lag(mut self, days: i32) -> Self {
                self.spot_lag = Period::new(days, crate::statics::time::period::PeriodUnit::Day);
                self
            }

            /// Overrides the payment lag (business days).
            #[must_use]
            pub fn with_payment_lag(mut self, days: i32) -> Self {
                self.payment_lag = Period::new(days, crate::statics::time::period::PeriodUnit::Day);
                self
            }

            /// Overrides the calendar the payment lag rolls on (default: the schedule
            /// calendar).
            #[must_use]
            pub fn with_payment_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
                self.payment_calendar = Some(calendar);
                self
            }

            /// Rolls the payment date under `convention`, separate from the schedule's
            /// own — a payment convention, applied with a lag of zero.
            #[must_use]
            pub fn with_payment_convention(mut self, convention: BusinessDayConvention) -> Self {
                self.payment_convention = Some(convention);
                self
            }

            /// Generates the schedule under `convention`, rather than the registered
            /// one.
            ///
            /// Unadjusted, the accrual boundaries stay on their unadjusted dates,
            /// which is what makes [`with_payment_convention`](Self::with_payment_convention)
            /// observable: a schedule rolled by its own convention has no weekend
            /// boundary left for a payment to move. The pair — unadjusted accrual,
            /// rolled payment — is the one the street books.
            #[must_use]
            pub fn with_business_day_convention(
                mut self,
                convention: BusinessDayConvention,
            ) -> Self {
                self.business_day_convention = convention;
                self
            }

            /// Generates in `rule`'s direction: `Backward` from the termination with
            /// any stub at the front, as the registered G10 templates declare, or
            /// `Forward` from the effective date with the stub at the back.
            #[must_use]
            pub fn with_date_generation(mut self, rule: DateGenerationRule) -> Self {
                self.date_generation = rule;
                self
            }

            /// Generates on `calendar` rather than the registered business centres —
            /// FpML's `businessCenters` stated per trade. A payment lag with no
            /// payment calendar of its own rolls on it too.
            #[must_use]
            pub fn with_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
                self.calendar = calendar;
                self
            }

            /// Rolls interior boundaries under `roll` rather than the registered roll
            /// — FpML's `rollConvention` stated per trade (a day of the month, `EOM`,
            /// `IMM`).
            #[must_use]
            pub fn with_roll_convention(mut self, roll: RollConvention) -> Self {
                self.roll = roll;
                self
            }

            /// The calendar the payment lag rolls on: the explicit payment calendar when
            /// set, else the schedule calendar.
            pub fn payment_calendar_or_schedule(&self) -> Arc<dyn Calendar> {
                self.payment_calendar
                    .clone()
                    .unwrap_or_else(|| self.calendar.clone())
            }

            /// Rolls the **floating** leg's payments under `convention`, leaving the
            /// fixed leg on whatever `with_payment_convention` set — the shape a swap
            /// needs when each side follows its own market.
            #[must_use]
            pub fn with_float_payment_convention(
                mut self,
                convention: BusinessDayConvention,
            ) -> Self {
                self.float_payment_convention = Some(convention);
                self
            }

            /// Gives the **floating** leg its own payment lag in business days,
            /// leaving the fixed leg on the shared one.
            #[must_use]
            pub fn with_float_payment_lag(mut self, days: i32) -> Self {
                self.float_payment_lag = Some(Period::new(
                    days,
                    crate::statics::time::period::PeriodUnit::Day,
                ));
                self
            }

            /// Gives the **floating** leg its own payment calendar, leaving the fixed
            /// leg on the shared one.
            #[must_use]
            pub fn with_float_payment_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
                self.float_payment_calendar = Some(calendar);
                self
            }

            /// The default effective date for a swap booked off this template as of
            /// `valuation`: the spot lag applied through [`spot_effective_date`] — the
            /// same resolution `Product.build_in` performs.
            pub fn effective_date(&self, valuation: jiff::civil::Date) -> jiff::civil::Date {
                spot_effective_date(
                    &self.calendar,
                    valuation,
                    self.spot_lag,
                    self.business_day_convention,
                )
            }
        }
    };
}

swap_conventions!(OisTemplate);

/// The conventions of a meeting-date OIS — a single-period overnight-indexed swap
/// spanning one inter-meeting window, bookable as a bet on one central-bank
/// decision. Carries the deciding [`CentralBank`] (selecting the seeded meeting
/// schedule at materialisation) plus the single accrual period's conventions.
#[derive(Clone)]
pub struct MeetingOisTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// The overnight index of the floating leg.
    pub index: OvernightIndex,
    /// The deciding central bank whose seeded schedule supplies the meeting window.
    pub central_bank: CentralBank,
    /// Fixed-leg day-count for the single accrual period.
    pub fixed_day_count: DayCountFraction,
    /// Schedule calendar.
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention.
    pub business_day_convention: BusinessDayConvention,
    /// Business days from the window end to the payment of both coupons, on
    /// the template's calendar — the lag the currency's OIS template pays
    /// with. The calibration instrument's node is the window end regardless: the step's knot is
    /// the decision, and a one-period par swap pins the same ratio whatever
    /// date its two coupons share.
    pub payment_lag_days: i32,
    /// Where a calibration instrument on this template puts its curve node: the window end (the
    /// default, where the decision's rate takes effect) or the swap's payment
    /// date (for reconciling to a curve noded on payment dates).
    pub node: MeetingNode,
}

/// Where a meeting-dated swap's calibration instrument puts its curve node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MeetingNode {
    /// At the window end: each decision's rate starts the day it takes effect.
    #[default]
    WindowEnd,
    /// At the swap's payment date, the window end plus the payment lag. The forward over
    /// the lag carries the previous window's level, and a turn shorter than
    /// the lag cannot be noded, so a turn on such a template is refused.
    PaymentDate,
}

impl_vocabulary! {
    MeetingNode, "meeting node";
    WindowEnd   => "window_end";
    PaymentDate => "payment_date";
}

impl MeetingOisTemplate {
    /// This template with its calibration instruments noded at `node`.
    #[must_use]
    pub fn with_node(mut self, node: MeetingNode) -> Self {
        self.node = node;
        self
    }
}

/// One of the two legs of a single-currency fixed-for-floating swap
/// template, as a caller names it when setting a per-leg term.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SwapLeg {
    /// The leg paying the fixed rate.
    Fixed,
    /// The leg paying the floating index.
    Float,
}

impl_vocabulary! {
    SwapLeg, "swap leg";
    Fixed => "fixed";
    Float => "float", ["floating"];
}

/// The conventions of a standard vanilla IBOR swap (fixed vs term floating).
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SwapTemplate {
    /// Template name.
    pub name: String,
    /// Fixed-leg day-count.
    pub fixed_day_count: DayCountFraction,
    /// Fixed-leg frequency.
    pub fixed_frequency: Frequency,
    /// The term index of the floating leg.
    pub float_index: IborIndex,
    /// Floating-leg frequency.
    pub float_frequency: Frequency,
    /// Schedule calendar.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention.
    pub business_day_convention: BusinessDayConvention,
    /// Roll convention.
    pub roll: RollConvention,
    /// Spot lag: valuation → default effective date.
    pub spot_lag: Period,
    /// Payment lag: accrual end → coupon pay date, in business days on the
    /// payment calendar (zero ⇒ pay at accrual end, the standard for most
    /// vanilla IBOR markets).
    pub payment_lag: Period,
    /// Calendar the payment lag rolls on; `None` defaults to the schedule
    /// `calendar`.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub payment_calendar: Option<Arc<dyn Calendar>>,
    /// Business-day convention the **payment** date rolls under, separate from
    /// the schedule's. `None` leaves the payment on the unadjusted accrual end.
    pub payment_convention: Option<BusinessDayConvention>,
    /// The convention, lag and calendar the **floating** leg's payments roll
    /// under, where that side follows a different market's agreement.
    ///
    /// `None` means *inherit the single value above*, not *use the default*:
    /// an unset floating side follows whatever the fixed side was given, which
    /// is why `with_payment_convention` sets both sides. Every registered
    /// template leaves all three
    /// unset, so both legs pay alike unless a caller says otherwise.
    pub float_payment_convention: Option<BusinessDayConvention>,
    /// The floating leg's own payment lag; `None` inherits `payment_lag`.
    pub float_payment_lag: Option<Period>,
    /// The floating leg's own payment calendar; `None` inherits whatever
    /// `payment_calendar` resolves to.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::shared"))]
    pub float_payment_calendar: Option<Arc<dyn Calendar>>,
    /// Whether schedule boundaries snap to month-ends.
    pub end_of_month: bool,
    /// Schedule date-generation direction, which the swap builder generates
    /// in: `Backward` from the termination, any stub at the front, on every
    /// registered G10 template; `Forward` from the effective date, the stub at
    /// the back, on the onshore CNY templates.
    pub date_generation: DateGenerationRule,
    /// The floating leg's reset tenor where it resets more often than it pays
    /// — CNY FR007's weekly resets inside a quarterly payment — each period's
    /// resets compounded straight (ISDA "Straight" compounding). `None` for a
    /// leg resetting once per period.
    pub float_reset: Option<Period>,
    /// Whether each floating coupon forwards over its own accrual period (a
    /// par coupon) rather than over its index's window. `false` on every registered template.
    pub float_par_coupons: bool,
    /// The business-day convention the **fixed** leg's schedule rolls under,
    /// where it differs from the floating leg's, such as a fixed leg accrued
    /// unadjusted against a floating leg rolled Following. `None` —
    /// every registered template — rolls both legs on `business_day_convention`.
    pub fixed_business_day_convention: Option<BusinessDayConvention>,
}

impl SwapTemplate {
    /// This template with its floating coupons forwarding over their own
    /// accrual periods (par coupons), each still fixing on its own date.
    #[must_use]
    pub fn with_par_coupons(mut self, par: bool) -> Self {
        self.float_par_coupons = par;
        self
    }

    /// This template with its floating leg resetting every `tenor` and
    /// compounding the resets straight within each payment period.
    #[must_use]
    pub fn with_float_reset(mut self, tenor: Period) -> Self {
        self.float_reset = Some(tenor);
        self
    }
}

swap_conventions!(SwapTemplate);

/// The conventions of an FX-swap pillar used to calibrate a foreign currency's
/// discount curve *under a collateral currency* (cross-collateral / post-CSA
/// discounting). It carries no quote — the forward-points quote fills a recipe
/// pillar hole — only the currencies and the schedule conventions needed to turn a
/// pillar tenor into a forward-settlement date.
#[derive(Clone)]
pub struct FxSwapTemplate {
    /// Template name.
    pub name: String,
    /// The cashflow (foreign) currency whose discount curve is being calibrated.
    pub foreign_ccy: String,
    /// The collateral currency the discounting is measured against.
    pub collateral_ccy: String,
    /// Calendar advancing the pillar tenor to its forward-settlement date.
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention applied to that advance.
    pub business_day_convention: BusinessDayConvention,
}

/// The conventions of a zero-coupon swap: a single terminal fixed accrual against a
/// floating side that compounds one term-index reset per schedule period, both
/// paying once at maturity.
///
/// `float_frequency` is the **compounding** frequency, not a payment frequency — a
/// ZCS pays once. It is what sets how many resets the floating side carries, and so
/// how many rows its reset ladder has.
#[derive(Clone)]
pub struct ZcsTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// Fixed-leg day-count.
    pub fixed_day_count: DayCountFraction,
    /// How the single fixed accrual compounds over the life.
    pub fixed_compounding: crate::statics::conventions::AccrualCompounding,
    /// The term index the floating side compounds.
    pub float_index: IborIndex,
    /// Floating-side **compounding** frequency (one reset per period).
    pub float_frequency: Frequency,
    /// Floating-side accrual day-count.
    pub float_day_count: DayCountFraction,
    /// Schedule calendar.
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention.
    pub business_day_convention: BusinessDayConvention,
    /// Roll convention.
    pub roll: RollConvention,
    /// Spot lag: valuation → default effective date.
    pub spot_lag: Period,
    /// Whether schedule boundaries snap to month-ends.
    pub end_of_month: bool,
    /// Whether each floating reset forwards over its own accrual period (par
    /// coupons) rather than its index's window. `false` on every registered
    /// template.
    pub float_par_coupons: bool,
}

impl ZcsTemplate {
    /// This template with its floating resets forwarding over their own
    /// accrual periods (par coupons), each still fixing on its own date.
    #[must_use]
    pub fn with_par_coupons(mut self, par: bool) -> Self {
        self.float_par_coupons = par;
        self
    }

    /// Overrides the spot lag (business days) — builder-style, as
    /// [`OisTemplate::with_spot_lag`] does. A zero-coupon swap derives its
    /// effective date from this lag in `ZeroCouponSwap::from_template`, so the
    /// override reaches the instrument.
    #[must_use]
    pub fn with_spot_lag(mut self, days: i32) -> Self {
        self.spot_lag = Period::new(days, crate::statics::time::period::PeriodUnit::Day);
        self
    }

    /// Generates under `convention` rather than the registered one. A
    /// zero-coupon swap advances its start by the tenor under this convention
    /// to reach its maturity, so the override reaches the instrument.
    #[must_use]
    pub fn with_business_day_convention(mut self, convention: BusinessDayConvention) -> Self {
        self.business_day_convention = convention;
        self
    }

    /// Generates on `calendar` rather than the registered business centres —
    /// FpML's `businessCenters` stated per trade. A payment lag with no
    /// payment calendar of its own rolls on it too.
    #[must_use]
    pub fn with_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
        self.calendar = calendar;
        self
    }
}

/// The conventions of a money-market deposit (a `type = "MoneyMarket"` pillar): a
/// single simple-rate accrual from the reference date to a convention-advanced
/// maturity. It carries no quote — only the currency and the schedule
/// conventions needed to turn a pillar tenor (or exact date) into a maturity.
///
/// Use `MoneyMarket::from_template` to build a [`MoneyMarket`](crate::MoneyMarket).
#[derive(Clone)]
pub struct DepositTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// The deposit currency.
    pub currency: String,
    /// Accrual day-count.
    pub day_count: DayCountFraction,
    /// Calendar advancing the pillar tenor to its maturity.
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention applied to that advance.
    pub business_day_convention: BusinessDayConvention,
}

/// How a listed rate future's reference period is set from its delivery month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FutureReference {
    /// From the third Wednesday of the delivery month to the third Wednesday
    /// three months later, the delivery month being March, June, September or
    /// December — CME SR3, ICE SONIA and EURIBOR, and the other quarterly
    /// contracts.
    ImmQuarter,
    /// The delivery month itself, first day to first day of the next — CME
    /// SR1 and the 30-day Fed Funds contract.
    CalendarMonth,
}

/// When a listed rate future stops trading, relative to the reference period
/// [`RateFuture::for_contract`](crate::instruments::rates::RateFuture::for_contract)
/// resolves for its delivery month, on the template's calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LastTrading {
    /// The business day before the reference period ends — CME SR3, ICE
    /// SONIA, Eurex SARON, Montréal Exchange CRA: a compounded contract
    /// cannot settle before its period is complete.
    BusinessDayBeforeEnd,
    /// Two business days before the reference period starts, the term
    /// rate's fixing date — ICE 3M EURIBOR.
    TwoBusinessDaysBeforeStart,
    /// The last business day of the delivery month — CME SR1 and CBOT
    /// 30-day Fed Funds.
    LastBusinessDayOfMonth,
    /// Not sourced from the exchange, so not stated.
    Unstated,
}

/// A listed rate future's minimum price fluctuation, in index points.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum TickRule {
    /// CME SR3: `near` within four months of the last trading day — from
    /// the business day after the Friday before the third Wednesday of the
    /// fourth month preceding the month trading terminates — `far` before.
    CmeFourMonthWindow {
        /// The tick inside the window (0.0025).
        near: f64,
        /// The tick before it (0.005).
        far: f64,
    },
    /// ICE 3M SONIA, 1M SONIA and 1M SOFR: `near` for the front contract from
    /// the first business day of the calendar month before its last trading
    /// day, `far` before.
    FrontFromMonthBefore {
        /// The tick inside the window (0.0025).
        near: f64,
        /// The tick before it (0.005).
        far: f64,
    },
    /// Not sourced from the exchange, so not stated.
    Unstated,
}

/// The conventions of a rate future (a `type = "RateFuture"` pillar): a forward
/// accrual over a fixed `period` (the contract's reference length, e.g. 3M) starting
/// at the pillar's locator. The quoted `value` is the futures **price**
/// (`100·(1 − rate)`); a convexity adjustment is not part of the template (it
/// is an adjustment on the segment, not a pillar quote). It carries the schedule conventions needed to turn
/// the pillar locator into the accrual `[start, end]`.
#[derive(Clone)]
pub struct FutureTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// The underlying index name (recorded for provenance; the helper pins discount).
    pub index_name: String,
    /// The underlying index's registry code (`"USD-SOFR"`) — the key a market
    /// stores the projection curve under, and the one a position declares.
    pub index_code: String,
    /// ISO 4217 currency of the contract. Carried rather than parsed out of
    /// `index_name`: the name is a projection-curve key (`"SOFR"`), which does not
    /// contain a currency.
    pub currency: String,
    /// The contract accrual length (e.g. 3M).
    pub period: Period,
    /// Accrual day-count. **Prices the underlying rate** — it is the convention the
    /// contract's forward is computed under, and the one the calibration helper
    /// uses. It does **not** scale the payoff; see [`Self::contract_accrual`].
    pub day_count: DayCountFraction,
    /// The published contract notional (e.g. 1,000,000 USD for the 3M SOFR
    /// contract). The reportable size of one contract.
    pub contract_notional: f64,
    /// The contract's **fixed** period fraction (e.g. exactly 0.25 for a 3M
    /// contract). **Scales the payoff**, and is deliberately not derived from
    /// [`Self::day_count`]: the exchange fixes a contract's basis-point value
    /// regardless of how many days its period actually spans, but an IMM quarter is
    /// 91 or 92 actual days, so an `Act/360` fraction (0.2528 / 0.2556) would
    /// overstate the bp value by 1.1%–2.2% and would vary by contract month.
    ///
    /// The two fractions are never interchangeable: `day_count` prices the rate,
    /// `contract_accrual` scales the payoff.
    pub contract_accrual: f64,
    /// Calendar advancing the locator to the accrual end.
    pub calendar: Arc<dyn Calendar>,
    /// The exchange's business-day calendar where its contract rules define
    /// one; `None` where they do not, and the fixing calendar stands in. The
    /// last trading day and the tick window roll on it
    /// ([`Self::trading_calendar`]).
    pub exchange_calendar: Option<Arc<dyn Calendar>>,
    /// Business-day convention applied to that advance.
    pub business_day_convention: BusinessDayConvention,
    /// How a listed contract's reference period follows from its delivery
    /// month.
    pub reference: FutureReference,
    /// How the contract's daily overnight rates combine into its settlement
    /// rate — compounded (SR3, SONIA, €STR) or averaged (SR1, Fed Funds) — or
    /// `None` for a contract on a term rate, which settles on one fixing.
    pub accumulation: Option<AccrualCompounding>,
    /// When a listed contract stops trading.
    pub last_trading: LastTrading,
    /// Its minimum price fluctuation.
    pub tick: TickRule,
}

impl FutureTemplate {
    /// Money per 1.00 of price movement on one contract (e.g. 2,500 USD for the 3M
    /// SOFR contract, whose bp value is therefore 25 USD).
    ///
    /// Derived rather than stored: it is fixed by the contract notional and the
    /// contract accrual, and a third editable field encoding the same fact is how
    /// the three drift apart.
    pub fn price_point_value(&self) -> f64 {
        self.contract_notional * self.contract_accrual * 0.01
    }

    /// The calendar the listing dates roll on: the exchange's own where the
    /// contract rules define one, else the fixing calendar (the stand-in is
    /// explicit in `exchange_calendar`).
    #[must_use]
    pub fn trading_calendar(&self) -> &Arc<dyn Calendar> {
        self.exchange_calendar.as_ref().unwrap_or(&self.calendar)
    }
}

/// The conventions of a forward-rate agreement (a `type = "FRA"` projection
/// pillar): a forward accrual over the underlying index's period (e.g. 3M),
/// starting at the pillar's locator. The quoted `value` is the simple forward
/// rate. It pins the index's **forward** (projection) curve, not discount; it
/// carries the index name (the forward-curve key), the accrual length, and the
/// schedule conventions needed to turn the locator into the accrual `[start, end]`.
#[derive(Clone)]
pub struct FraTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// The underlying term index. Carried whole rather than as three copied fields
    /// (name, tenor, day-count): a FRA product needs the handle's fixing lag and
    /// calendar too, and three restatements of one registry row is how a product
    /// and its calibration helper come to disagree.
    pub index: IborIndex,
    /// Calendar advancing the locator (FRA start) to the accrual end.
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention applied to that advance.
    pub business_day_convention: BusinessDayConvention,
}

impl FraTemplate {
    /// Generates under `convention` rather than the registered one. A
    /// forward-rate agreement advances its spot date to the forward start and
    /// then by the index period under this convention, so the override reaches
    /// the instrument.
    #[must_use]
    pub fn with_business_day_convention(mut self, convention: BusinessDayConvention) -> Self {
        self.business_day_convention = convention;
        self
    }

    /// Generates on `calendar` rather than the registered business centres —
    /// FpML's `businessCenters` stated per trade. A payment lag with no
    /// payment calendar of its own rolls on it too.
    #[must_use]
    pub fn with_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
        self.calendar = calendar;
        self
    }
    /// The forward-curve key the helper pins (e.g. `"EURIBOR"`), matching the IRS
    /// projection's `float_index.name`.
    pub fn index_name(&self) -> &str {
        &self.index.name
    }

    /// The index accrual length (e.g. 3M) — the FRA's `end = start ⊕ index_period`.
    pub fn index_period(&self) -> Period {
        self.index.tenor
    }

    /// Accrual day-count.
    pub fn day_count(&self) -> DayCountFraction {
        self.index.day_count
    }
}

/// One leg of a single-currency tenor-basis swap (a floating leg projecting one
/// index). Carries the index's name and registry code (the code is the
/// forward-curve key), the leg frequency, the day-count, and the schedule
/// conventions needed to generate the leg to a maturity.
#[derive(Clone)]
pub struct TenorBasisLeg {
    /// The index name (e.g. `"EURIBOR"`), which two tenors of one index share;
    /// the forward curve is keyed by [`index_code`](Self::index_code), not by it.
    pub index_name: String,
    /// The index's registry code (`"EUR-EURIBOR-3M"`) — the key a market stores
    /// the projection curve under, and the one a swap declares.
    pub index_code: String,
    /// Coupon frequency.
    pub frequency: Frequency,
    /// Accrual day-count.
    pub day_count: DayCountFraction,
    /// Schedule calendar.
    pub calendar: Arc<dyn Calendar>,
    /// Business-day convention.
    pub business_day_convention: BusinessDayConvention,
    /// Roll convention.
    pub roll: RollConvention,
    /// Business-day convention this leg's **payment** date rolls under,
    /// separate from the convention its schedule is generated with.
    ///
    /// On the leg rather than on the template, because a basis swap is the
    /// instrument whose two sides follow different markets by construction: a
    /// fixed-versus-floating swap takes one payment convention and a
    /// float-float one takes two.
    ///
    /// `None` — every registered template — leaves the payment on the
    /// unadjusted accrual end. That is this library's stance everywhere, rather
    /// than falling back to the leg's own schedule convention.
    pub payment_convention: Option<BusinessDayConvention>,
    /// Payment lag: accrual end → pay date, in business days on the payment
    /// calendar. Zero pays at the accrual end.
    pub payment_lag: Period,
    /// Calendar the payment lag rolls on; `None` defaults to this leg's
    /// schedule `calendar`.
    pub payment_calendar: Option<Arc<dyn Calendar>>,
}

impl TenorBasisLeg {
    /// The calendar this leg's payments roll on: its own when set, else the
    /// calendar its schedule is generated over.
    #[must_use]
    pub fn payment_calendar_or_schedule(&self) -> Arc<dyn Calendar> {
        self.payment_calendar
            .clone()
            .unwrap_or_else(|| self.calendar.clone())
    }

    /// This leg rolling its payments under `convention`.
    #[must_use]
    pub fn with_payment_convention(mut self, convention: BusinessDayConvention) -> Self {
        self.payment_convention = Some(convention);
        self
    }

    /// This leg paying `days` business days after each accrual end.
    #[must_use]
    pub fn with_payment_lag(mut self, days: i32) -> Self {
        self.payment_lag = Period::new(days, crate::statics::time::period::PeriodUnit::Day);
        self
    }

    /// This leg rolling its payment lag on `calendar` rather than its
    /// schedule's.
    #[must_use]
    pub fn with_payment_calendar(mut self, calendar: Arc<dyn Calendar>) -> Self {
        self.payment_calendar = Some(calendar);
        self
    }
}

/// The conventions of a single-currency tenor-basis swap (a `type = "TenorBasis"`
/// projection pillar): a spread leg projecting one index against a base leg projecting
/// another, with the quoted basis spread on the spread leg. It pins the **spread
/// index's forward curve** against the base index's (an available peer forward); the
/// two legs' index codes are their forward-curve keys, so 3M and 6M EURIBOR are
/// distinct. It carries no quote — the
/// basis spread fills a recipe pillar hole — only the two legs' conventions.
#[derive(Clone)]
pub struct TenorBasisTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// The spread (pinned) leg — the index whose forward curve is solved.
    pub spread: TenorBasisLeg,
    /// The base (peer) leg — the index whose forward curve must be available.
    pub base: TenorBasisLeg,
}

/// The funding-leg shape of a total return swap template.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrsFundingShape {
    /// Floating funding: a projected index plus the agreed spread.
    Float,
    /// Fixed funding: the agreed spread paid as a flat fixed rate.
    Fixed,
}

/// The conventions of a bond **total return swap** template. Carries the funding
/// shape, funding currency (default USD), optional projection index, reset
/// frequency, and funding day-count; the reference bond and agreed spread are
/// supplied when the trade is built.
#[derive(Clone)]
pub struct TrsTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// Funding-leg shape (float vs fixed).
    pub funding_shape: TrsFundingShape,
    /// Funding-leg currency (default `"USD"`).
    pub funding_currency: String,
    /// Funding-leg projection index name; `None` ⇒ single-curve funding.
    pub funding_index: Option<String>,
    /// Funding-leg accrual day-count.
    pub funding_day_count: DayCountFraction,
    /// Reset (and funding-coupon) frequency.
    pub reset_frequency: Frequency,
}

/// The swap a [`SwaptionTemplate`] writes its option on.
///
/// A deliberately **narrow** two-arm enum rather than [`AnyTemplate`]: a swaption is
/// an option on a swap, and admitting the full union would let a swaption be
/// declared on a CDS or a bond template — nonsense the type system should refuse.
/// The two arms mirror the two swap types
/// [`SwaptionUnderlying`](crate::instruments::swaptions::SwaptionUnderlying)
/// is implemented for.
#[derive(Clone)]
#[non_exhaustive]
pub enum SwaptionUnderlyingTemplate {
    /// An OIS (fixed vs compounded RFR) underlying — the post-LIBOR market.
    Ois(OisTemplate),
    /// A vanilla IBOR (fixed vs term float) underlying.
    Vanilla(SwapTemplate),
}

/// A swaption template: an option on a swap whose conventions come from an existing
/// swap template.
///
/// **Conventions only — no expiry.** The option expiry is a *deal term*, not a
/// convention: a USD-SOFR swaption's conventions are the same whether it is 1Y5Y or
/// 5Y10Y. The spelling is a [`ForwardTenor`](crate::ForwardTenor), whose
/// `<forward-start><tenor>` grammar is parsed once for every builder that takes
/// it — so the expiry *is* the underlying's forward start, one quantity rather
/// than two that must be kept consistent. Putting an expiry here would also make
/// the registry combinatorial (markets × expiries).
///
/// The underlying's conventions are **composed, not restated**, so calendars, day
/// counts and frequencies keep one definition per market in `templates::irs`.
#[derive(Clone)]
pub struct SwaptionTemplate {
    /// Template name (doubles as the registry code).
    pub name: String,
    /// The underlying swap's conventions.
    pub underlying: SwaptionUnderlyingTemplate,
    /// Payer or receiver — the option's direction.
    pub kind: crate::statics::conventions::Side,
}

impl SwaptionTemplate {
    /// The underlying's currency — the discount and vol-surface key.
    pub fn currency(&self) -> &str {
        match &self.underlying {
            SwaptionUnderlyingTemplate::Ois(t) => &t.index.currency,
            SwaptionUnderlyingTemplate::Vanilla(t) => &t.float_index.currency,
        }
    }
}

/// A convention template tagged by its product group. The product builders
/// accept any `Into<AnyTemplate>`, and the registry resolves a code to one.
#[derive(Clone)]
// The variants are the template registry's own types and every one is matched
// by the resolver and the product façade. Boxing the largest to even the layout
// would put an indirection on the hot construction path and change every `From`
// impl and match arm for a size difference that is paid once per construction.
#[allow(clippy::large_enum_variant)]
#[non_exhaustive]
pub enum AnyTemplate {
    /// An OIS (fixed vs compounded RFR) template.
    Ois(OisTemplate),
    /// A meeting-date OIS (single inter-meeting-window bullet) template.
    MeetingOis(MeetingOisTemplate),
    /// A vanilla IBOR (fixed vs term float) template.
    Vanilla(SwapTemplate),
    /// A zero-coupon-swap template.
    Zcs(ZcsTemplate),
    /// A cross-currency swap template.
    Xccy(xccy::XccySwapTemplate),
    /// An FX-swap pillar template (cross-collateral discount-curve calibration).
    FxSwap(FxSwapTemplate),
    /// An FX vol template: how one pair's options market quotes its smile.
    FxVol(fx_vol::FxVolTemplate),
    /// A credit default swap template.
    Cds(credit::CdsTemplate),
    /// A credit index family (CDX / iTraxx) template.
    CreditIndex(credit::CreditIndexTemplate),
    /// A money-market deposit pillar template (`type = "MoneyMarket"`).
    Deposit(DepositTemplate),
    /// A rate-future pillar template (`type = "RateFuture"`).
    Future(FutureTemplate),
    /// A forward-rate-agreement projection pillar template (`type = "FRA"`).
    Fra(FraTemplate),
    /// A single-currency tenor-basis projection pillar template (`type =
    /// "TenorBasis"`).
    TenorBasis(TenorBasisTemplate),
    /// A bond total return swap template.
    Trs(TrsTemplate),
    /// An outright-bond template (settlement/quote conventions; the security
    /// itself resolves by ISIN through the `Securities`).
    Bond(bond::BondTemplate),
    /// A swaption template — an option on an OIS or vanilla swap. Its expiry is a
    /// deal term (the forward start), not a template field.
    Swaption(SwaptionTemplate),
    /// A non-deliverable FX forward template — one market's EMTA terms.
    Ndf(ndf::NdfTemplate),
    /// A non-deliverable interest rate swap template — a local swap settled
    /// in USD at its NDF's fixings.
    Nds(nds::NdsTemplate),
    /// An option on a listed bond future — one exchange contract's terms.
    FutureOption(futures_option::FutureOptionTemplate),
    /// A non-deliverable FX option template — one market's EMTA NDO terms.
    Ndo(ndo::NdoTemplate),
    /// A general-collateral repo template — one currency's money-market terms.
    Repo(repo::RepoTemplate),
    /// European option on two floating legs.
    FloatFloatSwaption(TenorBasisTemplate),
    /// Maturity-convertible fixed coupon bond.
    ConvertibleBond(contingent::ContingentBondTemplate),
    /// First-event catastrophe note.
    CatastropheBond(contingent::ContingentBondTemplate),
}

impl AnyTemplate {
    /// The family's name, as a refusal names it and the template surface
    /// reports it.
    #[must_use]
    pub fn family(&self) -> &'static str {
        self.template_family().label()
    }

    /// The family this template belongs to.
    #[must_use]
    pub fn template_family(&self) -> TemplateFamily {
        match self {
            AnyTemplate::Ois(_) => TemplateFamily::Ois,
            AnyTemplate::MeetingOis(_) => TemplateFamily::MeetingOis,
            AnyTemplate::Vanilla(_) => TemplateFamily::Vanilla,
            AnyTemplate::Zcs(_) => TemplateFamily::Zcs,
            AnyTemplate::Xccy(_) => TemplateFamily::Xccy,
            AnyTemplate::FxSwap(_) => TemplateFamily::FxSwap,
            AnyTemplate::FxVol(_) => TemplateFamily::FxVol,
            AnyTemplate::Cds(_) => TemplateFamily::Cds,
            AnyTemplate::CreditIndex(_) => TemplateFamily::CreditIndex,
            AnyTemplate::Deposit(_) => TemplateFamily::Deposit,
            AnyTemplate::Future(_) => TemplateFamily::Future,
            AnyTemplate::Fra(_) => TemplateFamily::Fra,
            AnyTemplate::TenorBasis(_) => TemplateFamily::TenorBasis,
            AnyTemplate::Trs(_) => TemplateFamily::Trs,
            AnyTemplate::Bond(_) => TemplateFamily::Bond,
            AnyTemplate::Swaption(_) => TemplateFamily::Swaption,
            AnyTemplate::Ndf(_) => TemplateFamily::Ndf,
            AnyTemplate::Nds(_) => TemplateFamily::Nds,
            AnyTemplate::FutureOption(_) => TemplateFamily::FutureOption,
            AnyTemplate::Ndo(_) => TemplateFamily::Ndo,
            AnyTemplate::Repo(_) => TemplateFamily::Repo,
            AnyTemplate::FloatFloatSwaption(_) => TemplateFamily::FloatFloatSwaption,
            AnyTemplate::ConvertibleBond(_) => TemplateFamily::ConvertibleBond,
            AnyTemplate::CatastropheBond(_) => TemplateFamily::CatastropheBond,
        }
    }

    /// This NDS or non-deliverable cross-currency template settling in
    /// `code` — see [`NdsTemplate::with_settlement_currency`](nds::NdsTemplate::with_settlement_currency)
    /// and [`XccySwapTemplate::with_settlement_currency`](xccy::XccySwapTemplate::with_settlement_currency).
    ///
    /// # Errors
    /// [`xccy::XccyTemplateError::NoSettlement`] for any other family, naming
    /// it; [`xccy::XccyTemplateError::Deliverable`] on a deliverable
    /// cross-currency template.
    pub fn with_settlement_currency(self, code: &str) -> Result<Self, xccy::XccyTemplateError> {
        match self {
            AnyTemplate::Nds(t) => Ok(AnyTemplate::Nds(t.with_settlement_currency(code))),
            AnyTemplate::Xccy(t) => Ok(AnyTemplate::Xccy(t.with_settlement_currency(code)?)),
            other => Err(xccy::XccyTemplateError::NoSettlement {
                family: other.family(),
            }),
        }
    }

    /// This cross-currency template exchanging its notional at the start as
    /// well as the end, or, with `false`, at the end alone — see
    /// [`XccySwapTemplate::with_initial_exchange`](xccy::XccySwapTemplate::with_initial_exchange).
    ///
    /// # Errors
    /// [`xccy::XccyTemplateError::NotCrossCurrency`] for a template of
    /// another family, naming it, and
    /// [`xccy::XccyTemplateError::InitialExchangeOnResetting`] on a resetting
    /// one.
    pub fn with_initial_exchange(self, initial: bool) -> Result<Self, xccy::XccyTemplateError> {
        match self {
            AnyTemplate::Xccy(t) => Ok(AnyTemplate::Xccy(t.with_initial_exchange(initial)?)),
            other => Err(xccy::XccyTemplateError::NotCrossCurrency {
                family: other.family(),
            }),
        }
    }
}

impl From<OisTemplate> for AnyTemplate {
    fn from(t: OisTemplate) -> Self {
        AnyTemplate::Ois(t)
    }
}
impl From<ZcsTemplate> for AnyTemplate {
    fn from(t: ZcsTemplate) -> Self {
        AnyTemplate::Zcs(t)
    }
}
impl From<MeetingOisTemplate> for AnyTemplate {
    fn from(t: MeetingOisTemplate) -> Self {
        AnyTemplate::MeetingOis(t)
    }
}
impl From<SwapTemplate> for AnyTemplate {
    fn from(t: SwapTemplate) -> Self {
        AnyTemplate::Vanilla(t)
    }
}
impl From<xccy::XccySwapTemplate> for AnyTemplate {
    fn from(t: xccy::XccySwapTemplate) -> Self {
        AnyTemplate::Xccy(t)
    }
}
impl From<nds::NdsTemplate> for AnyTemplate {
    fn from(t: nds::NdsTemplate) -> Self {
        AnyTemplate::Nds(t)
    }
}
impl From<ndf::NdfTemplate> for AnyTemplate {
    fn from(t: ndf::NdfTemplate) -> Self {
        AnyTemplate::Ndf(t)
    }
}
impl From<FxSwapTemplate> for AnyTemplate {
    fn from(t: FxSwapTemplate) -> Self {
        AnyTemplate::FxSwap(t)
    }
}
impl From<fx_vol::FxVolTemplate> for AnyTemplate {
    fn from(t: fx_vol::FxVolTemplate) -> Self {
        AnyTemplate::FxVol(t)
    }
}
impl From<credit::CdsTemplate> for AnyTemplate {
    fn from(t: credit::CdsTemplate) -> Self {
        AnyTemplate::Cds(t)
    }
}
impl From<credit::CreditIndexTemplate> for AnyTemplate {
    fn from(t: credit::CreditIndexTemplate) -> Self {
        AnyTemplate::CreditIndex(t)
    }
}
impl From<DepositTemplate> for AnyTemplate {
    fn from(t: DepositTemplate) -> Self {
        AnyTemplate::Deposit(t)
    }
}
impl From<FutureTemplate> for AnyTemplate {
    fn from(t: FutureTemplate) -> Self {
        AnyTemplate::Future(t)
    }
}
impl From<FraTemplate> for AnyTemplate {
    fn from(t: FraTemplate) -> Self {
        AnyTemplate::Fra(t)
    }
}
impl From<TenorBasisTemplate> for AnyTemplate {
    fn from(t: TenorBasisTemplate) -> Self {
        AnyTemplate::TenorBasis(t)
    }
}
impl From<TrsTemplate> for AnyTemplate {
    fn from(t: TrsTemplate) -> Self {
        AnyTemplate::Trs(t)
    }
}
impl From<bond::BondTemplate> for AnyTemplate {
    fn from(t: bond::BondTemplate) -> Self {
        AnyTemplate::Bond(t)
    }
}
impl From<SwaptionTemplate> for AnyTemplate {
    fn from(t: SwaptionTemplate) -> Self {
        AnyTemplate::Swaption(t)
    }
}

/// One registry row: the template's product group, accessor name, code, and
/// constructor (wrapping its [`AnyTemplate`]).
pub struct TemplateEntry {
    /// Product group (`"irs"`, …).
    pub group: &'static str,
    /// Accessor name (e.g. `"usd_sofr"`).
    pub name: &'static str,
    /// Resolution code (e.g. `"USD-SOFR-OIS"`).
    pub code: &'static str,
    /// Constructs the template, wrapped in its [`AnyTemplate`].
    pub make: fn() -> AnyTemplate,
}

/// Declares a group of templates sharing one builder: per entry, emits a typed
/// accessor `pub fn <name>() -> <ty>` (calling `<builder>(<code>, <args…>)`, so the
/// code doubles as the template name with no duplication) and a row in the group's
/// `static` table. The schema lives in the builder; this macro only wires
/// name/code/args and tags the variant.
macro_rules! templates {
    (
        group = $group:literal,
        variant = $variant:ident,
        ty = $ty:ty,
        builder = $builder:path,
        table = $table:ident,
        { $( $name:ident = $code:literal => ( $($arg:expr),* $(,)? ) ),* $(,)? }
    ) => {
        $(
            #[doc = concat!("`", $code, "` template.")]
            pub fn $name() -> $ty { $builder($code, $($arg),*) }
        )*

        /// Registry rows for this template group.
        pub static $table: &[$crate::statics::templates::TemplateEntry] = &[
            $(
                $crate::statics::templates::TemplateEntry {
                    group: $group,
                    name: stringify!($name),
                    code: $code,
                    make: || $crate::statics::templates::AnyTemplate::$variant($name()),
                },
            )*
        ];
    };
}

pub mod contingent;
pub mod irs;
pub mod registry;

/// Outright-bond templates: market settlement/quote conventions for held bonds.
pub mod bond;
pub mod credit;
/// Options on listed bond futures: one template per exchange contract.
pub mod futures_option;
/// FX-swap templates: the pillars of cross-collateral discount curves.
pub mod fx;
/// FX vol templates: how one pair's options market quotes its smile.
pub mod fx_vol;
pub use fx_vol::FxVolTemplate;
/// Money-market templates: deposits (`MoneyMarket`) and rate futures (`RateFuture`).
pub mod mm;
pub mod ndf;
/// Non-deliverable FX option templates: one per EMTA NDO template.
pub mod ndo;
pub mod nds;
/// General-collateral repo templates.
pub mod repo;
/// Swaption templates: which swap the option is written on, and its side.
pub mod swaption;
pub mod trs;
pub mod xccy;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::time::period::PeriodUnit;

    #[test]
    fn usd_sofr_ois_is_populated() {
        let t = irs::usd_sofr();
        assert_eq!(t.fixed_day_count, DayCountFraction::Act360);
        assert_eq!(t.fixed_frequency, Frequency::Annual);
        assert_eq!(t.index.currency, "USD");
        assert_eq!(t.spot_lag, Period::new(2, PeriodUnit::Day));
        assert!(!t.end_of_month);
    }

    #[test]
    fn swap_template_carries_conventions() {
        let t = irs::eur_euribor_3m();
        assert_eq!(t.float_frequency, Frequency::Quarterly);
        assert_eq!(t.float_index.tenor.to_string(), "3M");
        assert_eq!(t.spot_lag, Period::new(2, PeriodUnit::Day));
    }

    #[test]
    fn templates_embed_real_jurisdiction_calendars() {
        // The calendar is resolved from the entry's center code, not a
        // weekend-only placeholder.
        assert_eq!(irs::usd_sofr().calendar.name(), "USNY.SOFR");
        assert_eq!(irs::eur_estr().calendar.name(), "EUTA");
        assert_eq!(irs::gbp_sonia().calendar.name(), "GBLO");
        assert_eq!(irs::eur_euribor_3m().calendar.name(), "EUTA");
    }

    // Swap and CDS templates express payment
    // lag and payment calendar.
    #[test]
    fn payment_calendar_defaults_to_schedule_calendar() {
        let t = irs::usd_sofr();
        assert!(t.payment_calendar.is_none());
        assert_eq!(t.payment_calendar_or_schedule().name(), t.calendar.name());
    }

    #[test]
    fn explicit_payment_calendar_wins() {
        let t = irs::usd_sofr().with_payment_calendar(crate::statics::calendars::center("GBLO"));
        assert_eq!(t.payment_calendar_or_schedule().name(), "GBLO");
        assert_eq!(t.calendar.name(), "USNY.SOFR");
    }

    // The payment-lag *values* are reference data and belong to this layer;
    // how a lag maps onto a cashflow adjustment is the cashflow layer's.
    #[test]
    fn payment_lag_conventions_are_declared() {
        // SONIA is the zero-lag convention; SOFR ships the verified 2bd lag.
        let t = irs::gbp_sonia();
        assert_eq!(t.payment_lag, Period::new(0, PeriodUnit::Day));
        let sofr = irs::usd_sofr();
        assert_eq!(sofr.payment_lag, Period::new(2, PeriodUnit::Day));
    }

    #[test]
    fn builder_overrides_change_only_the_targeted_convention() {
        let base = irs::usd_sofr();
        let modified = irs::usd_sofr().with_spot_lag(0).with_payment_lag(0);
        assert_eq!(modified.spot_lag, Period::new(0, PeriodUnit::Day));
        assert_eq!(modified.payment_lag, Period::new(0, PeriodUnit::Day));
        assert_eq!(modified.fixed_day_count, base.fixed_day_count);
        assert_eq!(modified.fixed_frequency, base.fixed_frequency);
        assert_eq!(modified.calendar.name(), base.calendar.name());
        assert_eq!(
            modified.business_day_convention,
            base.business_day_convention
        );
        assert_eq!(modified.end_of_month, base.end_of_month);

        let swap = irs::eur_euribor_3m().with_payment_lag(1);
        assert_eq!(swap.payment_lag, Period::new(1, PeriodUnit::Day));
        assert_eq!(swap.spot_lag, irs::eur_euribor_3m().spot_lag);
    }

    #[test]
    fn starter_set_resolves() {
        assert_eq!(irs::eur_estr().index.currency, "EUR");
        assert_eq!(irs::gbp_sonia().spot_lag, Period::new(0, PeriodUnit::Day));
        assert_eq!(
            irs::gbp_sonia().fixed_day_count,
            DayCountFraction::Act365Fixed
        );
    }

    #[test]
    fn registry_codes_unique_and_round_trip() {
        let codes = registry::codes();
        // Building each template also exercises its center + index resolution,
        // so a bad wiring panics here.
        let mut seen = std::collections::HashSet::new();
        for (_, _, code) in &codes {
            assert!(seen.insert(*code), "duplicate template code: {code}");
            assert!(
                registry::lookup(code).is_some(),
                "code does not resolve: {code}"
            );
        }
    }

    #[test]
    fn onboarded_irs_templates_resolve_with_real_calendars() {
        // A representative onboarded OIS template: semiannual CAD CORRA on the
        // Canadian calendar.
        let corra = irs::cad_corra();
        assert_eq!(corra.fixed_frequency, Frequency::SemiAnnual);
        assert_eq!(corra.index.currency, "CAD");
        assert_eq!(corra.calendar.name(), "CATO");
        // A representative onboarded vanilla template on a joint calendar.
        let cnh = irs::cnh_hibor_3m();
        assert_eq!(cnh.float_index.currency, "CNH");
        assert_ne!(cnh.calendar.name(), "WeekendsOnly");
        // Every onboarded accessor agrees with its registry code.
        match registry::lookup("JPY-TONA-OIS") {
            Some(AnyTemplate::Ois(t)) => assert_eq!(t.name, irs::jpy_tona().name),
            _ => panic!("JPY-TONA-OIS did not resolve to an OIS template"),
        }
    }

    #[test]
    fn onshore_cny_templates_generate_forward() {
        use crate::statics::conventions::DateGenerationRule;
        // SHIFON is a forward-generated bullet OIS (single payment at maturity).
        let shifon = irs::cny_shifon();
        assert_eq!(shifon.date_generation, DateGenerationRule::Forward);
        assert_eq!(shifon.fixed_frequency, Frequency::Once);
        // SHIBOR-3M is a forward-generated vanilla IBOR swap.
        assert_eq!(
            irs::cny_shibor_3m().date_generation,
            DateGenerationRule::Forward
        );
        // The G10 default stays backward.
        assert_eq!(
            irs::usd_sofr().date_generation,
            DateGenerationRule::Backward
        );
    }

    #[test]
    fn every_product_group_is_populated() {
        use std::collections::HashSet;
        let groups: HashSet<&str> = registry::codes().iter().map(|(g, _, _)| *g).collect();
        assert!(groups.contains("irs"));
        assert!(groups.contains("xccy"));
        assert!(groups.contains("credit"));
        // `fx` carries FX-swap pillar templates (cross-collateral discounting).
        assert!(groups.contains("fx"));
    }

    #[test]
    fn fra_accessor_and_registry_agree() {
        // The FRA accessor (in the mm group — a front-end curve pillar, like
        // deposits/futures) resolves the same template as its code, carrying the
        // index conventions (forward-curve name + accrual period) from the index
        // registry.
        let t = mm::eur_euribor_3m_fra();
        assert_eq!(t.index_name(), "EURIBOR");
        assert_eq!(t.index_period().to_string(), "3M");
        match registry::lookup("EUR-EURIBOR-3M-FRA") {
            Some(AnyTemplate::Fra(r)) => assert_eq!(r.name, t.name),
            _ => panic!("EUR-EURIBOR-3M-FRA did not resolve to a FRA template"),
        }
    }

    #[test]
    fn tenor_basis_template_resolves_by_code_with_two_distinct_legs() {
        // A tenor-basis accessor resolves the same template as its code, carrying
        // distinct spread-leg and base-leg conventions with different index names.
        let t = irs::eur_estr_euribor_basis();
        assert_eq!(t.spread.index_name, "ESTR");
        assert_eq!(t.base.index_name, "EURIBOR");
        assert_ne!(
            t.spread.index_name, t.base.index_name,
            "distinct-named legs"
        );
        match registry::lookup("EUR-ESTR-EURIBOR-BASIS") {
            Some(AnyTemplate::TenorBasis(r)) => {
                assert_eq!(r.name, t.name);
                assert_eq!(r.spread.index_name, "ESTR");
                assert_eq!(r.base.index_name, "EURIBOR");
            }
            _ => panic!("EUR-ESTR-EURIBOR-BASIS did not resolve to a TenorBasis template"),
        }
    }

    #[test]
    fn accessor_and_registry_agree() {
        match registry::lookup("USD-SOFR-OIS") {
            Some(AnyTemplate::Ois(t)) => assert_eq!(t.name, irs::usd_sofr().name),
            _ => panic!("USD-SOFR-OIS did not resolve to an OIS template"),
        }
        match registry::lookup("EUR-EURIBOR-3M-IRS") {
            Some(AnyTemplate::Vanilla(t)) => assert_eq!(t.name, irs::eur_euribor_3m().name),
            _ => panic!("EUR-EURIBOR-3M-IRS did not resolve to a vanilla template"),
        }
    }
}

/// The family a template belongs to: which product its conventions draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TemplateFamily {
    /// OIS templates.
    Ois,
    /// Meeting-date OIS templates.
    MeetingOis,
    /// IRS templates.
    Vanilla,
    /// Zero-coupon swap templates.
    Zcs,
    /// Cross-currency swap templates.
    Xccy,
    /// FX swap templates.
    FxSwap,
    /// FX vol templates.
    FxVol,
    /// CDS templates.
    Cds,
    /// Credit index templates.
    CreditIndex,
    /// Deposit templates.
    Deposit,
    /// Rate future templates.
    Future,
    /// FRA templates.
    Fra,
    /// Tenor basis swap templates.
    TenorBasis,
    /// Total return swap templates.
    Trs,
    /// Bond templates.
    Bond,
    /// Swaption templates.
    Swaption,
    /// NDF templates.
    Ndf,
    /// NDS templates.
    Nds,
    /// Bond future option templates.
    FutureOption,
    /// NDO templates.
    Ndo,
    /// Repo templates.
    Repo,
    /// Float-float swaption templates.
    FloatFloatSwaption,
    /// Convertible bond templates.
    ConvertibleBond,
    /// Catastrophe bond templates.
    CatastropheBond,
}

impl_vocabulary! {
    TemplateFamily, "template family";
    Ois => "ois";
    MeetingOis => "meeting_ois", ["meeting-date OIS"];
    Vanilla => "irs";
    Zcs => "zero_coupon_swap";
    Xccy => "cross_currency_swap";
    FxSwap => "fx_swap";
    FxVol => "fx_vol";
    Cds => "cds";
    CreditIndex => "credit_index";
    Deposit => "deposit";
    Future => "rate_future";
    Fra => "fra";
    TenorBasis => "tenor_basis", ["tenor basis swap"];
    Trs => "total_return_swap";
    Bond => "bond";
    Swaption => "swaption";
    Ndf => "ndf";
    Nds => "nds";
    FutureOption => "bond_future_option";
    Ndo => "ndo";
    Repo => "repo";
    FloatFloatSwaption => "float_float_swaption";
    ConvertibleBond => "convertible_bond";
    CatastropheBond => "catastrophe_bond";
}

impl TemplateFamily {
    /// The family's name in prose, as a refusal names it.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Ois => "OIS",
            Self::MeetingOis => "meeting-date OIS",
            Self::Vanilla => "IRS",
            Self::Zcs => "zero-coupon swap",
            Self::Xccy => "cross-currency swap",
            Self::FxSwap => "FX swap",
            Self::FxVol => "FX vol",
            Self::Cds => "CDS",
            Self::CreditIndex => "credit index",
            Self::Deposit => "deposit",
            Self::Future => "rate future",
            Self::Fra => "FRA",
            Self::TenorBasis => "tenor basis swap",
            Self::Trs => "total return swap",
            Self::Bond => "bond",
            Self::Swaption => "swaption",
            Self::Ndf => "NDF",
            Self::Nds => "NDS",
            Self::FutureOption => "bond future option",
            Self::Ndo => "NDO",
            Self::Repo => "repo",
            Self::FloatFloatSwaption => "float-float swaption",
            Self::ConvertibleBond => "convertible bond",
            Self::CatastropheBond => "catastrophe bond",
        }
    }
}
