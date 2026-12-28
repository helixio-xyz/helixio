//! An option package's delta hedges, replayed from inception through expiry.
//!
//! [`replay_delta_hedge`] takes an [`OptionPackage`], what it traded at, one
//! perpetual hedge per underlying and a series of observations. It gives the
//! P&L of each leg and hedge, the same total split by cause, and the margin
//! each hedge trade needs. The caller supplies every price, rate and trade:
//! nothing here chooses a hedge or names a venue.
//!
//! # The total
//!
//! The P&L of a period is the change in the value of what is held plus the cash
//! paid, both read from marks and trades. The causes are worked out apart from
//! it, and what they leave is the residual. See [`HedgeAttribution`].
//!
//! # Trades and time
//!
//! A replay includes its start and excludes its end. The package trades at the
//! first observation. Every hedge trade and every expiry needs an observation at
//! its time, so that a trade is measured against a mark. A trade belongs to the
//! period that opens at that observation.
//!
//! # Expiry
//!
//! An option settles once, at the mark observed at its expiry. A hedge must be
//! closed by one [`Close`](LedgerEventKind::Close) at the last expiry of the
//! options on its underlying, unless it is already flat. A spot or perpetual
//! leg is sold at that time too. For these to happen, end the replay after the
//! expiry.
//!
//! # Several underlyings
//!
//! A package may hold options on several underlyings, as in a dispersion trade.
//! Each has its own hedge, cash and attribution. An underlying may be left
//! without a hedge.

use std::collections::BTreeSet;
use std::fmt;

use jiff::{SignedDuration, Timestamp};

use crate::analytics::funding::FundingSource;
use crate::analytics::intraday::{
    FundingPayment, IntradayPnlError, MarkFault, MarkPrice, MarkProblem, PositionActivity,
    explain_intraday_pnl, mark_fault,
};
use crate::analytics::perpetual_ledger::{
    LedgerBalance, LedgerError, LedgerEvent, LedgerEventKind, PerpetualLedger,
};
use crate::instruments::listed_option::{ListedOptionError, OptionMarket};
use crate::instruments::option_package::{OptionPackage, PackageLeg};
use crate::instruments::perpetual::LinearPerpetual;
use crate::instruments::position::PositionContract;
use crate::market::frame::{Column, Records};

/// Seconds in the 365-day year that a financing rate is quoted on.
const YEAR_SECONDS: f64 = 365.0 * 86_400.0;

/// What one leg of the package traded at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LegExecution {
    /// The price at the first observation, per unit of the underlying.
    pub entry_price: f64,
    /// The fee paid then. A rebate is negative.
    pub entry_fee: f64,
    /// The price a spot or perpetual leg is closed at, at the last expiry on its
    /// underlying. An option takes none: it settles.
    pub exit_price: Option<f64>,
    /// The fee paid then: at the exit of a spot or perpetual leg, or at an
    /// option's settlement.
    pub exit_fee: f64,
    /// Funding paid on a perpetual leg.
    pub funding: Vec<FundingPayment>,
}

/// One leg as observed at one time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegObservation {
    /// Its price. For an option at its expiry, the cash per unit of the
    /// underlying it settles for, which may be zero.
    pub mark: MarkPrice,
    /// The market that explains an option's moves.
    pub market: Option<OptionMarket>,
}

/// The package and its hedges as observed at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct PackageObservation {
    /// When.
    pub time: Timestamp,
    /// One entry per leg, in the package's order. `None` once a leg has expired.
    pub legs: Vec<Option<LegObservation>>,
    /// One mark per hedge, in the order the hedges are given. Needed where one is
    /// held or trades.
    pub hedge_marks: Vec<Option<MarkPrice>>,
    /// The simple rate per year of 365 days that cash earns, or owed cash pays,
    /// until the next observation.
    pub financing_rate: f64,
}

/// The perpetual that hedges one underlying. It starts flat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerpetualHedge<'a> {
    /// The contract.
    pub contract: &'a LinearPerpetual,
    /// Its trades, settlements and other events, in any order. An event given
    /// twice applies once.
    pub events: &'a [LedgerEvent],
    /// What funding accrues from. An index needs a level at every observation
    /// where a size is held. Without a source, state funding as events.
    pub funding: Option<FundingSource<'a>>,
    /// The initial margin, a decimal of the hedge's notional at its mark.
    pub initial_margin_rate: f64,
    /// The maintenance margin, a decimal of the same notional.
    pub maintenance_margin_rate: f64,
}

/// A P&L by cause. The eight amounts sum to it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HedgeAttribution {
    /// The options' first-order move with their forwards, and the whole price
    /// move of the hedge and of any spot or perpetual leg.
    pub delta: f64,
    /// The options' second-order move with their forwards.
    pub gamma: f64,
    /// Time passing, with the forwards and volatilities held.
    pub theta: f64,
    /// The options' move with their volatilities, to second order.
    pub volatility: f64,
    /// Interest on cash, and the change in the options' discount factors.
    pub financing: f64,
    /// Funding of the hedge and of any perpetual leg, positive when received.
    pub funding: f64,
    /// What trades cost against the mark at their time, and every fee. Negative
    /// when it costs.
    pub execution: f64,
    /// The rest: cross effects, terms beyond second order, and what option marks
    /// did beyond the model.
    pub residual: f64,
}

