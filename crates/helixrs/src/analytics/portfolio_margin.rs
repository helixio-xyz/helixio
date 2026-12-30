//! Portfolio margin: the worst loss of options, perpetuals and collateral
//! under a grid of joint spot and volatility shocks.
//!
//! The rules come from the caller, who holds the venue's settings in force on
//! the date. Nothing here names a venue.
//!
//! # Venue rules
//!
//! [`portfolio_margin`] nets each underlying's positions within its own
//! [`MarginBucket`]. Its worst loss is the lowest of three figures:
//!
//! - the grid of [`MarginScenario`]s, each with its own dampening;
//! - the skew loss, where each expiry's smile tilts, widens or narrows and
//!   each expiry takes its own worst;
//! - the forward loss, where each expiry's forward moves either way.
//!
//! Losses are summed over buckets, so a gain in one never offsets another.
//! Charges on collateral, perpetuals and net short options are added.
//!
//! Margin is net: mark-to-market value less the requirement, so it is positive
//! while the account is covered.
//!
//! # Initial margin only
//!
//! Low confidence in a price feed and a cash asset below its peg add to initial
//! margin alone. No confidence is read in the maintenance figure.
//!
//! # Supplementary stresses
//!
//! [`stress_margin_account`] and [`closeout_cost`] are the caller's own view of
//! correlation and liquidity. They read no margin rules, and the margin does not
//! include them.

use std::fmt;

use jiff::Timestamp;

use crate::core::vocabulary::impl_vocabulary;
use crate::instruments::listed_option::{ListedOption, ListedOptionError};
use crate::instruments::perpetual::LinearPerpetual;
use crate::market::frame::{Column, Records};

const DAYS_PER_YEAR: f64 = 365.0;
/// The tenor at which a volatility shock has its stated size.
const VOL_SHOCK_DAYS: f64 = 30.0;

/// A rate or factor that differs between initial and maintenance margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarginRate {
    /// For initial margin.
    pub initial: f64,
    /// For maintenance margin.
    pub maintenance: f64,
}

/// Which way a [`MarginScenario`] moves volatility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarginVolShock {
    /// Up, by an amount that depends on the expiry.
    Up,
    /// Unchanged.
    Static,
    /// Down, by an amount that depends on the expiry.
    Down,
}

impl_vocabulary! {
    MarginVolShock, "margin volatility shock";
    Up     => "up";
    Static => "static", ["unchanged"];
    Down   => "down";
}

/// One joint shock of spot and volatility.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarginScenario {
    /// The relative move of spot and every forward, such as `-0.14`.
    pub spot_shock: f64,
    /// The move of volatility.
    pub vol_shock: MarginVolShock,
    /// What the P&L is multiplied by. One charges it in full.
    pub dampening: f64,
}

impl MarginScenario {
    /// A grid of `steps` spot moves of `spot_step` each way, from the highest
    /// down, undampened. Volatility goes up, stays and goes down at every spot
    /// but the two outermost, where it only goes up.
    #[must_use]
    pub fn grid(spot_step: f64, steps: u32) -> Vec<Self> {
        let edge = i64::from(steps);
        let mut scenarios = Vec::new();
        for step in (-edge..=edge).rev() {
            let shocks: &[_] = if step.abs() == edge && edge > 0 {
                &[MarginVolShock::Up]
            } else {
                &[
                    MarginVolShock::Up,
                    MarginVolShock::Static,
                    MarginVolShock::Down,
                ]
            };
            #[allow(clippy::cast_precision_loss)]
            let spot_shock = spot_step * step as f64;
            scenarios.extend(shocks.iter().map(|&vol_shock| Self {
                spot_shock,
                vol_shock,
                dampening: 1.0,
            }));
        }
        scenarios
    }
}

/// How far volatility moves in an up or down scenario, by expiry.
///
/// Volatility is multiplied by `1 + up × m` or `1 − down × m`, with `m` the
/// ratio of 30 days to the days left, raised to a power. The result is held at
/// or above a floor of its own in each direction, and a floor of zero is none.
/// With a floor on down shocks, one of a volatility already below it raises
/// the volatility, which can hide the loss on a long option.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolShockRules {
    /// The relative move up at 30 days.
    pub up: f64,
    /// The relative move down at 30 days.
    pub down: f64,
    /// The power at 30 days or less.
    pub short_term_power: f64,
    /// The power beyond 30 days.
    pub long_term_power: f64,
    /// The fewest days left the ratio is taken at.
    pub min_days: f64,
    /// The lowest volatility after an up shock.
    pub min_vol_up: f64,
    /// The lowest volatility after a down shock.
    pub min_vol_down: f64,
}

/// How far a smile tilts, widens or narrows.
///
/// A strike's volatility is multiplied by one plus or minus a move that is
/// linear in `ln(strike / forward)` up to a cap, or in its size when the smile
/// widens or narrows. With `t` the years left, the cap is `cap + slope × √t` and
/// is reached at `max(min_width, width_scale × √t × (width_vol + width_vol_slope × √t))`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkewRules {
    /// The cap on a tilt at no time left.
    pub linear_cap: f64,
    /// The change in that cap per root year.
    pub linear_cap_slope: f64,
    /// The cap on a widening or narrowing at no time left.
    pub abs_cap: f64,
    /// The change in that cap per root year.
    pub abs_cap_slope: f64,
    /// The least log-moneyness at which a cap is reached.
    pub min_width: f64,
    /// Standard deviations at which a cap is reached.
    pub width_scale: f64,
    /// The volatility those standard deviations are measured with.
    pub width_vol: f64,
    /// The change in that volatility per root year.
    pub width_vol_slope: f64,
    /// What the loss is multiplied by. Zero switches it off.
    pub dampening: f64,
}

/// How far each expiry's forward moves against the account, and at what weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ForwardRules {
    /// The relative move up.
    pub up: f64,
    /// The relative move down, a negative number.
    pub down: f64,
    /// The weight at no time left.
    pub add_factor: f64,
    /// The weight added per year left.
    pub mult_factor: f64,
}

/// How a shocked expiry's net value is marked down when positive and up when
/// negative.
///
/// With `r` the rate in the option's discount factor, no lower than zero, and
/// `t` the years left, a positive value is multiplied by
/// `long_factor × exp(−(r × long_rate_factor + long_rate) × t)`. A negative one
/// is multiplied by `short_factor × exp((r × short_rate_factor + short_rate) × t)`,
/// or by `exp(r × t)` where that is lower.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionDiscountRules {
    /// The flat factor on a positive value.
    pub long_factor: f64,
    /// What the rate is multiplied by for a positive value.
    pub long_rate_factor: f64,
    /// The rate added for a positive value.
    pub long_rate: f64,
    /// The flat factor on a negative value.
    pub short_factor: f64,
    /// What the rate is multiplied by for a negative value.
    pub short_rate_factor: f64,
    /// The rate added for a negative value.
    pub short_rate: f64,
}

