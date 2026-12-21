//! Interest-rate swaps and their relatives: the vanilla and overnight-indexed
//! swaps, the forward-rate agreement, the STIR future, the zero-coupon swap,
//! the tenor basis swap, the cross-currency swap and the inflation swaps.
//!
//! The template constructors (`from_template`) read the template conventions and
//! the index registry and place dates the conventional way: the spot from the
//! template's lag, tenors and periods advanced on the template calendar,
//! schedules generated in the template's declared direction.

use std::sync::Arc;

use jiff::civil::Date;

use crate::cashflows::coupons::{
    AnyCoupon, Direction, FixingWindow, MultiResetCoupon, OvernightCoupon, Reset, ResetCompounding,
};
use crate::cashflows::legs::{
    Accumulation, Conversion, Leg, LegTerms, NonDeliverable, NonDeliverableError, PaymentRule,
    accumulated_fixed_leg, accumulated_float_leg, ibor_leg_on_index,
};
use crate::core::vocabulary::impl_vocabulary;
use crate::curves::discount::CurveError;
use crate::market::context::CollateralSpec;
use crate::statics::calendars::Calendar;
use crate::statics::conventions::{AccrualCompounding, StubPeriodType};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::{AnyIndex, registry as index_registry};
use crate::statics::money::Currency;
use crate::statics::schedules::Schedule;
use crate::statics::templates::{
    FraTemplate, FutureTemplate, TenorBasisLeg, TenorBasisTemplate, ZcsTemplate,
    spot_effective_date,
};
use crate::statics::time::period::{Period, PeriodUnit};

/// The unadjusted effective and termination dates a swap was generated from —
/// what its dated constructor takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StatedDates {
    /// The first accrual date, before adjustment.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub effective: Date,
    /// The last accrual date, before adjustment.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub termination: Date,
}

/// A fixed-versus-IBOR swap.
///
/// Two compiled legs and the identifiers naming what they are priced against.
/// The fixed rate is not stored here separately: it is already on every coupon
/// of the fixed leg, and holding it twice invites the two to disagree.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VanillaSwap {
    /// The fixed leg.
    pub fixed: Leg,
    /// The floating leg.
    pub floating: Leg,
    /// The swap's currency.
    pub currency: Currency,
    /// The projection index the floating leg resets against.
    pub index: String,
    /// What the swap is collateralised against.
    pub collateral: CollateralSpec,
    /// The unadjusted dates the swap's schedule was generated from, where it
    /// was built from dates rather than assembled from legs. A swap rebuilt
    /// from them generates the same schedule, which its adjusted accrual
    /// dates would not promise: a rolled termination can generate a stub.
    pub stated_dates: Option<StatedDates>,
    /// For a non-deliverable swap, the key of its own currency's discount
    /// curve under the settlement currency's collateral — the curve its
    /// payments convert at the parity forward on; `None` for a swap paid in
    /// its own currency.
    pub foreign_collateral: Option<CollateralSpec>,
    /// Every index the floating leg reads besides `index`, each once in the
    /// order read — the tenors an ISDA 2006 §8.3 interpolated stub blends.
    /// Derived from the leg in [`new`](Self::new) and owned here, so the
    /// swap's declaration can borrow them: the first as its second
    /// projection, the rest as its projection basket.
    others: Vec<String>,
}

/// Both legs of a swap made non-deliverable in `settlement`, with the
/// collateral the converted payments discount on and the foreign key their
/// forward reads.
fn non_deliverable_legs(
    fixed: Leg,
    floating: Leg,
    currency: Currency,
    settlement: Currency,
    fx_index: &crate::marketdata::fixings::FixingSource,
    fixed_fixings: Vec<Conversion>,
    floating_fixings: Vec<Conversion>,
) -> Result<(Leg, Leg, CollateralSpec, CollateralSpec), NonDeliverableError> {
    let nd = |conversions| NonDeliverable {
        settlement,
        fx_index: fx_index.clone(),
        conversions,
    };
    Ok((
        fixed.with_non_deliverable(nd(fixed_fixings))?,
        floating.with_non_deliverable(nd(floating_fixings))?,
        CollateralSpec::Currency(settlement),
        CollateralSpec::under_csa(currency, settlement),
    ))
}

impl crate::instruments::Product for VanillaSwap {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        let mut swap = self.clone();
        swap.fixed = swap.fixed.with_fixed_rate(rate);
        Some(crate::instruments::AnyInstrument::Vanilla(swap))
    }

    /// The currency the swap pays in: its own, or the settlement currency a
    /// non-deliverable swap converts every payment into.
    fn currency(&self) -> crate::statics::money::Currency {
        self.fixed
            .non_deliverable()
            .map_or(self.currency, |nd| nd.settlement)
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        self.stated_dates.map_or_else(Vec::new, |d| {
            vec![("effective", d.effective), ("termination", d.termination)]
        })
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // Two legs, fixed then floating.
        Some(vec![&self.fixed, &self.floating])
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        crate::instruments::last_payment(&[&self.fixed, &self.floating])
    }
}

impl VanillaSwap {
    /// A swap from two compiled legs.
    ///
    /// The swap takes from the floating leg every index it reads besides
    /// `index` — both tenors of a stub interpolating two tenors unlike the
    /// leg's own — and declares each: the first as its second projection,
    /// the rest in its projection basket.
    #[must_use]
    pub fn new(
        fixed: Leg,
        floating: Leg,
        currency: Currency,
        index: impl Into<String>,
        collateral: CollateralSpec,
    ) -> Self {
        let index = index.into();
        let mut others: Vec<String> = Vec::new();
        for coupon in floating.coupons() {
            for code in coupon.indices() {
                if code != index && !others.iter().any(|o| o == code) {
                    others.push(code.to_owned());
                }
            }
        }
        Self {
            fixed,
            floating,
            currency,
            index,
            collateral,
            stated_dates: None,
            foreign_collateral: None,
            others,
        }
    }

    /// Every index the floating leg reads besides [`index`](Self::index),
    /// each once in the order read: the first is declared as the second
    /// projection, the rest in the projection basket.
    #[must_use]
    pub(crate) fn other_indices(&self) -> &[String] {
        &self.others
    }

    /// This swap settling non-deliverably in `settlement`: each leg's payments
    /// converted at the `fx_index` fixing on the matching date — one per
    /// payment, fixed leg then floating — discounted on `settlement`'s curve,
    /// the conversion's forward read off this currency's curve under
    /// `settlement` collateral.
    ///
    /// # Errors
    /// [`NonDeliverableError`] as [`Leg::with_non_deliverable`] refuses either leg.
    pub fn settled_in(
        mut self,
        settlement: Currency,
        fx_index: impl Into<crate::marketdata::fixings::FixingSource>,
        fixed_fixings: Vec<Conversion>,
        floating_fixings: Vec<Conversion>,
    ) -> Result<Self, NonDeliverableError> {
        let (fixed, floating, collateral, foreign) = non_deliverable_legs(
            self.fixed,
            self.floating,
            self.currency,
            settlement,
            &fx_index.into(),
            fixed_fixings,
            floating_fixings,
        )?;
        self.fixed = fixed;
        self.floating = floating;
        self.collateral = collateral;
        self.foreign_collateral = Some(foreign);
        Ok(self)
    }

    /// This swap stating the unadjusted dates its schedule was generated from.
    #[must_use]
    pub fn with_stated_dates(mut self, effective: Date, termination: Date) -> Self {
        self.stated_dates = Some(StatedDates {
            effective,
            termination,
        });
        self
    }
}

/// An overnight-indexed swap: fixed against a compounded overnight leg.
///
/// Structurally the same pair of legs as [`VanillaSwap`]; what differs is the
/// floating leg's coupon kind, which is the leg's business rather than the
/// swap's. It is a separate type because the two are separate products with
/// separate conventions, not because the pricing differs.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OvernightIndexedSwap {
    /// The fixed leg.
    pub fixed: Leg,
    /// The overnight-compounded leg.
    pub floating: Leg,
    /// The swap's currency.
    pub currency: Currency,
    /// The overnight index the floating leg observes.
    pub index: String,
    /// What the swap is collateralised against.
    pub collateral: CollateralSpec,
    /// The unadjusted dates the swap's schedule was generated from, where it
    /// was built from dates rather than assembled from legs. A swap rebuilt
    /// from them generates the same schedule, which its adjusted accrual
    /// dates would not promise: a rolled termination can generate a stub.
    pub stated_dates: Option<StatedDates>,
    /// For a non-deliverable swap, the key of its own currency's discount
    /// curve under the settlement currency's collateral — the curve its
    /// payments convert at the parity forward on; `None` for a swap paid in
    /// its own currency.
    pub foreign_collateral: Option<CollateralSpec>,
}

impl crate::instruments::Product for OvernightIndexedSwap {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        let mut swap = self.clone();
        swap.fixed = swap.fixed.with_fixed_rate(rate);
        Some(crate::instruments::AnyInstrument::Ois(swap))
    }

    /// The currency the swap pays in: its own, or the settlement currency a
    /// non-deliverable swap converts every payment into.
    fn currency(&self) -> crate::statics::money::Currency {
        self.fixed
            .non_deliverable()
            .map_or(self.currency, |nd| nd.settlement)
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        self.stated_dates.map_or_else(Vec::new, |d| {
            vec![("effective", d.effective), ("termination", d.termination)]
        })
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        Some(vec![&self.fixed, &self.floating])
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        crate::instruments::last_payment(&[&self.fixed, &self.floating])
    }
}

impl OvernightIndexedSwap {
    /// A swap from two compiled legs.
    #[must_use]
    pub fn new(
        fixed: Leg,
        floating: Leg,
        currency: Currency,
        index: impl Into<String>,
        collateral: CollateralSpec,
    ) -> Self {
        Self {
            fixed,
            floating,
            currency,
            index: index.into(),
            collateral,
            stated_dates: None,
            foreign_collateral: None,
        }
    }

    /// This swap settling non-deliverably in `settlement`: each leg's payments
    /// converted at the `fx_index` fixing on the matching date — one per
    /// payment, fixed leg then floating — discounted on `settlement`'s curve,
    /// the conversion's forward read off this currency's curve under
    /// `settlement` collateral.
    ///
    /// # Errors
    /// [`NonDeliverableError`] as [`Leg::with_non_deliverable`] refuses either leg.
    pub fn settled_in(
        mut self,
        settlement: Currency,
        fx_index: impl Into<crate::marketdata::fixings::FixingSource>,
        fixed_fixings: Vec<Conversion>,
        floating_fixings: Vec<Conversion>,
    ) -> Result<Self, NonDeliverableError> {
        let (fixed, floating, collateral, foreign) = non_deliverable_legs(
            self.fixed,
            self.floating,
            self.currency,
            settlement,
            &fx_index.into(),
            fixed_fixings,
            floating_fixings,
        )?;
        self.fixed = fixed;
        self.floating = floating;
        self.collateral = collateral;
        self.foreign_collateral = Some(foreign);
        Ok(self)
    }

    /// This swap stating the unadjusted dates its schedule was generated from.
    #[must_use]
    pub fn with_stated_dates(mut self, effective: Date, termination: Date) -> Self {
        self.stated_dates = Some(StatedDates {
            effective,
            termination,
        });
        self
    }
}

/// The currency an index's registry row names.
pub(crate) fn index_currency(code: &str) -> Currency {
    code.parse()
        .expect("a registered index carries an ISO currency code")
}

