//! Bond derivatives: the European option on a cash bond, and the bond
//! future's deliverable basket.
//!
//! **The bond option** is quoted on *yield* volatility and priced on *price*
//! volatility, and the bridge between the two is the forward's modified
//! duration. Under the yield-vol engine a vol read off the currency's bond
//! yield vol surface at `(expiry, forward modified duration)` becomes a price
//! vol by `dP = −D·P·dy`: an **absolute** per-100 vol `σ_y·D·F` under the
//! Normal convention (priced by Bachelier), a **relative** vol `σ_y·D·y`
//! under Lognormal (Black-76). It is applied to the forward **dirty** price at
//! exercise settlement — the spot price carried on the bond's repo curve, or
//! on its discount curve when it declares none — against the dirty cash
//! strike, and the premium discounts from expiry. The Hull-White engine prices
//! the same option by the Jamshidian decomposition on the deliverable flows.
//!
//! **The bond future** carries a delivery date and a basket of
//! `(ISIN, conversion factor)` deliverables; conversion factors are
//! exchange-published data, never computed. Its analytics — gross and net
//! basis, implied repo, the cheapest to deliver and the theoretical price —
//! live with the market layer, which resolves the deliverables' curves.
//!
//! Every field is passive contract data.

use std::fmt;

use jiff::civil::Date;

use crate::core::sides::TradeSide;
use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::bonds::{CallableBond, FixedRateBond};
use crate::market::context::CollateralSpec;
use crate::models::analytic::OptionKind;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// A bond option that cannot be built.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BondOptionError {
    /// The underlying carries a call schedule; the option prices the bullet.
    CallableUnderlying,
    /// The underlying is credit-tagged; the option is written on the
    /// risk-free bullet.
    CreditTaggedUnderlying,
    /// The strike is not a finite number.
    NonFiniteStrike,
    /// The option expires on or after the bond's maturity.
    ExpiryNotBeforeMaturity {
        /// The expiry supplied.
        expiry: Date,
        /// The bond's maturity.
        maturity: Date,
    },
    /// Exercise settles before the option expires.
    SettlementBeforeExpiry {
        /// The expiry.
        expiry: Date,
        /// The settlement supplied.
        settlement: Date,
    },
}

impl fmt::Display for BondOptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BondOptionError::CallableUnderlying => {
                write!(f, "a bond option's underlying must be a bullet bond")
            }
            BondOptionError::CreditTaggedUnderlying => {
                write!(f, "a bond option's underlying must not be credit-tagged")
            }
            BondOptionError::NonFiniteStrike => write!(f, "a bond option strike must be finite"),
            BondOptionError::ExpiryNotBeforeMaturity { expiry, maturity } => {
                write!(
                    f,
                    "expiry {expiry} is not before the bond's maturity {maturity}"
                )
            }
            BondOptionError::SettlementBeforeExpiry { expiry, settlement } => write!(
                f,
                "exercise settlement {settlement} is before the expiry {expiry}"
            ),
        }
    }
}

impl std::error::Error for BondOptionError {}

/// The option's strike, in the market's quoting alternatives. Price strikes
/// are per 100 face.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BondStrike {
    /// A clean price per 100 of the face alive at exercise settlement — the
    /// dirty strike is `K + accrued(settlement)` on that face.
    Clean(f64),
    /// A dirty price per 100 of the face alive at exercise settlement.
    Dirty(f64),
    /// A yield — the dirty price it implies on the bond's remaining flows at
    /// exercise settlement, compounded at the coupon frequency.
    Yield(f64),
}

/// Which price a [`BondStrike`] is quoted on, without the number.
///
/// The strike itself carries its value, so a caller naming one by string names
/// this and supplies the value separately — which is what keeps the spelling in
/// the core rather than in each binding that parses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BondStrikeKind {
    /// A clean-price strike.
    Clean,
    /// A dirty-price strike.
    Dirty,
    /// A yield strike.
    Yield,
}

impl_vocabulary! {
    BondStrikeKind, "bond strike";
    Clean => "clean";
    Dirty => "dirty";
    Yield => "yield";
}

/// A price basis is a strike kind: a clean or a dirty price strike.
impl From<crate::statics::securities::PriceBasis> for BondStrikeKind {
    fn from(basis: crate::statics::securities::PriceBasis) -> Self {
        match basis {
            crate::statics::securities::PriceBasis::Clean => Self::Clean,
            crate::statics::securities::PriceBasis::Dirty => Self::Dirty,
        }
    }
}

/// A price strike's basis; a yield strike has none.
impl TryFrom<BondStrikeKind> for crate::statics::securities::PriceBasis {
    type Error = crate::statics::securities::NotAPriceBasis;

    fn try_from(kind: BondStrikeKind) -> Result<Self, Self::Error> {
        match kind {
            BondStrikeKind::Clean => Ok(Self::Clean),
            BondStrikeKind::Dirty => Ok(Self::Dirty),
            BondStrikeKind::Yield => {
                Err(crate::statics::securities::NotAPriceBasis("a yield strike"))
            }
        }
    }
}

impl BondStrikeKind {
    /// The strike of this kind at `value`.
    #[must_use]
    pub fn at(self, value: f64) -> BondStrike {
        match self {
            BondStrikeKind::Clean => BondStrike::Clean(value),
            BondStrikeKind::Dirty => BondStrike::Dirty(value),
            BondStrikeKind::Yield => BondStrike::Yield(value),
        }
    }
}

impl BondStrike {
    /// The quoted number, whatever its basis.
    #[must_use]
    pub fn value(self) -> f64 {
        match self {
            BondStrike::Clean(v) | BondStrike::Dirty(v) | BondStrike::Yield(v) => v,
        }
    }
}

/// Which model a bond option prices under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BondOptionEngine {
    /// A yield vol off the currency's bond yield vol surface, converted to a
    /// price vol by the forward's duration.
    #[default]
    YieldVol,
    /// The Jamshidian decomposition under the currency's Hull-White
    /// parameters.
    HullWhite,
}

impl_vocabulary! {
    BondOptionEngine, "bond option engine";
    YieldVol  => "yield_vol";
    HullWhite => "hull_white";
}

/// The yield-vol engine's intermediate quantities — what a trader reconciles
/// against a quoted premium. Reapplying the closed-form Black/Bachelier
/// formula to these reproduces the premium.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BondOptionDiagnostics {
    /// Forward dirty price per 100 at exercise settlement.
    pub forward_dirty: f64,
    /// Forward yield on the dirty forward (compounded at the coupon
    /// frequency).
    pub forward_yield: f64,
    /// Forward modified duration at the forward yield, in years.
    pub forward_duration: f64,
    /// The yield vol read at `(expiry, forward_duration)`.
    pub yield_vol: f64,
    /// The price vol after the duration conversion, in the units the pricing
    /// formula consumed: absolute per 100 under Normal, relative under
    /// Lognormal.
    pub price_vol: f64,
    /// Accrued per 100 at exercise settlement.
    pub accrued_at_exercise: f64,
    /// The dirty cash strike per 100.
    pub dirty_strike: f64,
    /// Expiry in years, Act/365F from valuation.
    pub expiry_years: f64,
}