/// The margin rules of one underlying.
#[derive(Clone, Debug, PartialEq)]
pub struct UnderlyingMarginRules {
    /// The joint shocks, regular and tail alike.
    pub scenarios: Vec<MarginScenario>,
    /// The size of a volatility shock.
    pub vol_shock: VolShockRules,
    /// The skew shocks.
    pub skew: SkewRules,
    /// The forward shocks.
    pub forward: ForwardRules,
    /// The factors on a shocked expiry's value.
    pub discount: OptionDiscountRules,
    /// What the worst loss is multiplied by.
    pub loss_factor: MarginRate,
    /// The charge on a perpetual's size, as a decimal of spot. Each
    /// [`MarginPerpetual`] is charged on its own, so a long and a short line of
    /// one contract are both charged. Give one line per contract to net them.
    pub perpetual_rate: MarginRate,
    /// The charge on each strike's net short size, as a decimal of spot. Calls
    /// and puts at one strike and expiry net.
    pub short_option_rate: MarginRate,
}

/// The rules on feeds and the cash asset. They add to initial margin only.
///
/// [`standard_margin`](super::standard_margin::standard_margin) reads them too,
/// with two differences: a feed exactly at the threshold is charged for, and the
/// peg charge is on size at spot, not on a loss.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AccountMarginRules {
    /// The confidence below which a feed is charged for.
    pub confidence_threshold: f64,
    /// The charge, as a decimal of spot, on a size read from a feed of no
    /// confidence. It falls in proportion as confidence rises.
    pub confidence_scale: f64,
    /// The cash price below which the loss factor rises.
    pub peg_threshold: f64,
    /// The rise per unit the cash price is below that.
    pub peg_factor: f64,
}

/// An option held in a [`MarginBucket`], and its market.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginOption {
    /// The caller's name for it.
    pub label: String,
    /// The contract.
    pub contract: ListedOption,
    /// Signed contracts, positive for long.
    pub quantity: f64,
    /// The forward for its expiry. Options of one expiry share it.
    pub forward: f64,
    /// The lognormal volatility at its strike.
    pub vol: f64,
    /// The discount factor to its payment. Options of one expiry share it.
    pub discount: f64,
    /// The lower confidence, zero to one, of its forward and volatility feeds.
    pub confidence: f64,
}

/// A perpetual held in a [`MarginBucket`].
#[derive(Clone, Debug, PartialEq)]
pub struct MarginPerpetual {
    /// The caller's name for it.
    pub label: String,
    /// The contract.
    pub contract: LinearPerpetual,
    /// Signed contracts, positive for long.
    pub quantity: f64,
    /// The mark price.
    pub price: f64,
    /// P&L and funding not yet paid into cash, positive when owed to the
    /// account.
    pub unsettled: f64,
}

/// An asset held or borrowed as collateral, other than the cash asset.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginCollateral {
    /// The asset.
    pub asset: String,
    /// Units held, negative when borrowed.
    pub quantity: f64,
    /// The price of one unit.
    pub price: f64,
    /// The confidence, zero to one, of its price feed.
    pub confidence: f64,
    /// The part of the value not credited when held, or added to the
    /// requirement when borrowed.
    pub haircut: MarginRate,
}

/// The positions on one underlying, which offset one another.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginBucket {
    /// The underlying every contract in it names.
    pub underlying: String,
    /// The spot price.
    pub spot: f64,
    /// The confidence, zero to one, of the spot feed.
    pub spot_confidence: f64,
    /// The confidence, zero to one, of the perpetual feed. It is read for
    /// options too.
    pub perpetual_confidence: f64,
    /// The options held.
    pub options: Vec<MarginOption>,
    /// The perpetuals held.
    pub perpetuals: Vec<MarginPerpetual>,
    /// Collateral that tracks the underlying and is shocked with it.
    pub collateral: Vec<MarginCollateral>,
    /// The rules that apply.
    pub rules: UnderlyingMarginRules,
}

/// Everything margined together.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginAccount {
    /// The cash asset, which every contract is quoted in.
    pub settlement: String,
    /// The cash balance, negative when borrowed.
    pub cash: f64,
    /// The price of the cash asset, one at its peg.
    pub cash_price: f64,
    /// One bucket per underlying.
    pub buckets: Vec<MarginBucket>,
    /// Collateral that offsets no position. It takes its haircut and no shock.
    pub collateral: Vec<MarginCollateral>,
    /// The rules that apply to the whole account.
    pub rules: AccountMarginRules,
}

/// Which shock gave a bucket's worst loss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LossSource {
    /// The scenario at this place in the rules, counted from zero.
    Scenario(usize),
    /// Each expiry's worst skew shock.
    Skew,
    /// Each expiry's worst forward shock.
    Forward,
}

/// One position's part in a bucket's worst loss.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionMargin {
    /// The caller's name, or the collateral's asset.
    pub label: String,
    /// Its mark-to-market value.
    pub value: f64,
    /// Its P&L in the shock that gave the bucket's worst loss. These sum to
    /// [`BucketMargin::worst_loss`].
    pub worst_pnl: f64,
    /// Its worst loss were it held alone, zero or negative.
    pub standalone_loss: f64,
}

/// The worst loss of one bucket, before any loss factor.
#[derive(Clone, Debug, PartialEq)]
pub struct BucketMargin {
    /// The underlying.
    pub underlying: String,
    /// The worst loss, zero or negative.
    pub worst_loss: f64,
    /// What gave it.
    pub source: LossSource,
    /// Every scenario with its P&L after dampening.
    pub scenarios: Vec<(MarginScenario, f64)>,
    /// The skew loss, zero or negative.
    pub skew_loss: f64,
    /// The forward loss, zero or negative.
    pub forward_loss: f64,
    /// The options, perpetuals and collateral, in that order.
    pub positions: Vec<PositionMargin>,
}

impl BucketMargin {
    /// The loss that netting removes: the bucket's worst loss less the worst
    /// losses of its positions held alone. Zero where nothing offsets.
    #[must_use]
    pub fn hedge_offset(&self) -> f64 {
        self.worst_loss - self.standalone_total()
    }

    /// How far the standalone losses sit in few positions: the sum of their
    /// squared shares. One is a single position, `1/n` is `n` equal ones, and
    /// zero is no loss at all.
    #[must_use]
    pub fn concentration(&self) -> f64 {
        self.positions
            .iter()
            .map(|p| self.share(p).powi(2))
            .sum::<f64>()
    }

    fn standalone_total(&self) -> f64 {
        self.positions.iter().map(|p| p.standalone_loss).sum()
    }

    fn share(&self, position: &PositionMargin) -> f64 {
        let total = self.standalone_total();
        if total == 0.0 {
            0.0
        } else {
            position.standalone_loss / total
        }
    }
}

/// One addend of the two margin figures.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginContribution {
    /// The bucket's underlying, or `None` for the whole account.
    pub underlying: Option<String>,
    /// What it is.
    pub item: &'static str,
    /// What it adds to initial margin.
    pub initial: f64,
    /// What it adds to maintenance margin.
    pub maintenance: f64,
}

/// The margin of an account at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct PortfolioMargin {
    /// The asset every amount is in.
    pub settlement: String,
    /// The value of the account before any requirement.
    pub mark_to_market: f64,
    /// Mark-to-market value less the initial requirement.
    pub initial_margin: f64,
    /// Mark-to-market value less the maintenance requirement.
    pub maintenance_margin: f64,
    /// The worst loss of each bucket.
    pub buckets: Vec<BucketMargin>,
    /// The addends, which sum to the two margin figures.
    pub contributions: Vec<MarginContribution>,
}

