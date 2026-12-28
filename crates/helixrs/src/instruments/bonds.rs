//! Fixed-rate bonds, and the yield-space analytics a street quote is read in.
//!
//! Yield space is a **quoting convention**, not a curve. A bond's yield,
//! duration and convexity depend on its cashflows, its day count and its
//! compounding, and on nothing else — which is exactly why published figures for
//! them reproduce across systems, and why reconciliations check these rather
//! than a curve-discounted price.
//!
//! # Duration and convexity are not written down here
//!
//! The dirty price is one generic body. Modified duration is `−P′/P` and
//! convexity is `P″/P`, so both are read off that body evaluated in
//! second-order forward mode: seed the yield, price once, take the derivatives
//! the mode computed. There is no analytic duration formula in this file to
//! disagree with the pricing formula above it — the same argument that keeps a
//! Black delta unwritten.

use std::ops::Neg;

use jiff::civil::Date;

use crate::qad::{FirstOrderForward, SecondOrderForward};

use crate::core::scalar::Scalar;
use crate::core::solve::{SolveFailure, SolveTolerance, bisect_monotone, newton_bracketed};
use crate::curves::discount::CurveError;
use crate::instruments::credit::DefaultPaymentTime;
pub mod linker;
pub mod zero_coupon;

use crate::instruments::AnyInstrument;
use crate::market::frame::{Column, Records};
use crate::statics::calc_methods::{
    NoSingleBasis, YieldKernel, YieldQuoteConvention, YieldQuoteMethod,
};
use crate::statics::conventions::DayType;
use crate::statics::conventions::{Compounding, Frequency, YieldBasis};
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::daycounts::{DayCountFraction, PeriodContext};
use crate::statics::money::Currency;
use crate::statics::securities::{ExDivRule, PriceBasis};

/// A fixed-rate bullet bond. Every field is passive contract data.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FixedRateBond {
    /// The currency the bond pays in.
    pub currency: Currency,
    /// Coupon-period boundaries, ascending: issue first, maturity last.
    ///
    /// Held rather than regenerated because ACT/ACT.ICMA measures time in the
    /// bond's *own* periods — the schedule is part of the day count's answer,
    /// not an input a caller can vary independently of it.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub schedule: Vec<Date>,
    /// The annual coupon rate, as a decimal: the first period's, and every
    /// period's for a bond with no [`coupon_steps`](Self::coupon_steps).
    pub coupon: f64,
    /// The steps of a step-up (or step-down) coupon, ascending by date, each
    /// strictly inside issue and maturity: a period starting on or after a
    /// step's date accrues at its rate. Empty, the default, pays
    /// [`coupon`](Self::coupon) throughout. Set by
    /// [`with_coupon_steps`](Self::with_coupon_steps).
    pub coupon_steps: Vec<crate::statics::securities::CouponStep>,
    /// How often the coupon pays.
    pub frequency: Frequency,
    /// The accrual and time-measure convention.
    pub day_count: DayCountFraction,
    /// Face amount. Analytics are reported per 100 face regardless.
    pub face: f64,
    /// The ex-dividend rule, when the market trades ex-div: a buyer settling
    /// strictly past a coupon's detachment date forgoes that coupon and
    /// accrues negatively. `None` — the default — is always cum-dividend, and
    /// leaves every price bit-identical to a bond that never had the field.
    pub ex_div: Option<ExDivRule>,
    /// The yield quote method of the vendor calculation type the bond was
    /// booked under, where it is not plain compounding: the yield
    /// [`yield_`](Self::yield_) and [`price`](Self::price) read when the
    /// caller names [`YieldQuoteConvention::Default`]. Set by
    /// [`from_static`](Self::from_static) from a registered `calc_method`;
    /// `None`, the default, quotes on the compound basis as a bond with no
    /// calculation type does.
    pub quote_method: Option<YieldQuoteMethod>,
    /// The vendor calculation type the bond was booked under, as its static
    /// stated it: what [`quote_method`](Self::quote_method),
    /// [`accrued_day_count`](Self::accrued_day_count) and the ex-div rule
    /// were read from, kept so [`to_static`](Self::to_static) states it back.
    pub calc_method: Option<u16>,
    /// The day count accrued interest is counted on, where the bond's
    /// calculation type states one apart from the coupon basis (a SAGB pays
    /// half its coupon each period but accrues on ACT/365). Coupon amounts
    /// stay on [`day_count`](Self::day_count). `None`, the default, accrues
    /// on the coupon basis.
    pub accrued_day_count: Option<DayCountFraction>,
    /// The decimal places accrued interest per 100 is rounded to, where the
    /// bond's calculation type publishes it rounded. `None`, the default,
    /// leaves it unrounded.
    pub accrued_decimals: Option<u8>,
    /// The days a coupon period spans on a bond paying in exact day steps
    /// (Turkish government bonds: 91, 182 or 364). Set ⇒ each flow's yield
    /// time is its days from settlement over this step, in periods, so a
    /// short last period off the chain counts its own days.
    pub coupon_step_days: Option<u16>,
    /// Whether the first period is irregular — shorter or longer than a
    /// regular period — on a schedule this type generated. Under ACT/ACT
    /// ICMA such a period accrues over the notional regular periods ending on
    /// its first coupon date (the ISMA rule ISDA's 1998 *EMU and Market
    /// Conventions* memo sets out) rather than against its own length.
    ///
    /// Set only by the schedule builders ([`bullet`](Self::bullet),
    /// [`with_first_coupon`](Self::with_first_coupon)); a schedule supplied
    /// whole — a day-chained market's override — measures every period
    /// against its own length, and a caller replacing `schedule` by hand
    /// should clear it.
    pub irregular_first: bool,
    /// Whether the last period is irregular — shorter or longer than a
    /// regular period — on a schedule [`with_penultimate_coupon`](Self::with_penultimate_coupon)
    /// generated. Under ACT/ACT ICMA such a period accrues over the notional
    /// regular periods counted forward from its penultimate coupon date (ICMA
    /// Rule 251).
    pub irregular_last: bool,
    /// Whether the coupon grid rolls on the calendar end of the month.
    ///
    /// Takes effect only when the maturity is the last day of its month: every
    /// regular boundary is then the last day of the month a whole number of
    /// periods before maturity (a 30 November maturity pays on 31 May; a
    /// 28 February one reaches 29 February in a leap year), where the clamped
    /// month shift keeps the maturity's day. `false` from
    /// [`bullet`](Self::bullet); set by [`with_end_of_month`](Self::with_end_of_month).
    pub end_of_month: bool,
    /// The fraction of the original face outstanding in each coupon period,
    /// one entry per period — all ones for a bullet. An amortiser's coupons
    /// accrue on the fraction alive in their period, the drop between two
    /// periods is paid as principal at the boundary, and the last fraction is
    /// the redemption. Every flow the bond reports stays **per 100 of the
    /// original face**; the market quotes per 100 of the face alive at
    /// settlement, and [`per_current_face`](Self::per_current_face) and
    /// [`per_original_face`](Self::per_original_face) convert between the two.
    pub outstanding: Vec<f64>,
    /// The schedule as a leg: one fixed coupon per period on the street
    /// accrual, and the principal paid down at each period end, on the dates
    /// the bond pays. What `legs()` hands out and a cashflow table reads; the
    /// valuation reads [`dated_flows_per_100`](Self::dated_flows_per_100), and
    /// the two are the same flows.
    pub coupons: crate::cashflows::legs::Leg,
    /// How an accrual end becomes a payment date. The street rolls the cash
    /// onto a business day while the period still accrues over its unadjusted
    /// boundaries, which is what keeps the clean price continuous across a
    /// coupon date.
    ///
    /// [`PaymentRule::none()`](crate::cashflows::legs::PaymentRule::none) — the
    /// default — pays on the unadjusted accrual end, leaving every price,
    /// yield and spread bit-identical to a bond that never had the field.
    pub payment: crate::cashflows::legs::PaymentRule,
    /// How each schedule boundary rolls before it is accrued over — issue,
    /// coupon dates and maturity alike. Set by
    /// [`with_accrual_adjustment`](Self::with_accrual_adjustment) and applied
    /// wherever the grid is formed; `None`, the default, keeps the street's
    /// unadjusted accrual.
    pub accrual_adjustment: Option<AccrualAdjustment>,
    /// How a trade date becomes the date it settles on: a lag in business
    /// days on a calendar, set by
    /// [`with_settlement_lag`](Self::with_settlement_lag) and read by
    /// [`settlement_date`](Self::settlement_date).
    /// [`PaymentRule::none()`](crate::cashflows::legs::PaymentRule::none), the
    /// default, settles on the trade date.
    pub settlement_lag: crate::cashflows::legs::PaymentRule,
    /// Each period's flow per 100 of the original face, as the schedule, the
    /// coupon, the accrual and the payment rule give it: what every reading of
    /// the bond's future flows walks, built once where `coupons` is built
    /// rather than re-derived on each valuation. Private because it is
    /// derived: the builders keep it in step, and a caller who replaces one of
    /// the fields it is derived from by hand leaves it, like `coupons`,
    /// describing the bond as it was built.
    flows: Vec<PeriodFlow>,
}

/// One coupon period's flow per 100 of the original face.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct PeriodFlow {
    /// The period's accrual end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    accrual_end: Date,
    /// The date the flow is paid.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    paid: Date,
    /// The period's coupon, before any ex-dividend forgoing.
    coupon: f64,
    /// The principal paid at the period's end.
    principal: f64,
}

/// A bond's rolled accrual: the roll, and the unadjusted boundaries
/// `schedule` was rolled from — what a schedule builder regenerates from, so
/// a grid is never rebuilt off dates that have already moved.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AccrualAdjustment {
    /// The roll: a zero-length lag adjusting under a calendar and convention.
    pub rule: crate::cashflows::legs::PaymentRule,
    /// The boundaries before the roll, issue first.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub unadjusted: Vec<Date>,
}

/// A security's static and a bond did not convert, by the security's
/// identifier.
#[derive(Clone, Debug, PartialEq)]
pub struct StaticError {
    /// The security's identifier.
    pub instrument_id: String,
    /// Why it was refused.
    pub reason: StaticRefusal,
}

/// Why a static and a bond did not convert.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StaticRefusal {
    /// The bond builder refused the static's terms.
    Bond(CurveError),
    /// The static's calc type did not resolve.
    CalcMethod(crate::statics::calc_methods::CalcMethodError),
    /// The bond carries a term a static has no field for.
    NotStatable,
}

impl std::fmt::Display for StaticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "security {}: ", self.instrument_id)?;
        match &self.reason {
            StaticRefusal::Bond(e) => e.fmt(f),
            StaticRefusal::CalcMethod(e) => e.fmt(f),
            StaticRefusal::NotStatable => f.write_str(
                "the bond carries a term a static cannot state: a payment calendar, a \
                 settlement lag, a rolled accrual, an irregular period no first or \
                 penultimate coupon date restates, or a notional profile no sinking \
                 fund restates",
            ),
        }
    }
}

impl std::error::Error for StaticError {}

/// The static's two conversions, written here rather than beside the type:
/// a static is reference data in `statics`, and the bond it converts to is
/// one layer up.
impl crate::statics::securities::BondStatic {
    /// The bond this static describes — [`FixedRateBond::from_security`].
    ///
    /// # Errors
    /// [`StaticError`] naming the static's `instrument_id`.
    pub fn to_bond(&self) -> Result<FixedRateBond, StaticError> {
        FixedRateBond::from_security(self)
    }

    /// The inflation-linked bond this static describes, its real twin being
    /// what [`to_bond`](Self::to_bond) returns — [`InflationLinkedBond::from_static`].
    ///
    /// # Errors
    /// As [`InflationLinkedBond::from_static`]: a static with no indexation,
    /// or an index no registry holds.
    pub fn to_linker(&self) -> Result<InflationLinkedBond, CurveError> {
        InflationLinkedBond::from_static(self)
    }

    /// The static stating `bond` under `instrument_id` — the inverse of
    /// [`to_bond`](Self::to_bond), [`FixedRateBond::to_static`].
    ///
    /// # Errors
    /// [`StaticError`] naming `instrument_id` where the bond carries a term a
    /// static cannot state.
    pub fn of(instrument_id: impl Into<String>, bond: &FixedRateBond) -> Result<Self, StaticError> {
        bond.to_static(instrument_id)
    }
}

/// Checks a notional profile: exactly one fraction per coupon period, the
/// first `1.0`, every entry finite, positive and no greater than the one
/// before it. Shared by every bond that carries one, so the refusals read the
/// same whichever product they come from.
fn validate_profile(outstanding: &[f64], periods: usize) -> Result<(), CurveError> {
    if outstanding.len() != periods {
        return Err(CurveError::Malformed(
            "a notional profile needs exactly one fraction per coupon period",
        ));
    }
    if outstanding[0] != 1.0 {
        return Err(CurveError::Malformed(
            "a notional profile starts at the whole face: the first fraction is 1",
        ));
    }
    let mut prev = 1.0;
    for &o in outstanding {
        if !o.is_finite() || o <= 0.0 {
            return Err(CurveError::Malformed(
                "every fraction of a notional profile is positive: a bond repaid in \
                 full before maturity matures earlier",
            ));
        }
        if o > prev {
            return Err(CurveError::Malformed(
                "a notional profile does not rise: each fraction is at most the one \
                 before it",
            ));
        }
        prev = o;
    }
    Ok(())
}

/// The coupon boundaries of a static whose coupons fall every `step`
/// calendar days: back from maturity in exact steps while after issue, issue
/// first. A first coupon the static states must be the chain's first date.
///
/// # Errors
/// [`CurveError::Malformed`] for a zero step, a chain beside a switch or a
/// penultimate coupon date, or a stated first coupon off the chain.
fn day_stepped_schedule(
    stat: &crate::statics::securities::BondStatic,
    step: u16,
) -> Result<Vec<Date>, CurveError> {
    if step == 0 {
        return Err(CurveError::Malformed(
            "a day-stepped coupon chain needs a step of at least one day",
        ));
    }
    if stat.switch.is_some() || stat.penultimate_coupon.is_some() {
        return Err(CurveError::Malformed(
            "a static states a day-stepped coupon chain or a switch or penultimate coupon \
             date, not both",
        ));
    }
    let step = jiff::Span::new().days(i64::from(step));
    let mut dates = vec![stat.maturity];
    let mut date = stat.maturity - step;
    while date > stat.issue {
        dates.push(date);
        date -= step;
    }
    dates.push(stat.issue);
    dates.reverse();
    if stat
        .first_coupon
        .is_some_and(|first| dates.get(1) != Some(&first))
    {
        return Err(CurveError::Malformed(
            "a first coupon date is not on the bond's day-stepped coupon chain",
        ));
    }
    Ok(dates)
}

/// The notional profile a sinking fund gives over `schedule`'s periods: each
/// period's fraction is the face less every payment on or before its start.
///
/// # Errors
/// [`CurveError::Malformed`] unless the payments are strictly ascending, each
/// on a coupon date strictly between issue and maturity, each a positive
/// finite amount, and together less than the whole face.
fn sinking_profile(
    schedule: &[Date],
    sinking: &[crate::statics::securities::SinkingPayment],
) -> Result<Vec<f64>, CurveError> {
    let inner = &schedule[1..schedule.len() - 1];
    if sinking.iter().any(|p| !inner.contains(&p.date)) {
        return Err(CurveError::Malformed(
            "a sinking payment falls off the bond's coupon dates before maturity",
        ));
    }
    if sinking.windows(2).any(|w| w[0].date >= w[1].date) {
        return Err(CurveError::Malformed(
            "a bond's sinking payments are not strictly ascending by date",
        ));
    }
    if sinking
        .iter()
        .any(|p| !p.amount.is_finite() || p.amount <= 0.0)
    {
        return Err(CurveError::Malformed(
            "a sinking payment repays a positive amount",
        ));
    }
    if sinking.iter().map(|p| p.amount).sum::<f64>() >= 100.0 {
        return Err(CurveError::Malformed(
            "a bond's sinking payments repay the whole face before maturity",
        ));
    }
    Ok(schedule[..schedule.len() - 1]
        .iter()
        .map(|start| {
            let repaid: f64 = sinking
                .iter()
                .filter(|p| p.date <= *start)
                .map(|p| p.amount)
                .sum();
            1.0 - repaid / 100.0
        })
        .collect())
}

/// The fraction of the original face alive on `date` under a profile over
/// `schedule`'s periods: the first period's before issue, zero at or after
/// maturity, the containing period's otherwise. A repayment at a period
/// boundary has happened on the boundary date itself.
fn fraction_alive(schedule: &[Date], outstanding: &[f64], date: Date) -> f64 {
    let maturity = *schedule.last().expect("a schedule ends at maturity");
    if date >= maturity {
        return 0.0;
    }
    if date < schedule[0] {
        return outstanding[0];
    }
    let hi = schedule.partition_point(|&d| d <= date);
    outstanding[hi - 1]
}

impl FixedRateBond {
    /// A bullet bond paying `coupon` from `issue` to `maturity`.
    ///
    /// The schedule is generated backwards from maturity at the coupon
    /// frequency, unadjusted — a yield-space quote is measured on the nominal
    /// schedule, not on rolled payment dates.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if maturity does not follow issue, or if the
    /// frequency does not divide the year into whole months.
    ///
    /// # Panics
    /// If the schedule needs more periods than fit an `i32`, which no bond does.
    pub fn bullet(
        currency: Currency,
        issue: Date,
        maturity: Date,
        coupon: f64,
        frequency: Frequency,
        day_count: DayCountFraction,
        face: f64,
    ) -> Result<Self, CurveError> {
        if maturity <= issue {
            return Err(CurveError::Malformed(
                "a bond's maturity must follow its issue",
            ));
        }
        let per_year = frequency.periods_per_year();
        if per_year <= 0.0 {
            return Err(CurveError::Malformed(
                "a coupon frequency must have periods in a year",
            ));
        }
        // Months per period, from the frequency itself rather than by rounding
        // a reciprocal: a frequency that does not divide the year evenly has no
        // schedule, and saying so beats a rounded guess.
        let months = match (12.0 / per_year).round() {
            m if (1.0..=12.0).contains(&m) && (m - 12.0 / per_year).abs() < 1e-9 => {
                #[allow(clippy::cast_possible_truncation)]
                {
                    m as i32
                }
            }
            _ => {
                return Err(CurveError::Malformed(
                    "a coupon frequency must divide the year into whole months",
                ));
            }
        };

        let mut bond = Self {
            currency,
            schedule: vec![issue, maturity],
            coupon,
            coupon_steps: Vec::new(),
            frequency,
            day_count,
            face,
            ex_div: None,
            quote_method: None,
            calc_method: None,
            coupon_step_days: None,
            accrued_day_count: None,
            accrued_decimals: None,
            irregular_first: false,
            irregular_last: false,
            end_of_month: false,
            outstanding: vec![1.0],
            coupons: crate::cashflows::legs::Leg::new(
                Vec::new(),
                crate::cashflows::coupons::Direction::Receive,
            ),
            payment: crate::cashflows::legs::PaymentRule::none(),
            accrual_adjustment: None,
            settlement_lag: crate::cashflows::legs::PaymentRule::none(),
            flows: Vec::new(),
        };
        bond.rebuild_grid(months);
        Ok(bond)
    }

    /// This bond with its coupon grid rolled on the calendar end of the month
    /// (see [`end_of_month`](Self::end_of_month)), regenerated from issue to
    /// maturity as a bullet: the notional profile resets, so this precedes
    /// [`with_amortisation`](Self::with_amortisation), and
    /// [`with_first_coupon`](Self::with_first_coupon) reads the flag whichever
    /// order the two are applied in.
    ///
    /// # Panics
    /// Never for a bond [`bullet`](Self::bullet) built: the frequency was
    /// checked there.
    #[must_use]
    pub fn with_end_of_month(mut self, end_of_month: bool) -> Self {
        self.end_of_month = end_of_month;
        let months = self
            .months_per_period()
            .expect("a bullet's frequency divides the year into whole months");
        self.rebuild_grid(months);
        self
    }

    /// The bullet grid from the schedule's issue and maturity: backwards from
    /// maturity, so the regular periods anchor on the redemption date and any
    /// stub lands at the front — the street convention for a bullet — on the
    /// end-of-month grid where the flag asks for it.
    fn rebuild_grid(&mut self, months: i32) {
        // The unadjusted ends: a rolled grid regenerates from what it was
        // rolled from, never from dates that have already moved.
        let ends = self.unadjusted();
        let (issue, maturity) = (ends[0], ends[ends.len() - 1]);
        let promote = promotes_to_month_end(maturity, self.end_of_month);
        let mut boundaries = vec![maturity];
        // The first period is regular exactly when the issue date is itself a
        // date of the maturity's grid. That is asked of the grid, counted from
        // the maturity: stepping one period back from the first coupon would
        // start from a date a short month has already clamped, and a cycle on
        // the 29th to the 31st would miss its own issue date.
        let issued_on_grid = loop {
            let steps = i32::try_from(boundaries.len()).expect("a bond has few periods");
            let prev = grid_back(maturity, months, steps, promote);
            if prev <= issue {
                break prev == issue;
            }
            boundaries.push(prev);
        };
        boundaries.push(issue);
        boundaries.reverse();
        boundaries.dedup();
        self.irregular_first = !issued_on_grid;
        self.irregular_last = false;
        let boundaries = self.rolled(boundaries);
        self.outstanding = vec![1.0; boundaries.len() - 1];
        self.schedule = boundaries;
        self.recompile();
    }

    /// The same bond paying on `calendar` under `convention` — a payment
    /// calendar and payment convention, both separate from the accrual
    /// schedule.
    ///
    /// The accrual does not move: every period still accrues over its
    /// unadjusted boundaries. Only the date each flow is paid and discounted
    /// on rolls, which is the street's unadjusted-accrual, rolled-payment
    /// bond.
    #[must_use]
    pub fn with_payment_calendar(
        mut self,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        // A payment convention is a zero-length lag that rolls: the `Days`
        // unit advances by nothing and then adjusts under the convention,
        // where the `BusinessDays` unit walks whole business days and never
        // consults a convention at all — so a zero-offset business-day lag
        // would be a no-op.
        self.payment = crate::cashflows::legs::PaymentRule::from_lag(Some(
            crate::cashflows::adjustments::LagAdjustment {
                offset: 0,
                unit: crate::statics::conventions::DayType::Calendar,
                convention,
                calendar,
            },
        ));
        self.recompile();
        self
    }