impl HedgeAttribution {
    /// The eight amounts summed.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.explained() + self.residual
    }

    fn explained(&self) -> f64 {
        self.delta
            + self.gamma
            + self.theta
            + self.volatility
            + self.financing
            + self.funding
            + self.execution
    }

    fn add(&mut self, other: &Self) {
        self.delta += other.delta;
        self.gamma += other.gamma;
        self.theta += other.theta;
        self.volatility += other.volatility;
        self.financing += other.financing;
        self.funding += other.funding;
        self.execution += other.execution;
        self.residual += other.residual;
    }
}

/// One underlying's P&L from one observation to the next.
#[derive(Clone, Debug, PartialEq)]
pub struct HedgePeriod {
    /// The observation it starts at, whose trades are inside it.
    pub start: Timestamp,
    /// Its end, whose trades are not.
    pub end: Timestamp,
    /// The underlying.
    pub underlying: String,
    /// The hedge held through it, in contracts.
    pub hedge_quantity: f64,
    /// The P&L, from marks and cash.
    pub pnl: f64,
    /// The same P&L by cause.
    pub attribution: HedgeAttribution,
}

/// One hedge trade and the margin the hedge needs on each side of it.
#[derive(Clone, Debug, PartialEq)]
pub struct HedgeRebalance {
    /// When it traded.
    pub time: Timestamp,
    /// The event's identifier.
    pub id: String,
    /// The underlying.
    pub underlying: String,
    /// The hedge before it, in contracts.
    pub quantity_before: f64,
    /// The hedge after it.
    pub quantity_after: f64,
    /// The price traded.
    pub price: f64,
    /// The hedge's mark, which both requirements are read at.
    pub mark: f64,
    /// The model delta of the package's legs on this underlying, in its units,
    /// without those that expire or are closed at this time.
    pub package_delta: f64,
    /// The package's delta and the hedge after the trade together.
    pub net_delta: f64,
    /// The initial margin before the trade.
    pub initial_margin_before: f64,
    /// The initial margin after it.
    pub initial_margin_after: f64,
    /// The maintenance margin before the trade.
    pub maintenance_margin_before: f64,
    /// The maintenance margin after it.
    pub maintenance_margin_after: f64,
}

/// One leg of the package over the whole replay.
#[derive(Clone, Debug, PartialEq)]
pub struct PackageLegPnl {
    /// The leg's place in the package, from 1, and what it is.
    pub label: String,
    /// The underlying.
    pub underlying: String,
    /// The signed quantity held.
    pub quantity: f64,
    /// Cash at the first observation before fees, negative when paid. A
    /// perpetual pays none.
    pub entry_cash: f64,
    /// Cash at expiry or when closed, before fees.
    pub exit_cash: f64,
    /// Funding, positive when received.
    pub funding: f64,
    /// Fees, positive when paid.
    pub fees: f64,
    /// What it is worth at the end: zero once settled or closed. A perpetual is
    /// worth its unrealised P&L.
    pub closing_value: f64,
    /// `entry_cash`, `exit_cash`, `funding` and `closing_value` less `fees`.
    pub pnl: f64,
}

/// One hedge over the whole replay.
#[derive(Clone, Debug, PartialEq)]
pub struct HedgePnl {
    /// The underlying.
    pub underlying: String,
    /// Its balances at the end, and every event applied.
    pub ledger: PerpetualLedger,
    /// When it was closed at expiry. `None` if it was flat by then, or the
    /// replay ended before.
    pub closed_at: Option<Timestamp>,
    /// Its P&L, without cash paid in or withdrawn.
    pub pnl: f64,
}

/// A package and its hedges replayed. Amounts are in `settlement`.
#[derive(Clone, Debug, PartialEq)]
pub struct DeltaHedgeReport {
    /// The asset every amount is in.
    pub settlement: String,
    /// One row per leg, in the package's order.
    pub legs: Vec<PackageLegPnl>,
    /// One per hedge, in the order given.
    pub hedges: Vec<HedgePnl>,
    /// Interest on the cash of the legs and hedges.
    pub interest: f64,
    /// One row per period and underlying, in order of time.
    pub periods: Vec<HedgePeriod>,
    /// One row per hedge trade, in order of time.
    pub rebalances: Vec<HedgeRebalance>,
}

