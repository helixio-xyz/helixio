//! Financing trades: the bond forward, the bond total return swap and the
//! equity total return swap.
//!
//! The two bond trades carry a reference bond's price forward on a **repo**
//! curve — through [`forward_price`](crate::market::bond_readings::forward_price)
//! at [`PriceBasis::Dirty`](crate::statics::securities::PriceBasis) —
//! and are ordinary priceables on the seam: each declares the curves it
//! reads (the bond currency's discount, the repo curve by key, and for the
//! swap the funding curves) and is priced once, generically, in every mode.
//! Neither resolves the market directly: the seam carries a repo key instead.
//!
//! Every field is passive contract data. The repo curve is named by a plain
//! string key the instrument carries: the market store keys repo curves by
//! string, so the instrument says which curve it finances on.

use std::fmt;

use jiff::civil::Date;

use crate::instruments::bonds::{CouponDiscounting, FixedRateBond};
use crate::market::context::CollateralSpec;
use crate::statics::credit_identity::CreditCurveId;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// A financing trade that cannot be built as specified.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FinancingError {
    /// Inconsistent currencies in a basket or on an unconverted leg.
    MixedCurrencies {
        /// The bond's currency.
        bond: Currency,
        /// The funding leg's currency.
        funding: Currency,
    },
    /// Fewer than two reset boundaries, or boundaries not strictly ascending.
    MalformedResets,
    /// Inconsistent funded TRS terms.
    InvalidTrsFunding(&'static str),
    /// A basket with no constituents.
    EmptyBasket,
    /// A constituent whose weight is not finite and strictly positive.
    NonPositiveWeight {
        /// Which constituent, counting from zero.
        constituent: usize,
    },
    /// A forward whose settlement precedes its forward date.
    SettlementBeforeForward {
        /// The forward (price-determination) date.
        forward: Date,
        /// The settlement date.
        settlement: Date,
    },
    /// An equity swap whose quantity or initial price is not finite and
    /// strictly positive.
    NonPositiveEquityTerms,
    /// An equity swap basket that is empty or names an equity twice.
    MalformedEquityBasket,
    /// A dividend payout ratio that is not finite and non-negative.
    MalformedDividendPayout,
    /// Overnight funding that accrues continuously or under a lockout,
    /// which a period valued to date cannot apply.
    MalformedOvernightFunding,
}

impl fmt::Display for FinancingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FinancingError::MixedCurrencies { bond, funding } => write!(
                f,
                "inconsistent bond currencies {bond} and {funding}: use one basket currency and specify opening FX for foreign funding"
            ),
            FinancingError::MalformedResets => {
                write!(
                    f,
                    "a reset schedule needs at least two strictly ascending boundaries"
                )
            }
            FinancingError::InvalidTrsFunding(reason) => f.write_str(reason),
            FinancingError::EmptyBasket => write!(f, "a bond basket needs a constituent"),
            FinancingError::NonPositiveWeight { constituent } => write!(
                f,
                "basket constituent {constituent}'s weight is not a finite, strictly \
                 positive face multiplier"
            ),
            FinancingError::SettlementBeforeForward {
                forward,
                settlement,
            } => write!(
                f,
                "settlement {settlement} must not precede the forward date {forward}"
            ),
            FinancingError::MalformedOvernightFunding => write!(
                f,
                "an equity swap's overnight funding compounds or averages its daily prints, \
                 without a lockout, which needs the whole period"
            ),
            FinancingError::MalformedDividendPayout => write!(
                f,
                "an equity swap's dividend payout ratio must be finite and non-negative"
            ),
            FinancingError::MalformedEquityBasket => write!(
                f,
                "an equity total return swap needs at least one constituent and no name twice"
            ),
            FinancingError::NonPositiveEquityTerms => write!(
                f,
                "an equity total return swap's quantity and initial price must be finite \
                 and strictly positive"
            ),
        }
    }
}

impl std::error::Error for FinancingError {}

/// An equity total return swap: the total return on a basket of one or more
/// equities against a funding leg, single-currency, valued on the period
/// under way as accrued to date.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EquityTotalReturnSwap {
    /// The constituents' names, as the market quotes their spots.
    pub names: Vec<String>,
    /// The return and funding currency.
    pub currency: Currency,
    /// Shares of each constituent, aligned with `names`.
    pub quantities: Vec<f64>,
    /// The contractual price per share each constituent's first period
    /// starts from, aligned with `names`.
    pub initial_prices: Vec<f64>,
    /// Reset boundaries, ascending: the return and funding periods.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub reset_schedule: Vec<Date>,
    /// The funding leg's accrual day count.
    pub funding_day_count: DayCountFraction,
    /// The margin over the funding index, as a decimal.
    pub funding_margin: f64,
    /// Gearing on the index fixing; `0.0` makes the funding fixed at the
    /// margin.
    pub funding_gearing: f64,
    /// The funding leg's discounting collateral.
    pub funding_collateral: CollateralSpec,
    /// The funding index whose fixing at a period's start sets its rate.
    pub funding_index: Option<String>,
    /// `true` pays the total return and receives funding.
    pub pay_total_return: bool,
    /// The funding notional where the contract states one; `None` is
    /// `Σ quantity · initial_price`.
    pub funding_notional: Option<f64>,
    /// The share of each dividend the return pays: one is the full
    /// dividend, `0.85` one paid net of a 15% withholding.
    pub dividend_payout_ratio: f64,
    /// Funding that accumulates the overnight `funding_index`'s daily
    /// prints over the period, in place of one fixing at its start.
    pub funding_overnight: Option<OvernightFunding>,
}

