//! Business-day, roll, stub, frequency, compounding and rate conventions.
//!
//! Houses `BusinessDayConvention`, `RollConvention`, `StubPeriodType` and
//! `Frequency` among others. Names follow FpML where FpML has one.

use jiff::civil::Date;

use crate::qad::Real;

use crate::core::vocabulary::{impl_code_vocabulary, impl_vocabulary};
use crate::statics::calendars::last_day_of_month;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::time::day_of_week::{DayOfWeek, nth_weekday};
use crate::statics::time::period::{Period, PeriodUnit};

/// How sub-period (or whole-life) accrual is composed into a single rate.
///
/// Distinct from [`Compounding`], which is a *rate quotation* convention (how a
/// quoted rate converts to a discount factor). This one composes realised
/// accrual within a coupon; the two overlap in variant spelling (`Simple`,
/// `Continuous`) but are never interchangeable.
///
/// Filed here rather than with the cashflow types that consume it: it is a
/// convention — declared reference data, resolved at runtime — and instrument
/// templates need it, which would otherwise make the reference-data layer
/// depend on the cashflow layer above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AccrualCompounding {
    /// `Σ rᵢ·τᵢ` — linear accrual. The default.
    #[default]
    Simple,
    /// `Π(1 + rᵢ·τᵢ) − 1` — geometric (overnight-style) accrual.
    Compounded,
    /// `exp(Σ rᵢ·τᵢ) − 1` — continuous accrual.
    Continuous,
}

// `"compound"` is a genuine abbreviation of `Compounded` (not derivable by the
// normalizer), so it stays as an accepted alias.
//
// `"averaged"` is the overnight market's word for `Simple`: a Fed Funds leg is
// an *averaged* leg, never a "simple" one. Accepted rather than canonical —
// `code()` still emits `"Simple"` — because the two are the same accrual, and a
// vocabulary that refused the word a desk actually uses would be a vocabulary
// its users route around.
impl_vocabulary! {
    AccrualCompounding, "accrual compounding";
    Simple     => "simple", ["averaged", "average"];
    Compounded => "compounded", ["compound"];
    Continuous => "continuous";
}

/// Which side of the fixed rate a holder is on: a **payer** pays fixed and
/// receives floating, a **receiver** the reverse. The word the desk uses for
/// a swap, and for the swap a swaption gives the right to enter — a payer
/// swaption is a call on the forward swap rate, a receiver a put.
///
/// Filed here for the same reason as [`AccrualCompounding`]: it classifies a
/// contract convention and is named by swaption *templates*, so keeping it with
/// the instrument would invert the layering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Side {
    /// Pays fixed (`+1`): a call on the swap rate.
    Payer,
    /// Receives fixed (`−1`): a put on the swap rate.
    Receiver,
}

impl_vocabulary! {
    Side, "side";
    Payer    => "payer";
    Receiver => "receiver";
}

impl crate::core::sides::TradeSide for Side {
    fn sign(self) -> f64 {
        match self {
            Side::Payer => 1.0,
            Side::Receiver => -1.0,
        }
    }

    fn reversed(self) -> Self {
        match self {
            Side::Payer => Side::Receiver,
            Side::Receiver => Side::Payer,
        }
    }
}

/// How a non-business date is rolled to a business date (FpML
/// `BusinessDayConventionEnum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BusinessDayConvention {
    /// Roll to the next business day.
    Following,
    /// Roll forward, unless that crosses a month boundary, then roll back.
    ModifiedFollowing,
    /// Roll to the previous business day.
    Preceding,
    /// Roll backward, unless that crosses a month boundary, then roll forward.
    ModifiedPreceding,
    /// No adjustment.
    Unadjusted,
    /// Roll to the nearest business day (forward on a tie).
    Nearest,
    /// Roll forward, unless that crosses the mid-month (the 15th) or the month
    /// end, in which case roll back.
    HalfMonthModifiedFollowing,
}

/// How period boundary dates are rolled within the month (FpML
/// `RollConventionEnum`). Only the variants needed by the current substrate are
/// modelled; the IMM / FRN families compute their roll dates structurally.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RollConvention {
    /// Roll on a fixed day of the month (1–31, clamped into shorter months).
    /// A spelling names a day from 1 to 30 only, as FpML does: the 31st is
    /// the month end, spelled `EOM`.
    DayOfMonth(u8),
    /// Roll on the last day of the month.
    Eom,
    /// IMM dates (third Wednesday of the cycle month).
    Imm,
    /// Twentieth of the IMM cycle month (the standard CDS coupon roll). A domain
    /// term — FpML's `RollConventionEnum` has no native code for it.
    ImmTwentieth,
    /// FRN convention, read here as **the third of the month**.
    ///
    /// This reading is this crate's own and is narrower than the name suggests.
    /// FpML's `RollConventionEnum` reads FRN as ISDA 2000 §4.11(g), a rule about
    /// where a *period end* falls given the previous boundary and the frequency
    /// — which [`RollConvention::apply`], one date snapped inside its own month,
    /// has no arguments to express. A caller wanting §4.11(g) will not get it
    /// from this variant.
    ///
    /// No shipped template selects it. It is reachable by name — from Rust, and
    /// as `roll="FRN"` from Python — so a caller who selects it deliberately
    /// gets a day-of-month-3 roll, which is what this says and all it says.
    Frn,
    /// No roll convention.
    Unadjusted,
}