/// A joint move of one underlying, for [`stress_margin_account`].
#[derive(Clone, Debug, PartialEq)]
pub struct UnderlyingStress {
    /// The bucket's underlying, and any collateral asset of the same name.
    pub underlying: String,
    /// The relative move of spot, forwards, perpetuals and collateral.
    pub spot_shock: f64,
    /// The relative move of every volatility.
    pub vol_shock: f64,
    /// A further relative move of perpetual prices, which breaks their hedge.
    pub perpetual_basis: f64,
    /// A further relative move of collateral prices, which breaks their hedge.
    pub collateral_basis: f64,
}

/// What it is assumed to cost to trade out of one underlying, for
/// [`closeout_cost`].
#[derive(Clone, Debug, PartialEq)]
pub struct CloseoutAssumption {
    /// The bucket's underlying.
    pub underlying: String,
    /// The cost of trading a perpetual or collateral, as a decimal of price.
    pub price_spread: f64,
    /// The cost of trading an option, in volatility, as a decimal.
    pub vol_spread: f64,
    /// The units of the underlying one perpetual or collateral position trades
    /// at that cost. A larger one costs in proportion to its size over this.
    pub linear_depth: f64,
    /// The same for one option position.
    pub option_depth: f64,
}

/// One position's P&L in a supplementary stress.
#[derive(Clone, Debug, PartialEq)]
pub struct StressedPosition {
    /// The bucket's underlying, or `None` for collateral outside a bucket.
    pub underlying: Option<String>,
    /// The caller's name, or the collateral's asset.
    pub label: String,
    /// The P&L.
    pub pnl: f64,
}

/// The outcome of a supplementary stress. It is not margin.
#[derive(Clone, Debug, PartialEq)]
pub struct MarginStress {
    /// The asset every amount is in.
    pub settlement: String,
    /// The value of the account before the stress.
    pub mark_to_market: f64,
    /// Each position the stress reads.
    pub positions: Vec<StressedPosition>,
}

/// An account that could not be margined or stressed.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PortfolioMarginError {
    /// A number that is not finite, or outside what it may be.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// A bucket's rules hold no scenario.
    NoScenarios {
        /// The bucket.
        underlying: String,
    },
    /// Two buckets or stresses carry one underlying.
    DuplicateUnderlying {
        /// The underlying repeated.
        underlying: String,
    },
    /// A contract is on another underlying than its bucket.
    WrongUnderlying {
        /// The position.
        label: String,
        /// The bucket.
        underlying: String,
    },
    /// A contract is not quoted in the account's cash asset.
    WrongSettlement {
        /// The position.
        label: String,
        /// The cash asset.
        settlement: String,
    },
    /// Two options of one expiry carry different forwards or discount factors.
    ExpiryMismatch {
        /// The second option.
        label: String,
        /// The expiry.
        expiry: Timestamp,
    },
    /// An option has expired.
    Expired {
        /// The option.
        label: String,
        /// Why it has no value.
        cause: ListedOptionError,
    },
    /// No manager, or more than one, has the account's manager id.
    UnknownManager {
        /// The id.
        manager: String,
    },
    /// The account's manager has no standard margin rules.
    NotStandard {
        /// The manager.
        manager: String,
    },
    /// The account's manager does not list a market, or a kind of contract on
    /// it, or lend an asset the account has borrowed.
    NotListed {
        /// The underlying, position or asset.
        name: String,
        /// The manager.
        manager: String,
    },
    /// Two lines of one option carry different volatilities or confidences.
    OptionMismatch {
        /// The second line.
        label: String,
    },
    /// More orders on the options of one expiry than can be searched.
    TooManyOrders {
        /// The expiry.
        expiry: Timestamp,
        /// The most that can be.
        limit: usize,
    },
    /// A close names no position of its underlying, or more than one.
    UnknownPosition {
        /// The name given.
        label: String,
        /// The underlying.
        underlying: String,
    },
    /// An underlying is closed out with no slippage stated for it.
    NoCloseoutAssumption {
        /// The underlying.
        underlying: String,
    },
    /// A stress names an underlying the account does not hold.
    UnknownUnderlying {
        /// The underlying named.
        underlying: String,
    },
    /// Nothing of its kind has taken effect by the time asked for.
    NotInForce {
        /// What was looked for.
        what: String,
        /// The time.
        at: Timestamp,
    },
    /// Two of a kind take effect at one time.
    SameEffective {
        /// What is given twice.
        what: String,
        /// When both take effect.
        effective: Timestamp,
    },
    /// A manager has neither standard nor portfolio rules, or more than one set.
    ManagerRules {
        /// The manager.
        manager: String,
    },
    /// An open order under a manager that margins by portfolio.
    OrdersNotReserved {
        /// The manager.
        manager: String,
        /// The market of the order.
        underlying: String,
    },
    /// Collateral tracks an underlying the account has no market for.
    NoMarket {
        /// The collateral.
        asset: String,
        /// The underlying it tracks.
        underlying: String,
    },
    /// Two margins that are not of the same thing.
    NotComparable {
        /// What differs.
        what: &'static str,
        /// Of the first.
        base: String,
        /// Of the second.
        other: String,
    },
    /// Two figures of a snapshot that cover the same position.
    OverlappingFigures {
        /// The item.
        item: String,
    },
}

impl fmt::Display for PortfolioMarginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNumber { input, value } => write!(f, "{input} is not valid, got {value}"),
            Self::NoScenarios { underlying } => {
                write!(f, "the rules for {underlying} hold no scenario")
            }
            Self::DuplicateUnderlying { underlying } => {
                write!(f, "{underlying} is given twice")
            }
            Self::WrongUnderlying { label, underlying } => {
                write!(f, "{label} is not on {underlying}, its bucket's underlying")
            }
            Self::WrongSettlement { label, settlement } => {
                write!(f, "{label} is not quoted in {settlement}, the cash asset")
            }
            Self::ExpiryMismatch { label, expiry } => write!(
                f,
                "{label} has another forward or discount than an option of the same expiry, \
                 {expiry}"
            ),
            Self::Expired { label, cause } => write!(f, "{label}: {cause}"),
            Self::UnknownManager { manager } => {
                write!(f, "no single risk universe has manager {manager}")
            }
            Self::NotStandard { manager } => {
                write!(f, "manager {manager} has no standard margin rules")
            }
            Self::NotListed { name, manager } => {
                write!(f, "manager {manager} does not list {name}")
            }
            Self::OptionMismatch { label } => write!(
                f,
                "{label} has another volatility or confidence than a line of the same option"
            ),
            Self::TooManyOrders { expiry, limit } => write!(
                f,
                "more than {limit} open orders on options expiring {expiry}"
            ),
            Self::UnknownPosition { label, underlying } => write!(
                f,
                "{label} is not the name of exactly one option or perpetual on {underlying}"
            ),
            Self::NoCloseoutAssumption { underlying } => {
                write!(f, "no closeout assumption is given for {underlying}")
            }
            Self::UnknownUnderlying { underlying } => {
                write!(f, "the account holds nothing on {underlying}")
            }
            Self::NotInForce { what, at } => write!(f, "no {what} is in force at {at}"),
            Self::SameEffective { what, effective } => {
                write!(f, "more than one {what} takes effect at {effective}")
            }
            Self::ManagerRules { manager } => write!(
                f,
                "manager {manager} needs either standard or portfolio margin rules, once"
            ),
            Self::OrdersNotReserved {
                manager,
                underlying,
            } => write!(
                f,
                "manager {manager} margins by portfolio, which reserves nothing for the open \
                 orders on {underlying}: leave them out"
            ),
            Self::NoMarket { asset, underlying } => write!(
                f,
                "{asset} is margined with {underlying}: add a market for {underlying}, which can \
                 be empty"
            ),
            Self::NotComparable { what, base, other } => {
                write!(f, "{what} is {base} on one side and {other} on the other")
            }
            Self::OverlappingFigures { item } => {
                write!(f, "two snapshot figures cover the same {item}")
            }
        }
    }
}

