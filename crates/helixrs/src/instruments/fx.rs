//! FX forwards and swaps: two cashflows in two currencies, and a pair of them.
//!
//! An outright forward exchanges `base_amount` of the base currency against
//! `quote_amount` of the quote currency on a value date. Every field is passive
//! contract data — amounts, dates, the settlement kind, the two collateral keys
//! its legs discount under — and the instrument carries no scalar type. The
//! rate is derived (`quote = −base·rate`), which is what makes a swap's far leg
//! a plain negation of the near and keeps "buy base, sell quote" unambiguous.
//!
//! A cash-settled forward (the NDF arm) nets both amounts at a published fixing
//! and pays one cashflow in the settlement currency. The fixing **date** is a
//! contract term — it is written on the confirm — so it is stored here rather
//! than derived at pricing time from an index convention; the index name says
//! which fixing series to read.

use std::fmt;

use jiff::civil::Date;

use crate::market::context::CollateralSpec;
pub use crate::marketdata::fixings::{FixingSource, FixingSourceError};
use crate::models::analytic::OptionKind;
use crate::statics::money::Currency;

/// How a forward settles.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Settlement {
    /// Both currency amounts exchanged gross.
    Physical,
    /// Netted at a published fixing and paid as one cashflow in `settle`.
    Cash {
        /// The fixing to read: one series (the FX index's canonical name), or
        /// the cross of two through USD.
        index: FixingSource,
        /// The date the settlement fixing is observed.
        #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
        fixing_date: Date,
        /// The currency the net amount is paid in — one of the pair's two.
        settle: Currency,
    },
}

/// Why an FX option's recorded exercise, barrier or smile was refused. One
/// variant per cause, so a caller is told the one thing to change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FxOptionError {
    /// An exercise decision recorded on a cash-settled option.
    DecisionOnCashSettlement,
    /// An exercise decision recorded where the strike is a delta label or
    /// not a positive number.
    DecisionWithoutStrike,
    /// A barrier or a vanna-volga smile on a cash-settled option.
    FeatureOnCashSettlement,
    /// A barrier or a vanna-volga smile on an option that is not European.
    FeatureNotEuropean,
    /// A barrier or a vanna-volga smile where delivery precedes expiry.
    DeliveryBeforeExpiry,
    /// A barrier with neither a lower nor an upper level.
    NoBarrierLevel,
    /// A barrier level that is not finite and positive.
    BarrierLevelNotPositive,
    /// A double barrier whose lower level is not below its upper.
    BarrierLevelsNotOrdered,
    /// An exercised option whose barrier history contradicts it: a knock-in
    /// that never touched, or a knock-out that did.
    BarrierHistory,
}

impl FxOptionError {
    /// The cause in words, as `Display` writes it.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::DecisionOnCashSettlement => "a recorded FX exercise requires physical settlement",
            Self::DecisionWithoutStrike => {
                "a recorded FX exercise requires an absolute, positive strike"
            }
            Self::FeatureOnCashSettlement => {
                "an FX barrier or a vanna-volga smile requires physical settlement"
            }
            Self::FeatureNotEuropean => {
                "an FX barrier or a vanna-volga smile requires European exercise"
            }
            Self::DeliveryBeforeExpiry => {
                "an FX barrier or a vanna-volga smile requires delivery on or after expiry"
            }
            Self::NoBarrierLevel => "an FX barrier requires a lower or an upper level",
            Self::BarrierLevelNotPositive => "an FX barrier level must be finite and positive",
            Self::BarrierLevelsNotOrdered => "an FX barrier's lower level must be below its upper",
            Self::BarrierHistory => "record the barrier hit history consistent with exercise",
        }
    }
}

impl fmt::Display for FxOptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for FxOptionError {}

/// An FX instrument that cannot be built as specified.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FxError {
    /// A swap's two forwards are on different pairs.
    MixedPairs,
    /// A swap's two forwards run in the same direction.
    SameDirection,
    /// A swap's far value date is not after its near.
    NonAscendingDates {
        /// The near leg's value date.
        near: Date,
        /// The far leg's value date.
        far: Date,
    },
    /// A swap's two forwards discount under different collateral keys.
    MixedCollateral,
    /// A cash settlement currency that is neither currency of the pair.
    SettlementOutsidePair {
        /// The currency named.
        settle: Currency,
    },
    /// A cross fixing that does not fix this pair's quote per base, or a
    /// settlement other than the cross's settlement currency.
    SourceOutsidePair {
        /// The fixing named.
        source: FixingSource,
    },
}

