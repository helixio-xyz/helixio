//! Legs: a compiled list of coupons, and how to value one.
//!
//! A leg is built once and valued many times. Everything a calendar decides —
//! boundary rolls, payment lags, index windows, daily observation strips — is
//! resolved when the leg is constructed, so a valuation walks dates and never a
//! calendar. The stored leg is passive throughout; a mode enters only through
//! the curves passed to [`Leg::npv`].
//!
//! There is **one** leg type, not one per coupon kind. A floating coupon needs a
//! curve to project and a fixed one does not, but with the coupon set closed and
//! projection taking an optional forward curve, that distinction stops being a
//! type and becomes a variant.
//!
//! A leg does not take *a* projection curve: it takes a [`CurveByIndex`] and
//! asks it for each coupon's curve by the index the coupon names. A single
//! curve serves a single-index leg through [`OneCurve`]; a pricing view serves
//! a leg on any number of declared indices; a leg of fixed coupons takes
//! [`NoCurve`].

use std::sync::Arc;

use jiff::civil::Date;

use super::adjustments::LagAdjustment;
use super::coupons::{
    AnyCoupon, Direction, FixedRateCoupon, FixingWindow, IborCoupon, InterpolatedStub, Observation,
    OvernightCoupon, StubTenor,
};
use super::primitives::{Cashflow, CashflowError};

/// What one pass over a leg's future coupons produces: projected amounts,
/// the discount factor at each payment, and — when asked for — each coupon's
/// basis-point weight. The two vectors a leg-level measure fuses over.
type LegWalk<R> = (Vec<R>, Vec<R>, Vec<f64>);
use crate::core::scalar::Scalar;
use crate::curves::discount::YieldCurve;
use crate::marketdata::fixings::FixingsView;
use crate::statics::calendars::Calendar;
use crate::statics::conventions::{AccrualCompounding, BusinessDayConvention, StubPeriodType};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;
use crate::statics::schedules::{Schedule, ScheduleError};
use crate::statics::time::period::Period;

/// Projection curves, by the index that names them.
///
/// **A coupon is projected off the curve its index names.** Every floating
/// coupon carries its index's registry code, and that code is what a market
/// keys its projection curves by, so a leg asks this for each coupon rather
/// than taking one curve for all of them. That is what lets one leg carry
/// coupons on two indices — a stub read off two tenors' curves, a basis leg
/// beside its base — without the caller routing curves by position.
///
/// Two sources implement it: a pricing view (from the declaration it was
/// resolved for, so an index the product did not declare gets no curve) and
/// [`OneCurve`], which answers every index with one curve and is how a caller
/// holding a single curve prices a single-index leg.
///
/// A leg takes the source as a type parameter rather than a `&dyn`, so the
/// single-curve adapter's answer inlines to the curve it holds and a
/// single-index leg pays nothing per coupon for the lookup; a `&dyn` source
/// still fits, being `?Sized`.
pub trait CurveByIndex<R: Scalar> {
    /// The curve a coupon naming `index` projects off, or `None` where this
    /// source holds no curve for it.
    ///
    /// **A missing index yields no curve rather than a substitute.** Handing
    /// back some other curve is how a leg comes to be valued off a curve it
    /// never reads. A coupon whose reset has already fixed needs no curve and
    /// is unaffected; one that must project and has none raises a refusal
    /// naming the index.
    fn curve(&self, index: &str) -> Option<&dyn YieldCurve<R>>;

    /// [`curve`](Self::curve) for a coupon's own index, which a fixed coupon
    /// does not have.
    fn curve_of(&self, index: Option<&str>) -> Option<&dyn YieldCurve<R>> {
        index.and_then(|index| self.curve(index))
    }

    /// Whether two different indices can be answered with two different
    /// curves. A source holding one curve for every index cannot, and a stub
    /// that interpolates between two tenors must not be valued through it:
    /// it would blend one curve with itself.
    fn distinguishes_indices(&self) -> bool {
        true
    }

    /// What a CMS coupon still to fix pays as a rate — the CMS rate its
    /// swap index fixes, convexity-adjusted off the swaption smile, geared,
    /// spread and with its payoff — or `None` where this source cannot
    /// replicate it: a curve source holds no discount curve and no swaption
    /// vols, and the coupon is then refused by name.
    fn cms_rate(
        &self,
        _coupon: &crate::cashflows::coupons::CmsCoupon,
        _as_of: Date,
    ) -> Option<Result<R, crate::cashflows::primitives::CashflowError>> {
        None
    }

    /// The cap vol surface a capped or floored coupon in `currency` values
    /// its options off, or `None` where this source holds none — a curve
    /// source is not a vol source, and a coupon's option still to fix is then
    /// refused by name rather than valued at its forward.
    fn cap_vol(
        &self,
        _currency: crate::statics::money::Currency,
    ) -> Option<&crate::marketdata::rate_vol::RateSmileView<'_, R>> {
        None
    }

    /// The year-on-year optionlet vol surface a capped, floored or digital
    /// YoY inflation coupon on `index` values its options off, or `None`
    /// where this source holds none — and the option still to fix is then
    /// refused by name.
    fn yoy_vol(
        &self,
        _index: &str,
    ) -> Option<&crate::marketdata::inflation_vol::InflationVolView<'_, R>> {
        None
    }

    /// The zero-coupon CPI option vol surface a collared CPI notional on
    /// `index` values its options off, or `None` where this source holds none
    /// — and the option still to fix is then refused by name.
    fn cpi_vol(
        &self,
        _index: &str,
    ) -> Option<&crate::marketdata::inflation_vol::InflationVolView<'_, R>> {
        None
    }

    /// The level of price index `index` a flow on `date` is scaled by, under
    /// the index's lag and interpolation, or `None` where this source holds no
    /// inflation for it — a curve source is not an index source, and a CPI
    /// coupon is then refused by name.
    ///
    /// # Errors
    /// Whatever the inflation curve reports.
    fn index_level(
        &self,
        _index: &str,
        _lag_months: u32,
        _date: Date,
    ) -> Result<Option<R>, CashflowError> {
        Ok(None)
    }
}

/// One curve for every index — the single-curve source.
///
/// A caller holding one projection curve for a single-index leg passes this,
/// and the leg projects every coupon off it without reading names. The curve
/// is the caller's choice and is vouched for by the caller; a source that enforces a
/// declaration is the pricing view.
#[derive(Clone, Copy)]
pub struct OneCurve<'a, R: Scalar>(pub &'a dyn YieldCurve<R>);

impl<R: Scalar> CurveByIndex<R> for OneCurve<'_, R> {
    fn curve(&self, _index: &str) -> Option<&dyn YieldCurve<R>> {
        Some(self.0)
    }

    fn distinguishes_indices(&self) -> bool {
        false
    }
}

/// No projection curve at all — a leg of fixed coupons, or one whose every
/// reset has already fixed.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCurve;

impl<R: Scalar> CurveByIndex<R> for NoCurve {
    fn curve(&self, _index: &str) -> Option<&dyn YieldCurve<R>> {
        None
    }
}

/// How a leg's coupons combine into what the leg is worth.
///
/// **A leg is not always a sum.** Almost every leg pays each coupon on its own
/// date and is worth the total of those payments discounted to their own dates.
/// A zero-coupon swap's two sides are not: each accrues over the whole life and
/// pays *once*, so summing their coupons gives a number close enough to the
/// right one to be mistaken for it — on a five-year swap of ten million, close
/// by about a pound. Which rule a leg follows therefore belongs to the leg,
/// where one implementation can serve every reader, rather than to whichever
/// pricer happens to know.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Accumulation {
    /// Each coupon pays on its own date, and the leg is worth their sum. Every
    /// leg but a zero-coupon swap's two.
    #[default]
    PerCoupon,
    /// A strip of rates compounding period by period into **one** payment at
    /// `pays`: `N · (∏(1 + rᵢ·τᵢ) − 1)`.
    ///
    /// A zero-coupon swap's floating side. There is no telescoping to a
    /// discount-factor ratio here — the index windows do not tile the accruals
    /// — so this is genuinely a product over the strip.
    CompoundedStrip {
        /// The single date the accumulated amount is paid on.
        #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
        pays: Date,
    },
    /// One rate accruing over its own period into **one** payment at `pays`:
    /// `N · (growth − 1)` under `compounding`.
    ///
    /// A zero-coupon swap's fixed side. **Not** `CompoundedStrip` over a single
    /// coupon: the rate is quoted as an annual one accruing over the whole
    /// life, so the growth is `(1 + K)^τ` where a strip of one would give
    /// `1 + K·τ`. The two are different numbers and the market means this one.
    AccruedRate {
        /// The single date the accumulated amount is paid on.
        #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
        pays: Date,
        /// How the rate accrues over the period.
        compounding: AccrualCompounding,
    },
}

impl Accumulation {
    /// The rule's name, as the leg surface reports it.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Accumulation::PerCoupon => "per_coupon",
            Accumulation::CompoundedStrip { .. } => "compounded_strip",
            Accumulation::AccruedRate { .. } => "accrued_rate",
        }
    }
}

impl Accumulation {
    /// The date a non-summing leg pays on, or `None` for a per-coupon leg.
    #[must_use]
    pub fn pays(self) -> Option<Date> {
        match self {
            Accumulation::PerCoupon => None,
            Accumulation::CompoundedStrip { pays } | Accumulation::AccruedRate { pays, .. } => {
                Some(pays)
            }
        }
    }
}

/// How one payment of a non-deliverable leg converts into the settlement
/// currency: at an FX fixing on a date, or at a rate agreed at trade.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Conversion {
    /// At the FX fixing printed on `fixing` — FpML's `fxFixingDate` for this
    /// payment. Until it prints, at the parity forward for `value`, the
    /// fixing's value date, which need not be the payment date (EMTA-ISDA MP8
    /// fixes a cross-currency coupon before its period end and pays after).
    Fixing {
        /// The date the rate is observed.
        #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
        fixing: Date,
        /// The date the observed rate is for: the forward's settlement.
        #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
        value: Date,
    },
    /// At a rate written into the trade, in reference units per one
    /// settlement unit (KRW per USD) whichever way the fixing series is
    /// keyed — the deal
    /// rate of an initial exchange. Known at
    /// trade, so it carries no FX risk and needs no fixing.
    Agreed(f64),
}

impl Conversion {
    /// The fixing date, or `None` for an agreed rate.
    #[must_use]
    pub fn fixing_date(&self) -> Option<Date> {
        match self {
            Conversion::Fixing { fixing, .. } => Some(*fixing),
            Conversion::Agreed(_) => None,
        }
    }
}

/// How a leg's payments settle when they are not paid in the currency they
/// accrue in: each converted into `settlement` — a non-deliverable leg, as an
/// NDS's two legs and an NDCCS's reference leg are.
///
/// The conversions are contract terms, one per payment the leg makes (see
/// [`Leg::payment_dates`]), stored when the leg is built rather than derived
/// at pricing time — as an [`FxForward`](crate::instruments::fx::FxForward)
/// stores its fixing date.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NonDeliverable {
    /// The currency the converted payments are made in.
    pub settlement: Currency,
    /// The FX fixing: the pair's canonical key with the settlement currency
    /// as base (`FX-USDKRW`), or the cross of the reference currency's key and
    /// the settlement currency's against USD.
    pub fx_index: crate::marketdata::fixings::FixingSource,
    /// One conversion per payment, in the order of [`Leg::payment_dates`].
    pub conversions: Vec<Conversion>,
}

/// Why a leg could not be made non-deliverable.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum NonDeliverableError {
    /// The settlement currency is the currency the leg accrues in.
    SameCurrency {
        /// The currency named for both.
        currency: Currency,
    },
    /// The FX fixing is not between the leg's and the settlement currency.
    OutsidePair {
        /// The fixing named.
        fx_index: crate::marketdata::fixings::FixingSource,
        /// The leg's currency.
        currency: Currency,
        /// The settlement currency.
        settlement: Currency,
    },
    /// The conversions do not number the leg's payments.
    CountMismatch {
        /// Payments the leg makes.
        payments: usize,
        /// Conversions given.
        fixings: usize,
    },
    /// A payment's fixing is after the payment itself.
    FixingAfterPayment {
        /// The payment's position in the leg.
        payment: usize,
        /// Its fixing date.
        fixing_date: Date,
        /// Its payment date.
        payment_date: Date,
    },
    /// A payment's fixing is for a value date before the fixing itself.
    ValueBeforeFixing {
        /// The payment's position in the leg.
        payment: usize,
        /// Its fixing date.
        fixing_date: Date,
        /// Its value date.
        value_date: Date,
    },
    /// A payment's agreed rate is not a positive number.
    NonPositiveAgreedRate {
        /// The payment's position in the leg.
        payment: usize,
        /// The rate given.
        rate: f64,
    },
    /// A principal exchange was added to a leg that already settles
    /// non-deliverably, so the new payment has no conversion.
    UnconvertedExchange,
}

impl std::fmt::Display for NonDeliverableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NonDeliverableError::SameCurrency { currency } => write!(
                f,
                "a leg accruing in {currency} cannot settle non-deliverably in {currency}"
            ),
            NonDeliverableError::OutsidePair {
                fx_index,
                currency,
                settlement,
            } => write!(
                f,
                "{fx_index} is not the {settlement}/{currency} pair the leg converts on"
            ),
            NonDeliverableError::CountMismatch { payments, fixings } => write!(
                f,
                "the leg makes {payments} payments but {fixings} FX conversions were given"
            ),
            NonDeliverableError::FixingAfterPayment {
                payment,
                fixing_date,
                payment_date,
            } => write!(
                f,
                "payment {payment} fixes on {fixing_date}, after it pays on {payment_date}"
            ),
            NonDeliverableError::ValueBeforeFixing {
                payment,
                fixing_date,
                value_date,
            } => write!(
                f,
                "payment {payment} fixes on {fixing_date} for value on {value_date}, before the fixing"
            ),
            NonDeliverableError::NonPositiveAgreedRate { payment, rate } => write!(
                f,
                "payment {payment} converts at an agreed rate of {rate}, which is not positive"
            ),
            NonDeliverableError::UnconvertedExchange => write!(
                f,
                "an exchange added to a non-deliverable leg has no conversion; exchange principal before settling the leg"
            ),
        }
    }
}

impl std::error::Error for NonDeliverableError {}

/// A compiled leg: coupons in payment order, the side they are on, how they
/// combine, and — for a non-deliverable leg — how they settle.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Leg {
    coupons: Vec<AnyCoupon>,
    direction: Direction,
    accumulation: Accumulation,
    non_deliverable: Option<NonDeliverable>,
}

impl Leg {
    /// A leg from already-resolved coupons, each paying on its own date.
    #[must_use]
    pub fn new(coupons: Vec<AnyCoupon>, direction: Direction) -> Self {
        Self {
            coupons,
            direction,
            accumulation: Accumulation::PerCoupon,
            non_deliverable: None,
        }
    }

    /// A leg whose coupons accumulate into one payment rather than paying
    /// separately — a zero-coupon swap's fixed or floating side.
    #[must_use]
    pub fn accumulating(
        coupons: Vec<AnyCoupon>,
        direction: Direction,
        accumulation: Accumulation,
    ) -> Self {
        Self {
            coupons,
            direction,
            accumulation,
            non_deliverable: None,
        }
    }

    /// The dates this leg pays on, one per payment, in leg order: each
    /// coupon's when it pays per coupon; when it accumulates, its single
    /// payment date in place of its first accruing coupon. A principal
    /// exchange is always a payment of its own, so an accumulating leg's
    /// exchanges stand beside its one accumulated payment.
    #[must_use]
    pub fn payment_dates(&self) -> Vec<Date> {
        match self.accumulation.pays() {
            Some(pays) => {
                let mut dates = Vec::new();
                let mut accumulated = false;
                for c in &self.coupons {
                    if is_exchange(c) {
                        dates.push(c.payment_date());
                    } else if !accumulated {
                        dates.push(pays);
                        accumulated = true;
                    }
                }
                dates
            }
            None => self.coupons.iter().map(AnyCoupon::payment_date).collect(),
        }
    }

    /// This leg with principal exchanged: `initial` paid first and `last`
    /// paid last, each a `(date, amount)` in the leg's currency signed as the
    /// leg is oriented — a receive-oriented cross-currency leg pays out its
    /// notional at the start (negative) and takes it back at the end. Kept
    /// as [`Redemption`](crate::cashflows::coupons::Redemption) flows in the
    /// leg, so a valuation, its records and any conversion read one list.
    ///
    /// # Errors
    /// [`NonDeliverableError::UnconvertedExchange`] when the leg already
    /// settles non-deliverably and an exchange is added: its conversions
    /// number the payments it had, and a new payment has none. Exchange
    /// principal first, then settle the leg.
    pub fn with_exchanges(
        self,
        initial: Option<(Date, f64)>,
        last: Option<(Date, f64)>,
    ) -> Result<Self, NonDeliverableError> {
        if self.non_deliverable.is_some() && (initial.is_some() || last.is_some()) {
            return Err(NonDeliverableError::UnconvertedExchange);
        }
        Ok(self.exchanging(initial, last))
    }

    /// [`with_exchanges`](Self::with_exchanges) on a leg the caller knows is
    /// deliverable.
    pub(crate) fn exchanging(
        mut self,
        initial: Option<(Date, f64)>,
        last: Option<(Date, f64)>,
    ) -> Self {
        debug_assert!(self.non_deliverable.is_none());
        let Some(currency) = self.currency() else {
            return self;
        };
        let flow = |(date, amount): (Date, f64)| {
            AnyCoupon::Redemption(crate::cashflows::coupons::Redemption {
                payment_date: date,
                payment_ordinal: crate::dates::ordinal(date),
                amount,
                currency,
            })
        };
        if let Some(initial) = initial {
            self.coupons.insert(0, flow(initial));
        }
        if let Some(last) = last {
            self.coupons.push(flow(last));
        }
        self
    }

    /// This leg without its principal exchanges: its rate-bearing coupons,
    /// a non-deliverable leg keeping the conversions they pay at.
    #[must_use]
    pub fn without_exchanges(self) -> Self {
        self.dropping_exchanges(|_| true)
    }