/// A European option on a fixed-coupon bullet bond, physically settled.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondOption {
    /// The deliverable bond, with its collateral and any security spread. A
    /// bullet: the call schedule is empty and the bond is not credit-tagged.
    pub bond: CallableBond,
    /// The expiry — the exercise decision date the premium discounts from.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub expiry: Date,
    /// The exercise settlement date the forward price is struck at:
    /// physical delivery settles like a cash trade done at expiry. A stored
    /// contract term, on or after the expiry.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub settlement: Date,
    /// The strike, in one of the market's quoting forms.
    pub strike: BondStrike,
    /// Call (the right to buy the bond) or put.
    pub kind: OptionKind,
    /// The model the option prices under.
    pub engine: BondOptionEngine,
    /// The repo curve the forward carries on, by key; `None` carries on the
    /// discount curve.
    pub repo_key: Option<String>,
    /// The key of the bond yield vol surface the option reads, one surface per
    /// security if wanted; `None` reads
    /// the bond's currency.
    pub yield_vol_key: Option<String>,
}

impl crate::instruments::Product for BondOption {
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

impl BondOption {
    /// A bond option settling on its expiry, priced off the yield vol
    /// surface, carried on the discount curve.
    ///
    /// # Errors
    /// [`BondOptionError`] for a callable or credit-tagged underlying, a
    /// non-finite strike, or an expiry on or after maturity.
    pub fn new(
        bond: CallableBond,
        expiry: Date,
        strike: BondStrike,
        kind: OptionKind,
    ) -> Result<Self, BondOptionError> {
        if !bond.schedule.is_empty() {
            return Err(BondOptionError::CallableUnderlying);
        }
        if bond.issuer.is_some() {
            return Err(BondOptionError::CreditTaggedUnderlying);
        }
        if !strike.value().is_finite() {
            return Err(BondOptionError::NonFiniteStrike);
        }
        let maturity = bond.bond.maturity();
        if expiry >= maturity {
            return Err(BondOptionError::ExpiryNotBeforeMaturity { expiry, maturity });
        }
        Ok(Self {
            bond,
            expiry,
            settlement: expiry,
            strike,
            kind,
            engine: BondOptionEngine::YieldVol,
            repo_key: None,
            yield_vol_key: None,
        })
    }

    /// This option reading the bond yield vol surface pinned under `key`
    /// rather than its currency's.
    #[must_use]
    pub fn with_yield_vol_key(mut self, key: impl Into<String>) -> Self {
        self.yield_vol_key = Some(key.into());
        self
    }

    /// The key of the surface the option reads: its own, or the currency.
    #[must_use]
    pub fn yield_vol_key(&self) -> &str {
        self.yield_vol_key
            .as_deref()
            .unwrap_or_else(|| self.bond.bond.currency.code())
    }

    /// This option with exercise settling on `settlement`.
    ///
    /// # Errors
    /// [`BondOptionError::SettlementBeforeExpiry`] if it precedes the expiry.
    pub fn settling_on(mut self, settlement: Date) -> Result<Self, BondOptionError> {
        if settlement < self.expiry {
            return Err(BondOptionError::SettlementBeforeExpiry {
                expiry: self.expiry,
                settlement,
            });
        }
        self.settlement = settlement;
        Ok(self)
    }

    /// This option priced under `engine`.
    #[must_use]
    pub fn with_engine(mut self, engine: BondOptionEngine) -> Self {
        self.engine = engine;
        self
    }

    /// This option with the forward carried on the repo curve under `key`.
    #[must_use]
    pub fn financed_on(mut self, key: impl Into<String>) -> Self {
        self.repo_key = Some(key.into());
        self
    }

    /// Accrued per 100 at exercise settlement.
    #[must_use]
    pub fn accrued_at_exercise(&self) -> f64 {
        self.bond.bond.accrued(self.settlement)
    }

    /// The dirty cash strike at exercise settlement per 100 of the
    /// **original** face — the basis every price the crate reports is on —
    /// from whichever quoting form the strike carries.
    ///
    /// A clean or dirty strike is quoted per 100 of the face alive at
    /// exercise settlement, so on an amortiser it is scaled by the fraction
    /// alive; the accrued already accrues on that fraction and is added as it
    /// is. A yield strike's implied dirty price is on the original face
    /// already. A bullet's fraction is exactly one.
    #[must_use]
    pub fn dirty_strike(&self) -> f64 {
        let alive = self.bond.bond.outstanding_fraction(self.settlement);
        match self.strike {
            BondStrike::Dirty(k) => k * alive,
            BondStrike::Clean(k) => k * alive + self.accrued_at_exercise(),
            BondStrike::Yield(y) => crate::instruments::bonds::dirty_price(
                &self.bond.bond,
                y,
                self.settlement,
                crate::statics::conventions::YieldBasis::compounded(self.bond.bond.frequency),
            ),
        }
    }
}

/// A bond future that cannot be analysed.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BondFutureError {
    /// The basket is empty.
    EmptyBasket,
    /// A deliverable pays principal down before maturity: a conversion factor
    /// is defined on a bullet.
    AmortisingDeliverable {
        /// The deliverable.
        key: String,
    },
    /// A conversion factor is not finite and strictly positive.
    NonPositiveConversionFactor {
        /// The deliverable it belongs to.
        isin: String,
    },
    /// A deliverable ISIN is absent from the security master.
    UnknownDeliverable {
        /// The ISIN asked for.
        isin: String,
    },
    /// A deliverable's static does not describe a fixed-coupon bond.
    NotFixedCoupon {
        /// The deliverable.
        isin: String,
    },
    /// Delivery is on or before the valuation date.
    DeliveryNotAfterValuation {
        /// The valuation date.
        valuation: Date,
        /// The delivery date.
        delivery: Date,
    },
    /// A curve the analysis needs could not be resolved or answer.
    Pricing(crate::market::context::PricingError),
}

impl BondFutureError {
    /// Whether the caller's input was wrong — an empty or unusable basket, a
    /// delivery not after valuation — rather than a pricing failure.
    #[must_use]
    pub fn is_caller_input(&self) -> bool {
        !matches!(self, BondFutureError::Pricing(_))
    }
}

