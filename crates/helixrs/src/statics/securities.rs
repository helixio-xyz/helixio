//! Debt-security reference data: the coding-scheme vocabulary, a bond's
//! static terms ([`BondStatic`]) and a bond quote ([`BondQuote`]).
//!
//! `CouponType` mirrors the FpML `couponType` coding scheme and `Seniority`
//! mirrors `creditSeniority`; each of their variants reports its canonical
//! scheme value via `code()`.

use jiff::civil::Date;

use crate::core::vocabulary::impl_vocabulary;
use crate::statics::conventions::DayType;
use crate::statics::conventions::{Frequency, YieldBasis};
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::daycounts::DayCountFraction;

/// The coupon type of a debt security (FpML `couponType` coding scheme).
///
/// The suffix stays because the bare noun
/// `Coupon` is already taken by the accrual trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CouponType {
    /// A fixed coupon rate.
    Fixed,
    /// A floating coupon (an index plus a spread).
    Float,
    /// A structured coupon.
    Struct,
}

impl_vocabulary! {
    CouponType, "coupon type";
    Fixed  => "Fixed";
    Float  => "Float", ["floating"];
    Struct => "Struct", ["structured"];
}

/// The repayment seniority of a debt security (FpML `creditSeniority` coding
/// scheme). A subset of the scheme sufficient for the bond family and for
/// the tiers a CDS references. Ordered by declaration, so a market keyed by a
/// credit identity enumerates an issuer's tiers in one fixed order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Seniority {
    /// Senior secured.
    SeniorSec,
    /// Senior unsecured.
    SeniorUnSec,
    /// Senior non-preferred — the bail-in-able senior tier (`SNRLAC`), which
    /// banks quote as its own CDS curve.
    SeniorLossAbsorbingCapacity,
    /// Subordinate, tier 1.
    SubTier1,
    /// Subordinate, tier 2.
    SubTier2,
    /// Subordinate, lower tier 2.
    SubLowerTier2,
    /// Subordinate, tier 3.
    SubTier3,
    /// Any other seniority.
    Other,
}

impl_vocabulary! {
    Seniority, "seniority";
    SeniorSec     => "SeniorSec";
    SeniorUnSec   => "SeniorUnSec";
    SeniorLossAbsorbingCapacity => "SeniorLossAbsorbingCapacity";
    SubTier1      => "SubTier1";
    SubTier2      => "SubTier2";
    SubLowerTier2 => "SubLowerTier2";
    SubTier3      => "SubTier3";
    Other         => "Other";
}

/// Whether an exercise right belongs to the issuer or the holder (FpML
/// `embeddedOptionType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CallKind {
    /// The issuer may redeem: exercise replaces value by the *lower* of
    /// continuation and redemption.
    Call,
    /// The holder may put: exercise replaces value by the *higher*.
    Put,
}

impl_vocabulary! {
    CallKind, "callability kind";
    Call => "call";
    Put  => "put";
}

/// The price at which an embedded option redeems, per 100 face. `Clean` excludes
/// accrued interest (the common quoting form, e.g. a `101` call); `Dirty` includes
/// it. `MakeWhole` is a price *function* of a benchmark + spread, resolvable only
/// against a curve: it is reference data here, excluded from the curve-free yield
/// analytics and not exercised in pricing, which has no model for it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum CallPrice {
    /// Clean price per 100 face (accrued added on the exercise date).
    Clean(f64),
    /// Dirty (all-in) price per 100 face.
    Dirty(f64),
    /// A make-whole redemption: the remaining flows discounted at the benchmark
    /// yield plus `spread_bp`, resolved at exercise time against the referenced
    /// benchmark curve.
    MakeWhole {
        /// The benchmark reference the redemption discounts against (a curve /
        /// index identifier, e.g. `"UST"`).
        benchmark: String,
        /// The make-whole spread over the benchmark, in basis points.
        spread_bp: f64,
    },
}

impl CallPrice {
    /// Whether this is a make-whole entry (curve-dependent redemption amount).
    pub fn is_make_whole(&self) -> bool {
        matches!(self, CallPrice::MakeWhole { .. })
    }
}

