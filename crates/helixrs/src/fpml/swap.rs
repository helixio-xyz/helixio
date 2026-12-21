//! A `swap` product: each `swapStream` into a leg, the pair into a
//! single-currency swap (fixed-floating, basis or inflation) or a
//! cross-currency swap.

use std::sync::Arc;

use jiff::civil::Date;

use super::Read;
use super::document::{El, FpmlError};
use super::index;
use super::trade::{Component, Context, payment};
use crate::cashflows::coupons::OvernightCoupon;
use crate::cashflows::coupons::{
    AnyCoupon, Direction, FixedRateCoupon, FixingWindow, IborCoupon, InterpolatedStub,
    MultiResetCoupon, Redemption, Reset, ResetCompounding, StubTenor,
};
use crate::cashflows::legs::{
    Conversion, Leg, ObservationConventions, index_tenor_window, interpolated_stub,
    term_fixing_window,
};
use crate::instruments::AnyInstrument;
use crate::instruments::rates::{CrossCurrencyLeg, CrossCurrencySwap, TenorBasisSwap};
use crate::statics::calendars::{Calendar, lookup};
use crate::statics::conventions::{
    AccrualCompounding, BusinessDayConvention, RollConvention, StubPeriodType,
};
use crate::statics::daycounts::DayCountFraction;
use crate::statics::indices::price::IndexInterpolation;
use crate::statics::indices::{IborIndex, OvernightIndex};
use crate::statics::money::Currency;
use crate::statics::schedules::Schedule;
use crate::statics::time::period::{Period, PeriodUnit};

/// A business-day convention and the centres it rolls on.
#[derive(Clone)]
pub(crate) struct Adjustment {
    pub(crate) convention: BusinessDayConvention,
    pub(crate) calendar: Arc<dyn Calendar>,
}

impl Adjustment {
    /// Reads an element carrying `businessDayConvention` and either
    /// `businessCenters` or a reference to one. `NONE` needs no centres.
    pub(crate) fn read(el: El<'_, '_>) -> Result<Self, FpmlError> {
        // FpML's `NotApplicable` is no adjustment.
        let stated = el.req("businessDayConvention")?;
        let convention = if stated.text() == "NotApplicable" {
            BusinessDayConvention::Unadjusted
        } else {
            stated.parse()?
        };
        let calendar = match el.referenced("businessCenters") {
            Ok(centres) => {
                let codes: Vec<&str> = centres.children("businessCenter").map(El::text).collect();
                lookup(&codes.join(",")).map_err(|e| FpmlError::Build(e.to_string()))?
            }
            Err(_) if convention == BusinessDayConvention::Unadjusted => {
                lookup("EVERYDAY").map_err(|e| FpmlError::Build(e.to_string()))?
            }
            Err(e) => return Err(e),
        };
        Ok(Self {
            convention,
            calendar,
        })
    }

    pub(crate) fn apply(&self, date: Date) -> Date {
        if self.convention == BusinessDayConvention::Unadjusted {
            date
        } else {
            self.calendar.adjust(date, self.convention)
        }
    }
}

/// A date offset in days of a stated type.
pub(crate) struct Offset {
    days: i64,
    business: bool,
}

impl Offset {
    /// Reads `periodMultiplier`, `period` (which must be `D`) and `dayType`.
    /// `stream` is the one-based swap stream the element sits in, if any.
    pub(crate) fn read(el: El<'_, '_>, stream: Option<usize>) -> Result<Self, FpmlError> {
        let period = period(el)?;
        if period.unit != PeriodUnit::Day {
            return Err(FpmlError::Unsupported {
                element: format!("{}/period={}", el.name(), index::tenor_code(period)),
                stream,
            });
        }
        let business = match el.child("dayType").map(El::text) {
            Some("Business") => true,
            // Business days of the currency's centres: those the element
            // names, which the offset's calendar is read from.
            Some("CurrencyBusiness") if el.has("businessCenters") => true,
            Some("Calendar") | None => false,
            Some(other) => {
                return Err(FpmlError::Unsupported {
                    element: format!("{}/dayType={other}", el.name()),
                    stream,
                });
            }
        };
        Ok(Self {
            days: i64::from(period.multiplier),
            business,
        })
    }

    /// `date` moved by the offset, then rolled under `adjustment`.
    pub(crate) fn from(&self, date: Date, adjustment: &Adjustment) -> Date {
        if self.business {
            adjustment.calendar.add_business_days(date, self.days)
        } else {
            adjustment.apply(date + jiff::Span::new().days(self.days))
        }
    }
}

/// A value with dated steps: a notional or a fixed-rate schedule.
pub(crate) struct Steps {
    pub(crate) initial: f64,
    steps: Vec<(Date, f64)>,
}

impl Steps {
    fn read(el: El<'_, '_>) -> Result<Self, FpmlError> {
        let initial = el.req("initialValue")?.decimal()?;
        let steps = el
            .children("step")
            .map(|s| Ok((s.req("stepDate")?.date()?, s.req("stepValue")?.decimal()?)))
            .collect::<Result<_, FpmlError>>()?;
        Ok(Self { initial, steps })
    }

    /// The value in force on `date`: the last step on or before it.
    pub(crate) fn at(&self, date: Date) -> f64 {
        self.steps
            .iter()
            .take_while(|(from, _)| *from <= date)
            .last()
            .map_or(self.initial, |(_, value)| *value)
    }
}

/// How a floating stub period's rate is set: one index tenor, or two tenors
/// interpolated across the stub.
enum StubRate {
    Index(IborIndex),
    Interpolated(IborIndex, IborIndex),
}

impl StubRate {
    fn read(stub: El<'_, '_>, n: usize) -> Result<Self, FpmlError> {
        // Limitation: an agreed stub rate is a known coupon on a floating leg,
        // which the swap's legs cannot carry; read it once a floating coupon
        // can hold an agreed rate (`initialRate` needs the same).
        if stub.has("stubRate") {
            return Err(unsupported(format!("{}/stubRate", stub.name()), n));
        }
        stub.only(&["floatingRate"], Some(n))?;
        let mut tenors: Vec<IborIndex> = stub
            .children("floatingRate")
            .map(floating_index)
            .collect::<Result<_, _>>()?;
        tenors.sort_by_key(|t| approximate_days(t.tenor));
        match (tenors.pop(), tenors.pop(), tenors.len()) {
            (Some(one), None, 0) => Ok(Self::Index(one)),
            (Some(longer), Some(shorter), 0) => Ok(Self::Interpolated(shorter, longer)),
            _ => Err(unsupported(
                format!(
                    "{} with {} floating rates",
                    stub.name(),
                    stub.children("floatingRate").count()
                ),
                n,
            )),
        }
    }
}

// A short-lived reading of one stream; the floating variant's index is the bulk.
#[allow(clippy::large_enum_variant)]
enum Rate {
    Fixed(Steps),
    Floating {
        index: IborIndex,
        spread: f64,
        gearing: f64,
        compounding: Option<ResetCompounding>,
        /// How the first calculation period's rate is set, when it is a stub.
        initial_stub: Option<StubRate>,
        /// How the last calculation period's rate is set, when it is a stub.
        final_stub: Option<StubRate>,
    },
    /// A price index's growth: the stream of an inflation swap.
    Inflation(InflationTerms),
    /// An overnight rate accumulated over each payment period.
    Overnight {
        rounding_precision: Option<u8>,
        index: OvernightIndex,
        spread: f64,
        gearing: f64,
        accumulation: AccrualCompounding,
        conventions: ObservationConventions,
        calendar: Arc<dyn Calendar>,
    },
}