/// How an equity swap's funding accumulates an overnight index: compounded
/// or averaged, under observation conventions, on a calendar.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OvernightFunding {
    /// Compounded or averaged (`Simple`).
    pub accumulation: crate::statics::conventions::AccrualCompounding,
    /// The lookback, observation shift and daily bounds the prints are read
    /// under. A lockout is refused: it needs the whole period.
    pub conventions: crate::cashflows::legs::ObservationConventions,
    /// The calendar the daily prints are observed on, by code.
    pub calendar: String,
    /// The index's own day count, each print's weight.
    pub index_day_count: DayCountFraction,
}

impl crate::instruments::Product for EquityTotalReturnSwap {
    fn currency(&self) -> Currency {
        self.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl EquityTotalReturnSwap {
    /// A total-return **receiver** with Act/360 funding on the currency's
    /// cash collateral, zero margin and unit gearing.
    ///
    /// # Errors
    /// [`FinancingError::MalformedResets`] for fewer than two or non-ascending
    /// boundaries; [`FinancingError::NonPositiveEquityTerms`] for a quantity
    /// or initial price that is not finite and positive.
    pub fn new(
        name: impl Into<String>,
        currency: Currency,
        quantity: f64,
        initial_price: f64,
        reset_schedule: Vec<Date>,
    ) -> Result<Self, FinancingError> {
        Self::basket(
            vec![(name.into(), quantity, initial_price)],
            currency,
            reset_schedule,
        )
    }

    /// [`new`](Self::new) on a basket of `(name, quantity, initial_price)`
    /// constituents.
    ///
    /// # Errors
    /// As [`new`](Self::new), for any constituent;
    /// [`FinancingError::MalformedEquityBasket`] for an empty basket or a
    /// repeated name.
    pub fn basket(
        constituents: Vec<(String, f64, f64)>,
        currency: Currency,
        reset_schedule: Vec<Date>,
    ) -> Result<Self, FinancingError> {
        if reset_schedule.len() < 2 || reset_schedule.windows(2).any(|w| w[1] <= w[0]) {
            return Err(FinancingError::MalformedResets);
        }
        if constituents
            .iter()
            .any(|(_, q, p)| !(q.is_finite() && *q > 0.0 && p.is_finite() && *p > 0.0))
        {
            return Err(FinancingError::NonPositiveEquityTerms);
        }
        let distinct: std::collections::BTreeSet<&str> =
            constituents.iter().map(|(n, _, _)| n.as_str()).collect();
        if constituents.is_empty() || distinct.len() != constituents.len() {
            return Err(FinancingError::MalformedEquityBasket);
        }
        let (names, rest): (Vec<String>, Vec<(f64, f64)>) = constituents
            .into_iter()
            .map(|(n, q, p)| (n, (q, p)))
            .unzip();
        let (quantities, initial_prices) = rest.into_iter().unzip();
        Ok(EquityTotalReturnSwap {
            names,
            currency,
            quantities,
            initial_prices,
            reset_schedule,
            funding_day_count: DayCountFraction::Act360,
            funding_margin: 0.0,
            funding_gearing: 1.0,
            funding_collateral: CollateralSpec::Currency(currency),
            funding_index: None,
            pay_total_return: false,
            funding_notional: None,
            dividend_payout_ratio: 1.0,
            funding_overnight: None,
        })
    }

    /// Takes `side` of the total return: the receiver is paid the equity
    /// performance and pays the funding, the payer the reverse.
    #[must_use]
    pub fn with_side(mut self, side: crate::core::sides::TotalReturnSide) -> Self {
        self.pay_total_return = side == crate::core::sides::TotalReturnSide::Payer;
        self
    }

    /// This swap funded on the overnight `index` (a registry code) at
    /// `margin`, its daily prints accumulated under `funding` over each
    /// period.
    ///
    /// # Errors
    /// [`FinancingError::MalformedOvernightFunding`] for continuous
    /// accumulation or a lockout.
    pub fn with_overnight_funding(
        mut self,
        index: impl Into<String>,
        margin: f64,
        funding: OvernightFunding,
    ) -> Result<Self, FinancingError> {
        if funding.conventions.cutoff > 0
            || funding.accumulation == crate::statics::conventions::AccrualCompounding::Continuous
        {
            return Err(FinancingError::MalformedOvernightFunding);
        }
        self.funding_index = Some(index.into());
        self.funding_margin = margin;
        self.funding_gearing = 1.0;
        self.funding_overnight = Some(funding);
        Ok(self)
    }

    /// This swap paying `ratio` of each dividend.
    ///
    /// # Errors
    /// [`FinancingError::MalformedDividendPayout`] for a ratio that is not
    /// finite and non-negative.
    pub fn with_dividend_payout(mut self, ratio: f64) -> Result<Self, FinancingError> {
        if !(ratio.is_finite() && ratio >= 0.0) {
            return Err(FinancingError::MalformedDividendPayout);
        }
        self.dividend_payout_ratio = ratio;
        Ok(self)
    }

    /// The funding leg's notional: stated, or `Σ quantity · initial_price`.
    #[must_use]
    pub fn funded_notional(&self) -> f64 {
        self.funding_notional.unwrap_or_else(|| {
            self.quantities
                .iter()
                .zip(&self.initial_prices)
                .map(|(q, p)| q * p)
                .sum()
        })
    }
}

/// A linear bond forward: the reference bond's dirty price at the forward
/// date, carried on the repo curve, against a locked strike.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondForward {
    /// The reference bond.
    pub bond: FixedRateBond,
    /// Package notional in bond face.
    pub notional: f64,
    /// The locked strike per 100 face.
    pub strike: f64,
    /// Whether the strike is quoted clean or dirty.
    pub strike_basis: crate::statics::securities::PriceBasis,
    /// How coupons paid through the forward date are removed from spot.
    #[cfg_attr(feature = "serde", serde(default))]
    pub coupon_discounting: CouponDiscounting,
    /// The forward (price-determination) date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub forward_date: Date,
    /// The settlement date the payoff discounts to.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub settlement_date: Date,
    /// `+1` long, `−1` short.
    pub position: crate::core::sides::Position,
    /// The issuer whose survival to the forward date scales the payoff, if
    /// the forward knocks out on default.
    pub knockout_issuer: Option<CreditCurveId>,
    /// The repo curve the bond is financed on.
    pub repo_key: String,
    /// The collateral key the payoff discounts under.
    pub collateral: CollateralSpec,
}

impl crate::instruments::Product for BondForward {
    fn currency(&self) -> crate::statics::money::Currency {
        self.bond.currency
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl BondForward {
    /// A long forward with a clean strike, no knockout, financed on
    /// `repo_key`, discounting on the bond currency's cash collateral.
    ///
    /// # Errors
    /// [`FinancingError::SettlementBeforeForward`] if the dates are inverted.
    pub fn new(
        bond: FixedRateBond,
        notional: f64,
        strike: f64,
        forward_date: Date,
        settlement_date: Date,
        repo_key: impl Into<String>,
    ) -> Result<Self, FinancingError> {
        if settlement_date < forward_date {
            return Err(FinancingError::SettlementBeforeForward {
                forward: forward_date,
                settlement: settlement_date,
            });
        }
        let collateral = CollateralSpec::Currency(bond.currency);
        Ok(BondForward {
            bond,
            notional,
            strike,
            strike_basis: crate::statics::securities::PriceBasis::Clean,
            coupon_discounting: CouponDiscounting::Repo,
            forward_date,
            settlement_date,
            position: crate::core::sides::Position::Long,
            knockout_issuer: None,
            repo_key: repo_key.into(),
            collateral,
        })
    }

    /// The short side.
    #[must_use]
    pub fn with_position(mut self, position: crate::core::sides::Position) -> Self {
        self.position = position;
        self
    }

    /// Select the interim coupon discount curve. Defaults to repo.
    #[must_use]
    pub fn with_coupon_discounting(mut self, mode: CouponDiscounting) -> Self {
        self.coupon_discounting = mode;
        self
    }

    /// States whether the strike is clean (the accrued at the forward date
    /// is added to it) or dirty (accrued-inclusive).
    #[must_use]
    pub fn with_strike_basis(mut self, basis: crate::statics::securities::PriceBasis) -> Self {
        self.strike_basis = basis;
        self
    }

    /// Knocks out on `issuer`'s default before the forward date.
    #[must_use]
    pub fn with_knockout(mut self, issuer: CreditCurveId) -> Self {
        self.knockout_issuer = Some(issuer);
        self
    }

    /// The notional-scaled strike amount: `strike·N/100`, plus the accrued at
    /// the forward date when the strike is quoted clean, so that the forward
    /// dirty price and the strike net accrued exactly once.
    #[must_use]
    pub fn strike_amount(&self) -> f64 {
        let accrued = match self.strike_basis {
            crate::statics::securities::PriceBasis::Clean => self.bond.accrued(self.forward_date),
            crate::statics::securities::PriceBasis::Dirty => 0.0,
        };
        (self.strike + accrued) * self.notional / 100.0
    }
}

/// One bond in a [`BondBasket`]: the bond, its weight as a **face multiplier**
/// on the package notional, and the contractual starting clean price per 100
/// face the first reset is anchored on.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BasketConstituent {
    /// The bond.
    pub bond: FixedRateBond,
    /// Face of this bond per unit of package notional. Weights need not sum
    /// to one — a basket may be levered or partial — but each is positive.
    pub weight: f64,
    /// The starting clean price per 100 face.
    pub initial_price: f64,
    /// The repo curve this bond is carried on, where it is financed apart
    /// from the package; `None` carries it on the swap's own repo curve.
    pub repo_key: Option<String>,
    /// The issuer whose credit this constituent's return is contingent on:
    /// its return and flows pay only while the issuer survives, and a
    /// default settles the depreciation at the market recovery. `None`
    /// returns the bond as if it could not default.
    pub issuer: Option<CreditCurveId>,
}

/// A basket of bonds a total return swap returns, **replicated** from its
/// constituents: the swap's return leg is the weighted sum of each bond's
/// price return and pass-through flows, and its funding is on the weighted
/// starting price. A single bond is the basket of one.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondBasket {
    /// The constituents, in one currency, each with a positive weight.
    pub constituents: Vec<BasketConstituent>,
}

impl BondBasket {
    /// A basket from its constituents.
    ///
    /// # Errors
    /// [`FinancingError::EmptyBasket`] with no constituents;
    /// [`FinancingError::NonPositiveWeight`] for a weight that is not finite
    /// and strictly positive; [`FinancingError::MixedCurrencies`] when a
    /// constituent's currency differs from the first's.
    pub fn new(constituents: Vec<BasketConstituent>) -> Result<Self, FinancingError> {
        let Some(first) = constituents.first() else {
            return Err(FinancingError::EmptyBasket);
        };
        let currency = first.bond.currency;
        for (i, c) in constituents.iter().enumerate() {
            if !c.weight.is_finite() || c.weight <= 0.0 {
                return Err(FinancingError::NonPositiveWeight { constituent: i });
            }
            if c.bond.currency != currency {
                return Err(FinancingError::MixedCurrencies {
                    bond: c.bond.currency,
                    funding: currency,
                });
            }
        }
        Ok(Self { constituents })
    }