// --- forward-rate agreement ---------------------------------------------------

/// A forward-rate agreement: one accrual period, cash-settled at its start.
///
/// The fixing date is a stored contract term, as an NDF's is: computed once
/// from the index's lag and calendar by [`from_template`](Self::from_template),
/// and compared with the valuation date at pricing to decide whether the
/// published fixing or the projected forward is the contract's rate.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ForwardRateAgreement {
    /// The term index the contract fixes on, by registry code.
    pub index: String,
    /// The contract's currency.
    pub currency: Currency,
    /// What the settlement is discounted against.
    pub collateral: CollateralSpec,
    /// Accrual start — also the settlement date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// The date the contract's rate is fixed on.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub fixing_date: Date,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The notional.
    pub notional: f64,
    /// The struck (contract) rate, as a decimal.
    pub struck_rate: f64,
    /// `+1` pays the struck rate and receives the index — long the rate, the
    /// same orientation as a payer swap; `−1` the reverse.
    pub side: crate::statics::conventions::Side,
}

impl crate::instruments::Product for ForwardRateAgreement {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        Some(crate::instruments::AnyInstrument::Fra(Self {
            struck_rate: rate,
            ..self.clone()
        }))
    }

    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        vec![
            ("accrual_start", self.accrual_start),
            ("accrual_end", self.accrual_end),
            ("fixing_date", self.fixing_date),
        ]
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        Some(self.accrual_end)
    }
}

/// The contract terms of a [`ForwardRateAgreement`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug, PartialEq)]
pub struct ForwardRateAgreementTerms {
    /// The index the floating rate fixes on.
    pub index: String,
    /// The currency the FRA settles in.
    pub currency: Currency,
    /// The start of the accrual period.
    pub accrual_start: Date,
    /// The end of the accrual period.
    pub accrual_end: Date,
    /// The date the index fixes.
    pub fixing_date: Date,
    /// The day count the period accrues on.
    pub day_count: DayCountFraction,
    /// The notional, in `currency`.
    pub notional: f64,
    /// The contract rate, a decimal.
    pub struck_rate: f64,
}

impl ForwardRateAgreement {
    /// A FRA paying the struck rate, collateralised in its own currency.
    #[must_use]
    pub fn new(terms: ForwardRateAgreementTerms) -> Self {
        let ForwardRateAgreementTerms {
            index,
            currency,
            accrual_start,
            accrual_end,
            fixing_date,
            day_count,
            notional,
            struck_rate,
        } = terms;
        Self {
            index,
            currency,
            collateral: CollateralSpec::Currency(currency),
            accrual_start,
            accrual_end,
            fixing_date,
            day_count,
            notional,
            struck_rate,
            side: crate::statics::conventions::Side::Payer,
        }
    }

    /// A FRA from its template: the accrual starts at the spot date (the
    /// valuation advanced by the index's fixing lag) advanced by
    /// `forward_start`, and ends one index period later; the fixing date is
    /// the start less the fixing lag. A `6x9` is `forward_start = 6M`.
    #[must_use]
    pub fn from_template(
        template: &FraTemplate,
        valuation: Date,
        forward_start: Option<Period>,
        notional: f64,
        struck_rate: f64,
    ) -> Self {
        let bdc = template.business_day_convention;
        let spot_lag = Period::new(i32::from(template.index.fixing_lag_days), PeriodUnit::Day);
        let spot = spot_effective_date(&template.calendar, valuation, spot_lag, bdc);
        let start = match forward_start {
            Some(period) => template.calendar.advance(spot, period, bdc, false),
            None => spot,
        };
        let end = template
            .calendar
            .advance(start, template.index_period(), bdc, false);
        Self::new(ForwardRateAgreementTerms {
            index: template.index.code(),
            currency: index_currency(&template.index.currency),
            accrual_start: start,
            accrual_end: end,
            fixing_date: template.index.fixing_date(start),
            day_count: template.day_count(),
            notional,
            struck_rate,
        })
    }

    /// The side receiving the struck rate.
    #[must_use]
    pub fn with_side(mut self, side: crate::statics::conventions::Side) -> Self {
        self.side = side;
        self
    }

    /// The accrual year fraction.
    #[must_use]
    pub fn year_fraction(&self) -> f64 {
        self.day_count
            .year_fraction(self.accrual_start, self.accrual_end)
    }
}

// --- STIR future ---------------------------------------------------------------

/// A short-term interest-rate futures position.
///
/// Two conventions are easy to get wrong in ways that look right. **The
/// payoff is undiscounted**: a daily-margined future settles variation margin
/// in immediate money, so the declared discount curve does not enter its
/// value, and its risk carries no discount row. **The payoff scale comes from
/// the contract specification, never from the accrual day count**: the
/// exchange fixes a contract's basis-point value, so `day_count` prices the
/// rate and `contract_accrual` scales the payoff.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RateFuture {
    /// The contract's currency.
    pub currency: Currency,
    /// The declared collateral — carried for booking uniformity; unused by
    /// the payoff.
    pub collateral: CollateralSpec,
    /// The projection index the contract's rate is read from, by registry
    /// code.
    pub index: String,
    /// Contract accrual start.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_start: Date,
    /// Contract accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub accrual_end: Date,
    /// The day count the **rate** is computed under. Not the payoff scale.
    pub day_count: DayCountFraction,
    /// Contracts held.
    pub contracts: f64,
    /// The published contract notional. Sizes the position for reporting; it
    /// does not scale the payoff on its own.
    pub contract_notional: f64,
    /// The contract's **fixed** period fraction (exactly 0.25 for a quarterly
    /// contract). With `contract_notional` this fixes the payoff scale.
    pub contract_accrual: f64,
    /// The traded price, `100 − traded rate`.
    pub traded_price: f64,
    /// The exogenous convexity adjustment, applied as
    /// `futures rate = forward + adjustment` — the orientation a futures
    /// quote calibrates under, so a position marks against the curve its
    /// quote built.
    pub convexity_adjustment: f64,
    /// Whether the convexity is modelled under Hull–White rather than stated:
    /// the futures rate follows from the forward by `1 + τF_fut = (1 +
    /// τF_fwd)·e^Λ` on the currency's Hull–White parameters — for an
    /// overnight contract, from the strip, compounded in arrears or print by
    /// print — and `convexity_adjustment` is unread.
    pub hull_white_convexity: bool,
    /// `+1` long — receives the rate implied by the price, gains when rates
    /// fall; `−1` short.
    pub position: crate::core::sides::Position,
    /// The daily strip the contract settles on, for a future on an overnight
    /// index, carried as a unit-notional coupon so the future's rate is the
    /// coupon's rate: realised days from the fixings, today's if it has
    /// printed, the rest projected. An [`OvernightCoupon`] for a compounded
    /// contract, a [`MultiResetCoupon`] of daily prints for an averaged one;
    /// `None` for a contract on a term rate, which settles on one forward over
    /// the accrual.
    pub overnight: Option<AnyCoupon>,
}

impl crate::instruments::Product for RateFuture {
    /// Re-struck at the futures rate `rate`: the traded price `100 − 100·rate`.
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        let mut future = self.clone();
        future.traded_price = 100.0 - 100.0 * rate;
        Some(crate::instruments::AnyInstrument::RateFuture(future))
    }

    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        vec![
            ("accrual_start", self.accrual_start),
            ("accrual_end", self.accrual_end),
        ]
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        Some(self.accrual_end)
    }
}

/// Why a listed rate-future contract could not be booked.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RateFutureError {
    /// A quarterly template was asked for a month off its March–June–
    /// September–December cycle.
    OffCycleMonth {
        /// The template's code.
        template: String,
        /// The month asked for, 1–12.
        month: u32,
    },
    /// The delivery year and month name no date.
    NoSuchMonth {
        /// The year asked for.
        year: i32,
        /// The month asked for.
        month: u32,
    },
}

impl std::fmt::Display for RateFutureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RateFutureError::OffCycleMonth { template, month } => write!(
                f,
                "{template} lists March, June, September and December contracts; month {month} is off its cycle"
            ),
            RateFutureError::NoSuchMonth { year, month } => {
                write!(f, "{year}-{month:02} is not a month")
            }
        }
    }
}

impl std::error::Error for RateFutureError {}

impl FutureTemplate {
    /// The reference period of the listed contract for a delivery month —
    /// the IMM quarter starting on the delivery month's third Wednesday, or
    /// the calendar month itself — the period
    /// [`RateFuture::for_contract`] settles over.
    ///
    /// # Errors
    /// [`RateFutureError`] for a month off a quarterly template's cycle, or a
    /// year and month that name no date.
    pub fn reference_period(&self, year: i32, month: u32) -> Result<(Date, Date), RateFutureError> {
        use crate::statics::imm::{ImmCycle, imm_date_on_or_after};
        use crate::statics::templates::FutureReference;
        let first = crate::dates::from_ymd(year, month, 1)
            .ok_or(RateFutureError::NoSuchMonth { year, month })?;
        match self.reference {
            FutureReference::ImmQuarter => {
                if !matches!(month, 3 | 6 | 9 | 12) {
                    return Err(RateFutureError::OffCycleMonth {
                        template: self.name.clone(),
                        month,
                    });
                }
                let start = imm_date_on_or_after(first, ImmCycle::Monthly);
                let after = first
                    .checked_add(jiff::Span::new().months(3))
                    .ok()
                    .ok_or(RateFutureError::NoSuchMonth { year, month })?;
                Ok((start, imm_date_on_or_after(after, ImmCycle::Monthly)))
            }
            FutureReference::CalendarMonth => {
                let next = first
                    .checked_add(jiff::Span::new().months(1))
                    .ok()
                    .ok_or(RateFutureError::NoSuchMonth { year, month })?;
                Ok((first, next))
            }
        }
    }

    /// The day the listed contract for a delivery month stops trading, under
    /// the exchange's rule on the template's trading calendar — the exchange's
    /// own where its contract rules define one, else the fixing calendar — or
    /// `None` where the rule is not sourced.
    ///
    /// # Errors
    /// As [`reference_period`](Self::reference_period).
    pub fn last_trading_day(&self, year: i32, month: u32) -> Result<Option<Date>, RateFutureError> {
        use crate::statics::templates::LastTrading;
        let (start, end) = self.reference_period(year, month)?;
        let cal = self.trading_calendar();
        let before = |date: Date| cal.previous_business_day(date - jiff::Span::new().days(1));
        Ok(match self.last_trading {
            LastTrading::BusinessDayBeforeEnd | LastTrading::LastBusinessDayOfMonth => {
                Some(before(end))
            }
            LastTrading::TwoBusinessDaysBeforeStart => Some(before(before(start))),
            LastTrading::Unstated => None,
        })
    }

