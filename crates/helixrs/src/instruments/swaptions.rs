//! Swaptions: the European option on a swap, and the Bermudan.
//!
//! A swaption is an option on the underlying's **par swap rate**: a payer (the
//! right to pay fixed `K`) is a call on the forward swap rate, a receiver a
//! put. The European is valued as `annuity · Black-or-Bachelier(F, K, σ, T)`
//! off the currency's swaption vol surface — the forward swap rate `F` and the
//! fixed-leg annuity come straight from the underlying swap's own par rate and
//! basis-point value, so there is no new swap arithmetic here — or, under the
//! Hull-White engine, by the Jamshidian decomposition the calibration already
//! prices with. The Bermudan rolls back on the Hull-White lattice, taking at
//! each exercise slice the larger of continuation and the co-terminal swap's
//! model value at the node.
//!
//! The underlying is a closed set of swaps: the vanilla IBOR swap, the OIS, and
//! a vanilla swap exercised into explicit cashflows with rebates. The OIS arm
//! is the post-LIBOR market — SOFR, €STR, SONIA; a swaption type that admitted
//! only the vanilla swap would exclude most of the market it exists for.
//!
//! Every field is passive contract data. The strike is the **option's** fixed
//! rate; the underlying's own fixed leg carries whatever rate it was built
//! with and that rate does not enter the option's value.

use std::fmt;

use jiff::civil::Date;

use crate::cashflows::coupons::AnyCoupon;
use crate::cashflows::legs::Leg;
use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::rates::{OvernightIndexedSwap, VanillaSwap};
use crate::market::context::CollateralSpec;
use crate::statics::conventions::Side;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// A swaption that cannot be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SwaptionError {
    /// The underlying's fixed leg has no coupon to write an option on.
    EmptyFixedLeg,
    /// The strike is not a finite number.
    NonFiniteStrike,
    /// The option expires on or after the underlying's last fixed payment.
    ExpiryNotBeforeMaturity {
        /// The expiry supplied.
        expiry: Date,
        /// The underlying's last fixed payment date.
        maturity: Date,
    },
    /// A Bermudan needs at least one exercise date.
    NoExerciseDates,
    /// The exercise dates are not strictly ascending.
    ExerciseDatesNotAscending,
    /// A callable swap's fixed coupons do not share one rate, so no single
    /// strike cancels it.
    MixedFixedRates,
}

impl fmt::Display for SwaptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SwaptionError::EmptyFixedLeg => {
                write!(f, "the underlying's fixed leg has no coupons")
            }
            SwaptionError::NonFiniteStrike => write!(f, "a swaption strike must be finite"),
            SwaptionError::ExpiryNotBeforeMaturity { expiry, maturity } => write!(
                f,
                "expiry {expiry} is not before the underlying's last fixed payment {maturity}"
            ),
            SwaptionError::NoExerciseDates => {
                write!(f, "a Bermudan swaption needs at least one exercise date")
            }
            SwaptionError::ExerciseDatesNotAscending => {
                write!(f, "exercise dates must be strictly ascending")
            }
            SwaptionError::MixedFixedRates => write!(
                f,
                "a callable swap's fixed coupons must share one rate, the strike its \
                 cancellation is struck at"
            ),
        }
    }
}

impl std::error::Error for SwaptionError {}

/// The swap a swaption is written on: a closed set of arms.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SwaptionUnderlying {
    /// A fixed-versus-IBOR swap.
    Vanilla(VanillaSwap),
    /// An overnight-indexed swap — the post-LIBOR market.
    Ois(OvernightIndexedSwap),
    /// Physical exercise into explicit fixed and IBOR cashflows, with
    /// (rebate, payment ordinal) pairs.
    Nonstandard(VanillaSwap, Vec<(f64, i32)>),
}

impl SwaptionUnderlying {
    /// This underlying as an instrument in its own right.
    ///
    /// The widening back into [`AnyInstrument`](crate::instruments::AnyInstrument)
    /// belongs here, beside the narrow
    /// union it inverts, rather than in a binding that would have to be taught
    /// each arm again.
    #[must_use]
    pub fn as_instrument(&self) -> crate::instruments::AnyInstrument {
        match self {
            SwaptionUnderlying::Vanilla(swap) | SwaptionUnderlying::Nonstandard(swap, _) => {
                crate::instruments::AnyInstrument::Vanilla(swap.clone())
            }
            SwaptionUnderlying::Ois(swap) => crate::instruments::AnyInstrument::Ois(swap.clone()),
        }
    }
}