    /// The basket of one: `bond` at weight one, starting at `initial_price`.
    #[must_use]
    pub fn single(bond: FixedRateBond, initial_price: f64) -> Self {
        Self {
            constituents: vec![BasketConstituent {
                bond,
                weight: 1.0,
                initial_price,
                repo_key: None,
                issuer: None,
            }],
        }
    }

    /// The basket's currency — every constituent's.
    #[must_use]
    pub fn currency(&self) -> Currency {
        self.constituents[0].bond.currency
    }

    /// Weighted starting clean price per 100, excluding opening accrued interest.
    #[must_use]
    pub fn funded_per_100(&self) -> f64 {
        self.constituents
            .iter()
            .map(|c| c.weight * c.initial_price)
            .sum()
    }
}

/// Funding structure of a single-bond or basket total return swap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TrsFunding {
    /// Financing interest applies to the balance left after the haircut.
    #[default]
    PartiallyFunded,
    /// The receiver funds the whole dirty value and receives the underlying cash flows.
    FullyFunded,
}

crate::core::vocabulary::impl_vocabulary! {
    TrsFunding, "trs_funding";
    PartiallyFunded => "partially_funded";
    FullyFunded => "fully_funded";
}

/// How the swap delivers bond coupons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TrsCouponTreatment {
    /// `deferred`.
    #[default]
    Deferred,
    /// `paid`.
    Paid,
    /// `reinvested`.
    Reinvested,
}