impl fmt::Display for BondFutureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BondFutureError::EmptyBasket => write!(f, "bond future: empty deliverable basket"),
            BondFutureError::AmortisingDeliverable { key } => write!(
                f,
                "bond future: deliverable {key} pays principal down before maturity; a \
                 conversion factor is defined on a bullet"
            ),
            BondFutureError::NonPositiveConversionFactor { isin } => {
                write!(
                    f,
                    "bond future: {isin} has a non-positive conversion factor"
                )
            }
            BondFutureError::UnknownDeliverable { isin } => {
                write!(f, "bond future: no security registered for {isin}")
            }
            BondFutureError::NotFixedCoupon { isin } => {
                write!(f, "bond future: {isin} is not a fixed-coupon bond")
            }
            BondFutureError::DeliveryNotAfterValuation {
                valuation,
                delivery,
            } => write!(
                f,
                "bond future: delivery {delivery} is not after the valuation date {valuation}"
            ),
            BondFutureError::Pricing(e) => write!(f, "bond future: {e}"),
        }
    }
}

impl std::error::Error for BondFutureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BondFutureError::Pricing(e) => Some(e),
            _ => None,
        }
    }
}

impl From<crate::market::context::PricingError> for BondFutureError {
    fn from(e: crate::market::context::PricingError) -> Self {
        BondFutureError::Pricing(e)
    }
}

/// Which tier of the repo resolution supplied a deliverable's carry curve.
/// `None` on a row means the documented discount-curve fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepoTier {
    /// A repo curve keyed by the deliverable's own ISIN.
    Security,
    /// A repo curve keyed by the security's repo group.
    Group,
    /// A repo curve keyed by the currency — general collateral.
    Currency,
}

impl_vocabulary! {
    RepoTier, "repo tier";
    Security => "security";
    Group    => "group";
    Currency => "currency";
}

/// A bond future: a delivery date and the deliverable basket with its
/// exchange-published conversion factors.
#[derive(Clone, Debug, PartialEq)]
pub struct BondFuture {
    /// The delivery date the basket forwards to.
    pub delivery: Date,
    /// `(ISIN, conversion factor)` deliverables, in basket order.
    pub basket: Vec<(String, f64)>,
    /// The day count the implied repo is quoted on; `None` takes each
    /// deliverable currency's money-market basis
    /// (ACT/360 for USD, EUR, CHF, SEK, NOK and DKK, ACT/365F otherwise).
    pub repo_day_count: Option<DayCountFraction>,
}

impl BondFuture {
    /// A future from its delivery date and `(ISIN, conversion factor)`
    /// basket.
    ///
    /// # Errors
    /// [`BondFutureError::EmptyBasket`] with no deliverables;
    /// [`BondFutureError::NonPositiveConversionFactor`] for a factor that is
    /// not finite and strictly positive.
    pub fn new(delivery: Date, basket: Vec<(String, f64)>) -> Result<Self, BondFutureError> {
        if basket.is_empty() {
            return Err(BondFutureError::EmptyBasket);
        }
        for (isin, cf) in &basket {
            if !cf.is_finite() || *cf <= 0.0 {
                return Err(BondFutureError::NonPositiveConversionFactor { isin: isin.clone() });
            }
        }
        Ok(Self {
            delivery,
            basket,
            repo_day_count: None,
        })
    }

    /// Deliverable keys in basket order, including repeated entries.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &str> {
        self.basket.iter().map(|(key, _)| key.as_str())
    }

    /// The future with its implied repo quoted on `day_count` for every
    /// deliverable, in place of each currency's money-market basis.
    #[must_use]
    pub fn with_repo_day_count(mut self, day_count: DayCountFraction) -> Self {
        self.repo_day_count = Some(day_count);
        self
    }

    /// The day count a deliverable in `currency` quotes its implied repo on:
    /// the future's stated one, else the currency's money-market basis —
    /// ACT/360 for USD, EUR, CHF, SEK, NOK and DKK, ACT/365F otherwise.
    #[must_use]
    pub(crate) fn repo_day_count_for(&self, currency: Currency) -> DayCountFraction {
        self.repo_day_count
            .unwrap_or_else(|| match currency.code() {
                "USD" | "EUR" | "CHF" | "SEK" | "NOK" | "DKK" => DayCountFraction::Act360,
                _ => DayCountFraction::Act365Fixed,
            })
    }
}

/// A basket entry already resolved to the bond it delivers — what the
/// analytics consume. The security-master path builds these from ISINs; a
/// caller holding bonds already builds them directly.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Deliverable {
    /// Names the row, and is the security-tier key of the carry cascade.
    /// The ISIN on the security-master path.
    pub key: String,
    /// The bond delivered.
    pub bond: FixedRateBond,
    /// The exchange-published conversion factor.
    pub conversion_factor: f64,
    /// The group-tier key of the carry cascade, tried after `key`. The
    /// security's repo group on the security-master path.
    pub repo_group: Option<String>,
}

// --- exchange conversion factors -------------------------------------------

/// How the CME counts a deliverable's remaining months past whole years:
/// rounded down to a quarter for the 10-year note, Ultra 10-year, bond and
/// Ultra bond contracts, and to a whole month for the 2-, 3- and 5-year notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmeMaturityRounding {
    /// Whole months: the 2-, 3- and 5-year note contracts (TU, Z3N, FV).
    Month,
    /// Whole quarters: the 10-year, Ultra 10-year, bond and Ultra bond
    /// contracts (TY, TN, US, UB).
    Quarter,
}

impl_vocabulary! {
    CmeMaturityRounding, "CME maturity rounding";
    Month   => "month", ["short"];
    Quarter => "quarter", ["long"];
}