/// A replay that was refused.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum DeltaHedgeError {
    /// There are no observations, they do not rise in time, or the replay ends
    /// at the first or before the last.
    ObservationOrder,
    /// A list does not have one entry for each leg or hedge.
    Count {
        /// The list.
        input: &'static str,
        /// The number needed.
        expected: usize,
        /// The number given.
        found: usize,
    },
    /// A number that is not finite, or outside what it may be.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// Something happens at a time with no observation.
    NoObservation {
        /// What happens.
        what: String,
        /// When.
        at: Timestamp,
    },
    /// An option expires at or before the first observation.
    AlreadyExpired {
        /// The leg.
        label: String,
        /// When it expires.
        expiry: Timestamp,
    },
    /// The replay ends after the last observation with a leg still held.
    HeldAtEnd {
        /// The leg.
        label: String,
        /// The end given.
        end: Timestamp,
    },
    /// A spot or perpetual leg has no exit price for its last expiry, or a leg
    /// that is not closed in the replay has one.
    Exit {
        /// The leg.
        label: String,
        /// Whether a price is needed.
        needed: bool,
    },
    /// A hedge is on an underlying the package does not hold, or that another
    /// hedge is on.
    HedgeUnderlying {
        /// The hedge's underlying.
        underlying: String,
    },
    /// A hedge settles in another asset than the package.
    MixedSettlement {
        /// The package's settlement asset.
        expected: String,
        /// The hedge's.
        found: String,
    },
    /// A hedge event of a kind or at a time that a replay does not take: a
    /// transfer, a close before the last expiry, or another trade at or after it.
    HedgeEvent {
        /// The hedge's underlying.
        underlying: String,
        /// The event.
        id: String,
        /// The last expiry on the underlying.
        expiry: Timestamp,
    },
    /// A hedge is still held after the last expiry on its underlying.
    HedgeNotClosed {
        /// The hedge's underlying.
        underlying: String,
        /// The size held.
        quantity: f64,
        /// The last expiry on the underlying.
        expiry: Timestamp,
    },
    /// A hedge's ledger refused an event.
    Hedge {
        /// The hedge's underlying.
        underlying: String,
        /// The ledger's reason.
        cause: LedgerError,
    },
    /// The package's marks, markets or funding were refused.
    Legs(IntradayPnlError),
}

impl fmt::Display for DeltaHedgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ObservationOrder => write!(
                f,
                "observations must rise in time, and the replay must end after the first and not \
                 before the last"
            ),
            Self::Count {
                input,
                expected,
                found,
            } => write!(f, "{input} needs {expected} entries, got {found}"),
            Self::InvalidNumber { input, value } => write!(f, "{input} is not valid, got {value}"),
            Self::NoObservation { what, at } => {
                write!(f, "{what} at {at} needs an observation at that time")
            }
            Self::AlreadyExpired { label, expiry } => write!(
                f,
                "{label} expires at {expiry}, not after the first observation"
            ),
            Self::HeldAtEnd { label, end } => write!(
                f,
                "{label} is still held at {end}, which needs an observation"
            ),
            Self::Exit {
                label,
                needed: true,
            } => write!(
                f,
                "{label} is closed at the last expiry on its underlying and needs an exit_price"
            ),
            Self::Exit {
                label,
                needed: false,
            } => write!(
                f,
                "{label} takes no exit_price: it is an option, which settles, or the replay ends \
                 before it is closed"
            ),
            Self::HedgeUnderlying { underlying } => write!(
                f,
                "a hedge on {underlying} must be the only one, and the package must hold a leg on it"
            ),
            Self::MixedSettlement { expected, found } => write!(
                f,
                "a hedge settles in {found} and the package in {expected}"
            ),
            Self::HedgeEvent {
                underlying,
                id,
                expiry,
            } => write!(
                f,
                "{underlying} hedge: event {id} is refused; a hedge trades before its last expiry \
                 at {expiry}, is closed by one close at that time, and takes no transfer"
            ),
            Self::HedgeNotClosed {
                underlying,
                quantity,
                expiry,
            } => write!(
                f,
                "{underlying} hedge: {quantity} is still held after the last expiry at {expiry}, \
                 which needs a close at that time"
            ),
            Self::Hedge { underlying, cause } => write!(f, "{underlying} hedge: {cause}"),
            Self::Legs(cause) => write!(f, "{cause}"),
        }
    }
}

impl std::error::Error for DeltaHedgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Hedge { cause, .. } => Some(cause),
            Self::Legs(cause) => Some(cause),
            _ => None,
        }
    }
}

fn number(input: &'static str, value: f64, valid: bool) -> Result<(), DeltaHedgeError> {
    if value.is_finite() && valid {
        Ok(())
    } else {
        Err(DeltaHedgeError::InvalidNumber { input, value })
    }
}

/// A leg as the replay carries it.
struct LegState<'a> {
    leg: &'a PackageLeg,
    execution: &'a LegExecution,
    /// When it settles or is closed.
    leaves: Timestamp,
    row: PackageLegPnl,
}

impl LegState<'_> {
    /// The leg's value at `price`: a perpetual's is its unrealised P&L.
    fn worth(&self, price: f64) -> f64 {
        match self.leg.contract {
            PositionContract::Perpetual(_) => self.leg.value(price - self.execution.entry_price),
            PositionContract::Spot(_) | PositionContract::Option(_) => self.leg.value(price),
        }
    }

    fn cash(&self) -> f64 {
        self.row.entry_cash + self.row.exit_cash + self.row.funding - self.row.fees
    }

    /// Its delta in units of the underlying.
    fn delta(&self, seen: &LegObservation, at: Timestamp) -> Result<f64, ListedOptionError> {
        let per_unit = match (self.leg.contract.option(), &seen.market) {
            (Some(option), Some(market)) => option.delta(market, at)?,
            _ => 1.0,
        };
        Ok(self.leg.value(per_unit))
    }
}

/// A hedge as the replay carries it.
struct HedgeState<'a> {
    hedge: &'a PerpetualHedge<'a>,
    /// Its place among the hedges.
    index: usize,
    ledger: PerpetualLedger,
}