crate::core::vocabulary::impl_vocabulary! {
    TrsCouponTreatment, "trs_coupon_treatment";
    Deferred => "deferred";
    Paid => "paid";
    Reinvested => "reinvested";
}

/// When reinvested coupons are paid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ReinvestmentHorizon {
    /// `next_reset`.
    #[default]
    NextReset,
    /// `maturity`.
    Maturity,
}

crate::core::vocabulary::impl_vocabulary! {
    ReinvestmentHorizon, "reinvestment_horizon";
    NextReset => "next_reset";
    Maturity => "maturity";
}

/// How the funding leg is valued.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FundingValuation {
    /// `mtm`.
    #[default]
    Mtm,
    /// `accrual`.
    Accrual,
}

crate::core::vocabulary::impl_vocabulary! {
    FundingValuation, "funding_valuation";
    Mtm => "mtm";
    Accrual => "accrual";
}

/// Discount curve for funding payments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FundingDiscounting {
    /// `csa`.
    #[default]
    Csa,
    /// `repo`.
    Repo,
}

crate::core::vocabulary::impl_vocabulary! {
    FundingDiscounting, "funding_discounting";
    Csa => "csa";
    Repo => "repo";
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
enum SettlementPolicy {
    #[default]
    AllowForecast,
    RequireFixings,
}

/// A bond total return swap: the reference bond's total return against a
/// floating funding leg, optionally in another currency.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BondTotalReturnSwap {
    /// The underlying: a basket of bonds, replicated from its constituents,
    /// each with its weight and its contractual starting clean price. A
    /// single-bond swap is the basket of one.
    pub basket: BondBasket,
    /// Optional clean-price fixing series in constituent order, per 100 face.
    #[cfg_attr(feature = "serde", serde(default))]
    pub(crate) reset_price_indices: Vec<String>,
    /// Require published observations for cash paid between historical closes.
    #[cfg_attr(feature = "serde", serde(default))]
    settlement_policy: SettlementPolicy,
    /// Foreign funding terms. The bond curve remains in the asset currency.
    pub(crate) cross_currency: Option<TrsFx>,
    /// Package notional in bond face.
    pub notional: f64,
    /// Reset boundaries, ascending: `n+1` boundaries make `n` reset periods,
    /// and the funding leg's schedule.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub reset_schedule: Vec<Date>,
    /// The funding leg's accrual day count.
    pub funding_day_count: DayCountFraction,
    /// The margin over the funding index, as a decimal.
    pub funding_margin: f64,
    /// Gearing on the projected index; `0.0` makes the funding fixed at the
    /// margin.
    pub funding_gearing: f64,
    /// The funding leg's discounting collateral.
    pub funding_collateral: CollateralSpec,
    /// The funding leg's projection index; `None` projects off the discount
    /// curve.
    pub funding_index: Option<String>,
    /// `true` pays the total return and receives funding.
    pub pay_total_return: bool,
    /// `true` passes bond cashflows through at their own dates; `false` at
    /// the enclosing reset date.
    pub pay_coupons_immediately: bool,
    /// Coupon settlement convention.
    #[cfg_attr(feature = "serde", serde(default))]
    pub coupon_treatment: TrsCouponTreatment,
    /// Business-day gap for paid coupons.
    #[cfg_attr(feature = "serde", serde(default))]
    pub coupon_payment_lag: Option<crate::LagAdjustment>,
    /// Settlement horizon for retained coupons.
    #[cfg_attr(feature = "serde", serde(default))]
    pub reinvestment_horizon: ReinvestmentHorizon,
    /// Simple ACT/360 reinvestment rate, otherwise use the constituent repo curve.
    #[cfg_attr(feature = "serde", serde(default))]
    pub reinvestment_rate: Option<f64>,
    /// Interim coupon curve for clean forward prices.
    #[cfg_attr(feature = "serde", serde(default))]
    pub coupon_discounting: CouponDiscounting,
    /// Funding leg value used in NPV and records.
    #[cfg_attr(feature = "serde", serde(default))]
    pub funding_valuation: FundingValuation,
    /// A trade-level choice overrides book defaults.
    #[cfg_attr(feature = "serde", serde(default))]
    pub funding_valuation_explicit: bool,
    /// Funding payment discount curve.
    #[cfg_attr(feature = "serde", serde(default))]
    pub funding_discounting: FundingDiscounting,

    /// The repo curve the package is financed on: every constituent that
    /// names no curve of its own is carried here.
    pub repo_key: String,
    /// The repo curve each constituent is carried on, in basket order — its
    /// own where it names one, the package's otherwise. Derived at
    /// construction. Foreign funding appends the funding currency key
    /// for optional funding-leg repo discounting.
    pub repo_keys: Vec<String>,
    /// The issuer of each constituent whose bond is credit-tagged, in basket
    /// order, tagged constituents only. Derived at construction; the seam
    /// borrows it as the swap's credit basket, and the return leg reads the
    /// resolved curves back in the same order.
    pub issuers: Vec<CreditCurveId>,
    /// Funding structure. Partial funding is the default.
    #[cfg_attr(feature = "serde", serde(default))]
    pub trs_funding: TrsFunding,
    /// Fraction of the opening dirty value posted up front on a partial TRS.
    #[cfg_attr(feature = "serde", serde(default))]
    pub haircut: f64,
    /// Cash collateral received as a fraction of funding, for reporting only.
    pub independent_amount: f64,
    /// Explicit interest-bearing balance, otherwise dirty value less the haircut.
    pub funding_notional: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct TrsFx {
    pub funding: Currency,
    pub bond_curve: CollateralSpec,
    pub rate: f64,
    pub index: crate::marketdata::fixings::FixingSource,
    pub settlement: Option<crate::LagAdjustment>,
}

impl crate::instruments::Product for BondTotalReturnSwap {
    fn currency(&self) -> crate::statics::money::Currency {
        self.funding_currency()
    }

    fn contract_dates(&self) -> Vec<(&'static str, jiff::civil::Date)> {
        Vec::new()
    }
    fn legs(&self) -> Option<Vec<&crate::cashflows::legs::Leg>> {
        None
    }
}

impl BondTotalReturnSwap {
    /// Require published bond, FX and named funding resets for realized P&L.
    /// Forecast NPV and forward carry remain unchanged.
    ///
    /// # Errors
    /// A partially funded trade needs named price and floating rate series.
    /// Credit-contingent settlements do not have a contractual cash table.
    pub fn with_required_settlement_fixings(mut self) -> Result<Self, FinancingError> {
        if !self.issuers.is_empty() {
            return Err(FinancingError::InvalidTrsFunding(
                "credit-contingent returns have no settlement table",
            ));
        }
        if !self.fully_funded() {
            if self.reset_price_indices.is_empty() {
                return Err(FinancingError::InvalidTrsFunding(
                    "required settlement fixings need a BOND- price index for each bond",
                ));
            }
            if self.funding_gearing != 0.0 && self.funding_index.is_none() {
                return Err(FinancingError::InvalidTrsFunding(
                    "required settlement fixings need funding_index or fixed funding",
                ));
            }
        }
        self.settlement_policy = SettlementPolicy::RequireFixings;
        Ok(self)
    }

    pub(crate) fn requires_settlement_fixings(&self) -> bool {
        self.settlement_policy == SettlementPolicy::RequireFixings
    }

    pub(crate) fn coupon_pay_date(&self, date: Date, reset: Date) -> Date {
        if self.pay_coupons_immediately || self.coupon_treatment == TrsCouponTreatment::Paid {
            return self
                .coupon_payment_lag
                .as_ref()
                .map_or(date, |lag| lag.apply(date));
        }
        if self.coupon_treatment == TrsCouponTreatment::Reinvested
            && self.reinvestment_horizon == ReinvestmentHorizon::Maturity
        {
            return self.reset_schedule.last().copied().unwrap_or(reset);
        }
        reset
    }

    /// Observations needed for cash paid in (from, to], including the
    /// opening fixings of any settled period. Excludes contractual strikes.
    #[must_use]
    pub fn settlement_fixings(&self, from: Date, to: Date) -> Vec<(String, Date)> {
        let mut needed = std::collections::BTreeSet::new();
        let mut fx_dates = std::collections::BTreeSet::new();
        let due = |d| from < d && d <= to;
        for (i, w) in self.reset_schedule.windows(2).enumerate() {
            if !due(w[1]) {
                continue;
            }
            if self.fully_funded() {
                if i + 2 == self.reset_schedule.len() {
                    fx_dates.insert(w[1]);
                }
                continue;
            }
            for &date in &w[usize::from(i == 0)..] {
                fx_dates.insert(date);
                for index in &self.reset_price_indices {
                    needed.insert((index.clone(), date));
                }
            }
            if self.funding_gearing != 0.0
                && let Some(index) = &self.funding_index
            {
                needed.insert((index.clone(), w[0]));
            }
        }
        if let Some(fx) = &self.cross_currency {
            for c in &self.basket.constituents {
                let bond = &c.bond;
                let flows = bond.accrued_coupons_and_principal_per_100(self.reset_schedule[0]);
                for w in self.reset_schedule.windows(2) {
                    let start = bond.settlement_date(w[0]);
                    let end = bond.settlement_date(w[1]);
                    for &(_, date, coupon, principal) in &flows {
                        if date <= start || date > end {
                            continue;
                        }
                        if self.fully_funded() && principal != 0.0 && due(date) {
                            fx_dates.insert(date);
                        }
                        let pay = self.coupon_pay_date(date, w[1]);
                        if coupon != 0.0 && due(pay) {
                            fx_dates.insert(self.coupon_fx_date(date, pay));
                        }
                    }
                }
            }
            for date in fx_dates {
                for key in fx.index.keys() {
                    needed.insert((key.to_owned(), date));
                }
            }
        }
        needed.into_iter().collect()
    }

    /// Set the clean-price series used after the contractual opening reset.
    ///
    /// # Errors
    /// Requires one nonempty series per bond and a periodic price return.
    pub fn with_reset_price_indices(
        mut self,
        indices: Vec<String>,
    ) -> Result<Self, FinancingError> {
        if self.fully_funded()
            || indices.len() != self.basket.constituents.len()
            || indices
                .iter()
                .any(|s| !crate::marketdata::fixings::is_bond_price_key(s))
        {
            return Err(FinancingError::InvalidTrsFunding(
                "partially funded TRS requires one BOND-<name> reset price index per constituent",
            ));
        }
        self.reset_price_indices = indices;
        Ok(self)
    }

    /// A total-return **receiver** with Act/360 floating funding on the bond
    /// currency's cash collateral, zero margin, unit gearing, coupons passed
    /// through at the reset date.
    ///
    /// # Errors
    /// [`FinancingError::MalformedResets`] for fewer than two or non-ascending
    /// boundaries.
    pub fn new(
        bond: FixedRateBond,
        notional: f64,
        initial_price: f64,
        reset_schedule: Vec<Date>,
        repo_key: impl Into<String>,
    ) -> Result<Self, FinancingError> {
        Self::on_basket(
            BondBasket::single(bond, initial_price),
            notional,
            reset_schedule,
            repo_key,
        )
    }

    /// A total-return **receiver** on a basket, with the same defaults as
    /// [`new`](Self::new): Act/360 floating funding on the basket currency's
    /// cash collateral, zero margin, unit gearing, coupons passed through at
    /// the reset date.
    ///
    /// # Errors
    /// [`FinancingError::MalformedResets`] for fewer than two or non-ascending
    /// boundaries.
    pub fn on_basket(
        basket: BondBasket,
        notional: f64,
        reset_schedule: Vec<Date>,
        repo_key: impl Into<String>,
    ) -> Result<Self, FinancingError> {
        if reset_schedule.len() < 2 || reset_schedule.windows(2).any(|w| w[1] <= w[0]) {
            return Err(FinancingError::MalformedResets);
        }
        let funding_collateral = CollateralSpec::Currency(basket.currency());
        let repo_key = repo_key.into();
        let repo_keys = basket
            .constituents
            .iter()
            .map(|c| c.repo_key.clone().unwrap_or_else(|| repo_key.clone()))
            .collect();
        let issuers = basket
            .constituents
            .iter()
            .filter_map(|c| c.issuer.clone())
            .collect();
        Ok(BondTotalReturnSwap {
            basket,
            cross_currency: None,
            notional,
            reset_schedule,
            reset_price_indices: Vec::new(),
            settlement_policy: SettlementPolicy::AllowForecast,
            funding_day_count: DayCountFraction::Act360,
            funding_margin: 0.0,
            funding_gearing: 1.0,
            funding_collateral,
            funding_index: None,
            pay_total_return: false,
            pay_coupons_immediately: false,
            coupon_treatment: TrsCouponTreatment::Deferred,
            coupon_payment_lag: None,
            reinvestment_horizon: ReinvestmentHorizon::NextReset,
            reinvestment_rate: None,
            coupon_discounting: CouponDiscounting::Repo,
            funding_valuation: FundingValuation::Mtm,
            funding_valuation_explicit: false,
            funding_discounting: FundingDiscounting::Csa,
            trs_funding: TrsFunding::PartiallyFunded,
            haircut: 0.0,
            independent_amount: 0.0,

            repo_key,
            repo_keys,
            issuers,
            funding_notional: None,
        })
    }

    /// Sets the funding leg's notional, in place of the one the initial
    /// price implies.
    #[must_use]
    pub fn with_funding_notional(mut self, notional: f64) -> Self {
        self.funding_notional = Some(notional);
        self
    }

    /// Sets the funding margin.
    #[must_use]
    pub fn with_funding_margin(mut self, margin: f64) -> Self {
        self.funding_margin = margin;
        self
    }

    /// Sets the funding gearing.
    #[must_use]
    pub fn with_funding_gearing(mut self, gearing: f64) -> Self {
        self.funding_gearing = gearing;
        self
    }

    /// Sets the funding projection index.
    #[must_use]
    pub fn with_funding_index(mut self, index: impl Into<String>) -> Self {
        self.funding_index = Some(index.into());
        self
    }

    /// Set foreign funding and the contractual opening rate in funding
    /// currency per unit of bond currency. The funding balance stays fixed.
    /// Settlement advances each forecast FX fixing to its FX value date.
    ///
    /// # Errors
    /// Rejects a domestic currency, nonpositive or nonfinite rate, or empty index.
    pub fn with_cross_currency(
        mut self,
        funding: Currency,
        rate: f64,
        index: Option<&str>,
        settlement: Option<crate::LagAdjustment>,
    ) -> Result<Self, FinancingError> {
        let asset = self.basket.currency();
        if funding == asset
            || !(rate.is_finite() && rate > 0.0)
            || index.is_some_and(|s| s.trim().is_empty())
        {
            return Err(FinancingError::InvalidTrsFunding(
                "foreign funding requires a different funding_currency, a finite positive fx_rate and a nonempty FX index",
            ));
        }
        let pair = crate::market::source::conventional_pair(asset, funding);
        let key = format!("FX-{}{}", pair.base, pair.quote);
        let index = index.unwrap_or(&key);
        if index != key && index != format!("FX-{}{}", pair.quote, pair.base) {
            return Err(FinancingError::InvalidTrsFunding(
                "fx_index must name the bond and funding currencies as FX-AAABBB",
            ));
        }
        self.cross_currency = Some(TrsFx {
            funding,
            rate,
            settlement,
            bond_curve: CollateralSpec::Currency(asset),
            index: crate::marketdata::fixings::FixingSource::Single(index.to_owned()),
        });
        self.funding_collateral = CollateralSpec::Currency(funding);
        self.repo_keys.truncate(self.basket.constituents.len());
        self.repo_keys.push(funding.code().to_owned());
        Ok(self)
    }

    /// Currency in which both legs settle.
    #[must_use]
    pub fn funding_currency(&self) -> Currency {
        self.cross_currency
            .as_ref()
            .map_or_else(|| self.basket.currency(), |fx| fx.funding)
    }

    /// Contractual opening FX in funding currency per unit of bond currency.
    #[must_use]
    pub fn opening_fx(&self) -> f64 {
        self.cross_currency.as_ref().map_or(1.0, |fx| fx.rate)
    }

    /// Sets the discount key for the funding currency.
    ///
    /// # Errors
    /// Refuses a currency different from the settlement currency.
    pub fn with_funding_collateral(
        mut self,
        collateral: CollateralSpec,
    ) -> Result<Self, FinancingError> {
        if let CollateralSpec::Currency(funding) = collateral
            && funding != self.funding_currency()
        {
            return Err(FinancingError::MixedCurrencies {
                bond: self.funding_currency(),
                funding,
            });
        }
        self.funding_collateral = collateral;
        Ok(self)
    }

    /// Pays the total return and receives funding.
    #[must_use]
    pub fn paying_total_return(mut self) -> Self {
        self.pay_total_return = true;
        self
    }

    /// Accumulate coupons to the next reset or to final settlement.
    #[must_use]
    pub fn reinvesting_coupons(mut self, horizon: ReinvestmentHorizon) -> Self {
        self.pay_coupons_immediately = false;
        self.coupon_treatment = TrsCouponTreatment::Reinvested;
        self.coupon_payment_lag = None;
        self.reinvestment_horizon = horizon;
        self
    }

    /// Choose the funding mark independently of the return leg.
    #[must_use]
    pub fn with_funding_valuation(mut self, mode: FundingValuation) -> Self {
        self.funding_valuation = mode;
        self.funding_valuation_explicit = true;
        self
    }

    /// Passes bond cashflows through at their own dates.
    #[must_use]
    pub fn paying_coupons_immediately(mut self) -> Self {
        self.coupon_treatment = TrsCouponTreatment::Paid;
        self.pay_coupons_immediately = true;
        self
    }

    /// `+1` for the receiver of the total return, `−1` for the payer.
    #[must_use]
    pub fn sign(&self) -> f64 {
        if self.pay_total_return { -1.0 } else { 1.0 }
    }

    /// Choose a financing structure. A haircut is a decimal fraction.
    ///
    /// # Errors
    /// Refuses conflicting funding terms or an invalid haircut.
    pub fn with_trs_funding(
        mut self,
        funding: TrsFunding,
        haircut: Option<f64>,
    ) -> Result<Self, FinancingError> {
        use FinancingError::InvalidTrsFunding;
        if !(self.notional.is_finite()
            && self.notional > 0.0
            && self.initial_dirty_value().is_finite()
            && self.initial_dirty_value() > 0.0)
        {
            return Err(InvalidTrsFunding(
                "bond TRS notional and dirty value must be finite and positive",
            ));
        }
        if funding == TrsFunding::FullyFunded {
            if !self.reset_price_indices.is_empty()
                || haircut.is_some()
                || self.funding_notional.is_some()
                || self.funding_index.is_some()
                || self.funding_margin != 0.0
                || self.funding_valuation_explicit
            {
                return Err(InvalidTrsFunding(
                    "fully_funded has no haircut or financing leg",
                ));
            }
            self.coupon_treatment = TrsCouponTreatment::Paid;
        }
        if let Some(h) = haircut {
            if !(0.0..1.0).contains(&h) {
                return Err(InvalidTrsFunding("haircut must be a decimal in [0, 1)"));
            }
            if self.funding_notional.is_some() {
                return Err(InvalidTrsFunding(
                    "haircut and funding_notional are mutually exclusive",
                ));
            }
        }
        self.trs_funding = funding;
        self.haircut = haircut.unwrap_or(0.0);
        Ok(self)
    }

    /// Record independent collateral without changing pricing or cash flows.
    ///
    /// # Errors
    /// The fraction of contractual funding must be in [0, 1].
    pub fn with_independent_amount(mut self, fraction: f64) -> Result<Self, FinancingError> {
        if !(0.0..=1.0).contains(&fraction) {
            return Err(FinancingError::InvalidTrsFunding(
                "independent_amount must be a decimal in [0, 1]",
            ));
        }
        self.independent_amount = fraction;
        Ok(self)
    }

    /// Cash collateral received by the funding provider at inception.
    #[must_use]
    pub fn collateral_received(&self) -> f64 {
        self.funding_amount() * self.independent_amount
    }

    /// Opening cash outlay of the funding provider after collateral.
    #[must_use]
    pub fn cash_out(&self) -> f64 {
        self.funding_amount() - self.collateral_received()
    }

    /// Initial cash out plus the signed MTM change since inception in funding currency.
    ///
    /// # Errors
    /// Rejects non-finite changes or exposure.
    pub fn exposure(&self, mtm_move: f64) -> Result<f64, FinancingError> {
        let exposure = self.cash_out() + mtm_move;
        if !exposure.is_finite() {
            return Err(FinancingError::InvalidTrsFunding(
                "mtm_move and resulting exposure must be finite",
            ));
        }
        Ok(exposure)
    }

    /// Whether the receiver buys the underlying outright.
    #[must_use]
    pub fn fully_funded(&self) -> bool {
        self.trs_funding == TrsFunding::FullyFunded
    }

    /// Cash paid at inception by the receiver.
    #[must_use]
    pub fn upfront_amount(&self) -> f64 {
        if self.fully_funded() {
            self.initial_dirty_value()
        } else if self.haircut == 0.0 {
            0.0
        } else {
            self.haircut * self.initial_dirty_value()
        }
    }

    /// Full purchase value or the partial trade's financed amount.
    #[must_use]
    pub fn funding_amount(&self) -> f64 {
        if self.fully_funded() {
            self.initial_dirty_value()
        } else {
            self.funded_notional()
        }
    }

    /// Opening dirty value translated at contractual FX into funding currency.
    #[must_use]
    pub fn initial_dirty_value(&self) -> f64 {
        self.initial_asset_value() * self.opening_fx()
    }

    /// Opening asset value in bond currency from contractual clean prices and accrued
    /// interest per original 100 face at each constituent's settlement.
    #[must_use]
    pub fn initial_asset_value(&self) -> f64 {
        let start = self.reset_schedule[0];
        let price: f64 = self
            .basket
            .constituents
            .iter()
            .map(|c| {
                let settlement = c.bond.settlement_date(start);
                c.weight * (c.initial_price + c.bond.accrued(settlement))
            })
            .sum();
        self.notional * price / 100.0
    }

    /// Interest-bearing financing balance. A fully funded trade has none.
    #[must_use]
    pub fn funded_notional(&self) -> f64 {
        if self.fully_funded() {
            return 0.0;
        }
        self.funding_notional
            .unwrap_or_else(|| self.initial_dirty_value() * (1.0 - self.haircut))
    }
}