    /// This leg without its initial exchange — every exchange paid before
    /// its first rate-bearing coupon — and that exchange's conversion on a
    /// non-deliverable leg. Read by position, not by sign, so a leg on a
    /// negative notional loses the same exchange.
    #[must_use]
    pub fn without_initial_exchange(self) -> Self {
        let Some(first) = self.coupons.iter().position(|c| !is_exchange(c)) else {
            return self;
        };
        self.dropping_exchanges(|i| i < first)
    }

    /// This leg without the exchanges at the coupon positions `drop` picks,
    /// a non-deliverable leg's conversions for them taken out with them, so
    /// the conversions still number its payments.
    fn dropping_exchanges(mut self, drop: impl Fn(usize) -> bool) -> Self {
        let dropped: Vec<bool> = self
            .coupons
            .iter()
            .enumerate()
            .map(|(i, c)| is_exchange(c) && drop(i))
            .collect();
        if let Some(nd) = &mut self.non_deliverable {
            // One conversion per payment, as `payment_dates` numbers them:
            // each exchange, and each coupon or the one accumulated payment.
            let accumulates = self.accumulation.pays().is_some();
            let mut kept = Vec::new();
            let mut accumulated = false;
            for (c, &d) in self.coupons.iter().zip(&dropped) {
                if is_exchange(c) {
                    kept.push(!d);
                } else if !accumulates || !accumulated {
                    kept.push(true);
                    accumulated = true;
                }
            }
            let mut kept = kept.into_iter();
            nd.conversions.retain(|_| kept.next().unwrap_or(true));
        }
        let mut dropped = dropped.into_iter();
        self.coupons.retain(|_| !dropped.next().unwrap_or(false));
        self
    }

    /// This leg's principal exchanges, `(date, signed amount)` in leg order,
    /// the leg's direction not applied.
    #[must_use]
    pub fn exchanges(&self) -> Vec<(Date, f64)> {
        self.coupons
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Redemption(r) => Some((r.payment_date, r.amount)),
                _ => None,
            })
            .collect()
    }

    /// This leg settling non-deliverably: each payment converted into
    /// `nd.settlement` at the FX fixing on its date.
    ///
    /// # Errors
    /// [`NonDeliverableError`] when the settlement currency is the leg's own,
    /// the FX series is not their pair, the fixing dates do not number the
    /// payments, or a payment fixes after it pays — each naming what failed.
    pub fn with_non_deliverable(mut self, nd: NonDeliverable) -> Result<Self, NonDeliverableError> {
        let payments = self.payment_dates();
        if let Some(currency) = self.coupons.first().map(AnyCoupon::currency) {
            if currency == nd.settlement {
                return Err(NonDeliverableError::SameCurrency { currency });
            }
            // A single key is the pair either way round; a cross fixes the
            // leg's currency against the settlement currency through USD.
            let (s, c) = (nd.settlement.code(), currency.code());
            let between = match nd.fx_index.currencies() {
                Some((a, b)) => match nd.fx_index {
                    crate::marketdata::fixings::FixingSource::Single(_) => {
                        (a, b) == (s, c) || (a, b) == (c, s)
                    }
                    crate::marketdata::fixings::FixingSource::Cross { .. } => (a, b) == (s, c),
                },
                None => false,
            };
            if !between {
                return Err(NonDeliverableError::OutsidePair {
                    fx_index: nd.fx_index,
                    currency,
                    settlement: nd.settlement,
                });
            }
        }
        if payments.len() != nd.conversions.len() {
            return Err(NonDeliverableError::CountMismatch {
                payments: payments.len(),
                fixings: nd.conversions.len(),
            });
        }
        for (i, (conversion, pays)) in nd.conversions.iter().zip(&payments).enumerate() {
            match *conversion {
                Conversion::Fixing { fixing, value } => {
                    if fixing > *pays {
                        return Err(NonDeliverableError::FixingAfterPayment {
                            payment: i,
                            fixing_date: fixing,
                            payment_date: *pays,
                        });
                    }
                    if value < fixing {
                        return Err(NonDeliverableError::ValueBeforeFixing {
                            payment: i,
                            fixing_date: fixing,
                            value_date: value,
                        });
                    }
                }
                Conversion::Agreed(rate) => {
                    if rate.is_nan() || rate <= 0.0 {
                        return Err(NonDeliverableError::NonPositiveAgreedRate {
                            payment: i,
                            rate,
                        });
                    }
                }
            }
        }
        self.non_deliverable = Some(nd);
        Ok(self)
    }

    /// How this leg settles non-deliverably, or `None` for a leg paid in the
    /// currency it accrues in.
    #[must_use]
    pub fn non_deliverable(&self) -> Option<&NonDeliverable> {
        self.non_deliverable.as_ref()
    }

    /// The payments still to come as of `as_of` — each its projected amount
    /// in the leg's own currency, unsigned and undiscounted, with its payment
    /// date and its conversion — for a non-deliverable leg; `None` for a
    /// deliverable one. A leg that accumulates makes its one payment, beside
    /// any principal exchanges.
    ///
    /// # Errors
    /// As [`cashflows`](Self::cashflows).
    #[allow(clippy::type_complexity)]
    pub fn non_deliverable_payments<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<Option<Vec<(R, Date, Conversion)>>, CashflowError> {
        let Some(nd) = &self.non_deliverable else {
            return Ok(None);
        };
        let mut out = Vec::new();
        if let Some(pays) = self.accumulation.pays() {
            let mut conversions = nd.conversions.iter();
            let mut accumulated = false;
            for c in &self.coupons {
                let exchange = is_exchange(c);
                if !exchange && accumulated {
                    continue;
                }
                let Some(conversion) = conversions.next() else {
                    break;
                };
                if exchange {
                    let date = c.payment_date();
                    if date > as_of {
                        let amount = c.project_with::<R, C>(curves, fixings, as_of)?.amount;
                        out.push((amount, date, *conversion));
                    }
                } else {
                    accumulated = true;
                    if pays > as_of {
                        let amount = self.accumulated_amount(curves, fixings, as_of)?;
                        out.push((amount, pays, *conversion));
                    }
                }
            }
            return Ok(Some(out));
        }
        for (c, conversion) in self.coupons.iter().zip(&nd.conversions) {
            let pays = c.payment_date();
            if pays <= as_of {
                continue;
            }
            let amount = c.project_with::<R, C>(curves, fixings, as_of)?.amount;
            out.push((amount, pays, *conversion));
        }
        Ok(Some(out))
    }

    /// How this leg's coupons combine.
    #[must_use]
    pub fn accumulation(&self) -> Accumulation {
        self.accumulation
    }

    /// The coupons that accrue — every one but a principal exchange.
    fn accruing(&self) -> impl Iterator<Item = &AnyCoupon> {
        self.coupons.iter().filter(|c| !is_exchange(c))
    }

    /// The coupons, in order.
    #[must_use]
    pub fn coupons(&self) -> &[AnyCoupon] {
        &self.coupons
    }

    /// The side this leg is on.
    #[must_use]
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// This leg with every fixed and CPI coupon's fixed rate set to `rate`, its
    /// dates, accruals, side and accumulation kept — the leg a par-quoted swap or
    /// CDS calibration instrument is at another quote.
    #[must_use]
    pub(crate) fn with_fixed_rate(mut self, rate: f64) -> Self {
        for coupon in &mut self.coupons {
            match coupon {
                AnyCoupon::Fixed(c) => c.fixed_rate = rate,
                AnyCoupon::Cpi(c) => c.fixed_rate = rate,
                _ => {}
            }
        }
        self
    }

    /// This leg with every IBOR, multiple-reset and overnight coupon's spread
    /// set to `spread`, everything else kept — the leg a spread-quoted basis calibration instrument is
    /// at another quote.
    #[must_use]
    pub(crate) fn with_floating_spread(mut self, spread: f64) -> Self {
        for coupon in &mut self.coupons {
            match coupon {
                AnyCoupon::Ibor(c) => c.spread = spread,
                AnyCoupon::Cms(c) => c.spread = spread,
                AnyCoupon::MultiReset(c) => c.spread = spread,
                AnyCoupon::Overnight(c) => c.spread = spread,
                _ => {}
            }
        }
        self
    }

    /// Set settlement conventions on an overnight strip.
    ///
    /// # Errors
    /// Rejects mixed legs and invalid accumulation or precision.
    pub fn with_overnight_conventions(
        mut self,
        mode: crate::statics::conventions::OvernightSpreadCompounding,
        precision: Option<u8>,
    ) -> Result<Self, crate::OvernightSettingsError> {
        for coupon in &mut self.coupons {
            let AnyCoupon::Overnight(c) = coupon else {
                return Err(crate::OvernightSettingsError::NotAnOvernightLeg);
            };
            mode.validate(c.accumulation, c.spread, precision)?;
            c.spread_compounding = mode;
            c.rounding_precision = precision;
        }
        Ok(self)
    }

    /// This leg on the other side, its coupons and accumulation untouched.
    ///
    /// A product that can be booked either way flips its legs with itself, so
    /// what `legs()` hands out is the trade rather than one canonical
    /// orientation with the real one held beside it.
    #[must_use]
    pub fn flipped(mut self) -> Self {
        self.direction = self.direction.flipped();
        self
    }

    /// This leg with `payoff` on the rate of every IBOR, overnight, CMS and
    /// year-on-year inflation coupon, and on every CPI notional — whose
    /// bounds are annualised zero-coupon rates from its base date (see
    /// [`CpiRedemption`](crate::cashflows::coupons::CpiRedemption)). Other
    /// coupons are unchanged.
    #[must_use]
    pub fn with_payoff(mut self, payoff: crate::cashflows::coupons::RatePayoff) -> Self {
        for coupon in &mut self.coupons {
            match coupon {
                AnyCoupon::Ibor(c) => c.payoff = Some(payoff),
                AnyCoupon::Overnight(c) => c.payoff = Some(payoff),
                AnyCoupon::Cms(c) => c.payoff = Some(payoff),
                AnyCoupon::YoyInflation(c) => c.payoff = Some(payoff),
                AnyCoupon::CpiRedemption(c) => c.payoff = Some(payoff),
                _ => {}
            }
        }
        self
    }

    /// This leg with `collar` on every coupon
    /// [`with_payoff`](Self::with_payoff) reaches.
    #[must_use]
    pub fn with_collar(self, collar: crate::cashflows::coupons::Collar) -> Self {
        self.with_payoff(crate::cashflows::coupons::RatePayoff::Collar(collar))
    }

    /// This leg with `digital` on every coupon
    /// [`with_payoff`](Self::with_payoff) reaches.
    #[must_use]
    pub fn with_digital(self, digital: crate::cashflows::coupons::Digital) -> Self {
        self.with_payoff(crate::cashflows::coupons::RatePayoff::Digital(digital))
    }

    /// [`option_currency`](Self::option_currency),
    /// [`swaption_currency`](Self::swaption_currency) and
    /// [`cms_spread_correlation`](Self::cms_spread_correlation) in one walk
    /// over the coupons: the vols and correlation a swap's floating leg
    /// declares, each the first coupon's that names one.
    pub(crate) fn vol_declarations(&self) -> VolDeclarations<'_> {
        let mut found = VolDeclarations::default();
        for coupon in &self.coupons {
            match coupon {
                AnyCoupon::Ibor(c) if c.payoff.is_some() => {
                    found.cap.get_or_insert(c.currency);
                }
                AnyCoupon::Overnight(c) if c.payoff.is_some() => {
                    found.cap.get_or_insert(c.currency);
                }
                AnyCoupon::RangeAccrual(c) => {
                    found.cap.get_or_insert(c.currency);
                }
                AnyCoupon::Cms(c) => {
                    found.swaption.get_or_insert(c.currency);
                    if found.cms_spread_correlation.is_none() {
                        found.cms_spread_correlation =
                            c.spread_against.as_ref().and_then(|minus| {
                                (minus.correlation
                                    == crate::cashflows::coupons::CmsSpreadCorrelation::Market)
                                    .then_some((c.fixing_key.as_str(), minus.fixing_key.as_str()))
                            });
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// The currency of the first coupon on this leg carrying an option on its
    /// rate — the cap vols a product holding it must declare — or `None`.
    #[must_use]
    pub fn option_currency(&self) -> Option<Currency> {
        self.coupons.iter().find_map(|coupon| match coupon {
            AnyCoupon::Ibor(c) if c.payoff.is_some() => Some(c.currency),
            AnyCoupon::Overnight(c) if c.payoff.is_some() => Some(c.currency),
            AnyCoupon::RangeAccrual(c) => Some(c.currency),
            _ => None,
        })
    }

    /// The price index of the first year-on-year coupon on this leg carrying
    /// an option on its rate — the YoY vols a product holding it must
    /// declare — or `None`.
    #[must_use]
    pub fn yoy_vol_index(&self) -> Option<&str> {
        self.coupons.iter().find_map(|coupon| match coupon {
            AnyCoupon::YoyInflation(c) if c.payoff.is_some() => Some(c.index.as_str()),
            _ => None,
        })
    }

    /// The price index of the first CPI notional on this leg carrying an
    /// option on its growth — the zero-coupon CPI vols a product holding it
    /// must declare — or `None`.
    #[must_use]
    pub fn cpi_vol_index(&self) -> Option<&str> {
        self.coupons.iter().find_map(|coupon| match coupon {
            AnyCoupon::CpiRedemption(c) if c.payoff.is_some() => Some(c.index.as_str()),
            _ => None,
        })
    }

    /// The currency of the first CMS coupon on this leg — the swaption vols a
    /// product holding it must declare — or `None`.
    #[must_use]
    pub fn swaption_currency(&self) -> Option<Currency> {
        self.coupons.iter().find_map(|coupon| match coupon {
            AnyCoupon::Cms(c) => Some(c.currency),
            _ => None,
        })
    }

    /// The two swap-index codes of the first CMS spread coupon on this leg
    /// that reads its correlation from the market — the pair a product holding
    /// it must declare — or `None`.
    #[must_use]
    pub fn cms_spread_correlation(&self) -> Option<(&str, &str)> {
        self.coupons.iter().find_map(|coupon| match coupon {
            AnyCoupon::Cms(c) => c.spread_against.as_ref().and_then(|minus| {
                (minus.correlation == crate::cashflows::coupons::CmsSpreadCorrelation::Market)
                    .then_some((c.fixing_key.as_str(), minus.fixing_key.as_str()))
            }),
            _ => None,
        })
    }

    /// The price index the leg's CPI coupons are scaled by, or `None` for a
    /// leg without one — the inflation key the leg declares.
    #[must_use]
    pub fn price_index(&self) -> Option<&str> {
        self.coupons.iter().find_map(AnyCoupon::price_index)
    }

    /// The currency the leg pays in, or `None` for an empty leg.
    ///
    /// A leg whose coupons disagree is not a leg, so this reports the first and
    /// leaves the check to construction.
    #[must_use]
    pub fn currency(&self) -> Option<Currency> {
        self.coupons.first().map(AnyCoupon::currency)
    }

    /// This leg's cashflows in mode `R`, each coupon projected off the curve
    /// `curves` holds for its index, as of `as_of`.
    ///
    /// # Errors
    /// Whatever a coupon reports — a missing historical fixing, a missing
    /// forward curve for an unfixed coupon, or a curve query before its own
    /// reference date.
    pub fn cashflows<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<Vec<Cashflow<R>>, CashflowError> {
        self.coupons
            .iter()
            .map(|c| c.project_with::<R, C>(curves, fixings, as_of))
            .collect()
    }

    /// The leg's present value: each coupon's amount projected off the curve
    /// `curves` holds for its index, discounted on `disc`, valued as of the
    /// discount curve's own reference date.
    ///
    /// The direction's sign is applied once here rather than per coupon, so an
    /// active mode records one negation for the leg.
    ///
    /// # Errors
    /// As [`cashflows`](Self::cashflows).
    pub fn npv<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        disc: &dyn YieldCurve<R>,
        curves: &C,
        fixings: &FixingsView<'_, R>,
    ) -> Result<R, CashflowError> {
        if let Some(pays) = self.accumulation.pays() {
            // One payment, or none once it has been made — plus any principal
            // exchanged beside it, each its own payment.
            let as_of = disc.reference_date();
            let mut value = if pays <= as_of {
                R::additive_identity()
            } else {
                let amount = self.accumulated_amount(curves, fixings, as_of)?;
                amount * disc.discount(pays)?
            };
            for (date, amount) in self.exchanges() {
                if date > as_of {
                    value = value + disc.discount(date)? * amount;
                }
            }
            return Ok(value * self.direction.sign());
        }
        if R::DOT_FOLDS {
            // The dot accumulated as the walk goes: the fold `R::inner_product` is, in
            // the same order, without collecting the two columns.
            let mut value = R::additive_identity();
            let mut any = false;
            self.walk_into(disc, curves, fixings, false, false, |amount, df, _| {
                value = value + amount * df;
                any = true;
            })?;
            if !any {
                return Ok(R::additive_identity());
            }
            return Ok(value * self.direction.sign());
        }
        let (amounts, dfs, _) = self.walk(disc, curves, fixings, false, false)?;
        if amounts.is_empty() {
            return Ok(R::additive_identity());
        }
        let value = R::inner_product(&amounts, &dfs);
        Ok(match self.direction {
            Direction::Receive => value,
            Direction::Pay => value * self.direction.sign(),
        })
    }

    /// The present value of this leg's coupons alone, its principal exchanges
    /// left out — what a cross-currency side sums its exchanges onto. A
    /// per-coupon leg only.
    ///
    /// # Errors
    /// As [`npv`](Self::npv).
    pub fn coupons_npv<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        disc: &dyn YieldCurve<R>,
        curves: &C,
        fixings: &FixingsView<'_, R>,
    ) -> Result<R, CashflowError> {
        let (amounts, dfs, _) = self.walk(disc, curves, fixings, false, true)?;
        if amounts.is_empty() {
            return Ok(R::additive_identity());
        }
        Ok(R::inner_product(&amounts, &dfs) * self.direction.sign())
    }

    /// What a non-summing leg pays, before discounting and before the
    /// direction's sign: `N · (growth − 1)` under the leg's accumulation.
    ///
    /// **Unsigned and undiscounted** so the one caller that wants the bare
    /// amount — a zero-coupon swap quoting its own sides — reads the same
    /// arithmetic the valuation runs, rather than a second copy of it.
    ///
    /// Every coupon counts, including one whose own accrual has passed: a
    /// zero-coupon leg has not paid until its single payment date, so a reset
    /// already behind the valuation is realised growth this leg still owes.
    ///
    /// # Errors
    /// As [`cashflows`](Self::cashflows), and
    /// [`CashflowError::MissingContractRate`] where an accrued-rate leg holds
    /// a coupon carrying no contract rate to accrue.
    pub fn accumulated_amount<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        as_of: Date,
    ) -> Result<R, CashflowError> {
        match self.accumulation {
            // A summing leg has no single accumulated amount; the sum of its
            // projected payments is the honest answer to the same question.
            Accumulation::PerCoupon => {
                let mut total = R::additive_identity();
                for c in &self.coupons {
                    total = total + c.project_with::<R, C>(curves, fixings, as_of)?.amount;
                }
                Ok(total)
            }
            Accumulation::CompoundedStrip { .. } => {
                let notional = self.accruing().next().map_or(0.0, AnyCoupon::notional);
                let mut growth = R::from(1.0);
                for c in self.accruing() {
                    let rate = c.payment_rate(c.rate_with::<R, C>(curves, fixings, as_of)?);
                    growth = growth * (rate * c.year_fraction() + 1.0);
                }
                Ok((growth - 1.0) * notional)
            }
            Accumulation::AccruedRate { .. } => Ok(R::from(self.accrued_amount()?)),
        }
    }

    /// What an accrued-rate leg pays, needing **no market at all**.
    ///
    /// The rate is written into the trade and the period is fixed, so this is
    /// contract arithmetic: `N · (growth − 1)`, where the growth is `K·τ`
    /// simple, `(1 + K)^τ` compounded and `exp(K·τ)` continuous. Computing it
    /// passively is also what keeps it bit-identical to the closed form.
    ///
    /// [`accumulated_amount`](Self::accumulated_amount) is this, lifted — one
    /// body — for the leg walk that does have a market in hand.
    ///
    /// # Errors
    /// [`CashflowError::MissingContractRate`] where a coupon carries no
    /// contract rate to accrue.
    pub fn accrued_amount(&self) -> Result<f64, CashflowError> {
        let Accumulation::AccruedRate { compounding, .. } = self.accumulation else {
            return Err(CashflowError::MissingContractRate);
        };
        let mut total = 0.0;
        for c in self.accruing() {
            let rate = c
                .contract_rate()
                .ok_or(CashflowError::MissingContractRate)?;
            let tau = c.year_fraction();
            let growth_minus_one = match compounding {
                AccrualCompounding::Simple => rate * tau,
                AccrualCompounding::Compounded => (1.0 + rate).powf(tau) - 1.0,
                AccrualCompounding::Continuous => (rate * tau).exp() - 1.0,
            };
            total += c.notional() * growth_minus_one;
        }
        Ok(total)
    }

    /// The leg's present value and its analytic annuity from **one** walk:
    /// `(npv, bpv)`, both signed by the direction.
    ///
    /// A par spread needs the floating leg's value and its annuity over the
    /// same coupons and the same discount factors; reading them off one pass
    /// evaluates each payment's discount factor once rather than twice.
    ///
    /// # Errors
    /// As [`npv`](Self::npv).
    pub fn npv_and_bpv<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        disc: &dyn YieldCurve<R>,
        curves: &C,
        fixings: &FixingsView<'_, R>,
    ) -> Result<(R, R), CashflowError> {
        let (amounts, dfs, weights) = self.walk(disc, curves, fixings, true, false)?;
        if amounts.is_empty() {
            return Ok((R::additive_identity(), R::additive_identity()));
        }
        let sign = self.direction.sign();
        Ok((
            R::inner_product(&amounts, &dfs) * sign,
            R::weighted_accumulate(&weights, &dfs) * sign,
        ))
    }

    /// One pass over the future coupons: each one's projected amount, the
    /// discount factor at its payment, and — when asked — its basis-point
    /// weight. Everything a leg-level measure fuses over, in two vectors
    /// sized once and no intermediate cashflow.
    ///
    /// The valuation date *is* the discount curve's anchor: a coupon paid on
    /// or before it has been realised, and a reset on or before it has
    /// happened. One date decides both, and already-paid coupons are dropped
    /// before projection so no historical fixing the result cannot depend on
    /// is demanded.
    ///
    /// **The boundary carry.** Adjacent projected IBOR coupons share a curve
    /// date — one's accrual end is the next's accrual start — so the discount
    /// factor read at the end of one period is carried into the start of the
    /// next rather than read again. And when the projection curve *is* the
    /// discounting curve and a coupon pays on its accrual end, the same factor
    /// discounts the payment. A leg of `n` contiguous coupons then reads
    /// `n + 1` factors off its curve, not `2n` or `3n`. The carried value is
    /// the identical number the curve would have produced from the identical
    /// date, so nothing about the value changes — only how often it is
    /// computed. A gap in the schedule simply misses the carry.
    fn walk<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        disc: &dyn YieldCurve<R>,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        with_weights: bool,
        skip_exchanges: bool,
    ) -> Result<LegWalk<R>, CashflowError> {
        let n = self.coupons.len();
        let mut amounts: Vec<R> = Vec::with_capacity(n);
        let mut dfs: Vec<R> = Vec::with_capacity(n);
        let mut weights: Vec<f64> = if with_weights {
            Vec::with_capacity(n)
        } else {
            Vec::new()
        };
        self.walk_into(
            disc,
            curves,
            fixings,
            with_weights,
            skip_exchanges,
            |amount, df, weight| {
                amounts.push(amount);
                dfs.push(df);
                if with_weights {
                    weights.push(weight);
                }
            },
        )?;
        Ok((amounts, dfs, weights))
    }

    /// [`walk`](Self::walk) handing each coupon's amount, discount factor and
    /// basis-point weight (zero unless `with_weights`) to `emit`, in order,
    /// instead of collecting them.
    fn walk_into<R: Scalar, C: CurveByIndex<R> + ?Sized>(
        &self,
        disc: &dyn YieldCurve<R>,
        curves: &C,
        fixings: &FixingsView<'_, R>,
        with_weights: bool,
        skip_exchanges: bool,
        mut emit: impl FnMut(R, R, f64),
    ) -> Result<(), CashflowError> {
        const ONE_BP: f64 = 1e-4;
        let as_of = disc.reference_date();
        // The previous projected coupon's accrual end and `DF(end)` on its
        // curve, and that curve, so the carry is only spent on a coupon
        // projecting off the same one: a leg on two indices reads two curves,
        // and a factor from one is no start factor on the other.
        let mut carry: Option<(Date, R)> = None;
        let mut carry_curve: Option<&dyn YieldCurve<R>> = None;

        for c in &self.coupons {
            let payment = c.payment_date();
            if payment <= as_of || (skip_exchanges && is_exchange(c)) {
                continue;
            }
            let fwd = curves.curve_of(c.index());
            // Identity, not equality: the single-curve case hands the same
            // resolved curve in both roles.
            let same_curve = fwd.is_some_and(|f| std::ptr::addr_eq(f, disc));
            let mut end_df: Option<(Date, R)> = None;
            let amount = match c {
                // A projected IBOR coupon, over its own accrual period or over
                // the index's fixing window: the one shape the carry applies
                // to. The arithmetic is exactly `AnyCoupon::rate`'s, spelled
                // here so the start factor can come from the carry.
                AnyCoupon::Ibor(ib)
                    if ib.interpolation.is_none()
                        && ib.payoff.is_none()
                        && ib.fixing_date.is_none_or(|reset| reset > as_of) =>
                {
                    let curve = fwd.ok_or_else(|| CashflowError::NoCurveForIndex {
                        index: ib.index.clone(),
                    })?;
                    let same_as_carried = carry_curve.is_some_and(|p| std::ptr::addr_eq(p, curve));
                    let (start, start_ordinal, end, end_ordinal, tau) = ib.projection_window();
                    let rate = if tau <= 0.0 {
                        R::from(ib.spread)
                    } else {
                        let df_start = match carry {
                            Some((date, df)) if same_as_carried && date == start => df,
                            _ => curve.discount_at_ordinal(start_ordinal)?,
                        };
                        let df_end = curve.discount_at_ordinal(end_ordinal)?;
                        end_df = Some((end, df_end));
                        let simple = (df_start / df_end - 1.0) / tau;
                        simple.affine(ib.gearing, ib.spread)
                    };
                    rate * (ib.notional * ib.accrual)
                }
                // A fixed coupon: `project_with`'s amount — the rate lifted,
                // times notional by accrual — without the dispatch through
                // `rate_with` and `rate` that finds the rate is a field.
                AnyCoupon::Fixed(f) => R::from(f.fixed_rate) * (f.notional * f.accrual),
                // A plain compounded coupon still to come, one ratio over its
                // whole run of days. The carry is spent only where a repeated
                // read is the same number in every respect: a recording mode
                // records each read, and sharing one would add its adjoints in
                // another order and move their last bits.
                AnyCoupon::Overnight(o)
                    if let Some(curve) = fwd
                        && let Some((start, end)) = o.projected_run(as_of) =>
                {
                    let same_as_carried = carry_curve.is_some_and(|p| std::ptr::addr_eq(p, curve));
                    let df_start = match carry {
                        Some((date, df)) if same_as_carried && date == start => df,
                        _ => curve.discount(start)?,
                    };
                    let df_end = curve.discount(end)?;
                    if R::DOT_FOLDS {
                        end_df = Some((end, df_end));
                    }
                    o.projected_amount(df_start, df_end)
                }
                _ => c.project_with::<R, C>(curves, fixings, as_of)?.amount,
            };
            let df = match end_df {
                Some((date, df)) if same_curve && date == payment => df,
                _ => disc.discount_at_ordinal(c.payment_ordinal())?,
            };
            let weight = if with_weights {
                c.notional() * c.year_fraction() * ONE_BP
            } else {
                0.0
            };
            emit(amount, df, weight);
            carry = end_df;
            carry_curve = fwd;
        }
        Ok(())
    }

    /// The leg's analytic annuity — the value of one basis point on every
    /// coupon's rate, discounted on `disc`.
    ///
    /// A weighted sum with passive weights (`notional · tau · 1bp`), so an
    /// active mode records one n-ary statement rather than a chain.
    ///
    /// # Errors
    /// Whatever the discount curve reports.
    pub fn bpv<R: Scalar>(&self, disc: &dyn YieldCurve<R>) -> Result<R, CashflowError> {
        const ONE_BP: f64 = 1e-4;
        let as_of = disc.reference_date();
        let mut weights: Vec<f64> = Vec::with_capacity(self.coupons.len());
        let mut dfs: Vec<R> = Vec::with_capacity(self.coupons.len());
        for c in &self.coupons {
            if c.payment_date() <= as_of {
                continue;
            }
            let w = c.notional() * c.year_fraction() * ONE_BP;
            if w == 0.0 {
                continue; // a redemption has no rate to bump
            }
            weights.push(w);
            dfs.push(disc.discount_at_ordinal(c.payment_ordinal())?);
        }
        if weights.is_empty() {
            return Ok(R::additive_identity());
        }
        Ok(R::weighted_accumulate(&weights, &dfs) * self.direction.sign())
    }
}