impl RollConvention {
    /// Snaps `date` to the day of the month this convention names, staying
    /// within `date`'s own month.
    ///
    /// This is the whole of a roll: the day-of-month choice, applied to one
    /// date. It is the operation schedule generation applies to each interior
    /// boundary, exposed so that a caller can snap a date without generating a
    /// schedule — there is one implementation, so a roll cannot mean one thing
    /// inside a schedule and another in a caller's hands.
    ///
    /// A day-of-month roll clamps into short months (day 31 in February lands
    /// on the 28th or 29th), so the result never leaves `date`'s month. Only
    /// [`RollConvention::Unadjusted`] returns `date` unchanged: it is the convention
    /// that names no snap, and it is the sole identity.
    ///
    /// Every snap is idempotent — a date the convention already names is
    /// returned unchanged — which is what lets a generated interior boundary be
    /// a fixed point of the operation a caller would apply to it.
    ///
    /// # Panics
    ///
    /// Never: every day this constructs is clamped to the month's own length
    /// before it is built, the twentieth and the third exist in every month, and
    /// every month holds a third Wednesday.
    pub fn apply(self, date: Date) -> Date {
        match self {
            RollConvention::Eom => last_day_of_month(date),
            RollConvention::DayOfMonth(n) => {
                let lom = last_day_of_month(date).day();
                Date::new(
                    date.year(),
                    date.month(),
                    i8::try_from(n).unwrap_or(lom).min(lom),
                )
                .unwrap()
            }
            // The standard CDS coupon roll: snap the day to the 20th. The IMM-month
            // restriction is the date-generation rule's concern, not the roll's.
            RollConvention::ImmTwentieth => Date::new(date.year(), date.month(), 20).unwrap(),
            // The IBOR-IMM roll: the third Wednesday of the date's own month.
            // One call to the general weekday-in-month form rather than its own
            // third-Wednesday arithmetic, so this roll and the IMM rules cannot
            // disagree about which day that is. Every month holds a third
            // Wednesday — the first falls on the 15th at the latest — so the
            // `None` arm is unreachable and takes `date` rather than panicking.
            RollConvention::Imm => nth_weekday(
                3,
                DayOfWeek::Wednesday,
                date.year().into(),
                date.month().unsigned_abs().into(),
            )
            .unwrap_or(date),
            // The FRN roll: the third of the month.
            //
            // This is the reading the crate declares for it, here and in
            // `nth_weekday`'s own documentation. FpML's `RollConventionEnum`
            // reads FRN as ISDA 2000 §4.11(g), a *period-end* rule needing the
            // previous boundary and the frequency — which this signature, one
            // date snapped inside its own month, cannot express. The seam
            // settles the reading rather than a preference.
            RollConvention::Frn => Date::new(date.year(), date.month(), 3).unwrap(),
            RollConvention::Unadjusted => date,
        }
    }
}

/// The direction in which a schedule's periods are generated from its anchors.
///
/// A domain term also known as the date-generation rule; FpML expresses the
/// equivalent through stub placement rather than a single enum. Templates carry
/// the rule; the schedule builder consumes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DateGenerationRule {
    /// Generate backward from the termination date (the G10/EM default).
    Backward,
    /// Generate forward from the effective date (e.g. onshore CNY swaps).
    Forward,
    /// CDS schedule generation (IMM-dated, post-2015 standard).
    Cds,
}

impl_vocabulary! {
    DateGenerationRule, "date generation rule";
    Backward => "backward";
    Forward  => "forward";
    Cds      => "cds";
}

/// The days a lag counts: good business days on a calendar, or calendar days.
///
/// One vocabulary for every lag stated in days: a settlement lag, a payment
/// lag and a bond's ex-dividend period.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DayType {
    /// Each step is a good business day on the lag's calendar.
    Business,
    /// Each step is a calendar day.
    Calendar,
}

impl_vocabulary! {
    DayType, "day type";
    Business => "business", ["business_days", "bd"];
    Calendar => "calendar", ["calendar_days", "cd", "days"];
}

/// Whether an irregular first/last period is short or long (FpML
/// `StubPeriodTypeEnum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StubPeriodType {
    /// Short irregular first period.
    ShortInitial,
    /// Long irregular first period.
    LongInitial,
    /// Short irregular final period.
    ShortFinal,
    /// Long irregular final period.
    LongFinal,
}