/// One entry in an embedded-option schedule: the right (`kind`) to redeem on
/// `date` at `price`. Pure reference data — no curve, market, or model dependency
/// (a [`CallPrice::MakeWhole`] entry *references* a benchmark but resolves it only
/// at pricing time). Only European/Bermudan exercise is modelled (one entry per
/// exercisable date); American (continuous) exercise is out of scope.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Callability {
    /// Call (issuer) or put (holder).
    pub kind: CallKind,
    /// The exercise date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// The redemption price per 100 face.
    pub price: CallPrice,
}

/// The street convention a market's quoted yield compounds in, carried as data
/// rather than hard-coded per market. It selects the **compounding basis** street
/// yields quote at (periods per year under periodic compounding); accrual time
/// stays the bond's own day-count. [`StreetYieldConvention::Default`] is the bond's
/// own payment frequency, so a bond carrying no explicit convention quotes at
/// the frequency it pays.
///
/// The convention is not itself a quoting rule — it resolves to a
/// [`YieldBasis`], which is what the yield-space entry points take. A caller
/// passing an explicit basis has already said everything this would say, so
/// the convention applies where a basis is *derived* from the security.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum StreetYieldConvention {
    /// The bond’s own payment frequency.
    #[default]
    Default,
    /// US Treasury street convention: semiannual periodic compounding.
    UsStreet,
    /// German government convention: annual periodic compounding.
    DeGovt,
    /// UK gilt convention: semiannual periodic compounding.
    UkGilt,
}

impl_vocabulary! {
    StreetYieldConvention, "yield convention";
    Default  => "default";
    UsStreet => "us_street", ["ust"];
    DeGovt   => "de_govt", ["bund"];
    UkGilt   => "uk_gilt", ["gilt"];
}

impl StreetYieldConvention {
    /// The compounding periods per year street yields quote at, given the
    /// bond's own payment frequency (the [`Default`](Self::Default) basis).
    #[must_use]
    fn street_periods_per_year(self, bond_frequency: Frequency) -> f64 {
        match self {
            StreetYieldConvention::Default => bond_frequency.periods_per_year(),
            StreetYieldConvention::UsStreet | StreetYieldConvention::UkGilt => 2.0,
            StreetYieldConvention::DeGovt => 1.0,
        }
    }

    /// The yield basis this convention quotes on for a bond paying at
    /// `bond_frequency`.
    ///
    /// Every street convention here is periodic; they differ only in how often.
    /// So the basis is `street_periods_per_year`
    /// under periodic compounding, and that accessor exists to be read from
    /// exactly here.
    #[must_use]
    pub fn basis(self, bond_frequency: Frequency) -> YieldBasis {
        YieldBasis::compounded_at(self.street_periods_per_year(bond_frequency))
    }
}

/// When a bond trades ex-dividend: each coupon's ex-div date is the coupon date
/// stepped back `days` (business or calendar) — settlement strictly past it
/// forgoes that coupon and accrues negatively (UK DMO boundary semantics:
/// settlement **on** the ex-div date is still cum-dividend).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExDivRule {
    /// The lag from the coupon date back to the ex-div date.
    pub days: u16,
    /// Whether the lag counts business or calendar days.
    pub day_type: DayType,
}

/// How an inflation-linked bond is indexed: its flows are the real flows
/// scaled by the index ratio, the reference index over `base_index`, where
/// the reference index reads `index` `lag_months` back from the date,
/// interpolated daily to the next month's print or read flat.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LinkerTerms {
    /// The registered price index the bond accrues on (`"US-CPI-U"`).
    pub index: String,
    /// The index level the flows are scaled against.
    pub base_index: f64,
    /// The months back the first print the reference index reads is.
    pub lag_months: u32,
    /// Whether the reference index interpolates daily between two prints or
    /// reads one flat.
    pub interpolation: crate::statics::indices::price::IndexInterpolation,
    /// Whether the redemption is floored at par.
    pub redemption_floor: bool,
}

impl LinkerTerms {
    /// The indexation on `index` from `base_index`, `lag_months` back, under
    /// `interpolation`, its redemption floored at par where `redemption_floor`.
    #[must_use]
    pub fn new(
        index: impl Into<String>,
        base_index: f64,
        lag_months: u32,
        interpolation: crate::statics::indices::price::IndexInterpolation,
        redemption_floor: bool,
    ) -> Self {
        LinkerTerms {
            index: index.into(),
            base_index,
            lag_months,
            interpolation,
            redemption_floor,
        }
    }
}