    /// The same bond accruing over boundaries rolled on `calendar` under
    /// `convention`: issue, every coupon date and maturity. A weekend coupon date accrues to the business day it rolls to,
    /// and the next period starts there. Opt-in: the default accrues
    /// unadjusted, which keeps the clean price continuous across a coupon.
    ///
    /// Kept on the bond, so a schedule built afterwards rolls too. Set it
    /// before [`with_amortisation`](Self::with_amortisation): two boundaries
    /// rolling onto one date merge, and a profile counts periods.
    #[must_use]
    pub fn with_accrual_adjustment(
        mut self,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        // As `with_payment_calendar`: a zero-length `Days` lag is a roll.
        let rule = crate::cashflows::legs::PaymentRule::from_lag(Some(
            crate::cashflows::adjustments::LagAdjustment {
                offset: 0,
                unit: crate::statics::conventions::DayType::Calendar,
                convention,
                calendar,
            },
        ));
        let unadjusted = self.unadjusted().to_vec();
        self.accrual_adjustment = Some(AccrualAdjustment {
            rule,
            unadjusted: Vec::new(),
        });
        let boundaries = self.rolled(unadjusted);
        if boundaries.len() != self.schedule.len() {
            self.outstanding = vec![1.0; boundaries.len() - 1];
        }
        self.schedule = boundaries;
        self.recompile();
        self
    }

    /// The boundaries before any accrual roll: `schedule` itself for a bond
    /// accruing unadjusted.
    fn unadjusted(&self) -> &[Date] {
        self.accrual_adjustment
            .as_ref()
            .map_or(&self.schedule, |a| &a.unadjusted)
    }

    /// `boundaries` rolled under the accrual adjustment, any two landing on
    /// one date merged, and the unadjusted grid kept beside them.
    fn rolled(&mut self, boundaries: Vec<Date>) -> Vec<Date> {
        let Some(adjustment) = self.accrual_adjustment.as_mut() else {
            return boundaries;
        };
        let mut rolled: Vec<Date> = boundaries
            .iter()
            .map(|d| adjustment.rule.payment_date(*d))
            .collect();
        rolled.dedup();
        adjustment.unadjusted = boundaries;
        rolled
    }

    /// The same bond settling `days` business days on `calendar` after it
    /// trades.
    #[must_use]
    pub fn with_settlement_lag(
        mut self,
        days: i32,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
    ) -> Self {
        self.settlement_lag = crate::cashflows::legs::PaymentRule::from_lag(Some(
            crate::cashflows::adjustments::LagAdjustment {
                offset: days,
                unit: crate::statics::conventions::DayType::Business,
                convention: crate::statics::conventions::BusinessDayConvention::Following,
                calendar,
            },
        ));
        self
    }

    /// The date a trade on `trade_date` settles on: the settlement lag walked
    /// from it, and never before issue.
    #[must_use]
    pub fn settlement_date(&self, trade_date: Date) -> Date {
        self.settlement_lag
            .payment_date(trade_date)
            .max(self.schedule[0])
    }

    /// The date an accrual ending on `accrual_end` is paid.
    #[must_use]
    pub fn payment_date(&self, accrual_end: Date) -> Date {
        self.payment.payment_date(accrual_end)
    }

    /// The schedule as a leg — the flows [`dated_flows_per_100`] materialises,
    /// as coupons: each period's fixed coupon on the street accrual and the
    /// face alive in it, and a redemption on every period end where the
    /// profile steps down. A bullet redeems once, at maturity.
    ///
    /// [`dated_flows_per_100`]: Self::dated_flows_per_100
    fn compile_leg(&self) -> crate::cashflows::legs::Leg {
        use crate::cashflows::coupons::{AnyCoupon, Direction, FixedRateCoupon, Redemption};
        let mut coupons: Vec<AnyCoupon> = Vec::new();
        for (k, w) in self.schedule.windows(2).enumerate() {
            let (start, end) = (w[0], w[1]);
            let pays = self.payment_date(end);
            coupons.push(AnyCoupon::Fixed(FixedRateCoupon {
                accrual_start: start,
                accrual_end: end,
                payment_date: pays,
                notional: self.face * self.outstanding[k],
                fixed_rate: self.rate_in(k),
                day_count: self.day_count,
                accrual: self.period_accrual(start, end),
                payment_ordinal: crate::dates::ordinal(pays),
                currency: self.currency,
            }));
            let principal = self.principal_per_100(k) * self.face / 100.0;
            if principal > 0.0 {
                coupons.push(AnyCoupon::Redemption(Redemption {
                    payment_date: pays,
                    payment_ordinal: crate::dates::ordinal(pays),
                    amount: principal,
                    currency: self.currency,
                }));
            }
        }
        crate::cashflows::legs::Leg::new(coupons, Direction::Receive)
    }

    /// The coupon rate period `k` accrues at: the last step dated on or before
    /// the period's start, else [`coupon`](Self::coupon).
    fn rate_in(&self, k: usize) -> f64 {
        let start = self.schedule[k];
        self.coupon_steps
            .iter()
            .rev()
            .find(|step| step.date <= start)
            .map_or(self.coupon, |step| step.rate)
    }

    /// This bond with a step-up (or step-down) coupon: it pays
    /// [`coupon`](Self::coupon) until the first step's date, and each step's
    /// rate from its date on. A period accrues at the rate in force when it
    /// starts. Empty `steps` give the plain fixed coupon back.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] unless the steps are strictly ascending by
    /// date, each strictly between issue and maturity, with a finite rate.
    ///
    /// # Panics
    /// Never: a bond's schedule holds its issue and its maturity.
    pub fn with_coupon_steps(
        mut self,
        steps: Vec<crate::statics::securities::CouponStep>,
    ) -> Result<Self, CurveError> {
        let issue = *self.schedule.first().expect("a schedule starts at issue");
        let maturity = *self.schedule.last().expect("a schedule ends at maturity");
        if steps
            .iter()
            .any(|step| step.date <= issue || step.date >= maturity)
        {
            return Err(CurveError::Malformed(
                "a coupon step falls on or outside the bond's issue or maturity",
            ));
        }
        if steps.windows(2).any(|w| w[0].date >= w[1].date) {
            return Err(CurveError::Malformed(
                "a bond's coupon steps are not strictly ascending by date",
            ));
        }
        if steps.iter().any(|step| !step.rate.is_finite()) {
            return Err(CurveError::Malformed(
                "a bond's coupon step has a rate that is not a number",
            ));
        }
        self.coupon_steps = steps;
        self.recompile();
        Ok(self)
    }

    /// Rebuilds what the schedule derives — the leg and the per-period flows —
    /// after a builder has changed something either reads.
    fn recompile(&mut self) {
        self.coupons = self.compile_leg();
        self.flows = self.compile_flows();
    }

    /// Each period's flow per 100 of the original face, in schedule order.
    fn compile_flows(&self) -> Vec<PeriodFlow> {
        self.schedule
            .windows(2)
            .enumerate()
            .map(|(k, w)| PeriodFlow {
                accrual_end: w[1],
                paid: self.payment_date(w[1]),
                coupon: 100.0
                    * self.rate_in(k)
                    * self.period_accrual(w[0], w[1])
                    * self.outstanding[k],
                principal: self.principal_per_100(k),
            })
            .collect()
    }

    /// Whether the kept flows are the ones the bond's fields give now. Debug
    /// builds check it on every reading, so a builder that changes an input
    /// without recompiling fails the suite rather than pricing a stale bond.
    #[cfg(debug_assertions)]
    fn flows_are_current(&self) -> bool {
        let now = self.compile_flows();
        now.len() == self.flows.len()
            && now.iter().zip(&self.flows).all(|(a, b)| {
                a.accrual_end == b.accrual_end
                    && a.paid == b.paid
                    && a.coupon.to_bits() == b.coupon.to_bits()
                    && a.principal.to_bits() == b.principal.to_bits()
            })
    }

    /// This bond with a notional profile: `outstanding[k]` is the fraction of
    /// the original face alive in coupon period `k`.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] unless there is exactly one entry per period,
    /// the first is `1.0`, and every entry is finite, positive and no greater
    /// than the one before it — a bond fully repaid before maturity has an
    /// earlier maturity, and a rising profile is not an amortiser.
    pub fn with_amortisation(mut self, outstanding: Vec<f64>) -> Result<Self, CurveError> {
        validate_profile(&outstanding, self.schedule.len() - 1)?;
        self.outstanding = outstanding;
        self.recompile();
        Ok(self)
    }