/// What [`Leg::vol_declarations`] finds on a leg.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct VolDeclarations<'a> {
    /// [`Leg::option_currency`].
    pub cap: Option<Currency>,
    /// [`Leg::swaption_currency`].
    pub swaption: Option<Currency>,
    /// [`Leg::cms_spread_correlation`].
    pub cms_spread_correlation: Option<(&'a str, &'a str)>,
}

/// Whether `coupon` is a principal exchange rather than a coupon.
fn is_exchange(coupon: &AnyCoupon) -> bool {
    matches!(coupon, AnyCoupon::Redemption(_))
}

/// How a schedule's periods become payment dates.
///
/// Compiled once into each coupon, which is the point: a payment lag is a
/// calendar walk, and a valuation should not repeat it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PaymentRule {
    /// The lag from accrual end to payment, or `None` for same-day payment.
    pub lag: Option<LagAdjustment>,
}

impl PaymentRule {
    /// No lag: payment falls on the accrual end.
    #[must_use]
    pub fn none() -> Self {
        Self { lag: None }
    }

    /// The rule a template's payment lag implies.
    #[must_use]
    pub fn from_lag(lag: Option<LagAdjustment>) -> Self {
        Self { lag }
    }

    /// A `T+offset` business-day lag on `calendar`.
    #[must_use]
    pub fn business_days(offset: i32, calendar: Arc<dyn Calendar>) -> Self {
        Self {
            lag: Some(LagAdjustment::business_days(
                offset,
                BusinessDayConvention::Following,
                calendar,
            )),
        }
    }

    /// The date an accrual ending on `accrual_end` is paid.
    #[must_use]
    pub fn payment_date(&self, accrual_end: Date) -> Date {
        match &self.lag {
            Some(l) => l.apply(accrual_end),
            None => accrual_end,
        }
    }
}

/// The terms every leg shares, whatever its coupons pay.
///
/// Bundled rather than passed one by one: these travel together, and a builder
/// that takes eight positional arguments is one a caller gets wrong silently.
#[derive(Clone, Debug)]
pub struct LegTerms {
    /// The notional every coupon accrues on.
    pub notional: f64,
    /// The accrual day count.
    pub day_count: DayCountFraction,
    /// The currency the leg pays in.
    pub currency: Currency,
    /// Which side the leg is on.
    pub direction: Direction,
    /// How accrual ends become payment dates.
    pub payment: PaymentRule,
}

/// The **fixed side of a zero-coupon swap**: one coupon carrying `fixed_rate`
/// over `[effective, maturity]`, accruing under `compounding` into a single
/// payment at maturity.
///
/// A leg of one coupon rather than a bare coupon, because what makes it
/// zero-coupon is the *accumulation*, and that is a property of the leg — the
/// same rule the floating side follows with a strip rather than a single
/// period.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn accumulated_fixed_leg(
    currency: Currency,
    effective: Date,
    maturity: Date,
    notional: f64,
    fixed_rate: f64,
    day_count: DayCountFraction,
    compounding: AccrualCompounding,
    direction: Direction,
) -> Leg {
    accrued_fixed_leg(
        currency,
        effective,
        maturity,
        notional,
        fixed_rate,
        day_count,
        day_count.year_fraction(effective, maturity),
        compounding,
        direction,
    )
}

/// [`accumulated_fixed_leg`] with its accrual measured period by period:
/// the day count's year fraction over each unadjusted `frequency` period
/// from `effective` to `maturity`, summed. On `1/1` that counts one per
/// sub-period — FpML's `1/1` per calculation period — so
/// an annual five-year leg compounds `(1 + K)^5` where the one-accrual
/// reading compounds `(1 + K)^1`.
///
/// # Errors
/// [`ScheduleError`] when `maturity` is not after `effective`.
#[allow(clippy::too_many_arguments)]
pub fn accumulated_fixed_leg_by_period(
    currency: Currency,
    effective: Date,
    maturity: Date,
    frequency: Period,
    notional: f64,
    fixed_rate: f64,
    day_count: DayCountFraction,
    compounding: AccrualCompounding,
    direction: Direction,
) -> Result<Leg, ScheduleError> {
    let schedule = Schedule::builder(
        effective,
        maturity,
        frequency,
        crate::statics::calendars::center("EVERYDAY").as_ref(),
    )
    .with_business_day_convention(BusinessDayConvention::Unadjusted)
    .with_stub(StubPeriodType::ShortFinal)
    .with_terminal_convention(BusinessDayConvention::Unadjusted)
    .build()?;
    let accrual = schedule
        .dates
        .windows(2)
        .map(|w| day_count.year_fraction(w[0], w[1]))
        .sum();
    Ok(accrued_fixed_leg(
        currency,
        effective,
        maturity,
        notional,
        fixed_rate,
        day_count,
        accrual,
        compounding,
        direction,
    ))
}

#[allow(clippy::too_many_arguments)]
fn accrued_fixed_leg(
    currency: Currency,
    effective: Date,
    maturity: Date,
    notional: f64,
    fixed_rate: f64,
    day_count: DayCountFraction,
    accrual: f64,
    compounding: AccrualCompounding,
    direction: Direction,
) -> Leg {
    let coupon = AnyCoupon::Fixed(FixedRateCoupon {
        accrual_start: effective,
        accrual_end: maturity,
        payment_date: maturity,
        notional,
        fixed_rate,
        day_count,
        accrual,
        payment_ordinal: crate::dates::ordinal(maturity),
        currency,
    });
    Leg::accumulating(
        vec![coupon],
        direction,
        Accumulation::AccruedRate {
            pays: maturity,
            compounding,
        },
    )
}

/// The **floating side of a zero-coupon swap**: `coupons`' rates compounding
/// period by period into a single payment at `pays`.
///
/// The coupons are ordinary ones — the same an IBOR leg carries — and it is the
/// accumulation that makes the side zero-coupon, so a caller who already has a
/// strip re-accumulates it here rather than rebuilding it.
#[must_use]
pub fn accumulated_float_leg(coupons: Vec<AnyCoupon>, direction: Direction, pays: Date) -> Leg {
    Leg::accumulating(coupons, direction, Accumulation::CompoundedStrip { pays })
}

/// Each period's accrual under `day_count`. `ACT/ACT.ICMA` needs a reference
/// period, which a bare pair of dates does not carry, so it is taken from the
/// schedule's tenor: the tenor here is the
/// regular period the schedule's own periods round to most often, and a short
/// first period is measured against the tenor ending on its end, a short last
/// one against the tenor starting on its start. Regular periods are the tenor's
/// share of a year either way; a long stub keeps the two-date reading.
pub(crate) fn period_accruals(
    day_count: DayCountFraction,
    dates: &[Date],
) -> impl Iterator<Item = f64> + '_ {
    // Only ACT/ACT.ICMA reads the schedule as a whole; every other count is
    // read period by period, with nothing collected.
    let icma = (day_count == DayCountFraction::ActActIcma).then(|| icma_accruals(dates));
    dates.windows(2).enumerate().map(move |(i, w)| match &icma {
        Some(accruals) => accruals[i],
        None => day_count.year_fraction(w[0], w[1]),
    })
}