/// Payment / accrual frequency.
///
/// FpML has no `FrequencyEnum`; it models frequency as a `Period`
/// (`calculationPeriodFrequency`). `Frequency` is an ergonomic, Period-derived
/// convenience with total conversions to and from [`Period`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Frequency {
    /// Once per year (12M).
    Annual,
    /// Twice per year (6M).
    SemiAnnual,
    /// Four times per year (3M).
    Quarterly,
    /// Six times per year (2M).
    BiMonthly,
    /// Twelve times per year (1M).
    Monthly,
    /// Weekly (1W).
    Weekly,
    /// Daily (1D).
    Daily,
    /// Every `n` weeks (`"4W"`), `n ≥ 2` — 28-day-coupon markets (MXN F-TIIE)
    /// step by exact multi-week periods. Parsing never produces `Weeks(1)`
    /// (that is [`Frequency::Weekly`]).
    Weeks(u16),
    /// Every `n` calendar days (`"28D"`), `n ≥ 2`. Parsing never produces
    /// `Days(1)` (that is [`Frequency::Daily`]).
    Days(u16),
    /// A single payment at maturity (zero-coupon / bullet legs). Has no recurring
    /// period; consumers MUST branch on this variant rather than stepping by
    /// [`Frequency::to_period`].
    Once,
}

/// How interest accrues over a period when converting between a rate and a
/// discount factor.
///
/// This is an analytics convention with no FpML source: FpML's
/// `CompoundingMethodEnum` describes intra-coupon spread compounding (a
/// different concept), and frequency is modelled as a `Period`. As with
/// [`Frequency`], the name is a domain term rather than an FpML code.
///
/// Two neighbouring enums name the other compounding axes and are *not*
/// interchangeable with this one, despite overlapping variant spellings:
/// [`AccrualCompounding`] composes realised accrual inside a coupon, and
/// [`ResetCompounding`](crate::cashflows::coupons::ResetCompounding) says how a
/// multi-reset coupon compounds its resets and its spread. This enum governs
/// rate *quotation* only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Compounding {
    /// Simple (linear) accrual: `DF = 1 / (1 + r·τ)`.
    Simple,
    /// Continuous accrual: `DF = exp(-r·τ)`.
    Continuous,
    /// Periodic compounding at a [`Frequency`]: `DF = (1 + r/f)^(-f·τ)`.
    Compounded,
}

impl Compounding {
    /// The convention's code (`"Simple"`, `"Continuous"`, `"Compounded"`).
    pub fn code(self) -> &'static str {
        match self {
            Compounding::Simple => "Simple",
            Compounding::Continuous => "Continuous",
            Compounding::Compounded => "Compounded",
        }
    }
}

impl_code_vocabulary! {
    Compounding, "compounding";
    Simple     => "Simple";
    Continuous => "Continuous";
    Compounded => "Compounded";
}

/// The basis a **bond yield** is quoted on: how often it compounds, and how.
///
/// Both halves of a quoting convention travel together. A compounding on its
/// own does not determine a price/yield relationship — periodic compounding
/// needs the frequency it compounds at, and a caller able to state one without
/// the other can only get that pairing wrong silently. So every yield-space
/// entry point takes this, never a bare [`Compounding`].
///
/// `per_year` is a count rather than a [`Frequency`] because a street
/// convention fixes it independently of any schedule: US Treasuries and UK
/// gilts quote semiannually whatever the bond pays. [`Frequency`] answers "when
/// does this bond pay"; this answers "how is its yield spoken".
///
/// `per_year` is read only under [`Compounding::Compounded`]; the simple and
/// continuous relationships do not compound and ignore it.
///
/// `day_count` is the basis the yield is *spoken* on, which a street convention
/// fixes as independently as it fixes `per_year`: a bond may accrue on 30/360
/// and be quoted on an Act/360 money-market yield. `None` — every constructor's
/// answer, and every named market convention's — is the street default: the
/// yield is measured on whatever the bond accrues on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YieldBasis {
    /// The compounding periods per year.
    pub per_year: f64,
    /// How the yield accrues between them.
    pub compounding: Compounding,
    /// The day count the yield is measured on, or the bond's own where absent.
    pub day_count: Option<DayCountFraction>,
}

impl YieldBasis {
    /// A yield compounding `per_year` times a year.
    #[must_use]
    pub fn compounded_at(per_year: f64) -> Self {
        YieldBasis {
            per_year,
            compounding: Compounding::Compounded,
            day_count: None,
        }
    }

    /// A yield compounding at a schedule's own frequency — the bond's payment
    /// frequency, which is the default street convention.
    #[must_use]
    pub fn compounded(frequency: Frequency) -> Self {
        YieldBasis::compounded_at(frequency.periods_per_year())
    }

    /// A continuously compounded yield.
    ///
    /// Takes no frequency, because it has none: `exp(−y·t)` compounds over no
    /// period. `per_year` is recorded as one so the field is never a lie, and
    /// nothing reads it.
    #[must_use]
    pub fn continuous() -> Self {
        YieldBasis {
            per_year: 1.0,
            compounding: Compounding::Continuous,
            day_count: None,
        }
    }

    /// A simple-interest (money-market) yield: no compounding at all — the
    /// zero-coupon and interest-at-maturity families, and the final period of
    /// the ISE convention.
    ///
    /// Also takes no frequency. `1/(1 + y·t)` annualises through `t`, not
    /// through a period count, so a frequency here would be an argument the
    /// arithmetic never reaches.
    #[must_use]
    pub fn simple() -> Self {
        YieldBasis {
            per_year: 1.0,
            compounding: Compounding::Simple,
            day_count: None,
        }
    }