    /// The bond's notional profile as a sinking fund: each drop in the
    /// outstanding fraction repaid, per 100 original face, on the coupon date
    /// it happens. Empty for a bullet. Each amount is rounded to 1e-9 of
    /// face, so a fund stated in round amounts restates as it was stated
    /// rather than as the binary difference of two fractions.
    #[must_use]
    pub fn sinking(&self) -> Vec<crate::statics::securities::SinkingPayment> {
        self.outstanding
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[1] < w[0])
            .map(|(k, w)| {
                let amount = (100.0 * (w[0] - w[1]) * 1e9).round() / 1e9;
                crate::statics::securities::SinkingPayment::new(self.schedule[k + 1], amount)
            })
            .collect()
    }

    /// Whether any principal is repaid before maturity.
    #[must_use]
    pub fn is_amortising(&self) -> bool {
        self.outstanding.iter().any(|&o| o != 1.0)
    }

    /// The fraction of the original face alive on `date`: the first period's
    /// before issue, zero at or after maturity, the containing period's
    /// otherwise. A repayment at a period boundary has happened on the
    /// boundary date itself.
    #[must_use]
    pub fn outstanding_fraction(&self, date: Date) -> f64 {
        fraction_alive(&self.schedule, &self.outstanding, date)
    }

    /// The face alive on `date`: the original face times
    /// [`outstanding_fraction`](Self::outstanding_fraction).
    #[must_use]
    pub fn current_face(&self, date: Date) -> f64 {
        self.face * self.outstanding_fraction(date)
    }

    /// An amount per 100 of the **original** face restated per 100 of the
    /// face alive on `date` — the market's quoting basis for an amortiser,
    /// and the identity for a bullet. `None` at or after maturity, when
    /// nothing is alive to quote against.
    ///
    /// Every price this module reports is per 100 of the original face, so
    /// this is the one step between a reported price and a screen price.
    #[must_use]
    pub fn per_current_face(&self, per_100_original: f64, date: Date) -> Option<f64> {
        let fraction = self.outstanding_fraction(date);
        (fraction > 0.0).then(|| per_100_original / fraction)
    }

    /// The inverse of [`per_current_face`](Self::per_current_face): an amount
    /// per 100 of the face alive on `date` restated per 100 of the original
    /// face, which is what every pricing body here takes. Zero at or after
    /// maturity, when the quoted face is zero.
    #[must_use]
    pub fn per_original_face(&self, per_100_current: f64, date: Date) -> f64 {
        per_100_current * self.outstanding_fraction(date)
    }

    /// The principal per 100 of the original face paid at the end of period
    /// `k`: the drop to the next period's fraction, or the whole remaining
    /// fraction at maturity.
    fn principal_per_100(&self, k: usize) -> f64 {
        let next = self.outstanding.get(k + 1).copied().unwrap_or(0.0);
        100.0 * (self.outstanding[k] - next)
    }

    /// This bond trading ex-dividend under `rule`.
    #[must_use]
    pub fn with_ex_div(mut self, rule: ExDivRule) -> Self {
        self.ex_div = Some(rule);
        self
    }

    /// The calendar a business-day ex-div rule and a static's settlement lag
    /// step on: the currency's settlement centre, or weekends only for a
    /// currency with no modelled centre.
    fn market_calendar(&self) -> std::sync::Arc<dyn crate::statics::calendars::Calendar> {
        self.currency.settlement_center().map_or_else(
            || std::sync::Arc::new(crate::statics::calendars::WeekendsOnly) as _,
            crate::statics::calendars::BusinessCenter::calendar,
        )
    }

    /// The ex-dividend date of the coupon paying at `coupon_date`: the coupon
    /// date stepped back by the rule's lag — business days on the currency's
    /// settlement calendar, or calendar days. `None` without a rule.
    #[must_use]
    pub fn ex_div_date(&self, coupon_date: Date) -> Option<Date> {
        let rule = self.ex_div?;
        Some(match rule.day_type {
            DayType::Calendar => coupon_date - jiff::Span::new().days(i64::from(rule.days)),
            DayType::Business => {
                let calendar = self.market_calendar();
                let mut date = coupon_date;
                for _ in 0..rule.days {
                    date = calendar.previous_business_day(date - jiff::Span::new().days(1));
                }
                date
            }
        })
    }

    /// The coupon date a buyer settling on `settlement` forgoes: the end of
    /// the period containing it, when settlement is strictly past that
    /// coupon's ex-div date. Settlement **on** the ex-div date is still cum
    /// (the UK DMO boundary). `None` without a rule, for a zero coupon, or
    /// outside the schedule.
    #[must_use]
    pub fn forgone_coupon_date(&self, settlement: Date) -> Option<Date> {
        if self.ex_div.is_none() || self.coupon == 0.0 {
            return None;
        }
        let hi = self.schedule.partition_point(|&d| d <= settlement);
        if hi == 0 || hi >= self.schedule.len() {
            return None;
        }
        let coupon_date = self.schedule[hi];
        (settlement > self.ex_div_date(coupon_date)?).then_some(coupon_date)
    }

    /// Whether the bond trades ex-dividend at `settlement`.
    #[must_use]
    pub fn is_ex_div(&self, settlement: Date) -> bool {
        self.forgone_coupon_date(settlement).is_some()
    }

    /// The bullet a security-master static describes: its coupon, frequency,
    /// day count and face on the schedule generated from issue to maturity —
    /// or the static's explicit schedule when it carries one — with the
    /// irregular first and final periods its first and penultimate coupon
    /// dates state, as [`with_first_coupon`](Self::with_first_coupon) and
    /// [`with_penultimate_coupon`](Self::with_penultimate_coupon) build them.
    ///
    /// A static stating a [switch to floating](crate::statics::securities::FloatSwitch)
    /// is read to the switch: the bullet runs from issue to the switch date and
    /// redeems there, and the static's maturity is the bond's real one.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the static is not a fixed-coupon bond,
    /// its currency code is not a currency, [`bullet`](Self::bullet)
    /// rejects its dates or frequency, a coupon date it states is refused, or
    /// it states one beside an explicit schedule; or if it states a switch on
    /// or outside its issue and maturity, a call or put on or after its
    /// switch, or a switch beside an explicit schedule or a penultimate coupon
    /// date. [`CurveError::UnknownIndex`] for a switch onto an index the
    /// rate-index registry does not hold.
    pub fn from_static(stat: &crate::statics::securities::BondStatic) -> Result<Self, CurveError> {
        if stat.coupon_type != crate::statics::securities::CouponType::Fixed {
            return Err(CurveError::Malformed(
                "a fixed-rate bond needs a fixed-coupon static",
            ));
        }
        let currency: Currency = stat
            .currency
            .parse()
            .map_err(|_| CurveError::Malformed("a static's currency code is not a currency"))?;
        // The bond built here is the bullet: the embedded calls and puts are
        // read by the call yields, never by the flows. They are still checked,
        // so a static whose schedule no call reading could use is refused
        // where it is converted rather than where it is first read.
        // A switch to floating ends the bond read here: the bullet redeems on
        // the switch date, so the calls are checked against it, not maturity.
        let end = match &stat.switch {
            Some(switch) => {
                Self::check_switch(stat, switch)?;
                switch.date
            }
            None => stat.maturity,
        };
        let dates = stat.call_put_schedule.iter().map(|entry| entry.date);
        if stat.switch.is_some() && dates.clone().any(|date| date >= end) {
            return Err(CurveError::Malformed(
                "an embedded call or put falls on or after the bond's switch to floating",
            ));
        }
        if dates
            .clone()
            .any(|date| date <= stat.issue || date >= stat.maturity)
        {
            return Err(CurveError::Malformed(
                "an embedded call or put falls on or outside the bond's issue or maturity",
            ));
        }
        if dates.clone().zip(dates.skip(1)).any(|(a, b)| b <= a) {
            return Err(CurveError::Malformed(
                "a bond's embedded calls and puts must be in strictly ascending date order",
            ));
        }
        let mut bond = Self::bullet(
            currency,
            stat.issue,
            end,
            stat.coupon_rate,
            stat.payment_frequency,
            stat.day_count,
            stat.face_amount,
        )?;
        if stat.end_of_month {
            bond = bond.with_end_of_month(true);
        }
        // The roll the static states, else the one its calculation type
        // implies: set before any schedule is laid, so every grid rolls.
        if let Some(roll) = &stat.accrual_roll {
            let calendar = crate::statics::calendars::lookup(&roll.calendar).map_err(|_| {
                CurveError::Malformed("a static's accrual roll names no calendar helixio holds")
            })?;
            bond = bond.with_accrual_adjustment(calendar, roll.convention);
        } else if let Some((convention, center)) = stat
            .calc_method
            .and_then(|code| crate::statics::calc_methods::VendorCalcMethod::from_code(code).ok())
            .and_then(|method| method.conventions.accrual_roll)
        {
            bond = bond.with_accrual_adjustment(center.calendar(), convention);
        }
        // An explicit schedule is authoritative over the roll, as the static
        // documents. It replaces the whole grid — the notional profile and
        // the compiled leg follow the schedule, as `rebuild_grid` sets the
        // three together: left on the generated grid, a longer override
        // would index past `outstanding` on the first price and a shorter one
        // would report the generated coupons while valuation walks the stated
        // dates.
        if let Some(schedule) = &stat.schedule_override {
            // The schedule is authoritative, so a coupon date stated beside
            // it could only contradict it or say nothing.
            if stat.first_coupon.is_some() || stat.penultimate_coupon.is_some() {
                return Err(CurveError::Malformed(
                    "a static states an explicit schedule or a first or penultimate coupon \
                     date, not both",
                ));
            }
            crate::statics::schedules::Schedule::from_dates(schedule.clone()).map_err(|_| {
                CurveError::Malformed(
                    "an explicit bond schedule needs at least two strictly ascending dates",
                )
            })?;
            bond.schedule.clone_from(schedule);
            // A schedule supplied whole measures each period against itself.
            bond.irregular_first = false;
            bond.irregular_last = false;
            bond.outstanding = vec![1.0; schedule.len() - 1];
            bond.recompile();
        }
        // A day-stepped coupon chain (Turkish government bonds pay every
        // 91, 182 or 364 days): the dates step back from maturity in exact
        // steps, with issue in front of the first. An explicit schedule
        // supersedes it, as the static documents.
        let stepped = bond.step_in_days(stat)?;
        // The static's settlement lag, in business days on the currency's
        // settlement calendar: a trade settles that many days on, so every
        // quoted measure is priced at the date the market settles it.
        if stat.settlement_days > 0 {
            let calendar = bond.market_calendar();
            bond = bond.with_settlement_lag(i32::from(stat.settlement_days), calendar);
        }
        // First, then penultimate: the second keeps a first coupon the first
        // stated, and the first would discard an irregular final period. A
        // day-stepped chain has already checked its first coupon.
        if let Some(first_coupon) = stat.first_coupon.filter(|_| !stepped) {
            bond = bond.with_first_coupon(first_coupon)?;
        }
        if let Some(penultimate) = stat.penultimate_coupon {
            bond = bond.with_penultimate_coupon(penultimate)?;
        }
        if !stat.sinking.is_empty() {
            let profile = sinking_profile(&bond.schedule, &stat.sinking)?;
            bond = bond.with_amortisation(profile)?;
        }
        if !stat.coupon_steps.is_empty() {
            bond = bond.with_coupon_steps(stat.coupon_steps.clone())?;
        }
        bond.apply_calc_method(stat);
        bond.coupon_step_days = stat.coupon_step_days;
        Ok(bond)
    }

    /// Carries a static's calculation type onto the bond: the ex-div rule
    /// where the static states none, the quote method where it is not plain
    /// compounding, and the accrued basis.
    fn apply_calc_method(&mut self, stat: &crate::statics::securities::BondStatic) {
        self.ex_div = stat.ex_div.or_else(|| {
            stat.calc_method
                .and_then(|code| {
                    crate::statics::calc_methods::VendorCalcMethod::from_code(code).ok()
                })
                .and_then(|method| method.conventions.ex_div)
        });
        // The calculation type's quote method and accrued basis. Plain
        // compounding is left unstated: the bond then quotes on its default
        // basis, so a calc type that compounds changes no number.
        self.calc_method = stat.calc_method;
        if let Some(method) = stat
            .calc_method
            .and_then(|code| crate::statics::calc_methods::VendorCalcMethod::from_code(code).ok())
        {
            let conventions = method.conventions;
            self.quote_method = (conventions.quote_method != YieldQuoteMethod::Compound)
                .then_some(conventions.quote_method);
            self.accrued_day_count = conventions.accrued_day_count;
            self.accrued_decimals = conventions.accrued_decimals;
        }
    }

    /// Lays a day-stepped coupon chain on the bond where the static states
    /// one and no explicit schedule supersedes it (Turkish government bonds
    /// pay every 91, 182 or 364 days): the dates step back from maturity in
    /// exact steps, with issue in front of the first. Returns whether it did.
    fn step_in_days(
        &mut self,
        stat: &crate::statics::securities::BondStatic,
    ) -> Result<bool, CurveError> {
        let Some(step) = stat
            .coupon_step_days
            .filter(|_| stat.schedule_override.is_none())
        else {
            return Ok(false);
        };
        let schedule = day_stepped_schedule(stat, step)?;
        self.schedule.clone_from(&schedule);
        self.irregular_first = false;
        self.irregular_last = false;
        self.outstanding = vec![1.0; schedule.len() - 1];
        self.recompile();
        Ok(true)
    }

    /// A static's switch to floating, checked: strictly inside issue and
    /// maturity, onto a rate index the registry holds, and not beside a term
    /// that fixes the schedule to maturity.
    fn check_switch(
        stat: &crate::statics::securities::BondStatic,
        switch: &crate::statics::securities::FloatSwitch,
    ) -> Result<(), CurveError> {
        use crate::statics::indices::{AnyIndex, registry};
        if switch.date <= stat.issue || switch.date >= stat.maturity {
            return Err(CurveError::Malformed(
                "a bond's switch to floating falls on or outside its issue or maturity",
            ));
        }
        if stat.schedule_override.is_some() || stat.penultimate_coupon.is_some() {
            return Err(CurveError::Malformed(
                "a static states a switch to floating or an explicit schedule or penultimate \
                 coupon date, not both",
            ));
        }
        let rate_index = |code: &str| {
            matches!(
                registry::lookup(code),
                Some(AnyIndex::Overnight(_) | AnyIndex::Ibor(_))
            )
        };
        if !rate_index(&switch.index) {
            return Err(CurveError::UnknownIndex(Box::new(
                crate::curves::discount::UnknownIndexError {
                    index: switch.index.clone(),
                    known: registry::index_codes()
                        .into_iter()
                        .map(|(_, _, code)| code)
                        .filter(|code| rate_index(code))
                        .map(ToOwned::to_owned)
                        .collect(),
                },
            )));
        }
        if !switch.margin.is_finite() {
            return Err(CurveError::Malformed(
                "a bond's switch to floating has a margin that is not a number",
            ));
        }
        Ok(())
    }

    /// The bond a security's static describes, refusing by identifier: what
    /// [`from_static`](Self::from_static) builds, with every refusal naming
    /// the static's `instrument_id`, and a calc type the registry does not
    /// hold refused rather than passed over.
    ///
    /// The static's aliases are not read.
    ///
    /// # Errors
    /// [`StaticError`] naming the security: a calc type that does not
    /// resolve, or whatever [`from_static`](Self::from_static) refuses.
    pub fn from_security(
        stat: &crate::statics::securities::BondStatic,
    ) -> Result<Self, StaticError> {
        let refused = |reason| StaticError {
            instrument_id: stat.instrument_id.clone(),
            reason,
        };
        if let Some(code) = stat.calc_method {
            crate::statics::calc_methods::VendorCalcMethod::from_code(code)
                .map_err(|e| refused(StaticRefusal::CalcMethod(e)))?;
        }
        Self::from_static(stat).map_err(|e| refused(StaticRefusal::Bond(e)))
    }

    /// The static stating this bond under `instrument_id` — the inverse of
    /// [`from_static`](Self::from_static): the static it returns materialises
    /// to a bond equal to this one. A bond on a generated schedule states its
    /// issue and maturity; one whose schedule no rule regenerates states the
    /// schedule whole; one with an irregular first or final period accruing
    /// over notional regular periods states its first coupon date, its
    /// penultimate, or both.
    ///
    /// # Errors
    /// [`StaticError`] naming `instrument_id` where the bond carries a term a
    /// static cannot state: a notional profile, a payment calendar, a
    /// settlement lag, a rolled accrual, or an irregular period no first or
    /// penultimate coupon date restates.
    ///
    /// # Panics
    /// Never: a bond's schedule holds its issue and its maturity.
    pub fn to_static(
        &self,
        instrument_id: impl Into<String>,
    ) -> Result<crate::statics::securities::BondStatic, StaticError> {
        let instrument_id = instrument_id.into();
        let issue = *self.schedule.first().expect("a schedule starts at issue");
        let maturity = *self.schedule.last().expect("a schedule ends at maturity");
        let mut stat = crate::statics::securities::BondStatic::new(crate::BondStaticTerms {
            instrument_id: instrument_id.clone(),
            currency: self.currency,
            coupon_rate: self.coupon,
            coupon_type: crate::statics::securities::CouponType::Fixed,
            day_count: self.day_count,
            payment_frequency: self.frequency,
            face_amount: self.face,
            issue,
            maturity,
        })
        .with_end_of_month(self.end_of_month)
        .with_coupon_steps(self.coupon_steps.clone())
        .with_sinking(self.sinking());
        stat.ex_div = self.ex_div;
        stat.calc_method = self.calc_method;
        stat.coupon_step_days = self.coupon_step_days;
        // A roll is stated by its convention and its calendar's name, which
        // is the code `calendars::lookup` reads; `restates` checks it.
        if let Some(lag) = self
            .accrual_adjustment
            .as_ref()
            .and_then(|adjustment| adjustment.rule.lag.as_ref())
        {
            stat.accrual_roll = Some(crate::statics::securities::AccrualRoll::new(
                lag.convention,
                lag.calendar.name(),
            ));
        }
        // A business-day settlement lag is the static's settlement days, on
        // the currency's calendar; `restates` below checks the calendar.
        if let Some(lag) = &self.settlement_lag.lag
            && lag.unit == crate::statics::conventions::DayType::Business
            && let Ok(days) = u16::try_from(lag.offset)
        {
            stat.settlement_days = days;
        }
        let restates = |stat: &crate::statics::securities::BondStatic| matches!(Self::from_static(stat), Ok(ref built) if built == self);
        if restates(&stat) {
            return Ok(stat);
        }
        let stated = stat.clone().with_schedule(self.schedule.clone());
        if restates(&stated) {
            return Ok(stated);
        }
        // An irregular period accruing over notional regular periods: no
        // schedule states it, the date its grid is anchored on does. Tried
        // last, so a bond a simpler form restates is stated in that form.
        if self.schedule.len() > 2 {
            let first = self.schedule[1];
            let penultimate = self.schedule[self.schedule.len() - 2];
            for candidate in [
                stat.clone().with_first_coupon(first),
                stat.clone().with_penultimate_coupon(penultimate),
                stat.with_first_coupon(first)
                    .with_penultimate_coupon(penultimate),
            ] {
                if restates(&candidate) {
                    return Ok(candidate);
                }
            }
        }
        Err(StaticError {
            instrument_id,
            reason: StaticRefusal::NotStatable,
        })
    }

    /// This bond with its first coupon paid on `first_coupon`: the schedule
    /// regenerated backwards from maturity to it, issue in front — a **long**
    /// first period where `first_coupon` is more than a period after issue (a
    /// gilt or Bund issued weeks before a coupon date and first paying a period
    /// later), a short one otherwise. Under ACT/ACT ICMA the period accrues
    /// over the notional regular periods ending on `first_coupon`.
    ///
    /// A bond odd at both ends states its penultimate coupon first
    /// ([`with_penultimate_coupon`](Self::with_penultimate_coupon)) and its
    /// first coupon second: the cycle is then counted from the penultimate
    /// date, and the last period stays as stated.
    ///
    /// Resets the notional profile to a bullet's, so it precedes
    /// [`with_amortisation`](Self::with_amortisation).
    ///
    /// # Errors
    /// [`CurveError::Malformed`] unless `first_coupon` lies strictly between
    /// issue and maturity on the coupon grid — the maturity's, or the
    /// penultimate coupon's where one was stated off it.
    pub fn with_first_coupon(mut self, first_coupon: Date) -> Result<Self, CurveError> {
        // The unadjusted ends: a rolled grid regenerates from what it was
        // rolled from, never from dates that have already moved.
        let ends = self.unadjusted();
        let (issue, maturity) = (ends[0], ends[ends.len() - 1]);
        let Some(months) = self.months_per_period() else {
            return Err(CurveError::Malformed(
                "a coupon frequency must divide the year into whole months",
            ));
        };
        if first_coupon <= issue || first_coupon >= maturity {
            return Err(CurveError::Malformed(
                "a first coupon date must fall strictly between issue and maturity",
            ));
        }
        // Where a penultimate coupon was stated off the maturity's grid, the
        // cycle is the one counted from it, and the last period stays as it
        // was stated: a bond may be odd at both ends.
        let (anchor, promote, off_grid) = if self.irregular_last {
            (
                ends[ends.len() - 2],
                false,
                "a first coupon date must lie on the penultimate coupon's grid",
            )
        } else {
            (
                maturity,
                promotes_to_month_end(maturity, self.end_of_month),
                "a first coupon date must lie on the maturity's coupon grid",
            )
        };
        let mut boundaries = vec![maturity];
        if anchor != maturity {
            boundaries.push(anchor);
        }
        if first_coupon > anchor {
            return Err(CurveError::Malformed(off_grid));
        }
        let mut k = 0;
        let mut date = anchor;
        while date != first_coupon {
            k += 1;
            date = grid_back(anchor, months, k, promote);
            if date < first_coupon {
                return Err(CurveError::Malformed(off_grid));
            }
            boundaries.push(date);
        }
        boundaries.push(issue);
        boundaries.reverse();
        // Regular when the issue date is the grid date before the first
        // coupon, counted from the anchor as the grid itself is.
        self.irregular_first = grid_back(anchor, months, k + 1, promote) != issue;
        let boundaries = self.rolled(boundaries);
        self.outstanding = vec![1.0; boundaries.len() - 1];
        self.schedule = boundaries;
        self.recompile();
        Ok(self)
    }

    /// This bond with its last regular coupon paid on `penultimate`: the
    /// coupon grid anchored there — run back to issue, or to the first coupon
    /// where [`with_first_coupon`](Self::with_first_coupon) stated one — and
    /// the final period from it to maturity, **short** or **long** as the
    /// maturity falls (FpML's `lastRegularPeriodEndDate`). Under ACT/ACT ICMA the final period
    /// accrues over the notional regular periods counted forward from
    /// `penultimate`; under any other day count, the day count over it.
    ///
    /// Resets the notional profile to a bullet's, so it precedes
    /// [`with_amortisation`](Self::with_amortisation).
    ///
    /// # Errors
    /// [`CurveError::Malformed`] unless `penultimate` lies strictly between
    /// issue and maturity.
    pub fn with_penultimate_coupon(mut self, penultimate: Date) -> Result<Self, CurveError> {
        // The unadjusted ends: a rolled grid regenerates from what it was
        // rolled from, never from dates that have already moved.
        let ends = self.unadjusted();
        let (issue, maturity) = (ends[0], ends[ends.len() - 1]);
        let Some(months) = self.months_per_period() else {
            return Err(CurveError::Malformed(
                "a coupon frequency must divide the year into whole months",
            ));
        };
        if penultimate <= issue || penultimate >= maturity {
            return Err(CurveError::Malformed(
                "a penultimate coupon date must fall strictly between issue and maturity",
            ));
        }
        // A first coupon stated on this grid is kept — a long one would
        // otherwise be split by a grid date between it and issue; the stub a
        // maturity-anchored grid generated, off this grid, is not.
        // A penultimate date the maturity's own grid already has states no new
        // cycle: the grid stays anchored on the maturity. Stepping back from
        // the stated date instead would start from a date a short month has
        // clamped, and move a cycle on the 29th to the 31st onto the 28th.
        let promote = promotes_to_month_end(maturity, self.end_of_month);
        let aligned = grid_back(maturity, months, 1, promote) == penultimate;
        let back = |k: i32| {
            if aligned {
                grid_back(maturity, months, k + 1, promote)
            } else {
                grid_back(penultimate, months, k, false)
            }
        };
        let on_grid = |date: Date| {
            // Bounded: a century of monthly periods covers any bond.
            (1..=1200)
                .map(back)
                .take_while(|d| *d >= date)
                .any(|d| d == date)
        };
        let first_coupon =
            (self.irregular_first && self.schedule[1] < penultimate && on_grid(self.schedule[1]))
                .then(|| self.schedule[1]);
        let floor = first_coupon.unwrap_or(issue);
        let mut boundaries = vec![maturity, penultimate];
        let mut k = 1;
        let floor_on_grid = loop {
            let date = back(k);
            if date <= floor {
                break date == floor;
            }
            boundaries.push(date);
            k += 1;
        };
        if let Some(first) = first_coupon {
            boundaries.push(first);
        }
        boundaries.push(issue);
        boundaries.reverse();
        boundaries.dedup();
        // Regular when the issue date is itself a date of the grid; a first
        // coupon kept from before was stated because it is not.
        self.irregular_first = first_coupon.is_some() || !floor_on_grid;
        self.irregular_last = !aligned && shift_months(penultimate, months) != maturity;
        let boundaries = self.rolled(boundaries);
        self.outstanding = vec![1.0; boundaries.len() - 1];
        self.schedule = boundaries;
        self.recompile();
        Ok(self)
    }

    /// Whether the last period accrues by the ICMA split.
    fn splits_last_period(&self) -> bool {
        self.irregular_last
            && self.day_count == DayCountFraction::ActActIcma
            && self.schedule.len() >= 3
            && self.months_per_period().is_some()
    }

    /// The ACT/ACT ICMA fraction of `[from, to]` in the last period: each part
    /// over the notional regular period it falls in, those periods counted
    /// forward from the penultimate coupon date — one for a short final
    /// period, two for a long one.
    fn last_period_fraction(&self, from: Date, to: Date) -> f64 {
        let Some(months) = self.months_per_period() else {
            return self.day_count.year_fraction(from, to);
        };
        let start = self.schedule[self.schedule.len() - 2];
        let per_year = self.frequency.periods_per_year();
        let days = |a: Date, b: Date| f64::from((b - a).get_days());
        let mut total = 0.0;
        let mut k = 0;
        loop {
            let lo = shift_months(start, months * k);
            let hi = shift_months(start, months * (k + 1));
            let (a, b) = (from.max(lo), to.min(hi));
            if b > a {
                total += days(a, b) / (per_year * days(lo, hi));
            }
            if hi >= to {
                break;
            }
            k += 1;
        }
        total
    }

    /// Months in one regular period, where the frequency divides the year.
    fn months_per_period(&self) -> Option<i32> {
        let m = 12.0 / self.frequency.periods_per_year();
        #[allow(clippy::cast_possible_truncation)]
        let whole = m.round() as i32;
        ((1..=12).contains(&whole) && (m - f64::from(whole)).abs() < 1e-9).then_some(whole)
    }

    /// Whether the first period accrues by the ICMA split.
    fn splits_first_period(&self) -> bool {
        self.irregular_first
            && self.day_count == DayCountFraction::ActActIcma
            && self.schedule.len() >= 2
            && self.months_per_period().is_some()
    }

    /// The ACT/ACT ICMA fraction of `[from, to]` in the first period: each
    /// part over the notional regular period it falls in, those periods
    /// counted back from the first coupon date — one of them for a short
    /// stub, two for a long first coupon.
    fn first_period_fraction(&self, from: Date, to: Date) -> f64 {
        let Some(months) = self.months_per_period() else {
            return self.day_count.year_fraction(from, to);
        };
        let end = self.schedule[1];
        let floor = from.min(self.schedule[0]);
        let per_year = self.frequency.periods_per_year();
        let days = |a: Date, b: Date| f64::from((b - a).get_days());
        let mut total = 0.0;
        let mut k = 1;
        loop {
            let hi = shift_months(end, -months * (k - 1));
            let lo = shift_months(end, -months * k);
            let (a, b) = (from.max(lo), to.min(hi));
            if b > a {
                total += days(a, b) / (per_year * days(lo, hi));
            }
            if lo <= floor {
                break;
            }
            k += 1;
        }
        total
    }

    /// The issue date.
    #[must_use]
    pub fn issue(&self) -> Date {
        self.schedule[0]
    }

    /// The maturity date.
    #[must_use]
    pub fn maturity(&self) -> Date {
        self.schedule[self.schedule.len() - 1]
    }

    /// The index of the period containing `settlement`, and the ICMA time
    /// fraction from `settlement` to the end of it.
    ///
    /// `None` once settlement is at or past maturity, where there is no
    /// containing period.
    fn icma_anchor(&self, settlement: Date) -> Option<(usize, f64)> {
        let i = if settlement < self.schedule[0] {
            0
        } else {
            let hi = self.schedule.partition_point(|&d| d <= settlement);
            if hi >= self.schedule.len() {
                return None;
            }
            hi - 1
        };
        let next = self.schedule[i + 1];
        if i == 0 && self.splits_first_period() {
            return Some((0, self.first_period_fraction(settlement, next)));
        }
        if i + 2 == self.schedule.len() && self.splits_last_period() {
            return Some((
                i,
                self.last_period_fraction(settlement.max(self.schedule[i]), next),
            ));
        }
        let stub = self.day_count.year_fraction_with_context(
            settlement,
            next,
            self.period_context(self.schedule[i], next),
        );
        Some((i, stub))
    }

    /// The flows after `settlement` as `(time, amount)` pairs, with the time axis
    /// measured on `day_count` rather than on the bond's own accrual basis —
    /// the yield basis's day count, where it names one.
    ///
    /// A named day count measures every flow's time directly, so the
    /// ACT/ACT.ICMA anchor scheme is not used: the anchor is a reading of the
    /// bond's own convention, and a caller who names another is asking for
    /// that one. The amounts are untouched — a day count changes when a flow
    /// is discounted from, never what it pays.
    ///
    /// # Panics
    /// If the schedule holds more periods than fit a `u32`, which no bond does.
    #[must_use]
    pub fn timed_flows_per_100(
        &self,
        settlement: Date,
        day_count: Option<DayCountFraction>,
    ) -> Vec<(f64, f64)> {
        let measure = day_count.unwrap_or(self.day_count);
        let icma = day_count.is_none() && self.day_count == DayCountFraction::ActActIcma;
        let anchor = if icma {
            self.icma_anchor(settlement)
        } else {
            None
        };
        let per_year = self.frequency.periods_per_year();
        let forgone = self.forgone_coupon_date(settlement);
        let stepwise = anchor.is_none() && !measure.splits_additively();
        // The stepwise axis: the time so far and the date it reaches.
        let (mut elapsed, mut last) = (0.0, settlement);
        let mut flows = Vec::with_capacity(self.schedule.len());
        for (idx, date) in self.schedule.iter().enumerate().skip(1) {
            let pay = self.payment_date(*date);
            if pay <= settlement {
                continue;
            }
            let start = self.schedule[idx - 1];
            let t = match (anchor, self.coupon_step_days.filter(|_| icma)) {
                // A day-stepped bond counts periods of its step in days.
                (_, Some(step)) => {
                    f64::from((*date - settlement).get_days()) / f64::from(step) / per_year
                }
                (anchor, None) => match anchor {
                    // The anchor counts the bond's own periods, and a rolled
                    // payment stays inside the period it was earned in, so the
                    // count is unchanged.
                    Some((i, stub)) => {
                        let whole = u32::try_from(idx - i - 1).expect("a bond has few periods");
                        if whole > 0 && idx + 1 == self.schedule.len() && self.splits_last_period()
                        {
                            // An irregular final period counts its notional
                            // periods, not one: a long last period is more than
                            // a period away, as its accrual is.
                            stub + f64::from(whole - 1) / per_year
                                + self.last_period_fraction(start, *date)
                        } else {
                            stub + f64::from(whole) / per_year
                        }
                    }
                    None if stepwise => {
                        elapsed += self.step_time(measure, start, *date, last, pay);
                        last = pay;
                        elapsed
                    }
                    None => measure.year_fraction(settlement, pay),
                },
            };
            // Each period pays its own accrual, not a flat `rate/frequency`:
            // a short first stub prorates, and the amount paid is exactly
            // what `accrued` converges to at the period's end —
            // which is what keeps the clean price continuous across a
            // coupon date. Under ACT/ACT.ICMA a regular period's accrual is
            // exactly `1/frequency`, so regular coupons are unchanged.
            // A forgone coupon drops; the redemption on its date survives.
            let coupon = if Some(*date) == forgone {
                0.0
            } else {
                100.0
                    * self.rate_in(idx - 1)
                    * self.period_accrual(start, *date)
                    * self.outstanding[idx - 1]
            };
            flows.push((t, coupon + self.principal_per_100(idx - 1)));
        }
        flows
    }

    /// The yield time from `last` to `to` on `measure`, inside the accrual
    /// period `[start, end]` — one step of a stepwise yield-time axis.
    ///
    /// From the period's start it is the fraction `start → to`. From a date
    /// inside the period — a settlement, or a payment rolled past the start —
    /// it is the period's fraction less the part already run,
    /// `f(start, to) − f(start, last)`: the whole coupon period's time less
    /// the accrued part, so a settlement on the 31st is measured as the
    /// accrual measures it. From before the start (a settlement before the
    /// issue) it is `f(last, start) + f(start, to)`.
    ///
    /// Only `30U/360` is told the period's schedule context, as everywhere on
    /// the yield axis.
    fn step_time(
        &self,
        measure: DayCountFraction,
        start: Date,
        end: Date,
        last: Date,
        to: Date,
    ) -> f64 {
        let fraction = |a: Date, b: Date| {
            if measure.reads_end_of_month() {
                measure.year_fraction_with_context(a, b, self.period_context(start, end))
            } else {
                measure.year_fraction(a, b)
            }
        };
        match last.cmp(&start) {
            std::cmp::Ordering::Equal => fraction(start, to),
            std::cmp::Ordering::Greater => fraction(start, to) - fraction(start, last),
            std::cmp::Ordering::Less => fraction(last, start) + fraction(start, to),
        }
    }

    /// The yield time from `settlement` to an arbitrary `date` on the axis
    /// [`timed_flows_per_100`](Self::timed_flows_per_100) builds: a
    /// redemption date (a call) that need not be a coupon date.
    ///
    /// Stepwise where the measure does not split additively; otherwise the
    /// measure from settlement directly.
    pub(crate) fn yield_time_to(
        &self,
        settlement: Date,
        date: Date,
        day_count: Option<DayCountFraction>,
    ) -> f64 {
        let measure = day_count.unwrap_or(self.day_count);
        // On the bond's own ACT/ACT.ICMA axis the coupons are timed by
        // counting periods from the settlement's anchor, so a date between
        // two coupons is timed on the same count: the time to the end of its
        // period, less the ICMA fraction from it to that end. A context-free
        // year fraction measured from settlement disagrees with that axis,
        // and a call one day before maturity would then yield more than the
        // maturity itself.
        if day_count.is_none()
            && self.day_count == DayCountFraction::ActActIcma
            && let Some((first, stub)) = self.icma_anchor(settlement)
        {
            let per_year = self.frequency.periods_per_year();
            let periods = |end_index: usize| {
                let whole = u32::try_from(end_index - first - 1).expect("a bond has few periods");
                stub + f64::from(whole) / per_year
            };
            return match self.icma_anchor(date) {
                Some((period, to_end)) if period >= first => periods(period + 1) - to_end,
                Some(_) => 0.0,
                None => periods(self.schedule.len() - 1),
            };
        }
        if measure.splits_additively() || measure == DayCountFraction::ActActIcma {
            return measure.year_fraction(settlement, date);
        }
        let (mut elapsed, mut last) = (0.0, settlement);
        for idx in 1..self.schedule.len() {
            let (start, end) = (self.schedule[idx - 1], self.schedule[idx]);
            let pay = self.payment_date(end);
            if pay <= settlement {
                continue;
            }
            if date <= pay {
                return elapsed + self.step_time(measure, start, end, last, date);
            }
            elapsed += self.step_time(measure, start, end, last, pay);
            last = pay;
        }
        elapsed + measure.year_fraction(last, date)
    }

    /// The accrual fraction of the period `[start, end]`, under the same
    /// contextual day-count call [`accrued`](Self::accrued)
    /// uses — so the coupon paid at `end` is exactly the amount accrued
    /// converges to as settlement approaches it, stub periods included.
    pub(crate) fn period_accrual(&self, start: Date, end: Date) -> f64 {
        if self.splits_first_period() && start == self.schedule[0] && end == self.schedule[1] {
            return self.first_period_fraction(start, end);
        }
        let n = self.schedule.len();
        if self.splits_last_period() && start == self.schedule[n - 2] && end == self.schedule[n - 1]
        {
            return self.last_period_fraction(start, end);
        }
        self.day_count
            .year_fraction_with_context(start, end, self.period_context(start, end))
    }

    /// The schedule context of the period `[start, end]`: its end, the
    /// frequency, the maturity, whether the grid rolls on the month end (the
    /// flag set and the maturity a month end — the SIFMA "end-of-month
    /// security" `30U/360` reads), and the period's own length as the ICMA
    /// reference.
    fn period_context(&self, start: Date, end: Date) -> PeriodContext {
        PeriodContext::Scheduled {
            period_end: end,
            frequency: self.frequency,
            schedule_end: self.maturity(),
            end_of_month: promotes_to_month_end(self.maturity(), self.end_of_month),
            reference_days: u16::try_from((end - start).get_days()).ok(),
        }
    }

    /// Accrued interest per 100 face at `settlement`.
    #[must_use]
    pub fn accrued(&self, settlement: Date) -> f64 {
        let accrued = self.accrued_unrounded(settlement);
        match self.accrued_decimals {
            Some(places) => {
                let scale = 10f64.powi(i32::from(places));
                (accrued * scale).round() / scale
            }
            None => accrued,
        }
    }

    /// The coupon accrued per 100 at `settlement`, before any rounding the
    /// bond's calculation type publishes it with.
    fn accrued_unrounded(&self, settlement: Date) -> f64 {
        if settlement <= self.schedule[0] || settlement >= self.maturity() {
            return 0.0;
        }
        let hi = self.schedule.partition_point(|&d| d <= settlement);
        let (start, end) = (self.schedule[hi - 1], self.schedule[hi]);
        // A calculation type accruing on its own basis (SAGB, Canadian:
        // ACT/365; JGB: NL/365) counts the days since the period started on
        // it, whatever the period's length; the coupon itself stays on the
        // coupon basis. Ex-div, the buyer owes the days still to run.
        if let Some(basis) = self.accrued_day_count {
            let elapsed = if self.forgone_coupon_date(settlement).is_some()
                || self.payment_date(end) <= settlement
            {
                -basis.year_fraction(settlement, end)
            } else {
                basis.year_fraction(start, settlement)
            };
            return 100.0 * self.rate_in(hi - 1) * elapsed * self.outstanding[hi - 1];
        }
        let elapsed = if hi == 1 && self.splits_first_period() {
            self.first_period_fraction(start, settlement)
        } else if hi + 1 == self.schedule.len() && self.splits_last_period() {
            self.last_period_fraction(start, settlement)
        } else {
            self.day_count.year_fraction_with_context(
                start,
                settlement,
                self.period_context(start, end),
            )
        };
        // Ex-div: the buyer owes the seller the remainder of the coupon — the
        // fraction accrued net of one full period, which is negative. A coupon
        // already paid — its date rolled back before the period's end — is
        // the same: the dirty price no longer holds it.
        let elapsed = if self.forgone_coupon_date(settlement).is_some()
            || self.payment_date(end) <= settlement
        {
            elapsed - self.period_accrual(start, end)
        } else {
            elapsed
        };
        100.0 * self.rate_in(hi - 1) * elapsed * self.outstanding[hi - 1]
    }
}