/// How a bond's coupon dates roll off non-business days: every boundary,
/// issue to maturity, rolls under `convention` on the calendar named by
/// `calendar` (a business-center code such as `"HKHK"`), and each period
/// accrues between the rolled dates, which are also the dates it pays on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AccrualRoll {
    /// The business-day convention a boundary rolls under.
    pub convention: crate::statics::conventions::BusinessDayConvention,
    /// The calendar's code, as `calendars::lookup` reads it.
    pub calendar: String,
}

impl AccrualRoll {
    /// The roll under `convention` on the calendar `calendar` names.
    #[must_use]
    pub fn new(
        convention: crate::statics::conventions::BusinessDayConvention,
        calendar: impl Into<String>,
    ) -> Self {
        AccrualRoll {
            convention,
            calendar: calendar.into(),
        }
    }
}

/// Where a fixed coupon ends and a floating one would begin: the switch of a
/// fixed-to-floating bond, on which the issuer may call it at par.
///
/// A bond stating one is read **to the switch**: it materialises as the fixed
/// bullet from issue to [`date`](Self::date), redeeming its face there, which is
/// how the street quotes such a bond. The index and margin are the terms of the
/// floating period that would follow; they are carried, not priced.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FloatSwitch {
    /// The date the fixed coupon ends, a coupon date, callable at par.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// The floating index after the switch, by rate-index registry code.
    pub index: String,
    /// The margin over the index after the switch, as a decimal.
    pub margin: f64,
}

/// One step of a step-up coupon: from `date` on, the bond pays `rate`. A coupon
/// period starting on or after the date accrues at the rate; one starting before
/// it accrues at the rate in force when it started.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CouponStep {
    /// The date the rate takes effect, usually a coupon date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// The annual coupon rate from that date, as a decimal.
    pub rate: f64,
}

/// One payment of a sinking fund: on `date`, a coupon date, `amount` per 100
/// of the original face is repaid at par. What a sinking fund leaves is
/// redeemed at maturity.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SinkingPayment {
    /// The coupon date the principal is repaid on.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub date: Date,
    /// The principal repaid, per 100 of the original face.
    pub amount: f64,
}

impl SinkingPayment {
    /// The repayment of `amount` per 100 original face on `date`.
    #[must_use]
    pub fn new(date: Date, amount: f64) -> Self {
        SinkingPayment { date, amount }
    }
}

impl CouponStep {
    /// The step to `rate` on `date`.
    #[must_use]
    pub fn new(date: Date, rate: f64) -> Self {
        CouponStep { date, rate }
    }
}

impl FloatSwitch {
    /// The switch on `date` onto `index` plus `margin`.
    #[must_use]
    pub fn new(date: Date, index: impl Into<String>, margin: f64) -> Self {
        FloatSwitch {
            date,
            index: index.into(),
            margin,
        }
    }
}