impl SwaptionUnderlying {
    /// The fixed leg.
    #[must_use]
    pub fn fixed(&self) -> &Leg {
        match self {
            SwaptionUnderlying::Vanilla(s) | SwaptionUnderlying::Nonstandard(s, _) => &s.fixed,
            SwaptionUnderlying::Ois(s) => &s.fixed,
        }
    }

    /// The floating leg.
    #[must_use]
    pub fn floating(&self) -> &Leg {
        match self {
            SwaptionUnderlying::Vanilla(s) | SwaptionUnderlying::Nonstandard(s, _) => &s.floating,
            SwaptionUnderlying::Ois(s) => &s.floating,
        }
    }

    /// The swap's currency — the discount, Hull-White and vol-surface key.
    #[must_use]
    pub fn currency(&self) -> Currency {
        match self {
            SwaptionUnderlying::Vanilla(s) | SwaptionUnderlying::Nonstandard(s, _) => s.currency,
            SwaptionUnderlying::Ois(s) => s.currency,
        }
    }

    /// The projection index the floating leg resets against.
    #[must_use]
    pub fn index(&self) -> &str {
        match self {
            SwaptionUnderlying::Vanilla(s) | SwaptionUnderlying::Nonstandard(s, _) => &s.index,
            SwaptionUnderlying::Ois(s) => &s.index,
        }
    }

    /// What the swap is collateralised against.
    #[must_use]
    pub fn collateral(&self) -> &CollateralSpec {
        match self {
            SwaptionUnderlying::Vanilla(s) | SwaptionUnderlying::Nonstandard(s, _) => &s.collateral,
            SwaptionUnderlying::Ois(s) => &s.collateral,
        }
    }

    /// The fixed leg's coupons, in order — the accrual periods the option's
    /// annuity and the Hull-White coupon bond are built from. Redemptions, if
    /// a leg carried any, are not rate-bearing and are skipped.
    fn fixed_coupons(&self) -> impl Iterator<Item = &crate::cashflows::coupons::FixedRateCoupon> {
        self.fixed().coupons().iter().filter_map(|c| match c {
            AnyCoupon::Fixed(fixed) => Some(fixed),
            _ => None,
        })
    }

    /// The fixed leg's first accrual start — the underlying's effective date.
    #[must_use]
    pub fn effective_date(&self) -> Option<Date> {
        self.fixed_coupons().map(|c| c.accrual_start).min()
    }

    /// The fixed leg's last accrual end — the underlying's termination.
    #[must_use]
    pub fn termination_date(&self) -> Option<Date> {
        self.fixed_coupons().map(|c| c.accrual_end).max()
    }

    /// The fixed leg's last payment date.
    #[must_use]
    pub fn last_payment_date(&self) -> Option<Date> {
        self.fixed_coupons().map(|c| c.payment_date).max()
    }

    /// The fixed leg's periods as `(accrual start, payment date, accrual year
    /// fraction)`, in accrual order — the coupon bond the Hull-White engines
    /// price. Exercise on a date enters the periods whose accrual **starts**
    /// on or after it: with a payment lag, the period that has just ended
    /// still pays after the exercise date and must not be entered.
    #[must_use]
    pub fn fixed_periods(&self) -> Vec<(Date, Date, f64)> {
        let mut out: Vec<(Date, Date, f64)> = self
            .fixed_coupons()
            .map(|c| (c.accrual_start, c.payment_date, c.accrual))
            .collect();
        out.sort_by_key(|(start, _, _)| *start);
        out
    }

    /// The fixed periods entered by exercising on `date`: `(payment date,
    /// accrual year fraction)` for every period whose accrual starts on or
    /// after it.
    #[must_use]
    pub fn periods_entered_on(&self, date: Date) -> Vec<(Date, f64)> {
        self.fixed_periods()
            .into_iter()
            .filter(|(start, _, _)| *start >= date)
            .map(|(_, pay, tau)| (pay, tau))
            .collect()
    }