/// Whether a grid anchored on `maturity` promotes its boundaries to the
/// calendar month end: the flag is set and the maturity is the last day of its
/// month. Evaluated once, from the maturity, never from an interior date.
fn promotes_to_month_end(maturity: Date, end_of_month: bool) -> bool {
    end_of_month && crate::statics::calendars::last_day_of_month(maturity) == maturity
}

/// The grid date `k` periods of `months` before `anchor`: the clamped month
/// shift, promoted to the calendar last day of its month when the grid
/// promotes. `k = 1` from any boundary steps one period back on the grid.
fn grid_back(anchor: Date, months: i32, k: i32, promote: bool) -> Date {
    let date = shift_months(anchor, -months * k);
    if promote {
        crate::statics::calendars::last_day_of_month(date)
    } else {
        date
    }
}

/// Advance `date` by `months`, clamping into a short month.
///
/// # Panics
/// If the shifted date falls outside the range a `Date` can hold.
fn shift_months(date: Date, months: i32) -> Date {
    date + jiff::Span::new().months(months)
}

// --- callable bonds -----------------------------------------------------------

/// The redemption price of one call entry. Passive contract data, like every
/// other term a trade holds.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CallPrice {
    /// A fixed clean price per 100 of the face alive on the call date: the
    /// holder also receives accrued. On an amortiser (a sinking fund) the call
    /// retires the outstanding face at this price; restate a price quoted per
    /// 100 of the original face with `per_current_face` first.
    Clean(f64),
    /// A fixed dirty price per 100 of the face alive on the call date: accrued
    /// is inside the number.
    Dirty(f64),
    /// A make-whole redemption: benchmark plus a spread, in basis points.
    ///
    /// **Data only in this version** — bookable, serialized and reported, but
    /// non-exercisable on the lattice: the pricer treats a make-whole date as
    /// non-callable rather than guessing a curve-dependent redemption.
    MakeWhole {
        /// The spread over the benchmark, in basis points.
        spread_bp: f64,
    },
}

impl CallPrice {
    /// Whether this entry is the make-whole variant.
    #[must_use]
    pub fn is_make_whole(&self) -> bool {
        matches!(self, CallPrice::MakeWhole { .. })
    }
}

pub use crate::statics::securities::CallKind;

/// One exercise right: a date, a price, and whose option it is.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Callability {
    /// The exercise date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// The redemption price.
    pub price: CallPrice,
    /// Whose option it is.
    pub kind: CallKind,
}

impl Callability {
    /// An issuer call at a fixed clean price.
    #[must_use]
    pub fn call(date: Date, clean: f64) -> Self {
        Callability {
            date,
            price: CallPrice::Clean(clean),
            kind: CallKind::Call,
        }
    }

    /// A holder put at a fixed clean price.
    #[must_use]
    pub fn put(date: Date, clean: f64) -> Self {
        Callability {
            date,
            price: CallPrice::Clean(clean),
            kind: CallKind::Put,
        }
    }
}

/// A callable (or puttable) bond: a bullet host plus a schedule of exercise
/// rights. Every field is passive contract data; an **empty** schedule is the
/// bullet bond, and prices identically to it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CallableBond {
    /// The bullet host.
    pub bond: FixedRateBond,
    /// The exercise schedule, possibly empty.
    pub schedule: Vec<Callability>,
    /// The discounting key the bond is priced under.
    pub collateral: crate::market::context::CollateralSpec,
    /// The issuer, when the bond is valued risky: every promised flow is
    /// weighted by the entity's survival and a recovery-of-face leg is added.
    /// Credit belongs on the bullet — a tagged bond with an exercisable
    /// schedule is refused rather than priced on the lattice.
    pub issuer: Option<CreditCurveId>,
    /// A security-spread key composed onto the discounting, independent of
    /// (and stacking with) the survival weighting.
    pub security_spread: Option<String>,
    /// Whether each right runs continuously from its date to the next
    /// entry's: see [`with_american_exercise`](Self::with_american_exercise).
    pub american: bool,
}

impl crate::instruments::Product for CallableBond {
    fn currency(&self) -> crate::statics::money::Currency {
        self.bond.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        Some(vec![&self.bond.coupons])
    }

    fn model_nodes(&self, as_of: jiff::civil::Date) -> usize {
        if self.has_exercisable(as_of) {
            crate::instruments::lattice_nodes(as_of, self.bond.maturity())
        } else {
            0
        }
    }
}

impl CallableBond {
    /// A callable bond discounted on its own currency's cash collateral.
    #[must_use]
    pub fn new(bond: FixedRateBond, schedule: Vec<Callability>) -> Self {
        let collateral = crate::market::context::CollateralSpec::Currency(bond.currency);
        CallableBond {
            bond,
            schedule,
            collateral,
            issuer: None,
            security_spread: None,
            american: false,
        }
    }

    /// This bond exercising American: each entry's right runs from its date
    /// up to the slice before the next entry's, exercisable on every lattice
    /// slice at the entry's price plus that day's accrued when the price is
    /// clean, and the last entry on its date alone. The default exercises on the dates alone.
    #[must_use]
    pub fn with_american_exercise(mut self) -> Self {
        self.american = true;
        self
    }

    /// States the exercise style: `Bermudan` (the default) exercises on the
    /// scheduled dates alone, `American` as
    /// [`with_american_exercise`](Self::with_american_exercise).
    ///
    /// # Errors
    /// [`UnsupportedExercise`](crate::statics::listed_future::UnsupportedExercise)
    /// for `European`: a call schedule is a set of dates, not one expiry.
    pub fn with_exercise(
        mut self,
        style: crate::statics::listed_future::ExerciseStyle,
    ) -> Result<Self, crate::statics::listed_future::UnsupportedExercise> {
        use crate::statics::listed_future::ExerciseStyle;
        let style = style.supported_by(
            "a callable bond",
            &[ExerciseStyle::Bermudan, ExerciseStyle::American],
        )?;
        self.american = style == ExerciseStyle::American;
        Ok(self)
    }

    /// Tags the bond to `issuer`'s credit.
    #[must_use]
    pub fn issued_by(mut self, issuer: CreditCurveId) -> Self {
        self.issuer = Some(issuer);
        self
    }

    /// Composes the security spread under `key` onto the discounting.
    #[must_use]
    pub fn spread_by(mut self, key: impl Into<String>) -> Self {
        self.security_spread = Some(key.into());
        self
    }
}

/// The recovery-integration step in days: a quarter, accurate to well under
/// a basis point for bond-like hazard levels.
pub const RECOVERY_GRID_DAYS: i64 = 91;

/// The survival-weighted value of `flows` plus a recovery-of-face leg.
///
/// Each promised flow pays only if the issuer survives to its date:
/// `Σ amount·DF(t)·S(t)`. Default pays `recovery · face_at(mid)` — recovery on
/// the face alive at the midpoint of the interval it falls in, which an
/// amortiser pays down — over [`RECOVERY_GRID_DAYS`]-day intervals from
/// `default_from` to `maturity`: `Σ_j R·F(t̄_j)·DF(t̄_j)·(S(t_{j−1}) − S(t_j))`.
/// Every term is in the mode, so the value carries discount, spread, hazard
/// and recovery sensitivities on their own axes. The recovery leg is walked
/// even at a zero recovery, whose value it leaves untouched, so the recovery
/// sensitivity there is not dropped.
///
/// # Errors
/// Whatever the curves report.
pub fn risky_value<R: Scalar, D, S>(
    flows: &[(Date, R)],
    face_at: impl Fn(Date) -> f64,
    maturity: Date,
    disc: &D,
    survival: &S,
    recovery: R,
    default_from: Date,
) -> Result<R, CurveError>
where
    D: crate::curves::discount::YieldCurve<R>,
    S: crate::curves::survival::SurvivalProbability<R>,
{
    risky_value_over(
        flows,
        |date| R::from(face_at(date)),
        std::iter::successors(Some(default_from), |&prev| {
            (prev < maturity)
                .then(|| (prev + jiff::Span::new().days(RECOVERY_GRID_DAYS)).min(maturity))
        }),
        disc,
        survival,
        recovery,
        DefaultPaymentTime::AtDefault,
        &|date| date,
    )
}

/// [`risky_value`] with the default intervals stated: recovery is walked over
/// consecutive `boundaries`, each interval `[t₀, t₁]` paying
/// `R·F(t̄)·(S(t₀) − S(t₁))` on the face alive at its midpoint `t̄` (whole
/// days, rounded down) — in the mode, so a projected amount can stand for
/// the face — discounted as `timing` says: from `t̄` itself
/// ([`AtDefault`](DefaultPaymentTime::AtDefault)), from `pays_on(t₁)` — the
/// scheduled payment date for a default in the interval
/// ([`AtPeriodEnd`](DefaultPaymentTime::AtPeriodEnd)) — or from `pays_on` of
/// the last boundary ([`AtMaturity`](DefaultPaymentTime::AtMaturity)). The
/// bond walks a [`RECOVERY_GRID_DAYS`]-day grid at default; a structured note
/// walks its coupon periods at default;
/// a credit-linked swap walks the curves' node grid under its own timing.
///
/// # Errors
/// Whatever the curves report.
#[allow(
    clippy::too_many_arguments,
    reason = "the one risky walk every credit-tagged product shares: its inputs are the \
              product's own, stated rather than bundled"
)]
pub(crate) fn risky_value_over<R: Scalar, D, S>(
    flows: &[(Date, R)],
    face_at: impl Fn(Date) -> R,
    boundaries: impl IntoIterator<Item = Date>,
    disc: &D,
    survival: &S,
    recovery: R,
    timing: DefaultPaymentTime,
    pays_on: &dyn Fn(Date) -> Date,
) -> Result<R, CurveError>
where
    D: crate::curves::discount::YieldCurve<R>,
    S: crate::curves::survival::SurvivalProbability<R>,
{
    let mut total = R::additive_identity();
    for (date, amount) in flows {
        total = total + *amount * disc.discount(*date)? * survival.survival_probability(*date)?;
    }
    let points: Vec<Date> = boundaries.into_iter().collect();
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
        return Ok(total);
    };
    let mut prev = first;
    let mut s_prev = survival.survival_probability(prev)?;
    for &next in &points[1..] {
        let mid = prev + jiff::Span::new().days((next - prev).get_days() / 2);
        let s_next = survival.survival_probability(next)?;
        let pays = match timing {
            DefaultPaymentTime::AtDefault => mid,
            DefaultPaymentTime::AtPeriodEnd => pays_on(next),
            DefaultPaymentTime::AtMaturity => pays_on(last),
        };
        total = total + (s_prev - s_next) * disc.discount(pays)? * (recovery * face_at(mid));
        prev = next;
        s_prev = s_next;
    }
    Ok(total)
}

// --- floating-rate note ----------------------------------------------------------

/// A floating-rate note: coupons projecting an index, plus the face at
/// maturity.
///
/// Swap-shaped — the coupons project off a projection curve and discount on
/// a separate one — so it prices at par plus its margin's annuity, and a
/// parallel shift moves its cashflows and its discounting together. Each
/// coupon carries its own fixing date, the accrual start taken back the
/// index's lag on the index calendar: a period already reset reads the
/// fixing store, and a withheld reset fails loud naming the index and date.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FloatingRateNote {
    /// The index the coupons reset against, by registry code.
    pub index: String,
    /// The note's currency.
    pub currency: Currency,
    /// The discounting key.
    pub collateral: crate::market::context::CollateralSpec,
    /// The quoted margin over the index, as a decimal.
    pub quoted_margin: f64,
    /// Gearing on the index.
    pub gearing: f64,
    /// The face amount, paid at maturity.
    pub face: f64,
    /// The issue date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub issue: Date,
    /// The maturity date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// The accrual day count (the index's).
    pub day_count: DayCountFraction,
    /// The compiled coupons, receive-oriented on `face`.
    pub coupons: crate::cashflows::legs::Leg,
    /// The issuer, when the note is valued risky.
    pub issuer: Option<CreditCurveId>,
    /// A security-spread key composed onto the discounting.
    pub security_spread: Option<String>,
    /// The fraction of the original face outstanding in each coupon period,
    /// one entry per period — all ones for a bullet. The compiled leg carries
    /// the profile: each coupon accrues on its period's fraction, the drop
    /// between two periods is a redemption coupon at the boundary, and the
    /// last fraction is the redemption at maturity. Per-100 readings stay
    /// per 100 of the **original** face, as the fixed-rate bond's do.
    pub outstanding: Vec<f64>,
    /// The index tenor in years — the axis a cap vol surface is read on.
    pub tenor_years: f64,
    /// The rate the coupons are capped at, on the coupon's own rate
    /// (`gearing · fixing + margin`), when the note is capped.
    pub cap: Option<f64>,
    /// The rate the coupons are floored at, likewise, when floored.
    pub floor: Option<f64>,
    /// The caplet strip a cap is worth: the note's own term-index coupons on
    /// the bare fixing, at the effective strike `(cap − margin) / gearing`
    /// and `gearing` times the face alive — rebuilt whenever the coupons are.
    pub cap_strip: Option<super::cap_floor::InterestRateCapFloor>,
    /// The floorlet strip a floor is worth, likewise.
    pub floor_strip: Option<super::cap_floor::InterestRateCapFloor>,
}

impl crate::instruments::Product for FloatingRateNote {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // The note's compiled coupon leg.
        Some(vec![&self.coupons])
    }
}

/// Why a floating-rate note could not be built from its terms.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FloatingRateNoteError {
    /// The index states a currency code that is not a currency.
    Currency {
        /// The index's code.
        index: String,
        /// The currency code it carries.
        code: String,
    },
    /// The dates give no coupon schedule: maturity not after issue.
    Schedule {
        /// The issue date given.
        issue: Date,
        /// The maturity given.
        maturity: Date,
        /// Why the schedule refused.
        error: crate::statics::schedules::ScheduleError,
    },
}

impl std::fmt::Display for FloatingRateNoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Currency { index, code } => write!(
                f,
                "the index {index} states the currency {code:?}, which is not a currency code"
            ),
            Self::Schedule {
                issue,
                maturity,
                error,
            } => write!(
                f,
                "a floating-rate note from {issue} to {maturity} has no coupon schedule: {error}"
            ),
        }
    }
}

impl std::error::Error for FloatingRateNoteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Schedule { error, .. } => Some(error),
            Self::Currency { .. } => None,
        }
    }
}

impl FloatingRateNote {
    /// Caps every coupon's rate at `cap`. The option is priced on the index's
    /// own fixing — `max(g·F + s − K, 0) = g · max(F − (K − s)/g, 0)` — so the
    /// strip is struck at the effective strike and scaled by the gearing,
    /// which is how a geared coupon is capped.
    #[must_use]
    pub fn with_cap(mut self, cap: f64) -> Self {
        self.cap = Some(cap);
        self.rebuild_strips();
        self
    }

    /// Floors every coupon's rate at `floor`, as [`with_cap`](Self::with_cap)
    /// caps it.
    #[must_use]
    pub fn with_floor(mut self, floor: f64) -> Self {
        self.floor = Some(floor);
        self.rebuild_strips();
        self
    }

    /// The strips a cap and a floor are worth, from the coupons as they now
    /// stand. A non-positive gearing has no caplet form and leaves no strip,
    /// which the pricer refuses by name.
    fn rebuild_strips(&mut self) {
        use super::cap_floor::{CapFloorKind, InterestRateCapFloor};
        use crate::cashflows::coupons::AnyCoupon;
        let strip = |rate: Option<f64>, kind: CapFloorKind| -> Option<InterestRateCapFloor> {
            let rate = rate?;
            if self.gearing <= 0.0 {
                return None;
            }
            let bare: Vec<AnyCoupon> = self
                .coupons
                .coupons()
                .iter()
                .filter_map(|c| match c {
                    AnyCoupon::Ibor(i) => {
                        let mut i = i.clone();
                        i.notional *= self.gearing;
                        i.gearing = 1.0;
                        i.spread = 0.0;
                        Some(AnyCoupon::Ibor(i))
                    }
                    _ => None,
                })
                .collect();
            InterestRateCapFloor::on_coupons(
                bare,
                (rate - self.quoted_margin) / self.gearing,
                kind,
                self.currency,
                self.index.clone(),
                self.tenor_years,
                self.collateral.clone(),
            )
            .ok()
        };
        self.cap_strip = strip(self.cap, CapFloorKind::Cap);
        self.floor_strip = strip(self.floor, CapFloorKind::Floor);
    }

    /// A note on `index` from `issue` to `maturity` at `quoted_margin` on
    /// `face`, collateralised in its own currency. The schedule generates
    /// backward from maturity by the index tenor (short initial stub) on the
    /// index's fixing calendar under its convention; coupons fix at the
    /// accrual start less the index's lag and project as every term coupon
    /// does — a regular period over the index's own window, a stub over its
    /// accrual — so the note's leg is its asset swap's floating leg.
    ///
    /// # Errors
    /// [`FloatingRateNoteError`] where the index's currency code is not a
    /// currency, or the dates give no schedule: `maturity` not after `issue`.
    pub fn new(
        index: &crate::statics::indices::IborIndex,
        issue: Date,
        maturity: Date,
        quoted_margin: f64,
        face: f64,
    ) -> Result<Self, FloatingRateNoteError> {
        Self::on_terms(
            index,
            issue,
            maturity,
            quoted_margin,
            face,
            index.day_count,
            index.fixing_calendar.as_ref(),
            index.business_day_convention,
        )
    }