    /// The same basis, spoken on `day_count` rather than on the bond's own
    /// accrual basis — a yield day counter of its own.
    ///
    /// Naming one measures the time to every flow the yield discounts that
    /// way, so a bond quoted under ACT/ACT.ICMA does not read its anchor
    /// scheme: a caller asking for Act/360 is asking for Act/360, not for a
    /// period count.
    #[must_use]
    pub fn on(self, day_count: DayCountFraction) -> Self {
        YieldBasis {
            day_count: Some(day_count),
            ..self
        }
    }
}

/// A rate quotation convention: the `(day_count, compounding, frequency)` triple
/// that determines how a rate relates to a discount factor over a period.
///
/// `frequency` is read only when `compounding` is [`Compounding::Compounded`];
/// for [`Compounding::Simple`] and [`Compounding::Continuous`] it is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RateConvention {
    /// How the accrual period is measured.
    pub day_count: DayCountFraction,
    /// How interest accrues over the period.
    pub compounding: Compounding,
    /// The compounding frequency (used only for [`Compounding::Compounded`]).
    pub frequency: Frequency,
}

impl RateConvention {
    /// Builds a rate convention from its components.
    pub fn new(
        day_count: DayCountFraction,
        compounding: Compounding,
        frequency: Frequency,
    ) -> Self {
        RateConvention {
            day_count,
            compounding,
            frequency,
        }
    }

    /// The rate implied by a discount factor `df` over a year fraction `tau`,
    /// under this convention's compounding. Returns 0 for `tau <= 0`.
    ///
    /// Generic in the AD mode: `df` may be a passive `f64`, a forward dual, or a
    /// tape-registered reverse-mode scalar, and the rate comes back in the same
    /// mode. The conversion is the same arithmetic either way — only the caller
    /// decides whether a derivative rides along.
    pub fn rate_from_discount<R: Real<Value = f64>>(&self, df: R, tau: f64) -> R {
        if tau <= 0.0 {
            return R::from(0.0);
        }
        match self.compounding {
            Compounding::Simple => (R::from(1.0) / df - 1.0) / tau,
            Compounding::Continuous => -(df.ln()) / tau,
            Compounding::Compounded => {
                let f = self.frequency.periods_per_year();
                // DF^(-1/(f·τ)) via exp(ln): the identity holds in every mode,
                // and `powf` would need the exponent lifted for no benefit.
                let powered = (df.ln() * (-1.0 / (f * tau))).exponential();
                (powered - 1.0) * f
            }
        }
    }

    /// The discount factor implied by a rate `rate` over a year fraction `tau`,
    /// under this convention's compounding. Returns 1 for `tau <= 0`.
    ///
    /// The inverse of [`rate_from_discount`](Self::rate_from_discount), and
    /// generic in the AD mode for the same reason.
    pub fn discount_from_rate<R: Real<Value = f64>>(&self, rate: R, tau: f64) -> R {
        if tau <= 0.0 {
            return R::from(1.0);
        }
        match self.compounding {
            Compounding::Simple => R::from(1.0) / (rate * tau + 1.0),
            Compounding::Continuous => (-(rate * tau)).exponential(),
            Compounding::Compounded => {
                let f = self.frequency.periods_per_year();
                let base = rate / f + 1.0;
                (base.ln() * (-f * tau)).exponential()
            }
        }
    }
}

impl Frequency {
    /// The [`Period`] this frequency corresponds to.
    pub fn to_period(self) -> Period {
        match self {
            Frequency::Annual => Period::new(12, PeriodUnit::Month),
            Frequency::SemiAnnual => Period::new(6, PeriodUnit::Month),
            Frequency::Quarterly => Period::new(3, PeriodUnit::Month),
            Frequency::BiMonthly => Period::new(2, PeriodUnit::Month),
            Frequency::Monthly => Period::new(1, PeriodUnit::Month),
            Frequency::Weekly => Period::new(1, PeriodUnit::Week),
            Frequency::Daily => Period::new(1, PeriodUnit::Day),
            Frequency::Weeks(n) => Period::new(i32::from(n), PeriodUnit::Week),
            Frequency::Days(n) => Period::new(i32::from(n), PeriodUnit::Day),
            // Sentinel only: `Once` has no recurring step. Schedule generation
            // must special-case `Once` (single period) rather than step by this.
            Frequency::Once => Period::new(0, PeriodUnit::Day),
        }
    }