    /// The listed contract's minimum price fluctuation on `as_of`, in index
    /// points, or `None` where the exchange's rule is not sourced.
    ///
    /// # Errors
    /// As [`reference_period`](Self::reference_period).
    pub fn tick_size(
        &self,
        year: i32,
        month: u32,
        as_of: Date,
    ) -> Result<Option<f64>, RateFutureError> {
        use crate::statics::imm::{ImmCycle, imm_date_on_or_after};
        use crate::statics::templates::TickRule;
        let Some(last) = self.last_trading_day(year, month)? else {
            return Ok(None);
        };
        let cal = self.trading_calendar();
        let month_start = |date: Date, back: u32| {
            Date::new(date.year(), date.month(), 1)
                .ok()
                .and_then(|first| first.checked_sub(jiff::Span::new().months(back)).ok())
                .ok_or(RateFutureError::NoSuchMonth { year, month })
        };
        Ok(match self.tick {
            TickRule::CmeFourMonthWindow { near, far } => {
                // The business day after the Friday before the third
                // Wednesday of the fourth month preceding the last day's.
                let wednesday = imm_date_on_or_after(month_start(last, 4)?, ImmCycle::Monthly);
                let friday = wednesday - jiff::Span::new().days(5);
                let opens = cal.next_business_day(friday + jiff::Span::new().days(1));
                Some(if as_of >= opens { near } else { far })
            }
            // ICE 3M SONIA and the 1M contracts: the front contract from the
            // first business day of the month before its last trading day.
            TickRule::FrontFromMonthBefore { near, far } => {
                let opens = cal.next_business_day(month_start(last, 1)?);
                Some(if as_of >= opens { near } else { far })
            }
            TickRule::Unstated => None,
        })
    }
}

/// The contract terms of a [`RateFuture`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug, PartialEq)]
pub struct RateFutureTerms {
    /// The index the contract settles on.
    pub index: String,
    /// The currency the contract is denominated in.
    pub currency: Currency,
    /// The start of the reference period.
    pub accrual_start: Date,
    /// The end of the reference period.
    pub accrual_end: Date,
    /// The day count the reference rate accrues on.
    pub day_count: DayCountFraction,
    /// The number of contracts.
    pub contracts: f64,
    /// The notional of one contract.
    pub contract_notional: f64,
    /// The accrual fraction one contract's tick value is fixed on.
    pub contract_accrual: f64,
    /// The price traded at, as quoted: 100 less the rate in percent.
    pub traded_price: f64,
}

impl RateFuture {
    /// A long position, collateralised in its own currency.
    #[must_use]
    pub fn new(terms: RateFutureTerms) -> Self {
        let RateFutureTerms {
            index,
            currency,
            accrual_start,
            accrual_end,
            day_count,
            contracts,
            contract_notional,
            contract_accrual,
            traded_price,
        } = terms;
        Self {
            currency,
            collateral: CollateralSpec::Currency(currency),
            index,
            accrual_start,
            accrual_end,
            day_count,
            contracts,
            contract_notional,
            contract_accrual,
            traded_price,
            convexity_adjustment: 0.0,
            hull_white_convexity: false,
            position: crate::core::sides::Position::Long,
            overnight: None,
        }
    }

    /// This contract with its convexity modelled under Hull–White on the
    /// currency's market parameters, rather than stated. A stated adjustment
    /// is set aside.
    ///
    /// - **Term** contract: the Hull-White convexity bias, read from the
    ///   forward.
    /// - **Compounded overnight** (SR3, SONIA, €STR): `1 + τF_fut = (1 +
    ///   τF_strip)·e^Λ`, `Λ` by
    ///   [`hull_white_compounded_convexity_exponent`](crate::hull_white_compounded_convexity_exponent)
    ///   from the first day whose print is not held — inside the period only
    ///   the remaining days carry convexity.
    /// - **Averaged overnight** (SR1, Fed Funds): each print still to fix
    ///   carries the term contract's convexity over its own window, at the
    ///   weight the strip gives it.
    #[must_use]
    pub fn with_hull_white_convexity(mut self) -> Self {
        self.hull_white_convexity = true;
        self.convexity_adjustment = 0.0;
        self
    }

    /// This contract settling on its index's daily overnight rates over the
    /// accrual, combined under `accumulation` — compounded (SR3, SONIA, €STR)
    /// or averaged (SR1, Fed Funds) — on the index's registered fixing
    /// calendar. See [`with_overnight_accumulation_on`](Self::with_overnight_accumulation_on).
    #[must_use]
    pub fn with_overnight_accumulation(self, accumulation: AccrualCompounding) -> Self {
        let Some(AnyIndex::Overnight(index)) = index_registry::lookup(&self.index) else {
            return self;
        };
        self.with_overnight_accumulation_on(accumulation, index.fixing_calendar.as_ref())
    }

    /// This contract settling on its index's daily prints on `calendar`'s
    /// business days over the accrual, combined under `accumulation`.
    ///
    /// **Compounded** (SR3, SONIA, €STR): one observation per business day,
    /// each spanning to the next and capped at the accrual end, carried as a
    /// unit-notional [`OvernightCoupon`].
    ///
    /// **Averaged** (SR1, Fed Funds): every calendar day of the accrual takes
    /// the print of the business day on or before it, so a month opening on a
    /// holiday carries the previous business day's print for those days. Each
    /// print is projected over its own span to the next business day and
    /// weighted by the part of that span inside the accrual, carried as a
    /// [`MultiResetCoupon`] under [`ResetCompounding::Averaged`].
    ///
    /// An index the registry does not hold as an overnight index, or an
    /// accumulation no overnight rate is quoted under, leaves the contract on
    /// its term-rate forward.
    #[must_use]
    pub fn with_overnight_accumulation_on(
        mut self,
        accumulation: AccrualCompounding,
        calendar: &dyn Calendar,
    ) -> Self {
        let Some(AnyIndex::Overnight(index)) = index_registry::lookup(&self.index) else {
            return self;
        };
        self.overnight = if accumulation == AccrualCompounding::Simple {
            Some(AnyCoupon::MultiReset(
                self.averaged_prints(calendar, index.day_count),
            ))
        } else {
            let observations = crate::cashflows::legs::overnight_observations(
                calendar,
                self.accrual_start,
                self.accrual_end,
                index.day_count,
            );
            OvernightCoupon::new(crate::OvernightCouponTerms {
                accrual_start: self.accrual_start,
                accrual_end: self.accrual_end,
                payment_date: self.accrual_end,
                notional: 1.0,
                gearing: 1.0,
                spread: 0.0,
                day_count: index.day_count,
                currency: self.currency,
                index: self.index.clone(),
                observations,
                accumulation,
            })
            .ok()
            .map(AnyCoupon::Overnight)
        };
        self
    }

    /// The averaged strip: one reset per print, from the print on or before
    /// the accrual start to the last before its end.
    fn averaged_prints(
        &self,
        calendar: &dyn Calendar,
        day_count: DayCountFraction,
    ) -> MultiResetCoupon {
        let mut resets = Vec::new();
        let mut day = calendar.previous_business_day(self.accrual_start);
        while day < self.accrual_end {
            let end = calendar.next_business_day(day + jiff::Span::new().days(1));
            let (from, to) = (day.max(self.accrual_start), end.min(self.accrual_end));
            resets.push(Reset {
                accrual_start: from,
                accrual_end: to,
                tau: day_count.year_fraction(from, to),
                fixing_date: day,
                window: FixingWindow {
                    start: day,
                    end,
                    tau: day_count.year_fraction(day, end),
                },
            });
            day = end;
        }
        MultiResetCoupon {
            accrual_start: self.accrual_start,
            accrual_end: self.accrual_end,
            payment_date: self.accrual_end,
            payment_ordinal: crate::dates::ordinal(self.accrual_end),
            notional: 1.0,
            gearing: 1.0,
            spread: 0.0,
            index: self.index.clone(),
            day_count,
            accrual: resets.iter().map(|r| r.tau).sum(),
            currency: self.currency,
            resets,
            method: ResetCompounding::Averaged,
            stub: None,
        }
    }

    /// The listed contract for a delivery month: its reference period is the
    /// template's — the IMM quarter starting on the delivery month's third
    /// Wednesday, or the calendar month itself — and it settles on the
    /// template's accumulation of its index.
    ///
    /// # Errors
    /// [`RateFutureError`] for a month off a quarterly template's cycle, or a
    /// year and month that name no date.
    pub fn for_contract(
        template: &FutureTemplate,
        year: i32,
        month: u32,
        contracts: f64,
        traded_price: f64,
    ) -> Result<Self, RateFutureError> {
        let (start, end) = template.reference_period(year, month)?;
        Ok(Self::between(template, start, end, contracts, traded_price))
    }

    /// A position on `template` over a stated accrual, settling on the
    /// template's accumulation of its index on the template's fixing calendar
    /// — so a stated one-month SOFR contract averages exactly as its listed
    /// twin does.
    #[must_use]
    pub fn between(
        template: &FutureTemplate,
        accrual_start: Date,
        accrual_end: Date,
        contracts: f64,
        traded_price: f64,
    ) -> Self {
        let future = Self::new(RateFutureTerms {
            index: template.index_code.clone(),
            currency: index_currency(&template.currency),
            accrual_start,
            accrual_end,
            day_count: template.day_count,
            contracts,
            contract_notional: template.contract_notional,
            contract_accrual: template.contract_accrual,
            traded_price,
        });
        match template.accumulation {
            Some(accumulation) => {
                future.with_overnight_accumulation_on(accumulation, template.calendar.as_ref())
            }
            None => future,
        }
    }

    /// A position from its template: the accrual starts on the valuation
    /// date (rolled to a business day) and ends one contract period later.
    #[must_use]
    pub fn from_template(
        template: &FutureTemplate,
        valuation: Date,
        contracts: f64,
        traded_price: f64,
    ) -> Self {
        let bdc = template.business_day_convention;
        let start = spot_effective_date(
            &template.calendar,
            valuation,
            Period::new(0, PeriodUnit::Day),
            bdc,
        );
        let end = template
            .calendar
            .advance(start, template.period, bdc, false);
        Self::between(template, start, end, contracts, traded_price)
    }

    /// The short side.
    #[must_use]
    pub fn with_position(mut self, position: crate::core::sides::Position) -> Self {
        self.position = position;
        self
    }

    /// Sets the convexity adjustment, as a decimal rate.
    #[must_use]
    pub fn with_convexity_adjustment(mut self, adjustment: f64) -> Self {
        self.convexity_adjustment = adjustment;
        self
    }

    /// Money per 1.00 of price movement on one contract — contract data.
    #[must_use]
    pub fn price_point_value(&self) -> f64 {
        self.contract_notional * self.contract_accrual * 0.01
    }

    /// The value of one basis point on the whole position — contract data,
    /// independent of how many days the period spans.
    #[must_use]
    pub fn basis_point_value(&self) -> f64 {
        self.contracts * self.price_point_value() * 0.01
    }

    /// The position's reportable notional, `contracts · contract notional`.
    #[must_use]
    pub fn notional(&self) -> f64 {
        self.contracts * self.contract_notional
    }
}

// --- zero-coupon swap ----------------------------------------------------------

/// A zero-coupon swap: one terminal fixed accrual against a floating side that
/// compounds its periods' index-window forwards, both paid at maturity.
///
/// The floating side is a compiled leg of index-window coupons so that a
/// reset already past reads the fixing store exactly as a vanilla leg's would;
/// the pricer folds their rates into one product rather than summing their
/// amounts.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ZeroCouponSwap {
    /// The swap's currency.
    pub currency: Currency,
    /// The floating side's index, by registry code.
    pub index: String,
    /// What the swap is collateralised against.
    pub collateral: CollateralSpec,
    /// First accrual date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub effective: Date,
    /// The single payment date of both sides.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// The notional.
    pub notional: f64,
    /// The fixed side: one coupon carrying the rate, accruing over the whole
    /// life into a single payment at maturity.
    ///
    /// The rate is **not** held beside this. It is already on the coupon, and
    /// holding it twice invites the two to disagree — the same reason
    /// [`VanillaSwap`] keeps its rate only on its leg. Read it through
    /// [`fixed_rate`](Self::fixed_rate).
    pub fixed: Leg,
    /// The floating side's compounding periods, one index-window coupon each,
    /// accumulating into a single payment at maturity.
    pub floating: Leg,
    /// `+1` pays the fixed rate; `−1` receives it.
    pub side: crate::statics::conventions::Side,
}