/// An `inflationRateCalculation`: the price index, its lag and how it is
/// read inside the month.
pub(crate) struct InflationTerms {
    pub(crate) index: crate::statics::indices::PriceIndex,
    pub(crate) lag_months: u32,
    pub(crate) interpolation: IndexInterpolation,
    pub(crate) base_level: Option<f64>,
}

impl InflationTerms {
    fn read(el: El<'_, '_>, n: usize) -> Result<Self, FpmlError> {
        // Index source, publication and the fallback bond say where a
        // missing print comes from; they do not change a printed one.
        el.only(
            &[
                "floatingRateIndex",
                "indexTenor",
                "inflationLag",
                "indexSource",
                "mainPublication",
                "interpolationMethod",
                "initialIndexLevel",
                "fallbackBondApplicable",
            ],
            Some(n),
        )?;
        let scheme = el.req_text("floatingRateIndex")?;
        let index = index::inflation(scheme).ok_or_else(|| FpmlError::UnknownIndex {
            scheme: scheme.to_string(),
            tenor: "inflation".to_string(),
        })?;
        // A year-on-year ratio spans a year: the only tenor helixio reads.
        if let Some(tenor) = el.child("indexTenor") {
            let tenor = period(tenor)?;
            if (tenor.unit, tenor.multiplier) != (PeriodUnit::Year, 1)
                && (tenor.unit, tenor.multiplier) != (PeriodUnit::Month, 12)
            {
                return Err(unsupported(
                    format!(
                        "inflationRateCalculation/indexTenor={}",
                        index::tenor_code(tenor)
                    ),
                    n,
                ));
            }
        }
        let lag = period(el.req("inflationLag")?)?;
        if lag.unit != PeriodUnit::Month {
            return Err(unsupported(
                format!("inflationLag={}", index::tenor_code(lag)),
                n,
            ));
        }
        // `interpolation-method` scheme 1-2: Linear and LinearZeroYield are
        // both "Linear Interpolation applicable", None is none.
        let interpolation = match el.req_text("interpolationMethod")? {
            "Linear" | "LinearZeroYield" => IndexInterpolation::Interpolated,
            "None" => IndexInterpolation::Month,
            other => return Err(unsupported(format!("interpolationMethod={other}"), n)),
        };
        Ok(Self {
            index,
            lag_months: u32::try_from(lag.multiplier)
                .map_err(|_| unsupported("a negative inflationLag", n))?,
            interpolation,
            base_level: el.child("initialIndexLevel").map(El::decimal).transpose()?,
        })
    }
}

/// What a `principalExchanges` element states.
struct Exchanges {
    initial: bool,
    final_: bool,
}

/// A strike schedule on a floating stream: a `capRateSchedule` or
/// `floorRateSchedule`, and whether the stream's receiver buys it.
pub(crate) struct Bound {
    pub(crate) cap: bool,
    pub(crate) strikes: Steps,
    pub(crate) receiver_buys: bool,
}

/// A stream read into a leg, with what the swap assembly needs beside it.
pub(crate) struct StreamLeg {
    pub(crate) leg: Leg,
    pub(crate) we_pay: bool,
    pub(crate) currency: Currency,
    notional: f64,
    pub(crate) index: Option<String>,
    /// The stream's cap and floor strike schedules, which only a
    /// `capFloorStream` may state.
    pub(crate) bounds: Vec<Bound>,
    spread: f64,
    fixed: bool,
    exchanges: Option<Exchanges>,
    fx_linked: bool,
    /// The stream's non-deliverable settlement, where it states one.
    nds: Option<Nds>,
    /// The stream's inflation terms, where it is an inflation stream.
    pub(crate) inflation: Option<InflationTerms>,
    /// Each payment's accrual start, accrual end and payment date.
    pub(crate) payments: Vec<(Date, Date, Date)>,
    /// The calculation period boundaries before any roll, one for each
    /// adjusted boundary, or `None` where the unadjusted schedule has a
    /// different number of periods and the two cannot be paired.
    pub(crate) unadjusted: Option<Vec<Date>>,
    /// How the stream's payment dates roll, where it states its periods.
    pub(crate) payment_adjustment: Option<Adjustment>,
    /// How many calculation periods each payment groups.
    pub(crate) per_payment: usize,
}

impl StreamLeg {
    /// The stream's initial notional.
    pub(crate) fn notional(&self) -> f64 {
        self.notional
    }
}

/// A stream settling non-deliverably: in `settlement`, at the `source`
/// fixing, `offset` before each payment under `adjustment`.
struct Nds {
    settlement: Currency,
    source: String,
    offset: Offset,
    adjustment: Adjustment,
}

impl Nds {
    fn read(el: El<'_, '_>, n: usize, currency: Currency) -> Result<Self, FpmlError> {
        el.only(&["settlementCurrency", "nonDeliverableSettlement"], Some(n))?;
        let settlement: Currency = el.req("settlementCurrency")?.parse()?;
        let nd = el.req("nonDeliverableSettlement")?;
        // Price source disruption fallbacks are what a calculation agent does
        // when the rate fails to print; they do not change the value.
        nd.only(
            &[
                "referenceCurrency",
                "fxFixingDate",
                "settlementRateOption",
                "priceSourceDisruption",
            ],
            Some(n),
        )?;
        let reference: Currency = nd.req("referenceCurrency")?.parse()?;
        if reference != currency {
            return Err(unsupported(
                format!(
                    "nonDeliverableSettlement/referenceCurrency={reference} on a {currency} stream"
                ),
                n,
            ));
        }
        let fixing = nd.req("fxFixingDate")?;
        let offset = Offset::read(fixing, Some(n))?;
        // A fixing on or after its own payment cannot set that payment.
        if offset.days >= 0 {
            return Err(unsupported(
                format!(
                    "fxFixingDate/periodMultiplier={} (a fixing after its payment)",
                    offset.days
                ),
                n,
            ));
        }
        let source = super::settlement::fixing_source(
            nd.req("settlementRateOption")?,
            reference,
            settlement,
        )
        .map_err(|e| match e {
            FpmlError::Unsupported { element, .. } => unsupported(element, n),
            other => other,
        })?;
        Ok(Self {
            settlement,
            source,
            offset,
            adjustment: Adjustment::read(fixing)?,
        })
    }

    /// One conversion per payment of `leg`: fixed `offset` before it.
    fn conversions(&self, leg: &Leg) -> Vec<Conversion> {
        leg.payment_dates()
            .into_iter()
            .map(|pay| Conversion::Fixing {
                fixing: self.offset.from(pay, &self.adjustment),
                value: pay,
            })
            .collect()
    }
}

fn unsupported(element: impl Into<String>, stream: impl Into<Option<usize>>) -> FpmlError {
    FpmlError::Unsupported {
        element: element.into(),
        stream: stream.into(),
    }
}

/// `periodMultiplier` and `period` under `el`.
fn period(el: El<'_, '_>) -> Result<Period, FpmlError> {
    let multiplier = el.req("periodMultiplier")?.integer()?;
    let unit = el.req("period")?;
    let unit = match unit.text() {
        "D" => PeriodUnit::Day,
        "W" => PeriodUnit::Week,
        "M" => PeriodUnit::Month,
        "Y" => PeriodUnit::Year,
        "T" => PeriodUnit::Term,
        _ => return Err(unit.bad_value("not D, W, M, Y or T")),
    };
    Ok(Period::new(multiplier, unit))
}

/// A frequency's length in a unit two frequencies compare in: days for a day
/// or week period, months for a month or year one.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Span {
    days: bool,
    count: i32,
}