    /// The number of compounding periods per year this frequency implies
    /// (`Annual` → 1, `SemiAnnual` → 2, `Quarterly` → 4, `BiMonthly` → 6,
    /// `Monthly` → 12, `Weekly` → 52, `Daily` → 365). Used as the `f` in periodic
    /// compounding.
    #[allow(
        clippy::match_same_arms,
        reason = "Annual and Once both yield 1.0 and mean different things — one \
                  payment a year, and one payment ever. Merging them would read \
                  as a shared rule rather than a coincidence of value"
    )]
    pub fn periods_per_year(self) -> f64 {
        match self {
            Frequency::Annual => 1.0,
            Frequency::SemiAnnual => 2.0,
            Frequency::Quarterly => 4.0,
            Frequency::BiMonthly => 6.0,
            Frequency::Monthly => 12.0,
            Frequency::Weekly => 52.0,
            Frequency::Daily => 365.0,
            Frequency::Weeks(n) => 52.0 / f64::from(n),
            Frequency::Days(n) => 365.0 / f64::from(n),
            // A single bullet payment accrues once over the term.
            Frequency::Once => 1.0,
        }
    }

    /// The named frequency matching `period`, if one exists. A `1Y` period maps
    /// to [`Frequency::Annual`].
    pub fn from_period(period: Period) -> Option<Self> {
        let months = period.in_months();
        match (period.unit, period.multiplier, months) {
            (_, _, Some(12)) => Some(Frequency::Annual),
            (_, _, Some(6)) => Some(Frequency::SemiAnnual),
            (_, _, Some(3)) => Some(Frequency::Quarterly),
            (_, _, Some(2)) => Some(Frequency::BiMonthly),
            (_, _, Some(1)) => Some(Frequency::Monthly),
            (PeriodUnit::Week, 1, _) => Some(Frequency::Weekly),
            (PeriodUnit::Day, 1, _) => Some(Frequency::Daily),
            (PeriodUnit::Week, n, _) if n > 1 => u16::try_from(n).ok().map(Frequency::Weeks),
            (PeriodUnit::Day, n, _) if n > 1 => u16::try_from(n).ok().map(Frequency::Days),
            _ => None,
        }
    }
}

impl From<Frequency> for Period {
    /// As [`Frequency::to_period`].
    fn from(frequency: Frequency) -> Self {
        frequency.to_period()
    }
}

/// A period no frequency names: `5M`, or one too long to count in weeks or
/// days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoFrequency(pub Period);

impl std::fmt::Display for NoFrequency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "no frequency has the period {}; a frequency is 1M, 2M, 3M, 6M, 1Y, or a count of weeks or days",
            self.0
        )
    }
}

impl std::error::Error for NoFrequency {}

impl TryFrom<Period> for Frequency {
    type Error = NoFrequency;

    /// As [`Frequency::from_period`], refusing a period no frequency names.
    fn try_from(period: Period) -> Result<Self, Self::Error> {
        Frequency::from_period(period).ok_or(NoFrequency(period))
    }
}

impl BusinessDayConvention {
    /// The FpML `BusinessDayConventionEnum` code.
    pub fn code(self) -> &'static str {
        match self {
            BusinessDayConvention::Following => "FOLLOWING",
            BusinessDayConvention::ModifiedFollowing => "MODFOLLOWING",
            BusinessDayConvention::Preceding => "PRECEDING",
            BusinessDayConvention::ModifiedPreceding => "MODPRECEDING",
            BusinessDayConvention::Unadjusted => "NONE",
            BusinessDayConvention::Nearest => "NEAREST",
            BusinessDayConvention::HalfMonthModifiedFollowing => "HALFMONTHMODFOLLOWING",
        }
    }
}

impl_code_vocabulary! {
    BusinessDayConvention, "business-day convention";
    Following                  => "FOLLOWING";
    ModifiedFollowing          => "MODFOLLOWING";
    Preceding                  => "PRECEDING";
    ModifiedPreceding          => "MODPRECEDING";
    Unadjusted                 => "NONE";
    Nearest                    => "NEAREST";
    HalfMonthModifiedFollowing => "HALFMONTHMODFOLLOWING";
}

impl StubPeriodType {
    /// The FpML `StubPeriodTypeEnum` code.
    pub fn code(self) -> &'static str {
        match self {
            StubPeriodType::ShortInitial => "ShortInitial",
            StubPeriodType::LongInitial => "LongInitial",
            StubPeriodType::ShortFinal => "ShortFinal",
            StubPeriodType::LongFinal => "LongFinal",
        }
    }
}

impl_code_vocabulary! {
    StubPeriodType, "stub period type";
    ShortInitial => "ShortInitial";
    LongInitial  => "LongInitial";
    ShortFinal   => "ShortFinal";
    LongFinal    => "LongFinal";
}

impl Frequency {
    /// The FpML-consistent code — the period form (`"12M"`, `"3M"`, …). FpML has
    /// no `FrequencyEnum`; frequency is a `Period`.
    pub fn code(self) -> String {
        match self {
            // `Once` has no period form; a domain term, like the enum itself.
            Frequency::Once => "ONCE".to_string(),
            other => other.to_period().to_string(),
        }
    }
}

// Two spelling families, both accepted: the variant's own name
// (`"SemiAnnual"`, `"SEMI_ANNUAL"`, `"semiannual"` — one spelling under
// `normalize`) and the period code a schedule is written in (`"6M"`), which is
// open and so arrives as the tail rather than the list. Both families live here
// rather than in the binding layer, so a Rust caller spells a frequency the way
// a Python caller does.
impl_code_vocabulary! {
    normalized; Frequency, "coupon frequency", form = "a period code such as 6M";
    Annual     => "Annual";
    SemiAnnual => "SemiAnnual";
    Quarterly  => "Quarterly";
    BiMonthly  => "BiMonthly";
    Monthly    => "Monthly";
    Weekly     => "Weekly";
    Daily      => "Daily";
    Once       => "Once";
    @fallback |s: &str| s.parse::<Period>().ok().and_then(Frequency::from_period);
}