impl fmt::Display for FxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FxError::MixedPairs => write!(f, "a swap's two forwards must be on the same pair"),
            FxError::SameDirection => {
                write!(f, "a swap's two forwards must run in opposite directions")
            }
            FxError::NonAscendingDates { near, far } => {
                write!(
                    f,
                    "a swap's far date {far} must follow its near date {near}"
                )
            }
            FxError::MixedCollateral => {
                write!(
                    f,
                    "a swap's two forwards must discount under the same collateral"
                )
            }
            FxError::SettlementOutsidePair { settle } => {
                write!(
                    f,
                    "{settle} is not a currency of the pair and cannot settle it"
                )
            }
            FxError::SourceOutsidePair { source } => write!(
                f,
                "the cross {source} does not fix this pair's quote per base in the currency it settles"
            ),
        }
    }
}

impl std::error::Error for FxError {}

/// An outright FX forward.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxForward {
    /// The base currency — the one unit being priced.
    pub base: Currency,
    /// The quote currency — what one unit of base costs.
    pub quote: Currency,
    /// Signed base-currency amount; positive receives (buys) base.
    pub base_amount: f64,
    /// Signed quote-currency amount, opposite in sign to `base_amount`.
    pub quote_amount: f64,
    /// The exchange (settlement) date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub value_date: Date,
    /// Physical or cash settlement.
    pub settlement: Settlement,
    /// The collateral key the base-currency leg discounts under.
    pub base_collateral: CollateralSpec,
    /// The collateral key the quote-currency leg discounts under.
    pub quote_collateral: CollateralSpec,
}

impl crate::instruments::Product for FxForward {
    fn currency(&self) -> crate::statics::money::Currency {
        // A cash-settled forward, such as an NDF, values in the currency it
        // pays; a physical one in the quote currency. The book converts.
        match &self.settlement {
            Settlement::Cash { settle, .. } => *settle,
            Settlement::Physical => self.quote,
        }
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl FxForward {
    /// A physically settled forward buying `base_amount` of `base` (selling
    /// when negative) against `base_amount·contract_rate` of `quote` on
    /// `value_date`, each leg discounting on its own currency's cash collateral.
    #[must_use]
    pub fn new(
        base: Currency,
        quote: Currency,
        base_amount: f64,
        contract_rate: f64,
        value_date: Date,
    ) -> Self {
        FxForward {
            base,
            quote,
            base_amount,
            quote_amount: -base_amount * contract_rate,
            value_date,
            settlement: Settlement::Physical,
            base_collateral: CollateralSpec::Currency(base),
            quote_collateral: CollateralSpec::Currency(quote),
        }
    }

    /// The contract rate, quote per one base.
    #[must_use]
    pub fn contract_rate(&self) -> f64 {
        -self.quote_amount / self.base_amount
    }

    /// This forward cash-settled at `index`'s fixing on `fixing_date`, paid
    /// in `settle`. `index` is one FX key or a [`FixingSource`] cross.
    ///
    /// The leg that is never paid discounts on its offshore curve,
    /// `{CCY}-CSA-USD` — the dollar-collateralised curve NDF outrights mark —
    /// and the settlement leg on its own; a later
    /// [`with_collateral`](Self::with_collateral) still overrides.
    ///
    /// # Errors
    /// [`FxError::SettlementOutsidePair`] if `settle` is neither currency;
    /// [`FxError::SourceOutsidePair`] for a cross that does not fix this
    /// pair's quote per base in its base.
    pub fn cash_settled(
        mut self,
        index: impl Into<FixingSource>,
        fixing_date: Date,
        settle: Currency,
    ) -> Result<Self, FxError> {
        self.settlement = checked_cash(self.base, self.quote, index.into(), fixing_date, settle)?;
        (self.base_collateral, self.quote_collateral) =
            offshore_collateral(self.base, self.quote, settle);
        Ok(self)
    }

    /// This forward with both legs discounting under the given collateral keys.
    #[must_use]
    pub fn with_collateral(mut self, base: CollateralSpec, quote: CollateralSpec) -> Self {
        self.base_collateral = base;
        self.quote_collateral = quote;
        self
    }

    /// The same forward quoted the other way round: the quote currency as
    /// base, each amount and collateral key kept with its currency, the
    /// settlement unchanged — a cash settlement's key or cross is read
    /// inverted for it ([`FixingsView::observe_for_pair`]).
    ///
    /// [`FixingsView::observe_for_pair`]: crate::marketdata::fixings::FixingsView::observe_for_pair
    #[must_use]
    pub fn reoriented(&self) -> Self {
        FxForward {
            base: self.quote,
            quote: self.base,
            base_amount: self.quote_amount,
            quote_amount: self.base_amount,
            value_date: self.value_date,
            settlement: self.settlement.clone(),
            base_collateral: self.quote_collateral.clone(),
            quote_collateral: self.base_collateral.clone(),
        }
    }

    /// The forward with both amounts negated — the other side of the trade.
    #[must_use]
    pub fn reversed(&self) -> Self {
        FxForward {
            base_amount: -self.base_amount,
            quote_amount: -self.quote_amount,
            ..self.clone()
        }
    }
}

/// An FX swap: a near forward and a far forward on the same pair in opposite
/// directions.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxSwap {
    near: FxForward,
    far: FxForward,
}

impl crate::instruments::Product for FxSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.near().quote
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    /// The swap with its far leg at the outright `rate` — the quote an
    /// FX-swap calibration instrument carries, which its fair far rate verifies.
    fn restruck_at_rate(&self, rate: f64) -> Option<crate::instruments::AnyInstrument> {
        let mut far = self.far().clone();
        far.quote_amount = -far.base_amount * rate;
        FxSwap::new(self.near().clone(), far)
            .ok()
            .map(crate::instruments::AnyInstrument::FxSwap)
    }
}