impl std::error::Error for PortfolioMarginError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Expired { cause, .. } => Some(cause),
            _ => None,
        }
    }
}

pub(super) type Outcome<T> = Result<T, PortfolioMarginError>;

pub(super) fn number(input: &'static str, value: f64, valid: bool) -> Outcome<()> {
    if value.is_finite() && valid {
        Ok(())
    } else {
        Err(PortfolioMarginError::InvalidNumber { input, value })
    }
}

pub(super) fn not_negative(input: &'static str, value: f64) -> Outcome<()> {
    number(input, value, value >= 0.0)
}

pub(super) fn positive(input: &'static str, value: f64) -> Outcome<()> {
    number(input, value, value > 0.0)
}

pub(super) fn confidence(input: &'static str, value: f64) -> Outcome<()> {
    number(input, value, (0.0..=1.0).contains(&value))
}

pub(super) fn rate(input: &'static str, rate: MarginRate) -> Outcome<()> {
    not_negative(input, rate.initial)?;
    not_negative(input, rate.maintenance)
}

impl UnderlyingMarginRules {
    fn check(&self, underlying: &str) -> Outcome<()> {
        if self.scenarios.is_empty() {
            return Err(PortfolioMarginError::NoScenarios {
                underlying: underlying.to_owned(),
            });
        }
        for s in &self.scenarios {
            number("spot_shock", s.spot_shock, s.spot_shock > -1.0)?;
            not_negative("dampening", s.dampening)?;
        }
        let v = &self.vol_shock;
        not_negative("vol shock up", v.up)?;
        not_negative("vol shock down", v.down)?;
        not_negative("short_term_power", v.short_term_power)?;
        not_negative("long_term_power", v.long_term_power)?;
        positive("min_days", v.min_days)?;
        not_negative("min_vol_up", v.min_vol_up)?;
        not_negative("min_vol_down", v.min_vol_down)?;
        let k = &self.skew;
        not_negative("linear_cap", k.linear_cap)?;
        number("linear_cap_slope", k.linear_cap_slope, true)?;
        not_negative("abs_cap", k.abs_cap)?;
        number("abs_cap_slope", k.abs_cap_slope, true)?;
        positive("min_width", k.min_width)?;
        not_negative("width_scale", k.width_scale)?;
        not_negative("width_vol", k.width_vol)?;
        number("width_vol_slope", k.width_vol_slope, true)?;
        not_negative("skew dampening", k.dampening)?;
        let w = &self.forward;
        not_negative("forward shock up", w.up)?;
        number("forward shock down", w.down, w.down > -1.0 && w.down <= 0.0)?;
        not_negative("add_factor", w.add_factor)?;
        not_negative("mult_factor", w.mult_factor)?;
        let d = &self.discount;
        not_negative("long_factor", d.long_factor)?;
        not_negative("long_rate_factor", d.long_rate_factor)?;
        not_negative("long_rate", d.long_rate)?;
        not_negative("short_factor", d.short_factor)?;
        not_negative("short_rate_factor", d.short_rate_factor)?;
        not_negative("short_rate", d.short_rate)?;
        rate("loss_factor", self.loss_factor)?;
        rate("perpetual_rate", self.perpetual_rate)?;
        rate("short_option_rate", self.short_option_rate)
    }
}

impl AccountMarginRules {
    pub(super) fn check(&self) -> Outcome<()> {
        confidence("confidence_threshold", self.confidence_threshold)?;
        not_negative("confidence_scale", self.confidence_scale)?;
        not_negative("peg_threshold", self.peg_threshold)?;
        not_negative("peg_factor", self.peg_factor)
    }

    /// The charge, zero or negative, on `notional` read from feeds whose
    /// lowest confidence is `confidence`. At the threshold there is none.
    fn oracle_charge(&self, confidence: f64, notional: f64) -> f64 {
        if confidence < self.confidence_threshold {
            -self.confidence_scale * (1.0 - confidence) * notional.abs()
        } else {
            0.0
        }
    }
}

impl MarginOption {
    /// Units of the underlying, positive for long.
    pub(super) fn size(&self) -> f64 {
        self.quantity * self.contract.terms().multiplier
    }

    pub(super) fn value(&self, forward: f64, vol: f64, years: f64) -> f64 {
        self.size() * self.discount * self.contract.undiscounted(forward, vol, years)
    }

    pub(super) fn check(
        &self,
        underlying: &str,
        settlement: &str,
        as_of: Timestamp,
    ) -> Outcome<()> {
        let terms = self.contract.terms();
        same_names(
            &self.label,
            (&terms.underlying, underlying),
            (&terms.quote, settlement),
        )?;
        number("option quantity", self.quantity, true)?;
        positive("forward", self.forward)?;
        not_negative("vol", self.vol)?;
        positive("discount", self.discount)?;
        confidence("option confidence", self.confidence)?;
        if self.contract.expiry_years(as_of) < 0.0 {
            return Err(PortfolioMarginError::Expired {
                label: self.label.clone(),
                cause: ListedOptionError::Expired {
                    expiry: terms.expiry,
                    at: as_of,
                },
            });
        }
        Ok(())
    }
}

impl MarginPerpetual {
    /// Units of the underlying, positive for long.
    pub(super) fn size(&self) -> f64 {
        self.quantity * self.contract.terms().multiplier
    }

    pub(super) fn check(&self, underlying: &str, settlement: &str) -> Outcome<()> {
        let terms = self.contract.terms();
        same_names(
            &self.label,
            (&terms.underlying, underlying),
            (&terms.settlement, settlement),
        )?;
        number("perpetual quantity", self.quantity, true)?;
        positive("perpetual price", self.price)?;
        number("unsettled", self.unsettled, true)
    }
}

impl MarginCollateral {
    fn value(&self) -> f64 {
        self.quantity * self.price
    }

    fn check(&self) -> Outcome<()> {
        number("collateral quantity", self.quantity, true)?;
        positive("collateral price", self.price)?;
        confidence("collateral confidence", self.confidence)?;
        rate("haircut", self.haircut)
    }
}

pub(super) fn same_names(
    label: &str,
    underlying: (&str, &str),
    settlement: (&str, &str),
) -> Outcome<()> {
    if underlying.0 != underlying.1 {
        return Err(PortfolioMarginError::WrongUnderlying {
            label: label.to_owned(),
            underlying: underlying.1.to_owned(),
        });
    }
    if settlement.0 != settlement.1 {
        return Err(PortfolioMarginError::WrongSettlement {
            label: label.to_owned(),
            settlement: settlement.1.to_owned(),
        });
    }
    Ok(())
}

