//! The asset swap: a reference bond packaged with a floating leg, quoted as a
//! spread over the risk-free curve.
//!
//! Buy a bond and swap its fixed coupons into floating, and what is left is
//! floating plus a spread — the asset-swap spread, how a credit desk quotes a
//! bond against the swap curve. Two conventions share one numerator and differ
//! only in the notional `N_f` the floating leg runs on:
//!
//! - **par-par**: the buyer pays par whatever the bond's price, and the premium
//!   or discount is amortised through the spread on the full notional;
//! - **proceeds**: the floating leg runs on the cash proceeds, `P_dirty·N`.
//!
//! The package settles on its own `start`, not on the bond's issue. That is
//! when the dirty price changes hands and when the floating leg begins, and for
//! a bond already in issue — the usual case — the two dates are years apart.
//! To the buyer it is worth
//!
//! ```text
//! s·A + I − PV_bond + P_dirty·N·DF(start)
//! ```
//!
//! where `A` is the spread annuity on `N_f`, and `I = N_f·(Σ τ·F·DF + DF(end) −
//! DF(start))` is the floating leg's index part with its notional exchanges.
//! `PV_bond` is the bond's flows paid after `start`, on the **risk-free**
//! curve of its currency. It is never an issuer-spread curve, which would
//! conflate two definitions of "spread over risk-free". On one curve `I`
//! telescopes to zero. Against a projection curve that is not the discount
//! curve it does not, and the basis between the two lands in the spread. The
//! traded dirty price and the spread are **contract terms**: the package
//! prices at them, and the par spread is the one that zeroes it. The package
//! is linear in the spread, so the par spread is read off in closed form
//! rather than solved.

use std::fmt;

use jiff::civil::Date;

use crate::cashflows::coupons::Direction;
use crate::cashflows::legs::{Leg, LegTerms, PaymentRule, ibor_leg, ibor_leg_on_index};
use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::bonds::CallableBond;
use crate::statics::calendars::NullCalendar;
use crate::statics::conventions::BusinessDayConvention;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::schedules::Schedule;
use crate::statics::time::period::Period;

/// Which asset-swap convention the package is struck under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AssetSwapKind {
    /// Swap notional = par; the annuity accrues on the full notional.
    #[default]
    ParPar,
    /// Swap notional = dirty proceeds; the annuity accrues on `P_dirty·N`.
    Proceeds,
}

impl_vocabulary! {
    AssetSwapKind, "asset swap convention";
    ParPar   => "par_par";
    Proceeds => "proceeds";
}

/// An asset swap that cannot be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum AssetSwapError {
    /// The bond carries a call schedule; the package is written on a bullet.
    CallableUnderlying,
    /// The bond is credit-tagged; the package values it risk-free.
    CreditTaggedUnderlying,
    /// The floating schedule has fewer than two dates, or the package would
    /// start on or after the bond's maturity.
    FloatScheduleTooShort,
    /// The floating schedule is not strictly ascending.
    FloatScheduleNotAscending,
    /// The notional is not finite and strictly positive.
    NonPositiveNotional,
    /// The traded dirty price or spread is not a finite number.
    NonFiniteTerms,
}

impl fmt::Display for AssetSwapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AssetSwapError::CallableUnderlying => {
                write!(f, "an asset swap's bond must be a bullet")
            }
            AssetSwapError::CreditTaggedUnderlying => {
                write!(f, "an asset swap's bond must not be credit-tagged")
            }
            AssetSwapError::FloatScheduleTooShort => {
                write!(
                    f,
                    "an asset swap's floating schedule needs at least one period"
                )
            }
            AssetSwapError::FloatScheduleNotAscending => {
                write!(
                    f,
                    "an asset swap's floating schedule must be strictly ascending"
                )
            }
            AssetSwapError::NonPositiveNotional => {
                write!(f, "an asset swap's notional must be strictly positive")
            }
            AssetSwapError::NonFiniteTerms => {
                write!(f, "an asset swap's dirty price and spread must be finite")
            }
        }
    }
}

impl std::error::Error for AssetSwapError {}

/// An asset swap package: a bullet bond, a floating leg on an index, the
/// traded dirty price and spread, the date it settles, and the side.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AssetSwap {
    /// The reference bond, with its collateral. A bullet, not credit-tagged.
    pub bond: CallableBond,
    /// The package's settlement: when the dirty price is paid and the
    /// floating leg starts. The first boundary of
    /// [`float_schedule`](Self::float_schedule).
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub start: Date,
    /// The index the floating leg resets against, and the projection curve
    /// it is valued on.
    pub index: String,
    /// Floating-leg boundary dates, ascending: `n` boundaries delimit `n − 1`
    /// accrual periods, each paid on its end.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub float_schedule: Vec<Date>,
    /// The floating leg's accrual day count.
    pub float_day_count: DayCountFraction,
    /// The package notional, in bond face.
    pub notional: f64,
    /// Par-par or proceeds.
    pub kind: AssetSwapKind,
    /// Whether the holder is the asset-swap buyer — pays the bond's coupons
    /// away, receives floating plus the spread.
    pub position: crate::core::sides::Position,
    /// The traded dirty price per 100.
    pub dirty_price: f64,
    /// The struck spread, as a decimal.
    pub spread: f64,
    /// The floating leg's IBOR coupons on a unit notional, without the spread,
    /// compiled once from the schedule. Scaled by the convention's notional
    /// when valued, so switching convention recompiles nothing.
    pub floating: Leg,
}