impl FxSwap {
    /// Composes a swap, validating the pair, the directions, the dates and the
    /// collateral.
    ///
    /// # Errors
    /// The [`FxError`] naming the first violated rule.
    pub fn new(near: FxForward, far: FxForward) -> Result<Self, FxError> {
        if near.base != far.base || near.quote != far.quote {
            return Err(FxError::MixedPairs);
        }
        if near.base_amount.signum() == far.base_amount.signum() {
            return Err(FxError::SameDirection);
        }
        if far.value_date <= near.value_date {
            return Err(FxError::NonAscendingDates {
                near: near.value_date,
                far: far.value_date,
            });
        }
        if near.base_collateral != far.base_collateral
            || near.quote_collateral != far.quote_collateral
        {
            return Err(FxError::MixedCollateral);
        }
        Ok(FxSwap { near, far })
    }

    /// The near leg.
    #[must_use]
    pub fn near(&self) -> &FxForward {
        &self.near
    }

    /// The far leg.
    #[must_use]
    pub fn far(&self) -> &FxForward {
        &self.far
    }
}

/// How an FX option's strike is stated.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Strike {
    /// An absolute strike, quote per one base.
    Absolute(f64),
    /// The option's own delta, unsigned, under the surface's convention —
    /// `0.25` on a put is the 25-delta put, on a call the 25-delta call —
    /// resolved to an absolute strike against the smile when the option is
    /// priced.
    AtDelta(f64),
}

/// Continuous, zero-rebate FX barrier in quote currency per unit of base.
/// A double barrier triggers at the first touch of either boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxBarrier {
    /// Lower boundary, if monitored.
    pub lower: Option<f64>,
    /// Upper boundary, if monitored.
    pub upper: Option<f64>,
    /// What a touch does: brings the option alive, or ends it.
    pub action: crate::core::sides::BarrierAction,
    /// A touch observed before valuation, preserved even if spot moves back.
    pub already_touched: bool,
}

impl FxBarrier {
    /// Whether the barrier has already triggered, including today's spot.
    #[must_use]
    pub fn touched(self, spot: f64) -> bool {
        self.already_touched
            || self.lower.is_some_and(|l| spot <= l)
            || self.upper.is_some_and(|u| spot >= u)
    }
}