impl MarginAccount {
    fn check(&self, as_of: Timestamp) -> Outcome<()> {
        self.rules.check()?;
        number("cash", self.cash, true)?;
        not_negative("cash_price", self.cash_price)?;
        for (i, bucket) in self.buckets.iter().enumerate() {
            if self.buckets[..i]
                .iter()
                .any(|b| b.underlying == bucket.underlying)
            {
                return Err(PortfolioMarginError::DuplicateUnderlying {
                    underlying: bucket.underlying.clone(),
                });
            }
            positive("spot", bucket.spot)?;
            confidence("spot_confidence", bucket.spot_confidence)?;
            confidence("perpetual_confidence", bucket.perpetual_confidence)?;
            bucket.rules.check(&bucket.underlying)?;
            for option in &bucket.options {
                option.check(&bucket.underlying, &self.settlement, as_of)?;
            }
            for perpetual in &bucket.perpetuals {
                perpetual.check(&bucket.underlying, &self.settlement)?;
            }
            for collateral in &bucket.collateral {
                collateral.check()?;
            }
        }
        for collateral in &self.collateral {
            collateral.check()?;
        }
        Ok(())
    }

    fn mark_to_market(&self, as_of: Timestamp) -> f64 {
        let held = |c: &[MarginCollateral]| c.iter().map(MarginCollateral::value).sum::<f64>();
        self.buckets
            .iter()
            .map(|b| {
                let options = b
                    .options
                    .iter()
                    .map(|o| o.value(o.forward, o.vol, o.contract.expiry_years(as_of)));
                options.sum::<f64>()
                    + b.perpetuals.iter().map(|p| p.unsettled).sum::<f64>()
                    + held(&b.collateral)
            })
            .sum::<f64>()
            + held(&self.collateral)
            + self.cash
    }
}

/// The options of one expiry, and what its rules make of the time left.
struct Expiry {
    at: Timestamp,
    forward: f64,
    discount: f64,
    years: f64,
    long_factor: f64,
    short_factor: f64,
}

/// One option's values before and after every shock.
struct Reprices {
    expiry: usize,
    base: f64,
    scenarios: Vec<f64>,
    /// Tilted each way, then widened and narrowed.
    skew: [f64; 4],
    forward: [f64; 2],
}

/// A bucket repriced once under every shock, from which any set of its
/// positions can be read.
struct Repriced<'a> {
    rules: &'a UnderlyingMarginRules,
    expiries: Vec<Expiry>,
    options: Vec<Reprices>,
    /// The value of each perpetual and then collateral that moves with spot.
    linear: Vec<f64>,
}

/// The P&L of each position under each shock that can be the worst.
struct Losses {
    scenarios: Vec<Vec<f64>>,
    skew: Vec<f64>,
    forward: Vec<f64>,
}

impl VolShockRules {
    fn shocked(&self, vol: f64, shock: MarginVolShock, years: f64) -> f64 {
        let days = years * DAYS_PER_YEAR;
        let power = if days <= VOL_SHOCK_DAYS {
            self.short_term_power
        } else {
            self.long_term_power
        };
        let scale = (VOL_SHOCK_DAYS / days.max(self.min_days)).powf(power);
        match shock {
            MarginVolShock::Static => vol,
            MarginVolShock::Up => (vol * (1.0 + self.up * scale)).max(self.min_vol_up),
            MarginVolShock::Down => {
                (vol * (1.0 - self.down * scale).max(0.0)).max(self.min_vol_down)
            }
        }
    }
}

impl SkewRules {
    /// The volatility of a strike when the smile tilts each way, widens and
    /// narrows.
    fn shocked(&self, vol: f64, log_moneyness: f64, years: f64) -> [f64; 4] {
        let root = years.sqrt();
        let width_vol = self.width_vol + self.width_vol_slope * root;
        let width = self.min_width.max(self.width_scale * root * width_vol);
        let reach = (log_moneyness / width).clamp(-1.0, 1.0);
        let tilt = (self.linear_cap + self.linear_cap_slope * root).max(0.0) * reach;
        let widen = (self.abs_cap + self.abs_cap_slope * root).max(0.0) * reach.abs();
        [tilt, -tilt, widen, -widen].map(|shift| vol * (1.0 + shift).max(0.0))
    }
}

impl Expiry {
    fn new(option: &MarginOption, rules: &OptionDiscountRules, as_of: Timestamp) -> Self {
        let years = option.contract.expiry_years(as_of);
        // A discount factor above one is a negative rate, taken as zero.
        let rate_time = (-option.discount.ln()).max(0.0);
        let long = rate_time * rules.long_rate_factor + rules.long_rate * years;
        let short = rate_time * rules.short_rate_factor + rules.short_rate * years;
        Self {
            at: option.contract.terms().expiry,
            forward: option.forward,
            discount: option.discount,
            years,
            long_factor: rules.long_factor * (-long).exp(),
            short_factor: (rules.short_factor * short.exp()).min(rate_time.exp()),
        }
    }

    fn factor(&self, net_value: f64) -> f64 {
        if net_value >= 0.0 {
            self.long_factor
        } else {
            self.short_factor
        }
    }
}

impl<'a> Repriced<'a> {
    fn new(bucket: &'a MarginBucket, as_of: Timestamp) -> Outcome<Self> {
        let rules = &bucket.rules;
        let mut expiries: Vec<Expiry> = Vec::new();
        let mut options = Vec::with_capacity(bucket.options.len());
        for option in &bucket.options {
            let at = option.contract.terms().expiry;
            let expiry = if let Some(i) = expiries.iter().position(|e| e.at == at) {
                #[allow(clippy::float_cmp)]
                if expiries[i].forward != option.forward || expiries[i].discount != option.discount
                {
                    return Err(PortfolioMarginError::ExpiryMismatch {
                        label: option.label.clone(),
                        expiry: at,
                    });
                }
                i
            } else {
                expiries.push(Expiry::new(option, &rules.discount, as_of));
                expiries.len() - 1
            };
            let years = expiries[expiry].years;
            let (forward, vol) = (option.forward, option.vol);
            let log_moneyness = (option.contract.terms().strike / forward).ln();
            options.push(Reprices {
                expiry,
                base: option.value(forward, vol, years),
                scenarios: rules
                    .scenarios
                    .iter()
                    .map(|s| {
                        let vol = rules.vol_shock.shocked(vol, s.vol_shock, years);
                        option.value(forward * (1.0 + s.spot_shock), vol, years)
                    })
                    .collect(),
                skew: rules
                    .skew
                    .shocked(vol, log_moneyness, years)
                    .map(|vol| option.value(forward, vol, years)),
                forward: [rules.forward.up, rules.forward.down]
                    .map(|shock| option.value(forward * (1.0 + shock), vol, years)),
            });
        }
        let linear = bucket
            .perpetuals
            .iter()
            .map(|p| p.size() * p.price)
            .chain(bucket.collateral.iter().map(MarginCollateral::value))
            .collect();
        Ok(Self {
            rules,
            expiries,
            options,
            linear,
        })
    }