/// [`period_accruals`] under `ACT/ACT.ICMA`, the one count that needs the
/// schedule's tenor.
fn icma_accruals(dates: &[Date]) -> Vec<f64> {
    let plain = dates
        .windows(2)
        .map(|w| DayCountFraction::ActActIcma.year_fraction(w[0], w[1]));
    let days = |a: Date, b: Date| i64::from((b - a).get_days());
    let months: Vec<i64> = dates
        .windows(2)
        .map(|w| (12 * days(w[0], w[1]) + 182) / 365)
        .collect();
    // The modal month count, the longer on a tie.
    let mut counts = std::collections::BTreeMap::<i64, usize>::new();
    for &m in &months {
        *counts.entry(m).or_default() += 1;
    }
    let tenor = counts
        .into_iter()
        .max_by_key(|&(m, n)| (n, m))
        .map_or(0, |(m, _)| m);
    let Ok(tenor_months) = i32::try_from(tenor) else {
        return plain.collect();
    };
    if tenor_months <= 0 || 12 % tenor_months != 0 {
        return plain.collect();
    }
    let step = crate::statics::time::period::Period::new(
        tenor_months,
        crate::statics::time::period::PeriodUnit::Month,
    );
    let back = crate::statics::time::period::Period::new(
        -tenor_months,
        crate::statics::time::period::PeriodUnit::Month,
    );
    let last = months.len().saturating_sub(1);
    plain
        .zip(dates.windows(2))
        .enumerate()
        .map(|(i, (two_date, w))| {
            // A boundary rolled by business-day adjustment stays within
            // ROLL_TOLERANCE_DAYS of the stepped tenor; a period short by more
            // is a stub, however it rounds. Long stubs keep the two-date reading.
            // Limitation: a stub within 7 days of the tenor reads as regular; carry
            // the generator's stub flags on `Schedule` if that ever matters.
            let reference = if i == 0 {
                let start = crate::statics::calendars::add_period(w[1], back);
                (days(start, w[0]) > ROLL_TOLERANCE_DAYS).then_some((start, w[1]))
            } else if i == last {
                let end = crate::statics::calendars::add_period(w[0], step);
                (days(w[1], end) > ROLL_TOLERANCE_DAYS).then_some((w[0], end))
            } else {
                None
            };
            reference.map_or(two_date, |(a, b)| {
                let span = crate::core::convert::days_to_f64(days(w[0], w[1]));
                let reference = crate::core::convert::days_to_f64(days(a, b));
                span * f64::from(tenor_months) / (12.0 * reference)
            })
        })
        .collect()
}

/// Builds a fixed-rate leg over `schedule`.
///
/// `schedule.dates` are `n` boundaries delimiting `n − 1` accrual periods; a
/// schedule with fewer than two boundaries has no periods and yields an empty
/// leg.
#[must_use]
pub fn fixed_rate_leg(schedule: &Schedule, terms: &LegTerms, fixed_rate: f64) -> Leg {
    let LegTerms {
        notional,
        day_count,
        currency,
        direction,
        payment,
    } = terms.clone();
    let accruals = period_accruals(day_count, &schedule.dates);
    let coupons = schedule
        .dates
        .windows(2)
        .zip(accruals)
        .map(|(w, accrual)| {
            let payment_date = payment.payment_date(w[1]);
            AnyCoupon::Fixed(FixedRateCoupon {
                accrual_start: w[0],
                accrual_end: w[1],
                payment_date,
                notional,
                fixed_rate,
                day_count,
                accrual,
                payment_ordinal: crate::dates::ordinal(payment_date),
                currency,
            })
        })
        .collect();
    Leg::new(coupons, direction)
}

/// Builds a year-on-year inflation leg over `schedule`: one
/// [`YoyInflationCoupon`](crate::cashflows::coupons::YoyInflationCoupon) per
/// period on `index`, each observing its own start and end at `lag_months`,
/// paying `gearing · YoY + spread`.
///
/// `schedule.dates` are `n` boundaries delimiting `n − 1` periods.
#[must_use]
pub fn yoy_inflation_leg(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &str,
    lag_months: u32,
    gearing: f64,
    spread: f64,
) -> Leg {
    let coupons = schedule
        .dates
        .windows(2)
        .map(|w| {
            AnyCoupon::YoyInflation(
                crate::cashflows::coupons::YoyInflationCoupon::new(
                    w[0],
                    w[1],
                    terms.payment.payment_date(w[1]),
                    terms.notional,
                    terms.currency,
                    index,
                    lag_months,
                    terms.day_count,
                )
                .geared(gearing, spread),
            )
        })
        .collect();
    Leg::new(coupons, terms.direction)
}

/// Builds an IBOR-style floating leg over `schedule`.
///
/// Every period projects over its own accrual dates — the index-tenor window is
/// supplied per coupon where a leg needs one, because that is a property of the
/// index rather than of the schedule. Each period resets at its own start, so a
/// leg spanning the valuation date reads its past resets and projects the rest.
#[must_use]
pub fn ibor_leg(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &str,
    gearing: f64,
    spread: f64,
) -> Leg {
    let LegTerms {
        notional,
        day_count,
        currency,
        direction,
        payment,
    } = terms.clone();
    let accruals = period_accruals(day_count, &schedule.dates);
    let coupons = schedule
        .dates
        .windows(2)
        .zip(accruals)
        .map(|(w, accrual)| {
            let payment_date = payment.payment_date(w[1]);
            AnyCoupon::Ibor(IborCoupon {
                accrual_start: w[0],
                accrual_end: w[1],
                payment_date,
                notional,
                gearing,
                spread,
                index: index.to_owned(),
                fixing_date: Some(w[0]),
                accrual_start_ordinal: crate::dates::ordinal(w[0]),
                accrual_end_ordinal: crate::dates::ordinal(w[1]),
                day_count,
                accrual,
                payment_ordinal: crate::dates::ordinal(payment_date),
                currency,
                fixing_window: None,
                interpolation: None,
                payoff: None,
            })
        })
        .collect();
    Leg::new(coupons, direction)
}

/// How far a period's end may sit from its index maturity and still be a
/// regular period. A business-day roll moves a boundary by a few days — a
/// weekend and a holiday, Easter's Friday and Monday — where a stub moves it
/// by weeks.
const ROLL_TOLERANCE_DAYS: i64 = 7;

/// A par coupon's window: from the index's value date of the accrual start
/// to its value date of the accrual end, on the index's day count. Where
/// every boundary is an index business day this is the accrual itself.
#[must_use]
pub fn par_fixing_window(
    index: &crate::statics::indices::IborIndex,
    accrual_start: Date,
    accrual_end: Date,
) -> FixingWindow {
    let (start, end) = (
        index.value_date(accrual_start),
        index.value_date(accrual_end),
    );
    FixingWindow {
        start,
        end,
        tau: index.day_count.year_fraction(start, end),
    }
}

/// The window a term coupon on `index`, accruing from `start` to
/// `accrual_end`, projects its rate over — the one rule every term-coupon
/// builder applies, so a cap, a note and a swap on the same dates read the
/// same forward.
///
/// **A regular period projects over the index's own window**: the fixing's
/// value date to that date advanced by the index tenor on the index's
/// calendar and convention, on the index's day count. The fixing is the rate
/// for the Designated Maturity (ISDA 2006 §7.1), applied to the calculation
/// period. A period differing from its index maturity only by a business-day
/// roll is regular: a 3M EURIBOR coupon whose adjusted accrual runs 90 days
/// still carries the 3M rate.
///
/// The value date **is** the anchor, not the raw accrual boundary: on an
/// adjusted schedule they coincide, but a bond's unadjusted boundary can
/// fall on a Saturday, and the rate its fixing quotes runs from the fixing's
/// value Monday — no screen publishes a rate for a window starting on a
/// weekend.
///
/// **A stub projects over its own accrual period** (`None`). A stub's rate is
/// ISDA 2006 §8.3's linear interpolation between the index tenors either side
/// of its length; reading the full tenor
/// over a four-month stub of a six-month leg misses it by up to several
/// basis points, where projecting over the stub's own dates stays within a
/// few hundredths. True interpolation needs two tenors' curves at once and
/// waits on the market seam that can declare them.
pub(crate) fn term_fixing_window(
    index: &crate::statics::indices::IborIndex,
    start: Date,
    accrual_end: Date,
) -> Option<FixingWindow> {
    let start = index.value_date(start);
    let end = index.maturity_date(start);
    (i64::from((end - accrual_end).get_days()).abs() <= ROLL_TOLERANCE_DAYS).then(|| FixingWindow {
        start,
        end,
        tau: index.day_count.year_fraction(start, end),
    })
}

/// The index's full Designated Maturity window read by a period starting at
/// `start`, on its own calendar, convention and end-of-month rule, whatever
/// the period it serves — anchored, like every index window, on the
/// fixing's value date rather than the raw boundary.
pub(crate) fn index_tenor_window(
    index: &crate::statics::indices::IborIndex,
    start: Date,
) -> FixingWindow {
    let start = index.value_date(start);
    let end = index.maturity_date(start);
    FixingWindow {
        start,
        end,
        tau: index.day_count.year_fraction(start, end),
    }
}

/// Builds an IBOR-style floating leg over `schedule` whose coupons project
/// as every term coupon does — a regular period over the index's own
/// window, a stub over its accrual — while each coupon accrues over its
/// schedule period. [`ibor_leg`] keeps the accrual-window projection for a
/// leg that names an index by string alone and so carries no tenor.
#[must_use]
pub fn ibor_leg_on_index(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &crate::statics::indices::IborIndex,
    gearing: f64,
    spread: f64,
) -> Leg {
    let LegTerms {
        notional,
        day_count,
        currency,
        direction,
        payment,
    } = terms.clone();
    // `on_index` already reads each period's two-date accrual; only
    // ACT/ACT.ICMA's schedule-wide reading replaces it.
    let icma = (day_count == DayCountFraction::ActActIcma).then(|| icma_accruals(&schedule.dates));
    let coupons = schedule
        .dates
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let coupon = IborCoupon::on_index(
                index,
                w[0],
                w[1],
                payment.payment_date(w[1]),
                notional,
                day_count,
                currency,
                gearing,
                spread,
            );
            AnyCoupon::Ibor(match &icma {
                Some(accruals) => IborCoupon {
                    accrual: accruals[i],
                    ..coupon
                },
                None => coupon,
            })
        })
        .collect();
    Leg::new(coupons, direction)
}

/// Builds a range accrual leg over `schedule`: one
/// [`RangeAccrualCoupon`](crate::cashflows::coupons::RangeAccrualCoupon) per
/// calculation period, each paying `fixed_rate` scaled by the fraction of its
/// days the registered term `index` fixes inside `[lower, upper]` (a bound
/// left `None` is open), a day still to fix counted by two digitals `gap`
/// wide. `terms` supplies the notional, the accrual day count, the currency,
/// the side and the payment rule's date.
///
/// # Errors
/// As [`RangeAccrualCoupon::on_index`](crate::cashflows::coupons::RangeAccrualCoupon::on_index).
#[allow(clippy::too_many_arguments)]
pub fn range_accrual_leg(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &crate::statics::indices::IborIndex,
    fixed_rate: f64,
    lower: Option<f64>,
    upper: Option<f64>,
    gap: f64,
) -> Result<Leg, crate::cashflows::coupons::PayoffError> {
    let coupons = schedule
        .dates
        .windows(2)
        .map(|w| {
            crate::cashflows::coupons::RangeAccrualCoupon::on_index(
                index,
                w[0],
                w[1],
                terms.payment.payment_date(w[1]),
                terms.notional,
                fixed_rate,
                terms.day_count,
                terms.currency,
                lower,
                upper,
                gap,
            )
            .map(AnyCoupon::RangeAccrual)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Leg::new(coupons, terms.direction))
}

impl IborCoupon {
    /// A term coupon on `index` over `[accrual_start, accrual_end)`, built
    /// by the one rule every term-coupon builder applies: it fixes on the
    /// index's own lag before the accrual starts — in good business days on
    /// the index's calendar, as the market publishes and the store keys the
    /// fixing — and a regular period projects over the index's own window, a
    /// stub over its accrual (`term_fixing_window`). The amount accrues
    /// over the accrual period on `day_count`.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn on_index(
        index: &crate::statics::indices::IborIndex,
        accrual_start: Date,
        accrual_end: Date,
        payment_date: Date,
        notional: f64,
        day_count: DayCountFraction,
        currency: Currency,
        gearing: f64,
        spread: f64,
    ) -> Self {
        let accrual_start_ordinal = crate::dates::ordinal(accrual_start);
        let accrual_end_ordinal = crate::dates::ordinal(accrual_end);
        let accrual = match day_count.actual_basis() {
            Some(basis) => f64::from(accrual_end_ordinal - accrual_start_ordinal) / basis,
            None => day_count.year_fraction(accrual_start, accrual_end),
        };
        let payment_ordinal = if payment_date == accrual_end {
            accrual_end_ordinal
        } else {
            crate::dates::ordinal(payment_date)
        };
        IborCoupon {
            accrual_start,
            accrual_end,
            payment_date,
            notional,
            gearing,
            spread,
            index: index.code(),
            fixing_date: Some(index.fixing_date(accrual_start)),
            accrual_start_ordinal,
            accrual_end_ordinal,
            day_count,
            accrual,
            payment_ordinal,
            currency,
            fixing_window: term_fixing_window(index, accrual_start, accrual_end),
            interpolation: None,
            payoff: None,
        }
    }
}

/// How a term leg's stubs read the index: over their own accrual period, or
/// by ISDA 2006 §8.3 Linear Interpolation between two named Designated
/// Maturities, as a confirmation elects it.
#[derive(Clone, Debug, Default)]
pub enum StubRule {
    /// A stub projects over its own accrual period — the rule when nothing is
    /// elected.
    #[default]
    OwnAccrual,
    /// A stub reads the index's full Designated Maturity from its start, as a
    /// regular period does — a multi-reset coupon's native reading of a short
    /// final sub-period.
    IndexTenor,
    /// A stub pays the day-weighted blend of `shorter` and `longer`, the two
    /// registered term indices the confirmation names.
    Interpolated {
        /// The Designated Maturity next shorter than the stub.
        shorter: crate::statics::indices::IborIndex,
        /// The Designated Maturity next longer than the stub.
        longer: crate::statics::indices::IborIndex,
    },
}

impl std::fmt::Display for StubRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OwnAccrual => f.write_str("own_accrual"),
            Self::IndexTenor => f.write_str("index_tenor"),
            Self::Interpolated { shorter, longer } => {
                write!(f, "interpolated({}, {})", shorter.code(), longer.code())
            }
        }
    }
}

impl StubRule {
    /// The two rules a name states. An interpolated stub names its two
    /// tenors, which a word cannot, so it is the rejection's open tail.
    pub const ACCEPTED: &'static [&'static str] = &["own_accrual", "index_tenor"];

    /// The rule's code: `own_accrual`, `index_tenor` or `interpolated`. The
    /// two tenors of an interpolated stub are in its `Display`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::OwnAccrual => "own_accrual",
            Self::IndexTenor => "index_tenor",
            Self::Interpolated { .. } => "interpolated",
        }
    }

    /// The rules a word names, in declaration order.
    pub fn members() -> &'static [Self] {
        &[Self::OwnAccrual, Self::IndexTenor]
    }

    /// The rule a spelling names: `str::parse` under the name every
    /// vocabulary reads it by.
    ///
    /// # Errors
    /// A spelling outside the vocabulary, carrying the accepted list.
    pub fn parse(spelling: &str) -> Result<Self, crate::core::vocabulary::VocabularyParseError> {
        spelling.parse()
    }
}

impl std::str::FromStr for StubRule {
    type Err = crate::core::vocabulary::VocabularyParseError;

    /// The two rules a name states: `"own_accrual"` and `"index_tenor"`,
    /// without regard to case or to `_`, `-` and spaces. An interpolated
    /// stub names its two tenors, which a word cannot.
    ///
    /// Hand-written rather than generated because `Interpolated` carries the
    /// two indices; it keeps the vocabulary's matching rule and its listing.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        use crate::core::vocabulary::{VocabularyParseError, eq_normalized};
        if eq_normalized(s, "own_accrual") {
            Ok(Self::OwnAccrual)
        } else if eq_normalized(s, "index_tenor") {
            Ok(Self::IndexTenor)
        } else {
            Err(VocabularyParseError::new("stub rule", s, Self::ACCEPTED)
                .with_tail("the two tenors an interpolated stub reads"))
        }
    }
}

/// Why a leg electing stub interpolation could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StubInterpolationError {
    /// The tenor named shorter is not shorter than the one named longer.
    TenorsOutOfOrder {
        /// The index named shorter.
        shorter: String,
        /// The index named longer.
        longer: String,
    },
    /// A stub's length lies outside the two tenors' windows: §8.3
    /// interpolates between them and does not extrapolate.
    NotBracketed {
        /// The stub's accrual start.
        stub_start: Date,
        /// The stub's length in days.
        stub_days: i64,
        /// The shorter tenor's window in days from the stub's start.
        shorter_days: i64,
        /// The longer tenor's window in days from the stub's start.
        longer_days: i64,
    },
}

impl std::fmt::Display for StubInterpolationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TenorsOutOfOrder { shorter, longer } => write!(
                f,
                "stub interpolation names {shorter} as the shorter tenor and {longer} \
                 as the longer, and the first is not shorter"
            ),
            Self::NotBracketed {
                stub_start,
                stub_days,
                shorter_days,
                longer_days,
            } => write!(
                f,
                "the stub from {stub_start} runs {stub_days} days, outside the \
                 {shorter_days} to {longer_days} days of the two tenors; linear \
                 interpolation does not extrapolate"
            ),
        }
    }
}

impl std::error::Error for StubInterpolationError {}