impl crate::instruments::Product for ZeroCouponSwap {
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        Some(crate::instruments::AnyInstrument::Zcs(Box::new(
            self.clone().with_fixed_rate(rate),
        )))
    }

    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        vec![("effective", self.effective), ("maturity", self.maturity)]
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // Each leg accumulates its coupons into one payment.
        Some(vec![&self.fixed, &self.floating])
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        Some(self.maturity)
    }
}

impl ZeroCouponSwap {
    /// A payer from its template: effective at the template's spot, maturity
    /// one `tenor` later, periods at the template's float frequency generated
    /// forward, each projecting over the index's own window.
    ///
    /// **A payer pays fixed and receives floating, and its legs say so.** The
    /// orientation lives on the legs as well as in [`side`](Self::side), so a
    /// caller reading `legs()` gets the trade rather than two receive-oriented
    /// schedules and a sign held elsewhere. It does not reach the valuation:
    /// [`npv`] reads each side through the leg's own *unsigned* accumulated
    /// amount and applies `side` itself.
    ///
    /// [`npv`]: crate::Priceable::npv
    #[must_use]
    pub fn from_template(
        template: &ZcsTemplate,
        valuation: Date,
        tenor: Period,
        notional: f64,
        fixed_rate: f64,
    ) -> Self {
        let bdc = template.business_day_convention;
        let effective = spot_effective_date(&template.calendar, valuation, template.spot_lag, bdc);
        let maturity = template.calendar.advance(effective, tenor, bdc, false);
        Self::between(template, effective, maturity, notional, fixed_rate)
    }

    /// A zero-coupon swap between two **stated** dates.
    ///
    /// The dates are taken as given rather than derived from a valuation and a
    /// tenor, so a contract whose start is written on a confirm is reproduced
    /// exactly and no convention moves it. This is the half
    /// [`from_template`](Self::from_template) is the other of: that one derives
    /// the two dates and delegates here, so the derivation has one reading and
    /// the two forms cannot drift.
    ///
    /// # Panics
    /// If `maturity` is not after `effective`.
    #[must_use]
    pub fn between(
        template: &ZcsTemplate,
        effective: Date,
        maturity: Date,
        notional: f64,
        fixed_rate: f64,
    ) -> Self {
        let bdc = template.business_day_convention;
        let schedule = Schedule::builder(
            effective,
            maturity,
            template.float_frequency,
            template.calendar.as_ref(),
        )
        .with_business_day_convention(bdc)
        .with_roll_convention(template.roll)
        .with_stub(StubPeriodType::ShortFinal)
        .with_end_of_month(template.end_of_month)
        .build()
        .expect("a zero-coupon swap matures after its effective date");
        let currency = index_currency(&template.float_index.currency);
        let terms = LegTerms {
            notional,
            day_count: template.float_day_count,
            currency,
            direction: Direction::Receive,
            payment: PaymentRule::none(),
        };
        let on_index = ibor_leg_on_index(&schedule, &terms, &template.float_index, 1.0, 0.0);
        let strip = if template.float_par_coupons {
            over_accrual(&on_index, &template.float_index)
        } else {
            on_index
        };
        let floating = accumulated_float_leg(strip.coupons().to_vec(), strip.direction(), maturity);
        Self {
            currency,
            index: template.float_index.code(),
            collateral: CollateralSpec::Currency(currency),
            effective,
            maturity,
            fixed: accumulated_fixed_leg(
                currency,
                effective,
                maturity,
                notional,
                fixed_rate,
                template.fixed_day_count,
                template.fixed_compounding,
                Direction::Pay,
            ),
            floating,
            notional,
            side: crate::statics::conventions::Side::Payer,
        }
    }

    /// The side receiving the fixed rate.
    ///
    /// Flips the legs with `side`, so the two cannot come apart: a receiver
    /// receives fixed and pays floating, and each leg is on the side it is
    /// actually on.
    #[must_use]
    pub fn with_side(mut self, side: crate::statics::conventions::Side) -> Self {
        if side != self.side {
            self.fixed = self.fixed.flipped();
            self.floating = self.floating.flipped();
        }
        self.side = side;
        self
    }

    /// Sets the fixed rate, by rebuilding the one coupon that carries it.
    #[must_use]
    pub fn with_fixed_rate(self, fixed_rate: f64) -> Self {
        let day_count = self.fixed_day_count();
        let compounding = self.fixed_compounding();
        Self {
            fixed: accumulated_fixed_leg(
                self.currency,
                self.effective,
                self.maturity,
                self.notional,
                fixed_rate,
                day_count,
                compounding,
                self.fixed.direction(),
            ),
            ..self
        }
    }

    /// The fixed rate, read off the coupon that carries it.
    ///
    /// # Panics
    /// If the fixed leg is not the one fixed coupon this type builds, which no
    /// constructor here produces.
    #[must_use]
    pub fn fixed_rate(&self) -> f64 {
        self.fixed
            .coupons()
            .first()
            .and_then(AnyCoupon::contract_rate)
            .expect("a zero-coupon swap's fixed leg carries one fixed coupon")
    }

    /// The fixed side's day count, read off the coupon that accrues on it.
    ///
    /// # Panics
    /// As [`fixed_rate`](Self::fixed_rate).
    #[must_use]
    pub fn fixed_day_count(&self) -> DayCountFraction {
        match self.fixed.coupons().first() {
            Some(AnyCoupon::Fixed(c)) => c.day_count,
            _ => panic!("a zero-coupon swap's fixed leg carries one fixed coupon"),
        }
    }

    /// How the fixed rate accrues over the life, read off the leg's own
    /// accumulation.
    ///
    /// # Panics
    /// If the fixed leg does not accrue a rate, which no constructor here
    /// produces.
    #[must_use]
    pub fn fixed_compounding(&self) -> AccrualCompounding {
        match self.fixed.accumulation() {
            Accumulation::AccruedRate { compounding, .. } => compounding,
            other => panic!("a zero-coupon swap's fixed leg accrues a rate, not {other:?}"),
        }
    }

    /// The fixed side's year fraction over the whole life.
    #[must_use]
    pub fn fixed_year_fraction(&self) -> f64 {
        self.fixed
            .coupons()
            .first()
            .map_or(0.0, AnyCoupon::year_fraction)
    }
}

// --- tenor basis swap ----------------------------------------------------------

/// A single-currency tenor basis swap: a spread leg on one index, carrying the
/// basis spread, received against a base leg on another index, paid. Each
/// leg has its own schedule, day count and index window.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TenorBasisSwap {
    /// The swap's currency.
    pub currency: Currency,
    /// What both legs are discounted against.
    pub collateral: CollateralSpec,
    /// The spread leg's index, by registry code.
    pub spread_index: String,
    /// The base leg's index, by registry code.
    pub base_index: String,
    /// The spread leg, received, its coupons carrying `spread`.
    pub spread_leg: Leg,
    /// The base leg, paid.
    pub base_leg: Leg,
    /// The basis spread on the spread leg, as a decimal.
    pub spread: f64,
}

impl crate::instruments::Product for TenorBasisSwap {
    fn restruck_at_spread(&self, spread: f64) -> Option<crate::instruments::AnyInstrument> {
        let mut swap = self.clone();
        swap.spread = spread;
        swap.spread_leg = swap.spread_leg.with_floating_spread(spread);
        Some(crate::instruments::AnyInstrument::TenorBasis(Box::new(
            swap,
        )))
    }

    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // Spread leg then base leg, the order the product declares.
        Some(vec![&self.spread_leg, &self.base_leg])
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        crate::instruments::last_payment(&[&self.spread_leg, &self.base_leg])
    }
}

/// The registered term or overnight index a tenor basis leg projects on, or
/// [`CurveError::UnknownIndex`] naming the codes a leg accepts — those two
/// families, and only those.
fn basis_leg_index(code: &str) -> Result<AnyIndex, CurveError> {
    let is_rate_index =
        |index: &AnyIndex| matches!(index, AnyIndex::Ibor(_) | AnyIndex::Overnight(_));
    match index_registry::lookup(code) {
        Some(index) if is_rate_index(&index) => Ok(index),
        _ => Err(CurveError::UnknownIndex(Box::new(
            crate::curves::discount::UnknownIndexError {
                index: code.to_owned(),
                known: index_registry::index_codes()
                    .into_iter()
                    .map(|(_, _, code)| code)
                    .filter(|code| index_registry::lookup(code).is_some_and(|i| is_rate_index(&i)))
                    .map(ToOwned::to_owned)
                    .collect(),
            },
        ))),
    }
}

impl TenorBasisSwap {
    /// A swap from its template between two dates, at `spread` on the
    /// template's spread leg.
    ///
    /// # Errors
    /// [`CurveError::UnknownIndex`] if a template's index code is not a
    /// registered term or overnight index, and
    /// [`CurveError::InvertedDates`] if `termination` is not after
    /// `effective`.
    pub fn from_template(
        template: &TenorBasisTemplate,
        effective: Date,
        termination: Date,
        notional: f64,
        spread: f64,
    ) -> Result<Self, CurveError> {
        Self::from_legs(
            &template.spread,
            &template.base,
            effective,
            termination,
            notional,
            spread,
        )
    }