impl RollConvention {
    /// The roll code. Returns an owned `String` to carry the parametrised
    /// day-of-month variant (e.g. `"15"`).
    pub fn code(self) -> String {
        match self {
            RollConvention::DayOfMonth(n) => n.to_string(),
            RollConvention::Eom => "EOM".to_string(),
            RollConvention::Imm => "IMM".to_string(),
            RollConvention::ImmTwentieth => "IMM20".to_string(),
            RollConvention::Frn => "FRN".to_string(),
            RollConvention::Unadjusted => "NONE".to_string(),
        }
    }
}

impl_code_vocabulary! {
    RollConvention, "roll convention", form = "a day of the month from 1 to 30 (the 31st is EOM)";
    Eom          => "EOM";
    Imm          => "IMM";
    ImmTwentieth => "IMM20";
    Frn          => "FRN";
    Unadjusted   => "NONE";
    @fallback |s: &str| s
        .parse::<u8>()
        .ok()
        .filter(|d| (1..=30).contains(d))
        .map(RollConvention::DayOfMonth);
}

/// When a spread enters the growth of an overnight coupon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum OvernightSpreadCompounding {
    /// Add the margin to the geared period rate.
    #[default]
    Simple,
    /// Add margin times observation weight to each growth factor before gearing.
    Daily,
}
impl_vocabulary! {
    OvernightSpreadCompounding, "overnight spread compounding";
    Simple => "simple";
    Daily => "daily";
}

impl OvernightSpreadCompounding {
    /// Validate a quoted annual decimal spread and decimal-rate precision.
    ///
    /// # Errors
    /// Daily spread requires geometric accumulation. Precision is 0 through 16.
    pub fn validate(
        self,
        accumulation: AccrualCompounding,
        spread: f64,
        precision: Option<u8>,
    ) -> Result<(), OvernightSettingsError> {
        if !spread.is_finite() {
            return Err(OvernightSettingsError::SpreadNotFinite);
        }
        if precision.is_some_and(|p| p > 16) {
            return Err(OvernightSettingsError::RoundingPrecision);
        }
        if self == Self::Daily && accumulation != AccrualCompounding::Compounded {
            return Err(OvernightSettingsError::DailySpreadNeedsCompounding);
        }
        Ok(())
    }
}