/// The ISDA 2006 §8.3 interpolation a period on `index` reads between
/// `shorter` and `longer`, or `None` for a regular period — one the index's
/// own window fits, which reads the index alone.
///
/// Both tenors' windows run from `start`, the fixing's value date, each on
/// its own index's calendar, convention and end-of-month rule; the weight is
/// `(D_stub − D_short) / (D_long − D_short)` in days.
///
/// # Errors
/// [`StubInterpolationError`] where the tenors are out of order or the stub
/// is not bracketed. Either tenor, or both, may differ from `index`: a
/// product on the leg declares every tenor it reads.
pub(crate) fn interpolated_stub(
    index: &crate::statics::indices::IborIndex,
    shorter: &crate::statics::indices::IborIndex,
    longer: &crate::statics::indices::IborIndex,
    start: Date,
    end: Date,
) -> Result<Option<InterpolatedStub>, StubInterpolationError> {
    let (short_code, long_code) = (shorter.code(), longer.code());
    if term_fixing_window(index, start, end).is_some() {
        return Ok(None);
    }
    // Both windows, and the day counts the weight is taken over, run from
    // the stub fixing's value date on the leg's own index — the raw boundary
    // only when it is a business day.
    let start = index.value_date(start);
    let window = |tenor: &crate::statics::indices::IborIndex| {
        let tenor_end = tenor.maturity_date(start);
        FixingWindow {
            start,
            end: tenor_end,
            tau: tenor.day_count.year_fraction(start, tenor_end),
        }
    };
    let (short, long) = (window(shorter), window(longer));
    let days = |to: Date| i64::from((to - start).get_days());
    let (d_short, d_long, d_stub) = (days(short.end), days(long.end), days(end));
    if d_short >= d_long {
        return Err(StubInterpolationError::TenorsOutOfOrder {
            shorter: short_code,
            longer: long_code,
        });
    }
    if d_stub < d_short || d_stub > d_long {
        return Err(StubInterpolationError::NotBracketed {
            stub_start: start,
            stub_days: d_stub,
            shorter_days: d_short,
            longer_days: d_long,
        });
    }
    Ok(Some(InterpolatedStub {
        shorter: StubTenor {
            index: short_code,
            window: short,
        },
        longer: StubTenor {
            index: long_code,
            window: long,
        },
        weight: crate::core::convert::days_to_f64(d_stub - d_short)
            / crate::core::convert::days_to_f64(d_long - d_short),
    }))
}

/// [`ibor_leg_on_index`] with a stub rule: regular periods exactly as that
/// builds them, and each stub — a period the index's own window does not fit
/// — reading the index as `rule` says through [`IborCoupon::with_stub`], the
/// seam the Python strip reads its stubs through too.
///
/// # Errors
/// [`StubInterpolationError`] where the tenors are out of order or a stub is
/// not bracketed.
pub fn ibor_leg_with_stubs(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &crate::statics::indices::IborIndex,
    gearing: f64,
    spread: f64,
    rule: &StubRule,
) -> Result<Leg, StubInterpolationError> {
    let leg = ibor_leg_on_index(schedule, terms, index, gearing, spread);
    if matches!(rule, StubRule::OwnAccrual) {
        return Ok(leg);
    }
    let coupons = leg
        .coupons()
        .iter()
        .cloned()
        .map(|coupon| match coupon {
            AnyCoupon::Ibor(c) => c.with_stub(index, rule).map(AnyCoupon::Ibor),
            other => Ok(other),
        })
        .collect::<Result<_, _>>()?;
    Ok(Leg::new(coupons, leg.direction()))
}

/// A floating leg over `schedule` whose coupons reset every `reset_tenor` on
/// `index` and pay once per period, the resets combined by `method` — a
/// [`MultiResetCoupon`](crate::cashflows::coupons::MultiResetCoupon) per
/// period, each final sub-period the reset tenor leaves short reading the
/// index as `stub` says.
///
/// # Errors
/// [`StubInterpolationError`] where an interpolated final sub-period's tenors
/// are out of order or do not bracket it.
#[allow(clippy::too_many_arguments)]
pub fn multi_reset_leg(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &crate::statics::indices::IborIndex,
    reset_tenor: crate::statics::time::period::Period,
    gearing: f64,
    spread: f64,
    method: crate::cashflows::coupons::ResetCompounding,
    stub: &StubRule,
) -> Result<Leg, StubInterpolationError> {
    let LegTerms {
        notional,
        day_count,
        currency,
        direction,
        payment,
    } = terms.clone();
    let coupons = schedule
        .dates
        .windows(2)
        .map(|w| {
            crate::cashflows::coupons::MultiResetCoupon::on_index(
                index,
                w[0],
                w[1],
                payment.payment_date(w[1]),
                notional,
                day_count,
                currency,
                reset_tenor,
                gearing,
                spread,
                method,
                stub,
            )
            .map(AnyCoupon::MultiReset)
        })
        .collect::<Result<_, _>>()?;
    Ok(Leg::new(coupons, direction))
}

/// Builds an overnight (RFR) floating leg over `schedule`, accumulating the
/// daily prints the way `accumulation` says.
///
/// Each period's daily observation strip is enumerated **once, here**: one
/// observation per business day on `calendar` from accrual start to accrual
/// end, each spanning to the next business day (a Friday print applies over
/// the weekend) and capped at the period end, carrying its year fraction under
/// `index_day_count` — the index's own basis, which need not equal the leg's
/// accrual day count. Valuation then walks dates and never a calendar, and an
/// in-progress period blends realised prints with the projected remainder in
/// [`OvernightCoupon`]'s own projection.
///
/// The strip does not depend on the accumulation — the same observations, the
/// same calendar, the same year fractions — so a compounded and an averaged leg
/// over one schedule differ in exactly one line of arithmetic.
// Eight arguments, one over the bar. Seven of them are the leg's terms and the
// eighth is the convention that reads them; folding any group into a struct
// here would invent a type that exists only to satisfy a count, and the sibling
// leg builders take their terms the same way.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn overnight_leg(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &str,
    gearing: f64,
    spread: f64,
    calendar: &dyn Calendar,
    index_day_count: DayCountFraction,
    accumulation: AccrualCompounding,
) -> Leg {
    overnight_leg_with(
        schedule,
        terms,
        index,
        gearing,
        spread,
        calendar,
        index_day_count,
        accumulation,
        &ObservationConventions::default(),
    )
}

/// [`overnight_leg`] observing its index under `conventions`: a lookback, an
/// observation shift, a rate cut-off, and bounds on each daily rate.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn overnight_leg_with(
    schedule: &Schedule,
    terms: &LegTerms,
    index: &str,
    gearing: f64,
    spread: f64,
    calendar: &dyn Calendar,
    index_day_count: DayCountFraction,
    accumulation: AccrualCompounding,
    conventions: &ObservationConventions,
) -> Leg {
    let LegTerms {
        notional,
        day_count,
        currency,
        direction,
        payment,
    } = terms.clone();
    let accruals = period_accruals(day_count, &schedule.dates);
    let coupons = schedule
        .dates
        .windows(2)
        .zip(accruals)
        .map(|(w, accrual)| {
            let observations = conventions.observations(calendar, w[0], w[1], index_day_count);
            let total_tau = observations.iter().map(|o| o.weight).sum();
            let plain_weights = observations.iter().all(|o| o.weight == o.tau);
            let contiguous = observations.windows(2).all(|w| w[0].end == w[1].start);
            let whole = super::coupons::whole_run(&observations);
            let payment_date = payment.payment_date(w[1]);
            AnyCoupon::Overnight(OvernightCoupon {
                spread_compounding: crate::statics::conventions::OvernightSpreadCompounding::Simple,
                rounding_precision: None,
                accrual_start: w[0],
                accrual_end: w[1],
                payment_date,
                notional,
                gearing,
                spread,
                day_count,
                accrual,
                payment_ordinal: crate::dates::ordinal(payment_date),
                currency,
                index: index.to_owned(),
                observations,
                total_tau,
                plain_weights,
                contiguous,
                whole,
                accumulation,
                payoff: None,
                observation_cap: conventions.cap,
                observation_floor: conventions.floor,
            })
        })
        .collect();
    Leg::new(coupons, direction)
}

/// One observation per business day in `[start, end)`, each spanning to the
/// next business day and capped at `end` so the strip accrues exactly the
/// period and telescopes to `DF(start)/DF(end)` when fully projected.
///
/// Public because a caller composing a single [`OvernightCoupon`] needs the
/// strip [`overnight_leg`] would have built for it, and building a second one
/// by hand is how the two drift. This is that one.
///
/// # Panics
/// If the strip runs past the last date the calendar can represent.
#[must_use]
pub fn overnight_observations(
    calendar: &dyn Calendar,
    start: Date,
    end: Date,
    index_day_count: DayCountFraction,
) -> Vec<Observation> {
    let mut observations = Vec::new();
    // `next_business_day` is on-or-after, so a business-day start stays put.
    let mut day = calendar.next_business_day(start);
    while day < end {
        let span_end = calendar
            .next_business_day(day.tomorrow().expect("date overflow in an overnight strip"))
            .min(end);
        observations.push(Observation::plain(
            day,
            span_end,
            index_day_count.year_fraction(day, span_end),
        ));
        day = span_end;
    }
    observations
}

/// How an overnight coupon observes its index, beyond the plain daily strip:
/// the RFR conventions FpML states under `calculationParameters` (lookback,
/// observation period shift, lockout) and bounds on each daily rate. Every
/// count is in business days of the strip's calendar; the default is the plain
/// strip.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ObservationConventions {
    /// Each interest day reads the rate this many business days earlier,
    /// weighted by the interest day's own fraction.
    pub lookback: u32,
    /// The whole observation period starts and ends this many business days
    /// before the interest period, weighted on its own days.
    pub shift: u32,
    /// The last this-many business days of the period repeat the rate of the
    /// first of them: the rate cut-off.
    pub cutoff: u32,
    /// The cap on each daily rate, as a decimal.
    pub cap: Option<f64>,
    /// The floor on each daily rate, as a decimal.
    pub floor: Option<f64>,
}

impl ObservationConventions {
    /// The observation strip of the interest period `[start, end)`.
    #[must_use]
    pub fn observations(
        &self,
        calendar: &dyn Calendar,
        start: Date,
        end: Date,
        index_day_count: DayCountFraction,
    ) -> Vec<Observation> {
        let back = |d: Date, n: u32| calendar.add_business_days(d, -i64::from(n));
        let mut observations = if self.shift > 0 {
            overnight_observations(
                calendar,
                back(calendar.next_business_day(start), self.shift),
                back(calendar.next_business_day(end), self.shift),
                index_day_count,
            )
        } else {
            overnight_observations(calendar, start, end, index_day_count)
        };
        if self.lookback > 0 {
            for obs in &mut observations {
                let day = back(obs.start, self.lookback);
                let span_end = calendar.next_business_day(day + jiff::Span::new().days(1));
                *obs = Observation {
                    start: day,
                    end: span_end,
                    tau: index_day_count.year_fraction(day, span_end),
                    weight: obs.weight,
                };
            }
        }
        let cutoff = self.cutoff as usize;
        if cutoff > 1 && observations.len() >= cutoff {
            let first = observations.len() - cutoff;
            let read = observations[first];
            for obs in &mut observations[first + 1..] {
                *obs = Observation {
                    weight: obs.weight,
                    ..read
                };
            }
        }
        observations
    }
}

impl Leg {
    /// Price the next floating reset given the preceding paid coupon rate.
    /// Use ratchet_rates for a path with several dependent resets.
    ///
    /// # Errors
    /// Requires a single plain IBOR or overnight coupon and valid bounds.
    pub fn with_ratchet(
        self,
        previous: f64,
        max_up: f64,
        max_down: f64,
    ) -> Result<Self, crate::RatchetError> {
        match self.coupons.as_slice() {
            [AnyCoupon::Ibor(c)] if c.payoff.is_none() => {}
            [AnyCoupon::Overnight(c)] if c.payoff.is_none() => {}
            _ => return Err(crate::RatchetError::NotAPlainFloatingCoupon),
        }
        Ok(self.with_collar(super::coupons::ratchet_bounds(previous, max_up, max_down)?))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Direction, Leg, LegTerms, NoCurve, OneCurve, PaymentRule, fixed_rate_leg, ibor_leg,
        overnight_leg,
    };
    use crate::cashflows::adjustments::LagAdjustment;
    use crate::cashflows::coupons::{AnyCoupon, Observation, OvernightCoupon};
    use crate::cashflows::primitives::CashflowError;
    use crate::curves::discount::{PiecewiseDiscount, YieldCurve};
    use crate::curves::family::Curve;
    use crate::marketdata::MarketDataError;
    use crate::marketdata::fixings::FixingStore;
    use crate::qad::{Adjoint, FirstOrderForward, Tape};
    use crate::statics::calendars::center;
    use crate::statics::conventions::AccrualCompounding;
    use crate::statics::conventions::BusinessDayConvention;
    use crate::statics::daycounts::DayCountFraction;
    use crate::statics::money::Currency;
    use crate::statics::schedules::Schedule;
    use crate::statics::time::period::{Period, PeriodUnit};
    use jiff::civil::Date;