    /// A swap from two leg conventions between two dates, at `spread` on
    /// `spread_leg` (received) against `base_leg` (paid). Both legs generate
    /// forward from `effective` on their own conventions and project over
    /// their index's window. The legs may be a template's in either order:
    /// which index carries the basis is the trade's, not the template's.
    ///
    /// # Errors
    /// [`CurveError::UnknownIndex`] if a leg's index code is not a registered
    /// term or overnight index — a template is plain data a user edits, so a
    /// mistyped code is reported, not a reason to abort the pricing thread —
    /// and [`CurveError::InvertedDates`] if `termination` is not after
    /// `effective`.
    pub fn from_legs(
        spread_leg: &TenorBasisLeg,
        base_leg: &TenorBasisLeg,
        effective: Date,
        termination: Date,
        notional: f64,
        spread: f64,
    ) -> Result<Self, CurveError> {
        if effective >= termination {
            return Err(CurveError::InvertedDates {
                effective,
                termination,
            });
        }
        let leg = |t: &TenorBasisLeg,
                   direction: Direction,
                   spread: f64|
         -> Result<(Leg, String), CurveError> {
            let index = basis_leg_index(&t.index_code)?;
            let index_ccy = match &index {
                AnyIndex::Ibor(i) => i.currency.clone(),
                AnyIndex::Overnight(i) => i.currency.clone(),
                _ => unreachable!("matched above"),
            };
            let schedule =
                Schedule::builder(effective, termination, t.frequency, t.calendar.as_ref())
                    .with_business_day_convention(t.business_day_convention)
                    .with_roll_convention(t.roll)
                    .with_stub(StubPeriodType::ShortFinal)
                    .build()
                    .map_err(|_| CurveError::InvertedDates {
                        effective,
                        termination,
                    })?;
            // Each leg's own payment terms, not one rule for both. A basis
            // swap is the instrument whose sides follow different markets, so
            // this is the one place a shared rule could not be right.
            let payment = if t.payment_lag.multiplier > 0 {
                // A business-day lag already lands on a business day, so a
                // convention named beside one has nothing left to move.
                PaymentRule::business_days(
                    t.payment_lag.multiplier,
                    t.payment_calendar_or_schedule(),
                )
            } else if let Some(convention) = t.payment_convention {
                rolled_payment(t.payment_calendar_or_schedule(), convention)
            } else {
                PaymentRule::none()
            };
            let terms = LegTerms {
                notional,
                day_count: t.day_count,
                currency: index_currency(&index_ccy),
                direction,
                payment,
            };
            // An RFR leg compounds its daily fixings over each period, as an
            // OIS float leg does; a term leg fixes once on its index's window.
            let coupons = match &index {
                AnyIndex::Overnight(on) => crate::cashflows::legs::overnight_leg(
                    &schedule,
                    &terms,
                    &t.index_code,
                    1.0,
                    spread,
                    on.fixing_calendar.as_ref(),
                    on.day_count,
                    AccrualCompounding::Compounded,
                ),
                AnyIndex::Ibor(ibor) => ibor_leg_on_index(&schedule, &terms, ibor, 1.0, spread),
                _ => unreachable!("matched above"),
            };
            Ok((coupons, index_ccy))
        };
        let (spread_index, base_index) =
            (spread_leg.index_code.clone(), base_leg.index_code.clone());
        let (spread_leg, spread_ccy) = leg(spread_leg, Direction::Receive, spread)?;
        let (base_leg, _) = leg(base_leg, Direction::Pay, 0.0)?;
        let currency = index_currency(&spread_ccy);
        Ok(Self {
            currency,
            collateral: CollateralSpec::Currency(currency),
            spread_index,
            base_index,
            spread_leg,
            base_leg,
            spread,
        })
    }
}

// --- cross-currency swap ---------------------------------------------------------

/// One side of a cross-currency swap: a receive-oriented compiled leg and the
/// identifiers naming what it is priced against.
///
/// Receive-oriented so that the leg's own annuity is positive and one
/// valuation serves both sides; the swap subtracts the pay side.
///
/// The leg carries its principal exchanges as cashflows: the notional paid
/// out on its first accrual start and taken back on its last accrual end, so
/// the valuation, `legs()`, the records and a non-deliverable conversion all
/// read one list. A resetting leg's principal is instead the schedule its
/// resets set, so marking a leg resetting takes its exchanges out.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CrossCurrencyLeg {
    /// The coupons, built with [`Direction::Receive`].
    pub coupons: Leg,
    /// The leg's currency.
    pub currency: Currency,
    /// The discount curve key — the leg's currency collateralised under the
    /// swap's CSA.
    pub collateral: CollateralSpec,
    /// The projection index a floating leg's coupons reset against, by
    /// registry code; `None` for a fixed leg, whose rate lives on its coupons
    /// and is read through [`fixed_rate`](Self::fixed_rate).
    pub index: Option<String>,
    /// The notional exchanged at start and end (and the base for a resetting
    /// counterpart).
    pub notional: f64,
    /// The spread carried on a floating leg's coupons, as a decimal; zero on
    /// a fixed leg, which quotes a rate instead.
    pub spread: f64,
}

impl CrossCurrencyLeg {
    /// A leg from a receive-oriented compiled leg: floating on `index`, or
    /// fixed where `index` is `None`, exchanging `notional` at its first
    /// accrual start and its last accrual end — unless `coupons` already
    /// carries its exchanges or settles non-deliverably.
    #[must_use]
    pub fn new(
        coupons: Leg,
        currency: Currency,
        collateral: CollateralSpec,
        index: Option<String>,
        notional: f64,
        spread: f64,
    ) -> Self {
        // A non-deliverable leg's conversions already number its payments,
        // so its exchanges are whatever it was settled with.
        let coupons = if coupons.exchanges().is_empty() && coupons.non_deliverable().is_none() {
            match accrual_span(&coupons) {
                Some((first, last)) => {
                    coupons.exchanging(Some((first, -notional)), Some((last, notional)))
                }
                None => coupons,
            }
        } else {
            coupons
        };
        Self {
            coupons,
            currency,
            collateral,
            index,
            notional,
            spread,
        }
    }

    /// This leg exchanging its notional at the end alone: its initial
    /// exchange, if any, taken out.
    #[must_use]
    pub fn without_initial_exchange(mut self) -> Self {
        self.coupons = self.coupons.without_initial_exchange();
        self
    }

    /// Whether this leg is fixed.
    #[must_use]
    pub fn is_fixed(&self) -> bool {
        self.index.is_none()
    }

    /// The fixed rate a fixed leg's coupons carry; `None` for a floating leg.
    #[must_use]
    pub fn fixed_rate(&self) -> Option<f64> {
        if !self.is_fixed() {
            return None;
        }
        self.coupons
            .coupons()
            .iter()
            .find_map(crate::cashflows::coupons::AnyCoupon::contract_rate)
    }
}

/// Why a cross-currency template cannot become a swap.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CrossCurrencyError {
    /// A non-deliverable swap put on its legs' own curves: it settles in one
    /// currency, on that currency's curve.
    OwnCurvesNonDeliverable,
    /// A non-deliverable template resets a notional: a resetting leg's
    /// principal steps are set by forwards, not dated conversions of a known
    /// amount, and no market convention defines the combination.
    ResettingNonDeliverable {
        /// The template's name.
        template: String,
    },
    /// A leg of a non-deliverable template neither pays in the settlement
    /// currency nor carries an FX source converting into it — or pays in it
    /// and carries one.
    LegSettlement {
        /// The template's name.
        template: String,
        /// The leg's currency.
        leg: String,
        /// The settlement currency.
        settlement: String,
    },
    /// Both legs of a non-deliverable template convert: the both-legs-converting
    /// form, which reads two local curves under the settlement collateral
    /// where the pricing view holds one. Deferred, not omitted.
    TwoConvertingLegs {
        /// The template's name.
        template: String,
    },
    /// The reference leg refused its conversions.
    Settlement {
        /// The template's name.
        template: String,
        /// Why.
        error: NonDeliverableError,
    },
    /// The overnight leg's margin or accrual convention is invalid.
    AccretionMode {
        /// The template's name.
        template: String,
        /// The leg's currency.
        currency: String,
    },
    /// The template resets a notional but names no FX index to say which.
    MtmWithoutFxIndex {
        /// The template's name.
        template: String,
    },
    /// A currency code on the template does not parse.
    Currency {
        /// The template's name.
        template: String,
        /// The code as written.
        code: String,
    },
    /// The agreed FX rate is zero, negative or not finite.
    FxRate {
        /// The template's name.
        template: String,
        /// The rate as given.
        fx_rate: f64,
    },
    /// The dates admit no accrual schedule: the termination is not after the
    /// effective date.
    Dates {
        /// The template's name.
        template: String,
        /// The effective date as given.
        effective: Date,
        /// The termination date as given.
        termination: Date,
    },
}

impl std::fmt::Display for CrossCurrencyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CrossCurrencyError::FxRate { template, fx_rate } => write!(
                f,
                "{template}: the agreed fx_rate {fx_rate} must be a positive, finite number of \
                 the other leg's currency per one unit of the quoted leg's"
            ),
            CrossCurrencyError::OwnCurvesNonDeliverable => write!(
                f,
                "a non-deliverable swap settles in one currency on its curve and has no own \
                 curve per leg"
            ),
            CrossCurrencyError::ResettingNonDeliverable { template } => write!(
                f,
                "{template} is non-deliverable and resets a notional, which no market convention defines"
            ),
            CrossCurrencyError::LegSettlement {
                template,
                leg,
                settlement,
            } => write!(
                f,
                "{template}: the {leg} leg must either pay in {settlement} and carry no FX source, or carry one converting it into {settlement}"
            ),
            CrossCurrencyError::TwoConvertingLegs { template } => write!(
                f,
                "{template}: both legs convert into the settlement currency, a both-legs-converting swap this release does not price"
            ),
            CrossCurrencyError::Settlement { template, error } => {
                write!(f, "{template}: {error}")
            }
            CrossCurrencyError::AccretionMode { template, currency } => write!(
                f,
                "{template}: the {currency} leg has invalid overnight spread terms"
            ),
            CrossCurrencyError::MtmWithoutFxIndex { template } => {
                write!(f, "{template} resets a notional but names no FX index")
            }
            CrossCurrencyError::Currency { template, code } => {
                write!(f, "{template}: {code} is not a currency code")
            }
            CrossCurrencyError::Dates {
                template,
                effective,
                termination,
            } => write!(
                f,
                "{template}: the termination {termination} must fall after the effective date \
                 {effective}"
            ),
        }
    }
}

impl std::error::Error for CrossCurrencyError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Settlement { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// A cross-currency swap: pay one leg, receive another, principal exchanged
/// at both ends, valued in the **pay currency**.
///
/// With no basis — each currency projecting off its own discount curve — the
/// swap is worth exactly zero at any rate levels: each side is a par floater
/// plus its principal, worth par, and the two par amounts net at spot. What
/// the swap prices is the gap between a currency's discount and projection
/// curves, and the quoted basis spread that closes it.
///
/// A resetting leg has its notional marked to the forward FX rate at every
/// boundary (covered interest parity off the two discount curves), so the
/// principal exposure never drifts from spot; its coupons accrue on the prior
/// boundary's notional and the notional steps are exchanged at each reset.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CrossCurrencySwap {
    /// The leg paid.
    pub pay: CrossCurrencyLeg,
    /// The leg received.
    pub recv: CrossCurrencyLeg,
    /// The inception spot, in receive units per one pay unit:
    /// `N_recv = N_pay · fx_spot`. The resetting baseline.
    pub fx_spot: f64,
    /// Which leg quotes the basis spread ([`Direction::Receive`] by default).
    pub spread_leg: Direction,
    /// Which leg's notional resets to the forward each period, if any.
    pub resetting_leg: Option<Direction>,
}

impl crate::instruments::Product for CrossCurrencySwap {
    /// The quoted leg at `spread`; `None` where the quoted leg is fixed and
    /// quotes a rate instead.
    fn restruck_at_spread(&self, spread: f64) -> Option<crate::instruments::AnyInstrument> {
        if self.leg(self.spread_leg).is_fixed() {
            return None;
        }
        let mut swap = self.clone();
        let leg = match swap.spread_leg {
            Direction::Pay => &mut swap.pay,
            Direction::Receive => &mut swap.recv,
        };
        leg.spread = spread;
        leg.coupons = leg.coupons.clone().with_floating_spread(spread);
        Some(crate::instruments::AnyInstrument::CrossCurrency(Box::new(
            swap,
        )))
    }