/// One underlying's part of the replay.
struct Group<'a> {
    underlying: &'a str,
    legs: Vec<usize>,
    last_expiry: Timestamp,
    hedge: Option<HedgeState<'a>>,
    /// Interest so far, which is cash too.
    interest: f64,
    /// Value and cash at the last observation, before its trades.
    wealth: f64,
}

/// What one underlying's legs come to over one period.
#[derive(Default)]
struct Held {
    /// Their value at the end.
    value: f64,
    /// Their cash once the trades at the start are done.
    cash: f64,
    /// Their delta at the start, in units of the underlying.
    delta: f64,
}

impl Group<'_> {
    /// Books what this underlying's legs trade at `seen`, and adds the causes of
    /// their `moves` since to `parts`.
    fn hold(
        &self,
        legs: &mut [LegState<'_>],
        seen: &PackageObservation,
        moves: &[Option<LegMove>],
        enters: bool,
        parts: &mut HedgeAttribution,
    ) -> Result<Held, DeltaHedgeError> {
        let start = seen.time;
        let mut held = Held::default();
        for &j in &self.legs {
            let leg = &mut legs[j];
            if start > leg.leaves {
                held.cash += leg.cash();
                continue;
            }
            let observed = seen.legs[j].ok_or_else(|| {
                DeltaHedgeError::Legs(IntradayPnlError::Marks(vec![MarkProblem {
                    label: leg.row.label.clone(),
                    at: start,
                    fault: MarkFault::Missing,
                }]))
            })?;
            parts.execution += leg.trade(observed.mark.price, enters, start);
            held.cash += leg.cash();
            // A leg that left at this time has no more moves.
            let Some(moved) = &moves[j] else {
                continue;
            };
            held.delta += leg.delta(&observed, start).map_err(|cause| {
                DeltaHedgeError::Legs(IntradayPnlError::Market {
                    label: leg.row.label.clone(),
                    cause,
                })
            })?;
            moved.attribute(parts);
            leg.row.funding += moved.funding;
            leg.row.closing_value = leg.worth(moved.closing_mark);
            held.value += leg.row.closing_value;
        }
        Ok(held)
    }
}