/// The CME Treasury futures conversion factor: the price of $1 of the bond
/// at a 6% yield, `a·[(coupon/2) + c + d] − b`, rounded to four decimals, as
/// CME's *Calculating U.S. Treasury Futures Conversion Factors* defines it.
///
/// `coupon` is the annual coupon as a decimal (`0.0375`), rounded here to the
/// nearest 1/8% with ties up. Remaining maturity runs in whole months from
/// `delivery` (the first day of the delivery month) to `maturity`
/// (or the call date): `n` whole years and `z` further months, `z` rounded
/// down to a quarter under [`CmeMaturityRounding::Quarter`]. Then `v = z` for
/// `z < 7`, else `z − 6`; `a = 1.03^(−v/6)`; `b = (coupon/2)(6 − v)/6`;
/// `c = 1.03^(−2n)` for `z < 7`, else `1.03^(−(2n+1))`; `d = (coupon/0.06)(1 − c)`.
#[must_use]
pub fn cme_conversion_factor(
    coupon: f64,
    maturity: Date,
    delivery: Date,
    rounding: CmeMaturityRounding,
) -> f64 {
    // Nearest eighth of a percent, ties up.
    let coupon = (coupon * 800.0 + 0.5).floor() / 800.0;
    let mut months = i32::from(maturity.year() - delivery.year()) * 12
        + i32::from(maturity.month())
        - i32::from(delivery.month());
    if maturity.day() < delivery.day() {
        months -= 1;
    }
    let months = months.max(0);
    let n = months / 12;
    let mut z = months % 12;
    if rounding == CmeMaturityRounding::Quarter {
        z -= z % 3;
    }
    let v = f64::from(if z < 7 { z } else { z - 6 });
    let a = 1.03_f64.powf(-v / 6.0);
    let b = (coupon / 2.0) * (6.0 - v) / 6.0;
    let periods = if z < 7 { 2 * n } else { 2 * n + 1 };
    let c = 1.03_f64.powi(-periods);
    let d = (coupon / 0.06) * (1.0 - c);
    let factor = a * ((coupon / 2.0) + c + d) - b;
    (factor * 1e4).round() / 1e4
}

/// Eurex's conversion factor for an annual-coupon EUR-denominated bond,
/// rounded to six decimals, as *Conversion factor calculation for
/// EUR-denominated bonds* states it:
///
/// `CF = (1 + not/100)^(−f)·[c/100·δi/act2 + c/not·((1 + not/100) − (1 + not/100)^(−n)) + (1 + not/100)^(−n)] − c/100·(δi/act2 − δe/act1)`
///
/// with `coupon` (`c`) and `notional_coupon` (`not`: 0.06 for the Schatz,
/// Bobl, Bund and Buxl) as decimals, as every rate in this crate is; the
/// formula's percentages are formed inside. Coupons fall on the maturity's anniversaries:
/// NCD is the first after `delivery`, NCD1y and NCD2y one and two years
/// before it, and LCD the last coupon paid before delivery — NCD1y — or,
/// when `first_coupon` is still to come on the delivery date, the
/// `interest_start` a long first coupon accrues from (a Bund issued in July
/// with its first coupon the next August is the market's usual case). `δe = NCD1y − delivery`,
/// `δi = NCD1y − LCD` in actual days; `act1` and `act2` are the year ending
/// at NCD where their `δ` is negative and the year before it otherwise;
/// `f = 1 + δe/act1`; `n` is whole years from NCD to maturity.
#[must_use]
pub fn eurex_conversion_factor(
    coupon: f64,
    maturity: Date,
    delivery: Date,
    interest_start: Date,
    first_coupon: Date,
    notional_coupon: f64,
) -> f64 {
    let years_before = |years: i32| -> Date {
        maturity
            .checked_sub(jiff::Span::new().months(12 * u32::try_from(years).unwrap_or(0)))
            .ok()
            .unwrap_or(maturity)
    };
    // The next coupon date: the first anniversary of maturity after delivery.
    let mut back = i32::from(maturity.year() - delivery.year()) + 1;
    while back > 0 && years_before(back) <= delivery {
        back -= 1;
    }
    let ncd = years_before(back);
    let ncd_1y = years_before(back + 1);
    let ncd_2y = years_before(back + 2);
    let lcd = if first_coupon > delivery {
        interest_start
    } else {
        ncd_1y
    };
    let days = |from: Date, to: Date| f64::from((to - from).get_days());
    let delta_e = days(delivery, ncd_1y);
    let delta_i = days(lcd, ncd_1y);
    let year_ending_ncd = days(ncd_1y, ncd);
    let year_before = days(ncd_2y, ncd_1y);
    let act1 = if delta_e < 0.0 {
        year_ending_ncd
    } else {
        year_before
    };
    let act2 = if delta_i < 0.0 {
        year_ending_ncd
    } else {
        year_before
    };
    let f = 1.0 + delta_e / act1;
    let n = back;
    let (coupon, notional_coupon) = (coupon * 100.0, notional_coupon * 100.0);
    let growth = 1.0 + notional_coupon / 100.0;
    let discount_n = growth.powi(-n);
    let factor = growth.powf(-f)
        * (coupon / 100.0 * delta_i / act2
            + coupon / notional_coupon * (growth - discount_n)
            + discount_n)
        - coupon / 100.0 * (delta_i / act2 - delta_e / act1);
    (factor * 1e6).round() / 1e6
}

/// Eurex's conversion factor for a semi-annual-coupon Italian government bond
/// delivered into the Euro-BTP future, rounded to seven decimals, as
/// *Conversion factor calculation for Euro-BTP Future* states it: the
/// [`eurex_conversion_factor`] formula on half-year coupon periods,
/// `cn/(100·cf)` the per-period notional yield, each coupon and the
/// redemption discounted a further `delay/daycount` periods for a payment
/// date that rolls off a weekend or holiday — `delay` the days it rolls,
/// `daycount` the actual days of the period after it. The payments roll
/// following on the TARGET calendar, where BTPs pay.
///
/// `coupon` and `notional_coupon` are decimals; the other arguments are
/// [`eurex_conversion_factor`]'s.
#[must_use]
pub fn eurex_btp_conversion_factor(
    coupon: f64,
    maturity: Date,
    delivery: Date,
    interest_start: Date,
    first_coupon: Date,
    notional_coupon: f64,
) -> f64 {
    let target = crate::statics::calendars::center("EUTA");
    let factor = eurex_periodic_factor(
        coupon,
        (interest_start, first_coupon, maturity, delivery),
        notional_coupon,
        2,
        Some(target.as_ref()),
    );
    (factor * 1e7).round() / 1e7
}