    /// The quoted leg at the fixed rate `rate`; `None` where the quoted leg
    /// floats and quotes a spread instead.
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        if !self.leg(self.spread_leg).is_fixed() {
            return None;
        }
        let mut swap = self.clone();
        let leg = match swap.spread_leg {
            Direction::Pay => &mut swap.pay,
            Direction::Receive => &mut swap.recv,
        };
        leg.coupons = leg.coupons.clone().with_fixed_rate(rate);
        Some(crate::instruments::AnyInstrument::CrossCurrency(Box::new(
            swap,
        )))
    }

    /// The quoted leg's currency, whichever side the holder pays — so a trade
    /// and its [`reversed`](Self::reversed) report alike — or the settlement
    /// currency a non-deliverable swap values and reports in whichever side
    /// its reference leg is on.
    fn currency(&self) -> crate::statics::money::Currency {
        self.non_deliverable_side()
            .and_then(|side| self.leg(side).coupons.non_deliverable())
            .map_or(self.leg(self.spread_leg).currency, |nd| nd.settlement)
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // Pay leg then receive leg.
        Some(vec![&self.pay.coupons, &self.recv.coupons])
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        crate::instruments::last_payment(&[&self.pay.coupons, &self.recv.coupons])
    }
}

impl CrossCurrencySwap {
    /// A constant-notional swap quoting its spread on the receive leg.
    #[must_use]
    pub fn new(pay: CrossCurrencyLeg, recv: CrossCurrencyLeg, fx_spot: f64) -> Self {
        Self {
            pay,
            recv,
            fx_spot,
            spread_leg: Direction::Receive,
            resetting_leg: None,
        }
    }

    /// Marks `leg`'s notional to the forward at every boundary. Its principal
    /// becomes the schedule the resets set, so its exchanges come out of the
    /// compiled leg.
    #[must_use]
    pub fn with_mtm_resetting(mut self, leg: Direction) -> Self {
        self.resetting_leg = Some(leg);
        let side = match leg {
            Direction::Pay => &mut self.pay,
            Direction::Receive => &mut self.recv,
        };
        side.coupons = side.coupons.clone().without_exchanges();
        self
    }

    /// A swap on a registry template: receives the template's quoted-spread
    /// leg on `notional` carrying `quote` — its spread when that leg floats,
    /// its rate when it is fixed — and pays the other leg flat on
    /// `notional × fx_rate`, where `fx_rate` is units of the other leg's
    /// currency per one unit of the quoted leg's currency — whatever way the
    /// template's FX pair is quoted.
    /// A KRW NDCCS quotes its KRW leg, so its `fx_rate` is USD per KRW:
    /// `1.0 / 1385.0` at a market of 1,385 KRW per USD, not `1385.0`. A
    /// rate inverted that way is refused when the swap is valued.
    ///
    /// Each leg follows its own conventions: its schedule from its frequency,
    /// calendar, business-day convention, end-of-month flag and generation
    /// rule; its payment delay on its calendar; an overnight leg compounded
    /// daily on the index's own fixing calendar and day count when the
    /// registry knows the index, and on the leg's otherwise; a term leg
    /// projected over its index tenor or its accrual period as the template
    /// declares, and over the accrual period for a code the registry does not
    /// know. Both legs discount under the template's CSA by
    /// [`CollateralSpec::under_csa`]. On an MTM template the leg in the FX
    /// index's variable-notional currency resets.
    ///
    /// A leg whose frequency is once is a single coupon over the whole life:
    /// a fixed leg accruing simply, or, on a zero-coupon template with a
    /// BUS/252 day count, compounded; an overnight leg compounding its index
    /// daily. An at-end template exchanges principal at the end alone.
    ///
    /// On a non-deliverable template the leg in the FX source's reference
    /// currency settles in the settlement currency: each coupon converts at a
    /// fixing dated by the template's anchor, each exchange at a fixing the
    /// lag before it pays, and an initial exchange at the deal rate — this
    /// `fx_rate`, oriented as the fixing series quotes.
    ///
    /// # Errors
    /// [`CrossCurrencyError`] for an overnight leg whose spread or accrual
    /// convention is refused, an MTM template without an FX index, a currency
    /// code that does not parse, an `fx_rate` that is not positive and finite,
    /// a termination not after the effective date, a non-deliverable template
    /// that resets a notional or whose legs do not settle as it declares, or
    /// conversions the reference leg refuses.
    pub fn from_template(
        template: &crate::statics::templates::xccy::XccySwapTemplate,
        effective: Date,
        termination: Date,
        notional: f64,
        fx_rate: f64,
        quote: f64,
    ) -> Result<Self, CrossCurrencyError> {
        use crate::statics::templates::xccy::{Deliverability, NotionalExchange, XccyLegSide};
        if !(fx_rate.is_finite() && fx_rate > 0.0) {
            return Err(CrossCurrencyError::FxRate {
                template: template.name.clone(),
                fx_rate,
            });
        }
        if termination <= effective {
            return Err(CrossCurrencyError::Dates {
                template: template.name.clone(),
                effective,
                termination,
            });
        }
        let resetting = matches!(template.notional_exchange, NotionalExchange::Mtm);
        if resetting
            && matches!(
                template.deliverability,
                Deliverability::NonDeliverable { .. }
            )
        {
            return Err(CrossCurrencyError::ResettingNonDeliverable {
                template: template.name.clone(),
            });
        }
        let (quoted, other) = match template.quoted_spread_leg {
            XccyLegSide::Leg1 => (&template.leg1, &template.leg2),
            XccyLegSide::Leg2 => (&template.leg2, &template.leg1),
        };
        let csa = Self::template_currency(template, &template.collateral.currency)?;
        let recv = Self::leg_from_template(
            template,
            quoted,
            effective,
            termination,
            notional,
            quote,
            csa,
        )?;
        let pay = Self::leg_from_template(
            template,
            other,
            effective,
            termination,
            notional * fx_rate,
            0.0,
            csa,
        )?;
        let (pay, recv) = match template.notional_exchange {
            NotionalExchange::AtEnd => (
                pay.without_initial_exchange(),
                recv.without_initial_exchange(),
            ),
            _ => (pay, recv),
        };
        let mut swap = Self::new(pay, recv, 1.0 / fx_rate);
        if let Deliverability::NonDeliverable {
            settlement,
            coupon_anchor,
        } = &template.deliverability
        {
            swap = swap.settled_non_deliverably(
                template,
                settlement,
                *coupon_anchor,
                fx_rate,
                (quoted.fx.as_ref(), other.fx.as_ref()),
            )?;
        }
        if let NotionalExchange::Mtm = template.notional_exchange {
            let Some(fx) = &template.fx_index else {
                return Err(CrossCurrencyError::MtmWithoutFxIndex {
                    template: template.name.clone(),
                });
            };
            let variable = Self::template_currency(template, &fx.variable_notional_currency)?;
            let side = if swap.recv.currency == variable {
                Direction::Receive
            } else {
                Direction::Pay
            };
            swap = swap.with_mtm_resetting(side);
        }
        Ok(swap)
    }

    /// This swap with every leg not in `settlement` converting into it, the
    /// leg in `settlement` paying deliverably. `quoted_fx` is the trade's
    /// `fx_rate` — other-leg units per quoted-leg unit — the deal rate an
    /// initial exchange converts at; `(recv_fx, pay_fx)` are the receive
    /// (quoted) and pay legs' FX sources.
    fn settled_non_deliverably(
        mut self,
        template: &crate::statics::templates::xccy::XccySwapTemplate,
        settlement: &str,
        anchor: crate::statics::templates::xccy::FixingAnchor,
        quoted_fx: f64,
        (recv_fx, pay_fx): (
            Option<&crate::statics::templates::xccy::LegFx>,
            Option<&crate::statics::templates::xccy::LegFx>,
        ),
    ) -> Result<Self, CrossCurrencyError> {
        use crate::marketdata::fixings::FixingSource;
        let settlement: Currency = Self::template_currency(template, settlement)?;
        let refuse = |leg: &CrossCurrencyLeg| CrossCurrencyError::LegSettlement {
            template: template.name.clone(),
            leg: leg.currency.to_string(),
            settlement: settlement.to_string(),
        };
        // Every leg is in the settlement currency and carries no source, or
        // carries one. Exactly one leg converts.
        let mut converting = Vec::new();
        for (side, leg, fx) in [
            (Direction::Receive, &self.recv, recv_fx),
            (Direction::Pay, &self.pay, pay_fx),
        ] {
            match (leg.currency == settlement, fx) {
                (true, None) => {}
                (false, Some(fx)) => converting.push((side, fx.clone())),
                _ => return Err(refuse(leg)),
            }
        }
        let (side, fx) = match converting.as_slice() {
            [one] => one.clone(),
            _ => {
                return Err(CrossCurrencyError::TwoConvertingLegs {
                    template: template.name.clone(),
                });
            }
        };
        let mut terms = fx.source.terms();
        if let Some(centers) = fx.fixing_centers {
            terms.centers = centers;
        }
        let reference = match side {
            Direction::Pay => &mut self.pay,
            Direction::Receive => &mut self.recv,
        };
        // A source settling in the settlement currency fixes on the pair's
        // key; one settling in USD under another settlement currency crosses
        // through USD.
        let fx_index: FixingSource = if terms.settlement == settlement {
            crate::statics::indices::FxIndex::canonical_name(&settlement, &reference.currency)
                .into()
        } else if terms.settlement.code() == "USD" {
            FixingSource::cross(
                FixingSource::usd_key(reference.currency.code()),
                FixingSource::usd_key(settlement.code()),
            )
            .map_err(|_| refuse(reference))?
        } else {
            return Err(refuse(reference));
        };
        // The trade's rate is quoted-leg to other-leg; an agreed conversion is
        // reference units per settlement unit, whichever way the key reads.
        let deal = if side == Direction::Receive {
            1.0 / quoted_fx
        } else {
            quoted_fx
        };
        let conversions = nd_conversions(&reference.coupons, &terms, anchor, deal);
        let nd = crate::cashflows::legs::NonDeliverable {
            settlement,
            fx_index,
            conversions,
        };
        reference.coupons =
            reference
                .coupons
                .clone()
                .with_non_deliverable(nd)
                .map_err(|error| CrossCurrencyError::Settlement {
                    template: template.name.clone(),
                    error,
                })?;
        Ok(self)
    }

    /// This swap with no CSA: each leg discounted on its own currency's
    /// curve rather than collateralised under the template's.
    ///
    /// # Errors
    /// [`CrossCurrencyError::OwnCurvesNonDeliverable`] for a non-deliverable
    /// swap, whose legs settle in one currency on its curve.
    pub fn on_own_curves(mut self) -> Result<Self, CrossCurrencyError> {
        if self.non_deliverable_side().is_some() {
            return Err(CrossCurrencyError::OwnCurvesNonDeliverable);
        }
        self.pay.collateral = CollateralSpec::Currency(self.pay.currency);
        self.recv.collateral = CollateralSpec::Currency(self.recv.currency);
        Ok(self)
    }

    /// The side whose leg settles non-deliverably, if one does.
    #[must_use]
    pub fn non_deliverable_side(&self) -> Option<Direction> {
        if self.recv.coupons.non_deliverable().is_some() {
            Some(Direction::Receive)
        } else if self.pay.coupons.non_deliverable().is_some() {
            Some(Direction::Pay)
        } else {
            None
        }
    }

    fn template_currency(
        template: &crate::statics::templates::xccy::XccySwapTemplate,
        code: &str,
    ) -> Result<Currency, CrossCurrencyError> {
        code.parse().map_err(|_| CrossCurrencyError::Currency {
            template: template.name.clone(),
            code: code.to_owned(),
        })
    }