/// Replays `package` and its `hedges` from the first of `observations`,
/// included, to `end`, excluded.
///
/// `executions` has one entry per leg, in the package's order. A mark or option
/// market may be up to `max_mark_age` old at its observation and may not come
/// after it. `end` may be the last observation, while legs are held, or later
/// once every leg has expired or been closed. Cash from a settled option earns
/// interest up to `end`, so a later `end` gives a slightly different total.
///
/// # Errors
///
/// [`DeltaHedgeError`] for an input that is invalid or missing, and for a hedge
/// that is not closed once at expiry. No partial figure is given.
pub fn replay_delta_hedge(
    package: &OptionPackage,
    executions: &[LegExecution],
    hedges: &[PerpetualHedge<'_>],
    observations: &[PackageObservation],
    end: Timestamp,
    max_mark_age: SignedDuration,
) -> Result<DeltaHedgeReport, DeltaHedgeError> {
    let times = check_observations(package, hedges, observations, end)?;
    let first = observations[0].time;
    let last = observations[observations.len() - 1].time;
    let mut legs = open_legs(package, executions, &times, first, last, end)?;
    let mut groups = open_groups(package, hedges, &times, first, end)?;

    let mut periods = Vec::new();
    let mut rebalances = Vec::new();
    for (i, seen) in observations.iter().enumerate() {
        let next = observations.get(i + 1);
        let (start, stop) = (seen.time, next.map_or(end, |next| next.time));
        if stop == start {
            break;
        }
        // Checks the marks at both ends too, so those of the legs held can be
        // read below.
        let moves = leg_moves(&legs, seen, next, (start, stop), max_mark_age)?;
        for group in &mut groups {
            let mut parts = HedgeAttribution::default();
            let held = group.hold(&mut legs, seen, &moves, start == first, &mut parts)?;
            let mut cash = held.cash;
            let mut hedge_quantity = 0.0;
            let mut hedge_worth = 0.0;
            if let Some(state) = &mut group.hedge {
                let step = state.step(
                    group.underlying,
                    group.last_expiry,
                    (seen, next),
                    (start, stop),
                    max_mark_age,
                    held.delta,
                )?;
                parts.delta += step.delta;
                parts.funding += step.funding;
                parts.execution += step.execution;
                cash += step.cash;
                hedge_quantity = state.ledger.balance().quantity;
                hedge_worth = step.worth;
                rebalances.extend(step.rebalances);
            }
            let years = stop.duration_since(start).as_secs_f64() / YEAR_SECONDS;
            let interest = (cash + group.interest) * seen.financing_rate * years;
            group.interest += interest;
            parts.financing += interest;

            // The value held and all cash so far, whatever the causes above.
            let leg_cash: f64 = group.legs.iter().map(|&j| legs[j].cash()).sum();
            let wealth = held.value + leg_cash + hedge_worth + group.interest;
            let pnl = wealth - group.wealth;
            group.wealth = wealth;
            parts.residual = pnl - parts.explained();
            periods.push(HedgePeriod {
                start,
                end: stop,
                underlying: group.underlying.to_owned(),
                hedge_quantity,
                pnl,
                attribution: parts,
            });
        }
    }

    let closing = observations.last().filter(|seen| seen.time == end);
    Ok(DeltaHedgeReport {
        settlement: package.settlement().to_owned(),
        interest: groups.iter().map(|group| group.interest).sum(),
        legs: legs
            .into_iter()
            .map(|leg| {
                let pnl = leg.cash() + leg.row.closing_value;
                PackageLegPnl { pnl, ..leg.row }
            })
            .collect(),
        hedges: closed_hedges(groups, closing),
        periods,
        rebalances,
    })
}

/// Checks the observations' order, counts and rates, and gives their times.
fn check_observations(
    package: &OptionPackage,
    hedges: &[PerpetualHedge<'_>],
    observations: &[PackageObservation],
    end: Timestamp,
) -> Result<BTreeSet<Timestamp>, DeltaHedgeError> {
    let rising = observations
        .windows(2)
        .all(|pair| pair[0].time < pair[1].time);
    let (Some(first), Some(last)) = (observations.first(), observations.last()) else {
        return Err(DeltaHedgeError::ObservationOrder);
    };
    if !rising || end <= first.time || end < last.time {
        return Err(DeltaHedgeError::ObservationOrder);
    }
    for seen in observations {
        count(
            "an observation's legs",
            package.legs().len(),
            seen.legs.len(),
        )?;
        count(
            "an observation's hedge_marks",
            hedges.len(),
            seen.hedge_marks.len(),
        )?;
        number("a financing rate", seen.financing_rate, true)?;
    }
    Ok(observations.iter().map(|seen| seen.time).collect())
}

fn count(input: &'static str, expected: usize, found: usize) -> Result<(), DeltaHedgeError> {
    if expected == found {
        Ok(())
    } else {
        Err(DeltaHedgeError::Count {
            input,
            expected,
            found,
        })
    }
}

/// Checks each leg against its execution and the observations.
fn open_legs<'a>(
    package: &'a OptionPackage,
    executions: &'a [LegExecution],
    times: &BTreeSet<Timestamp>,
    first: Timestamp,
    last: Timestamp,
    end: Timestamp,
) -> Result<Vec<LegState<'a>>, DeltaHedgeError> {
    count("executions", package.legs().len(), executions.len())?;
    let mut states = Vec::with_capacity(executions.len());
    for (i, (leg, execution)) in package.legs().iter().zip(executions).enumerate() {
        let contract = &leg.contract;
        let option = contract.option();
        let kind = match contract {
            PositionContract::Perpetual(_) => "perpetual".to_owned(),
            PositionContract::Spot(_) => "spot".to_owned(),
            PositionContract::Option(option) => {
                format!("{} {}", option.terms().kind, option.terms().strike)
            }
        };
        let label = format!("leg {} {} {kind}", i + 1, contract.underlying());
        let leaves = option.map_or_else(
            || package.last_expiry(contract.underlying()),
            |option| option.terms().expiry,
        );
        if leaves <= first {
            return Err(DeltaHedgeError::AlreadyExpired {
                label,
                expiry: leaves,
            });
        }
        if leaves > last && end > last {
            return Err(DeltaHedgeError::HeldAtEnd { label, end });
        }
        if leaves <= last && !times.contains(&leaves) {
            return Err(DeltaHedgeError::NoObservation {
                what: format!("{label}: the expiry"),
                at: leaves,
            });
        }
        let closes = option.is_none() && leaves < end;
        if execution.exit_price.is_some() != closes {
            return Err(DeltaHedgeError::Exit {
                label,
                needed: closes,
            });
        }
        let price = |input, value: f64| {
            number(
                input,
                value,
                value > 0.0 || (option.is_some() && value == 0.0),
            )
        };
        price("an entry_price", execution.entry_price)?;
        price(
            "an exit_price",
            execution.exit_price.unwrap_or(execution.entry_price),
        )?;
        number("an entry_fee", execution.entry_fee, true)?;
        number("an exit_fee", execution.exit_fee, true)?;
        if let Some(payment) = execution
            .funding
            .iter()
            .find(|payment| !(first..leaves.min(end)).contains(&payment.time))
        {
            return Err(DeltaHedgeError::Legs(IntradayPnlError::OutsideWindow {
                label,
                time: payment.time,
            }));
        }
        states.push(LegState {
            leg,
            execution,
            leaves,
            row: PackageLegPnl {
                label,
                underlying: contract.underlying().to_owned(),
                quantity: leg.quantity,
                entry_cash: 0.0,
                exit_cash: 0.0,
                funding: 0.0,
                fees: 0.0,
                closing_value: 0.0,
                pnl: 0.0,
            },
        });
    }
    Ok(states)
}