/// An option on the base currency with premium in quote units.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxOption {
    /// The base currency — the one the option is a call or put on.
    pub base: Currency,
    /// The quote currency — the premium currency.
    pub quote: Currency,
    /// Base-currency notional the option is written on.
    pub notional_base: f64,
    /// Call or put on the base currency.
    pub kind: OptionKind,
    /// The option expiry.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub expiry: Date,
    /// The delivery date of the underlying exchange.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub delivery: Date,
    /// The strike, absolute or delta-labelled.
    pub strike: Strike,
    /// The collateral key the base-currency leg discounts under.
    pub base_collateral: CollateralSpec,
    /// The collateral key the quote-currency leg discounts under.
    pub quote_collateral: CollateralSpec,
    /// How the exercised option settles: physically by default, or in cash
    /// at a fixing — a non-deliverable option.
    pub settlement: Settlement,
    /// European (at expiry) or American (any day to expiry).
    pub exercise: crate::statics::listed_future::ExerciseStyle,
    /// Recorded physical exercise (true) or lapse (false) after expiry.
    pub exercise_decision: Option<bool>,
    /// Optional continuous monitoring through expiry.
    pub barrier: Option<Box<FxBarrier>>,
    /// Apply the three-point vanna-volga smile correction.
    pub vanna_volga: bool,
}