    /// A template leg's accrual schedule from `effective` to `termination`:
    /// one period for a leg paying once, which has no step to generate by;
    /// otherwise generated on the leg's own conventions, the stub where its
    /// generation direction leaves it.
    fn leg_schedule(
        leg: &crate::statics::templates::xccy::XccyLegTemplate,
        effective: Date,
        termination: Date,
    ) -> Option<Schedule> {
        use crate::statics::conventions::{DateGenerationRule, Frequency};
        if leg.frequency == Frequency::Once {
            let roll = |date| leg.calendar.adjust(date, leg.business_day_convention);
            return Some(Schedule {
                dates: vec![roll(effective), roll(termination)],
            });
        }
        let stub = match leg.date_generation {
            DateGenerationRule::Backward => StubPeriodType::ShortInitial,
            DateGenerationRule::Forward | DateGenerationRule::Cds => StubPeriodType::ShortFinal,
        };
        Schedule::builder(effective, termination, leg.frequency, leg.calendar.as_ref())
            .with_business_day_convention(leg.business_day_convention)
            .with_stub(stub)
            .with_end_of_month(leg.end_of_month)
            .with_date_generation(leg.date_generation)
            .build()
            .ok()
    }

    fn leg_from_template(
        template: &crate::statics::templates::xccy::XccySwapTemplate,
        leg: &crate::statics::templates::xccy::XccyLegTemplate,
        effective: Date,
        termination: Date,
        notional: f64,
        quote: f64,
        csa: Currency,
    ) -> Result<CrossCurrencyLeg, CrossCurrencyError> {
        use crate::statics::templates::xccy::{AccretionMode, IborProjection, XccyLegKind};
        // On a floating leg the quote is its spread; on a fixed one, its rate.
        let spread = quote;
        let currency = Self::template_currency(template, &leg.currency)?;
        let schedule = Self::leg_schedule(leg, effective, termination).ok_or_else(|| {
            CrossCurrencyError::Dates {
                template: template.name.clone(),
                effective,
                termination,
            }
        })?;
        let payment = match leg.pay_delay.in_days() {
            Some(days) if days > 0 => {
                PaymentRule::business_days(days, std::sync::Arc::clone(&leg.calendar))
            }
            _ => PaymentRule::none(),
        };
        let terms = LegTerms {
            notional,
            day_count: leg.day_count,
            currency,
            direction: Direction::Receive,
            payment,
        };
        let coupons = match leg.kind {
            // A zero-coupon fixed leg on BUS/252 compounds its rate into its
            // one payment, `(1 + K)^(n/252)` — the BRL convention (MP1).
            XccyLegKind::Fixed
                if template.coupon_mode == crate::statics::templates::xccy::CouponMode::Zero
                    && leg.day_count == DayCountFraction::Bus252 =>
            {
                let simple = crate::cashflows::legs::fixed_rate_leg(&schedule, &terms, quote);
                match simple.payment_dates().last().copied() {
                    Some(pays) => Leg::accumulating(
                        simple.coupons().to_vec(),
                        simple.direction(),
                        Accumulation::AccruedRate {
                            pays,
                            compounding: AccrualCompounding::Compounded,
                        },
                    ),
                    None => simple,
                }
            }
            XccyLegKind::Fixed => crate::cashflows::legs::fixed_rate_leg(&schedule, &terms, quote),
            XccyLegKind::OvernightCompounded { accretion_mode } => {
                // The schedule rolls on the leg's (often joint) calendar; the
                // daily prints are the index's own publication days.
                let index = match xccy_leg_index(leg) {
                    Some(AnyIndex::Overnight(index)) => Some(index),
                    _ => None,
                };
                crate::cashflows::legs::overnight_leg(
                    &schedule,
                    &terms,
                    &leg.index_code,
                    1.0,
                    spread,
                    index
                        .as_ref()
                        .map_or(leg.calendar.as_ref(), |i| i.fixing_calendar.as_ref()),
                    index.as_ref().map_or(leg.day_count, |i| i.day_count),
                    AccrualCompounding::Compounded,
                )
                .with_overnight_conventions(
                    match accretion_mode {
                        AccretionMode::ExclSprd => crate::OvernightSpreadCompounding::Simple,
                        AccretionMode::InclSprd => crate::OvernightSpreadCompounding::Daily,
                    },
                    None,
                )
                .map_err(|_| CrossCurrencyError::AccretionMode {
                    template: template.name.clone(),
                    currency: leg.currency.clone(),
                })?
            }
            XccyLegKind::IborProjected => match xccy_leg_index(leg) {
                Some(AnyIndex::Ibor(index)) => {
                    let on_index = ibor_leg_on_index(&schedule, &terms, &index, 1.0, spread);
                    match leg.projection {
                        IborProjection::IndexTenor => on_index,
                        // The same coupons, fixing on the same dates, each
                        // projected over its own accrual period instead of
                        // the index's tenor.
                        IborProjection::AccrualPeriod => over_accrual(&on_index, &index),
                    }
                }
                _ => crate::cashflows::legs::ibor_leg(
                    &schedule,
                    &terms,
                    &leg.index_code,
                    1.0,
                    spread,
                ),
            },
        };
        let fixed = matches!(leg.kind, XccyLegKind::Fixed);
        Ok(CrossCurrencyLeg::new(
            coupons,
            currency,
            CollateralSpec::under_csa(currency, csa),
            (!fixed).then(|| leg.index_code.clone()),
            notional,
            if fixed { 0.0 } else { spread },
        ))
    }

    /// The same trade from the other side: pays what was received and
    /// receives what was paid, the spread staying on the leg that quotes it
    /// and the resetting leg staying the leg that resets.
    #[must_use]
    pub fn reversed(self) -> Self {
        let flip = |side: Direction| match side {
            Direction::Pay => Direction::Receive,
            Direction::Receive => Direction::Pay,
        };
        Self {
            pay: self.recv,
            recv: self.pay,
            fx_spot: 1.0 / self.fx_spot,
            spread_leg: flip(self.spread_leg),
            resetting_leg: self.resetting_leg.map(flip),
        }
    }

    /// The leg on `side`.
    #[must_use]
    pub fn leg(&self, side: Direction) -> &CrossCurrencyLeg {
        match side {
            Direction::Pay => &self.pay,
            Direction::Receive => &self.recv,
        }
    }
}

/// A compiled leg's first accrual start and last accrual end, its principal
/// exchanges aside — the dates a cross-currency leg exchanges on.
fn accrual_span(leg: &Leg) -> Option<(Date, Date)> {
    let mut accruing = leg
        .coupons()
        .iter()
        .filter(|c| !matches!(c, AnyCoupon::Redemption(_) | AnyCoupon::CpiRedemption(_)));
    let first = accruing.next()?;
    let last = accruing.next_back().unwrap_or(first);
    Some((first.accrual_start()?, last.accrual_end()?))
}

/// One conversion per payment of a non-deliverable cross-currency leg, in leg
/// order: an initial exchange at the agreed `deal` rate, a final exchange the
/// lag before it pays, and each coupon by `anchor` — the lag before its
/// payment, or before its period end for value on it (EMTA-ISDA MP8).
fn nd_conversions(
    leg: &Leg,
    terms: &crate::statics::templates::nds::NdsFxTerms,
    anchor: crate::statics::templates::xccy::FixingAnchor,
    deal: f64,
) -> Vec<Conversion> {
    use crate::statics::templates::xccy::FixingAnchor;
    let pays = leg.accumulation().pays();
    let mut conversions = Vec::new();
    let mut accumulated = false;
    let last_end = leg
        .coupons()
        .iter()
        .filter_map(AnyCoupon::accrual_end)
        .next_back();
    // The initial exchange is the one paid before any rate-bearing coupon —
    // by position, so a short notional's is found as a long one's is.
    let first_coupon = leg
        .coupons()
        .iter()
        .position(|c| !matches!(c, AnyCoupon::Redemption(_)));
    for (i, c) in leg.coupons().iter().enumerate() {
        if let AnyCoupon::Redemption(r) = c {
            conversions.push(if first_coupon.is_some_and(|f| i < f) {
                Conversion::Agreed(deal)
            } else {
                let (fixing, value) = terms.fixing_for_payment(r.payment_date);
                Conversion::Fixing { fixing, value }
            });
            continue;
        }
        if pays.is_some() {
            if accumulated {
                continue;
            }
            accumulated = true;
        }
        let payment = pays.unwrap_or_else(|| c.payment_date());
        let period_end = if pays.is_some() {
            last_end
        } else {
            c.accrual_end()
        };
        let (fixing, value) = match (anchor, period_end) {
            (FixingAnchor::PeriodEnd, Some(end)) => terms.fixing_for_period_end(end),
            _ => terms.fixing_for_payment(payment),
        };
        conversions.push(Conversion::Fixing { fixing, value });
    }
    conversions
}

/// The index a cross-currency leg floats on: the template's own where the
/// leg was stated on a value, else the registry's for its code.
fn xccy_leg_index(leg: &crate::statics::templates::xccy::XccyLegTemplate) -> Option<AnyIndex> {
    leg.index
        .clone()
        .or_else(|| index_registry::lookup(&leg.index_code))
}

/// `leg` with every IBOR coupon projected over its own accrual period rather
/// than its index's tenor: the same coupons, fixing on the same dates.
fn over_accrual(leg: &Leg, index: &crate::statics::indices::IborIndex) -> Leg {
    Leg::new(
        leg.coupons()
            .iter()
            .cloned()
            .map(|coupon| match coupon {
                AnyCoupon::Ibor(c) => AnyCoupon::Ibor(crate::cashflows::coupons::IborCoupon {
                    fixing_window: Some(crate::cashflows::legs::par_fixing_window(
                        index,
                        c.accrual_start,
                        c.accrual_end,
                    )),
                    ..c
                }),
                other => other,
            })
            .collect(),
        leg.direction(),
    )
}

// --- inflation swaps -----------------------------------------------------------

/// Which leg an inflation swap's holder receives: the index-linked leg, or
/// the fixed leg against it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum InflationReceives {
    /// Receives the inflation leg and pays fixed — the booking default.
    Inflation,
    /// Receives fixed and pays the inflation leg.
    Fixed,
}

impl_vocabulary! {
    InflationReceives, "inflation swap receiving leg";
    Inflation => "inflation";
    Fixed     => "fixed";
}

/// `+1` receiving inflation and paying fixed, `−1` the reverse.
impl crate::core::sides::TradeSide for InflationReceives {
    fn sign(self) -> f64 {
        match self {
            InflationReceives::Inflation => 1.0,
            InflationReceives::Fixed => -1.0,
        }
    }

    fn reversed(self) -> Self {
        match self {
            InflationReceives::Inflation => InflationReceives::Fixed,
            InflationReceives::Fixed => InflationReceives::Inflation,
        }
    }
}