/// The Eurex formula on `per_year` coupon periods, unrounded: each payment
/// rolled following on `paid_on`, if given, and discounted the further
/// fraction of a period it rolls.
fn eurex_periodic_factor(
    coupon: f64,
    (interest_start, first_coupon, maturity, delivery): (Date, Date, Date, Date),
    notional_coupon: f64,
    per_year: u32,
    paid_on: Option<&dyn crate::statics::calendars::Calendar>,
) -> f64 {
    let step = 12 / per_year;
    // The coupon date `periods` periods before maturity; negative is after.
    let before = |periods: i32| -> Date {
        let months = step * periods.unsigned_abs();
        if periods >= 0 {
            maturity.checked_sub(jiff::Span::new().months(months)).ok()
        } else {
            maturity.checked_add(jiff::Span::new().months(months)).ok()
        }
        .unwrap_or(maturity)
    };
    // The next coupon date: the first after delivery.
    let mut back =
        (i32::from(maturity.year() - delivery.year()) + 1) * i32::try_from(per_year).unwrap_or(1);
    while back > 0 && before(back) <= delivery {
        back -= 1;
    }
    let (ncd, ncd_1, ncd_2) = (before(back), before(back + 1), before(back + 2));
    let lcd = if first_coupon > delivery {
        interest_start
    } else {
        ncd_1
    };
    let days = |from: Date, to: Date| f64::from((to - from).get_days());
    let delta_e = days(delivery, ncd_1);
    let delta_i = days(lcd, ncd_1);
    let (period_to_ncd, period_before) = (days(ncd_1, ncd), days(ncd_2, ncd_1));
    let act1 = if delta_e < 0.0 {
        period_to_ncd
    } else {
        period_before
    };
    let act2 = if delta_i < 0.0 {
        period_to_ncd
    } else {
        period_before
    };
    let f = 1.0 + delta_e / act1;
    let per_period = coupon / f64::from(per_year);
    let growth = 1.0 + notional_coupon / f64::from(per_year);
    // Periods from NCD to the payment on the i-th coupon date after it, its
    // roll included.
    let periods_to = |i: i32| -> f64 {
        let regular = before(back - i);
        let rolled = paid_on.map_or(regular, |calendar| {
            let mut day = regular;
            while !calendar.is_business_day(day) {
                day += jiff::Span::new().days(1);
            }
            day
        });
        f64::from(i) + days(regular, rolled) / days(regular, before(back - i - 1))
    };
    let coupons: f64 = (0..=back)
        .map(|i| per_period * growth.powf(-periods_to(i)))
        .sum();
    let redemption = growth.powf(-periods_to(back));
    growth.powf(-f) * (per_period * delta_i / act2 + coupons + redemption)
        - per_period * (delta_i / act2 - delta_e / act1)
}

/// Eurex's conversion factor for a CHF-denominated Swiss Confederation bond
/// delivered into the CONF future, as *Conversion factor calculation for
/// CHF-denominated bonds* states it:
///
/// `CF = (1 + not/100)^(−f)·[c/not·((1 + not/100) − (1 + not/100)^(−n)) + (1 + not/100)^(−n)] − c/100·(1 − f)`
///
/// with `n` the whole years from `delivery` to `maturity` and `f` the full
/// months from `delivery` to the next coupon date (an anniversary of
/// maturity, `delivery` itself included) over twelve — `f = 1` and `n − 1`
/// when there is no full month. `coupon` and `notional_coupon` are decimals.
/// The document states no rounding, so none is applied.
#[must_use]
pub fn eurex_chf_conversion_factor(
    coupon: f64,
    maturity: Date,
    delivery: Date,
    notional_coupon: f64,
) -> f64 {
    let whole = |months: u32| maturity.checked_sub(jiff::Span::new().months(months)).ok();
    // Whole years to maturity, and the next coupon date on or after delivery.
    let mut n = 0_u32;
    while whole(12 * (n + 1)).is_some_and(|d| d >= delivery) {
        n += 1;
    }
    let ncd = whole(12 * n).unwrap_or(maturity);
    let mut months = 0_u32;
    while delivery
        .checked_add(jiff::Span::new().months(months + 1))
        .is_ok_and(|d| d <= ncd)
    {
        months += 1;
    }
    let (f, n) = if months == 0 {
        (1.0, n.saturating_sub(1))
    } else {
        (f64::from(months) / 12.0, n)
    };
    let growth = 1.0 + notional_coupon;
    let discount_n = growth.powi(-i32::try_from(n).unwrap_or(i32::MAX));
    growth.powf(-f) * (coupon / notional_coupon * (growth - discount_n) + discount_n)
        - coupon * (1.0 - f)
}

/// The ICE Long Gilt conversion factor: the clean price per unit nominal of
/// `bond` at a gross redemption yield of `notional_coupon` (a decimal, 0.04
/// for the Long Gilt), compounded semi-annually, settled on
/// `delivery` — the first calendar day of the delivery month,
/// business day or not — rounded to seven decimals, as ICE's contract
/// specification defines it.
///
/// The gilt conventions are the contract's, not the caller's: the bond is
/// priced under the 7-business-day ex-dividend rule whatever rule it carries.
/// Its schedule and day count are the bond's own: a gilt is booked on
/// ACT/ACT ICMA semi-annual.
///
/// A gilt issued shortly before a coupon date and first paying a period later
/// is booked with [`FixedRateBond::with_first_coupon`], and its long first
/// period accrues by the ICMA split.
#[must_use]
pub fn ice_gilt_conversion_factor(
    bond: &FixedRateBond,
    delivery: Date,
    notional_coupon: f64,
) -> f64 {
    use crate::statics::conventions::DayType;
    use crate::statics::conventions::YieldBasis;
    use crate::statics::securities::ExDivRule;
    let gilt = bond.clone().with_ex_div(ExDivRule {
        days: 7,
        day_type: DayType::Business,
    });
    let price = crate::instruments::bonds::clean_price(
        &gilt,
        notional_coupon,
        delivery,
        YieldBasis::compounded(crate::statics::conventions::Frequency::SemiAnnual),
    );
    (price / 100.0 * 1e7).round() / 1e7
}