/// The quote-less FpML reference definition of a fixed-coupon debt security.
///
/// Mirrors FpML `Bond` / `FixedIncomeSecurityContent`: the economic fields that
/// define the security, with **no** market price (the price is the hole, filled by
/// a [`BondQuote`]). Pure reference data — no curve, market, or instrument
/// dependency — so it lives in `statics` beside [`CouponType`]/[`Seniority`] and is
/// materialised one layer up by `FixedRateBond::from_static`.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondStatic {
    /// Security identifier (FpML `instrumentId`, ISIN scheme).
    pub instrument_id: String,
    /// ISO 4217 currency.
    pub currency: String,
    /// Annual coupon rate (decimal, FpML `couponRate`). `0` ⇒ zero-coupon.
    pub coupon_rate: f64,
    /// Coupon type (FpML `couponType`).
    pub coupon_type: CouponType,
    /// Accrual day-count (FpML `dayCountFraction`).
    pub day_count: DayCountFraction,
    /// Coupon payment frequency (FpML `paymentFrequency`).
    pub payment_frequency: Frequency,
    /// Redeemed par (FpML `faceAmount`).
    pub face_amount: f64,
    /// First accrual date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub issue: Date,
    /// Maturity / redemption date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub maturity: Date,
    /// Repayment seniority (FpML `creditSeniority`), if tagged.
    pub seniority: Option<Seniority>,
    /// Embedded call/put schedule. **Empty ⇒ a plain non-callable bond.**
    pub call_put_schedule: Vec<Callability>,
    /// The issuer's credit key (the same namespace CDS
    /// survival curves pin under — a credit-curve identifier). `None` ⇒
    /// default-free pricing; `Some` opts the bond into survival-weighted (risky)
    /// valuation against the entity's pinned curve and recovery.
    pub credit_entity: Option<CreditCurveId>,
    /// The compounding convention for the quoted yield.
    pub yield_convention: StreetYieldConvention,
    /// The ex-dividend rule. With `None` the bond always trades cum-dividend.
    pub ex_div: Option<ExDivRule>,
    /// The vendor calc-type code (`VendorCalcMethod` registry key), when
    /// the security is booked by its market's convention bundle. Stored raw so
    /// it round-trips even for codes the registry learns later; resolution
    /// happens (fail-loud) at materialisation.
    pub calc_method: Option<u16>,
    /// Day-based coupon chain: when set, coupon dates step backward from
    /// maturity in exact steps of this many calendar days (Turkish government
    /// bonds pay every 91/182/364 days) instead of calendar months. The
    /// compounding/ICMA frequency stays [`Self::payment_frequency`]
    /// (a 182-day chain books as `6M`). `None` ⇒ calendar-month schedule.
    pub coupon_step_days: Option<u16>,
    /// The financing/repo group the security carries in (a free-form key such
    /// as `"GC:GBP"` or a specialness bucket): the middle tier of the repo
    /// resolution cascade (ISIN → group → currency GC → discount fallback).
    /// `None` ⇒ resolution skips straight from the ISIN tier to currency GC.
    pub repo_group: Option<String>,
    /// Explicit per-period detachment dates `(coupon_date, ex_div_date)` for
    /// exchange-published irregular ex-div calendars. A listed coupon's
    /// detachment overrides the [`Self::ex_div`]-rule-derived date; unlisted
    /// coupons keep the rule's. `None` ⇒ rule-only.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub ex_div_dates: Option<Vec<(Date, Date)>>,
    /// Settlement lag in business days on the bond's calendar (`0` ⇒
    /// same-day settlement). Copied to the materialised
    /// bond, so `settlement_date(valuation)` — and therefore the settlement any
    /// quoted measure is priced at — advances by this lag.
    pub settlement_days: u16,
    /// Explicit coupon boundary dates, ascending and spanning `issue … maturity`
    /// — for bonds whose published schedule no roll rule reproduces (the
    /// South-African R2048 pays on 28 February even in a leap year).
    ///
    /// **Authoritative when set**: it supersedes [`Self::end_of_month`], the
    /// [`Self::coupon_step_days`] chain and backward generation from maturity,
    /// and it is *not* business-day adjusted — the dates are taken exactly as
    /// given. Generate them with `hlx.schedule(..)` (which adjusts) and patch the
    /// exceptions. `None` ⇒ the generated schedule.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub schedule_override: Option<Vec<Date>>,
    /// The date of an irregular first coupon: the schedule runs backwards from
    /// maturity to it, with issue in front — a **long** first period where it
    /// falls more than a period after issue. Under ACT/ACT ICMA that period
    /// accrues over the notional regular periods ending on it. `None` ⇒ the
    /// generated schedule, whose off-cycle issue already makes a short first
    /// period.
    ///
    /// Not stated together with [`Self::schedule_override`]: materialisation
    /// refuses the pair.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub first_coupon: Option<Date>,
    /// The date of the last regular coupon (FpML `lastRegularPeriodEndDate`):
    /// the coupon grid is anchored on it and the final period runs from it to
    /// maturity, short or long. `None` ⇒ the grid anchored on maturity.
    ///
    /// Not stated together with [`Self::schedule_override`]: materialisation
    /// refuses the pair.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub penultimate_coupon: Option<Date>,
    /// Whether the coupon schedule rolls on the end of the month rather than
    /// preserving the maturity's day-of-month.
    ///
    /// Takes effect only when the maturity anchors a month end — the standard
    /// gate on the rule — and is ignored entirely when
    /// [`Self::schedule_override`] is set. `false` ⇒ day-of-month preservation.
    pub end_of_month: bool,
    /// When true, the coupon increases the principal. Otherwise it pays in cash.
    ///
    /// The declaration is a plain flag because only a *contractual* accretion is
    /// bookable: the rate is [`Self::coupon_rate`] and the capitalisation dates
    /// are the coupon schedule, so nothing further is needed. A capitalisation
    /// rate driven by a floating index, or elected per period by the issuer, has
    /// no representation here by design — see
    /// [`Accretion`](crate::instruments::pik::Accretion) for the closed set of
    /// sources, and the [`calc_methods`](crate::statics::calc_methods) module
    /// docs for the refusals and their stated reasons.
    pub pays_in_kind: bool,
    /// Other identifiers the same security is known by — a FIGI or a ticker
    /// beside an ISIN. Opaque strings: nothing parses one or infers its kind.
    /// A security master resolves each to this static; materialisation
    /// ignores them.
    pub aliases: Vec<String>,
    /// The switch to floating of a fixed-to-floating bond. **Set ⇒ the bond
    /// materialises as the fixed bullet to the switch date**, and every
    /// reading of it is to the switch; [`Self::maturity`] stays the bond's
    /// real maturity. `None` ⇒ a fixed bond to maturity.
    pub switch: Option<FloatSwitch>,
    /// How the bond's coupon dates roll off non-business days, where they do.
    /// `None` ⇒ the roll its calculation type implies, if any (offshore
    /// Chinese government bonds, 1385, roll modified-following on Hong
    /// Kong's calendar), and unadjusted dates otherwise.
    pub accrual_roll: Option<AccrualRoll>,
    /// The indexation of an inflation-linked bond. Set ⇒ the static's coupon,
    /// face and dates are the **real** bond's: `FixedRateBond::from_static`
    /// builds that real twin, and `InflationLinkedBond::from_static` the
    /// linker. `None` ⇒ a nominal bond.
    pub linker: Option<LinkerTerms>,
    /// The steps of a step-up (or step-down) coupon, ascending by date. Empty
    /// ⇒ [`Self::coupon_rate`] for the bond's whole life; otherwise the
    /// coupon rate is the first period's, and each step resets it from its
    /// date.
    pub coupon_steps: Vec<CouponStep>,
    /// The payments of a sinking fund, ascending by date, each on a coupon
    /// date before maturity. Empty ⇒ the whole face is redeemed at maturity;
    /// otherwise the bond amortises, and what the payments leave is redeemed
    /// at maturity.
    pub sinking: Vec<SinkingPayment>,
}