    /// The notional the fixed leg is written on.
    #[must_use]
    pub fn notional(&self) -> f64 {
        self.fixed_coupons()
            .next()
            .map_or(0.0, |c| c.notional.abs())
    }

    /// The underlying's tenor in years — Act/365F over the fixed leg's
    /// accrual span, the coordinate the vol surface is read at.
    #[must_use]
    pub fn tenor_years(&self) -> f64 {
        match (self.effective_date(), self.termination_date()) {
            (Some(start), Some(end)) => DayCountFraction::Act365Fixed.year_fraction(start, end),
            _ => 0.0,
        }
    }
}

/// Which model a European swaption prices under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SwaptionEngine {
    /// `annuity · Black-or-Bachelier` off the currency's swaption vol surface,
    /// the formula chosen by the surface's quoting convention.
    #[default]
    Surface,
    /// The Jamshidian decomposition under the currency's Hull-White
    /// parameters.
    HullWhite,
}

impl_vocabulary! {
    SwaptionEngine, "swaption engine";
    Surface   => "surface";
    HullWhite => "hull_white";
}

/// How a European swaption settles on exercise.
///
/// Physical delivery pays off on the swap's own annuity. Cash settlement in
/// the par-yield (ISDA "IRR") convention pays the annuity of the fixed leg
/// discounted at the forward swap rate itself, compounded at the fixed
/// frequency from the swap's start — the Cash Settlement Payment Date of
/// ISDA 2006 §18.2 — the EUR market's standard.
/// A collateralised cash price settles on
/// the physical annuity and is the physical arm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SwaptionSettlement {
    /// Delivery of the swap: the payoff on its discounted annuity.
    #[default]
    Physical,
    /// Cash on the par-yield annuity: `DF(S)·Σ τₖ·(1 + F/f)^(−f·tₖ)`, `S` the
    /// swap's start and `tₖ` measured from it.
    Cash,
}

impl_vocabulary! {
    SwaptionSettlement, "swaption settlement";
    Physical => "physical";
    Cash     => "cash";
}

/// Year fraction from `valuation` to the option's expiry, Act/365F — the `T`
/// the surface is read at and the formula discounts variance over.
#[must_use]
pub fn expiry_years(valuation: Date, expiry: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(valuation, expiry)
}

/// Rejects a strike that is not a finite number, and an expiry on or after
/// the underlying's last fixed payment.
fn validate(
    underlying: &SwaptionUnderlying,
    expiry: Date,
    strike: f64,
) -> Result<Date, SwaptionError> {
    if !strike.is_finite() {
        return Err(SwaptionError::NonFiniteStrike);
    }
    let maturity = underlying
        .last_payment_date()
        .ok_or(SwaptionError::EmptyFixedLeg)?;
    if expiry >= maturity {
        return Err(SwaptionError::ExpiryNotBeforeMaturity { expiry, maturity });
    }
    Ok(maturity)
}

/// A European swaption.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EuropeanSwaption {
    /// The forward-starting swap the option confers.
    pub underlying: SwaptionUnderlying,
    /// The option's expiry.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub expiry: Date,
    /// The fixed rate the option confers.
    pub strike: f64,
    /// Payer or receiver.
    pub kind: Side,
    /// The model the option prices under.
    pub engine: SwaptionEngine,
    /// How it settles on exercise; physical unless said otherwise.
    pub settlement: SwaptionSettlement,
}