crate::error::refusals! {
    /// Why overnight coupon settings were refused.
    pub enum OvernightSettingsError {
        DailySpreadNeedsCompounding => "daily spread requires compounded overnight observations",
        SpreadNotFinite => "overnight spread must be finite",
        RoundingPrecision => "rounding_precision must be between 0 and 16",
        NotAnOisBuilder => "overnight settings require an OIS builder",
        NotAnOvernightLeg => "overnight conventions require an overnight leg",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i16, m: i8, d: i8) -> Date {
        Date::new(y, m, d).unwrap()
    }

    /// Every roll variant, applied to one date. The snap stays inside the
    /// date's own month, and only the convention naming no snap is identity.
    #[test]
    fn every_roll_variant_snaps_within_the_month() {
        // A day-of-month roll clamps into a short month rather than spilling
        // into the next one: February has no 31st.
        assert_eq!(
            RollConvention::DayOfMonth(31).apply(dt(2026, 2, 11)),
            dt(2026, 2, 28)
        );
        // ... and into a leap February it clamps to the 29th, not the 28th.
        assert_eq!(
            RollConvention::DayOfMonth(31).apply(dt(2028, 2, 11)),
            dt(2028, 2, 29)
        );
        // A day the month does carry is taken as written.
        assert_eq!(
            RollConvention::DayOfMonth(15).apply(dt(2026, 2, 11)),
            dt(2026, 2, 15)
        );
        // The month end is the calendar one: 2026-05-31 is a Sunday and the
        // roll does not care.
        assert_eq!(RollConvention::Eom.apply(dt(2026, 5, 11)), dt(2026, 5, 31));
        assert_eq!(dt(2026, 5, 31).weekday(), jiff::civil::Weekday::Sunday);
        // The CDS coupon roll snaps to the twentieth of whatever month it lands in.
        assert_eq!(
            RollConvention::ImmTwentieth.apply(dt(2026, 3, 11)),
            dt(2026, 3, 20)
        );
        // The IBOR-IMM roll snaps to the third Wednesday of the date's own
        // month: March 2026 begins on a Sunday, so its Wednesdays are the 4th,
        // 11th and 18th.
        assert_eq!(RollConvention::Imm.apply(dt(2026, 3, 11)), dt(2026, 3, 18));
        assert_eq!(dt(2026, 3, 18).weekday(), jiff::civil::Weekday::Wednesday);
        // The roll and the IMM rules agree on which day that is, because the
        // roll is one call to the same weekday-in-month form the rules use.
        assert!(crate::statics::imm::is_imm_date(
            RollConvention::Imm.apply(dt(2026, 3, 11)),
            crate::statics::imm::ImmCycle::Quarterly
        ));
        // The FRN roll snaps to the third of the month.
        assert_eq!(RollConvention::Frn.apply(dt(2026, 3, 11)), dt(2026, 3, 3));
        // Only the convention naming no snap leaves the date alone. The date
        // above is named by none of the five, so each of them moves it.
        assert_eq!(
            RollConvention::Unadjusted.apply(dt(2026, 3, 11)),
            dt(2026, 3, 11)
        );
        for roll in [
            RollConvention::DayOfMonth(15),
            RollConvention::Eom,
            RollConvention::ImmTwentieth,
            RollConvention::Imm,
            RollConvention::Frn,
        ] {
            assert_ne!(roll.apply(dt(2026, 3, 11)), dt(2026, 3, 11), "{roll:?}");
        }
    }

    /// Every snap is a fixed point of itself.
    ///
    /// This is the property `the_generator_and_a_caller_roll_identically`
    /// stands on — it asserts that a generated interior boundary satisfies
    /// `roll.apply(b) == b`, which can only hold for every boundary if `apply`
    /// is idempotent.
    #[test]
    fn every_roll_variant_is_idempotent() {
        for roll in [
            RollConvention::DayOfMonth(1),
            RollConvention::DayOfMonth(15),
            RollConvention::DayOfMonth(31),
            RollConvention::Eom,
            RollConvention::ImmTwentieth,
            RollConvention::Imm,
            RollConvention::Frn,
            RollConvention::Unadjusted,
        ] {
            // Every month of a leap and a non-leap year, so a snap that lands
            // differently in February is covered rather than assumed.
            for year in [2026, 2028] {
                for month in 1..=12i8 {
                    let once = roll.apply(dt(year, month, 11));
                    assert_eq!(roll.apply(once), once, "{roll:?} {year}-{month}");
                    assert_eq!(
                        once.month(),
                        month,
                        "{roll:?} {year}-{month} left its month"
                    );
                }
            }
        }
    }

    /// The clamp never leaves the month it started in, for every day-of-month a
    /// roll can name and every month of a leap and a non-leap year.
    #[test]
    fn a_day_of_month_roll_never_leaves_its_month() {
        for year in [2026, 2028] {
            for month in 1..=12i8 {
                let seed = dt(year, month, 11);
                for n in 1..=31u8 {
                    let rolled = RollConvention::DayOfMonth(n).apply(seed);
                    assert_eq!(rolled.month(), month, "{year}-{month} day {n}");
                    assert_eq!(rolled.year(), year, "{year}-{month} day {n}");
                    assert!(rolled.day().unsigned_abs() <= n, "{year}-{month} day {n}");
                }
            }
        }
    }

    #[test]
    fn frequency_period_round_trip() {
        for f in [
            Frequency::Annual,
            Frequency::SemiAnnual,
            Frequency::Quarterly,
            Frequency::BiMonthly,
            Frequency::Monthly,
            Frequency::Weekly,
            Frequency::Daily,
        ] {
            assert_eq!(Frequency::from_period(f.to_period()), Some(f));
        }
    }

    #[test]
    fn multi_week_and_multi_day_frequencies_parse_and_round_trip() {
        assert_eq!("28D".parse::<Frequency>().unwrap(), Frequency::Days(28));
        assert_eq!("4W".parse::<Frequency>().unwrap(), Frequency::Weeks(4));
        assert_eq!(Frequency::Days(28).code(), "28D");
        assert_eq!(Frequency::Weeks(4).code(), "4W");
        assert_eq!(
            Frequency::Days(28).code().parse::<Frequency>().unwrap(),
            Frequency::Days(28)
        );
        // Multiplier 1 stays canonical: parsing never produces Days(1)/Weeks(1).
        assert_eq!("1D".parse::<Frequency>().unwrap(), Frequency::Daily);
        assert_eq!("1W".parse::<Frequency>().unwrap(), Frequency::Weekly);
        // 28 days is not 4 weeks in the vocabulary: each period form keeps its unit.
        assert_eq!(
            Frequency::Days(28).to_period(),
            Period::new(28, PeriodUnit::Day)
        );
        assert_eq!(
            Frequency::Weeks(4).to_period(),
            Period::new(4, PeriodUnit::Week)
        );
        assert!((Frequency::Days(28).periods_per_year() - 365.0 / 28.0).abs() < 1e-12);
        assert!((Frequency::Weeks(4).periods_per_year() - 13.0).abs() < 1e-12);
    }

    #[test]
    fn one_year_maps_to_annual() {
        assert_eq!(
            Frequency::from_period(Period::new(1, PeriodUnit::Year)),
            Some(Frequency::Annual)
        );
    }

    #[test]
    fn convention_codes_round_trip() {
        for c in [
            BusinessDayConvention::Following,
            BusinessDayConvention::ModifiedFollowing,
            BusinessDayConvention::Preceding,
            BusinessDayConvention::ModifiedPreceding,
            BusinessDayConvention::Unadjusted,
            BusinessDayConvention::Nearest,
            BusinessDayConvention::HalfMonthModifiedFollowing,
        ] {
            assert_eq!(c.code().parse::<BusinessDayConvention>().unwrap(), c);
        }
        for s in [
            StubPeriodType::ShortInitial,
            StubPeriodType::LongInitial,
            StubPeriodType::ShortFinal,
            StubPeriodType::LongFinal,
        ] {
            assert_eq!(s.code().parse::<StubPeriodType>().unwrap(), s);
        }
        for f in [Frequency::Annual, Frequency::Quarterly, Frequency::Weekly] {
            assert_eq!(f.code().parse::<Frequency>().unwrap(), f);
        }
        for r in [
            RollConvention::DayOfMonth(15),
            RollConvention::Eom,
            RollConvention::Imm,
            RollConvention::ImmTwentieth,
            RollConvention::Frn,
            RollConvention::Unadjusted,
        ] {
            assert_eq!(r.code().parse::<RollConvention>().unwrap(), r);
        }
        assert!("NOPE".parse::<BusinessDayConvention>().is_err());
        assert!("99".parse::<RollConvention>().is_err());
    }

    #[test]
    fn once_frequency_is_a_single_bullet() {
        // `Once` round-trips through its domain code and accrues once.
        assert_eq!(Frequency::Once.code(), "ONCE");
        assert_eq!("ONCE".parse::<Frequency>().unwrap(), Frequency::Once);
        assert_eq!("once".parse::<Frequency>().unwrap(), Frequency::Once);
        assert_eq!(Frequency::Once.periods_per_year(), 1.0);
    }

    #[test]
    fn compounding_codes_round_trip() {
        for c in [
            Compounding::Simple,
            Compounding::Continuous,
            Compounding::Compounded,
        ] {
            assert_eq!(c.code().parse::<Compounding>().unwrap(), c);
        }
        assert!("NOPE".parse::<Compounding>().is_err());
    }

    #[test]
    fn periods_per_year_matches_named_frequencies() {
        assert_eq!(Frequency::Annual.periods_per_year(), 1.0);
        assert_eq!(Frequency::SemiAnnual.periods_per_year(), 2.0);
        assert_eq!(Frequency::Quarterly.periods_per_year(), 4.0);
        assert_eq!(Frequency::Monthly.periods_per_year(), 12.0);
    }

    #[test]
    fn discount_and_rate_round_trip_each_compounding() {
        let tau = 2.5;
        let df = 0.93_f64;
        for compounding in [
            Compounding::Simple,
            Compounding::Continuous,
            Compounding::Compounded,
        ] {
            let conv = RateConvention::new(
                DayCountFraction::Act365Fixed,
                compounding,
                Frequency::SemiAnnual,
            );
            let rate = conv.rate_from_discount(df, tau);
            let back = conv.discount_from_rate(rate, tau);
            assert!(
                (back.value() - df.value()).abs() < 1e-12,
                "round-trip failed for {compounding:?}"
            );
        }
    }

    #[test]
    fn continuous_matches_closed_form() {
        let tau = 1.75;
        let df = 0.88_f64;
        let conv = RateConvention::new(
            DayCountFraction::Act365Fixed,
            Compounding::Continuous,
            Frequency::Annual,
        );
        let expected = -(df.value().ln()) / tau;
        assert!((conv.rate_from_discount(df, tau).value() - expected).abs() < 1e-12);
    }

    #[test]
    fn frequency_ignored_for_non_compounded() {
        let tau = 3.0;
        let df = 0.9_f64;
        for compounding in [Compounding::Simple, Compounding::Continuous] {
            let annual = RateConvention::new(
                DayCountFraction::Act365Fixed,
                compounding,
                Frequency::Annual,
            );
            let semi = RateConvention::new(
                DayCountFraction::Act365Fixed,
                compounding,
                Frequency::SemiAnnual,
            );
            assert_eq!(
                annual.rate_from_discount(df, tau).value(),
                semi.rate_from_discount(df, tau).value(),
                "frequency should not affect {compounding:?}"
            );
        }
    }

    #[test]
    fn non_positive_tau_is_safe() {
        let conv = RateConvention::new(
            DayCountFraction::Act365Fixed,
            Compounding::Continuous,
            Frequency::Annual,
        );
        assert_eq!(conv.rate_from_discount(0.9_f64, 0.0).value(), 0.0);
        assert_eq!(conv.discount_from_rate(0.05_f64, 0.0).value(), 1.0);
    }

    #[test]
    fn a_frequency_and_a_period_convert_by_the_standard_traits() {
        let six_months = Period::new(6, PeriodUnit::Month);
        assert_eq!(Period::from(Frequency::SemiAnnual), six_months);
        assert_eq!(Frequency::try_from(six_months), Ok(Frequency::SemiAnnual));
        assert_eq!(
            Frequency::try_from(Period::new(2, PeriodUnit::Week)),
            Ok(Frequency::Weeks(2))
        );
        let five_months = Period::new(5, PeriodUnit::Month);
        let refused = Frequency::try_from(five_months).unwrap_err();
        assert_eq!(refused, NoFrequency(five_months));
        assert!(refused.to_string().contains("5M"), "{refused}");
    }
}