/// A zero-coupon inflation swap: one payment each side at maturity, the
/// inflation side paying the index's growth over the swap's life and the fixed
/// side the growth its rate implies.
///
/// **It holds two dates, not a base level.** A base index frozen onto the trade
/// would be a market observation stored as contract data — the same mistake
/// [`IborCoupon`](crate::cashflows::coupons::IborCoupon) documents for a
/// published fixing — and it would put the swap's ratio on a different footing
/// from the linker's, which reads its observation from the view. Both dates are
/// observed through [`PricingView::observed_index_level`], so a printed fixing
/// at either end displaces the curve on exactly the rule a linker applies.
///
/// [`PricingView::observed_index_level`]: crate::market::context::PricingView::observed_index_level
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ZeroCouponInflationSwap {
    /// The swap's currency.
    pub currency: Currency,
    /// The price index, by registry code.
    pub index: String,
    /// What the swap is collateralised against.
    pub collateral: CollateralSpec,
    /// The base date: the flow date whose lagged observation is the
    /// denominator of the swap's index ratio.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub base_date: Date,
    /// Maturity: the flow date whose lagged observation is the numerator, and
    /// the single payment date of both sides before [`payment`](Self::payment)
    /// rolls it.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// The notional.
    pub notional: f64,
    /// The fixed rate, as a decimal.
    pub fixed_rate: f64,
    /// The fixed side's day count over the whole life.
    pub fixed_day_count: DayCountFraction,
    /// How the fixed rate accrues over the life. `Compounded` is the quoted
    /// convention: a zero-coupon inflation swap is quoted as an annually compounded rate.
    pub fixed_compounding: AccrualCompounding,
    /// The indexation lag, in whole months — the same rule a linker's is.
    pub lag_months: u32,
    /// `+1` pays the fixed rate and receives inflation; `−1` the reverse.
    pub receives: InflationReceives,
    /// An agreed base index level, the ratio's denominator in place of the
    /// observed base. `None` observes it.
    pub base_index: Option<f64>,
    /// How each observation reads inside the month, where the trade states
    /// its own convention. `None` reads the index's registered one.
    pub interpolation: Option<crate::statics::indices::price::IndexInterpolation>,
    /// How the maturity rolls to the payment date. The index is still observed
    /// at the unadjusted maturity; only the payment and its discounting move.
    pub payment: crate::cashflows::legs::PaymentRule,
}

impl crate::instruments::Product for ZeroCouponInflationSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        vec![("base_date", self.base_date), ("maturity", self.maturity)]
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // Both inflation swaps scale an index ratio at valuation rather
        // than holding coupons: there is no rate to fix and no strip to
        // compile, so neither has a leg to hand out.
        None
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        Some(self.payment_date())
    }
}

impl ZeroCouponInflationSwap {
    /// A payer of the fixed rate on `index`, from `base_date` to `maturity`.
    #[must_use]
    pub fn new(
        currency: Currency,
        index: impl Into<String>,
        base_date: Date,
        maturity: Date,
        notional: f64,
        fixed_rate: f64,
        lag_months: u32,
    ) -> Self {
        Self {
            currency,
            index: index.into(),
            collateral: CollateralSpec::Currency(currency),
            base_date,
            maturity,
            notional,
            fixed_rate,
            fixed_day_count: DayCountFraction::Act365Fixed,
            fixed_compounding: AccrualCompounding::Compounded,
            lag_months,
            receives: InflationReceives::Inflation,
            base_index: None,
            interpolation: None,
            payment: crate::cashflows::legs::PaymentRule::none(),
        }
    }

    /// This swap paying on its maturity rolled on `calendar` under
    /// `convention`, as [`FixedRateBond::with_payment_calendar`] rolls a
    /// bond's. The index ratio still reads the unadjusted maturity.
    ///
    /// [`FixedRateBond::with_payment_calendar`]: crate::instruments::bonds::FixedRateBond::with_payment_calendar
    #[must_use]
    pub fn with_payment_calendar(
        mut self,
        calendar: Arc<dyn Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        self.payment = rolled_payment(calendar, convention);
        self
    }

    /// The date both sides pay: the maturity, rolled if a payment calendar is set.
    #[must_use]
    pub fn payment_date(&self) -> Date {
        self.payment.payment_date(self.maturity)
    }

    /// This swap's index ratio over the agreed base level `level` rather than
    /// the level observed for its base date.
    #[must_use]
    pub fn with_base_index(mut self, level: f64) -> Self {
        self.base_index = Some(level);
        self
    }

    /// This swap observing its index under `interpolation` rather than the
    /// index's registered convention.
    #[must_use]
    pub fn with_interpolation(
        mut self,
        interpolation: crate::statics::indices::price::IndexInterpolation,
    ) -> Self {
        self.interpolation = Some(interpolation);
        self
    }

    /// The side receiving the fixed rate and paying inflation.
    #[must_use]
    pub fn with_receives(mut self, receives: InflationReceives) -> Self {
        self.receives = receives;
        self
    }

    /// Sets the fixed rate.
    #[must_use]
    pub fn with_fixed_rate(mut self, fixed_rate: f64) -> Self {
        self.fixed_rate = fixed_rate;
        self
    }

    /// Sets the fixed side's day count and compounding.
    #[must_use]
    pub fn accruing(
        mut self,
        day_count: DayCountFraction,
        compounding: AccrualCompounding,
    ) -> Self {
        self.fixed_day_count = day_count;
        self.fixed_compounding = compounding;
        self
    }

    /// The fixed side's year fraction over the whole life.
    #[must_use]
    pub fn fixed_year_fraction(&self) -> f64 {
        self.fixed_day_count
            .year_fraction(self.base_date, self.maturity)
    }
}

/// A year-on-year inflation swap: a strip of annual index ratios against a
/// strip of fixed coupons, each period settling on its own end date.
///
/// The same observation rule as the zero-coupon swap, applied once per period
/// rather than once over the life — which is the only difference between them.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct YoyInflationSwap {
    /// The swap's currency.
    pub currency: Currency,
    /// The price index, by registry code.
    pub index: String,
    /// What the swap is collateralised against.
    pub collateral: CollateralSpec,
    /// The period boundaries: `n + 1` dates delimiting `n` annual periods. The
    /// first is the base observation and pays nothing; each of the rest is its
    /// period's observation and, rolled by [`payment`](Self::payment), its
    /// payment date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub dates: Vec<Date>,
    /// The notional.
    pub notional: f64,
    /// The fixed rate, as a decimal.
    pub fixed_rate: f64,
    /// The accrual day count each period's year fraction is taken on.
    pub day_count: DayCountFraction,
    /// The indexation lag, in whole months.
    pub lag_months: u32,
    /// `+1` pays the fixed rate and receives inflation; `−1` the reverse.
    pub receives: InflationReceives,
    /// How each period end rolls to its payment date. Observations still read
    /// the unadjusted boundaries.
    pub payment: crate::cashflows::legs::PaymentRule,
    /// How each observation reads inside the month, where the trade states
    /// its own convention. `None` reads the index's registered one.
    pub interpolation: Option<crate::statics::indices::price::IndexInterpolation>,
}

impl crate::instruments::Product for YoyInflationSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        match (self.dates.first(), self.dates.last()) {
            (Some(&base), Some(&maturity)) if self.dates.len() > 1 => {
                vec![("base_date", base), ("maturity", maturity)]
            }
            _ => Vec::new(),
        }
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        // The last boundary is the last payment; a swap generated with no
        // periods carries only its base date, which pays nothing. `get(1)`
        // is the test that a second boundary exists at all, so this reaches
        // the last one without an unwrap to justify.
        self.dates
            .get(1)
            .and(self.dates.last())
            .map(|&end| self.payment_date(end))
    }
}

impl YoyInflationSwap {
    /// A payer of the fixed rate, over annual periods from `base_date` up to
    /// and including `maturity`.
    ///
    /// The boundaries are generated by the crate's own calendar-blind period
    /// arithmetic and are **unadjusted**, and each observation reads them so.
    /// Rolling a boundary would move what a daily-interpolated index reads, so
    /// only payments roll, through
    /// [`with_payment_calendar`](Self::with_payment_calendar). A whole-year
    /// fixed side is [`accruing`](Self::accruing) on
    /// [`DayCountFraction::ActActAfb`].
    ///
    /// A `maturity` on or before `base_date` yields a swap with no periods,
    /// which values at zero.
    #[must_use]
    pub fn new(
        currency: Currency,
        index: impl Into<String>,
        base_date: Date,
        maturity: Date,
        notional: f64,
        fixed_rate: f64,
        lag_months: u32,
    ) -> Self {
        let annual = Period {
            multiplier: 1,
            unit: PeriodUnit::Year,
        };
        let mut dates = vec![base_date];
        let mut next = crate::statics::calendars::add_period(base_date, annual);
        while next < maturity {
            dates.push(next);
            next = crate::statics::calendars::add_period(next, annual);
        }
        if maturity > base_date {
            dates.push(maturity);
        }
        Self::from_dates(currency, index, dates, notional, fixed_rate, lag_months)
    }

    /// A swap over caller-supplied boundaries: `n + 1` dates for `n` periods.
    #[must_use]
    pub fn from_dates(
        currency: Currency,
        index: impl Into<String>,
        dates: Vec<Date>,
        notional: f64,
        fixed_rate: f64,
        lag_months: u32,
    ) -> Self {
        Self {
            currency,
            index: index.into(),
            collateral: CollateralSpec::Currency(currency),
            dates,
            notional,
            fixed_rate,
            day_count: DayCountFraction::Act365Fixed,
            lag_months,
            receives: InflationReceives::Inflation,
            payment: crate::cashflows::legs::PaymentRule::none(),
            interpolation: None,
        }
    }

    /// This swap observing its index under `interpolation` rather than the
    /// index's registered convention.
    #[must_use]
    pub fn with_interpolation(
        mut self,
        interpolation: crate::statics::indices::price::IndexInterpolation,
    ) -> Self {
        self.interpolation = Some(interpolation);
        self
    }

    /// This swap paying each period on its end rolled on `calendar` under
    /// `convention`. Each observation still reads the unadjusted end.
    #[must_use]
    pub fn with_payment_calendar(
        mut self,
        calendar: Arc<dyn Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        self.payment = rolled_payment(calendar, convention);
        self
    }

    /// The date the period ending on `period_end` pays.
    #[must_use]
    pub fn payment_date(&self, period_end: Date) -> Date {
        self.payment.payment_date(period_end)
    }

    /// The side receiving the fixed rate and paying inflation.
    #[must_use]
    pub fn with_receives(mut self, receives: InflationReceives) -> Self {
        self.receives = receives;
        self
    }

    /// Sets the fixed rate.
    #[must_use]
    pub fn with_fixed_rate(mut self, fixed_rate: f64) -> Self {
        self.fixed_rate = fixed_rate;
        self
    }

    /// Sets the accrual day count.
    #[must_use]
    pub fn accruing(mut self, day_count: DayCountFraction) -> Self {
        self.day_count = day_count;
        self
    }

    /// The periods, as `(observation start, observation end, year fraction)`.
    ///
    /// One walk, so the valuation and the par rate cannot disagree about how
    /// many periods there are or what each accrues.
    #[must_use]
    pub fn periods(&self) -> Vec<(Date, Date, f64)> {
        self.dates
            .windows(2)
            .map(|w| (w[0], w[1], self.day_count.year_fraction(w[0], w[1])))
            .collect()
    }
}

/// A payment that rolls its date on `calendar` under `convention`, with no lag.
pub(crate) fn rolled_payment(
    calendar: Arc<dyn Calendar>,
    convention: crate::statics::conventions::BusinessDayConvention,
) -> crate::cashflows::legs::PaymentRule {
    // A zero-offset `Days` lag rolls under the convention; see
    // `FixedRateBond::with_payment_calendar` for why not `BusinessDays`.
    crate::cashflows::legs::PaymentRule::from_lag(Some(
        crate::cashflows::adjustments::LagAdjustment {
            offset: 0,
            unit: crate::statics::conventions::DayType::Calendar,
            convention,
            calendar,
        },
    ))
}