/// A **bookable** bond future position: a basket, a size, and a traded price.
///
/// The contract [`BondFuture`] is reference data — a delivery date and a list of
/// ISINs. This is a *position* in it, and the difference is what makes it
/// valuable on a book: it carries its deliverables **already resolved** to
/// bonds, so pricing consults no security master, and it carries one repo key
/// per deliverable, so the seam can hand it one carry curve per row.
///
/// The value is undiscounted. A bond future is margined daily, so the position
/// settles variation margin rather than a discounted claim, exactly as
/// [`RateFuture`](crate::instruments::rates::RateFuture) does.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondFuturePosition {
    /// The delivery date the basket forwards to.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub delivery: Date,
    /// The deliverables, resolved once at construction.
    pub deliverables: Vec<Deliverable>,
    /// The carry keys, [`BondFuturePosition::CARRY_TIERS`] per deliverable, in
    /// deliverable order then tier order.
    ///
    /// The position declares the same repo curve priority as the basket
    /// analytics. For each deliverable, try its security key, repo group,
    /// currency and finally the discount curve. Both pricing paths must use
    /// the same funding rate when several curves are available.
    ///
    /// The seam carries a flat key list and resolves each key independently, so
    /// the cascade crosses it as a fixed-stride run and the pricer takes the
    /// first key that resolved. A deliverable with no repo group repeats its own
    /// key in that slot: the tiers are a preference order, not a set, and a key
    /// resolved twice costs one lookup and preserves the order exactly.
    ///
    /// *Which* keys are asked is fixed at construction; whether one *resolves*
    /// stays a pricing-time question, which is why the resolved slot is an
    /// `Option` and a row no key answers carries on the discount curve.
    ///
    /// Not public, and read through [`carry_keys`](Self::carry_keys). The list
    /// is a pure function of [`deliverables`](Self::deliverables) —
    /// [`carry_cascade`](Self::carry_cascade) is that function — and it exists
    /// as a field only because [`risk_factors`] hands out keys **borrowed** from
    /// the position, so something here must own the strings.
    ///
    /// Two mechanisms guard the correspondence between this list and the basket,
    /// because they cover different populations. Narrowing the field to the crate
    /// means no caller outside it can set the two apart — a struct literal that
    /// desynchronised them does not compile. Inside the crate a literal still
    /// can, which is why
    /// [`cascade_is_well_formed`](Self::cascade_is_well_formed) is checked where
    /// the declaration is made. Neither is redundant: without the check a short
    /// list reads past the end of the resolved slots into exactly the
    /// discount-curve fall back a market gap produces, and prices silently.
    ///
    /// [`risk_factors`]: crate::market::context::PricingRiskFactors::risk_factors
    pub(crate) repo_keys: Vec<String>,
    /// The currency the position settles in.
    pub currency: Currency,
    /// The collateral its discounting is read under.
    pub collateral: CollateralSpec,
    /// The number of contracts held.
    pub contracts: f64,
    /// The face each contract delivers — 100_000 for the Treasury complex.
    /// A price point is worth `contract_size / 100`.
    pub contract_size: f64,
    /// The price the position was struck at, per 100.
    pub traded_price: f64,
    /// `+1` long, `−1` short.
    pub position: crate::core::sides::Position,
}

impl crate::instruments::Product for BondFuturePosition {
    fn currency(&self) -> crate::statics::money::Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }

    fn final_payment_date(&self) -> Option<jiff::civil::Date> {
        Some(self.delivery)
    }
}

impl BondFuturePosition {
    /// How many carry keys a deliverable declares: the security, group and
    /// currency tiers of [`RepoTier`], in that order.
    pub const CARRY_TIERS: usize = 3;

    /// One deliverable's carry cascade, in preference order: its own key, its
    /// repo group, its currency.
    ///
    /// The single definition of a row's run. A deliverable with no repo group
    /// repeats its own key rather than shortening the run — the tiers are a
    /// preference order, not a set, so a key resolved twice costs one lookup and
    /// keeps the stride exactly [`CARRY_TIERS`](Self::CARRY_TIERS) wide. Stating
    /// the width and the content in one place is what keeps them from drifting.
    #[must_use]
    pub fn carry_cascade(deliverable: &Deliverable) -> [String; Self::CARRY_TIERS] {
        [
            deliverable.key.clone(),
            deliverable
                .repo_group
                .clone()
                .unwrap_or_else(|| deliverable.key.clone()),
            deliverable.bond.currency.code().to_owned(),
        ]
    }

    /// The declared carry keys: one [`CARRY_TIERS`](Self::CARRY_TIERS)-wide run
    /// per deliverable, in deliverable order then tier order.
    #[must_use]
    pub fn carry_keys(&self) -> &[String] {
        &self.repo_keys
    }

    /// Whether the declared key list holds exactly one full run per deliverable.
    ///
    /// The correspondence the seam cannot express: it carries the cascade as a
    /// flat list with no arity, so this is the only thing standing between a
    /// desynchronised list and a silent mispricing.
    #[must_use]
    pub fn cascade_is_well_formed(&self) -> bool {
        self.repo_keys.len() == self.deliverables.len() * Self::CARRY_TIERS
    }

    /// A position in `future`, resolving every basket ISIN through the security
    /// master once, here, so that pricing never needs one.
    ///
    /// Each row declares its whole carry cascade — its ISIN, its repo group, its
    /// currency — so the position and the passive analytics carry every row the
    /// same way on any market both can price.
    ///
    /// # Errors
    /// [`BondFutureError::UnknownDeliverable`] for an ISIN the master does not
    /// hold, and [`BondFutureError::NotFixedCoupon`] for a deliverable that is
    /// not a fixed-coupon bond.
    pub fn new(
        future: &BondFuture,
        securities: &crate::statics::security_master::Securities,
        contracts: f64,
        contract_size: f64,
        traded_price: f64,
    ) -> Result<Self, BondFutureError> {
        let deliverables = future.resolve_basket(securities)?;
        Ok(Self::from_deliverables(
            future.delivery,
            deliverables,
            contracts,
            contract_size,
            traded_price,
        ))
    }

    /// A position over deliverables the caller has already resolved.
    ///
    /// The position takes its currency from the first deliverable; an empty
    /// basket has none to take and falls back to USD.
    ///
    /// # Panics
    ///
    /// Only if the built-in `USD` code failed to parse, which it does not.
    #[must_use]
    pub fn from_deliverables(
        delivery: Date,
        deliverables: Vec<Deliverable>,
        contracts: f64,
        contract_size: f64,
        traded_price: f64,
    ) -> Self {
        let currency = deliverables
            .first()
            .map_or_else(|| "USD".parse().expect("a currency"), |d| d.bond.currency);
        // Three keys a row, in the cascade's preference order — one run per
        // deliverable, built through the one definition of a run, so the list
        // and the basket cannot be constructed apart.
        let repo_keys = deliverables.iter().flat_map(Self::carry_cascade).collect();
        Self {
            delivery,
            deliverables,
            repo_keys,
            currency,
            collateral: CollateralSpec::Currency(currency),
            contracts,
            contract_size,
            traded_price,
            position: crate::core::sides::Position::Long,
        }
    }

    /// The short side.
    #[must_use]
    pub fn with_position(mut self, position: crate::core::sides::Position) -> Self {
        self.position = position;
        self
    }

    /// What one price point is worth to this position.
    #[must_use]
    pub fn price_point_value(&self) -> f64 {
        self.contracts * self.contract_size / 100.0
    }
}