    /// The P&L of each position under each shock, with only the positions
    /// `held` accepts in the account. The rest are zero.
    fn losses(&self, held: impl Fn(usize) -> bool) -> Losses {
        let positions = self.options.len() + self.linear.len();
        let by_expiry: Vec<Vec<usize>> = (0..self.expiries.len())
            .map(|e| {
                (0..self.options.len())
                    .filter(|&i| self.options[i].expiry == e && held(i))
                    .collect()
            })
            .collect();
        // Each option's P&L in one expiry under one shock, after the factor on
        // the expiry's net value.
        let expiry_pnl = |e: usize, shocked: &dyn Fn(&Reprices) -> f64| -> Vec<f64> {
            let net = by_expiry[e]
                .iter()
                .map(|&i| shocked(&self.options[i]))
                .sum();
            let factor = self.expiries[e].factor(net);
            by_expiry[e]
                .iter()
                .map(|&i| factor * shocked(&self.options[i]) - self.options[i].base)
                .collect()
        };
        let scenarios = self
            .rules
            .scenarios
            .iter()
            .enumerate()
            .map(|(s, scenario)| {
                let mut pnl = vec![0.0; positions];
                for (e, members) in by_expiry.iter().enumerate() {
                    for (&i, p) in members.iter().zip(expiry_pnl(e, &|o| o.scenarios[s])) {
                        pnl[i] = p * scenario.dampening;
                    }
                }
                for (j, value) in self.linear.iter().enumerate() {
                    let i = self.options.len() + j;
                    if held(i) {
                        pnl[i] = value * scenario.spot_shock * scenario.dampening;
                    }
                }
                pnl
            })
            .collect();
        let mut skew = vec![0.0; positions];
        let mut forward = vec![0.0; positions];
        for (e, members) in by_expiry.iter().enumerate() {
            let tilts = (0..4).map(|k| expiry_pnl(e, &|o| o.skew[k]));
            for (&i, p) in members.iter().zip(lowest_below_zero(tilts)) {
                skew[i] = p * self.rules.skew.dampening;
            }
            let rules = &self.rules.forward;
            let weight = rules.add_factor + rules.mult_factor * self.expiries[e].years;
            // The forward loss is on values without the factor of a scenario.
            let moves = (0..2).map(|k| {
                members
                    .iter()
                    .map(|&i| self.options[i].forward[k] - self.options[i].base)
                    .collect()
            });
            for (&i, p) in members.iter().zip(lowest_below_zero(moves)) {
                forward[i] = p * weight;
            }
        }
        Losses {
            scenarios,
            skew,
            forward,
        }
    }
}

/// The candidate with the lowest sum, or nothing where no sum is below zero.
fn lowest_below_zero(candidates: impl Iterator<Item = Vec<f64>>) -> Vec<f64> {
    let mut lowest = (0.0, Vec::new());
    for candidate in candidates {
        let sum: f64 = candidate.iter().sum();
        if sum < lowest.0 {
            lowest = (sum, candidate);
        }
    }
    lowest.1
}

impl Losses {
    /// The shock with the lowest total, that total and its P&L by position.
    fn worst(&self) -> (LossSource, f64, &[f64]) {
        let mut worst: (LossSource, f64, &[f64]) = (
            LossSource::Forward,
            self.forward.iter().sum(),
            &self.forward,
        );
        let scenarios = self
            .scenarios
            .iter()
            .enumerate()
            .map(|(i, pnl)| (LossSource::Scenario(i), pnl));
        for (source, pnl) in scenarios.chain([(LossSource::Skew, &self.skew)]) {
            let total = pnl.iter().sum();
            if total < worst.1 {
                worst = (source, total, pnl);
            }
        }
        worst
    }
}

fn bucket_margin(bucket: &MarginBucket, as_of: Timestamp) -> Outcome<BucketMargin> {
    let repriced = Repriced::new(bucket, as_of)?;
    let losses = repriced.losses(|_| true);
    let (source, worst_loss, worst_pnl) = losses.worst();
    let labels = bucket
        .options
        .iter()
        .map(|o| &o.label)
        .chain(bucket.perpetuals.iter().map(|p| &p.label))
        .chain(bucket.collateral.iter().map(|c| &c.asset));
    let values = repriced
        .options
        .iter()
        .map(|o| o.base)
        .chain(bucket.perpetuals.iter().map(|p| p.unsettled))
        .chain(bucket.collateral.iter().map(MarginCollateral::value));
    let positions = labels
        .zip(values)
        .enumerate()
        .map(|(i, (label, value))| PositionMargin {
            label: label.clone(),
            value,
            worst_pnl: worst_pnl[i],
            standalone_loss: repriced.losses(|held| held == i).worst().1,
        })
        .collect();
    Ok(BucketMargin {
        underlying: bucket.underlying.clone(),
        worst_loss,
        source,
        scenarios: bucket
            .rules
            .scenarios
            .iter()
            .zip(&losses.scenarios)
            .map(|(&scenario, pnl)| (scenario, pnl.iter().sum()))
            .collect(),
        skew_loss: losses.skew.iter().sum(),
        forward_loss: losses.forward.iter().sum(),
        positions,
    })
}

/// The net short size, zero or negative, summed over strikes and expiries.
fn net_shorts(options: &[MarginOption]) -> f64 {
    let mut strikes: Vec<(Timestamp, f64, f64)> = Vec::new();
    for option in options {
        let terms = option.contract.terms();
        #[allow(clippy::float_cmp)]
        let found = strikes
            .iter_mut()
            .find(|(expiry, strike, _)| *expiry == terms.expiry && *strike == terms.strike);
        match found {
            Some((_, _, size)) => *size += option.size(),
            None => strikes.push((terms.expiry, terms.strike, option.size())),
        }
    }
    strikes.iter().map(|(_, _, size)| size.min(0.0)).sum()
}

fn haircuts(collateral: &[MarginCollateral]) -> (f64, f64) {
    collateral.iter().fold((0.0, 0.0), |(i, m), c| {
        let value = c.value().abs();
        (
            i - value * c.haircut.initial,
            m - value * c.haircut.maintenance,
        )
    })
}