    /// As [`new`](Self::new), the note accruing on its own terms rather than
    /// the index's: the coupon grid generated on `calendar` under
    /// `convention`, each coupon counted under `day_count`, on a schedule of
    /// the trade's own. Fixing dates and the index window
    /// stay the index's.
    ///
    /// # Errors
    /// As [`new`](Self::new).
    #[allow(clippy::too_many_arguments)]
    pub fn on_terms(
        index: &crate::statics::indices::IborIndex,
        issue: Date,
        maturity: Date,
        quoted_margin: f64,
        face: f64,
        day_count: DayCountFraction,
        calendar: &dyn crate::statics::calendars::Calendar,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Result<Self, FloatingRateNoteError> {
        use crate::cashflows::coupons::{AnyCoupon, Direction, IborCoupon};

        let currency: Currency =
            index
                .currency
                .parse()
                .map_err(|_| FloatingRateNoteError::Currency {
                    index: index.code(),
                    code: index.currency.clone(),
                })?;
        let code = index.code();
        let schedule =
            crate::statics::schedules::Schedule::builder(issue, maturity, index.tenor, calendar)
                .with_business_day_convention(convention)
                .with_end_of_month(index.end_of_month)
                .build()
                .map_err(|error| FloatingRateNoteError::Schedule {
                    issue,
                    maturity,
                    error,
                })?;
        let mut coupons: Vec<AnyCoupon> = schedule
            .dates
            .windows(2)
            .zip(crate::cashflows::legs::period_accruals(
                day_count,
                &schedule.dates,
            ))
            .map(|(w, accrual)| {
                AnyCoupon::Ibor(IborCoupon {
                    accrual_start: w[0],
                    accrual_end: w[1],
                    payment_date: w[1],
                    notional: face,
                    gearing: 1.0,
                    spread: quoted_margin,
                    index: code.clone(),
                    fixing_date: Some(index.fixing_date(w[0])),
                    accrual_start_ordinal: crate::dates::ordinal(w[0]),
                    accrual_end_ordinal: crate::dates::ordinal(w[1]),
                    day_count,
                    accrual,
                    payment_ordinal: crate::dates::ordinal(w[1]),
                    currency,
                    // The rule its asset swap's floating leg reads.
                    fixing_window: crate::cashflows::legs::term_fixing_window(index, w[0], w[1]),
                    interpolation: None,
                    payoff: None,
                })
            })
            .collect();
        // The face is a coupon of the leg, not a term added beside it. The leg
        // a product hands out is everything that product pays: a `legs()` that
        // omitted the redemption would give every reader — a cashflow table, a
        // composed leg, a reconciliation — a schedule that is not the note.
        // The face pays with the last coupon, on its adjusted payment date —
        // not on the unadjusted maturity, which can be a weekend. The
        // amortising arm below already redeems on each coupon's end; a bullet
        // that redeemed a day or two earlier than its own final coupon would
        // be the one note in the family paying principal on a Saturday.
        let redeems = coupons.last().map_or(maturity, AnyCoupon::payment_date);
        coupons.push(AnyCoupon::Redemption(
            crate::cashflows::coupons::Redemption {
                payment_date: redeems,
                payment_ordinal: crate::dates::ordinal(redeems),
                amount: face,
                currency,
            },
        ));
        Ok(Self {
            index: code,
            currency,
            collateral: crate::market::context::CollateralSpec::Currency(currency),
            quoted_margin,
            gearing: 1.0,
            face,
            issue,
            maturity,
            day_count,
            coupons: crate::cashflows::legs::Leg::new(coupons, Direction::Receive),
            issuer: None,
            security_spread: None,
            outstanding: vec![1.0; schedule.dates.len() - 1],
            tenor_years: super::cap_floor::tenor_in_years(index.tenor),
            cap: None,
            floor: None,
            cap_strip: None,
            floor_strip: None,
        })
    }

    /// This note with a notional profile: `outstanding[k]` is the fraction of
    /// the original face alive in coupon period `k`. The leg is recompiled:
    /// each coupon on its fraction of the face, a redemption of the drop at
    /// every boundary where the fraction falls, and the last fraction redeemed
    /// at maturity — so `legs()` still hands out everything the note pays.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] under the same rules as
    /// [`FixedRateBond::with_amortisation`].
    pub fn with_amortisation(mut self, outstanding: Vec<f64>) -> Result<Self, CurveError> {
        use crate::cashflows::coupons::{AnyCoupon, Redemption};
        let periods = self.schedule().len() - 1;
        validate_profile(&outstanding, periods)?;
        let face = self.face;
        let currency = self.currency;
        let mut rebuilt: Vec<AnyCoupon> = Vec::with_capacity(2 * periods);
        let mut k = 0usize;
        for coupon in self.coupons.coupons() {
            let AnyCoupon::Ibor(ibor) = coupon else {
                // The old redemptions are replaced by the profile's own.
                continue;
            };
            let mut ibor = ibor.clone();
            ibor.notional = face * outstanding[k];
            let end = ibor.accrual_end;
            rebuilt.push(AnyCoupon::Ibor(ibor));
            let next = outstanding.get(k + 1).copied().unwrap_or(0.0);
            let drop = outstanding[k] - next;
            if drop > 0.0 {
                rebuilt.push(AnyCoupon::Redemption(Redemption {
                    payment_date: end,
                    payment_ordinal: crate::dates::ordinal(end),
                    amount: face * drop,
                    currency,
                }));
            }
            k += 1;
        }
        self.coupons = crate::cashflows::legs::Leg::new(rebuilt, self.coupons.direction());
        self.outstanding = outstanding;
        self.rebuild_strips();
        Ok(self)
    }

    /// Whether any principal is repaid before maturity.
    #[must_use]
    pub fn is_amortising(&self) -> bool {
        self.outstanding.iter().any(|&o| o != 1.0)
    }

    /// The fraction of the original face alive on `date`: the first period's
    /// before issue, zero at or after maturity, the containing period's
    /// otherwise.
    #[must_use]
    pub fn outstanding_fraction(&self, date: Date) -> f64 {
        fraction_alive(&self.schedule(), &self.outstanding, date)
    }

    /// The face alive on `date`: the original face times
    /// [`outstanding_fraction`](Self::outstanding_fraction).
    #[must_use]
    pub fn current_face(&self, date: Date) -> f64 {
        self.face * self.outstanding_fraction(date)
    }

    /// The window every coupon forwards over: `IndexTenor` the index's own
    /// from each period's value date (the reading [`new`](Self::new) builds),
    /// `AccrualPeriod` the coupon's own accrual between its boundaries' value
    /// dates, on the index's day count, fixing on the same date: the par
    /// coupon, as a swap template's float leg elects it. Stated by
    /// window rather than left to the coupon so a note on its own day count
    /// still reads its index on the index's.
    #[must_use]
    pub fn with_projection(
        mut self,
        projection: crate::statics::templates::xccy::IborProjection,
    ) -> Self {
        use crate::cashflows::coupons::AnyCoupon;
        use crate::statics::templates::xccy::IborProjection;
        let Some(crate::statics::indices::AnyIndex::Ibor(index)) =
            crate::statics::indices::registry::lookup(&self.index)
        else {
            return self;
        };
        let coupons = self
            .coupons
            .coupons()
            .iter()
            .cloned()
            .map(|c| match c {
                AnyCoupon::Ibor(mut i) => {
                    i.fixing_window = match projection {
                        IborProjection::IndexTenor => crate::cashflows::legs::term_fixing_window(
                            &index,
                            i.accrual_start,
                            i.accrual_end,
                        ),
                        IborProjection::AccrualPeriod => {
                            Some(crate::cashflows::legs::par_fixing_window(
                                &index,
                                i.accrual_start,
                                i.accrual_end,
                            ))
                        }
                    };
                    AnyCoupon::Ibor(i)
                }
                other => other,
            })
            .collect();
        self.coupons = crate::cashflows::legs::Leg::new(coupons, self.coupons.direction());
        self.rebuild_strips();
        self
    }

    /// Sets the gearing on every coupon.
    #[must_use]
    pub fn with_gearing(mut self, gearing: f64) -> Self {
        use crate::cashflows::coupons::AnyCoupon;
        self.gearing = gearing;
        let coupons = self
            .coupons
            .coupons()
            .iter()
            .cloned()
            .map(|c| match c {
                AnyCoupon::Ibor(mut i) => {
                    i.gearing = gearing;
                    AnyCoupon::Ibor(i)
                }
                other => other,
            })
            .collect();
        self.coupons = crate::cashflows::legs::Leg::new(coupons, self.coupons.direction());
        self.rebuild_strips();
        self
    }

    /// Tags the note to `issuer`'s credit.
    #[must_use]
    pub fn issued_by(mut self, issuer: CreditCurveId) -> Self {
        self.issuer = Some(issuer);
        self
    }

    /// Composes the security spread under `key` onto the discounting.
    #[must_use]
    pub fn spread_by(mut self, key: impl Into<String>) -> Self {
        self.security_spread = Some(key.into());
        self
    }

    /// The coupon-period boundaries, issue to maturity.
    #[must_use]
    pub fn schedule(&self) -> Vec<Date> {
        use crate::cashflows::coupons::AnyCoupon;
        let mut dates: Vec<Date> = self
            .coupons
            .coupons()
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Ibor(i) => Some(i.accrual_start),
                _ => None,
            })
            .collect();
        dates.push(self.maturity);
        dates
    }
}

impl FixedRateBond {
    /// The dated future flows per 100 face strictly after `cut`: each coupon
    /// (its own period's accrual, stubs prorated) and the redemption at
    /// maturity. The dated sibling of
    /// [`timed_flows_per_100`](Self::timed_flows_per_100), for engines that
    /// place flows on calendar dates rather than year fractions.
    #[must_use]
    pub fn dated_flows_per_100(&self, cut: Date) -> Vec<(Date, f64)> {
        self.coupons_and_principal_after(cut)
            .map(|(_, paid, coupon, principal)| (paid, coupon + principal))
            .collect()
    }

    /// As [`dated_flows_per_100`](Self::dated_flows_per_100), each flow also
    /// carrying the **accrual end** its coupon was earned to.
    ///
    /// The two dates differ only under a payment calendar, and they answer
    /// different questions: the payment date says when the flow is paid and
    /// discounted, the accrual end says which period earned it. A reading that
    /// depends on the period — an inflation linker's index observation, say —
    /// takes the second, so that rolling a payment off a holiday does not
    /// quietly re-observe the flow.
    #[must_use]
    pub fn accrued_flows_per_100(&self, cut: Date) -> Vec<(Date, Date, f64)> {
        self.coupons_and_principal_after(cut)
            .map(|(accrual_end, paid, coupon, principal)| (accrual_end, paid, coupon + principal))
            .collect()
    }

    /// [`accrued_flows_per_100`](Self::accrued_flows_per_100) with each
    /// period's coupon and principal apart: `(accrual end, payment date,
    /// coupon, principal)`, both per 100 of the original face. The principal
    /// is the paydown at the period's end, or the remaining face at maturity.
    /// A reading that treats principal differently from coupon — a linker's
    /// par floor — takes this.
    pub(crate) fn accrued_coupons_and_principal_per_100(
        &self,
        cut: Date,
    ) -> Vec<(Date, Date, f64, f64)> {
        self.coupons_and_principal_after(cut).collect()
    }

    /// The flows [`accrued_coupons_and_principal_per_100`] lists, one at a
    /// time: every reading of the bond's future flows maps this once, so none
    /// builds a list only to build the next from it.
    ///
    /// [`accrued_coupons_and_principal_per_100`]: Self::accrued_coupons_and_principal_per_100
    pub(crate) fn coupons_and_principal_after(
        &self,
        cut: Date,
    ) -> impl Iterator<Item = (Date, Date, f64, f64)> + '_ {
        let forgone = self.forgone_coupon_date(cut);
        #[cfg(debug_assertions)]
        debug_assert!(
            self.flows_are_current(),
            "FixedRateBond: the kept flows are stale (a field they derive from changed without a recompile)"
        );
        self.flows
            .iter()
            // A flow is future when its **payment** falls after the cut: a
            // coupon earned but not yet paid is still a flow.
            .filter(move |flow| flow.paid > cut)
            .map(move |flow| {
                let coupon = if Some(flow.accrual_end) == forgone {
                    0.0
                } else {
                    flow.coupon
                };
                (flow.accrual_end, flow.paid, coupon, flow.principal)
            })
    }
}

/// The curve value of `bond`'s remaining flows: `Σ amount·DF(date)`, face-scaled
/// to the bond's own face amount, in mode `R`.
///
/// This is the bullet bond's market price, and it is also — deliberately — the
/// exact body the callable pricer degenerates to when its schedule is empty,
/// which is what makes the bullet-degeneracy invariant an identity rather than
/// a tolerance.
///
/// # Errors
/// [`CurveError`] from the discount queries.
pub fn curve_npv<R: Scalar, C: crate::curves::discount::YieldCurve<R>>(
    bond: &FixedRateBond,
    curve: &C,
    cut: Date,
) -> Result<R, CurveError> {
    if R::DOT_FOLDS {
        // `weighted_sum`'s own fold — from zero, each discount factor times
        // its amount, in flow order — taken as the flows are walked, so no
        // list of them, their amounts or their factors is built.
        let mut value = R::additive_identity();
        // Read by day ordinal, the leg walk's read: the same factor as the
        // date's, without the date arithmetic on a curve that keeps ordinals.
        for (_, paid, coupon, principal) in bond.coupons_and_principal_after(cut) {
            let paid = crate::dates::ordinal(paid);
            value = value + curve.discount_at_ordinal(paid)? * (coupon + principal);
        }
        return Ok(value * (bond.face / 100.0));
    }
    // One fused aggregate — a single n-ary statement in reverse mode rather
    // than a chain of 2n binary ones.
    let flows = bond.dated_flows_per_100(cut);
    let mut amounts = Vec::with_capacity(flows.len());
    let mut dfs = Vec::with_capacity(flows.len());
    for (date, amount) in flows {
        amounts.push(amount);
        dfs.push(curve.discount(date)?);
    }
    Ok(R::weighted_accumulate(&amounts, &dfs) * (bond.face / 100.0))
}

/// Curve used to discount interim coupons when computing a bond forward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CouponDiscounting {
    /// Reinvest coupons at the repo rate.
    #[default]
    Repo,
    /// Remove interim coupons at their CSA present value.
    Csa,
}

crate::core::vocabulary::impl_vocabulary! {
    CouponDiscounting, "coupon_discounting";
    Repo => "repo";
    Csa => "csa";
}

/// The **forward dirty price** per 100 face at `t`: the spot price carried
/// to `t` on the financing (repo) curve.
///
/// `(dirty_spot − PV_carry(interim coupons)) / DF_carry(t)`: flows strictly
/// after `t` are valued on `disc`, coupons paid between valuation and `t` are
/// netted at the carry rate — written out as the discount-only present value
/// plus the disc/carry gap, so that with coinciding curves the correction is
/// exactly `amount·(x − x)` and the result is **bit-identical** to the
/// discount-only price rebased to `t` — and the sum is rebased by the carry
/// curve's discount factor to `t`. Every term is in the pricing mode, so the
/// forward price carries both curves' sensitivities.
///
/// # Errors
/// [`CurveError`] from the discount queries.
pub fn forward_price_with<R: Scalar, D, C>(
    bond: &FixedRateBond,
    t: Date,
    disc: &D,
    carry: &C,
    basis: PriceBasis,
) -> Result<R, CurveError>
where
    D: crate::curves::discount::YieldCurve<R>,
    C: crate::curves::discount::YieldCurve<R>,
{
    forward_price_on_curves(bond, t, disc, carry, basis, CouponDiscounting::Repo)
}

/// Like [`forward_price_with`], with a choice of interim coupon discounting.
/// Principal repayments always use repo. Delivery is financed on `carry`.
///
/// # Errors
/// Returns [`CurveError`] if a discount factor cannot be read.
pub fn forward_price_on_curves<R: Scalar, D, C>(
    bond: &FixedRateBond,
    t: Date,
    disc: &D,
    carry: &C,
    basis: PriceBasis,
    coupon_discounting: CouponDiscounting,
) -> Result<R, CurveError>
where
    D: crate::curves::discount::YieldCurve<R>,
    C: crate::curves::discount::YieldCurve<R>,
{
    let (pv, _) = forward_numerator(
        bond,
        t,
        disc,
        carry,
        bond.forgone_coupon_date(t),
        coupon_discounting,
    )?;
    let dirty = pv / carry.discount(t)?;
    // The accrued at `t` is deterministic — schedule and day count — so it
    // carries no curve risk and netting it cannot disturb the mode. The branch
    // is on a passive enum and stays off the tape.
    Ok(match basis {
        PriceBasis::Dirty => dirty,
        PriceBasis::Clean => dirty - bond.accrued(t),
    })
}

/// Discounted forward cash flows and the next payment that changes them.
/// Between payments the numerator is reusable while coupon entitlement holds.
pub(crate) fn forward_numerator<R: Scalar>(
    bond: &FixedRateBond,
    t: Date,
    disc: &impl crate::curves::discount::YieldCurve<R>,
    carry: &impl crate::curves::discount::YieldCurve<R>,
    forgone_at_t: Option<Date>,
    coupon_discounting: CouponDiscounting,
) -> Result<(R, Date), CurveError> {
    let valuation = disc.reference_date();
    // A coupon forgone by a buyer settling at `t` is not the forward buyer's:
    // its coupon part drops, its period's principal survives. The period is
    // named by its accrual end, which a payment calendar does not roll.
    let mut next_payment = Date::MAX;
    let mut pv = R::from(0.0);
    for (accrual_end, date, coupon, principal) in bond.coupons_and_principal_after(valuation) {
        let paid = crate::dates::ordinal(date);
        let amount = coupon + principal;
        if date > t {
            next_payment = next_payment.min(date);
            let amount = if Some(accrual_end) == forgone_at_t {
                principal
            } else {
                amount
            };
            pv = pv + disc.discount_at_ordinal(paid)? * amount;
        } else {
            let financed = match coupon_discounting {
                CouponDiscounting::Repo => amount,
                CouponDiscounting::Csa => principal,
            };
            if financed != 0.0 {
                pv = pv
                    + (disc.discount_at_ordinal(paid)? - carry.discount_at_ordinal(paid)?)
                        * financed;
            }
        }
    }
    Ok((pv, next_payment))
}

/// The yield discount factor `v(t)` in mode `R`.
///
/// One body for all three compoundings, so the derivative the mode takes is the
/// derivative of the formula the price actually used.
///
/// Takes the whole [`YieldBasis`] rather than a compounding and a period count
/// side by side: the two are one convention, and a caller able to pair them
/// freely can only get the pairing wrong.
pub(crate) fn yield_discount<R: Scalar>(basis: YieldBasis, y: R, t: f64) -> R {
    let per_year = basis.per_year;
    match basis.compounding {
        Compounding::Compounded => (y / per_year + 1.0).raise_to(R::from(-per_year * t)),
        Compounding::Continuous => (-y * t).exponential(),
        Compounding::Simple => R::multiplicative_identity() / (y * t + 1.0),
    }
}

/// The dirty price per 100 face at yield `y`, in mode `R`.
///
/// The one pricing body in this module. Everything else in yield space is this
/// evaluated in a mode that carries derivatives.
///
/// Takes the yield **by value** even though it reads it once per flow. That
/// matches every other pricing body in the crate, and a reference here would
/// make this the one formula whose caller has to think about ownership.
#[must_use]
pub fn dirty_price<R: Scalar>(
    bond: &FixedRateBond,
    y: R,
    settlement: Date,
    basis: YieldBasis,
) -> R {
    dirty_price_of_flows(
        &bond.timed_flows_per_100(settlement, basis.day_count),
        y,
        basis,
    )
}

/// The dirty price of already-built `flows` (`(time, amount per 100)` pairs,
/// as [`FixedRateBond::timed_flows_per_100`] produces) at yield `y`.
///
/// The body [`dirty_price`] evaluates, split out so a solver that prices the
/// same bond at many yields builds the flows once. Yield-independent work —
/// the schedule walk and the day-count calls — happens in the flow builder,
/// not here.
#[must_use]
pub fn dirty_price_of_flows<R: Scalar>(flows: &[(f64, f64)], y: R, basis: YieldBasis) -> R {
    let mut total = R::additive_identity();
    for &(t, amount) in flows {
        total = total + yield_discount(basis, y, t) * amount;
    }
    total
}

/// [`dirty_price_of_flows`] with a flat continuous overlay `s` on the
/// discounting: each flow is scaled by `exp(−s·t)`.
///
/// **At `s = 0` this is [`dirty_price_of_flows`] and nothing else** — `exp(0)`
/// is exactly one, so the multiplication is by a literal `1.0` and no price
/// moves. The overlay exists to be *seeded*: `∂P/∂s` at zero is the `t`-weighted
/// PV moment, which is Macaulay duration once divided by the price. Taking it
/// this way means the duration is the pricing body's own derivative rather than
/// a formula standing beside it.
#[must_use]
pub fn dirty_price_of_flows_overlaid<R: Scalar>(
    flows: &[(f64, f64)],
    y: f64,
    basis: YieldBasis,
    overlay: R,
) -> R {
    let mut total = R::additive_identity();
    for &(t, amount) in flows {
        let v = yield_discount(basis, y, t) * amount;
        total = total + (-overlay * t).exponential() * v;
    }
    total
}

/// The clean price per 100 face: dirty less accrued.
#[must_use]
pub fn clean_price<R: Scalar>(
    bond: &FixedRateBond,
    y: R,
    settlement: Date,
    basis: YieldBasis,
) -> R {
    dirty_price(bond, y, settlement, basis) - bond.accrued(settlement)
}