/// One deliverable's analytics at a quoted futures price.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliverableAnalysis {
    /// The row's name — its deliverable's `key`, which is the ISIN on the
    /// security-master path.
    pub key: String,
    /// Its exchange-published conversion factor.
    pub conversion_factor: f64,
    /// Spot clean price per 100, settling on the valuation date.
    pub spot_clean: f64,
    /// Forward clean price per 100 at delivery, carried on its repo curve —
    /// on the discount curve when none resolves.
    pub forward_clean: f64,
    /// The tier that supplied the carry curve, or `None` for the
    /// discount-curve fallback.
    pub carry_tier: Option<RepoTier>,
    /// The gross basis: `spot_clean − F·CF`.
    pub basis: f64,
    /// `forward_clean − F·CF`.
    pub net_basis: f64,
    /// Coupons per 100 the deliverable pays after the valuation date and on
    /// or before delivery: `Σcᵢ`.
    pub interim_coupons: f64,
    /// The day count `implied_repo` is quoted on.
    pub repo_day_count: DayCountFraction,
    /// The simple financing rate the invoice implies, each interim coupon
    /// reinvested to delivery at the same rate:
    /// `(I + Σcᵢ − P) / (P·τ − Σcᵢ·τᵢ)`, with `I = F·CF + accrued(delivery)`,
    /// `P` the spot dirty price, `τ` valuation to delivery and `τᵢ` coupon
    /// payment to delivery, on `repo_day_count`.
    pub implied_repo: f64,
}

/// The basket analysis: one row per deliverable, the cheapest to deliver, and
/// the theoretical futures price off its forward.
#[derive(Clone, Debug, PartialEq)]
pub struct BondFutureAnalysis {
    /// One row per deliverable, in basket order.
    pub rows: Vec<DeliverableAnalysis>,
    /// The cheapest-to-deliver row's `key`: the minimum net basis. A label
    /// for display; `ctd_index` is the typed twin a cross-language check
    /// compares.
    pub ctd: String,
    /// The cheapest-to-deliver row's position in `rows` — the same row `ctd`
    /// names, typed, so a check needs no string comparison.
    pub ctd_index: usize,
    /// `forward_clean(CTD) / CF(CTD)`.
    pub theoretical_price: f64,
}

// --- The option on a bond future ---------------------------------------------

pub use crate::statics::listed_future::{ExerciseStyle, PremiumStyle};

/// A bond future option that cannot be built, naming the field.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum BondFutureOptionError {
    /// The strike is not finite.
    Strike(f64),
    /// The number of contracts is not finite and positive.
    Contracts(f64),
    /// The contract size is not finite and positive.
    ContractSize(f64),
    /// The traded premium is negative or not finite.
    Premium(f64),
    /// The template code names no futures option template, or its rule cannot
    /// date the month asked for.
    Template(String),
    /// An exercise style a futures option does not carry.
    Exercise(crate::statics::listed_future::UnsupportedExercise),
}

impl fmt::Display for BondFutureOptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BondFutureOptionError::Strike(k) => write!(f, "a strike of {k} is not a price"),
            BondFutureOptionError::Contracts(n) => {
                write!(f, "{n} contracts: the number of contracts must be positive")
            }
            BondFutureOptionError::ContractSize(v) => {
                write!(
                    f,
                    "a contract of {v} face: the contract size must be positive"
                )
            }
            BondFutureOptionError::Premium(p) => {
                write!(
                    f,
                    "a traded premium of {p}: the premium is a non-negative price"
                )
            }
            BondFutureOptionError::Template(detail) => write!(f, "{detail}"),
            BondFutureOptionError::Exercise(refusal) => write!(f, "{refusal}"),
        }
    }
}

impl std::error::Error for BondFutureOptionError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Exercise(error) => Some(error),
            _ => None,
        }
    }
}

/// An option on a listed bond future: the right to a futures position at the
/// strike, priced off the **quoted** futures price and the contract's option
/// vol surface.
///
/// Two contract axes decide the model (see
/// [`npv`](crate::market::context::Priceable::npv)): the
/// [`PremiumStyle`] — futures-style is margined and undiscounted, paid is
/// discounted to expiry — and the [`ExerciseStyle`], which matters only when
/// the premium is paid.
///
/// The value is per position: `side · contracts · point value · (model −
/// traded premium)` for a futures-style option, whose margin settles against
/// the price it was traded at, and `side · contracts · point value · model`
/// for a paid one, whose premium is a past exchange rather than a claim.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondFutureOption {
    /// The future the option exercises into.
    pub contract: crate::statics::listed_future::ListedFutureId,
    /// The last day the option can be exercised.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub expiry: Date,
    /// The strike, per 100 face of the future.
    pub strike: f64,
    /// Call (the right to go long the future) or put.
    pub kind: OptionKind,
    /// European or American.
    pub exercise: ExerciseStyle,
    /// Futures-style or paid.
    pub premium_style: PremiumStyle,
    /// The number of contracts held.
    pub contracts: f64,
    /// The face one contract delivers — 100,000 for most bond futures,
    /// 200,000 for the CBOT 2-year. A price point is worth
    /// `contract_size / 100`, as on [`BondFuturePosition`].
    pub contract_size: f64,
    /// `+1` long, `−1` short.
    pub position: crate::core::sides::Position,
    /// The premium the option was traded at, per 100 face.
    pub traded_premium: f64,
    /// The currency the option settles in.
    pub currency: Currency,
    /// The collateral a paid premium's option value is discounted under.
    pub collateral: CollateralSpec,
}

impl BondFutureOption {
    /// One long contract on `contract`, struck at `strike` per 100, expiring
    /// on `expiry`, with a point value of 1,000, traded at a premium of zero
    /// and discounted on `currency`'s cash collateral.
    ///
    /// # Errors
    /// [`BondFutureOptionError::Strike`] for a strike that is not finite.
    pub fn new(
        contract: crate::statics::listed_future::ListedFutureId,
        expiry: Date,
        strike: f64,
        kind: OptionKind,
        premium_style: PremiumStyle,
        exercise: ExerciseStyle,
        currency: Currency,
    ) -> Result<Self, BondFutureOptionError> {
        if !strike.is_finite() {
            return Err(BondFutureOptionError::Strike(strike));
        }
        let exercise = exercise
            .supported_by(
                "a bond future option",
                &[ExerciseStyle::European, ExerciseStyle::American],
            )
            .map_err(BondFutureOptionError::Exercise)?;
        Ok(Self {
            contract,
            expiry,
            strike,
            kind,
            exercise,
            premium_style,
            contracts: 1.0,
            contract_size: 100_000.0,
            position: crate::core::sides::Position::Long,
            traded_premium: 0.0,
            currency,
            collateral: CollateralSpec::Currency(currency),
        })
    }

    /// This option on `contracts` contracts.
    ///
    /// # Errors
    /// [`BondFutureOptionError::Contracts`] unless finite and positive.
    pub fn with_contracts(mut self, contracts: f64) -> Result<Self, BondFutureOptionError> {
        if !(contracts.is_finite() && contracts > 0.0) {
            return Err(BondFutureOptionError::Contracts(contracts));
        }
        self.contracts = contracts;
        Ok(self)
    }