/// Groups the legs by underlying, each with its hedge, whose events are checked
/// against the observations and the last expiry.
fn open_groups<'a>(
    package: &'a OptionPackage,
    hedges: &'a [PerpetualHedge<'a>],
    times: &BTreeSet<Timestamp>,
    first: Timestamp,
    end: Timestamp,
) -> Result<Vec<Group<'a>>, DeltaHedgeError> {
    let mut groups: Vec<Group<'a>> = package
        .underlyings()
        .into_iter()
        .map(|underlying| Group {
            underlying,
            legs: (0..package.legs().len())
                .filter(|&j| package.legs()[j].contract.underlying() == underlying)
                .collect(),
            last_expiry: package.last_expiry(underlying),
            hedge: None,
            interest: 0.0,
            wealth: 0.0,
        })
        .collect();
    for (index, hedge) in hedges.iter().enumerate() {
        let terms = hedge.contract.terms();
        let underlying = terms.underlying.clone();
        if terms.settlement != package.settlement() {
            return Err(DeltaHedgeError::MixedSettlement {
                expected: package.settlement().to_owned(),
                found: terms.settlement.clone(),
            });
        }
        let Some(group) = groups
            .iter_mut()
            .find(|group| group.underlying == underlying && group.hedge.is_none())
        else {
            return Err(DeltaHedgeError::HedgeUnderlying { underlying });
        };
        for (input, rate) in [
            ("an initial_margin_rate", hedge.initial_margin_rate),
            ("a maintenance_margin_rate", hedge.maintenance_margin_rate),
        ] {
            number(input, rate, rate >= 0.0)?;
        }
        let refused = |cause| DeltaHedgeError::Hedge {
            underlying: underlying.clone(),
            cause,
        };
        for event in hedge.events {
            if !(first..end).contains(&event.time) {
                return Err(refused(LedgerError::OutsideWindow {
                    id: event.id.clone(),
                    time: event.time,
                }));
            }
            let expiry = group.last_expiry;
            let taken = match event.kind {
                LedgerEventKind::Transfer { .. } => false,
                LedgerEventKind::Close { .. } => event.time == expiry,
                _ => !event.kind.changes_size() || event.time < expiry,
            };
            if !taken {
                return Err(DeltaHedgeError::HedgeEvent {
                    underlying: underlying.clone(),
                    id: event.id.clone(),
                    expiry,
                });
            }
            if event.kind.changes_size() && !times.contains(&event.time) {
                return Err(DeltaHedgeError::NoObservation {
                    what: format!("{underlying} hedge: event {}", event.id),
                    at: event.time,
                });
            }
        }
        let ledger = PerpetualLedger::new(hedge.contract.clone(), first, LedgerBalance::default())
            .map_err(refused)?;
        group.hedge = Some(HedgeState {
            hedge,
            index,
            ledger,
        });
    }
    Ok(groups)
}

/// What one leg did over one period.
struct LegMove {
    /// The named causes of an option's move. The residual is left at zero.
    causes: HedgeAttribution,
    funding: f64,
    closing_mark: f64,
}

impl LegMove {
    fn attribute(&self, parts: &mut HedgeAttribution) {
        parts.add(&self.causes);
        parts.funding += self.funding;
    }
}

/// The moves of the legs held from `start` to `stop`, `None` for the others.
fn leg_moves(
    legs: &[LegState<'_>],
    seen: &PackageObservation,
    next: Option<&PackageObservation>,
    (start, stop): (Timestamp, Timestamp),
    max_mark_age: SignedDuration,
) -> Result<Vec<Option<LegMove>>, DeltaHedgeError> {
    let mut positions = Vec::new();
    let mut held = Vec::new();
    let mut unmarked = Vec::new();
    for (j, state) in legs
        .iter()
        .enumerate()
        .filter(|(_, leg)| leg.leaves > start)
    {
        let opening = seen.legs[j];
        let closing = next.and_then(|next| next.legs[j]);
        if state.leg.contract.option().is_some()
            && opening.is_some_and(|observed| observed.market.is_none())
        {
            unmarked.push(MarkProblem {
                label: state.row.label.clone(),
                at: start,
                fault: MarkFault::MarketMissing,
            });
        }
        held.push(j);
        positions.push(PositionActivity {
            opening_quantity: state.leg.quantity,
            closing_quantity: state.leg.quantity,
            opening_mark: opening.map(|observed| observed.mark),
            closing_mark: closing.map(|observed| observed.mark),
            opening_market: opening.and_then(|observed| observed.market),
            closing_market: closing.and_then(|observed| observed.market),
            funding: state
                .execution
                .funding
                .iter()
                .filter(|payment| (start..stop).contains(&payment.time))
                .copied()
                .collect(),
            ..PositionActivity::new(state.row.label.clone(), state.leg.contract.clone())
        });
    }
    let report = explain_intraday_pnl(&positions, start, stop, max_mark_age)
        .map_err(DeltaHedgeError::Legs)?;
    if !unmarked.is_empty() {
        return Err(DeltaHedgeError::Legs(IntradayPnlError::Marks(unmarked)));
    }
    let mut moves: Vec<Option<LegMove>> = legs.iter().map(|_| None).collect();
    for ((j, position), row) in held.into_iter().zip(&positions).zip(&report.positions) {
        let causes = match &row.option_move {
            Some(option) => HedgeAttribution {
                delta: option.delta,
                gamma: option.gamma,
                theta: option.theta,
                volatility: option.vega + option.volga,
                financing: option.discounting,
                ..HedgeAttribution::default()
            },
            None => HedgeAttribution {
                delta: row.opening_move,
                ..HedgeAttribution::default()
            },
        };
        moves[j] = Some(LegMove {
            causes,
            funding: row.funding,
            closing_mark: position.closing_mark.map_or(0.0, |mark| mark.price),
        });
    }
    Ok(moves)
}

impl LegState<'_> {
    /// Books what the leg trades at `at` and gives what that made against
    /// `mark`, fees included. An option settles at its mark.
    fn trade(&mut self, mark: f64, enters: bool, at: Timestamp) -> f64 {
        let mut made = 0.0;
        let paid_for = !matches!(self.leg.contract, PositionContract::Perpetual(_));
        if enters {
            let price = self.execution.entry_price;
            if paid_for {
                self.row.entry_cash = 0.0 - self.leg.value(price);
            }
            self.row.fees += self.execution.entry_fee;
            made += self.leg.value(mark - price) - self.execution.entry_fee;
        }
        if at == self.leaves {
            let price = self.execution.exit_price.unwrap_or(mark);
            self.row.exit_cash = self.worth(price);
            self.row.closing_value = 0.0;
            // An option settles at its mark, so the price adds nothing; its fee
            // is still paid.
            self.row.fees += self.execution.exit_fee;
            made += self.leg.value(price - mark) - self.execution.exit_fee;
        }
        made
    }
}