/// The price moments at `y`: `(P, P′, P″)`, taken by the mode.
///
/// Seeds the yield in second-order forward mode and prices **once**. The
/// derivatives are the pricing body's own, which is the point: a duration
/// formula written out separately is a second statement of the same maths, and
/// the two drift.
fn moments(bond: &FixedRateBond, y: f64, settlement: Date, basis: YieldBasis) -> (f64, f64, f64) {
    let seeded = SecondOrderForward::with_derivatives(y, 1.0, 0.0);
    let priced: SecondOrderForward<f64> = dirty_price(bond, seeded, settlement, basis);
    (
        priced.value(),
        priced.first_derivative(),
        priced.second_derivative(),
    )
}

/// The price and its first two yield derivatives at one yield, from one
/// second-order pricing pass. Every yield-space measure is a ratio of these,
/// so a caller wanting duration, convexity, and DV01 together prices once and
/// reads three numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YieldMoments {
    /// The dirty price `P`.
    pub price: f64,
    /// `∂P/∂y`.
    pub first: f64,
    /// `∂²P/∂y²`.
    pub second: f64,
}

impl YieldMoments {
    /// Modified duration: `−P′/P`.
    #[must_use]
    pub fn modified_duration(self) -> f64 {
        -self.first / self.price
    }

    /// Convexity: `P″/P`.
    #[must_use]
    pub fn convexity(self) -> f64 {
        self.second / self.price
    }

    /// DV01 per 100 face: the price change for a one-basis-point yield move.
    #[must_use]
    pub fn dv01(self) -> f64 {
        -self.first / 10_000.0
    }

    /// `∂y/∂P` at this yield — the implicit-function derivative of the
    /// pricing relationship, `1/P′`.
    #[must_use]
    pub fn yield_sensitivity(self) -> f64 {
        1.0 / self.first
    }

    /// Money duration at a stated face: modified duration times the money
    /// price. The per-100 figures scale linearly, so this is a reading rather
    /// than a second pass.
    #[must_use]
    pub fn money_duration(self, face: f64) -> f64 {
        self.modified_duration() * self.price * (face / 100.0)
    }

    /// DV01 in money at a stated face — [`dv01`](Self::dv01) scaled from per
    /// 100 face to the bond's own.
    #[must_use]
    pub fn money_dv01(self, face: f64) -> f64 {
        self.dv01() * (face / 100.0)
    }
}

/// The `t`-weighted PV moment of `flows`: `Σ t·PV(t) / Σ PV(t)`.
///
/// **One mechanism, two names.** In yield space this is Macaulay duration; in
/// curve space, applied to a note's projected flows, it is spread duration.
/// Both are `−(1/P)·∂P/∂s` for a flat continuous overlay `s` on the
/// discounting, because such an overlay scales each discount factor by
/// `exp(−s·t)`. So both are taken by seeding that overlay at zero and reading
/// the first derivative off the pricing body — not by writing the weighted sum
/// out a second time.
///
/// That matters beyond tidiness: the textbook conversion
/// `Macaulay = modified · (1 + y/f)` holds only for periodic compounding and is
/// undefined under simple interest, while this is the same number under every
/// basis.
#[must_use]
pub fn pv_weighted_time(flows: &[(f64, f64)], y: f64, basis: YieldBasis) -> f64 {
    let seeded: FirstOrderForward<f64> = dirty_price_of_flows_overlaid(
        flows,
        y,
        basis,
        FirstOrderForward::with_derivative(0.0, 1.0),
    );
    -seeded.first_derivative() / seeded.value()
}

/// Macaulay duration: the PV-weighted mean time to the bond's remaining flows.
///
/// See [`pv_weighted_time`] for why this is a seeded derivative rather than a
/// conversion of [`modified_duration`].
#[must_use]
pub fn macaulay_duration(bond: &FixedRateBond, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
    pv_weighted_time(
        &bond.timed_flows_per_100(settlement, basis.day_count),
        y,
        basis,
    )
}

/// Money duration at the bond's own face: modified duration times the money
/// price.
#[must_use]
pub fn money_duration(bond: &FixedRateBond, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
    yield_moments(bond, y, settlement, basis).money_duration(bond.face)
}

/// DV01 at the bond's own face, in money rather than per 100.
#[must_use]
pub fn money_dv01(bond: &FixedRateBond, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
    yield_moments(bond, y, settlement, basis).money_dv01(bond.face)
}

/// The [`YieldMoments`] of `bond` at yield `y`: one `SecondOrderForward` pricing pass.
#[must_use]
pub fn yield_moments(
    bond: &FixedRateBond,
    y: f64,
    settlement: Date,
    basis: YieldBasis,
) -> YieldMoments {
    let (price, first, second) = moments(bond, y, settlement, basis);
    YieldMoments {
        price,
        first,
        second,
    }
}

/// Modified duration: `−P′/P`.
#[must_use]
pub fn modified_duration(bond: &FixedRateBond, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
    yield_moments(bond, y, settlement, basis).modified_duration()
}

/// Convexity: `P″/P`.
#[must_use]
pub fn convexity(bond: &FixedRateBond, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
    yield_moments(bond, y, settlement, basis).convexity()
}

/// DV01 per 100 face: the price change for a one-basis-point yield move.
#[must_use]
pub fn dv01(bond: &FixedRateBond, y: f64, settlement: Date, basis: YieldBasis) -> f64 {
    yield_moments(bond, y, settlement, basis).dv01()
}

/// Why a yield solve produced no yield.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum YieldSolveError {
    /// No yield in the searched bracket produces the price.
    Unbracketed {
        /// The lowest yield tried.
        lo: f64,
        /// The highest yield tried.
        hi: f64,
    },
    /// The iteration cap was reached with this price residual outstanding.
    Unconverged {
        /// `P(y) − dirty` at the last iterate, per 100 face.
        residual: f64,
        /// The iterations spent.
        iterations: usize,
    },
}

impl std::fmt::Display for YieldSolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            YieldSolveError::Unbracketed { lo, hi } => {
                write!(f, "no yield in [{lo}, {hi}] reproduces the price")
            }
            YieldSolveError::Unconverged {
                residual,
                iterations,
            } => write!(
                f,
                "the yield solve did not converge in {iterations} iterations (residual {residual:e})"
            ),
        }
    }
}

impl std::error::Error for YieldSolveError {}

/// A solved yield and the Newton steps it took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YieldSolve {
    /// The yield.
    pub value: f64,
    /// Iterations spent, excluding the two bracket-confirming evaluations.
    pub iterations: usize,
}

/// The yield implied by a dirty price, by bracketed Newton.
///
/// **A passive kernel.** A yield is a quoting convention read off a price, so
/// this takes and returns plain numbers. A caller wanting the solved yield to
/// carry the price's sensitivity reattaches it with
/// [`YieldMoments::yield_sensitivity`] rather than putting the iteration on a tape.
///
/// The flows are built once; each step prices them in first-order forward
/// mode and takes the value and the slope off the same pass. Convergence is
/// scale-free — a residual small relative to the price, or a step that has
/// stopped moving the yield — so a ten-million-face bond converges in the
/// same steps as a hundred-face one.
///
/// # Errors
/// [`YieldSolveError::Unbracketed`] when no yield in `[−50%, 1000%]` produces
/// the price; [`YieldSolveError::Unconverged`] if the cap is reached.
pub fn yield_solve(
    bond: &FixedRateBond,
    dirty: f64,
    settlement: Date,
    basis: YieldBasis,
) -> Result<YieldSolve, YieldSolveError> {
    let flows = bond.timed_flows_per_100(settlement, basis.day_count);
    yield_solve_of_flows(&flows, bond.coupon, dirty, basis)
}

/// [`yield_solve`] over an already-built flow snapshot.
///
/// The arm the ISE convention's final period reaches: it builds one flow on its
/// own time base rather than the bond's, and then wants exactly this solve.
///
/// # Errors
/// As [`yield_solve`].
pub(crate) fn yield_solve_of_flows(
    flows: &[(f64, f64)],
    guess: f64,
    dirty: f64,
    basis: YieldBasis,
) -> Result<YieldSolve, YieldSolveError> {
    let price_and_slope = |y: f64| -> (f64, f64) {
        let priced: FirstOrderForward<f64> =
            dirty_price_of_flows(flows, FirstOrderForward::with_derivative(y, 1.0), basis);
        (priced.value(), priced.first_derivative())
    };
    let (lo, hi) = solve_bracket(flows, basis);
    match newton_bracketed(
        price_and_slope,
        lo,
        hi,
        guess,
        dirty,
        YIELD_TOLERANCE,
        YIELD_ITERATION_CAP,
    ) {
        Ok(solved) => Ok(YieldSolve {
            value: solved.value,
            iterations: solved.iterations,
        }),
        Err(SolveFailure::Unbracketed { .. }) => Err(YieldSolveError::Unbracketed { lo, hi }),
        Err(SolveFailure::Unconverged {
            residual,
            iterations,
        }) => Err(YieldSolveError::Unconverged {
            residual,
            iterations,
        }),
    }
}

/// The Newton backstop: bracketed Newton is never slower than bisection, and
/// bisection over the nominal bracket reaches `f64` resolution in about fifty
/// halvings.
const YIELD_ITERATION_CAP: usize = 100;

/// The yield solve's convergence, tighter than the shared default: a price is
/// near 100, so the default's relative residual of 1e-10 is 1e-8 per 100,
/// which a yield read to 1e-12 cannot rest on — it was met only because
/// Newton overshoots its own criterion. Converged when the price is within
/// 1e-12 per 100 (a hundred times `f64` resolution there), which pins the
/// yield to about 1e-14 through a slope of a few hundred per 100, or when a
/// step has stopped moving the yield at 1e-14. One Newton step more at most.
const YIELD_TOLERANCE: SolveTolerance = SolveTolerance {
    residual: 1e-14,
    step: 1e-14,
};

/// The nominal search bracket for a yield.
const YIELD_BRACKET: (f64, f64) = (-0.5, 10.0);

/// The bracket a yield solve searches, given the basis it is quoted on.
///
/// The nominal bracket is `[−50%, 1000%]` (a distressed bond at a few percent
/// of par yields hundreds of percent), but the price/yield relationship is
/// not continuous over it for every basis. Simple interest discounts by
/// `1/(1 + y·t)`, which has a **pole** at `y = −1/t` — inside the nominal
/// bracket for any flow past two years — and periodic compounding by
/// `(1 + y/f)^(−f·t)`, singular at `y = −f`. Bisecting across a pole is not a
/// slow solve; it is a wrong one, because the sign change it finds is the
/// asymptote rather than the root.
///
/// So the lower bound is lifted to just above the highest pole the basis has,
/// and the reported [`YieldSolveError::Unbracketed`] carries the bracket that
/// was actually searched. Continuous compounding has no pole and keeps the
/// nominal bound.
fn solve_bracket(flows: &[(f64, f64)], basis: YieldBasis) -> (f64, f64) {
    let (nominal_lo, hi) = YIELD_BRACKET;
    let pole = match basis.compounding {
        // `1 + y·t = 0` at `y = −1/t`; the longest flow poles nearest zero.
        Compounding::Simple => flows
            .iter()
            .map(|&(t, _)| t)
            .fold(f64::NEG_INFINITY, f64::max)
            .max(0.0)
            .recip()
            .neg(),
        // `1 + y/f = 0` at `y = −f`, independent of the flow.
        Compounding::Compounded => -basis.per_year,
        Compounding::Continuous => f64::NEG_INFINITY,
    };
    // Strictly inside the pole: at the pole itself the price is infinite.
    let lo = if pole.is_finite() {
        nominal_lo.max(pole * POLE_STANDOFF)
    } else {
        nominal_lo
    };
    (lo, hi)
}

/// How far inside a pole the bracket starts, as a fraction of the pole's
/// distance from zero. Close enough that no realistic yield is excluded, far
/// enough that the price there is finite in `f64`.
const POLE_STANDOFF: f64 = 0.999_999;

/// The yield implied by a dirty price — [`yield_solve`] without the step count.
///
/// # Errors
/// As [`yield_solve`].
pub fn yield_from_dirty_price(
    bond: &FixedRateBond,
    dirty: f64,
    settlement: Date,
    basis: YieldBasis,
) -> Result<f64, YieldSolveError> {
    yield_solve(bond, dirty, settlement, basis).map(|s| s.value)
}

// --- callable yields ----------------------------------------------------------

/// Why a yield to a call could not be taken.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum CallYieldError {
    /// The entry redeems at a make-whole price, whose amount depends on a curve.
    ///
    /// There is no curve-free yield to a curve-dependent redemption, so this is
    /// reported rather than approximated: a non-finite number escaping into a
    /// quote is exactly what a typed taxonomy exists to prevent.
    MakeWhole {
        /// The exercise date whose price is curve-dependent.
        date: Date,
    },
    /// The exercise date is not after settlement, so there is no scenario left.
    Past {
        /// The exercise date.
        date: Date,
        /// The settlement it does not follow.
        settlement: Date,
    },
    /// The scenario's flows admit no yield reproducing the price.
    Solve(YieldSolveError),
}

impl std::fmt::Display for CallYieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallYieldError::MakeWhole { date } => write!(
                f,
                "the call on {date} redeems make-whole, which has no curve-free yield"
            ),
            CallYieldError::Past { date, settlement } => {
                write!(
                    f,
                    "the call on {date} does not follow settlement {settlement}"
                )
            }
            CallYieldError::Solve(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CallYieldError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Solve(error) => Some(error),
            _ => None,
        }
    }
}

impl CallYieldError {
    /// Whether the yield solve itself found no answer, rather than the call
    /// having no curve-free yield or no scenario left. Exhaustive.
    #[must_use]
    pub fn is_unsolved(&self) -> bool {
        match self {
            CallYieldError::Solve(_) => true,
            CallYieldError::MakeWhole { .. } | CallYieldError::Past { .. } => false,
        }
    }
}

impl From<YieldSolveError> for CallYieldError {
    fn from(e: YieldSolveError) -> Self {
        CallYieldError::Solve(e)
    }
}

/// The flows per 100 face of the scenario that redeems `bond` on `date` at
/// `redemption` (a **dirty** amount per 100), as `(time, amount)` pairs
/// measured from `settlement`; `dated` and `timed` are the bond's own flows
/// from there, on `day_count`'s axis.
///
/// The bond's own coupons up to the redemption date, then the redemption plus
/// whatever coupon that date itself pays. Nothing new is priced:
/// [`yield_solve_of_flows`] takes it from here.
fn redemption_flows_per_100(
    bond: &FixedRateBond,
    dated: &[(Date, f64)],
    timed: &[(f64, f64)],
    date: Date,
    redemption: f64,
    settlement: Date,
    day_count: Option<DayCountFraction>,
) -> Vec<(f64, f64)> {
    // The two builders filter the same schedule on the same cut, so their
    // outputs align element for element — dates from one, times from the
    // other, zipped once here rather than trusted at every use.
    let maturity = bond.maturity();

    let mut flows: Vec<(f64, f64)> = Vec::with_capacity(dated.len());
    let mut coupon_on_date = 0.0;
    for (&(flow_date, amount), &(t, _)) in dated.iter().zip(timed) {
        if flow_date < date {
            flows.push((t, amount));
        } else if flow_date == date {
            // The maturity flow already carries the 100 redemption, which the
            // call price replaces; every other date pays only its coupon.
            coupon_on_date = if flow_date == maturity {
                amount - 100.0
            } else {
                amount
            };
        }
    }
    let t = bond.yield_time_to(settlement, date, day_count);
    flows.push((t, redemption + coupon_on_date));
    flows
}

/// The dirty redemption per 100 face an exercise entry pays, or `None` when it
/// is curve-dependent.
fn dirty_redemption(bond: &FixedRateBond, entry: &Callability) -> Option<f64> {
    match entry.price {
        CallPrice::Clean(p) => Some(p + bond.accrued(entry.date)),
        CallPrice::Dirty(p) => Some(p),
        CallPrice::MakeWhole { .. } => None,
    }
}

// --- spread measures ----------------------------------------------------------

/// Why a spread could not be implied from a price.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SpreadSolveError {
    /// No spread in the searched bracket reprices the quote.
    Unbracketed {
        /// The lowest spread tried.
        lo: f64,
        /// The highest spread tried.
        hi: f64,
    },
    /// The iteration cap was reached with this price residual outstanding.
    Unconverged {
        /// `P(s) − quote` at the last iterate, per 100 face.
        residual: f64,
        /// The iterations spent.
        iterations: usize,
    },
    /// A curve query failed — a flow before the curve's reference date, or a
    /// non-finite parameter.
    Curve(CurveError),
}

impl std::fmt::Display for SpreadSolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpreadSolveError::Unbracketed { lo, hi } => {
                write!(f, "no spread in [{lo}, {hi}] reproduces the price")
            }
            SpreadSolveError::Unconverged {
                residual,
                iterations,
            } => write!(
                f,
                "the spread solve did not converge in {iterations} iterations (residual {residual:e})"
            ),
            SpreadSolveError::Curve(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SpreadSolveError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Curve(error) => Some(error),
            _ => None,
        }
    }
}

impl SpreadSolveError {
    /// Whether the solve found no spread — none in the bracket, or none within
    /// the iteration cap — rather than a curve query failing. Exhaustive.
    #[must_use]
    pub fn is_unsolved(&self) -> bool {
        match self {
            SpreadSolveError::Unbracketed { .. } | SpreadSolveError::Unconverged { .. } => true,
            SpreadSolveError::Curve(_) => false,
        }
    }
}

impl From<CurveError> for SpreadSolveError {
    fn from(e: CurveError) -> Self {
        SpreadSolveError::Curve(e)
    }
}

/// The zero rate `curve` implies to `date`, expressed on `basis`.
///
/// A curve stores continuously-compounded discounting; a bond yield is quoted
/// on its market's basis. Comparing the two without converting compares a
/// continuous number with a periodic one and calls the difference a spread.
///
/// Where the basis names a day count, the time to `date` is measured on it — a
/// zero-rate reading takes a day counter of its own — so a spread quoted on one
/// basis measures both of its legs the same way.
///
/// # Errors
/// [`CurveError`] from the discount query.
pub fn curve_yield_at<C: crate::curves::discount::YieldCurve<f64>>(
    curve: &C,
    date: Date,
    basis: YieldBasis,
) -> Result<f64, CurveError> {
    let reference = curve.reference_date();
    let tau = match basis.day_count {
        Some(day_count) => day_count.year_fraction(reference, date),
        None => crate::curves::discount::year_fraction(reference, date)?,
    };
    if tau <= 0.0 {
        return Ok(0.0);
    }
    let df: f64 = curve.discount(date)?;
    // Invert `yield_discount` for each compounding. One place, so the
    // conversion cannot disagree with the discounting it inverts.
    Ok(match basis.compounding {
        Compounding::Continuous => -df.ln() / tau,
        Compounding::Simple => (1.0 / df - 1.0) / tau,
        Compounding::Compounded => basis.per_year * (df.powf(-1.0 / (basis.per_year * tau)) - 1.0),
    })
}

/// The bond's yield less `curve`'s zero rate at the bond's maturity, both on
/// `basis`.
///
/// **The one kernel behind G-spread and I-spread.** The two measures differ by
/// the curve a caller passes and by nothing else, so this keeps both verbs
/// while keeping one implementation.
///
/// The reference is the curve's zero rate at maturity — a single point on a term
/// structure — not the yield of a selected benchmark security. Picking an
/// on-the-run issue is a different measure needing a concept this library does
/// not have, and conflating the two would make the number mean whichever the
/// reader assumed.
///
/// # Errors
/// [`SpreadSolveError::Unbracketed`] or `Unconverged` from the bond's own yield
/// solve; [`SpreadSolveError::Curve`] from the reference query.
pub fn spread_over_curve<C: crate::curves::discount::YieldCurve<f64>>(
    bond: &FixedRateBond,
    curve: &C,
    dirty: f64,
    settlement: Date,
    basis: YieldBasis,
) -> Result<f64, SpreadSolveError> {
    let y = yield_from_dirty_price(bond, dirty, settlement, basis).map_err(|e| match e {
        YieldSolveError::Unbracketed { lo, hi } => SpreadSolveError::Unbracketed { lo, hi },
        YieldSolveError::Unconverged {
            residual,
            iterations,
        } => SpreadSolveError::Unconverged {
            residual,
            iterations,
        },
    })?;
    Ok(y - curve_yield_at(curve, bond.maturity(), basis)?)
}

/// G-spread: the bond's yield over the **government** curve's zero rate at its
/// maturity.
///
/// [`spread_over_curve`] read against a sovereign benchmark. The verb exists so
/// a caller states which market the spread is against; the arithmetic is shared
/// with [`i_spread`].
///
/// # Errors
/// As [`spread_over_curve`].
pub fn g_spread<C: crate::curves::discount::YieldCurve<f64>>(
    bond: &FixedRateBond,
    government: &C,
    dirty: f64,
    settlement: Date,
    basis: YieldBasis,
) -> Result<f64, SpreadSolveError> {
    spread_over_curve(bond, government, dirty, settlement, basis)
}

/// I-spread: the bond's yield over the **swap** curve's zero rate at its
/// maturity.
///
/// [`spread_over_curve`] read against a swap curve — the same kernel as
/// [`g_spread`] with a different reference market.
///
/// # Errors
/// As [`spread_over_curve`].
pub fn i_spread<C: crate::curves::discount::YieldCurve<f64>>(
    bond: &FixedRateBond,
    swap: &C,
    dirty: f64,
    settlement: Date,
    basis: YieldBasis,
) -> Result<f64, SpreadSolveError> {
    spread_over_curve(bond, swap, dirty, settlement, basis)
}

/// The bracket a z-spread is searched over first — the same one the callable
/// OAS uses, because at zero volatility they are solving for the same number.
const SPREAD_BRACKET: (f64, f64) = (-0.10, 0.30);

/// The bracket searched when the first holds no root: a distressed bond far
/// above its curve, or an inflation-linked bond's real flows, which sit a
/// breakeven below a nominal curve (beyond 30% for Turkish linkers).
const WIDE_SPREAD_BRACKET: (f64, f64) = (-1.0, 3.0);