/// The margin of `account` at `as_of`, from which every option's time left
/// runs.
///
/// # Errors
///
/// [`PortfolioMarginError`] for a number outside its range, a contract in the
/// wrong bucket or cash asset, options of one expiry that disagree on its
/// forward or discount, or an option that has expired.
pub fn portfolio_margin(account: &MarginAccount, as_of: Timestamp) -> Outcome<PortfolioMargin> {
    account.check(as_of)?;
    let mark_to_market = account.mark_to_market(as_of);
    let mut contributions = Vec::new();
    let mut add = |underlying: Option<&str>, item, initial: f64, maintenance: f64| {
        contributions.push(MarginContribution {
            underlying: underlying.map(str::to_owned),
            item,
            // Adding zero turns a negative zero into zero.
            initial: initial + 0.0,
            maintenance: maintenance + 0.0,
        });
    };
    add(None, "mark_to_market", mark_to_market, mark_to_market);
    let rules = &account.rules;
    let depeg = (rules.peg_threshold - account.cash_price).max(0.0) * rules.peg_factor;
    let mut buckets = Vec::with_capacity(account.buckets.len());
    for bucket in &account.buckets {
        let margin = bucket_margin(bucket, as_of)?;
        let name = Some(bucket.underlying.as_str());
        let own = &bucket.rules;
        let loss = margin.worst_loss;
        add(
            name,
            "worst_loss",
            loss * own.loss_factor.initial,
            loss * own.loss_factor.maintenance,
        );
        let (initial, maintenance) = haircuts(&bucket.collateral);
        add(name, "collateral", initial, maintenance);
        let perpetuals: f64 = bucket.perpetuals.iter().map(|p| p.size().abs()).sum();
        let charged = -perpetuals * bucket.spot;
        add(
            name,
            "perpetuals",
            charged * own.perpetual_rate.initial,
            charged * own.perpetual_rate.maintenance,
        );
        let charged = net_shorts(&bucket.options) * bucket.spot;
        add(
            name,
            "short_options",
            charged * own.short_option_rate.initial,
            charged * own.short_option_rate.maintenance,
        );
        add(name, "depeg", loss * depeg, 0.0);
        add(name, "low_confidence", low_confidence(bucket, rules), 0.0);
        buckets.push(margin);
    }
    let (initial, maintenance) = haircuts(&account.collateral);
    add(None, "collateral", initial, maintenance);
    let charge = account
        .collateral
        .iter()
        .map(|c| rules.oracle_charge(c.confidence, c.value()))
        .sum();
    add(None, "low_confidence", charge, 0.0);
    Ok(PortfolioMargin {
        settlement: account.settlement.clone(),
        mark_to_market,
        initial_margin: contributions.iter().map(|c| c.initial).sum(),
        maintenance_margin: contributions.iter().map(|c| c.maintenance).sum(),
        buckets,
        contributions,
    })
}

/// A bucket's charge for low confidence, on gross sizes, long and short.
fn low_confidence(bucket: &MarginBucket, rules: &AccountMarginRules) -> f64 {
    let perpetual_feeds = bucket.spot_confidence.min(bucket.perpetual_confidence);
    let options = bucket
        .options
        .iter()
        .map(|o| rules.oracle_charge(o.confidence.min(perpetual_feeds), o.size() * bucket.spot));
    let perpetuals = bucket
        .perpetuals
        .iter()
        .map(|p| rules.oracle_charge(perpetual_feeds, p.size() * bucket.spot));
    let collateral = bucket
        .collateral
        .iter()
        .map(|c| rules.oracle_charge(c.confidence.min(bucket.spot_confidence), c.value()));
    options.chain(perpetuals).chain(collateral).sum()
}

impl PortfolioMargin {
    /// The addends, one row each, with `underlying` blank for the whole
    /// account. `initial` and `maintenance` sum to the two margin figures.
    #[must_use]
    pub fn records(&self) -> Records {
        let rows = &self.contributions;
        let text = |read: fn(&MarginContribution) -> &str| {
            Column::Text(rows.iter().map(|r| read(r).to_owned()).collect())
        };
        Records::new(vec![
            (
                "underlying",
                text(|r| r.underlying.as_deref().unwrap_or_default()),
            ),
            ("item", text(|r| r.item)),
            (
                "initial",
                Column::Number(rows.iter().map(|r| r.initial).collect()),
            ),
            (
                "maintenance",
                Column::Number(rows.iter().map(|r| r.maintenance).collect()),
            ),
        ])
    }

    /// Every shock and its P&L, before the loss factor. `shock` is the
    /// scenario's number from one, `skew` or `forward`, and the last two move
    /// each expiry its own way, so their other columns are `nan` or blank.
    #[must_use]
    pub fn scenario_records(&self) -> Records {
        let (mut names, mut shocks, mut vols) = (Vec::new(), Vec::new(), Vec::new());
        let (mut spots, mut dampenings, mut pnls) = (Vec::new(), Vec::new(), Vec::new());
        let mut push = |name: &str, shock: String, scenario: Option<&MarginScenario>, pnl| {
            names.push(name.to_owned());
            shocks.push(shock);
            vols.push(scenario.map_or_else(String::new, |s| s.vol_shock.code().to_owned()));
            spots.push(scenario.map_or(f64::NAN, |s| s.spot_shock));
            dampenings.push(scenario.map_or(f64::NAN, |s| s.dampening));
            pnls.push(pnl);
        };
        for bucket in &self.buckets {
            let name = &bucket.underlying;
            for (i, (scenario, pnl)) in bucket.scenarios.iter().enumerate() {
                push(name, (i + 1).to_string(), Some(scenario), *pnl);
            }
            push(name, "skew".to_owned(), None, bucket.skew_loss);
            push(name, "forward".to_owned(), None, bucket.forward_loss);
        }
        Records::new(vec![
            ("underlying", Column::Text(names)),
            ("shock", Column::Text(shocks)),
            ("spot_shock", Column::Number(spots)),
            ("vol_shock", Column::Text(vols)),
            ("dampening", Column::Number(dampenings)),
            ("pnl", Column::Number(pnls)),
        ])
    }

    /// Each position in a bucket: its value, its P&L in the bucket's worst
    /// shock, its worst loss held alone, and its share of those losses.
    #[must_use]
    pub fn position_records(&self) -> Records {
        let rows: Vec<_> = self
            .buckets
            .iter()
            .flat_map(|b| b.positions.iter().map(move |p| (b, p)))
            .collect();
        let column = |read: fn(&BucketMargin, &PositionMargin) -> f64| {
            Column::Number(rows.iter().map(|(b, p)| read(b, p)).collect())
        };
        Records::new(vec![
            (
                "underlying",
                Column::Text(rows.iter().map(|(b, _)| b.underlying.clone()).collect()),
            ),
            (
                "position",
                Column::Text(rows.iter().map(|(_, p)| p.label.clone()).collect()),
            ),
            ("value", column(|_, p| p.value)),
            ("worst_pnl", column(|_, p| p.worst_pnl)),
            ("standalone_loss", column(|_, p| p.standalone_loss)),
            ("share", column(BucketMargin::share)),
        ])
    }

    /// Each bucket's worst loss, the shock that gave it, what netting removed
    /// and how concentrated its standalone losses are.
    #[must_use]
    pub fn bucket_records(&self) -> Records {
        let text = |read: fn(&BucketMargin) -> String| {
            Column::Text(self.buckets.iter().map(read).collect())
        };
        let column = |read: fn(&BucketMargin) -> f64| {
            Column::Number(self.buckets.iter().map(read).collect())
        };
        Records::new(vec![
            ("underlying", text(|b| b.underlying.clone())),
            (
                "shock",
                text(|b| match b.source {
                    LossSource::Scenario(i) => (i + 1).to_string(),
                    LossSource::Skew => "skew".to_owned(),
                    LossSource::Forward => "forward".to_owned(),
                }),
            ),
            ("worst_loss", column(|b| b.worst_loss)),
            ("hedge_offset", column(BucketMargin::hedge_offset)),
            ("concentration", column(BucketMargin::concentration)),
        ])
    }
}