impl crate::instruments::Product for EuropeanSwaption {
    fn currency(&self) -> crate::statics::money::Currency {
        self.underlying.currency()
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl EuropeanSwaption {
    /// A European swaption priced off the surface.
    ///
    /// # Errors
    /// [`SwaptionError`] for an empty fixed leg, a non-finite strike, or an
    /// expiry on or after the underlying's last fixed payment.
    pub fn new(
        underlying: SwaptionUnderlying,
        expiry: Date,
        strike: f64,
        kind: Side,
    ) -> Result<Self, SwaptionError> {
        validate(&underlying, expiry, strike)?;
        Ok(Self {
            underlying,
            expiry,
            strike,
            kind,
            engine: SwaptionEngine::Surface,
            settlement: SwaptionSettlement::Physical,
        })
    }

    /// This swaption settling as `settlement` says.
    #[must_use]
    pub fn with_settlement(mut self, settlement: SwaptionSettlement) -> Self {
        self.settlement = settlement;
        self
    }

    /// This swaption priced under `engine`.
    #[must_use]
    pub fn with_engine(mut self, engine: SwaptionEngine) -> Self {
        self.engine = engine;
        self
    }

    /// Whether the holder pays fixed on exercise.
    #[must_use]
    pub fn is_payer(&self) -> bool {
        matches!(self.kind, Side::Payer)
    }
}

/// A Bermudan swaption: a co-terminal swap exercisable on a set of dates,
/// priced on the Hull-White lattice.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BermudanSwaption {
    /// The co-terminal swap the option confers; exercise on a date enters
    /// the swap's remaining fixed periods.
    pub underlying: SwaptionUnderlying,
    /// The exercise dates, strictly ascending, all before the underlying's
    /// last fixed payment.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub exercise_dates: Vec<Date>,
    /// The fixed rate the option confers.
    pub strike: f64,
    /// Payer or receiver.
    pub kind: Side,
}

impl crate::instruments::Product for BermudanSwaption {
    fn currency(&self) -> crate::statics::money::Currency {
        self.underlying.currency()
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn model_nodes(&self, as_of: jiff::civil::Date) -> usize {
        self.exercise_dates
            .last()
            .map_or(0, |last| crate::instruments::lattice_nodes(as_of, *last))
    }
}

impl BermudanSwaption {
    /// A Bermudan swaption.
    ///
    /// # Errors
    /// [`SwaptionError`] for no exercise dates, dates that are not strictly
    /// ascending, a non-finite strike, an empty fixed leg, or a last exercise
    /// on or after the underlying's last fixed payment.
    pub fn new(
        underlying: SwaptionUnderlying,
        exercise_dates: Vec<Date>,
        strike: f64,
        kind: Side,
    ) -> Result<Self, SwaptionError> {
        let last = *exercise_dates
            .last()
            .ok_or(SwaptionError::NoExerciseDates)?;
        if exercise_dates.windows(2).any(|w| w[0] >= w[1]) {
            return Err(SwaptionError::ExerciseDatesNotAscending);
        }
        validate(&underlying, last, strike)?;
        Ok(Self {
            underlying,
            exercise_dates,
            strike,
            kind,
        })
    }

    /// Whether the holder pays fixed on exercise.
    #[must_use]
    pub fn is_payer(&self) -> bool {
        matches!(self.kind, Side::Payer)
    }
}

/// Who may cancel a [`CallableSwap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CallableBy {
    /// The swap's holder: a cancellation right bought.
    Holder,
    /// The counterparty: a cancellation right sold.
    Counterparty,
}

impl_vocabulary! {
    CallableBy, "callable by";
    Holder       => "holder";
    Counterparty => "counterparty";
}

/// A swap cancellable on Bermudan exercise dates.
///
/// Cancelling ends the remaining swap, which from the canceller's side is
/// entering the reversed swap, so the pair values as the swap plus a Bermudan
/// struck at the swap's own fixed rate: one of the opposite kind, bought,
/// where the holder may cancel; one of the swap's own kind, sold, where the
/// counterparty may: the swap plus that swaption.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CallableSwap {
    /// The swap as booked.
    pub swap: SwaptionUnderlying,
    /// The cancellation right, on the same underlying and dates.
    pub cancellation: BermudanSwaption,
    /// Who holds the right.
    pub callable_by: CallableBy,
}