/// The core reference terms of a [`BondStatic`], by name.
///
/// Every field is required; conventions beyond these are set on the built
/// value.
#[derive(Clone, Debug, PartialEq)]
pub struct BondStaticTerms {
    /// The security identifier.
    pub instrument_id: String,
    /// The currency the bond pays in.
    pub currency: crate::statics::money::Currency,
    /// The annual coupon rate, a decimal.
    pub coupon_rate: f64,
    /// Fixed, floating or zero.
    pub coupon_type: CouponType,
    /// The day count coupons accrue on.
    pub day_count: DayCountFraction,
    /// How often the coupon pays.
    pub payment_frequency: Frequency,
    /// The face amount of one bond.
    pub face_amount: f64,
    /// The issue date.
    pub issue: Date,
    /// The maturity date.
    pub maturity: Date,
}

impl BondStatic {
    /// Builds a `BondStatic` from its core reference fields. Every other field
    /// takes its default (no seniority, no call schedule, same-day settlement,
    /// …) and is set on the struct or through the `with_*` builders.
    pub fn new(terms: BondStaticTerms) -> Self {
        let BondStaticTerms {
            instrument_id,
            currency,
            coupon_rate,
            coupon_type,
            day_count,
            payment_frequency,
            face_amount,
            issue,
            maturity,
        } = terms;
        BondStatic {
            instrument_id,
            currency: currency.code().to_owned(),
            coupon_rate,
            coupon_type,
            day_count,
            payment_frequency,
            face_amount,
            issue,
            maturity,
            seniority: None,
            call_put_schedule: Vec::new(),
            credit_entity: None,
            yield_convention: StreetYieldConvention::Default,
            ex_div: None,
            calc_method: None,
            coupon_step_days: None,
            repo_group: None,
            ex_div_dates: None,
            settlement_days: 0,
            schedule_override: None,
            first_coupon: None,
            penultimate_coupon: None,
            end_of_month: false,
            pays_in_kind: false,
            aliases: Vec::new(),
            switch: None,
            accrual_roll: None,
            linker: None,
            coupon_steps: Vec::new(),
            sinking: Vec::new(),
        }
    }