/// Every position's P&L under the caller's own joint moves, in full, with no
/// dampening or venue factor.
///
/// Venue margin adds each underlying's worst loss. Use this for moves it does
/// not hold: underlyings falling together by different amounts, or a perpetual
/// or collateral token parting from the underlying it hedges. A name moves its
/// bucket and any other collateral of the same name; what is not named stays.
///
/// # Errors
///
/// [`PortfolioMarginError`] as for [`portfolio_margin`], and for a move given
/// twice, below −1, or on something the account does not hold.
pub fn stress_margin_account(
    account: &MarginAccount,
    moves: &[UnderlyingStress],
    as_of: Timestamp,
) -> Outcome<MarginStress> {
    account.check(as_of)?;
    for m in moves {
        let known = account.buckets.iter().any(|b| b.underlying == m.underlying)
            || account.collateral.iter().any(|c| c.asset == m.underlying);
        check_named(&m.underlying, known, moves.iter().map(|m| &m.underlying))?;
        for (input, value) in [
            ("spot_shock", m.spot_shock),
            ("vol_shock", m.vol_shock),
            ("perpetual_basis", m.perpetual_basis),
            ("collateral_basis", m.collateral_basis),
        ] {
            number(
                input,
                value,
                value > -1.0 || input == "vol_shock" && value >= -1.0,
            )?;
        }
    }
    let find = |name: &str| moves.iter().find(|m| m.underlying == name);
    let collateral_pnl = |c: &MarginCollateral, m: &UnderlyingStress| {
        c.value() * ((1.0 + m.spot_shock) * (1.0 + m.collateral_basis) - 1.0)
    };
    let mut positions = Vec::new();
    for bucket in &account.buckets {
        let Some(m) = find(&bucket.underlying) else {
            continue;
        };
        let mut push = |label: &str, pnl| {
            positions.push(StressedPosition {
                underlying: Some(bucket.underlying.clone()),
                label: label.to_owned(),
                pnl,
            });
        };
        for o in &bucket.options {
            let years = o.contract.expiry_years(as_of);
            let forward = o.forward * (1.0 + m.spot_shock);
            let stressed = o.value(forward, o.vol * (1.0 + m.vol_shock), years);
            push(&o.label, stressed - o.value(o.forward, o.vol, years));
        }
        for p in &bucket.perpetuals {
            let shift = (1.0 + m.spot_shock) * (1.0 + m.perpetual_basis) - 1.0;
            push(&p.label, p.size() * p.price * shift);
        }
        for c in &bucket.collateral {
            push(&c.asset, collateral_pnl(c, m));
        }
    }
    for c in &account.collateral {
        if let Some(m) = find(&c.asset) {
            positions.push(StressedPosition {
                underlying: None,
                label: c.asset.clone(),
                pnl: collateral_pnl(c, m),
            });
        }
    }
    Ok(MarginStress {
        settlement: account.settlement.clone(),
        mark_to_market: account.mark_to_market(as_of),
        positions,
    })
}

impl CloseoutAssumption {
    pub(super) fn check(&self) -> Outcome<()> {
        not_negative("price_spread", self.price_spread)?;
        not_negative("vol_spread", self.vol_spread)?;
        positive("linear_depth", self.linear_depth)?;
        positive("option_depth", self.option_depth)
    }

    /// The P&L of trading out of an option, zero or negative.
    pub(super) fn option_cost(&self, o: &MarginOption, as_of: Timestamp) -> f64 {
        let years = o.contract.expiry_years(as_of);
        let vol = if o.quantity > 0.0 {
            (o.vol - self.vol_spread).max(0.0)
        } else {
            o.vol + self.vol_spread
        };
        let cost = o.value(o.forward, vol, years) - o.value(o.forward, o.vol, years);
        cost * (o.size().abs() / self.option_depth).max(1.0)
    }

    /// The P&L of trading out of a perpetual, zero or negative.
    pub(super) fn perpetual_cost(&self, p: &MarginPerpetual) -> f64 {
        self.linear_cost(p.size() * p.price, p.size())
    }

    fn linear_cost(&self, value: f64, size: f64) -> f64 {
        -value.abs() * self.price_spread * (size.abs() / self.linear_depth).max(1.0)
    }
}

/// The cost of trading out of every position in the buckets named, at today's
/// prices, as a negative P&L.
///
/// A perpetual or collateral costs `price_spread` of its value. An option is
/// sold at a volatility `vol_spread` lower, or bought back at one that much
/// higher. Each cost is multiplied by the position's size over the depth where
/// it is larger than the depth.
///
/// # Errors
///
/// [`PortfolioMarginError`] as for [`portfolio_margin`], and for an assumption
/// given twice, negative, with no depth, or on an underlying with no bucket.
pub fn closeout_cost(
    account: &MarginAccount,
    assumptions: &[CloseoutAssumption],
    as_of: Timestamp,
) -> Outcome<MarginStress> {
    account.check(as_of)?;
    let mut positions = Vec::new();
    for a in assumptions {
        let bucket = account
            .buckets
            .iter()
            .find(|b| b.underlying == a.underlying);
        check_named(
            &a.underlying,
            bucket.is_some(),
            assumptions.iter().map(|a| &a.underlying),
        )?;
        a.check()?;
        let mut push = |label: &str, pnl: f64| {
            positions.push(StressedPosition {
                underlying: Some(a.underlying.clone()),
                label: label.to_owned(),
                pnl,
            });
        };
        if let Some(bucket) = bucket {
            for o in &bucket.options {
                push(&o.label, a.option_cost(o, as_of));
            }
            for p in &bucket.perpetuals {
                push(&p.label, a.perpetual_cost(p));
            }
            for c in &bucket.collateral {
                // A token's own units differ from the underlying's, so its size
                // is its value in units of the underlying.
                let size = c.value() / bucket.spot;
                push(&c.asset, a.linear_cost(c.value(), size));
            }
        }
    }
    Ok(MarginStress {
        settlement: account.settlement.clone(),
        mark_to_market: account.mark_to_market(as_of),
        positions,
    })
}

pub(super) fn check_named<'a>(
    name: &str,
    known: bool,
    all: impl Iterator<Item = &'a String>,
) -> Outcome<()> {
    if !known {
        return Err(PortfolioMarginError::UnknownUnderlying {
            underlying: name.to_owned(),
        });
    }
    if all.filter(|n| *n == name).count() > 1 {
        return Err(PortfolioMarginError::DuplicateUnderlying {
            underlying: name.to_owned(),
        });
    }
    Ok(())
}

impl MarginStress {
    /// The P&L summed.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.positions.iter().map(|p| p.pnl).sum()
    }

    /// The value of the account after the stress.
    #[must_use]
    pub fn stressed_value(&self) -> f64 {
        self.mark_to_market + self.total()
    }

    /// One row per position, with `underlying` blank outside a bucket.
    #[must_use]
    pub fn records(&self) -> Records {
        let rows = &self.positions;
        Records::new(vec![
            (
                "underlying",
                Column::Text(
                    rows.iter()
                        .map(|p| p.underlying.clone().unwrap_or_default())
                        .collect(),
                ),
            ),
            (
                "position",
                Column::Text(rows.iter().map(|p| p.label.clone()).collect()),
            ),
            ("pnl", Column::Number(rows.iter().map(|p| p.pnl).collect())),
        ])
    }
}