impl crate::instruments::Product for AssetSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.bond.bond.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl AssetSwap {
    /// A par-par package settling on `start`, bought at `dirty_price` and
    /// struck at `spread`, whose floating leg resets against `index` every
    /// `float_frequency` from `start` to the bond's maturity.
    ///
    /// The leg rolls backward from the maturity, so its periods end on the
    /// bond's coupon days and any short stub comes first. Every boundary after
    /// `start` is adjusted by the bond's own payment rule, and each period
    /// accrues on Act/360 and pays on its end. A bond paying on unadjusted
    /// dates therefore gives an unadjusted leg.
    ///
    /// # Errors
    /// [`AssetSwapError`] for a callable or credit-tagged bond, a start on or
    /// after the maturity, a non-positive notional, or non-finite terms.
    pub fn new(
        bond: CallableBond,
        start: Date,
        index: impl Into<String>,
        float_frequency: Period,
        notional: f64,
        dirty_price: f64,
        spread: f64,
    ) -> Result<Self, AssetSwapError> {
        let maturity = bond.bond.maturity();
        if start >= maturity {
            return Err(AssetSwapError::FloatScheduleTooShort);
        }
        let unadjusted = Schedule::builder(start, maturity, float_frequency, &NullCalendar)
            .with_business_day_convention(BusinessDayConvention::Following)
            .build()
            .map_err(|_| AssetSwapError::FloatScheduleTooShort)?
            .dates;
        let schedule = unadjusted
            .iter()
            .enumerate()
            .map(|(i, &d)| if i == 0 { d } else { bond.bond.payment_date(d) })
            .collect();
        Self::from_schedule(
            bond,
            index,
            schedule,
            DayCountFraction::Act360,
            notional,
            dirty_price,
            spread,
        )
    }

    /// A par-par package on an explicit floating schedule and day count. The
    /// package settles on the schedule's first date, and each period pays on
    /// its end.
    ///
    /// # Errors
    /// As [`new`](Self::new), plus a schedule with fewer than two dates or
    /// one that is not strictly ascending.
    pub fn from_schedule(
        bond: CallableBond,
        index: impl Into<String>,
        float_schedule: Vec<Date>,
        float_day_count: DayCountFraction,
        notional: f64,
        dirty_price: f64,
        spread: f64,
    ) -> Result<Self, AssetSwapError> {
        if !bond.schedule.is_empty() {
            return Err(AssetSwapError::CallableUnderlying);
        }
        if bond.issuer.is_some() {
            return Err(AssetSwapError::CreditTaggedUnderlying);
        }
        if float_schedule.len() < 2 {
            return Err(AssetSwapError::FloatScheduleTooShort);
        }
        if float_schedule.windows(2).any(|w| w[0] >= w[1]) {
            return Err(AssetSwapError::FloatScheduleNotAscending);
        }
        if !notional.is_finite() || notional <= 0.0 {
            return Err(AssetSwapError::NonPositiveNotional);
        }
        if !dirty_price.is_finite() || !spread.is_finite() {
            return Err(AssetSwapError::NonFiniteTerms);
        }
        let index = index.into();
        let schedule = Schedule {
            dates: float_schedule.clone(),
        };
        let terms = LegTerms {
            notional: 1.0,
            day_count: float_day_count,
            currency: bond.bond.currency,
            direction: Direction::Receive,
            payment: PaymentRule::none(),
        };
        // A registered term index projects as every term leg does: a regular
        // period over the index's own window, fixed on the index's lag, so the
        // package's leg is the note's leg on the same dates. An index with no
        // designated maturity (an overnight index, or a code the registry does
        // not hold) projects over the accrual period, which for an overnight
        // rate is the compounded rate itself.
        let floating = match crate::statics::indices::registry::lookup(&index) {
            Some(crate::statics::indices::AnyIndex::Ibor(term)) => {
                ibor_leg_on_index(&schedule, &terms, &term, 1.0, 0.0)
            }
            _ => ibor_leg(&schedule, &terms, &index, 1.0, 0.0),
        };
        Ok(Self {
            bond,
            start: float_schedule[0],
            index,
            float_schedule,
            float_day_count,
            notional,
            kind: AssetSwapKind::ParPar,
            position: crate::core::sides::Position::Long,
            dirty_price,
            spread,
            floating,
        })
    }

    /// This package under `kind`.
    #[must_use]
    pub fn with_kind(mut self, kind: AssetSwapKind) -> Self {
        self.kind = kind;
        self
    }