    /// The basis this security's yield is quoted on: its street convention
    /// compounded at its own payment frequency. A yield quote is read on it
    /// and a bond's yield readings are taken on it, so the two cannot differ.
    #[must_use]
    pub fn quoted_yield_basis(&self) -> YieldBasis {
        self.yield_convention.basis(self.payment_frequency)
    }

    /// States the other identifiers the security is known by.
    #[must_use]
    pub fn with_aliases(mut self, aliases: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.aliases = aliases.into_iter().map(Into::into).collect();
        self
    }

    /// States the bond's indexation: it is inflation-linked.
    #[must_use]
    pub fn with_linker(mut self, linker: LinkerTerms) -> Self {
        self.linker = Some(linker);
        self
    }

    /// States the bond's switch to floating: it is read to the switch.
    #[must_use]
    pub fn with_switch(mut self, switch: FloatSwitch) -> Self {
        self.switch = Some(switch);
        self
    }

    /// States the bond's coupon steps: it pays [`Self::coupon_rate`] until the
    /// first step's date, and each step's rate from its date on.
    #[must_use]
    pub fn with_coupon_steps(mut self, steps: Vec<CouponStep>) -> Self {
        self.coupon_steps = steps;
        self
    }

    /// States the bond's sinking fund: each payment repays its amount per 100
    /// original face on its date, and the rest is redeemed at maturity.
    #[must_use]
    pub fn with_sinking(mut self, sinking: Vec<SinkingPayment>) -> Self {
        self.sinking = sinking;
        self
    }

    /// Whether `id` is this security's identifier or one of its aliases.
    #[must_use]
    pub fn is_known_as(&self, id: &str) -> bool {
        self.instrument_id == id || self.aliases.iter().any(|a| a == id)
    }

    /// Sets the market settlement lag (business days on the bond's calendar).
    #[must_use]
    pub fn with_settlement_days(mut self, days: u16) -> Self {
        self.settlement_days = days;
        self
    }

    /// States the coupon boundary dates explicitly, superseding every generation
    /// rule. The vector is taken as given and is **not** business-day adjusted;
    /// see [`Self::schedule_override`].
    #[must_use]
    pub fn with_schedule(mut self, dates: Vec<Date>) -> Self {
        self.schedule_override = Some(dates);
        self
    }

    /// States an irregular first coupon's date; see [`Self::first_coupon`].
    #[must_use]
    pub fn with_first_coupon(mut self, first_coupon: Date) -> Self {
        self.first_coupon = Some(first_coupon);
        self
    }

    /// States the last regular coupon's date; see
    /// [`Self::penultimate_coupon`].
    #[must_use]
    pub fn with_penultimate_coupon(mut self, penultimate: Date) -> Self {
        self.penultimate_coupon = Some(penultimate);
        self
    }

    /// Rolls the coupon schedule on the end of the month. Ignored when
    /// [`Self::schedule_override`] is set.
    #[must_use]
    pub fn with_end_of_month(mut self, end_of_month: bool) -> Self {
        self.end_of_month = end_of_month;
        self
    }

    /// Sets the ex-dividend rule.
    #[must_use]
    pub fn with_ex_div(mut self, rule: ExDivRule) -> Self {
        self.ex_div = Some(rule);
        self
    }

    /// Sets the vendor calc-type code (resolved fail-loud at materialisation).
    #[must_use]
    pub fn with_calc_method(mut self, code: u16) -> Self {
        self.calc_method = Some(code);
        self
    }

    /// Tags the financing/repo group (the middle tier of the repo cascade).
    #[must_use]
    pub fn with_repo_group(mut self, group: impl Into<String>) -> Self {
        self.repo_group = Some(group.into());
        self
    }
}