impl std::fmt::Display for Span {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.count, if self.days { "D" } else { "M" })
    }
}

fn span(p: Period, element: &str, stream: usize) -> Result<Span, FpmlError> {
    let (days, count) = match p.unit {
        PeriodUnit::Day => (true, p.multiplier),
        PeriodUnit::Week => (true, 7 * p.multiplier),
        PeriodUnit::Month => (false, p.multiplier),
        PeriodUnit::Year => (false, 12 * p.multiplier),
        PeriodUnit::Term => {
            return Err(unsupported(
                format!("{element}={}", index::tenor_code(p)),
                stream,
            ));
        }
    };
    Ok(Span { days, count })
}

fn roll(el: El<'_, '_>, stream: usize) -> Result<(RollConvention, bool), FpmlError> {
    match el.text() {
        "EOM" => Ok((RollConvention::Eom, true)),
        "IMM" => Ok((RollConvention::Imm, false)),
        // Day- and week-based periods carry no roll day: each boundary is the
        // last one advanced by the period.
        "NONE" => Ok((RollConvention::Unadjusted, false)),
        text => match text.parse::<u8>() {
            Ok(day @ 1..=30) => Ok((RollConvention::DayOfMonth(day), false)),
            _ => Err(unsupported(format!("rollConvention={text}"), stream)),
        },
    }
}