impl crate::instruments::Product for FxOption {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency_of_value()
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl FxOption {
    /// The currency this option values in: a cash-settled one's settlement
    /// currency, as an NDF's, a physical one's quote currency.
    pub(crate) fn currency_of_value(&self) -> crate::statics::money::Currency {
        match &self.settlement {
            Settlement::Cash { settle, .. } => *settle,
            Settlement::Physical => self.quote,
        }
    }

    /// A vanilla on `notional_base` of `base`, struck at `strike`, expiring on
    /// `expiry` and delivering on `delivery`, each leg on its own currency's
    /// cash collateral.
    #[must_use]
    pub fn new(
        base: Currency,
        quote: Currency,
        notional_base: f64,
        kind: OptionKind,
        expiry: Date,
        delivery: Date,
        strike: Strike,
    ) -> Self {
        FxOption {
            base,
            quote,
            notional_base,
            kind,
            expiry,
            delivery,
            strike,
            base_collateral: CollateralSpec::Currency(base),
            quote_collateral: CollateralSpec::Currency(quote),
            settlement: Settlement::Physical,
            exercise_decision: None,
            barrier: None,
            vanna_volga: false,
            exercise: crate::statics::listed_future::ExerciseStyle::European,
        }
    }

    /// Record exercise or lapse on an expired physical trade with a booked strike.
    /// # Errors
    /// [`FxOptionError`]: cash settlement, or a strike that is a delta label.
    pub fn with_exercise_decision(mut self, exercised: bool) -> Result<Self, FxOptionError> {
        self.exercise_decision = Some(exercised);
        self.check_terms()?;
        Ok(self)
    }

    /// Monitor one or both FX levels continuously through European expiry.
    /// # Errors
    /// [`FxOptionError`]: no level, a level not positive, levels out of
    /// order, or an option that is not physical and European.
    pub fn with_fx_barrier(mut self, barrier: FxBarrier) -> Result<Self, FxOptionError> {
        self.barrier = Some(Box::new(barrier));
        self.check_terms()?;
        Ok(self)
    }

    /// Use the ATM and both 25-delta quotes to price a European smile.
    /// # Errors
    /// [`FxOptionError`] for an option that is not physical and European.
    pub fn with_vanna_volga(mut self) -> Result<Self, FxOptionError> {
        self.vanna_volga = true;
        self.check_terms()?;
        Ok(self)
    }

    pub(crate) fn check_terms(&self) -> Result<(), FxOptionError> {
        let physical = matches!(self.settlement, Settlement::Physical);
        if self.exercise_decision.is_some() {
            if !physical {
                return Err(FxOptionError::DecisionOnCashSettlement);
            }
            if !matches!(self.strike, Strike::Absolute(k) if k > 0. && k.is_finite()) {
                return Err(FxOptionError::DecisionWithoutStrike);
            }
        }
        if self.barrier.is_some() || self.vanna_volga {
            if !physical {
                return Err(FxOptionError::FeatureOnCashSettlement);
            }
            if self.exercise != crate::ExerciseStyle::European {
                return Err(FxOptionError::FeatureNotEuropean);
            }
            if self.delivery < self.expiry {
                return Err(FxOptionError::DeliveryBeforeExpiry);
            }
        }
        if let Some(b) = self.barrier.as_deref() {
            if b.lower.is_none() && b.upper.is_none() {
                return Err(FxOptionError::NoBarrierLevel);
            }
            if b.lower
                .into_iter()
                .chain(b.upper)
                .any(|x| !x.is_finite() || x <= 0.)
            {
                return Err(FxOptionError::BarrierLevelNotPositive);
            }
            if matches!((b.lower, b.upper), (Some(l), Some(u)) if l >= u) {
                return Err(FxOptionError::BarrierLevelsNotOrdered);
            }
            if self.exercise_decision == Some(true)
                && (b.action == crate::core::sides::BarrierAction::KnockIn) != b.already_touched
            {
                return Err(FxOptionError::BarrierHistory);
            }
        }
        Ok(())
    }

    /// This option with its base-currency leg discounting under `base` and
    /// its quote-currency leg under `quote`. Under one collateral currency —
    /// a EUR/USD option under USD, its EUR leg on `EUR-CSA-USD` — the forward
    /// it prices on is the market's outright, the one the FX-swap strip
    /// builds; on each currency's own curve it is covered parity alone.
    #[must_use]
    pub fn with_collateral(mut self, base: CollateralSpec, quote: CollateralSpec) -> Self {
        self.base_collateral = base;
        self.quote_collateral = quote;
        self
    }

    /// This option exercisable on any day to expiry, delivering at its
    /// delivery date as stated.
    #[must_use]
    pub fn american(mut self) -> Self {
        self.exercise = crate::statics::listed_future::ExerciseStyle::American;
        self
    }

    /// States the exercise style, `European` (the default) or `American`.
    ///
    /// # Errors
    /// [`UnsupportedExercise`](crate::statics::listed_future::UnsupportedExercise)
    /// for `Bermudan`.
    pub fn with_exercise(
        mut self,
        style: crate::statics::listed_future::ExerciseStyle,
    ) -> Result<Self, crate::statics::listed_future::UnsupportedExercise> {
        use crate::statics::listed_future::ExerciseStyle;
        self.exercise = style.supported_by(
            "an FX option",
            &[ExerciseStyle::European, ExerciseStyle::American],
        )?;
        Ok(self)
    }

    /// This option cash-settled at `index`'s fixing on `fixing_date`, its
    /// payoff paid in `settle` on the delivery date — a non-deliverable
    /// option. `index` is one FX key or a [`FixingSource`] cross. The leg
    /// never paid discounts offshore, as [`FxForward::cash_settled`]'s does.
    ///
    /// # Errors
    /// As [`FxForward::cash_settled`].
    pub fn cash_settled(
        mut self,
        index: impl Into<FixingSource>,
        fixing_date: Date,
        settle: Currency,
    ) -> Result<Self, FxError> {
        self.settlement = checked_cash(self.base, self.quote, index.into(), fixing_date, settle)?;
        (self.base_collateral, self.quote_collateral) =
            offshore_collateral(self.base, self.quote, settle);
        Ok(self)
    }
}

/// The collateral keys of a pair settled in `settle`, `(base, quote)`: the
/// settlement leg on its own curve, the leg never paid on its **offshore**
/// curve `{CCY}-CSA-USD` — the dollar-collateralised curve NDF outrights mark,
/// which is where the forward of a currency that cannot be delivered lives,
/// whatever the settlement currency. A dollar leg is its own curve.
#[must_use]
pub(crate) fn offshore_collateral(
    base: Currency,
    quote: Currency,
    settle: Currency,
) -> (CollateralSpec, CollateralSpec) {
    let usd: Currency = "USD".parse().expect("USD is a currency");
    let leg = |ccy: Currency| {
        if ccy == settle {
            CollateralSpec::Currency(ccy)
        } else {
            CollateralSpec::under_csa(ccy, usd)
        }
    };
    (leg(base), leg(quote))
}

/// A cash settlement on the `base`/`quote` pair, checked: `settle` one of the
/// pair, and a cross fixing the pair's quote per base in its base.
fn checked_cash(
    base: Currency,
    quote: Currency,
    index: FixingSource,
    fixing_date: Date,
    settle: Currency,
) -> Result<Settlement, FxError> {
    if settle != base && settle != quote {
        return Err(FxError::SettlementOutsidePair { settle });
    }
    // A cross fixes reference units per settlement unit: the pair's quote
    // per its base, settled in the base.
    if let FixingSource::Cross { .. } = &index {
        let fits = index.currencies() == Some((base.code(), quote.code())) && settle == base;
        if !fits {
            return Err(FxError::SourceOutsidePair { source: index });
        }
    }
    Ok(Settlement::Cash {
        index,
        fixing_date,
        settle,
    })
}

/// What an FX option resolved to when it was priced, passively.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxOptionDiagnostics {
    /// The covered-interest-parity forward to delivery, quote per one base.
    pub forward: f64,
    /// The absolute strike the option priced at.
    pub strike: f64,
    /// The vol read off the surface at that strike.
    pub vol: f64,
    /// The signed delta at that strike under the surface's convention.
    pub delta: f64,
    /// Time to expiry in the surface's measure, years.
    pub expiry_years: f64,
}