/// What a bond quote value *means* — a curated subset of the FpML `asset-measure`
/// coding scheme (`measureType` in `QuotationCharacteristics`). The measure is the
/// dispatch key for pricing: it selects which path consumes the quote value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BondMeasure {
    /// A clean price (ex-accrued).
    CleanPrice,
    /// A dirty price (incl. accrued).
    DirtyPrice,
    /// A yield to maturity.
    Yield,
    /// A spread over the base curve (a flat Z-spread, FpML `CreditSpread`).
    Spread,
}

// `code()` stays the FpML `asset-measure` scheme value; the short forms callers
// actually type (`"clean"`, `"dirtyprice"`) are aliases, not canonical.
impl_vocabulary! {
    BondMeasure, "bond measure";
    CleanPrice => "CleanGrossCurrentMarketPrice", ["cleanprice", "clean"];
    DirtyPrice => "DirtyGrossCurrentMarketPrice", ["dirtyprice", "dirty"];
    Yield      => "Yield";
    Spread     => "CreditSpread", ["spread"];
}

/// The units a quote value is expressed in — a subset of the FpML
/// `price-quote-units` coding scheme. The crate's bond prices are per 100 face, so
/// [`QuoteUnits::PercentOfPar`] is the canonical price unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuoteUnits {
    /// A price expressed as a percent of par (per 100 face).
    PercentOfPar,
    /// A currency amount.
    Amount,
    /// Basis points (one hundredth of a percent) — the spread/yield unit.
    BasisPoints,
}

// `percent_of_par` / `percentofpar` collapse under the normalizer; `bp` / `bps`
// are abbreviations and must be declared.
impl_vocabulary! {
    QuoteUnits, "quote units";
    PercentOfPar => "PercentOfPar";
    Amount       => "Amount";
    BasisPoints  => "BasisPoints", ["bp", "bps"];
}

/// Whether a bond price is quoted excluding or including accrued interest.
///
/// The `price_type=` selector for yield analytics and linker real prices
/// shares the clean and dirty price conventions of a bond option’s `strike_type=`.
///
/// Distinct from [`BondMeasure`], which additionally spans yields and spreads —
/// `PriceBasis` is the price axis only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PriceBasis {
    /// Excludes accrued interest — the common quoting form.
    #[default]
    Clean,
    /// Includes accrued interest (the all-in, settlement price).
    Dirty,
}

impl_vocabulary! {
    PriceBasis, "price basis";
    Clean => "clean";
    Dirty => "dirty";
}

/// What was asked for a price basis and is not a price: a yield, a spread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotAPriceBasis(pub &'static str);

impl std::fmt::Display for NotAPriceBasis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is not a price, so it has no clean or dirty basis",
            self.0
        )
    }
}

impl std::error::Error for NotAPriceBasis {}

/// A price basis is a measure: a clean or a dirty price.
impl From<PriceBasis> for BondMeasure {
    fn from(basis: PriceBasis) -> Self {
        match basis {
            PriceBasis::Clean => BondMeasure::CleanPrice,
            PriceBasis::Dirty => BondMeasure::DirtyPrice,
        }
    }
}

/// A price measure's basis; a yield or a spread has none.
impl TryFrom<BondMeasure> for PriceBasis {
    type Error = NotAPriceBasis;

    fn try_from(measure: BondMeasure) -> Result<Self, Self::Error> {
        match measure {
            BondMeasure::CleanPrice => Ok(PriceBasis::Clean),
            BondMeasure::DirtyPrice => Ok(PriceBasis::Dirty),
            BondMeasure::Yield => Err(NotAPriceBasis("a yield")),
            BondMeasure::Spread => Err(NotAPriceBasis("a spread")),
        }
    }
}

/// A security's street convention is one of the words a yield is quoted
/// under; the quote vocabulary adds the conventions no security carries.
impl From<StreetYieldConvention> for crate::statics::calc_methods::YieldQuoteConvention {
    fn from(convention: StreetYieldConvention) -> Self {
        match convention {
            StreetYieldConvention::Default => Self::Default,
            StreetYieldConvention::UsStreet => Self::UsStreet,
            StreetYieldConvention::DeGovt => Self::DeGovt,
            StreetYieldConvention::UkGilt => Self::UkGilt,
        }
    }
}