/// Reads one `swapStream`: its dates, payments, amount, resets and
/// exchanges, in the order the schema states them, into one leg.
#[allow(clippy::too_many_lines)]
pub(crate) fn stream(el: El<'_, '_>, n: usize, us: &str) -> Result<StreamLeg, FpmlError> {
    el.only(
        &[
            "payerPartyReference",
            "receiverPartyReference",
            "calculationPeriodDates",
            "paymentDates",
            "resetDates",
            "calculationPeriodAmount",
            "stubCalculationPeriodAmount",
            "principalExchanges",
            "settlementProvision",
            "cashflows",
        ],
        Some(n),
    )?;
    let we_pay = el.req("payerPartyReference")?.attr("href") == Some(us);

    // --- calculation periods ---------------------------------------------
    let dates = el.req("calculationPeriodDates")?;
    dates.only(
        &[
            "effectiveDate",
            "terminationDate",
            "calculationPeriodDatesAdjustments",
            "firstPeriodStartDate",
            "firstRegularPeriodStartDate",
            "lastRegularPeriodEndDate",
            "calculationPeriodFrequency",
            "stubPeriodType",
        ],
        Some(n),
    )?;
    let anchor = |name: &str| -> Result<(Date, Adjustment), FpmlError> {
        let date = dates.req(name)?;
        Ok((
            date.req("unadjustedDate")?.date()?,
            Adjustment::read(date.req("dateAdjustments")?)?,
        ))
    };
    let (effective, effective_adj) = anchor("effectiveDate")?;
    let (termination, termination_adj) = anchor("terminationDate")?;
    let calc_adj = Adjustment::read(dates.req("calculationPeriodDatesAdjustments")?)?;
    let first_regular = dates
        .child("firstRegularPeriodStartDate")
        .map(El::date)
        .transpose()?;
    let last_regular = dates
        .child("lastRegularPeriodEndDate")
        .map(El::date)
        .transpose()?;
    let frequency = dates.req("calculationPeriodFrequency")?;
    let calc_period = period(frequency)?;
    // A one-term period, or one frequency long enough to span the whole
    // term, has nothing to roll; its convention is `NONE`.
    let single = calc_period.unit == PeriodUnit::Term
        || (frequency.req_text("rollConvention")? == "NONE"
            && crate::statics::calendars::add_period(effective, calc_period) >= termination);
    let (roll, end_of_month) = if single {
        (RollConvention::DayOfMonth(1), false)
    } else {
        roll(frequency.req("rollConvention")?, n)?
    };
    let stub = match dates.child("stubPeriodType") {
        Some(el) => el.parse()?,
        // The regular periods seed from whichever end a stated regular date
        // does not pin, so a lone last-regular date generates backwards.
        None if last_regular.is_some() && first_regular.is_none() => StubPeriodType::ShortInitial,
        None => StubPeriodType::ShortFinal,
    };
    // A one-term frequency is a single period from effective to termination.
    let mut boundaries = if single {
        vec![effective, termination]
    } else {
        Schedule::builder(
            effective,
            termination,
            calc_period,
            calc_adj.calendar.as_ref(),
        )
        .with_business_day_convention(calc_adj.convention)
        .with_roll_convention(roll)
        .with_stub(stub)
        .with_end_of_month(end_of_month)
        .with_terminal_convention(termination_adj.convention)
        .with_first_regular_start(first_regular)
        .with_last_regular_end(last_regular)
        .build()
        .map_err(|e| FpmlError::Build(e.to_string()))?
        .dates
    };
    // The two anchors roll under their own adjustments, not the periods'. A
    // first period starting before the effective date accrues from there.
    boundaries[0] = match dates.child("firstPeriodStartDate") {
        Some(first) => Adjustment::read(first.req("dateAdjustments")?)?
            .apply(first.req("unadjustedDate")?.date()?),
        None => effective_adj.apply(effective),
    };
    let last = boundaries.len() - 1;
    boundaries[last] = termination_adj.apply(termination);
    let periods = boundaries.len() - 1;
    // The same periods before any roll, for a product that observes on
    // unadjusted dates and pays on adjusted ones.
    let mut unadjusted = if single {
        vec![effective, termination]
    } else {
        Schedule::builder(
            effective,
            termination,
            calc_period,
            calc_adj.calendar.as_ref(),
        )
        .with_business_day_convention(BusinessDayConvention::Unadjusted)
        .with_roll_convention(roll)
        .with_stub(stub)
        .with_end_of_month(end_of_month)
        .with_terminal_convention(BusinessDayConvention::Unadjusted)
        .with_first_regular_start(first_regular)
        .with_last_regular_end(last_regular)
        .build()
        .map_err(|e| FpmlError::Build(e.to_string()))?
        .dates
    };
    if let Some(first) = dates.child("firstPeriodStartDate") {
        unadjusted[0] = first.req("unadjustedDate")?.date()?;
    }
    let unadjusted = (unadjusted.len() == boundaries.len()).then_some(unadjusted);

    // --- payments ------------------------------------------------------------
    let payments = el.req("paymentDates")?;
    payments.only(
        &[
            "calculationPeriodDatesReference",
            "paymentFrequency",
            "firstPaymentDate",
            "payRelativeTo",
            "paymentDaysOffset",
            "paymentDatesAdjustments",
        ],
        Some(n),
    )?;
    if let Some(relative) = payments.child("payRelativeTo")
        && relative.text() != "CalculationPeriodEndDate"
    {
        return Err(unsupported(format!("payRelativeTo={}", relative.text()), n));
    }
    let pay_period = period(payments.req("paymentFrequency")?)?;
    // `None` for a one-term calculation frequency, which no reset can divide.
    let calc_months = match calc_period.unit {
        PeriodUnit::Term => None,
        _ => Some(span(calc_period, "calculationPeriodFrequency", n)?),
    };
    let per_payment = match (pay_period.unit, calc_months) {
        // Paid once at term: every calculation period in one payment.
        (PeriodUnit::Term, _) => periods,
        (_, None) => {
            return Err(unsupported(
                format!(
                    "paymentFrequency={} against a one-term calculationPeriodFrequency",
                    index::tenor_code(pay_period)
                ),
                n,
            ));
        }
        (_, Some(calc)) => {
            let pay = span(pay_period, "paymentFrequency", n)?;
            if pay.days != calc.days || pay.count < calc.count || pay.count % calc.count != 0 {
                return Err(unsupported(
                    format!("paymentFrequency={pay} against calculationPeriodFrequency={calc}"),
                    n,
                ));
            }
            usize::try_from(pay.count / calc.count).unwrap_or(1)
        }
    };
    let pay_adj = Adjustment::read(payments.req("paymentDatesAdjustments")?)?;
    let pay_offset = payments
        .child("paymentDaysOffset")
        .map(|o| Offset::read(o, Some(n)))
        .transpose()?;
    let payment_date = |end: Date| match &pay_offset {
        Some(offset) => offset.from(pay_adj.apply(end), &pay_adj),
        None => pay_adj.apply(end),
    };
    // Groups of calculation periods paying together: `(first, last)` indices.
    let groups: Vec<(usize, usize)> = (0..periods)
        .step_by(per_payment)
        .map(|first| (first, (first + per_payment).min(periods) - 1))
        .collect();
    if let Some(stated) = payments.child("firstPaymentDate") {
        // The schema's first payment date is unadjusted.
        let stated = stated.date()?;
        let generated = payment_date(boundaries[groups[0].1 + 1]);
        if pay_adj.apply(stated) != generated {
            return Err(unsupported(
                format!(
                    "paymentDates/firstPaymentDate={stated} (the periods pay first on {generated})"
                ),
                n,
            ));
        }
    }

    // --- amount ----------------------------------------------------------------
    let amount = el.req("calculationPeriodAmount")?;
    if let Some(known) = amount.child("knownAmountSchedule") {
        return known_amounts(known, el, n, we_pay, &boundaries, &groups, &payment_date);
    }
    let calculation = amount.req("calculation")?;
    calculation.only(
        &[
            "notionalSchedule",
            "fxLinkedNotionalSchedule",
            "fixedRateSchedule",
            "floatingRateCalculation",
            "inflationRateCalculation",
            "dayCountFraction",
            "compoundingMethod",
        ],
        Some(n),
    )?;
    let (notional, currency, fx_linked) = match (
        calculation.child("notionalSchedule"),
        calculation.child("fxLinkedNotionalSchedule"),
    ) {
        (Some(schedule), None) => {
            let steps = schedule.req("notionalStepSchedule")?;
            steps.only(&["initialValue", "step", "currency"], Some(n))?;
            (
                Steps::read(steps)?,
                steps.req("currency")?.parse::<Currency>()?,
                false,
            )
        }
        (None, Some(linked)) => {
            linked.only(
                &[
                    "constantNotionalScheduleReference",
                    "initialValue",
                    "varyingNotionalCurrency",
                    "varyingNotionalFixingDates",
                    "fxSpotRateSource",
                    "varyingNotionalInterimExchangePaymentDates",
                ],
                Some(n),
            )?;
            // Limitation: the varying notional is taken at parity with the
            // constant one, since the document states no spot; the leg resets
            // to the forward from there. Upgrade when a reader needs the
            // inception spot from a rate source.
            let constant = linked
                .referenced("constantNotionalSchedule")?
                .req("notionalStepSchedule")?;
            let mut steps = Steps::read(constant)?;
            // A stated initial value is the varying notional itself, in its
            // own currency, at the deal's FX.
            if let Some(initial) = linked.child("initialValue") {
                let initial = initial.decimal()?;
                let scale = initial / steps.initial;
                steps.initial = initial;
                for (_, value) in &mut steps.steps {
                    *value *= scale;
                }
            }
            (
                steps,
                linked.req("varyingNotionalCurrency")?.parse::<Currency>()?,
                true,
            )
        }
        _ => {
            return Err(unsupported(
                "calculation without exactly one notional schedule",
                n,
            ));
        }
    };
    let day_count: DayCountFraction = calculation.req("dayCountFraction")?.parse()?;
    let compounding = match calculation.child("compoundingMethod").map(El::text) {
        None | Some("None") => None,
        Some("Flat") => Some(ResetCompounding::Flat),
        Some("Straight") => Some(ResetCompounding::Straight),
        Some("SpreadExclusive") => Some(ResetCompounding::SpreadExclusive),
        Some(other) => return Err(unsupported(format!("compoundingMethod={other}"), n)),
    };
    let mut bounds = Vec::new();
    let rate = match (
        calculation.child("fixedRateSchedule"),
        calculation
            .child("floatingRateCalculation")
            .or_else(|| calculation.child("inflationRateCalculation")),
    ) {
        (None, Some(inflation)) if inflation.name() == "inflationRateCalculation" => {
            if compounding.is_some() {
                return Err(unsupported("compoundingMethod on an inflation stream", n));
            }
            Rate::Inflation(InflationTerms::read(inflation, n)?)
        }
        (Some(fixed), None) => {
            fixed.only(&["initialValue", "step"], Some(n))?;
            if compounding.is_some() {
                return Err(unsupported("compoundingMethod on a fixed stream", n));
            }
            Rate::Fixed(Steps::read(fixed)?)
        }
        (None, Some(floating)) => {
            // Overnight final-rate rounding belongs to payment calculation.
            floating.only(
                &[
                    "floatingRateIndex",
                    "indexTenor",
                    "calculationParameters",
                    "spreadSchedule",
                    "floatingRateMultiplierSchedule",
                    "capRateSchedule",
                    "floorRateSchedule",
                    "finalRateRounding",
                ],
                Some(n),
            )?;
            for (name, cap) in [("capRateSchedule", true), ("floorRateSchedule", false)] {
                if let Some(schedule) = floating.child(name) {
                    schedule.only(&["initialValue", "step", "buyer", "seller"], Some(n))?;
                    bounds.push(Bound {
                        cap,
                        strikes: Steps::read(schedule)?,
                        receiver_buys: schedule.req_text("buyer")? == "Receiver",
                    });
                }
            }
            let flat = |name: &str, default: f64| -> Result<f64, FpmlError> {
                match floating.child(name) {
                    None => Ok(default),
                    Some(schedule) => {
                        let steps = Steps::read(schedule)?;
                        if !steps.steps.is_empty() {
                            return Err(unsupported(format!("{name}/step"), n));
                        }
                        Ok(steps.initial)
                    }
                }
            };
            let scheme = floating.req_text("floatingRateIndex")?;
            if let Some(index) = index::overnight(scheme) {
                if el.has("stubCalculationPeriodAmount") {
                    return Err(unsupported(
                        "stubCalculationPeriodAmount on an overnight stream",
                        n,
                    ));
                }
                let (accumulation, conventions, calendar) =
                    match floating.child("calculationParameters") {
                        Some(params) => calculation_parameters(params, Some(n), &index)?,
                        None if index::compounds_by_name(scheme) => (
                            AccrualCompounding::Compounded,
                            ObservationConventions::default(),
                            index.fixing_calendar.clone(),
                        ),
                        None => {
                            return Err(FpmlError::Missing {
                                element: "calculationParameters".to_string(),
                                under: format!("floatingRateCalculation of swap stream {n}"),
                            });
                        }
                    };
                let rounding_precision = floating
                    .child("finalRateRounding")
                    .map(|rule| {
                        rule.only(&["roundingDirection", "precision"], Some(n))?;
                        if rule.req_text("roundingDirection")? != "Nearest" {
                            return Err(unsupported(
                                "overnight finalRateRounding requires Nearest",
                                n,
                            ));
                        }
                        let precision: u8 = rule.req("precision")?.parse()?;
                        if precision > 16 {
                            return Err(unsupported(
                                "overnight rounding precision outside 0..16",
                                n,
                            ));
                        }
                        Ok(precision)
                    })
                    .transpose()?;
                Rate::Overnight {
                    rounding_precision,
                    index,
                    spread: flat("spreadSchedule", 0.0)?,
                    gearing: flat("floatingRateMultiplierSchedule", 1.0)?,
                    accumulation,
                    conventions,
                    calendar,
                }
            } else {
                if floating.has("finalRateRounding") {
                    return Err(unsupported(
                        "finalRateRounding on a non-overnight stream",
                        n,
                    ));
                }
                if floating.has("calculationParameters") {
                    return Err(unsupported(
                        format!("floatingRateCalculation/calculationParameters on {scheme}"),
                        n,
                    ));
                }
                let index = floating_index(floating)?;
                let (initial_stub, final_stub) = match el.child("stubCalculationPeriodAmount") {
                    None => (None, None),
                    Some(stub) => {
                        stub.only(
                            &[
                                "calculationPeriodDatesReference",
                                "initialStub",
                                "finalStub",
                            ],
                            Some(n),
                        )?;
                        (
                            stub.child("initialStub")
                                .map(|s| StubRate::read(s, n))
                                .transpose()?,
                            stub.child("finalStub")
                                .map(|s| StubRate::read(s, n))
                                .transpose()?,
                        )
                    }
                };
                Rate::Floating {
                    index,
                    spread: flat("spreadSchedule", 0.0)?,
                    gearing: flat("floatingRateMultiplierSchedule", 1.0)?,
                    compounding,
                    initial_stub,
                    final_stub,
                }
            }
        }
        _ => {
            return Err(unsupported(
                "calculation without exactly one of fixedRateSchedule and floatingRateCalculation",
                n,
            ));
        }
    };
    if matches!(rate, Rate::Fixed(_)) && el.has("stubCalculationPeriodAmount") {
        return Err(unsupported(
            "stubCalculationPeriodAmount on a fixed stream",
            n,
        ));
    }

    // --- resets ----------------------------------------------------------------
    let fixings: Option<Vec<Date>> = match (el.child("resetDates"), &rate) {
        // An overnight rate observes every business day of its period; the
        // stream's reset dates restate the period and are not read.
        (_, Rate::Overnight { .. } | Rate::Inflation(_)) | (None, Rate::Fixed(_)) => None,
        (Some(_), Rate::Fixed(_)) => return Err(unsupported("resetDates on a fixed stream", n)),
        (None, Rate::Floating { .. }) => {
            return Err(FpmlError::Missing {
                element: "resetDates".to_string(),
                under: "swapStream".to_string(),
            });
        }
        (Some(resets), Rate::Floating { .. }) => {
            resets.only(
                &[
                    "calculationPeriodDatesReference",
                    "resetRelativeTo",
                    "fixingDates",
                    "resetFrequency",
                    "resetDatesAdjustments",
                ],
                Some(n),
            )?;
            let at_end = match resets.child("resetRelativeTo").map(El::text) {
                None | Some("CalculationPeriodStartDate") => false,
                Some("CalculationPeriodEndDate") => true,
                Some(other) => return Err(unsupported(format!("resetRelativeTo={other}"), n)),
            };
            let reset_months = span(period(resets.req("resetFrequency")?)?, "resetFrequency", n)?;
            if Some(reset_months) != calc_months {
                return Err(unsupported(
                    format!(
                        "resetFrequency={reset_months} against calculationPeriodFrequency={}",
                        index::tenor_code(calc_period)
                    ),
                    n,
                ));
            }
            let reset_adj = Adjustment::read(resets.req("resetDatesAdjustments")?)?;
            let fixing = resets.req("fixingDates")?;
            fixing.only(
                &[
                    "periodMultiplier",
                    "period",
                    "dayType",
                    "businessDayConvention",
                    "businessCenters",
                    "businessCentersReference",
                    "dateRelativeTo",
                ],
                Some(n),
            )?;
            let offset = Offset::read(fixing, Some(n))?;
            let fixing_adj = Adjustment::read(fixing)?;
            Some(
                (0..periods)
                    .map(|i| {
                        let reset = reset_adj.apply(boundaries[if at_end { i + 1 } else { i }]);
                        offset.from(reset, &fixing_adj)
                    })
                    .collect(),
            )
        }
    };

    // --- exchanges -------------------------------------------------------------
    let exchanges = match el.child("principalExchanges") {
        None => None,
        Some(x) => {
            x.only(
                &["initialExchange", "finalExchange", "intermediateExchange"],
                Some(n),
            )?;
            Some(Exchanges {
                initial: x.req("initialExchange")?.boolean()?,
                final_: x.req("finalExchange")?.boolean()?,
            })
        }
    };

    // --- coupons ---------------------------------------------------------------
    let direction = if we_pay {
        Direction::Pay
    } else {
        Direction::Receive
    };
    let ordinal = |d: Date| crate::dates::ordinal(d);
    let mut coupons = Vec::with_capacity(groups.len());
    for (g, &(first, last)) in groups.iter().enumerate() {
        let (start, end) = (boundaries[first], boundaries[last + 1]);
        let pay = payment_date(end);
        let accrual = day_count.year_fraction(start, end);
        let coupon = match &rate {
            // The swap is built from the stream's terms and dates, not its
            // coupons.
            Rate::Inflation(_) => continue,
            Rate::Overnight {
                rounding_precision,
                index,
                spread,
                gearing,
                accumulation,
                conventions,
                calendar,
            } => {
                // Grouped monthly calculation periods are not daily observations.
                // Do not silently substitute daily compounding for those terms.
                let mode = match compounding {
                    Some(ResetCompounding::Straight)
                        if first == last
                            || calc_months
                                == Some(Span {
                                    days: true,
                                    count: 1,
                                }) =>
                    {
                        crate::OvernightSpreadCompounding::Daily
                    }
                    Some(ResetCompounding::SpreadExclusive) => {
                        crate::OvernightSpreadCompounding::Simple
                    }
                    _ if *spread != 0.0 && (first != last || compounding.is_some()) => {
                        return Err(unsupported(
                            "unsupported compoundingMethod with an overnight spread",
                            n,
                        ));
                    }
                    _ => crate::OvernightSpreadCompounding::Simple,
                };
                mode.validate(*accumulation, *spread, *rounding_precision)
                    .map_err(|e| unsupported(e.message(), n))?;
                let observations =
                    conventions.observations(calendar.as_ref(), start, end, index.day_count);
                let mut coupon = OvernightCoupon::new(crate::OvernightCouponTerms {
                    accrual_start: start,
                    accrual_end: end,
                    payment_date: pay,
                    notional: notional.at(start),
                    gearing: *gearing,
                    spread: *spread,
                    day_count,
                    currency,
                    index: index.code(),
                    observations,
                    accumulation: *accumulation,
                })
                .map_err(|e| FpmlError::Build(e.to_string()))?;
                coupon.spread_compounding = mode;
                coupon.rounding_precision = *rounding_precision;
                coupon.observation_cap = conventions.cap;
                coupon.observation_floor = conventions.floor;
                AnyCoupon::Overnight(coupon)
            }
            Rate::Fixed(rates) => {
                if first != last {
                    return Err(unsupported(
                        "paymentFrequency longer than calculationPeriodFrequency on a fixed stream",
                        n,
                    ));
                }
                AnyCoupon::Fixed(FixedRateCoupon {
                    accrual_start: start,
                    accrual_end: end,
                    payment_date: pay,
                    notional: notional.at(start),
                    fixed_rate: rates.at(start),
                    day_count,
                    accrual,
                    payment_ordinal: ordinal(pay),
                    currency,
                })
            }
            Rate::Floating {
                index,
                spread,
                gearing,
                compounding,
                initial_stub,
                final_stub,
            } => {
                let fixings = fixings.as_ref().expect("a floating stream has fixings");
                let stub = match g {
                    0 => initial_stub.as_ref(),
                    _ if g + 1 == groups.len() => final_stub.as_ref(),
                    _ => None,
                };
                if first == last {
                    let interpolation = match stub {
                        Some(StubRate::Interpolated(shorter, longer)) => {
                            interpolated_stub(index, shorter, longer, start, end)
                                .map_err(|e| FpmlError::Build(e.to_string()))?
                        }
                        // One other tenor: the interpolation's shorter end at
                        // full weight, so the coupon stays on the leg's index.
                        Some(StubRate::Index(tenor)) => {
                            let from = index.value_date(start);
                            let to = tenor.maturity_date(from);
                            let window = FixingWindow {
                                start: from,
                                end: to,
                                tau: tenor.day_count.year_fraction(from, to),
                            };
                            let read = StubTenor {
                                index: tenor.code(),
                                window,
                            };
                            Some(InterpolatedStub {
                                shorter: read.clone(),
                                longer: read,
                                weight: 0.0,
                            })
                        }
                        None => None,
                    };
                    AnyCoupon::Ibor(IborCoupon {
                        accrual_start: start,
                        accrual_end: end,
                        payment_date: pay,
                        notional: notional.at(start),
                        gearing: *gearing,
                        spread: *spread,
                        index: index.code(),
                        fixing_date: Some(fixings[first]),
                        day_count,
                        accrual,
                        accrual_start_ordinal: ordinal(start),
                        accrual_end_ordinal: ordinal(end),
                        payment_ordinal: ordinal(pay),
                        currency,
                        fixing_window: term_fixing_window(index, start, end),
                        interpolation,
                        payoff: None,
                    })
                } else {
                    let Some(method) = compounding else {
                        return Err(unsupported(
                            "paymentFrequency longer than calculationPeriodFrequency without a compoundingMethod",
                            n,
                        ));
                    };
                    if stub.is_some() {
                        return Err(unsupported("a stub on a compounding stream", n));
                    }
                    let resets = (first..=last)
                        .map(|i| {
                            let (s, e) = (boundaries[i], boundaries[i + 1]);
                            Reset {
                                accrual_start: s,
                                accrual_end: e,
                                tau: day_count.year_fraction(s, e),
                                fixing_date: fixings[i],
                                window: term_fixing_window(index, s, e)
                                    .unwrap_or_else(|| index_tenor_window(index, s)),
                            }
                        })
                        .collect();
                    AnyCoupon::MultiReset(MultiResetCoupon {
                        accrual_start: start,
                        accrual_end: end,
                        payment_date: pay,
                        payment_ordinal: ordinal(pay),
                        notional: notional.at(start),
                        gearing: *gearing,
                        spread: *spread,
                        index: index.code(),
                        day_count,
                        accrual,
                        currency,
                        resets,
                        method: *method,
                        stub: None,
                    })
                }
            }
        };
        coupons.push(coupon);
    }
    let (fixed, index_code, spread) = match &rate {
        Rate::Fixed(_) => (true, None, 0.0),
        Rate::Floating { index, spread, .. } => (false, Some(index.code()), *spread),
        Rate::Overnight { index, spread, .. } => (false, Some(index.code()), *spread),
        Rate::Inflation(_) => (false, None, 0.0),
    };
    let payments = groups
        .iter()
        .map(|&(first, last)| {
            let end = boundaries[last + 1];
            (boundaries[first], end, payment_date(end))
        })
        .collect();
    let inflation = match rate {
        Rate::Inflation(terms) => Some(terms),
        _ => None,
    };
    Ok(StreamLeg {
        leg: Leg::new(coupons, direction),
        we_pay,
        currency,
        notional: notional.initial,
        index: index_code,
        spread,
        fixed,
        exchanges,
        fx_linked,
        bounds,
        inflation,
        payments,
        unadjusted,
        payment_adjustment: Some(pay_adj),
        per_payment,
        nds: el
            .child("settlementProvision")
            .map(|p| Nds::read(p, n, currency))
            .transpose()?,
    })
}