    /// This option on contracts of `contract_size` face each.
    ///
    /// # Errors
    /// [`BondFutureOptionError::ContractSize`] unless finite and positive.
    pub fn with_contract_size(mut self, contract_size: f64) -> Result<Self, BondFutureOptionError> {
        if !(contract_size.is_finite() && contract_size > 0.0) {
            return Err(BondFutureOptionError::ContractSize(contract_size));
        }
        self.contract_size = contract_size;
        Ok(self)
    }

    /// This option traded at `premium` per 100.
    ///
    /// # Errors
    /// [`BondFutureOptionError::Premium`] for a negative or non-finite one.
    pub fn with_traded_premium(mut self, premium: f64) -> Result<Self, BondFutureOptionError> {
        if !(premium.is_finite() && premium >= 0.0) {
            return Err(BondFutureOptionError::Premium(premium));
        }
        self.traded_premium = premium;
        Ok(self)
    }

    /// This option discounted under `collateral`.
    #[must_use]
    pub fn with_collateral(mut self, collateral: CollateralSpec) -> Self {
        self.collateral = collateral;
        self
    }

    /// The short side.
    #[must_use]
    pub fn with_position(mut self, position: crate::core::sides::Position) -> Self {
        self.position = position;
        self
    }

    /// What one price point is worth to this position.
    #[must_use]
    pub fn price_point_value(&self) -> f64 {
        self.position.sign() * self.contracts * (self.contract_size / 100.0)
    }
}

/// One long contract of the option of `year`-`month` under the futures option
/// template `code`, struck at `strike` per 100: the template's premium style,
/// exercise style, currency and point value, its expiry by the template's rule
/// on its calendar, and its underlying the quarterly future the month exercises
/// into.
///
/// # Errors
/// [`BondFutureOptionError::Template`] for a code that names no futures option
/// template, a month outside 1–12, or an expiry the rule lands on a holiday
/// for (state the expiry and build with [`BondFutureOption::new`]);
/// [`BondFutureOptionError::Strike`] for a strike that is not finite.
pub fn bond_future_option_from_template(
    code: &str,
    year: i32,
    month: u32,
    strike: f64,
    kind: OptionKind,
) -> Result<BondFutureOption, BondFutureOptionError> {
    let template = futures_option_template(code)?;
    let expiry = template
        .expiry(year, month)
        .map_err(|e| template_error(&e))?;
    let underlying = template
        .underlying(year, month)
        .map_err(|e| template_error(&e))?;
    on_template(&template, underlying, expiry, strike, kind)
}

/// One long contract of the weekly option designated to expire on
/// `designated` under the futures option template `code`, struck at `strike`
/// per 100: its last trading day and the quarterly future it exercises into by
/// [`FutureOptionTemplate::weekly`](crate::statics::templates::futures_option::FutureOptionTemplate::weekly),
/// the rest as [`bond_future_option_from_template`].
///
/// # Errors
/// [`BondFutureOptionError::Template`] for a code that names no futures option
/// template, or a day the exchange lists no weekly for;
/// [`BondFutureOptionError::Strike`] for a strike that is not finite.
pub fn weekly_bond_future_option_from_template(
    code: &str,
    designated: Date,
    strike: f64,
    kind: OptionKind,
) -> Result<BondFutureOption, BondFutureOptionError> {
    let template = futures_option_template(code)?;
    let (expiry, underlying) = template
        .weekly(designated)
        .map_err(|e| template_error(&e))?;
    on_template(&template, underlying, expiry, strike, kind)
}

fn futures_option_template(
    code: &str,
) -> Result<crate::statics::templates::futures_option::FutureOptionTemplate, BondFutureOptionError>
{
    use crate::statics::templates::AnyTemplate;
    match crate::statics::templates::registry::template(code) {
        Ok(AnyTemplate::FutureOption(t)) => Ok(t),
        Ok(other) => Err(BondFutureOptionError::Template(format!(
            "{code} is a {} template, not a futures option template",
            other.family()
        ))),
        Err(e) => Err(BondFutureOptionError::Template(e.to_string())),
    }
}

fn template_error(
    e: &crate::statics::templates::futures_option::FutureOptionTemplateError,
) -> BondFutureOptionError {
    BondFutureOptionError::Template(e.to_string())
}

fn on_template(
    template: &crate::statics::templates::futures_option::FutureOptionTemplate,
    underlying: crate::statics::listed_future::ListedFutureId,
    expiry: Date,
    strike: f64,
    kind: OptionKind,
) -> Result<BondFutureOption, BondFutureOptionError> {
    BondFutureOption::new(
        underlying,
        expiry,
        strike,
        kind,
        template.premium_style,
        template.exercise,
        template.currency,
    )?
    .with_contract_size(template.contract_size)
}

impl crate::instruments::Product for BondFutureOption {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        vec![("expiry", self.expiry)]
    }

    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

/// The quantities a futures option is priced from, per 100 — what a trader
/// reconciles against an exchange quote. Recombining
/// `european + early_exercise` reproduces the per-100 model value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BondFutureOptionDiagnostics {
    /// The quoted futures price.
    pub futures_price: f64,
    /// The vol read off the surface at the option's expiry and strike.
    pub vol: f64,
    /// Whether the vol is a Black or a Bachelier price vol.
    pub convention: crate::marketdata::rate_vol::VolConvention,
    /// The option's life in the surface's time measure, in years.
    pub time: f64,
    /// The discount factor to expiry — 1 for a futures-style option.
    pub discount: f64,
    /// The European value.
    pub european: f64,
    /// What early exercise adds — zero unless American with a paid premium.
    pub early_exercise: f64,
    /// The Barone-Adesi–Whaley critical futures price, where it applies.
    pub critical_price: Option<f64>,
}

#[cfg(test)]
mod tests {
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    #[test]
    fn the_periodic_formula_on_annual_periods_is_the_eur_one() {
        for delivery in [d(2026, 3, 10), d(2026, 1, 4), d(2026, 12, 10)] {
            let dates = (d(2020, 1, 4), d(2021, 1, 4), d(2035, 1, 4), delivery);
            let periodic = super::eurex_periodic_factor(0.025, dates, 0.06, 1, None);
            let eur =
                super::eurex_conversion_factor(0.025, dates.2, delivery, dates.0, dates.1, 0.06);
            assert!(
                (periodic - eur).abs() < 5e-7,
                "{delivery}: {periodic} vs {eur}"
            );
        }
    }

    #[test]
    fn a_semi_annual_bond_at_the_notional_coupon_is_par_on_its_coupon_date() {
        let dates = (d(2020, 3, 1), d(2020, 9, 1), d(2035, 3, 1), d(2026, 9, 1));
        let par = super::eurex_periodic_factor(0.06, dates, 0.06, 2, None);
        assert!((par - 1.0).abs() < 1e-14, "{par}");
    }
}