/// What a hedge did over one period.
struct HedgeStep {
    delta: f64,
    funding: f64,
    execution: f64,
    /// Its cash once the trades at the start are done.
    cash: f64,
    /// Its cash, accrued funding and unsettled P&L at the end.
    worth: f64,
    rebalances: Vec<HedgeRebalance>,
}

impl HedgeState<'_> {
    fn step(
        &mut self,
        underlying: &str,
        expiry: Timestamp,
        (seen, next): (&PackageObservation, Option<&PackageObservation>),
        (start, stop): (Timestamp, Timestamp),
        max_mark_age: SignedDuration,
        package_delta: f64,
    ) -> Result<HedgeStep, DeltaHedgeError> {
        let before = *self.ledger.balance();
        let applied = self.ledger.entries().len();
        let events: Vec<LedgerEvent> = self
            .hedge
            .events
            .iter()
            .filter(|event| (start..stop).contains(&event.time))
            .cloned()
            .collect();
        self.ledger = self
            .ledger
            .replay(&events, self.hedge.funding, stop)
            .map_err(|cause| DeltaHedgeError::Hedge {
                underlying: underlying.to_owned(),
                cause,
            })?;
        let after = *self.ledger.balance();
        if start >= expiry && after.quantity != 0.0 {
            return Err(DeltaHedgeError::HedgeNotClosed {
                underlying: underlying.to_owned(),
                quantity: after.quantity,
                expiry,
            });
        }

        let entries = &self.ledger.entries()[applied..];
        let trades = entries.iter().any(|entry| entry.event.kind.changes_size());
        let read = |mark: Option<MarkPrice>, needed: bool, at| {
            if let Some(fault) = mark_fault(needed, mark, at, max_mark_age) {
                return Err(DeltaHedgeError::Legs(IntradayPnlError::Marks(vec![
                    MarkProblem {
                        label: format!("{underlying} hedge"),
                        at,
                        fault,
                    },
                ])));
            }
            let price = mark.filter(|_| needed).map_or(0.0, |mark| mark.price);
            number("a hedge mark", price, price > 0.0 || !needed)?;
            Ok(price)
        };
        let held = after.quantity != 0.0;
        let mark = read(seen.hedge_marks[self.index], held || trades, start)?;
        let next_mark = next.and_then(|next| next.hedge_marks[self.index]);
        let closing_mark = read(next_mark, held, stop)?;

        let contract = self.hedge.contract;
        let margin = |rate: f64, quantity: f64| rate * contract.notional(quantity, mark).abs();
        let mut quantity = before.quantity;
        let mut execution = 0.0;
        let mut cash = before.cash - before.cash_moved;
        let mut rebalances = Vec::new();
        for entry in entries {
            execution -= entry.fee;
            if entry.event.time == start {
                cash += entry.trading + entry.funding - entry.fee;
            }
            let (LedgerEventKind::Trade { price, .. }
            | LedgerEventKind::Liquidation { price, .. }
            | LedgerEventKind::Close { price, .. }) = entry.event.kind
            else {
                continue;
            };
            execution += contract.notional(entry.change, mark - price);
            let (initial, maintenance) = (
                self.hedge.initial_margin_rate,
                self.hedge.maintenance_margin_rate,
            );
            rebalances.push(HedgeRebalance {
                time: entry.event.time,
                id: entry.event.id.clone(),
                underlying: underlying.to_owned(),
                quantity_before: quantity,
                quantity_after: entry.quantity,
                price,
                mark,
                package_delta,
                net_delta: package_delta + contract.notional(entry.quantity, 1.0),
                initial_margin_before: margin(initial, quantity),
                initial_margin_after: margin(initial, entry.quantity),
                maintenance_margin_before: margin(maintenance, quantity),
                maintenance_margin_after: margin(maintenance, entry.quantity),
            });
            quantity = entry.quantity;
        }
        let funding = |balance: &LedgerBalance| balance.funding_settled + balance.pending_funding;
        Ok(HedgeStep {
            delta: contract.notional(after.quantity, closing_mark - mark),
            funding: funding(&after) - funding(&before),
            execution,
            cash,
            worth: self.ledger.equity(closing_mark) - after.cash_moved,
            rebalances,
        })
    }
}