/// A stream whose `knownAmountSchedule` states what each payment pays: one
/// dated amount per payment, the amount in force at its period's start.
fn known_amounts(
    known: El<'_, '_>,
    el: El<'_, '_>,
    n: usize,
    we_pay: bool,
    boundaries: &[Date],
    groups: &[(usize, usize)],
    payment_date: &dyn Fn(Date) -> Date,
) -> Result<StreamLeg, FpmlError> {
    known.only(&["initialValue", "step", "currency"], Some(n))?;
    for name in [
        "resetDates",
        "stubCalculationPeriodAmount",
        "principalExchanges",
    ] {
        if el.has(name) {
            return Err(unsupported(
                format!("{name} on a knownAmountSchedule stream"),
                n,
            ));
        }
    }
    let amounts = Steps::read(known)?;
    let currency: Currency = known.req("currency")?.parse()?;
    let coupons = groups
        .iter()
        .map(|&(first, last)| {
            let pay = payment_date(boundaries[last + 1]);
            AnyCoupon::Redemption(Redemption {
                payment_date: pay,
                payment_ordinal: crate::dates::ordinal(pay),
                amount: amounts.at(boundaries[first]),
                currency,
            })
        })
        .collect();
    Ok(StreamLeg {
        leg: Leg::new(
            coupons,
            if we_pay {
                Direction::Pay
            } else {
                Direction::Receive
            },
        ),
        we_pay,
        currency,
        notional: amounts.initial,
        index: None,
        spread: 0.0,
        fixed: true,
        exchanges: None,
        fx_linked: false,
        bounds: Vec::new(),
        nds: None,
        inflation: None,
        payments: Vec::new(),
        unadjusted: None,
        payment_adjustment: None,
        per_payment: 1,
    })
}