/// The z-spread implied by a dirty price: the flat continuously-compounded
/// spread `s` for which `Σ aᵢ·DF(tᵢ)·exp(−s·τᵢ)` equals the quote.
///
/// **A passive kernel.** A spread is a quoted quantity read off a price, so
/// this takes and returns plain numbers and the iterations record nothing —
/// the same rule the callable OAS follows, and for the same reason: every
/// bisection step through an active view would tape a valuation whose
/// derivatives nothing reads.
///
/// `τ` is measured by [`curves::discount::year_fraction`](crate::curves::discount::year_fraction),
/// which is the function [`FlatSpread`](crate::curves::spread::FlatSpread)
/// applies. That is not an implementation detail: it is what makes solving a
/// z-spread and pinning it as a security spread **exact inverses** rather than
/// agreeing to a tolerance. A spread that does not invert its own pin is a
/// number with no referent.
///
/// The curve's discount factors are read **once**, before iterating: they do
/// not depend on the spread, so the loop is one `exp` per flow and no curve
/// queries at all.
///
/// # Errors
/// [`SpreadSolveError::Unbracketed`] when no spread in `[−100%, 300%]` reproduces
/// the price, [`SpreadSolveError::Unconverged`] on the iteration cap, and
/// [`SpreadSolveError::Curve`] from the discount queries.
pub fn z_spread_on_curve<C: crate::curves::discount::YieldCurve<f64>>(
    bond: &FixedRateBond,
    curve: &C,
    price: f64,
    basis: PriceBasis,
    settlement: Date,
) -> Result<f64, SpreadSolveError> {
    let dirty = match basis {
        PriceBasis::Clean => price + bond.accrued(settlement),
        PriceBasis::Dirty => price,
    };
    let reference = curve.reference_date();
    // The price is the value at settlement, the NPV dated at settlement:
    // each flow is discounted, spread included, back to the settlement date
    // rather than to the curve's reference. At T+0, `τₛ = 0` and `DFₛ = 1`,
    // so the terms are the reference-date ones bit for bit.
    let tau_settle = crate::curves::discount::year_fraction(reference, settlement)?;
    let df_settle: f64 = curve.discount(settlement)?;
    // (τ on the spread's own measure, amount·DF) — everything the loop needs,
    // snapshotted before it starts.
    let mut terms: Vec<(f64, f64)> = Vec::new();
    for (date, amount) in bond.dated_flows_per_100(settlement) {
        let tau = crate::curves::discount::year_fraction(reference, date)?;
        let df: f64 = curve.discount(date)?;
        terms.push((tau - tau_settle, amount * df / df_settle));
    }
    solve_flat_spread(&terms, dirty)
}

/// The flat continuous spread `s` for which `Σ pvᵢ·exp(−s·τᵢ)` equals
/// `target`, over `terms` of `(τ, amount·DF)` snapshotted before the search —
/// the one body the bond's and the structured note's z-spreads solve through.
///
/// # Errors
/// As [`z_spread_on_curve`], less the curve queries the caller already made.
pub(crate) fn solve_flat_spread(
    terms: &[(f64, f64)],
    target: f64,
) -> Result<f64, SpreadSolveError> {
    let price_at = |s: f64| -> f64 {
        terms
            .iter()
            .map(|&(tau, pv)| pv * (-s * tau).exp())
            .sum::<f64>()
    };
    let search = |(lo, hi): (f64, f64)| {
        bisect_monotone(
            &price_at,
            lo,
            hi,
            target,
            SolveTolerance::default(),
            SPREAD_ITERATION_CAP,
        )
    };
    let (lo, hi) = WIDE_SPREAD_BRACKET;
    let found = match search(SPREAD_BRACKET) {
        Err(SolveFailure::Unbracketed { .. }) => search(WIDE_SPREAD_BRACKET),
        found => found,
    };
    match found {
        Ok(solved) => Ok(solved.value),
        Err(SolveFailure::Unbracketed { .. }) => Err(SpreadSolveError::Unbracketed { lo, hi }),
        Err(SolveFailure::Unconverged {
            residual,
            iterations,
        }) => Err(SpreadSolveError::Unconverged {
            residual,
            iterations,
        }),
    }
}

/// Bisection over either bracket reaches `f64` resolution in about sixty
/// halvings; the cap is the backstop.
const SPREAD_ITERATION_CAP: usize = 100;

// --- the conventions that are not the body -----------------------------------
//
// Most of what a market calls a distinct yield convention is `dirty_price` at a
// different `YieldBasis`, which is why `YieldQuoteMethod::Compound` and
// `SimpleInterest` need nothing here. Two do not fit, and both are below.

/// The ACT/365 year fraction the ISE measures its final period on.
fn act_365(from: Date, to: Date) -> f64 {
    f64::from((to - from).get_days()) / 365.0
}

/// The days to maturity and the days in the year of a Treasury bill's
/// bond-equivalent yield, and what it pays per 100 at maturity: 366 days when
/// a 29 February falls in the year after `settlement`, 365 otherwise.
fn treasury_bill_terms(bond: &FixedRateBond, settlement: Date) -> (f64, f64, f64) {
    let maturity = bond.maturity();
    let r = f64::from((maturity - settlement).get_days());
    let year_on = shift_months(settlement, 12);
    let leap = (settlement.year()..=year_on.year())
        .any(|year| Date::new(year, 2, 29).is_ok_and(|day| day > settlement && day <= year_on));
    let y = if leap { 366.0 } else { 365.0 };
    let payoff: f64 = bond
        .dated_flows_per_100(settlement)
        .into_iter()
        .map(|(_, amount)| amount)
        .sum();
    (r, y, payoff)
}

/// The US Treasury bill's bond-equivalent yield from a **clean** price: simple
/// interest on the year's days up to half a year to maturity, the Treasury's
/// quadratic beyond it (see [`YieldKernel::TreasuryBill`]). The price is
/// scaled to a payoff of 100 first, so a bill with a coupon left reads the
/// same way.
#[must_use]
pub fn treasury_bill_yield(bond: &FixedRateBond, clean: f64, settlement: Date) -> f64 {
    let (r, y, payoff) = treasury_bill_terms(bond, settlement);
    let price = (clean + bond.accrued(settlement)) * 100.0 / payoff;
    if 2.0 * r <= y {
        return (100.0 / price - 1.0) * y / r;
    }
    let a = r / (2.0 * y) - 0.25;
    let b = r / y;
    let c = (price - 100.0) / price;
    (-b + (b * b - 4.0 * a * c).sqrt()) / (2.0 * a)
}

/// The clean price at a Treasury bill's bond-equivalent yield — the inverse
/// of [`treasury_bill_yield`].
#[must_use]
pub fn treasury_bill_price(bond: &FixedRateBond, i: f64, settlement: Date) -> f64 {
    let (r, y, payoff) = treasury_bill_terms(bond, settlement);
    let growth = if 2.0 * r <= y {
        1.0 + i * r / y
    } else {
        (1.0 + i / 2.0) * (1.0 + i * (r / y - 0.5))
    };
    payoff / growth - bond.accrued(settlement)
}

/// The basis the US post-auction street convention reads at `settlement`:
/// simple interest on the bond's own day count inside its final coupon
/// period, its own compounding before it.
fn street_final_basis(bond: &FixedRateBond, settlement: Date) -> YieldBasis {
    if in_final_coupon_period(bond, settlement) {
        YieldBasis::simple()
    } else {
        YieldBasis::compounded(bond.frequency)
    }
}

/// The start of the bond's final coupon period.
fn final_period_start(bond: &FixedRateBond) -> Date {
    bond.schedule[bond.schedule.len() - 2]
}

/// Whether `settlement` falls inside the bond's final coupon period — the
/// branch that decides which arm of the ISE convention applies.
#[must_use]
pub fn in_final_coupon_period(bond: &FixedRateBond, settlement: Date) -> bool {
    settlement >= final_period_start(bond) && settlement < bond.maturity()
}

/// The ISE simple yield (vendor calc type 1014) from a **clean** price.
///
/// Two arms, chosen by settlement:
///
/// - **Before the final coupon period**, the ISE quote is the ordinary periodic
///   yield to maturity, so this is [`yield_solve`] at the bond's own basis.
/// - **Inside it**, exactly one flow remains — redemption plus the final coupon
///   — and the convention measures its time on ACT/365 at simple interest. The
///   market writes that as `(payoff/dirty − 1)·365/days`; algebraically it *is*
///   the pricing body with a single term at [`Compounding::Simple`], since
///   `dirty = payoff/(1 + y·t)` inverts to exactly that. So this builds the one
///   flow on ACT/365 and hands it to the same solver, rather than restating the
///   arithmetic.
///
/// No display rounding is applied.
///
/// # Errors
/// As [`yield_solve`].
pub fn ise_simple_yield(
    bond: &FixedRateBond,
    clean: f64,
    settlement: Date,
) -> Result<f64, YieldSolveError> {
    let dirty = clean + bond.accrued(settlement);
    if !in_final_coupon_period(bond, settlement) {
        return yield_from_dirty_price(
            bond,
            dirty,
            settlement,
            YieldBasis::compounded(bond.frequency),
        );
    }
    // One flow, on the convention's own time base. `timed_flows_per_100`
    // measures `t` on the bond's day count, which is not what the ISE quotes.
    let maturity = bond.maturity();
    let payoff: f64 = bond
        .dated_flows_per_100(settlement)
        .into_iter()
        .map(|(_, amount)| amount)
        .sum();
    let t = act_365(settlement, maturity);
    let flows = [(t, payoff)];
    // `per_year` is unread under simple interest — the relationship is
    // `1/(1 + y·t)`, which compounds nothing — so the annual reading is the
    // honest record of what the quote is annualised on.
    yield_solve_of_flows(&flows, bond.coupon, dirty, YieldBasis::simple()).map(|s| s.value)
}

/// The years from `settlement` to maturity the Japanese simple yield divides
/// by: on the bond's accrued basis where its calculation type states one (a
/// JGB's NL/365), on its own day count otherwise.
fn years_to_maturity(bond: &FixedRateBond, settlement: Date) -> f64 {
    bond.accrued_day_count
        .unwrap_or(bond.day_count)
        .year_fraction(settlement, bond.maturity())
}

/// The Japanese simple yield (vendor calc type 51, the JGB market's primary
/// quote) from a **clean** price: `(c·100 + (100 − clean)/n) / clean`.
///
/// The one convention here that is not the pricing body at some basis. It is
/// linear in the *clean* price, discounts nothing, and has no yield at which a
/// present value is taken — so it neither reaches [`dirty_price`] nor needs a
/// solver. `n` is the years from settlement to maturity on the bond's accrued
/// basis (NL/365 for a JGB booked under calc type 51), and redemption is par.
///
/// [`japanese_simple_price`] is its exact inverse.
#[must_use]
pub fn japanese_simple_yield(bond: &FixedRateBond, clean: f64, settlement: Date) -> f64 {
    let n = years_to_maturity(bond, settlement);
    (bond.coupon * 100.0 + (100.0 - clean) / n) / clean
}

/// The clean price at a Japanese simple yield — the closed-form inverse of
/// [`japanese_simple_yield`].
///
/// Rearranging `y·clean = c·100 + (100 − clean)/n` gives
/// `clean = (c·100 + 100/n) / (y + 1/n)`. Both directions are one expression,
/// so the round trip is exact rather than converged.
#[must_use]
pub fn japanese_simple_price(bond: &FixedRateBond, y: f64, settlement: Date) -> f64 {
    let n = years_to_maturity(bond, settlement);
    (bond.coupon * 100.0 + 100.0 / n) / (y + 1.0 / n)
}

/// The yield `bond` quotes at under `kernel`, from a **clean** price.
///
/// The one entry point a caller reaches when the convention comes from the
/// security rather than from the caller: a [`BondStatic`](crate::statics::securities::BondStatic)
/// resolves a [`YieldQuoteMethod`]
/// to a [`YieldKernel`], and this evaluates it.
///
/// # Errors
/// As [`yield_solve`]. The Japanese kernel is closed-form and cannot fail.
pub fn quoted_yield(
    bond: &FixedRateBond,
    clean: f64,
    settlement: Date,
    kernel: YieldKernel,
) -> Result<f64, YieldSolveError> {
    match kernel {
        YieldKernel::Discounted(basis) => {
            let dirty = clean + bond.accrued(settlement);
            yield_from_dirty_price(bond, dirty, settlement, basis)
        }
        YieldKernel::Ise => ise_simple_yield(bond, clean, settlement),
        YieldKernel::JapaneseSimple => Ok(japanese_simple_yield(bond, clean, settlement)),
        YieldKernel::TreasuryBill => Ok(treasury_bill_yield(bond, clean, settlement)),
        YieldKernel::StreetFinalSimple => {
            let dirty = clean + bond.accrued(settlement);
            yield_from_dirty_price(
                bond,
                dirty,
                settlement,
                street_final_basis(bond, settlement),
            )
        }
    }
}

/// The clean price `bond` quotes at a yield under `kernel` — the inverse of
/// [`quoted_yield`].
///
/// Every kernel is a direct evaluation in this direction; only the yield
/// direction can need a solver.
#[must_use]
pub fn quoted_clean_price(
    bond: &FixedRateBond,
    y: f64,
    settlement: Date,
    kernel: YieldKernel,
) -> f64 {
    match kernel {
        YieldKernel::Discounted(basis) => clean_price(bond, y, settlement, basis),
        YieldKernel::Ise => {
            if in_final_coupon_period(bond, settlement) {
                let payoff: f64 = bond
                    .dated_flows_per_100(settlement)
                    .into_iter()
                    .map(|(_, amount)| amount)
                    .sum();
                let t = act_365(settlement, bond.maturity());
                payoff / (1.0 + y * t) - bond.accrued(settlement)
            } else {
                clean_price(bond, y, settlement, YieldBasis::compounded(bond.frequency))
            }
        }
        YieldKernel::JapaneseSimple => japanese_simple_price(bond, y, settlement),
        YieldKernel::TreasuryBill => treasury_bill_price(bond, y, settlement),
        YieldKernel::StreetFinalSimple => {
            clean_price(bond, y, settlement, street_final_basis(bond, settlement))
        }
    }
}

impl FixedRateBond {
    /// The coupon rate per year, as a fraction of face.
    #[must_use]
    pub fn coupon(&self) -> f64 {
        self.coupon
    }

    /// The face amount.
    #[must_use]
    pub fn face(&self) -> f64 {
        self.face
    }

    /// The currency the bond pays in.
    #[must_use]
    pub fn currency(&self) -> Currency {
        self.currency
    }