    /// The seller's side.
    #[must_use]
    pub fn with_position(mut self, position: crate::core::sides::Position) -> Self {
        self.position = position;
        self
    }

    /// `+1` for the buyer, `−1` for the seller.
    #[must_use]
    pub fn sign(&self) -> f64 {
        crate::core::sides::TradeSide::sign(self.position)
    }

    /// The notional the floating leg runs on: the full notional under
    /// par-par, the dirty proceeds under proceeds.
    #[must_use]
    pub fn annuity_notional(&self) -> f64 {
        match self.kind {
            AssetSwapKind::ParPar => self.notional,
            AssetSwapKind::Proceeds => self.dirty_price / 100.0 * self.notional,
        }
    }

    /// The traded dirty proceeds, `dirty_price / 100 · notional`, paid on
    /// [`start`](Self::start).
    #[must_use]
    pub fn proceeds(&self) -> f64 {
        self.dirty_price / 100.0 * self.notional
    }
}

/// A cross-currency asset swap: a bond in one currency packaged with a
/// floating leg in another at a contract FX rate. Par-par, the buyer pays par
/// in the floating currency, `N_Y = N·fx_rate`, against the bond's dirty
/// proceeds converted at the same rate; on proceeds the floating leg runs on
/// the converted proceeds, `N_Y = P_dirty·N·fx_rate`, so the exchanges at the
/// start cancel and the proceeds come back at the end. Either way the buyer
/// pays the bond's flows away in its own currency and receives floating plus
/// the spread on `N_Y`. To the buyer, in the floating currency,
///
/// ```text
/// s·A_Y + I_Y − S·PV_bond + P_dirty·N·fx_rate·DF_Y(start)
/// ```
///
/// `A_Y` and `I_Y` are [`AssetSwap`]'s floating leg on `N_Y` and the floating
/// currency's curves, `PV_bond` the bond's flows on its own currency's curve
/// under the floating currency's CSA, and `S` spot, floating units per bond
/// unit. In one currency at a rate of one it is the asset swap.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CrossCurrencyAssetSwap {
    /// The package: the bond, the floating schedule on the floating index,
    /// the bond's face as notional, the traded dirty price and the spread.
    pub package: AssetSwap,
    /// The floating leg's currency.
    pub float_currency: crate::statics::money::Currency,
    /// The contract rate, floating units per bond unit.
    pub fx_rate: f64,
    /// The floating currency's own discount key.
    pub float_discount: crate::statics::collateral::CollateralSpec,
    /// The bond's currency under the floating currency's CSA.
    pub bond_discount: crate::statics::collateral::CollateralSpec,
}

/// A cross-currency asset swap that cannot be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CrossCurrencyAssetSwapError {
    /// The bond is in the floating currency: that is an [`AssetSwap`].
    OneCurrency,
    /// The FX rate is not positive and finite.
    FxRate(f64),
}

impl fmt::Display for CrossCurrencyAssetSwapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CrossCurrencyAssetSwapError::OneCurrency => write!(
                f,
                "a cross-currency asset swap's bond is in another currency than its floating leg"
            ),
            CrossCurrencyAssetSwapError::FxRate(rate) => {
                write!(
                    f,
                    "a cross-currency asset swap's FX rate {rate} must be positive and finite"
                )
            }
        }
    }
}

impl std::error::Error for CrossCurrencyAssetSwapError {}

impl CrossCurrencyAssetSwap {
    /// `package` with its floating leg in `float_currency`, struck at
    /// `fx_rate` floating units per bond unit.
    ///
    /// # Errors
    /// [`CrossCurrencyAssetSwapError`] for a bond in the floating currency,
    /// or an FX rate that is not positive and finite.
    pub fn new(
        package: AssetSwap,
        float_currency: crate::statics::money::Currency,
        fx_rate: f64,
    ) -> Result<Self, CrossCurrencyAssetSwapError> {
        let bond_currency = package.bond.bond.currency;
        if bond_currency == float_currency {
            return Err(CrossCurrencyAssetSwapError::OneCurrency);
        }
        if !(fx_rate > 0.0 && fx_rate.is_finite()) {
            return Err(CrossCurrencyAssetSwapError::FxRate(fx_rate));
        }
        Ok(Self {
            package,
            float_currency,
            fx_rate,
            float_discount: crate::statics::collateral::CollateralSpec::Currency(float_currency),
            bond_discount: crate::statics::collateral::CollateralSpec::under_csa(
                bond_currency,
                float_currency,
            ),
        })
    }

    /// The floating notional: the package's convention notional at the
    /// contract rate, `N·fx_rate` par-par, `P_dirty·N·fx_rate` on proceeds.
    #[must_use]
    pub fn float_notional(&self) -> f64 {
        self.package.annuity_notional() * self.fx_rate
    }
}

impl crate::instruments::Product for CrossCurrencyAssetSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.float_currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}