/// Reads `calculationParameters`: how an overnight rate accumulates, on
/// which business days, and the lookback, lockout or observation shift and
/// daily bounds it observes under.
///
/// An offset with no `offsetDays` is ISDA's default of five business days.
pub(crate) fn calculation_parameters(
    params: El<'_, '_>,
    stream: Option<usize>,
    index: &OvernightIndex,
) -> Result<
    (
        AccrualCompounding,
        ObservationConventions,
        Arc<dyn Calendar>,
    ),
    FpmlError,
> {
    params.only(
        &[
            "calculationMethod",
            "applicableBusinessDays",
            "lookback",
            "lockout",
            "observationShift",
            "observationCapRate",
            "observationFloorRate",
        ],
        stream,
    )?;
    let accumulation = match params.req_text("calculationMethod")? {
        // Limitation: the published compounded index is read as the daily
        // compounding it publishes, without the index's own rounding; read
        // the index levels if a book needs the rounding.
        "Compounding" | "CompoundedIndex" => AccrualCompounding::Compounded,
        "Averaging" => AccrualCompounding::Simple,
        other => return Err(unsupported(format!("calculationMethod={other}"), stream)),
    };
    let calendar = match params.child("applicableBusinessDays") {
        Some(days) => {
            let centres = days.referenced("businessCenters")?;
            let codes: Vec<&str> = centres.children("businessCenter").map(El::text).collect();
            lookup(&codes.join(",")).map_err(|e| FpmlError::Build(e.to_string()))?
        }
        None => index.fixing_calendar.clone(),
    };
    // An unstated length is the default: five Applicable Business Days,
    // where the Compounding/Averaging Matrix sets none (ISDA FAQs on the
    // Compounding/Averaging Supplement, carried into the 2021 Definitions).
    // Limitation: no matrix version is read; read its per-index default if a
    // later version states one.
    let offset = |el: El<'_, '_>| -> Result<u32, FpmlError> {
        match el.child("offsetDays") {
            None => Ok(5),
            Some(days) => {
                u32::try_from(days.integer()?).map_err(|_| days.bad_value("not a day count"))
            }
        }
    };
    let mut conventions = ObservationConventions::default();
    if let Some(lookback) = params.child("lookback") {
        conventions.lookback = offset(lookback)?;
    }
    if let Some(lockout) = params.child("lockout") {
        conventions.cutoff = offset(lockout)?;
    }
    if let Some(shift) = params.child("observationShift") {
        shift.only(
            &[
                "offsetDays",
                "observationPeriodDates",
                "additionalBusinessDays",
            ],
            stream,
        )?;
        match shift.req_text("observationPeriodDates")? {
            "Standard" => {}
            other => {
                return Err(unsupported(
                    format!("observationShift/observationPeriodDates={other}"),
                    stream,
                ));
            }
        }
        if shift.has("additionalBusinessDays") {
            return Err(unsupported(
                "observationShift/additionalBusinessDays",
                stream,
            ));
        }
        conventions.shift = offset(shift)?;
    }
    conventions.cap = params
        .child("observationCapRate")
        .map(El::decimal)
        .transpose()?;
    conventions.floor = params
        .child("observationFloorRate")
        .map(El::decimal)
        .transpose()?;
    Ok((accumulation, conventions, calendar))
}