/// A tagged bond quote: a numeric `value` plus what it means ([`BondMeasure`]) and
/// its scale ([`QuoteUnits`]). A bare number is ambiguous; the measure drives the
/// pricing dispatch and the units normalise the value before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BondQuote {
    /// The quoted number.
    pub value: f64,
    /// What the number measures (FpML `measureType`).
    pub measure: BondMeasure,
    /// The scale the number is expressed in (FpML `quoteUnits`).
    pub units: QuoteUnits,
}

impl BondQuote {
    /// A tagged quote from a value, a measure, and its units.
    pub fn new(value: f64, measure: BondMeasure, units: QuoteUnits) -> Self {
        BondQuote {
            value,
            measure,
            units,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::statics::conventions::Compounding;

    #[test]
    fn the_default_convention_quotes_at_the_bonds_own_frequency() {
        for frequency in [
            Frequency::Annual,
            Frequency::SemiAnnual,
            Frequency::Quarterly,
            Frequency::Monthly,
        ] {
            let basis = StreetYieldConvention::Default.basis(frequency);
            assert_eq!(basis.per_year, frequency.periods_per_year());
            assert_eq!(basis.compounding, Compounding::Compounded);
        }
    }

    #[test]
    fn street_conventions_override_the_bonds_own_frequency() {
        // The point of the convention: a bond paying annually still quotes
        // semiannually under the US street and gilt conventions.
        for (convention, per_year) in [
            (StreetYieldConvention::UsStreet, 2.0),
            (StreetYieldConvention::UkGilt, 2.0),
            (StreetYieldConvention::DeGovt, 1.0),
        ] {
            for frequency in [Frequency::Annual, Frequency::Quarterly] {
                let basis = convention.basis(frequency);
                assert_eq!(basis.per_year, per_year, "{convention:?} at {frequency:?}");
                assert_eq!(basis.compounding, Compounding::Compounded);
            }
        }
    }

    #[test]
    fn coupon_type_codes_round_trip() {
        for (v, code) in [
            (CouponType::Fixed, "Fixed"),
            (CouponType::Float, "Float"),
            (CouponType::Struct, "Struct"),
        ] {
            assert_eq!(v.code(), code);
            assert_eq!(code.parse::<CouponType>().unwrap(), v);
        }
    }

    #[test]
    fn seniority_codes_round_trip() {
        for (v, code) in [
            (Seniority::SeniorSec, "SeniorSec"),
            (Seniority::SeniorUnSec, "SeniorUnSec"),
            (Seniority::SubTier1, "SubTier1"),
            (Seniority::SubTier2, "SubTier2"),
            (Seniority::SubLowerTier2, "SubLowerTier2"),
            (Seniority::SubTier3, "SubTier3"),
            (Seniority::Other, "Other"),
        ] {
            assert_eq!(v.code(), code);
            assert_eq!(code.parse::<Seniority>().unwrap(), v);
        }
    }

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    #[test]
    fn make_whole_call_price_clones_equal_and_is_flagged() {
        let entry = Callability {
            kind: CallKind::Call,
            date: d(2029, 1, 1),
            price: CallPrice::MakeWhole {
                benchmark: "UST".to_string(),
                spread_bp: 25.0,
            },
        };
        assert!(entry.price.is_make_whole());
        assert!(!CallPrice::Clean(101.0).is_make_whole());
        assert!(!CallPrice::Dirty(101.0).is_make_whole());
        assert_eq!(entry.clone(), entry);
    }

    #[test]
    fn bond_measure_codes_match_fpml() {
        assert_eq!(
            BondMeasure::CleanPrice.code(),
            "CleanGrossCurrentMarketPrice"
        );
        assert_eq!(
            BondMeasure::DirtyPrice.code(),
            "DirtyGrossCurrentMarketPrice"
        );
        assert_eq!(BondMeasure::Yield.code(), "Yield");
        assert_eq!(BondMeasure::Spread.code(), "CreditSpread");
    }

    #[test]
    fn quote_units_codes_match_fpml() {
        assert_eq!(QuoteUnits::PercentOfPar.code(), "PercentOfPar");
        assert_eq!(QuoteUnits::Amount.code(), "Amount");
        assert_eq!(QuoteUnits::BasisPoints.code(), "BasisPoints");
    }
}