    /// The kernel a yield is read on under `convention`: the calculation
    /// type's quote method where the caller names
    /// [`YieldQuoteConvention::Default`] and the bond was booked under one
    /// (see [`quote_method`](Self::quote_method)), the named convention
    /// otherwise. `day_count` re-bases a discounting kernel either way.
    #[must_use]
    pub fn kernel_for(
        &self,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> YieldKernel {
        match (convention, self.quote_method) {
            (YieldQuoteConvention::Default, Some(method)) => {
                let kernel = method.kernel(
                    self.frequency,
                    crate::statics::securities::StreetYieldConvention::Default,
                );
                match (kernel, day_count) {
                    (YieldKernel::Discounted(basis), Some(day_count)) => {
                        YieldKernel::Discounted(basis.on(day_count))
                    }
                    (kernel, _) => kernel,
                }
            }
            _ => convention.kernel_on(self.frequency, day_count),
        }
    }

    /// The price at `y` on `settlement`: clean or dirty by `basis`, under
    /// the kernel `convention` names on this bond's frequency, re-based on
    /// `day_count` where one is given. The verb the Python `price` forwards
    /// to, argument for argument.
    #[must_use]
    pub fn price(
        &self,
        y: f64,
        settlement: Date,
        basis: PriceBasis,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> f64 {
        let kernel = self.kernel_for(convention, day_count);
        let clean = quoted_clean_price(self, y, settlement, kernel);
        match basis {
            PriceBasis::Clean => clean,
            PriceBasis::Dirty => clean + self.accrued(settlement),
        }
    }

    /// The yield at `price` on `settlement` — the inverse of
    /// [`price`](Self::price) on the same axes. Spelled with the trailing
    /// underscore on both surfaces, `yield` being a keyword in both languages.
    ///
    /// # Errors
    /// [`YieldSolveError`] where the price cannot be bracketed.
    pub fn yield_(
        &self,
        price: f64,
        settlement: Date,
        basis: PriceBasis,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<f64, YieldSolveError> {
        let kernel = self.kernel_for(convention, day_count);
        let clean = match basis {
            PriceBasis::Clean => price,
            PriceBasis::Dirty => price - self.accrued(settlement),
        };
        quoted_yield(self, clean, settlement, kernel)
    }

    /// The price and its first two yield derivatives at `y`, under the single
    /// compounding basis `convention` resolves to.
    ///
    /// # Errors
    /// [`NoSingleBasis`] for a convention whose kernel is not one discounting.
    pub fn yield_moments(
        &self,
        y: f64,
        settlement: Date,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<YieldMoments, NoSingleBasis> {
        let basis = convention.basis_on(self.frequency, day_count)?;
        Ok(yield_moments(self, y, settlement, basis))
    }

    /// Modified duration at `y`: `−(1/P)·dP/dy` under the named convention.
    ///
    /// # Errors
    /// As [`yield_moments`](Self::yield_moments).
    pub fn modified_duration(
        &self,
        y: f64,
        settlement: Date,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<f64, NoSingleBasis> {
        Ok(self
            .yield_moments(y, settlement, convention, day_count)?
            .modified_duration())
    }

    /// Macaulay duration at `y`: the PV-weighted time of the remaining flows.
    ///
    /// # Errors
    /// As [`yield_moments`](Self::yield_moments).
    pub fn macaulay_duration(
        &self,
        y: f64,
        settlement: Date,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<f64, NoSingleBasis> {
        let basis = convention.basis_on(self.frequency, day_count)?;
        Ok(macaulay_duration(self, y, settlement, basis))
    }

    /// Convexity at `y`: `(1/P)·d²P/dy²` under the named convention.
    ///
    /// # Errors
    /// As [`yield_moments`](Self::yield_moments).
    pub fn convexity(
        &self,
        y: f64,
        settlement: Date,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<f64, NoSingleBasis> {
        Ok(self
            .yield_moments(y, settlement, convention, day_count)?
            .convexity())
    }

    /// DV01 per 100 face at `y`.
    ///
    /// # Errors
    /// As [`yield_moments`](Self::yield_moments).
    pub fn dv01(
        &self,
        y: f64,
        settlement: Date,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<f64, NoSingleBasis> {
        Ok(self
            .yield_moments(y, settlement, convention, day_count)?
            .dv01())
    }

    /// DV01 in money at the bond's own face.
    ///
    /// # Errors
    /// As [`yield_moments`](Self::yield_moments).
    pub fn money_dv01(
        &self,
        y: f64,
        settlement: Date,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<f64, NoSingleBasis> {
        Ok(self
            .yield_moments(y, settlement, convention, day_count)?
            .money_dv01(self.face))
    }

    /// Money duration at the bond's own face: modified duration times the
    /// money price.
    ///
    /// # Errors
    /// As [`yield_moments`](Self::yield_moments).
    pub fn money_duration(
        &self,
        y: f64,
        settlement: Date,
        convention: YieldQuoteConvention,
        day_count: Option<DayCountFraction>,
    ) -> Result<f64, NoSingleBasis> {
        Ok(self
            .yield_moments(y, settlement, convention, day_count)?
            .money_duration(self.face))
    }

    /// Every flow paying after `settlement` as a table — `accrual_end` (the
    /// period that earned it), `payment_date`, `time` from settlement on the
    /// bond's own axis (under `day_count` where one is given) and `amount`
    /// per 100 — such that discounting the amounts over the times at a yield
    /// reproduces the dirty price at that yield. What the Python `flows`
    /// returns.
    ///
    /// # Panics
    /// Never for a well-formed bond: the timed and dated readings walk one
    /// schedule, and a disagreement between them is a defect, not an input.
    #[must_use]
    pub fn flows(&self, settlement: Date, day_count: Option<DayCountFraction>) -> Records {
        let timed = self.timed_flows_per_100(settlement, day_count);
        let dated = self.accrued_flows_per_100(settlement);
        assert_eq!(
            timed.len(),
            dated.len(),
            "the bond's timed and dated flows disagree after {settlement}"
        );
        Records::new(vec![
            (
                "accrual_end",
                Column::Date(dated.iter().map(|(end, _, _)| Some(*end)).collect()),
            ),
            (
                "payment_date",
                Column::Date(dated.iter().map(|(_, pay, _)| Some(*pay)).collect()),
            ),
            (
                "time",
                Column::Number(timed.iter().map(|(t, _)| *t).collect()),
            ),
            (
                "amount",
                Column::Number(timed.iter().map(|(_, a)| *a).collect()),
            ),
        ])
    }

    /// This bond as an instrument — the callable with an empty exercise
    /// schedule, which is the bullet under the same lattice — so it books,
    /// values and tables without naming the callable.
    #[must_use]
    pub fn instrument(&self) -> AnyInstrument {
        AnyInstrument::Callable(Box::new(CallableBond::new(self.clone(), Vec::new())))
    }

    /// This bond as an instrument valued risky on `issuer`'s credit: each
    /// promised flow weighted by survival, plus a recovery-of-face leg. The empty callable, issued by `issuer`.
    #[must_use]
    pub fn issued_by(&self, issuer: CreditCurveId) -> AnyInstrument {
        AnyInstrument::Callable(Box::new(
            CallableBond::new(self.clone(), Vec::new()).issued_by(issuer),
        ))
    }
}

impl CallableBond {
    /// The yield to a single exercise `entry` at `dirty`: the yield repricing
    /// the scenario that redeems on the entry's date at the entry's price,
    /// over `basis`.
    ///
    /// The existing solver over flows truncated at the redemption date — no
    /// second solver and no second pricing body. A [`CallPrice::Clean`] entry
    /// adds accrued to the redemption; a [`CallPrice::Dirty`] one does not.
    ///
    /// # Errors
    /// [`CallYieldError::MakeWhole`] for a curve-dependent redemption,
    /// [`CallYieldError::Past`] for an entry not after settlement, and
    /// [`CallYieldError::Solve`] when no yield reproduces the price.
    pub fn yield_to_call(
        &self,
        dirty: f64,
        entry: &Callability,
        settlement: Date,
        basis: YieldBasis,
    ) -> Result<f64, CallYieldError> {
        let dated = self.bond.dated_flows_per_100(settlement);
        let timed = self.bond.timed_flows_per_100(settlement, basis.day_count);
        self.yield_to_call_from(&dated, &timed, dirty, entry, settlement, basis)
    }

    /// [`yield_to_call`](Self::yield_to_call) over the bond's own `dated` and
    /// `timed` flows from `settlement`, already built.
    fn yield_to_call_from(
        &self,
        dated: &[(Date, f64)],
        timed: &[(f64, f64)],
        dirty: f64,
        entry: &Callability,
        settlement: Date,
        basis: YieldBasis,
    ) -> Result<f64, CallYieldError> {
        if entry.date <= settlement {
            return Err(CallYieldError::Past {
                date: entry.date,
                settlement,
            });
        }
        let redemption = dirty_redemption(&self.bond, entry)
            .ok_or(CallYieldError::MakeWhole { date: entry.date })?;
        let flows = redemption_flows_per_100(
            &self.bond,
            dated,
            timed,
            entry.date,
            redemption,
            settlement,
            basis.day_count,
        );
        Ok(yield_solve_of_flows(&flows, self.bond.coupon, dirty, basis)?.value)
    }

    /// The yield of the redemption-at-par-on-maturity scenario over `basis`.
    ///
    /// # Errors
    /// [`YieldSolveError`] where the price cannot be bracketed.
    pub fn yield_to_maturity_scenario(
        &self,
        dirty: f64,
        settlement: Date,
        basis: YieldBasis,
    ) -> Result<f64, YieldSolveError> {
        yield_from_dirty_price(&self.bond, dirty, settlement, basis)
    }

    /// Yield to worst at `dirty`: the **lowest** yield over the redemption
    /// scenarios — maturity at par, together with every exercise date strictly
    /// after `settlement` — returned with the date attaining it.
    ///
    /// The issuer exercises to the holder's disadvantage, so the worst case
    /// for the holder is the minimum yield. An empty schedule gives the yield
    /// to maturity and reports the maturity date.
    ///
    /// [`CallPrice::MakeWhole`] entries are **skipped**: their redemption is
    /// curve-dependent, so they are not scenarios this can rank. A schedule of
    /// nothing but make-whole entries therefore degrades to yield to maturity.
    /// The single-entry [`yield_to_call`](Self::yield_to_call) reports the
    /// same entries as an error rather than skipping. A call scenario whose
    /// yield does not solve is skipped likewise.
    ///
    /// # Errors
    /// [`YieldSolveError`] when the maturity scenario admits no yield.
    pub fn yield_to_worst(
        &self,
        dirty: f64,
        settlement: Date,
        basis: YieldBasis,
    ) -> Result<(Date, f64), YieldSolveError> {
        let mut worst_date = self.bond.maturity();
        // One schedule walk for every scenario: each truncates these flows.
        let dated = self.bond.dated_flows_per_100(settlement);
        let timed = self.bond.timed_flows_per_100(settlement, basis.day_count);
        let mut worst = yield_solve_of_flows(&timed, self.bond.coupon, dirty, basis)?.value;
        for entry in &self.schedule {
            if entry.date <= settlement || entry.price.is_make_whole() {
                continue;
            }
            // A scenario that does not solve is not one the holder can be put
            // into at this price, so the ranking skips it rather than failing
            // the whole query on a single unreachable branch.
            if let Ok(y) = self.yield_to_call_from(&dated, &timed, dirty, entry, settlement, basis)
                && y < worst
            {
                worst = y;
                worst_date = entry.date;
            }
        }
        Ok((worst_date, worst))
    }
}

#[cfg(test)]
mod tests {
    use super::{FixedRateBond, clean_price};
    use crate::statics::calc_methods::YieldKernel;
    use crate::statics::conventions::{Frequency, YieldBasis};
    use crate::statics::daycounts::DayCountFraction;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    /// A bond's schedule states its end-of-month to the day count: a 30U/360 bond on an end-of-February grid accrues by
    /// the SIFMA February rules; without the roll, or on a mid-month maturity
    /// where the flag builds no month-end grid, it accrues the bond basis.
    #[test]
    fn a_thirty_us_bond_reads_its_month_end_grid() {
        let bond = |dc, maturity, eom| {
            FixedRateBond::bullet(
                "USD".parse().expect("a currency"),
                d(2026, 8, 31),
                maturity,
                0.05,
                Frequency::SemiAnnual,
                dc,
                100.0,
            )
            .expect("a bullet")
            .with_end_of_month(eom)
        };
        let us = DayCountFraction::Thirty360Us;
        let eom = bond(us, d(2031, 2, 28), true);
        // 28-Feb-2027 → 15-Mar-2027: D1 is February's last day → 30 → 15 days.
        assert_eq!(eom.accrued(d(2027, 3, 15)), 100.0 * 0.05 * (15.0 / 360.0));
        // 29-Feb-2028 → 31-Aug-2028 is a whole half year.
        assert_eq!(eom.period_accrual(d(2028, 2, 29), d(2028, 8, 31)), 0.5);
        let plain = bond(us, d(2031, 2, 28), false);
        let basis = bond(DayCountFraction::Thirty360, d(2031, 2, 28), false);
        for when in [d(2027, 3, 15), d(2028, 3, 31), d(2029, 1, 10)] {
            assert_eq!(plain.accrued(when), basis.accrued(when));
        }
        // The flag on a mid-month maturity builds no month-end grid.
        let mid = bond(us, d(2031, 2, 15), true);
        let mid_basis = bond(DayCountFraction::Thirty360, d(2031, 2, 15), true);
        assert_eq!(mid.accrued(d(2028, 3, 1)), mid_basis.accrued(d(2028, 3, 1)));
        // The yield time axis reads the flag too: settlement on February's
        // last day is the 30th, so 31 August is half a year away.
        let flows = eom.timed_flows_per_100(d(2027, 2, 28), None);
        assert_eq!(flows[0].0, 0.5);
        // No other convention's time axis moves with the flag.
        let basis_eom = bond(DayCountFraction::Thirty360, d(2031, 2, 28), true);
        let t = basis_eom.timed_flows_per_100(d(2027, 2, 28), None)[0].0;
        assert_eq!(
            t,
            DayCountFraction::Thirty360.year_fraction(d(2027, 2, 28), d(2027, 8, 31))
        );
    }

    /// The stepwise axis differs from the direct one on a 31st: a 30/360 bond settling on the 15th before a coupon on
    /// 31 August measures the flow after it one day in 360 further than the
    /// direct fraction — the 31st ends one period as the 31st and starts the
    /// next as the 30th. An additive day count keeps the direct measure bit
    /// for bit, and a redemption on a coupon date sits on that flow's time.
    #[test]
    fn the_yield_time_steps_period_by_period_where_the_day_count_does_not_split() {
        let bond = |dc| {
            FixedRateBond::bullet(
                "USD".parse().expect("a currency"),
                d(2025, 8, 31),
                d(2031, 8, 31),
                0.05,
                Frequency::SemiAnnual,
                dc,
                100.0,
            )
            .expect("a bullet")
        };
        let settle = d(2027, 3, 15);
        let thirty = bond(DayCountFraction::Thirty360);
        let flows = thirty.timed_flows_per_100(settle, None);
        // Settlement to 31-Aug-2027: 166 days either way.
        assert!((flows[0].0 - 166.0 / 360.0).abs() < 1e-15);
        // To 29-Feb-2028: 166 + 179 stepwise, 344 direct.
        let direct = DayCountFraction::Thirty360.year_fraction(settle, d(2028, 2, 29));
        assert!((flows[1].0 - (166.0 + 179.0) / 360.0).abs() < 1e-15);
        assert!((flows[1].0 - direct - 1.0 / 360.0).abs() < 1e-15);
        for (k, date) in [d(2027, 8, 31), d(2028, 2, 29), d(2031, 8, 31)]
            .iter()
            .enumerate()
        {
            let flow = [0, 1, flows.len() - 1][k];
            assert!((thirty.yield_time_to(settle, *date, None) - flows[flow].0).abs() < 1e-15);
        }
        // On the ACT/ACT.ICMA axis every coupon date reads back its flow's
        // time, and a date between two coupons lies between their times,
        // moving by the ICMA fraction of its period.
        let icma = bond(DayCountFraction::ActActIcma);
        let flows = icma.timed_flows_per_100(settle, None);
        for (flow, date) in [
            (0, d(2027, 8, 31)),
            (1, d(2028, 2, 29)),
            (flows.len() - 1, d(2031, 8, 31)),
        ] {
            assert!((icma.yield_time_to(settle, date, None) - flows[flow].0).abs() < 1e-15);
        }
        let mid = icma.yield_time_to(settle, d(2028, 5, 31), None);
        let quarter = DayCountFraction::ActActIcma.year_fraction_with_context(
            d(2028, 2, 29),
            d(2028, 5, 31),
            icma.period_context(d(2028, 2, 29), d(2028, 8, 31)),
        );
        assert!((mid - (flows[1].0 + quarter)).abs() < 1e-15);
        assert!(flows[1].0 < mid && mid < flows[2].0);
        assert!(
            (icma.yield_time_to(settle, d(2027, 5, 15), None)
                - DayCountFraction::ActActIcma.year_fraction_with_context(
                    settle,
                    d(2027, 5, 15),
                    icma.period_context(d(2027, 2, 28), d(2027, 8, 31)),
                ))
            .abs()
                < 1e-15
        );
        let act = bond(DayCountFraction::Act365Fixed);
        for (t, pay) in act
            .timed_flows_per_100(settle, None)
            .iter()
            .zip(act.dated_flows_per_100(settle))
        {
            assert_eq!(
                t.0,
                DayCountFraction::Act365Fixed.year_fraction(settle, pay.0)
            );
        }
    }

    /// A bullet whose issue is not a whole number of periods before maturity:
    /// the first period is a short stub.
    fn stub_bond() -> FixedRateBond {
        FixedRateBond::bullet(
            "USD".parse().expect("a currency"),
            d(2026, 3, 15),
            d(2031, 1, 1),
            0.05,
            Frequency::Annual,
            DayCountFraction::Act365Fixed,
            100.0,
        )
        .expect("well formed")
    }

    /// Every kernel inverts its own clean price, the outsiders included: the
    /// Japanese simple body is linear in the clean price and discounts
    /// nothing, and the ISE body switches arm at the final coupon period.
    #[test]
    fn every_kernel_inverts_its_own_clean_price() {
        let bond = stub_bond();
        let settlement = d(2028, 4, 10);
        for kernel in [
            YieldKernel::Discounted(YieldBasis::compounded(Frequency::Annual)),
            YieldKernel::Ise,
            YieldKernel::JapaneseSimple,
            YieldKernel::TreasuryBill,
            YieldKernel::StreetFinalSimple,
        ] {
            let clean = super::quoted_clean_price(&bond, 0.045, settlement, kernel);
            let from_clean = super::quoted_yield(&bond, clean, settlement, kernel)
                .expect("the quote came from this kernel, so it inverts");
            assert!(
                (from_clean - 0.045).abs() < 1e-7,
                "{kernel:?}: round trip returned {from_clean}"
            );
        }
    }

    /// The price verb serves both bases under every convention: the dirty
    /// price is the clean price plus accrued interest, and the yield verb
    /// reads either back to the yield that priced it.
    #[test]
    fn both_price_bases_differ_by_accrued_and_invert_to_one_yield() {
        use crate::statics::calc_methods::YieldQuoteConvention;
        use crate::statics::securities::PriceBasis;
        let bond = stub_bond();
        let settlement = d(2028, 4, 10);
        let accrued = bond.accrued(settlement);
        assert!(accrued > 0.0, "the fixture should settle mid-period");

        for convention in [
            YieldQuoteConvention::Default,
            YieldQuoteConvention::UsStreet,
            YieldQuoteConvention::Annual,
            YieldQuoteConvention::Continuous,
            YieldQuoteConvention::Simple,
            YieldQuoteConvention::Ise,
        ] {
            let clean = bond.price(0.045, settlement, PriceBasis::Clean, convention, None);
            let dirty = bond.price(0.045, settlement, PriceBasis::Dirty, convention, None);
            assert!(
                (dirty - clean - accrued).abs() < 1e-12,
                "{convention:?}: dirty {dirty} − clean {clean} should be accrued {accrued}"
            );
            for (price, basis) in [(clean, PriceBasis::Clean), (dirty, PriceBasis::Dirty)] {
                let y = bond
                    .yield_(price, settlement, basis, convention, None)
                    .expect("the quote came from this convention, so it inverts");
                assert!(
                    (y - 0.045).abs() < 1e-7,
                    "{convention:?} {basis:?}: round trip returned {y}"
                );
            }
        }
    }

    /// The stub coupon is prorated by its own accrual fraction — the
    /// hand-computed `100 · rate · days/365` — not the full periodic coupon,
    /// and it equals what accrued converges to at the period's end.
    #[test]
    fn a_short_first_stub_pays_its_prorated_coupon() {
        let bond = stub_bond();
        let flows = bond.timed_flows_per_100(bond.issue(), None);
        let stub_days = f64::from((d(2027, 1, 1) - d(2026, 3, 15)).get_days());
        let expected = 100.0 * 0.05 * stub_days / 365.0;
        let first = flows.first().expect("has flows").1;
        assert!(
            (first - expected).abs() < 1e-12,
            "stub coupon {first} vs hand-prorated {expected}"
        );
        // And a regular interior period still pays its own (Act/365F) accrual.
        let regular_days = f64::from((d(2028, 1, 1) - d(2027, 1, 1)).get_days());
        let second = flows[1].1;
        assert!((second - 100.0 * 0.05 * regular_days / 365.0).abs() < 1e-12);
        // Accrued just before the first coupon converges to the paid amount.
        let accrued = bond.accrued(d(2026, 12, 31));
        assert!(
            (accrued - expected).abs() < 0.05,
            "accrued {accrued} should approach the stub coupon {expected}"
        );
    }

    /// The clean price does not jump across the first coupon date: what drops
    /// out of the flows is exactly what accrued had built up.
    #[test]
    fn clean_price_is_continuous_across_the_first_coupon() {
        let bond = stub_bond();
        let y = 0.05;
        let basis = YieldBasis::compounded(bond.frequency);
        let before: f64 = clean_price(&bond, y, d(2026, 12, 31), basis);
        let after: f64 = clean_price(&bond, y, d(2027, 1, 2), basis);
        assert!(
            (before - after).abs() < 0.05,
            "clean price jumped across the coupon: {before} vs {after}"
        );
    }
}

// --- inflation-linked bond ---------------------------------------------------------

/// An inflation-linked bond: a real coupon on a nominal schedule, every flow
/// scaled by `I(lagged(t)) / I_base` against a named price index.
///
/// A bet on the index, not on the coupon. The lagged index level is a
/// published fixing when one exists at the observation date and the curve's
/// projection otherwise; the redemption is floored at par when the floor is
/// set — an option on the terminal index level, worth exactly nothing once
/// the index ends above its base.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InflationLinkedBond {
    /// The real twin: a fixed-rate bullet on the real coupon, whose flows are
    /// the un-indexed amounts.
    pub real: FixedRateBond,
    /// The price index, by name — the key the market stores the inflation
    /// curve and its fixings under.
    pub index: String,
    /// The index level the flows are scaled against.
    pub base_index: f64,
    /// The indexation lag, in calendar months.
    pub lag_months: u32,
    /// The discounting key.
    pub collateral: crate::market::context::CollateralSpec,
    /// Whether the redemption is floored at par.
    pub redemption_floor: bool,
    /// The issuer, when the bond is valued risky.
    pub issuer: Option<CreditCurveId>,
    /// A security-spread key composed onto the discounting.
    pub security_spread: Option<String>,
    /// How the index is observed inside the month, where the bond states it;
    /// `None` reads the index's registered one.
    pub interpolation: Option<crate::statics::indices::price::IndexInterpolation>,
}

impl crate::instruments::Product for InflationLinkedBond {
    fn currency(&self) -> crate::statics::money::Currency {
        self.real.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        // No compiled leg of its own: the flows are the real twin's, indexed
        // at valuation.
        None
    }
}

impl InflationLinkedBond {
    /// The linker a static states: its real twin as
    /// [`FixedRateBond::from_static`] builds it, indexed by the static's
    /// [`LinkerTerms`](crate::statics::securities::LinkerTerms) and discounted
    /// in its own currency.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] for a static with no linker terms, a base
    /// index that is not positive or an index the price-index registry does
    /// not hold; whatever the real twin's conversion refuses.
    pub fn from_static(stat: &crate::statics::securities::BondStatic) -> Result<Self, CurveError> {
        use crate::statics::indices::{AnyIndex, registry};
        let terms = stat
            .linker
            .as_ref()
            .ok_or(CurveError::Malformed("a static states no linker terms"))?;
        if !(terms.base_index.is_finite() && terms.base_index > 0.0) {
            return Err(CurveError::Malformed(
                "a linker's base index must be positive",
            ));
        }
        if !matches!(registry::lookup(&terms.index), Some(AnyIndex::Price(_))) {
            return Err(CurveError::Malformed(
                "a linker's index is not a price index the registry holds",
            ));
        }
        let real = FixedRateBond::from_static(stat)?;
        Ok(Self {
            collateral: crate::market::context::CollateralSpec::Currency(real.currency),
            real,
            index: terms.index.clone(),
            base_index: terms.base_index,
            lag_months: terms.lag_months,
            redemption_floor: terms.redemption_floor,
            issuer: None,
            security_spread: None,
            interpolation: Some(terms.interpolation),
        })
    }

    /// This bond observing its index under `interpolation` rather than the
    /// index's registered convention, for every coupon's ratio and the
    /// redemption's.
    #[must_use]
    pub fn with_interpolation(
        mut self,
        interpolation: crate::statics::indices::price::IndexInterpolation,
    ) -> Self {
        self.interpolation = Some(interpolation);
        self
    }

    /// A capital-indexed, par-floored linker on `index` — the TIPS shape —
    /// collateralised in its own currency.
    ///
    /// # Errors
    /// [`CurveError::Malformed`] if the real bullet cannot be built.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        currency: Currency,
        index: impl Into<String>,
        base_index: f64,
        real_coupon: f64,
        lag_months: u32,
        frequency: Frequency,
        day_count: DayCountFraction,
        face: f64,
        issue: Date,
        maturity: Date,
    ) -> Result<Self, CurveError> {
        let real = FixedRateBond::bullet(
            currency,
            issue,
            maturity,
            real_coupon,
            frequency,
            day_count,
            face,
        )?;
        Ok(Self {
            real,
            index: index.into(),
            base_index,
            lag_months,
            collateral: crate::market::context::CollateralSpec::Currency(currency),
            redemption_floor: true,
            issuer: None,
            security_spread: None,
            interpolation: None,
        })
    }

    /// Sets whether each principal payment is floored at par: the redemption
    /// at maturity, and every paydown of an amortising real twin.
    #[must_use]
    pub fn with_redemption_floor(mut self, floored: bool) -> Self {
        self.redemption_floor = floored;
        self
    }

    /// This linker with its real twin paying principal down on `outstanding`,
    /// one fraction of the original face per coupon period, as
    /// [`FixedRateBond::with_amortisation`] takes it. Each paydown is indexed
    /// at its period's ratio, as the coupons are.
    ///
    /// # Errors
    /// The real twin's refusal of a malformed profile.
    pub fn with_amortisation(mut self, outstanding: Vec<f64>) -> Result<Self, CurveError> {
        self.real = self.real.with_amortisation(outstanding)?;
        Ok(self)
    }

    /// This linker paying on `calendar` under `convention`, by forwarding to
    /// its real twin's
    /// [`with_payment_calendar`](FixedRateBond::with_payment_calendar).
    ///
    /// Only the date each flow is paid and discounted on rolls. The accrual
    /// does not move, and neither does the index observation, which is read at
    /// the accrual end — a coupon that settles two days late for a holiday
    /// pays the same indexed amount.
    #[must_use]
    pub fn with_payment_calendar(
        mut self,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        self.real = self.real.with_payment_calendar(calendar, convention);
        self
    }

    /// This linker accruing over boundaries rolled on `calendar` under
    /// `convention`, by forwarding to its real twin's
    /// [`with_accrual_adjustment`](FixedRateBond::with_accrual_adjustment).
    /// Each flow's index
    /// observation is read at its rolled accrual end. Set it before
    /// [`with_amortisation`](Self::with_amortisation).
    #[must_use]
    pub fn with_accrual_adjustment(
        mut self,
        calendar: std::sync::Arc<dyn crate::statics::calendars::Calendar>,
        convention: crate::statics::conventions::BusinessDayConvention,
    ) -> Self {
        self.real = self.real.with_accrual_adjustment(calendar, convention);
        self
    }

    /// Tags the bond to `issuer`'s credit.
    #[must_use]
    pub fn issued_by(mut self, issuer: CreditCurveId) -> Self {
        self.issuer = Some(issuer);
        self
    }

    /// Composes the security spread under `key` onto the discounting.
    #[must_use]
    pub fn spread_by(mut self, key: impl Into<String>) -> Self {
        self.security_spread = Some(key.into());
        self
    }

    /// The date whose index level a flow on `date` is scaled by: `date` less
    /// the indexation lag, in whole months.
    ///
    /// **This is the pricing observation.** It is what a linker's cashflows are
    /// actually scaled by, and it reads no market quote convention — a bond's
    /// value does not depend on the market its quote is expressed in.
    ///
    /// The street counterpart is
    /// [`linker::reference_index`], which most
    /// markets read daily-interpolated inside the month and then round by their
    /// own published chain. The two are different rules answering different
    /// questions, and they may legitimately disagree.
    ///
    /// # Panics
    /// If the date arithmetic overflows, which no bond's dates do.
    #[must_use]
    pub fn lagged(&self, date: Date) -> Date {
        crate::curves::inflation::lagged_observation(date, self.lag_months)
    }
}