/// A tenor's rough length in days, enough to order two stub tenors.
fn approximate_days(p: Period) -> i32 {
    match p.unit {
        PeriodUnit::Day => p.multiplier,
        PeriodUnit::Week => 7 * p.multiplier,
        PeriodUnit::Month => 30 * p.multiplier,
        PeriodUnit::Year => 365 * p.multiplier,
        PeriodUnit::Term => i32::MAX,
    }
}

/// `floatingRateIndex` and `indexTenor` under `el`, resolved.
fn floating_index(el: El<'_, '_>) -> Result<IborIndex, FpmlError> {
    let scheme = el.req_text("floatingRateIndex")?;
    let tenor = period(el.req("indexTenor")?)?;
    index::resolve(scheme, &tenor)
}

/// Reads a `swap` element into a swap, the reporting party being the one
/// `ctx` names, with the zero-based leg index each stream was read into: a swap orders
/// its legs by role (fixed then floating, or paid then received), not by
/// the document's stream order.
#[allow(clippy::too_many_lines)]
pub(crate) fn read(
    swap: El<'_, '_>,
    ctx: &Context<'_>,
) -> Result<(AnyInstrument, [usize; 2]), FpmlError> {
    swap.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "swapStream",
            "earlyTerminationProvision",
            "cancelableProvision",
            "additionalPayment",
        ],
        None,
    )?;
    let us = ctx.us.as_str();
    let streams: Vec<El<'_, '_>> = swap.children("swapStream").collect();
    if streams.len() != 2 {
        return Err(FpmlError::Unsupported {
            element: format!("swap with {} streams", streams.len()),
            stream: None,
        });
    }
    let first = stream(streams[0], 1, us)?;
    let second = stream(streams[1], 2, us)?;
    for (s, n) in [(&first, 1), (&second, 2)] {
        if let Some(b) = s.bounds.first() {
            let name = if b.cap {
                "capRateSchedule"
            } else {
                "floorRateSchedule"
            };
            return Err(unsupported(
                format!("floatingRateCalculation/{name} on a swap"),
                n,
            ));
        }
    }
    if first.inflation.is_some() || second.inflation.is_some() {
        return super::inflation::read(first, second, ctx);
    }
    if first.we_pay == second.we_pay {
        return Err(FpmlError::Unsupported {
            element: "both streams on the same side of the reporting party".to_string(),
            stream: None,
        });
    }

    if first.currency == second.currency {
        for (s, n) in [(&first, 1), (&second, 2)] {
            if s.exchanges.is_some() {
                return Err(unsupported(
                    "principalExchanges on a single-currency swap",
                    n,
                ));
            }
            if s.fx_linked {
                return Err(unsupported(
                    "fxLinkedNotionalSchedule on a single-currency swap",
                    n,
                ));
            }
        }
        let (fixed, floating, legs) = match (first.fixed, second.fixed) {
            (true, false) => (first, second, [0, 1]),
            (false, true) => (second, first, [1, 0]),
            (true, true) => {
                return Err(FpmlError::Unsupported {
                    element: "two fixed streams".to_string(),
                    stream: None,
                });
            }
            (false, false) => return basis(first, second, ctx),
        };
        let collateral = ctx.collateral(fixed.currency);
        let nds = match (fixed.nds, floating.nds) {
            (None, None) => None,
            (Some(a), Some(b)) if a.settlement == b.settlement && a.source == b.source => Some(a),
            _ => {
                return Err(FpmlError::Unsupported {
                    element: "settlementProvision on one stream and not the other".to_string(),
                    stream: None,
                });
            }
        };
        let swap = crate::products::swap_from_legs(fixed.leg, floating.leg, collateral)
            .map_err(|e| FpmlError::Build(e.to_string()))?;
        let Some(nds) = nds else {
            return Ok((swap, legs));
        };
        let settled =
            |e: crate::cashflows::legs::NonDeliverableError| FpmlError::Build(e.to_string());
        let swap = match swap {
            AnyInstrument::Vanilla(s) => {
                let (ff, fl) = (nds.conversions(&s.fixed), nds.conversions(&s.floating));
                AnyInstrument::Vanilla(
                    s.settled_in(nds.settlement, nds.source.as_str(), ff, fl)
                        .map_err(settled)?,
                )
            }
            AnyInstrument::Ois(s) => {
                let (ff, fl) = (nds.conversions(&s.fixed), nds.conversions(&s.floating));
                AnyInstrument::Ois(
                    s.settled_in(nds.settlement, nds.source.as_str(), ff, fl)
                        .map_err(settled)?,
                )
            }
            other => {
                return Err(FpmlError::Unsupported {
                    element: format!("settlementProvision on a {}", other.product_name()),
                    stream: None,
                });
            }
        };
        return Ok((swap, legs));
    }

    let cross = |s: StreamLeg, n: usize| -> Result<CrossCurrencyLeg, FpmlError> {
        let Some(exchanges) = &s.exchanges else {
            return Err(unsupported(
                "cross-currency stream without principalExchanges",
                n,
            ));
        };
        if !exchanges.final_ {
            return Err(unsupported("principalExchanges/finalExchange=false", n));
        }
        // A non-deliverable stream's coupons settle at the fixing, as
        // helixio's NDCCS templates settle theirs.
        let coupons = match &s.nds {
            None => s.leg,
            Some(nds) => {
                let conversions = nds.conversions(&s.leg);
                s.leg
                    .with_non_deliverable(crate::cashflows::legs::NonDeliverable {
                        settlement: nds.settlement,
                        fx_index: nds.source.as_str().into(),
                        conversions,
                    })
                    .map_err(|e| FpmlError::Build(e.to_string()))?
            }
        };
        let leg = CrossCurrencyLeg::new(
            coupons,
            s.currency,
            ctx.collateral(s.currency),
            s.index,
            s.notional,
            s.spread,
        );
        Ok(if exchanges.initial {
            leg
        } else {
            leg.without_initial_exchange()
        })
    };
    let resetting = [&first, &second]
        .into_iter()
        .find(|s| s.fx_linked)
        .map(|s| s.we_pay)
        .map(|we_pay| {
            if we_pay {
                Direction::Pay
            } else {
                Direction::Receive
            }
        });
    let (pay, recv, legs) = if first.we_pay {
        (cross(first, 1)?, cross(second, 2)?, [0, 1])
    } else {
        (cross(second, 2)?, cross(first, 1)?, [1, 0])
    };
    let fx_spot = recv.notional / pay.notional;
    let mut swap = CrossCurrencySwap::new(pay, recv, fx_spot);
    if let Some(leg) = resetting {
        swap = swap.with_mtm_resetting(leg);
    }
    Ok((AnyInstrument::CrossCurrency(Box::new(swap)), legs))
}