    const DC: DayCountFraction = DayCountFraction::Act360;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    #[test]
    fn a_range_accrual_leg_is_one_coupon_per_period() {
        use crate::cashflows::coupons::{Digital, PayoffError, RangeAccrualCoupon};
        let Some(crate::statics::indices::AnyIndex::Ibor(euribor)) =
            crate::statics::indices::registry::lookup("EUR-EURIBOR-3M")
        else {
            panic!("EUR-EURIBOR-3M is a registered term index");
        };
        let eur: Currency = "EUR".parse().expect("a currency");
        let dates = vec![d(2027, 1, 4), d(2027, 4, 5), d(2027, 7, 5), d(2027, 10, 4)];
        let schedule = Schedule::from_dates(dates.clone()).expect("well formed");
        let terms = LegTerms {
            notional: 10_000_000.0,
            day_count: DC,
            currency: eur,
            direction: Direction::Receive,
            payment: PaymentRule::business_days(2, center("EUTA")),
        };
        let (lower, upper, gap) = (Some(0.02), Some(0.03), Digital::DEFAULT_GAP);
        let leg = super::range_accrual_leg(&schedule, &terms, &euribor, 0.034, lower, upper, gap)
            .expect("builds");
        assert_eq!(leg.direction, Direction::Receive);
        assert_eq!(leg.coupons.len(), 3);
        for (coupon, w) in leg.coupons.iter().zip(dates.windows(2)) {
            let alone = RangeAccrualCoupon::on_index(
                &euribor,
                w[0],
                w[1],
                terms.payment.payment_date(w[1]),
                terms.notional,
                0.034,
                DC,
                eur,
                lower,
                upper,
                gap,
            )
            .expect("builds");
            assert_eq!(coupon, &AnyCoupon::RangeAccrual(alone));
        }
        // A range with no bound is refused as the coupon refuses it.
        assert_eq!(
            super::range_accrual_leg(&schedule, &terms, &euribor, 0.034, None, None, gap).err(),
            Some(PayoffError::EmptyRange)
        );
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }
    fn usd() -> Currency {
        "USD".parse().expect("a currency")
    }
    const IDX: &str = "USD-SOFR";
    /// No published fixings — every reset in these tests is in the future.
    ///
    /// Shared rather than rebuilt so a view can borrow it across a whole test.
    fn empty_fixings() -> &'static FixingStore {
        static EMPTY: std::sync::OnceLock<FixingStore> = std::sync::OnceLock::new();
        EMPTY.get_or_init(FixingStore::new)
    }
    fn terms(notional: f64, direction: Direction, payment: PaymentRule) -> LegTerms {
        LegTerms {
            notional,
            day_count: DC,
            currency: usd(),
            direction,
            payment,
        }
    }

    /// A curve with enough shape that a floating leg is not trivially a fixed one.
    fn curve() -> Curve {
        Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                r(),
                &[
                    (d(2027, 1, 1), 0.9700),
                    (d(2029, 1, 1), 0.9000),
                    (d(2031, 1, 1), 0.8400),
                    (d(2036, 1, 1), 0.7000),
                ],
            )
            .expect("well formed"),
        )
    }

    /// `ACT/ACT.ICMA` stubs measured against the schedule's own tenor, the
    /// accruals a fixed leg gives on these schedules: a
    /// 46-day semiannual front or back stub accrues 46 / (2 · 184) = 0.125,
    /// where the two dates read as their own reference gave 2/12.
    #[test]
    fn icma_stubs_take_the_schedule_tenor_as_reference() {
        let icma = LegTerms {
            day_count: DayCountFraction::ActActIcma,
            ..terms(100.0, Direction::Receive, PaymentRule::none())
        };
        let accruals = |dates: Vec<Date>| -> Vec<f64> {
            let schedule = Schedule::from_dates(dates).expect("ascending");
            fixed_rate_leg(&schedule, &icma, 0.04)
                .coupons()
                .iter()
                .map(AnyCoupon::year_fraction)
                .collect()
        };
        let front = accruals(vec![
            d(2026, 1, 1),
            d(2026, 2, 16),
            d(2026, 8, 16),
            d(2027, 2, 16),
            d(2027, 8, 16),
            d(2028, 2, 16),
        ]);
        assert_eq!(front, vec![0.125, 0.5, 0.5, 0.5, 0.5]);
        let back = accruals(vec![
            d(2026, 2, 16),
            d(2026, 8, 16),
            d(2027, 2, 16),
            d(2027, 8, 16),
            d(2027, 10, 1),
        ]);
        assert_eq!(back, vec![0.5, 0.5, 0.5, 0.125]);
        let exact = accruals(vec![
            d(2026, 1, 15),
            d(2026, 7, 15),
            d(2027, 1, 15),
            d(2027, 7, 15),
            d(2028, 1, 15),
        ]);
        assert_eq!(exact, vec![0.5; 4]);
        // 170 days rounds to six months, yet is 11 days short of the tenor.
        let near = accruals(vec![
            d(2026, 2, 27),
            d(2026, 8, 16),
            d(2027, 2, 16),
            d(2027, 8, 16),
        ]);
        assert_eq!(near, vec![170.0 / (2.0 * 181.0), 0.5, 0.5]);
        // A first boundary one day off the stepped tenor is an adjusted regular period.
        let adjusted = accruals(vec![
            d(2026, 2, 16),
            d(2026, 8, 17),
            d(2027, 2, 16),
            d(2027, 8, 16),
        ]);
        assert_eq!(adjusted, vec![0.5; 3]);
    }

    /// Every scheduled leg accrues its ICMA stubs as a fixed-rate leg does.
    #[test]
    fn floating_legs_measure_icma_stubs_on_the_tenor() {
        let icma = LegTerms {
            day_count: DayCountFraction::ActActIcma,
            ..terms(100.0, Direction::Receive, PaymentRule::none())
        };
        let schedule = Schedule::from_dates(vec![
            d(2026, 1, 1),
            d(2026, 2, 16),
            d(2026, 8, 16),
            d(2027, 2, 16),
        ])
        .expect("ascending");
        let accruals =
            |leg: Leg| -> Vec<f64> { leg.coupons().iter().map(AnyCoupon::year_fraction).collect() };
        let expected = vec![0.125, 0.5, 0.5];
        assert_eq!(
            accruals(ibor_leg(&schedule, &icma, IDX, 1.0, 0.0)),
            expected
        );
        let Some(crate::statics::indices::AnyIndex::Ibor(euribor)) =
            crate::statics::indices::registry::lookup("EUR-EURIBOR-6M")
        else {
            panic!("a registered term index")
        };
        assert_eq!(
            accruals(super::ibor_leg_on_index(
                &schedule, &icma, &euribor, 1.0, 0.0
            )),
            expected
        );
        let overnight = overnight_leg(
            &schedule,
            &icma,
            IDX,
            1.0,
            0.0,
            center("USNY").as_ref(),
            DC,
            AccrualCompounding::Compounded,
        );
        assert_eq!(accruals(overnight), expected);
    }

    fn annual(years: i32) -> Schedule {
        Schedule::builder(
            r(),
            d(2026 + years, 1, 1),
            Period::new(1, PeriodUnit::Year),
            center("USNY").as_ref(),
        )
        .build()
        .expect("a schedule")
    }

    /// No stored leg, coupon or cashflow field is AD-active.
    ///
    /// Structural, not incidental: the leg is built, valued in an active mode,
    /// and compared against itself. A field that had become an active scalar
    /// would either fail to compile in the passive instantiation or be mutated
    /// by the valuation that registered it.
    #[test]
    fn no_stored_leg_field_is_active() {
        let leg = fixed_rate_leg(
            &annual(5),
            &terms(10_000_000.0, Direction::Receive, PaymentRule::none()),
            0.035,
        );
        let before = leg.clone();
        let c = curve();

        let mut tape = Tape::<f64>::empty();
        {
            let _rec = tape.record();
            let mut params: Vec<Adjoint<f64>> =
                c.parameters().iter().copied().map(Adjoint::from).collect();
            Adjoint::ensure_recorded_all(&mut params, &mut tape);
            let view = c.view_with(&params).expect("the curve's own count");
            let _ = leg
                .npv(&view, &NoCurve, &empty_fixings().view())
                .expect("prices");
        }
        assert_eq!(leg, before, "a valuation mutated the leg");

        // The leg carries no scalar type parameter at all: one leg value serves
        // every mode, which is the property that keeps a book mode-free.
        let _: f64 = leg
            .npv(&c.view::<f64>(), &NoCurve, &empty_fixings().view())
            .expect("prices");
        let _: FirstOrderForward<f64> = leg
            .npv(
                &c.view::<FirstOrderForward<f64>>(),
                &NoCurve,
                &empty_fixings().view(),
            )
            .expect("prices");
    }

    #[test]
    fn a_leg_values_across_modes_identically() {
        let leg = fixed_rate_leg(
            &annual(5),
            &terms(1_000_000.0, Direction::Receive, PaymentRule::none()),
            0.03,
        );
        let c = curve();
        let passive: f64 = leg
            .npv(&c.view::<f64>(), &NoCurve, &empty_fixings().view())
            .expect("prices");
        let mut tape = Tape::<f64>::empty();
        let active = {
            let _rec = tape.record();
            leg.npv(&c.view::<Adjoint<f64>>(), &NoCurve, &empty_fixings().view())
                .expect("prices")
                .value()
        };
        assert_eq!(passive, active);
        assert_eq!(
            passive,
            leg.npv(
                &c.view::<FirstOrderForward<f64>>(),
                &NoCurve,
                &empty_fixings().view()
            )
            .expect("prices")
            .value()
        );
    }

    #[test]
    fn leg_direction_matches_signed_cashflows_and_the_original_reverse_path() {
        use crate::qad::Real;
        fn check_signed_leg(leg: &Leg, c: &Curve) {
            let sign = leg.direction().sign();
            let mut tape = Tape::<f64>::empty();
            let _recording = tape.record();
            let mut inputs: Vec<_> = c.parameters().iter().copied().map(Adjoint::from).collect();
            Adjoint::ensure_recorded_all(&mut inputs, &mut tape);
            let disc = c.view_with(&inputs).expect("pillars");
            let fixings = empty_fixings().view();
            let (amounts, dfs, _) = leg
                .walk(&disc, &NoCurve, &fixings, false, false)
                .expect("walk");
            let original = Adjoint::inner_product(&amounts, &dfs) * sign;
            let actual = leg.npv(&disc, &NoCurve, &fixings).expect("reverse");
            assert_eq!(actual.value().to_bits(), original.value().to_bits());
            let gradient = |tape: &mut Tape<f64>, y: Adjoint<f64>| {
                tape.clear_adjoints();
                y.set_adjoint(tape, 1.);
                tape.sweep();
                inputs.iter().map(|x| x.adjoint(tape)).collect::<Vec<_>>()
            };
            let flows = leg
                .cashflows::<f64, _>(&NoCurve, &empty_fixings().view(), r())
                .expect("payments");
            let derivatives = gradient(&mut tape, actual);
            for (i, (&adjoint, reference)) in derivatives
                .iter()
                .zip(gradient(&mut tape, original))
                .enumerate()
            {
                assert_eq!(adjoint.to_bits(), reference.to_bits());
                let seeded = c.view_seeded::<FirstOrderForward<f64>>(i).expect("pillar");
                let fwd = leg
                    .npv(&seeded, &NoCurve, &empty_fixings().view())
                    .expect("fold");
                let mut pv = FirstOrderForward::from(0.);
                for flow in flows.iter().filter(|flow| flow.date > r()) {
                    pv += seeded.discount(flow.date).expect("discount") * flow.amount;
                }
                let expected = pv * sign;
                assert_eq!(fwd.value().to_bits(), expected.value().to_bits());
                assert_eq!(actual.value().to_bits(), expected.value().to_bits());
                assert!(
                    (adjoint - expected.first_derivative()).abs()
                        <= 1e-12 * expected.first_derivative().abs().max(1.)
                );
                assert_eq!(fwd.first_derivative(), expected.first_derivative());
            }
        }

        let c = curve();
        let schedule = annual(3);
        for direction in [Direction::Receive, Direction::Pay] {
            let terms = terms(100., direction, PaymentRule::none());
            for rate in [0., 0.035] {
                let leg = fixed_rate_leg(&schedule, &terms, rate);
                check_signed_leg(&leg, &c);
                let exchanged = leg
                    .with_exchanges(Some((r(), -100.)), Some((d(2029, 1, 1), 100.)))
                    .expect("deliverable");
                check_signed_leg(&exchanged, &c);
            }
        }
    }

    #[test]
    fn leg_direction_preserves_accumulated_paid_empty_and_missing_fixing_cases() {
        let c = curve();
        let maturity = d(2027, 1, 1);
        let later = Curve::flat(maturity, 0.03, DC).expect("curve");
        for direction in [Direction::Receive, Direction::Pay] {
            let leg = super::accumulated_fixed_leg(
                usd(),
                r(),
                maturity,
                100.,
                0.04,
                DC,
                AccrualCompounding::Simple,
                direction,
            );
            let seeded = c
                .view_seeded::<FirstOrderForward<f64>>(0)
                .expect("first pillar");
            let amount = 100. * 0.04 * DC.year_fraction(r(), maturity);
            let expected =
                seeded.discount(maturity).expect("discount") * (amount * direction.sign());
            let value = leg
                .npv(&seeded, &NoCurve, &empty_fixings().view())
                .expect("payment");
            assert!((value.value() - expected.value()).abs() < 1e-12);
            assert!((value.first_derivative() - expected.first_derivative()).abs() < 1e-12);
            let past = Schedule::from_dates(vec![d(2025, 12, 1), maturity]).expect("dates");
            let floating = ibor_leg(
                &past,
                &terms(100., direction, PaymentRule::none()),
                IDX,
                1.,
                0.,
            );
            let mut tape = Tape::<f64>::empty();
            let _recording = tape.record();
            let view = c.view::<Adjoint<f64>>();
            // Accumulation applies the direction even after payment. An
            // empty coupon list returns positive zero before scaling.
            for (empty, zero) in [
                (leg, 0.0 * direction.sign()),
                (Leg::new(vec![], direction), 0.),
            ] {
                let settled = empty
                    .npv(
                        &later.view::<Adjoint<f64>>(),
                        &NoCurve,
                        &empty_fixings().view(),
                    )
                    .expect("empty");
                assert!(!settled.is_recorded());
                assert_eq!(settled.value().to_bits(), zero.to_bits());
            }
            assert!(matches!(
                floating.npv(&view, &OneCurve(&view), &empty_fixings().view()),
                Err(CashflowError::MarketData(
                    MarketDataError::MissingFixing { .. }
                ))
            ));
            assert!(matches!(
                floating.npv(&seeded, &OneCurve(&seeded), &empty_fixings().view()),
                Err(CashflowError::MarketData(
                    MarketDataError::MissingFixing { .. }
                ))
            ));
        }
    }

    #[test]
    fn direction_flips_the_sign_exactly_once() {
        let recv = fixed_rate_leg(
            &annual(5),
            &terms(1_000_000.0, Direction::Receive, PaymentRule::none()),
            0.03,
        );
        let pay = fixed_rate_leg(
            &annual(5),
            &terms(1_000_000.0, Direction::Pay, PaymentRule::none()),
            0.03,
        );
        let c = curve();
        let a: f64 = recv
            .npv(&c.view::<f64>(), &NoCurve, &empty_fixings().view())
            .expect("prices");
        let b: f64 = pay
            .npv(&c.view::<f64>(), &NoCurve, &empty_fixings().view())
            .expect("prices");
        assert!((a + b).abs() < 1e-9, "{a} vs {b}");
    }

    /// The property that proves the floating leg's projection is right: a
    /// floating leg paying the index flat, plus the final notional, is worth par
    /// — the telescoping identity `Σ (DF_i/DF_{i+1} − 1)·DF_{i+1} = DF_0 − DF_n`.
    #[test]
    fn a_floating_leg_paying_flat_plus_notional_is_worth_par() {
        let notional = 1_000_000.0_f64;
        let sched = annual(5);
        let leg = ibor_leg(
            &sched,
            &terms(notional, Direction::Receive, PaymentRule::none()),
            IDX,
            1.0,
            0.0,
        );
        let c = curve();
        let v = c.view::<f64>();
        let floating: f64 = leg
            .npv(&v, &OneCurve(&v), &empty_fixings().view())
            .expect("prices");

        let first = *sched.dates.first().expect("a boundary");
        let last = *sched.dates.last().expect("a boundary");
        let redemption: f64 = notional * v.discount(last).expect("prices");
        let par: f64 = notional * v.discount(first).expect("prices");

        assert!(
            (floating + redemption - par).abs() < 1e-6,
            "floating {floating} + redemption {redemption} != par {par}"
        );
    }

    /// A reset that has already happened is read from the market, not from the
    /// trade — and it keeps its own risk axis, which is the whole reason it is
    /// not frozen onto the coupon.
    #[test]
    fn a_past_reset_reads_the_store_and_keeps_its_risk_axis() {
        let sched = annual(2);
        let leg = ibor_leg(
            &sched,
            &terms(1_000_000.0, Direction::Receive, PaymentRule::none()),
            IDX,
            1.0,
            0.0,
        );
        // The first period resets at the schedule's start. Valuing as of that
        // date makes the reset a past one.
        let reset = sched.dates[0];
        let as_of = reset;
        let published = 0.0425;
        let store =
            FixingStore::from_observations(&[(IDX, reset, published)]).expect("well formed");

        let c = curve();
        let v = c.view::<f64>();
        let flows = leg
            .cashflows::<f64, _>(&OneCurve(&v), &store.view(), as_of)
            .expect("projects");
        let coupon = &leg.coupons()[0];
        let expected = 1_000_000.0 * coupon.year_fraction() * published;
        assert!(
            (flows[0].amount - expected).abs() < 1e-9,
            "{}",
            flows[0].amount
        );

        // The curve does not move it...
        let seeded = c
            .view_seeded::<FirstOrderForward<f64>>(0)
            .expect("a pillar");
        let by_curve = leg
            .cashflows::<FirstOrderForward<f64>, _>(&OneCurve(&seeded), &store.view(), as_of)
            .expect("projects");
        assert_eq!(by_curve[0].amount.first_derivative(), 0.0);

        // ...but the published fixing does. Seed the store's parameter instead.
        let mut params: Vec<FirstOrderForward<f64>> = store
            .parameters()
            .iter()
            .copied()
            .map(FirstOrderForward::<f64>::from)
            .collect();
        params[0] = FirstOrderForward::with_derivative(store.parameters()[0], 1.0);
        let seeded_store = store.view_with(&params).expect("the store's count");
        let by_fixing = leg
            .cashflows::<FirstOrderForward<f64>, _>(
                &OneCurve(&c.view::<FirstOrderForward<f64>>()),
                &seeded_store,
                as_of,
            )
            .expect("projects");
        assert!(
            (by_fixing[0].amount.first_derivative() - 1_000_000.0 * coupon.year_fraction()).abs()
                < 1e-6,
            "a realised coupon lost its fixing sensitivity: {}",
            by_fixing[0].amount.first_derivative()
        );
    }

    /// A reset that should have been observed and was not is reported, not
    /// quietly projected — projecting it would price a number the market never
    /// printed.
    #[test]
    fn a_missing_past_reset_is_reported_not_projected() {
        let sched = annual(2);
        let leg = ibor_leg(
            &sched,
            &terms(1_000_000.0, Direction::Receive, PaymentRule::none()),
            IDX,
            1.0,
            0.0,
        );
        let c = curve();
        let v = c.view::<f64>();
        // On the reset day itself the print may not be out, and the curve
        // stands in — the rule a spot-starting swap prices under.
        let on_the_day = leg
            .cashflows::<f64, _>(&OneCurve(&v), &empty_fixings().view(), sched.dates[0])
            .expect("a reset dated today projects when unpublished");
        assert!(on_the_day[0].amount > 0.0);
        // A day later the reset is history, and history must be in the store.
        let err = leg
            .cashflows::<f64, _>(
                &OneCurve(&v),
                &empty_fixings().view(),
                sched.dates[0] + jiff::Span::new().days(1),
            )
            .expect_err("the first reset is past and unpublished");
        assert!(matches!(
            err,
            CashflowError::MarketData(MarketDataError::MissingFixing { .. })
        ));
    }

    /// An unfixed coupon with no forward curve is reported, not silently zeroed.
    #[test]
    fn an_unfixed_coupon_without_a_forward_curve_is_reported() {
        let leg = ibor_leg(
            &annual(2),
            &terms(1_000_000.0, Direction::Receive, PaymentRule::none()),
            IDX,
            1.0,
            0.0,
        );
        let c = curve();
        assert!(
            leg.npv(&c.view::<f64>(), &NoCurve, &empty_fixings().view())
                .is_err()
        );
    }

    /// A payment lag moves the payment date without touching accrual.
    #[test]
    fn a_payment_lag_moves_payment_but_not_accrual() {
        let sched = annual(3);
        let plain = fixed_rate_leg(
            &sched,
            &terms(1.0, Direction::Receive, PaymentRule::none()),
            0.03,
        );
        let lagged = fixed_rate_leg(
            &sched,
            &terms(
                1.0,
                Direction::Receive,
                PaymentRule::business_days(2, center("USNY")),
            ),
            0.03,
        );
        for (a, b) in plain.coupons().iter().zip(lagged.coupons()) {
            assert!(b.payment_date() > a.payment_date(), "the lag did nothing");
            assert!(
                (a.year_fraction() - b.year_fraction()).abs() < 1e-15,
                "the lag changed accrual"
            );
        }
        // Later payment, so lower value.
        let c = curve();
        let v = c.view::<f64>();
        let pa: f64 = plain
            .npv(&v, &NoCurve, &empty_fixings().view())
            .expect("prices");
        let pb: f64 = lagged
            .npv(&v, &NoCurve, &empty_fixings().view())
            .expect("prices");
        assert!(pb < pa, "{pb} should be below {pa}");
    }

    /// The schedule's payment projection is the leg's own payment dates.
    ///
    /// This is what makes `Schedule::payment_dates` a report of the coupon's business
    /// rather than a second opinion about it: both sides reach
    /// `LagAdjustment::apply`, so the only way these can disagree is if one of
    /// them stops doing so.
    #[test]
    fn the_schedule_projection_is_the_legs_own_payment_dates() {
        let sched = annual(3);
        // USD SOFR's declared lag — two business days, non-zero, so a
        // projection that ignored the lag would fail here rather than pass by
        // accident on a zero one.
        let template = crate::statics::templates::irs::usd_sofr();
        assert_eq!(
            template.payment_lag.multiplier, 2,
            "the lag must be non-zero"
        );
        let lag = LagAdjustment::business_days(
            template.payment_lag.multiplier,
            BusinessDayConvention::Following,
            center("USNY"),
        );

        let leg = fixed_rate_leg(
            &sched,
            &terms(
                1.0,
                Direction::Receive,
                PaymentRule::from_lag(Some(lag.clone())),
            ),
            0.03,
        );

        let projected = sched.payment_dates(&lag);
        let from_leg: Vec<_> = leg
            .coupons()
            .iter()
            .map(super::super::coupons::AnyCoupon::payment_date)
            .collect();
        assert_eq!(projected, from_leg, "the schedule and the leg disagree");

        // And the projection is not trivially the accrual ends — the lag moved
        // every one of them, so the agreement above is about the lag.
        let ends: Vec<_> = sched.periods().iter().map(|(_, end)| *end).collect();
        assert_ne!(projected, ends, "the lag moved nothing");
    }

    /// An overnight period of fully projected contiguous days telescopes to one
    /// discount-factor ratio — the same number the day-by-day product gives.
    #[test]
    fn a_contiguous_overnight_period_telescopes() {
        let start = d(2027, 1, 1);
        let days: Vec<i64> = (0..90).collect();
        let n = days.len();
        let observations: Vec<Observation> = days
            .iter()
            .map(|&i| {
                let s = start + jiff::Span::new().days(i);
                Observation::plain(s, s + jiff::Span::new().days(1), 1.0 / 360.0)
            })
            .collect();
        let coupon = AnyCoupon::Overnight(OvernightCoupon {
            spread_compounding: crate::statics::conventions::OvernightSpreadCompounding::Simple,
            rounding_precision: None,
            accrual_start: start,
            accrual_end: start + jiff::Span::new().days(90),
            payment_date: start + jiff::Span::new().days(90),
            payment_ordinal: crate::dates::ordinal(start + jiff::Span::new().days(90)),
            notional: 1_000_000.0,
            gearing: 1.0,
            spread: 0.0,
            day_count: DC,
            accrual: DC.year_fraction(start, start + jiff::Span::new().days(90)),
            currency: usd(),
            index: IDX.to_owned(),
            total_tau: observations.iter().map(|o| o.tau).sum(),
            plain_weights: observations.iter().all(|o| o.weight == o.tau),
            contiguous: observations.windows(2).all(|w| w[0].end == w[1].start),
            whole: crate::cashflows::coupons::whole_run(&observations),
            observations: observations.clone(),
            accumulation: AccrualCompounding::Compounded,
            payoff: None,
            observation_cap: None,
            observation_floor: None,
        });

        let c = curve();
        let v = c.view::<f64>();
        // Every day is in the future as of the valuation date, so every day
        // projects and the whole period is one run.
        let rate: f64 = coupon
            .rate(Some(&v), &empty_fixings().view(), r())
            .expect("projects");

        let mut growth = 1.0_f64;
        for o in &observations {
            let ratio = v.discount(o.start).expect("prices") / v.discount(o.end).expect("prices");
            growth *= ratio;
        }
        let total_tau: f64 = observations.iter().map(|o| o.tau).sum();
        let expected = (growth - 1.0) / total_tau;
        assert!((rate - expected).abs() < 1e-12, "{rate} vs {expected}");

        // And the telescoped form records far fewer statements than 90 days of
        // ratios would.
        let mut tape = Tape::<f64>::empty();
        let recorded = {
            let _rec = tape.record();
            let mut params: Vec<Adjoint<f64>> =
                c.parameters().iter().copied().map(Adjoint::from).collect();
            Adjoint::ensure_recorded_all(&mut params, &mut tape);
            let view = c.view_with(&params).expect("the curve's own count");
            let store = empty_fixings().view::<Adjoint<f64>>();
            let before = tape.statement_count();
            let _ = coupon
                .rate::<Adjoint<f64>>(Some(&view), &store, r())
                .expect("projects");
            tape.statement_count() - before
        };
        assert!(
            recorded < n,
            "{recorded} statements for {n} contiguous days — the run did not telescope"
        );
    }

    /// A day that has fixed breaks the run, and the blended period still agrees
    /// with the day-by-day product.
    #[test]
    fn a_part_realised_overnight_period_blends_both() {
        let start = d(2026, 1, 1);
        let observations: Vec<Observation> = (0..10_i32)
            .map(|i| {
                let s = start + jiff::Span::new().days(i64::from(i));
                Observation::plain(s, s + jiff::Span::new().days(1), 1.0 / 360.0)
            })
            .collect();
        let coupon = AnyCoupon::Overnight(OvernightCoupon {
            spread_compounding: crate::statics::conventions::OvernightSpreadCompounding::Simple,
            rounding_precision: None,
            accrual_start: start,
            accrual_end: start + jiff::Span::new().days(10),
            payment_date: start + jiff::Span::new().days(10),
            payment_ordinal: crate::dates::ordinal(start + jiff::Span::new().days(10)),
            notional: 1.0,
            gearing: 1.0,
            spread: 0.0005,
            day_count: DC,
            accrual: DC.year_fraction(start, start + jiff::Span::new().days(10)),
            currency: usd(),
            index: IDX.to_owned(),
            total_tau: observations.iter().map(|o| o.tau).sum(),
            plain_weights: observations.iter().all(|o| o.weight == o.tau),
            contiguous: observations.windows(2).all(|w| w[0].end == w[1].start),
            whole: crate::cashflows::coupons::whole_run(&observations),
            observations: observations.clone(),
            accumulation: AccrualCompounding::Compounded,
            payoff: None,
            observation_cap: None,
            observation_floor: None,
        });

        // The first three days have printed; the valuation is as of the third.
        let published: Vec<(&str, Date, f64)> = (0..3_i32)
            .map(|i| {
                (
                    IDX,
                    start + jiff::Span::new().days(i64::from(i)),
                    0.0430 + 0.0001 * f64::from(i),
                )
            })
            .collect();
        let store = FixingStore::from_observations(&published).expect("well formed");
        let as_of = start + jiff::Span::new().days(2);

        let c = curve();
        let v = c.view::<f64>();
        let rate: f64 = coupon
            .rate(Some(&v), &store.view(), as_of)
            .expect("projects");

        let mut growth = 1.0_f64;
        for o in &observations {
            growth *= if o.start <= as_of {
                let published = store.view::<f64>().fixing(IDX, o.start).expect("published");
                1.0 + published * o.tau
            } else {
                v.discount(o.start).expect("prices") / v.discount(o.end).expect("prices")
            };
        }
        let total_tau: f64 = observations.iter().map(|o| o.tau).sum();
        let expected = (growth - 1.0) / total_tau + 0.0005;
        assert!((rate - expected).abs() < 1e-12, "{rate} vs {expected}");
    }

    /// A ten-day overnight coupon from `start`, in either accumulation.
    fn ten_day_overnight(start: Date, accumulation: AccrualCompounding) -> AnyCoupon {
        let observations: Vec<Observation> = (0..10_i32)
            .map(|i| {
                let s = start + jiff::Span::new().days(i64::from(i));
                Observation::plain(s, s + jiff::Span::new().days(1), 1.0 / 360.0)
            })
            .collect();
        let end = start + jiff::Span::new().days(10);
        AnyCoupon::Overnight(OvernightCoupon {
            spread_compounding: crate::statics::conventions::OvernightSpreadCompounding::Simple,
            rounding_precision: None,
            accrual_start: start,
            accrual_end: end,
            payment_date: end,
            payment_ordinal: crate::dates::ordinal(end),
            notional: 1.0,
            gearing: 1.0,
            spread: 0.0,
            day_count: DC,
            accrual: DC.year_fraction(start, end),
            currency: usd(),
            index: IDX.to_owned(),
            total_tau: observations.iter().map(|o| o.tau).sum(),
            plain_weights: observations.iter().all(|o| o.weight == o.tau),
            contiguous: observations.windows(2).all(|w| w[0].end == w[1].start),
            whole: crate::cashflows::coupons::whole_run(&observations),
            observations,
            accumulation,
            payoff: None,
            observation_cap: None,
            observation_floor: None,
        })
    }

    /// A coupon whose first day is today prices with nothing published — the
    /// overnight print for today comes out tomorrow — and matches the same
    /// coupon valued the day before, when every day was still to come.
    #[test]
    fn an_overnight_coupon_starting_today_projects_an_unpublished_print() {
        let start = d(2026, 1, 1);
        let c = curve();
        let v = c.view::<f64>();
        let empty = FixingStore::new();
        for accumulation in [AccrualCompounding::Compounded, AccrualCompounding::Simple] {
            let coupon = ten_day_overnight(start, accumulation);
            let today: f64 = coupon
                .rate(Some(&v), &empty.view(), start)
                .expect("today's print is projected, not required");
            let yesterday: f64 = coupon
                .rate(Some(&v), &empty.view(), start - jiff::Span::new().days(1))
                .expect("projects");
            assert!(
                (today - yesterday).abs() < 1e-15,
                "{accumulation:?}: {today} vs {yesterday}"
            );
        }
    }

    /// Today's print, once published, is read instead of projected; a day
    /// before today still has to be there.
    #[test]
    fn an_overnight_coupon_reads_todays_print_and_requires_yesterdays() {
        let start = d(2026, 1, 1);
        let c = curve();
        let v = c.view::<f64>();
        let print = 0.0999;
        let store = FixingStore::from_observations(&[(IDX, start, print)]).expect("well formed");
        for accumulation in [AccrualCompounding::Compounded, AccrualCompounding::Simple] {
            let coupon = ten_day_overnight(start, accumulation);
            let read: f64 = coupon.rate(Some(&v), &store.view(), start).expect("prices");
            let projected: f64 = coupon
                .rate(Some(&v), &FixingStore::new().view(), start)
                .expect("prices");
            let day_one = 1.0 / 360.0;
            let fwd = (v.discount(start).expect("prices")
                / v.discount(start + jiff::Span::new().days(1))
                    .expect("prices")
                - 1.0)
                / day_one;
            let total: f64 = 10.0 / 360.0;
            let expected_shift = match accumulation {
                // One day's factor swapped: (1 + p·τ)/(1 + f·τ) scales the growth.
                AccrualCompounding::Compounded => {
                    (1.0 + projected * total) * ((1.0 + print * day_one) / (1.0 + fwd * day_one))
                        - 1.0
                }
                _ => projected * total + (print - fwd) * day_one,
            } / total
                - projected;
            assert!(
                (read - projected - expected_shift).abs() < 1e-12,
                "{accumulation:?}: read {read}, projected {projected}"
            );

            // The day after, today's print is history: an empty store refuses.
            let err = coupon
                .rate(
                    Some(&v),
                    &FixingStore::new().view(),
                    start + jiff::Span::new().days(1),
                )
                .expect_err("yesterday's print is required");
            assert!(matches!(
                err,
                CashflowError::MarketData(MarketDataError::MissingFixing { date, .. }) if date == start
            ));
        }
    }

    // A curve with separately labelled inputs. The query log also distinguishes
    // a carried discount from a second read of the same date.
    struct CouponCurve {
        points: Vec<(Date, Adjoint<f64>)>,
        reads: std::cell::RefCell<Vec<Date>>,
    }

    impl YieldCurve<Adjoint<f64>> for CouponCurve {
        fn reference_date(&self) -> Date {
            r()
        }

        fn discount(
            &self,
            date: Date,
        ) -> Result<Adjoint<f64>, crate::curves::discount::CurveError> {
            self.reads.borrow_mut().push(date);
            Ok(self
                .points
                .iter()
                .find(|(day, _)| *day == date)
                .expect("expected curve date")
                .1)
        }
    }

    // Compare the old two-statement arithmetic with the coupon path on
    // independent recordings. Seed the actual result, including a passive one.
    fn coupon_risk(
        points: &[(Date, f64)],
        price: impl FnOnce(&CouponCurve) -> Adjoint<f64>,
    ) -> (u64, Vec<(Date, u64)>, usize) {
        let mut tape = Tape::empty();
        let _recording = tape.record();
        let curve = CouponCurve {
            points: points
                .iter()
                .map(|&(date, df)| (date, Adjoint::independent(df, &mut tape)))
                .collect(),
            reads: std::cell::RefCell::default(),
        };
        let before = tape.statement_count();
        let result = price(&curve);
        let added = tape.statement_count() - before;
        result.set_adjoint(&mut tape, 1.);
        tape.sweep();
        let risk = curve
            .points
            .iter()
            .map(|(date, df)| (*date, df.adjoint(&tape).to_bits()))
            .collect();
        (result.value().to_bits(), risk, added)
    }

    #[test]
    fn overnight_affine_preserves_simple_and_daily_spreads() {
        use crate::qad::Real;
        use crate::statics::conventions::OvernightSpreadCompounding::{Daily, Simple};
        let start = d(2026, 1, 2);
        let end = d(2026, 1, 3);
        let tau = DC.year_fraction(start, end);
        let points = [(start, 0.9999), (end, 0.9997)];
        let prints = FixingStore::from_observations(&[(IDX, start, 0.047)]).expect("one print");
        for convention in [Simple, Daily] {
            let mut coupon = OvernightCoupon::new(crate::OvernightCouponTerms {
                accrual_start: start,
                accrual_end: end,
                payment_date: end,
                notional: 1.,
                gearing: -0.75,
                spread: 0.003,
                day_count: DC,
                currency: usd(),
                index: IDX.into(),
                observations: vec![Observation::plain(start, end, tau)],
                accumulation: AccrualCompounding::Compounded,
            })
            .expect("one day");
            coupon.spread_compounding = convention;
            for fixed in [false, true] {
                let (as_of, store) = if fixed {
                    (end, &prints)
                } else {
                    (r(), empty_fixings())
                };
                let (value, risk, count) = coupon_risk(&points, |curve| {
                    let rate = coupon
                        .rate(Some(curve), &store.view(), as_of)
                        .expect("rate");
                    assert_eq!(rate.is_recorded(), !fixed);
                    rate
                });
                let (old, gradient, original) = coupon_risk(&points, |curve| {
                    let ratio = || curve.points[0].1 / curve.points[1].1;
                    let factor = if fixed {
                        Adjoint::constant(0.047 * tau + 1.)
                    } else if convention == Daily {
                        ((ratio() - 1.) / tau).affine(tau, 1.)
                    } else {
                        ratio()
                    };
                    let (growth, shift) = if convention == Daily {
                        (factor + coupon.spread * tau, 0.)
                    } else {
                        (factor, coupon.spread)
                    };
                    let rate = (Adjoint::constant(1.) * growth - 1.) / tau;
                    rate * coupon.gearing + shift
                });
                assert_eq!((value, risk), (old, gradient));
                assert_eq!(count + usize::from(!fixed), original);
                if fixed {
                    assert_eq!(count, 0);
                }
            }
            assert!(matches!(
                coupon.rate::<f64>(None, &empty_fixings().view(), end),
                Err(CashflowError::MarketData(MarketDataError::MissingFixing { date, .. })) if date == start
            ));
        }
    }

    #[test]
    fn ibor_affine_preserves_discount_carry_gaps_and_zero_tenor() {
        use crate::cashflows::coupons::FixingWindow;
        use crate::qad::Real;
        let [start, first, second, gap, third, last] =
            [2, 5, 8, 9, 12, 15].map(|day| d(2026, 1, day));
        let points = [
            (start, 0.9999),
            (first, 0.9995),
            (second, 0.9991),
            (gap, 0.999),
            (third, 0.9987),
            (last, 0.9984),
        ];
        let schedule =
            Schedule::from_dates(vec![start, first, second, third, last]).expect("ordered dates");
        let terms = terms(1_000_000., Direction::Receive, PaymentRule::none());
        for gearing in [0., 0.25, -1.1, 1. + 2f64.powi(-27)] {
            let spread = -0.001375;
            let mut leg = ibor_leg(&schedule, &terms, IDX, gearing, spread);
            for (i, start, end) in [(2, gap, third), (3, third, third)] {
                let AnyCoupon::Ibor(ib) = &mut leg.coupons[i] else {
                    unreachable!()
                };
                ib.fixing_window = Some(FixingWindow {
                    start,
                    end,
                    tau: DC.year_fraction(start, end),
                });
            }
            let (value, risk, count) = coupon_risk(&points, |curve| {
                let pv = leg
                    .npv(curve, &OneCurve(curve), &empty_fixings().view())
                    .expect("leg");
                // Carry the first boundary, read the gap and discount the spread-only payment.
                assert_eq!(
                    *curve.reads.borrow(),
                    [start, first, second, gap, third, last]
                );
                pv
            });
            let (old, gradient, original) = coupon_risk(&points, |curve| {
                let df = |i: usize| curve.points[i].1;
                // Projection dates differ from the accrual dates on the last two coupons.
                let amounts = [
                    (0, 1, start, first),
                    (1, 2, first, second),
                    (3, 4, second, third),
                    (4, 4, third, last),
                ]
                .map(|(i, j, from, to)| {
                    let tau = DC.year_fraction(points[i].0, points[j].0);
                    let rate = if i == j {
                        Adjoint::constant(spread)
                    } else {
                        ((df(i) / df(j) - 1.) / tau) * gearing + spread
                    };
                    rate * (terms.notional * DC.year_fraction(from, to))
                });
                Adjoint::inner_product(&amounts, &[df(1), df(2), df(4), df(5)])
            });
            assert_eq!((value, risk), (old, gradient));
            assert_eq!(count + 3, original);
        }
    }

    /// The annuity is the derivative of the fixed leg with respect to its rate,
    /// per basis point — which is what makes it usable as one.
    #[test]
    fn the_annuity_is_the_fixed_legs_rate_sensitivity() {
        let sched = annual(5);
        let notional = 1_000_000.0;
        let build = |rate: f64| {
            fixed_rate_leg(
                &sched,
                &terms(notional, Direction::Receive, PaymentRule::none()),
                rate,
            )
        };
        let c = curve();
        let v = c.view::<f64>();
        let bpv: f64 = build(0.03).bpv(&v).expect("prices");
        let up: f64 = build(0.03 + 1e-4)
            .npv(&v, &NoCurve, &empty_fixings().view())
            .expect("prices");
        let down: f64 = build(0.03 - 1e-4)
            .npv(&v, &NoCurve, &empty_fixings().view())
            .expect("prices");
        let fd = (up - down) / 2.0;
        assert!((bpv - fd).abs() / fd.abs() < 1e-9, "{bpv} vs {fd}");
    }

    #[test]
    fn an_empty_leg_prices_and_reports_no_currency() {
        let leg = Leg::new(Vec::new(), Direction::Receive);
        let c = curve();
        assert_eq!(
            leg.npv(&c.view::<f64>(), &NoCurve, &empty_fixings().view())
                .expect("prices"),
            0.0
        );
        assert_eq!(leg.bpv(&c.view::<f64>()).expect("prices"), 0.0);
        assert!(leg.currency().is_none());
    }

    /// A gap in the published prints is a typed error naming the missing day,
    /// not a silently projected substitute.
    #[test]
    fn a_fixing_gap_names_the_missing_day() {
        use crate::marketdata::MarketDataError;

        let start = d(2026, 1, 1);
        let observations: Vec<Observation> = (0..5_i64)
            .map(|i| {
                Observation::plain(
                    start + jiff::Span::new().days(i),
                    start + jiff::Span::new().days(i + 1),
                    1.0 / 360.0,
                )
            })
            .collect();
        let coupon = AnyCoupon::Overnight(OvernightCoupon {
            spread_compounding: crate::statics::conventions::OvernightSpreadCompounding::Simple,
            rounding_precision: None,
            accrual_start: start,
            accrual_end: start + jiff::Span::new().days(5),
            payment_date: start + jiff::Span::new().days(5),
            payment_ordinal: crate::dates::ordinal(start + jiff::Span::new().days(5)),
            notional: 1.0,
            gearing: 1.0,
            spread: 0.0,
            day_count: DC,
            accrual: DC.year_fraction(start, start + jiff::Span::new().days(5)),
            currency: usd(),
            index: IDX.to_owned(),
            total_tau: observations.iter().map(|o| o.tau).sum(),
            plain_weights: observations.iter().all(|o| o.weight == o.tau),
            contiguous: observations.windows(2).all(|w| w[0].end == w[1].start),
            whole: crate::cashflows::coupons::whole_run(&observations),
            observations,
            accumulation: AccrualCompounding::Compounded,
            payoff: None,
            observation_cap: None,
            observation_floor: None,
        });

        // Days 0 and 1 printed; day 2 did not. Valued as of day 3.
        let published = vec![
            (IDX, start, 0.043),
            (IDX, start + jiff::Span::new().days(1), 0.0431),
        ];
        let store = FixingStore::from_observations(&published).expect("well formed");
        let as_of = start + jiff::Span::new().days(3);

        let c = curve();
        let v = c.view::<f64>();
        let err = coupon
            .rate::<f64>(Some(&v), &store.view(), as_of)
            .expect_err("a gap must be reported");
        let CashflowError::MarketData(MarketDataError::MissingFixing { date, .. }) = err else {
            panic!("expected a missing-fixing error, got {err:?}");
        };
        assert_eq!(
            date,
            start + jiff::Span::new().days(2),
            "the gap day is named"
        );
    }

    /// A fully-projected compounded leg telescopes each period to the period
    /// forward: one period's value is `N · rate · tau_accrual` with
    /// `rate = (DF(s)/DF(e) − 1)/tau_index` — checked against that formula
    /// computed here from the discount factors alone.
    #[test]
    fn a_projected_overnight_leg_prices_the_period_forward() {
        let sched = annual(1);
        let leg = overnight_leg(
            &sched,
            &terms(1_000_000.0, Direction::Receive, PaymentRule::none()),
            IDX,
            1.0,
            0.0,
            center("USNY").as_ref(),
            DC,
            AccrualCompounding::Compounded,
        );
        assert_eq!(leg.coupons().len(), 1);

        let c = curve();
        let v = c.view::<f64>();
        let npv: f64 = leg
            .npv(&v, &OneCurve(&v), &empty_fixings().view())
            .expect("prices");

        let (s, e) = (sched.dates[0], sched.dates[1]);
        let tau_index: f64 = match leg.coupons()[0].clone() {
            AnyCoupon::Overnight(oc) => oc.observations.iter().map(|o| o.tau).sum(),
            other => panic!("not compounded: {other:?}"),
        };
        let growth = v.discount(s).expect("prices") / v.discount(e).expect("prices");
        let rate = (growth - 1.0) / tau_index;
        let tau_accrual = DC.year_fraction(s, e);
        let expected = 1_000_000.0 * rate * tau_accrual * v.discount(e).expect("prices");
        assert!((npv - expected).abs() < 1e-9, "{npv} vs {expected}");
    }

    /// The walk's short path for a plain compounded coupon, which carries one
    /// coupon's end factor to the next, pays what
    /// [`AnyCoupon::project_with`] pays, bit for bit: in value, in forward
    /// tangents and in adjoints, with the forward curve its own or the
    /// discount curve, and for the coupons that do not take the path.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn the_overnight_walk_is_each_coupon_projected_alone_bit_for_bit() {
        use super::ObservationConventions;
        use crate::statics::conventions::OvernightSpreadCompounding;

        type Price =
            fn(&Leg, &dyn YieldCurve<Adjoint<f64>>, &dyn YieldCurve<Adjoint<f64>>) -> Adjoint<f64>;

        // `sum(amount · df)` with every coupon projected on its own.
        fn alone<R: crate::Scalar>(
            leg: &Leg,
            disc: &dyn YieldCurve<R>,
            fwd: &dyn YieldCurve<R>,
        ) -> R {
            let fixings = FixingStore::new();
            let (mut amounts, mut dfs) = (Vec::new(), Vec::new());
            for coupon in leg.coupons() {
                let flow = coupon
                    .project_with::<R, _>(&OneCurve(fwd), &fixings.view(), r())
                    .expect("projects");
                amounts.push(flow.amount);
                dfs.push(disc.discount(coupon.payment_date()).expect("discounts"));
            }
            R::inner_product(&amounts, &dfs) * leg.direction().sign()
        }
        fn walked<R: crate::Scalar>(
            leg: &Leg,
            disc: &dyn YieldCurve<R>,
            fwd: &dyn YieldCurve<R>,
        ) -> R {
            let fixings = FixingStore::new();
            leg.npv(disc, &OneCurve(fwd), &fixings.view())
                .expect("prices")
        }
        let leg = |accumulation, conventions: &ObservationConventions, lag| {
            super::overnight_leg_with(
                &annual(6),
                &terms(1_234_567.0, Direction::Pay, lag),
                IDX,
                1.1,
                0.0013,
                center("USNY").as_ref(),
                DC,
                accumulation,
                conventions,
            )
        };
        let edited = |edit: fn(&mut OvernightCoupon)| {
            let mut leg = leg(
                AccrualCompounding::Compounded,
                &ObservationConventions::default(),
                PaymentRule::none(),
            );
            for coupon in &mut leg.coupons {
                if let AnyCoupon::Overnight(coupon) = coupon {
                    edit(coupon);
                }
            }
            leg
        };
        let plain = ObservationConventions::default();
        let mut gap = leg(AccrualCompounding::Compounded, &plain, PaymentRule::none());
        gap.coupons.remove(2);
        // Its first rates would be fixings from before the curve.
        let mut lookback = leg(
            AccrualCompounding::Compounded,
            &ObservationConventions {
                lookback: 2,
                ..plain
            },
            PaymentRule::none(),
        );
        lookback.coupons.remove(0);
        let lagged = PaymentRule::business_days(2, center("USNY"));
        let legs = [
            edited(|_| {}),
            leg(AccrualCompounding::Compounded, &plain, lagged),
            gap,
            edited(|c| c.rounding_precision = Some(5)),
            edited(|c| c.spread_compounding = OvernightSpreadCompounding::Daily),
            leg(AccrualCompounding::Simple, &plain, PaymentRule::none()),
            lookback,
        ];
        let taken = |leg: &Leg| {
            leg.coupons()
                .iter()
                .filter(|c| matches!(c, AnyCoupon::Overnight(o) if o.projected_run(r()).is_some()))
                .count()
        };
        assert_eq!(legs.each_ref().map(taken), [6, 6, 5, 6, 0, 0, 0]);

        let c = curve();
        let other = Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                r(),
                &[(d(2028, 1, 1), 0.9300), (d(2036, 1, 1), 0.6600)],
            )
            .expect("well formed"),
        );
        for (i, leg) in legs.iter().enumerate() {
            for projection in [&c, &other] {
                let (disc, fwd) = (c.view::<f64>(), projection.view::<f64>());
                let value = walked(leg, &disc, &fwd);
                assert_eq!(
                    value.to_bits(),
                    alone(leg, &disc, &fwd).to_bits(),
                    "leg {i}"
                );
                // One curve in both roles, as a self-discounted swap has it.
                assert_eq!(
                    walked(leg, &disc, &disc).to_bits(),
                    alone(leg, &disc, &disc).to_bits(),
                    "leg {i}"
                );
                for pillar in 0..projection.parameters().len() {
                    let disc = c.view::<FirstOrderForward<f64>>();
                    let fwd = projection
                        .view_seeded::<FirstOrderForward<f64>>(pillar)
                        .expect("pillar");
                    let (a, b) = (walked(leg, &disc, &fwd), alone(leg, &disc, &fwd));
                    assert_eq!(a.value().to_bits(), value.to_bits(), "leg {i}");
                    assert_eq!(
                        a.first_derivative().to_bits(),
                        b.first_derivative().to_bits(),
                        "leg {i} pillar {pillar}"
                    );
                }
                let risk = |price: Price| {
                    let mut tape = Tape::<f64>::empty();
                    let _recording = tape.record();
                    let mut inputs: Vec<_> = (c.parameters().iter())
                        .chain(projection.parameters())
                        .copied()
                        .map(Adjoint::from)
                        .collect();
                    Adjoint::ensure_recorded_all(&mut inputs, &mut tape);
                    let (own, forward) = inputs.split_at(c.parameters().len());
                    let disc = c.view_with(own).expect("pillars");
                    let fwd = projection.view_with(forward).expect("pillars");
                    let pv = price(leg, &disc, &fwd);
                    pv.set_adjoint(&mut tape, 1.0);
                    tape.sweep();
                    let bars = inputs.iter().map(|x| x.adjoint(&tape).to_bits());
                    (pv.value().to_bits(), bars.collect::<Vec<_>>())
                };
                let (pv, bars) = risk(walked);
                assert_eq!(pv, value.to_bits(), "leg {i}");
                assert_eq!((pv, bars), risk(alone), "leg {i}");
            }
        }

        // What the path leaves alone it also refuses alike.
        let v = c.view::<f64>();
        let fixings = empty_fixings().view();
        let coupon = &legs[0].coupons()[0];
        assert_eq!(
            format!("{:?}", legs[0].npv(&v, &NoCurve, &fixings).err()),
            format!(
                "{:?}",
                coupon.project_with::<f64, _>(&NoCurve, &fixings, r()).err()
            ),
        );
    }

    /// Each convention on a March 2027
    /// TARGET coupon, Mar 1 to Mar 31 (Good Friday, Mar 26, and Easter Monday,
    /// Mar 29, closed).
    mod observation_conventions {
        use super::super::ObservationConventions;
        use super::*;
        use crate::statics::calendars::Calendar;

        fn euta() -> std::sync::Arc<dyn Calendar> {
            center("EUTA")
        }
        fn strip(conventions: ObservationConventions) -> Vec<Observation> {
            conventions.observations(euta().as_ref(), d(2027, 3, 1), d(2027, 3, 31), DC)
        }
        fn coupon(
            observations: Vec<Observation>,
            accumulation: AccrualCompounding,
        ) -> OvernightCoupon {
            OvernightCoupon::new(crate::OvernightCouponTerms {
                accrual_start: d(2027, 3, 1),
                accrual_end: d(2027, 3, 31),
                payment_date: d(2027, 3, 31),
                notional: 1.0,
                gearing: 1.0,
                spread: 0.0,
                day_count: DC,
                currency: usd(),
                index: IDX.into(),
                observations,
                accumulation,
            })
            .expect("an overnight coupon")
        }
        fn days(obs: &[Observation]) -> f64 {
            obs.iter().map(|o| o.weight).sum::<f64>() * 360.0
        }

        #[test]
        fn a_lookback_reads_earlier_rates_on_the_interest_weights() {
            let obs = strip(ObservationConventions {
                lookback: 5,
                ..Default::default()
            });
            assert_eq!(
                obs[0].start,
                d(2027, 2, 22),
                "five TARGET days before Mar 1"
            );
            assert!((obs[0].weight - 1.0 / 360.0).abs() < 1e-15);
            assert!(
                (days(&obs) - 30.0).abs() < 1e-9,
                "weights span the interest period"
            );
        }

        #[test]
        fn an_observation_shift_moves_the_whole_period() {
            let obs = strip(ObservationConventions {
                shift: 2,
                ..Default::default()
            });
            assert_eq!(obs[0].start, d(2027, 2, 25));
            assert_eq!(obs.last().expect("days").end, d(2027, 3, 25));
            assert!(obs.iter().all(|o| o.weight == o.tau));
            assert!(
                (days(&obs) - 28.0).abs() < 1e-9,
                "weighted on the observation days"
            );
        }

        #[test]
        fn a_rate_cut_off_repeats_the_rate_at_the_cut_off() {
            let plain = strip(ObservationConventions::default());
            let obs = strip(ObservationConventions {
                cutoff: 2,
                ..Default::default()
            });
            let n = obs.len();
            assert_eq!(
                obs[n - 2].start,
                d(2027, 3, 25),
                "two business days before Mar 31"
            );
            assert_eq!(obs[n - 1].start, obs[n - 2].start);
            assert_eq!(
                obs[n - 1].weight,
                plain[n - 1].weight,
                "the day keeps its own weight"
            );
            assert_eq!(obs[..n - 1], plain[..n - 1]);
        }

        #[test]
        fn a_daily_cap_bounds_each_rate_before_it_accumulates() {
            for accumulation in [AccrualCompounding::Simple, AccrualCompounding::Compounded] {
                let obs = strip(ObservationConventions::default());
                let printed: Vec<(&str, Date, f64)> =
                    obs.iter().map(|o| (IDX, o.start, 0.025)).collect();
                let store = FixingStore::from_observations(&printed).expect("well formed");
                let mut capped = coupon(obs.clone(), accumulation);
                capped.observation_cap = Some(0.02);
                let mut at_cap = coupon(obs.clone(), accumulation);
                let at_two: Vec<(&str, Date, f64)> =
                    obs.iter().map(|o| (IDX, o.start, 0.02)).collect();
                let two = FixingStore::from_observations(&at_two).expect("well formed");
                at_cap.observation_floor = None;
                let as_of = d(2027, 3, 31);
                let rate: f64 = capped
                    .rate(None, &store.view(), as_of)
                    .expect("all printed");
                let expected: f64 = at_cap.rate(None, &two.view(), as_of).expect("all printed");
                assert!(
                    (rate - expected).abs() < 1e-15,
                    "{accumulation:?}: {rate} vs {expected}"
                );
                if accumulation == AccrualCompounding::Simple {
                    assert!((rate - 0.02).abs() < 1e-15);
                }
            }
        }

        #[test]
        fn averaging_with_a_lookback_weights_looked_back_rates_by_interest_days() {
            let obs = strip(ObservationConventions {
                lookback: 5,
                ..Default::default()
            });
            let c = curve();
            let v = c.view::<f64>();
            let averaged = coupon(obs.clone(), AccrualCompounding::Simple);
            let rate: f64 = averaged
                .rate(Some(&v), &empty_fixings().view(), r())
                .expect("projects");
            let sum: f64 = obs
                .iter()
                .map(|o| {
                    let ratio = v.discount(o.start).expect("df") / v.discount(o.end).expect("df");
                    (ratio - 1.0) / o.tau * o.weight
                })
                .sum();
            let total: f64 = obs.iter().map(|o| o.weight).sum();
            assert!(
                (rate - sum / total).abs() < 1e-14,
                "{rate} vs {}",
                sum / total
            );
        }

        /// A floor set after construction, as the FpML reader sets it, takes a
        /// plain strip off its telescoping run: every projected day is floored.
        #[test]
        fn a_floor_set_after_construction_bounds_each_projected_day() {
            const FLOOR: f64 = 0.5;
            let c = curve();
            let v = c.view::<f64>();
            for accumulation in [AccrualCompounding::Simple, AccrualCompounding::Compounded] {
                let obs = strip(ObservationConventions::default());
                let mut floored = coupon(obs.clone(), accumulation);
                floored.observation_floor = Some(FLOOR);
                let rate: f64 = floored
                    .rate(Some(&v), &empty_fixings().view(), r())
                    .expect("projects");
                let total: f64 = obs.iter().map(|o| o.tau).sum();
                let expected = if accumulation == AccrualCompounding::Simple {
                    FLOOR
                } else {
                    (obs.iter().map(|o| 1.0 + FLOOR * o.tau).product::<f64>() - 1.0) / total
                };
                assert!(
                    (rate - expected).abs() < 1e-14,
                    "{accumulation:?}: {rate} vs {expected}"
                );
            }
        }

        #[test]
        fn a_future_contiguous_coupon_reads_one_ratio_equal_to_its_walk() {
            let c = curve();
            let v = c.view::<f64>();
            let whole = coupon(
                strip(ObservationConventions::default()),
                AccrualCompounding::Compounded,
            );
            assert!(whole.contiguous && whole.observations[0].start > r());
            let mut walked = whole.clone();
            walked.contiguous = false;
            let rate = |c: &OvernightCoupon| -> f64 {
                c.rate(Some(&v), &empty_fixings().view(), r())
                    .expect("projects")
            };
            assert_eq!(rate(&whole).to_bits(), rate(&walked).to_bits());
        }

        /// Pillars on both the interest and the observation period's ends, so
        /// a delta says which period the coupon reads.
        fn march_curve() -> Curve {
            Curve::Piecewise(
                PiecewiseDiscount::from_discount_factors(
                    r(),
                    &[
                        (d(2027, 2, 25), 0.9750),
                        (d(2027, 3, 1), 0.9746),
                        (d(2027, 3, 25), 0.9723),
                        (d(2027, 3, 31), 0.9720),
                        (d(2028, 1, 1), 0.9500),
                    ],
                )
                .expect("well formed"),
            )
        }

        #[test]
        fn a_shifted_coupons_delta_falls_on_its_observation_period() {
            let c = march_curve();
            let n = c.parameters().len();
            for (shift, read, unread) in [(2, [0, 2], [1, 3]), (0, [1, 3], [0, 2])] {
                let obs = strip(ObservationConventions {
                    shift,
                    ..Default::default()
                });
                let cpn = coupon(obs, AccrualCompounding::Compounded);

                let forward: Vec<f64> = (0..n)
                    .map(|i| {
                        let seeded = c
                            .view_seeded::<FirstOrderForward<f64>>(i)
                            .expect("a pillar");
                        let rate: FirstOrderForward<f64> = cpn
                            .rate(Some(&seeded), &empty_fixings().view(), r())
                            .expect("projects");
                        rate.first_derivative()
                    })
                    .collect();

                let mut tape = Tape::<f64>::empty();
                let reverse: Vec<f64> = {
                    let _rec = tape.record();
                    let mut params: Vec<Adjoint<f64>> =
                        c.parameters().iter().copied().map(Adjoint::from).collect();
                    Adjoint::ensure_recorded_all(&mut params, &mut tape);
                    let view = c.view_with(&params).expect("the curve's own count");
                    let mut rate: Adjoint<f64> = cpn
                        .rate(Some(&view), &empty_fixings().view(), r())
                        .expect("projects");
                    Adjoint::ensure_recorded_all(std::slice::from_mut(&mut rate), &mut tape);
                    rate.set_adjoint(&mut tape, 1.0);
                    tape.sweep();
                    params.iter().map(|p| p.adjoint(&tape)).collect()
                };

                for i in 0..n {
                    assert!(
                        (forward[i] - reverse[i]).abs() < 1e-12,
                        "shift {shift}, pillar {i}"
                    );
                }
                for i in read {
                    assert!(forward[i].abs() > 1e-6, "shift {shift} reads pillar {i}");
                }
                for i in unread {
                    assert!(
                        forward[i].abs() < 1e-15,
                        "shift {shift} does not read pillar {i}"
                    );
                }
            }
        }
    }
}