/// The hedges in the order given, read at the marks of `closing` where held.
fn closed_hedges(groups: Vec<Group<'_>>, closing: Option<&PackageObservation>) -> Vec<HedgePnl> {
    let mut states: Vec<HedgeState<'_>> = groups.into_iter().filter_map(|g| g.hedge).collect();
    states.sort_by_key(|state| state.index);
    states
        .into_iter()
        .map(|state| {
            let mark = closing
                .and_then(|seen| seen.hedge_marks[state.index])
                .map_or(0.0, |mark| mark.price);
            let ledger = state.ledger;
            HedgePnl {
                underlying: state.hedge.contract.terms().underlying.clone(),
                closed_at: ledger
                    .entries()
                    .iter()
                    .find(|entry| matches!(entry.event.kind, LedgerEventKind::Close { .. }))
                    .map(|entry| entry.event.time),
                pnl: ledger.equity(mark) - ledger.balance().cash_moved,
                ledger,
            }
        })
        .collect()
}

impl DeltaHedgeReport {
    /// The P&L of the package and its hedges, interest included. It is the
    /// periods' P&L summed, and the legs', the hedges' and `interest` summed.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.periods.iter().map(|period| period.pnl).sum()
    }

    /// The hedge on `underlying`, where there is one.
    #[must_use]
    pub fn hedge(&self, underlying: &str) -> Option<&HedgePnl> {
        self.hedges.iter().find(|h| h.underlying == underlying)
    }

    /// The whole P&L by cause.
    #[must_use]
    pub fn attribution(&self) -> HedgeAttribution {
        let mut sum = HedgeAttribution::default();
        for period in &self.periods {
            sum.add(&period.attribution);
        }
        sum
    }

    /// One row per period and underlying: its `pnl` and the causes that sum to
    /// it.
    #[must_use]
    pub fn records(&self) -> Records {
        let text = |read: fn(&HedgePeriod) -> String| {
            Column::Text(self.periods.iter().map(read).collect())
        };
        let part = |read: fn(&HedgeAttribution) -> f64| {
            let parts = self.periods.iter().map(|p| read(&p.attribution));
            Column::Number(parts.collect())
        };
        let number =
            |read: fn(&HedgePeriod) -> f64| Column::Number(self.periods.iter().map(read).collect());
        Records::new(vec![
            ("start", text(|p| p.start.to_string())),
            ("end", text(|p| p.end.to_string())),
            ("underlying", text(|p| p.underlying.clone())),
            ("hedge_quantity", number(|p| p.hedge_quantity)),
            ("pnl", number(|p| p.pnl)),
            ("delta", part(|a| a.delta)),
            ("gamma", part(|a| a.gamma)),
            ("theta", part(|a| a.theta)),
            ("volatility", part(|a| a.volatility)),
            ("financing", part(|a| a.financing)),
            ("funding", part(|a| a.funding)),
            ("execution", part(|a| a.execution)),
            ("residual", part(|a| a.residual)),
        ])
    }

    /// One row per leg.
    #[must_use]
    pub fn leg_records(&self) -> Records {
        let text =
            |read: fn(&PackageLegPnl) -> String| Column::Text(self.legs.iter().map(read).collect());
        let number =
            |read: fn(&PackageLegPnl) -> f64| Column::Number(self.legs.iter().map(read).collect());
        Records::new(vec![
            ("label", text(|l| l.label.clone())),
            ("underlying", text(|l| l.underlying.clone())),
            ("quantity", number(|l| l.quantity)),
            ("entry_cash", number(|l| l.entry_cash)),
            ("exit_cash", number(|l| l.exit_cash)),
            ("funding", number(|l| l.funding)),
            ("fees", number(|l| l.fees)),
            ("closing_value", number(|l| l.closing_value)),
            ("pnl", number(|l| l.pnl)),
        ])
    }

    /// One row per hedge trade, with the change in each margin requirement.
    #[must_use]
    pub fn rebalance_records(&self) -> Records {
        let text = |read: fn(&HedgeRebalance) -> String| {
            Column::Text(self.rebalances.iter().map(read).collect())
        };
        let number = |read: fn(&HedgeRebalance) -> f64| {
            Column::Number(self.rebalances.iter().map(read).collect())
        };
        Records::new(vec![
            ("time", text(|r| r.time.to_string())),
            ("id", text(|r| r.id.clone())),
            ("underlying", text(|r| r.underlying.clone())),
            ("quantity_before", number(|r| r.quantity_before)),
            ("quantity_after", number(|r| r.quantity_after)),
            ("price", number(|r| r.price)),
            ("mark", number(|r| r.mark)),
            ("package_delta", number(|r| r.package_delta)),
            ("net_delta", number(|r| r.net_delta)),
            ("initial_margin_before", number(|r| r.initial_margin_before)),
            ("initial_margin_after", number(|r| r.initial_margin_after)),
            (
                "initial_margin_change",
                number(|r| r.initial_margin_after - r.initial_margin_before),
            ),
            (
                "maintenance_margin_before",
                number(|r| r.maintenance_margin_before),
            ),
            (
                "maintenance_margin_after",
                number(|r| r.maintenance_margin_after),
            ),
            (
                "maintenance_margin_change",
                number(|r| r.maintenance_margin_after - r.maintenance_margin_before),
            ),
        ])
    }
}