#[allow(clippy::match_same_arms)]
/// Two floating streams in one currency: a tenor basis swap, the spread on
/// the stream that states one. The legs keep their own sides, so the spread
/// leg may be paid.
fn basis(
    first: StreamLeg,
    second: StreamLeg,
    ctx: &Context<'_>,
) -> Result<(AnyInstrument, [usize; 2]), FpmlError> {
    let (spread_leg, base_leg, legs) = match (first.spread != 0.0, second.spread != 0.0) {
        (true, true) => {
            return Err(FpmlError::Unsupported {
                element: "spreadSchedule on both floating streams".to_string(),
                stream: None,
            });
        }
        (false, true) => (second, first, [1, 0]),
        (true, false) => (first, second, [0, 1]),
        // No spread: the received stream carries the (zero) basis.
        (false, false) if second.we_pay => (first, second, [0, 1]),
        (false, false) => (second, first, [1, 0]),
    };
    let index = |s: &StreamLeg| s.index.clone().expect("a floating stream has an index");
    let swap = TenorBasisSwap {
        currency: spread_leg.currency,
        collateral: ctx.collateral(spread_leg.currency),
        spread_index: index(&spread_leg),
        base_index: index(&base_leg),
        spread: spread_leg.spread,
        spread_leg: spread_leg.leg,
        base_leg: base_leg.leg,
    };
    Ok((AnyInstrument::TenorBasis(Box::new(swap)), legs))
}

/// Reads a `swap` product: the swap, then each `additionalPayment` the
/// reporting party pays or receives as a fee.
pub(crate) fn read_product<'a, 'd>(
    swap: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    let (swap_instrument, legs) = read(swap, ctx)?;
    let (instrument, underlying) = super::swaption::provisions(swap, swap_instrument, ctx)?;
    let mut components = vec![Component::product(instrument)];
    for (n, fee) in swap
        .children("additionalPayment")
        .map(|p| payment(p, ctx))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .enumerate()
    {
        components.push(Component {
            suffix: format!("/fee/{}", n + 1),
            instrument: fee,
            quantity: 1.0,
        });
    }
    Ok(Read {
        components,
        underlying,
        streams: Some(swap),
        leg_of_stream: legs.to_vec(),
    })
}

#[cfg(test)]
mod overnight_tests {
    use super::{AnyCoupon, El, stream};
    use crate::OvernightSpreadCompounding;

    #[test]
    fn overnight_stream_preserves_margin_and_rate_grid() {
        let xml = r#"<swapStream>
            <payerPartyReference href="a"/><receiverPartyReference href="b"/>
            <calculationPeriodDates>
              <effectiveDate><unadjustedDate>2028-02-09</unadjustedDate>
                <dateAdjustments><businessDayConvention>NONE</businessDayConvention></dateAdjustments>
              </effectiveDate>
              <terminationDate><unadjustedDate>2028-03-09</unadjustedDate>
                <dateAdjustments><businessDayConvention>NONE</businessDayConvention></dateAdjustments>
              </terminationDate>
              <calculationPeriodDatesAdjustments><businessDayConvention>NONE</businessDayConvention></calculationPeriodDatesAdjustments>
              <calculationPeriodFrequency><periodMultiplier>1</periodMultiplier><period>M</period><rollConvention>NONE</rollConvention></calculationPeriodFrequency>
            </calculationPeriodDates>
            <paymentDates>
              <paymentFrequency><periodMultiplier>1</periodMultiplier><period>M</period></paymentFrequency>
              <paymentDatesAdjustments><businessDayConvention>NONE</businessDayConvention></paymentDatesAdjustments>
            </paymentDates>
            <calculationPeriodAmount><calculation>
              <notionalSchedule><notionalStepSchedule><initialValue>81000</initialValue><currency>USD</currency></notionalStepSchedule></notionalSchedule>
              <floatingRateCalculation>
                <floatingRateIndex>USD-SOFR-COMPOUND</floatingRateIndex>
                <spreadSchedule><initialValue>-0.0019</initialValue></spreadSchedule>
                <finalRateRounding><roundingDirection>Nearest</roundingDirection><precision>7</precision></finalRateRounding>
              </floatingRateCalculation>
              <dayCountFraction>ACT/360</dayCountFraction>
              <compoundingMethod>Straight</compoundingMethod>
            </calculation></calculationPeriodAmount>
        </swapStream>"#;
        let read = |text: &str| {
            let doc = roxmltree::Document::parse(text).unwrap();
            stream(El(doc.root_element()), 1, "a")
        };
        let parsed = read(xml).unwrap();
        let [AnyCoupon::Overnight(coupon)] = parsed.leg.coupons() else {
            panic!("expected one overnight coupon")
        };
        assert_eq!(coupon.spread_compounding, OvernightSpreadCompounding::Daily);
        assert_eq!(coupon.rounding_precision, Some(7));
        assert_eq!(coupon.spread, -0.0019);
        assert!(read(&xml.replace("Nearest", "Up")).is_err());
        assert!(read(&xml.replace(">7<", ">17<")).is_err());
    }
}

#[cfg(test)]
mod refusal_tests {
    use super::{El, Offset, OvernightIndex, calculation_parameters};

    const OFFSET: &str = "<fixingDateOffset><periodMultiplier>-1</periodMultiplier>\
        <period>M</period></fixingDateOffset>";

    /// A refusal names a swap stream only where the element sits in one: a
    /// swaption's exercise date or a FRA's fixing offset belongs to none.
    #[test]
    fn an_offset_outside_a_stream_names_no_stream() {
        let doc = roxmltree::Document::parse(OFFSET).unwrap();
        let outside = Offset::read(El(doc.root_element()), None)
            .err()
            .expect("refused");
        assert_eq!(
            outside.to_string(),
            "<fixingDateOffset/period=-1M> is not supported"
        );
        let inside = Offset::read(El(doc.root_element()), Some(2))
            .err()
            .expect("refused");
        assert_eq!(
            inside.to_string(),
            "swap stream 2: <fixingDateOffset/period=-1M> is not supported"
        );
    }

    /// A return swap's overnight leg reads its calculation parameters outside
    /// any swap stream.
    #[test]
    fn calculation_parameters_outside_a_stream_name_no_stream() {
        let xml = "<calculationParameters><calculationMethod>Median</calculationMethod>\
            </calculationParameters>";
        let doc = roxmltree::Document::parse(xml).unwrap();
        let index: OvernightIndex =
            crate::fpml::index::overnight("USD-SOFR-COMPOUND").expect("a registered index");
        let outside = calculation_parameters(El(doc.root_element()), None, &index)
            .err()
            .expect("refused");
        assert_eq!(
            outside.to_string(),
            "<calculationMethod=Median> is not supported"
        );
        let inside = calculation_parameters(El(doc.root_element()), Some(1), &index)
            .err()
            .expect("refused");
        assert_eq!(
            inside.to_string(),
            "swap stream 1: <calculationMethod=Median> is not supported"
        );
    }
}