/// European FX payoffs with delivery at expiry, quoted per unit of notional.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FxPayoff {
    /// Pay one quote unit if strictly in the money.
    Digital,
    /// Continuous geometric average over the remaining life.
    GeometricAsian,
    /// Translate quote cash at a fixed settlement-per-quote conversion rate.
    Quanto {
        /// Payout currency.
        settlement: Currency,
        /// Settlement units per unit of quote.
        conversion: f64,
        /// Annual volatility of settlement per quote.
        cross_vol: f64,
        /// Correlation of the underlying and the conversion exchange rate.
        correlation: f64,
    },
}

/// FX digital, geometric Asian or fixed-conversion quanto.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxExotic {
    pub(crate) option: FxOption,
    pub(crate) payoff: FxPayoff,
    pub(crate) payout: CollateralSpec,
}

impl FxExotic {
    /// Construct a cash payoff on quote per base, with signed notional.
    ///
    /// # Errors
    /// Rejects invalid currencies, strikes, notionals and quanto parameters.
    pub fn new(
        base: Currency,
        quote: Currency,
        notional: f64,
        kind: OptionKind,
        expiry: Date,
        strike: f64,
        payoff: FxPayoff,
    ) -> Result<Self, crate::PricingError> {
        let bad = |detail: &str| crate::PricingError::MalformedDeclaration {
            product: "FxExotic",
            detail: detail.into(),
        };
        if base == quote || !notional.is_finite() || !strike.is_finite() || strike <= 0. {
            return Err(bad(
                "require distinct currencies, finite notional and positive finite strike",
            ));
        }
        let currency = if let FxPayoff::Quanto {
            settlement,
            conversion,
            cross_vol,
            correlation,
        } = payoff
        {
            if settlement == base
                || settlement == quote
                || !conversion.is_finite()
                || conversion <= 0.
                || !cross_vol.is_finite()
                || cross_vol < 0.
                || !(-1.0..=1.0).contains(&correlation)
            {
                return Err(bad(
                    "require third currency, positive conversion, nonnegative cross volatility and correlation in [-1,1]",
                ));
            }
            settlement
        } else {
            quote
        };
        Ok(Self {
            option: FxOption::new(
                base,
                quote,
                notional,
                kind,
                expiry,
                expiry,
                Strike::Absolute(strike),
            ),
            payoff,
            payout: CollateralSpec::Currency(currency),
        })
    }
}
impl super::Product for FxExotic {
    fn currency(&self) -> Currency {
        match self.payoff {
            FxPayoff::Quanto { settlement, .. } => settlement,
            _ => self.option.quote,
        }
    }
    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("expiry", self.option.expiry)]
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
    fn final_payment_date(&self) -> Option<Date> {
        Some(self.option.expiry)
    }
}