impl crate::instruments::Product for CallableSwap {
    fn currency(&self) -> Currency {
        self.swap.currency()
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    // Its value is not its legs' sum — the right sits beside them — as a
    // Bermudan's is not.
    fn legs(&self) -> Option<Vec<&Leg>> {
        None
    }

    fn model_nodes(&self, as_of: jiff::civil::Date) -> usize {
        self.cancellation
            .exercise_dates
            .last()
            .map_or(0, |last| crate::instruments::lattice_nodes(as_of, *last))
    }
}

impl CallableSwap {
    /// `swap`, cancellable on `exercise_dates` by `callable_by`.
    ///
    /// # Errors
    /// [`SwaptionError::MixedFixedRates`] where the fixed coupons carry more
    /// than one rate; otherwise whatever [`BermudanSwaption::new`] refuses.
    pub fn new(
        swap: SwaptionUnderlying,
        exercise_dates: Vec<Date>,
        callable_by: CallableBy,
    ) -> Result<Self, SwaptionError> {
        let mut rates = swap.fixed().coupons().iter().filter_map(|c| match c {
            AnyCoupon::Fixed(f) => Some(f.fixed_rate),
            _ => None,
        });
        let strike = rates.next().ok_or(SwaptionError::EmptyFixedLeg)?;
        if rates.any(|r| r != strike) {
            return Err(SwaptionError::MixedFixedRates);
        }
        let pays_fixed = matches!(
            swap.fixed().direction(),
            crate::cashflows::coupons::Direction::Pay
        );
        // The canceller exercises into the reversed swap from its own side:
        // the holder's right is the opposite kind; the counterparty's, seen
        // from the holder, is the swap's own kind, sold.
        let kind = match (callable_by, pays_fixed) {
            (CallableBy::Holder, true) | (CallableBy::Counterparty, false) => Side::Receiver,
            (CallableBy::Holder, false) | (CallableBy::Counterparty, true) => Side::Payer,
        };
        let cancellation = BermudanSwaption::new(swap.clone(), exercise_dates, strike, kind)?;
        Ok(Self {
            swap,
            cancellation,
            callable_by,
        })
    }

    /// Move all fixed coupons and the cancellation strike together. Dates,
    /// directions, collateral, notionals and floating spreads stay booked.
    pub(crate) fn at_rate(&self, rate: f64) -> Self {
        let mut trial = self.clone();
        let fixed = self.swap.fixed().clone().with_fixed_rate(rate);
        match &mut trial.swap {
            SwaptionUnderlying::Vanilla(s) | SwaptionUnderlying::Nonstandard(s, _) => {
                s.fixed = fixed;
            }
            SwaptionUnderlying::Ois(s) => s.fixed = fixed,
        }
        trial.cancellation.underlying = trial.swap.clone();
        trial.cancellation.strike = rate;
        trial
    }

    /// `+1` where the holder owns the right, `−1` where it sold it.
    #[must_use]
    pub fn sign(&self) -> f64 {
        match self.callable_by {
            CallableBy::Holder => 1.0,
            CallableBy::Counterparty => -1.0,
        }
    }
}

impl CallableSwap {
    /// Convert a scheduled swaption into the corresponding cancellable swap.
    /// Exercise terminates the remaining fixed and floating periods. Each
    /// rebate is signed to the original swap holder at its booked payment date.
    /// # Errors
    /// Requires a nonstandard swaption with a settlement for each exercise.
    pub fn scheduled(
        option: &BermudanSwaption,
        callable_by: CallableBy,
    ) -> Result<Self, crate::ScheduledProductError> {
        let mut cancellation = option.clone();
        let SwaptionUnderlying::Nonstandard(swap, fees) = &mut cancellation.underlying else {
            return Err(crate::ScheduledProductError::NotANonstandardSwaption);
        };
        if fees.len() != option.exercise_dates.len() {
            return Err(crate::ScheduledProductError::NoTerminationPayments);
        }
        // The option payoff is the reverse swap for a holder call and the
        // original swap for a counterparty call. Fees have the holder's sign.
        let pays_fixed = matches!(swap.fixed.direction(), crate::Direction::Pay);
        cancellation.kind = match (callable_by, pays_fixed) {
            (CallableBy::Holder, true) | (CallableBy::Counterparty, false) => Side::Receiver,
            _ => Side::Payer,
        };
        for (fee, _) in fees {
            *fee = -*fee;
        }
        Ok(Self {
            swap: cancellation.underlying.clone(),
            cancellation,
            callable_by,
        })
    }
}
