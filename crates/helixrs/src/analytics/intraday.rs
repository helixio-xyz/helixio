//! P&L between two UTC times, for positions that trade in between.
//!
//! One rule gives the total: closing value − opening value + net cash. The
//! caller supplies the marks, fills and funding, so the same inputs give the
//! same figures wherever they came from. A position's label is never read
//! for its meaning.
//!
//! # Value and cash
//!
//! A position is valued at its signed notional and a fill pays that notional
//! in cash. For spot both are literal. For a perpetual no such cash changes
//! hands on a venue, but the two cancel, and the total is the P&L. It follows
//! that a venue settling a perpetual's unrealised P&L into cash makes no P&L
//! and is not an input: only the funding part of such a settlement is.
//!
//! # Transfers
//!
//! A transfer moves a position between accounts at a stated price and trades
//! nothing. It adds no P&L at the time it happens, and two accounts that
//! record it at one price have the same combined total as if it had not. The
//! unrealised P&L that moves with it is shown as transferred, never realised.
//!
//! # Short spot
//!
//! A spot holding may be negative, as when one strategy sells what another
//! bought. It is valued like any other. Interest on an asset borrowed from
//! outside is not worked out: give it as a fee.
//!
//! # The window
//!
//! An event at the start is inside the window and one at the end is not, so
//! consecutive windows hold each event once.

use std::collections::HashSet;
use std::fmt;

use jiff::{SignedDuration, Timestamp};

use crate::instruments::perpetual::{LinearPerpetual, PerpetualError};
use crate::instruments::spot::SpotPair;
use crate::market::frame::{Column, Records};

/// What a position holds: a contract whose value is linear in its price.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LinearContract {
    /// A linear perpetual future, long or short.
    Perpetual(LinearPerpetual),
    /// An asset owned outright.
    Spot(SpotPair),
}

impl From<LinearPerpetual> for LinearContract {
    fn from(contract: LinearPerpetual) -> Self {
        Self::Perpetual(contract)
    }
}

impl From<SpotPair> for LinearContract {
    fn from(pair: SpotPair) -> Self {
        Self::Spot(pair)
    }
}

impl LinearContract {
    /// The asset P&L is in.
    fn settlement(&self) -> &str {
        match self {
            Self::Perpetual(contract) => &contract.terms().settlement,
            Self::Spot(pair) => pair.quote(),
        }
    }

    /// The signed notional of `quantity` at `price`.
    fn notional(&self, quantity: f64, price: f64) -> f64 {
        match self {
            Self::Perpetual(contract) => contract.notional(quantity, price),
            Self::Spot(_) => quantity * price,
        }
    }
}

/// A price and the time it was observed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkPrice {
    /// When the price was observed.
    pub time: Timestamp,
    /// The price, in the contract's quote asset.
    pub price: f64,
}

/// One execution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionFill {
    /// When it traded.
    pub time: Timestamp,
    /// The signed size, positive for a buy.
    pub quantity: f64,
    /// The price traded.
    pub price: f64,
    /// The fee paid, in the settlement asset. A rebate is negative.
    pub fee: f64,
    /// The fee paid out of the asset traded, for spot. It reduces the holding
    /// and is charged at the fill's price.
    pub base_fee: f64,
    /// Fair value when it traded, where known. Without it the fill's edge is
    /// unavailable, and its P&L is not.
    pub reference_price: Option<f64>,
    /// Its place among the fills and transfers at one time: the lower applies
    /// first. Where equal, fills apply in the order given and then transfers.
    pub sequence: i64,
}

impl PositionFill {
    /// The change in the position: the size traded less any fee taken from it.
    fn net_quantity(&self) -> f64 {
        self.quantity - self.base_fee
    }
}

/// A position moved in or out without a trade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionTransfer {
    /// When it moved.
    pub time: Timestamp,
    /// The signed size, positive when received.
    pub quantity: f64,
    /// The price it moved at. Use one price in both accounts.
    pub price: f64,
    /// The average entry price that comes with a size received. Without it,
    /// realised and unrealised P&L are unavailable. A size sent leaves at the
    /// position's own average entry.
    pub average_entry: Option<f64>,
    /// Its place among the fills and transfers at one time: the lower applies
    /// first. Where equal, fills apply in the order given and then transfers.
    pub sequence: i64,
}

/// Funding paid or received.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FundingPayment {
    /// When it was paid.
    pub time: Timestamp,
    /// The amount in the settlement asset, positive when received.
    pub amount: f64,
}

/// A fee charged on a position apart from any fill, such as a liquidation
/// penalty.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeePayment {
    /// When it was charged.
    pub time: Timestamp,
    /// The amount in the settlement asset, positive when paid, as a fill's
    /// fee is.
    pub amount: f64,
}

/// One position over a window: what it held at each end and what happened in
/// between.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionActivity {
    /// The caller's name for the position, unique within a report.
    pub label: String,
    /// The contract held.
    pub contract: LinearContract,
    /// The signed size at the start, before any event at that time.
    pub opening_quantity: f64,
    /// The signed size at the end.
    pub closing_quantity: f64,
    /// The mark at the start. Needed where the opening size is not zero.
    pub opening_mark: Option<MarkPrice>,
    /// The mark at the end. Needed where the closing size is not zero.
    pub closing_mark: Option<MarkPrice>,
    /// The average entry price of the opening size. Without it, realised and
    /// unrealised P&L are unavailable unless the position opened flat.
    pub opening_average_entry: Option<f64>,
    /// The fills.
    pub fills: Vec<PositionFill>,
    /// The transfers.
    pub transfers: Vec<PositionTransfer>,
    /// The funding payments, for a perpetual.
    pub funding: Vec<FundingPayment>,
    /// The fees charged apart from any fill.
    pub fees: Vec<FeePayment>,
}

/// Why a mark cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MarkFault {
    /// None was given.
    Missing,
    /// It is older than the greatest age allowed.
    Stale {
        /// Its age at the end of the window it marks.
        age: SignedDuration,
    },
    /// It was observed after the time it is used at.
    AfterValuation {
        /// When it was observed.
        observed: Timestamp,
    },
}

/// A mark a position needs and cannot use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkProblem {
    /// The position.
    pub label: String,
    /// The time the mark is needed at.
    pub at: Timestamp,
    /// What is wrong with it.
    pub fault: MarkFault,
}

impl fmt::Display for MarkProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}: ", self.label, self.at)?;
        match self.fault {
            MarkFault::Missing => write!(f, "no mark"),
            MarkFault::Stale { age } => write!(f, "mark is stale, {age:#} old"),
            MarkFault::AfterValuation { observed } => {
                write!(f, "mark was observed later, at {observed}")
            }
        }
    }
}

/// An intraday P&L that could not be produced.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum IntradayPnlError {
    /// The window does not end after it starts.
    EmptyWindow {
        /// The start given.
        start: Timestamp,
        /// The end given.
        end: Timestamp,
    },
    /// The greatest age allowed for a mark is negative.
    NegativeMarkAge {
        /// The age given.
        max_mark_age: SignedDuration,
    },
    /// Two positions carry one label.
    DuplicateLabel {
        /// The label repeated.
        label: String,
    },
    /// Two positions settle in different assets, which do not add up.
    MixedSettlement {
        /// The first position's settlement asset.
        expected: String,
        /// The asset that differs.
        found: String,
        /// The position it belongs to.
        label: String,
    },
    /// A size the contract refuses.
    Quantity {
        /// The position.
        label: String,
        /// The contract's reason.
        cause: PerpetualError,
    },
    /// An input that belongs to the other kind of contract: funding on spot,
    /// or a fee in the asset traded on a perpetual.
    NotForContract {
        /// The position.
        label: String,
        /// The input refused.
        input: &'static str,
        /// The kind of contract that takes no such input.
        contract: &'static str,
    },
    /// A price is not positive and finite, or an amount is not finite.
    InvalidNumber {
        /// The position.
        label: String,
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// A fill, transfer, funding payment or fee is outside the window.
    OutsideWindow {
        /// The position.
        label: String,
        /// When the event happened.
        time: Timestamp,
    },
    /// The opening size, fills and transfers do not give the closing size.
    Unreconciled {
        /// The position.
        label: String,
        /// The opening size plus the fills and transfers.
        expected: f64,
        /// The closing size given.
        closing: f64,
    },
    /// Marks are missing, stale or observed too late. Every one is listed.
    Marks(Vec<MarkProblem>),
}

impl fmt::Display for IntradayPnlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyWindow { start, end } => {
                write!(
                    f,
                    "the window must end after it starts, got {start} to {end}"
                )
            }
            Self::NegativeMarkAge { max_mark_age } => {
                write!(f, "max_mark_age must not be negative, got {max_mark_age:#}")
            }
            Self::DuplicateLabel { label } => {
                write!(
                    f,
                    "two positions are labelled {label}; each label must be unique"
                )
            }
            Self::MixedSettlement {
                expected,
                found,
                label,
            } => write!(
                f,
                "{label} settles in {found} and the positions before it in {expected}; explain \
                 each settlement asset separately"
            ),
            Self::Quantity { label, cause } => write!(f, "{label}: {cause}"),
            Self::NotForContract {
                label,
                input,
                contract,
            } => write!(
                f,
                "{label}: {input} does not apply to a {contract} position"
            ),
            Self::InvalidNumber {
                label,
                input,
                value,
            } => write!(f, "{label}: {input} is not valid, got {value}"),
            Self::OutsideWindow { label, time } => write!(
                f,
                "{label}: an event at {time} is outside the window, which includes its start and \
                 excludes its end"
            ),
            Self::Unreconciled {
                label,
                expected,
                closing,
            } => write!(
                f,
                "{label}: the opening quantity, fills and transfers give {expected}, but the closing \
                 quantity is {closing}"
            ),
            Self::Marks(problems) => {
                write!(f, "marks are unavailable")?;
                for (i, problem) in problems.iter().enumerate() {
                    write!(f, "{}{problem}", if i == 0 { ": " } else { "; " })?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for IntradayPnlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Quantity { cause, .. } => Some(cause),
            _ => None,
        }
    }
}

/// One fill's P&L, before its fee. A fee taken from the asset traded is not
/// part of the size measured.
#[derive(Clone, Debug, PartialEq)]
pub struct FillPnl {
    /// The position it belongs to.
    pub label: String,
    /// The fill.
    pub fill: PositionFill,
    /// Fair value less the price traded, on the signed size. `None` without a
    /// reference price.
    pub edge: Option<f64>,
    /// The market's move since the fill. `None` without a reference price.
    pub market_move: Option<f64>,
    /// The whole P&L: the edge and the move together.
    pub pnl: f64,
    /// The fee paid, in the settlement asset, including any taken from the
    /// asset traded at the fill's price.
    pub fee: f64,
}

/// One position's P&L.
///
/// `opening_move`, `fills`, `transfers`, `funding`, `fees` and `residual` sum
/// to `total`. So do `realised`, `unrealised_change`,
/// `unrealised_transferred`, `funding` and `fees`.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionPnl {
    /// The position.
    pub label: String,
    /// Closing value − opening value + net cash.
    pub total: f64,
    /// The opening size over the whole window's price move.
    pub opening_move: f64,
    /// The fills' P&L before fees.
    pub fills: f64,
    /// The part of `fills` that is edge. `None` where any fill has no
    /// reference price.
    pub fill_edge: Option<f64>,
    /// The part of `fills` that is the market's move since. `None` where any
    /// fill has no reference price.
    pub fill_move: Option<f64>,
    /// The market's move since each transfer, on the size transferred.
    pub transfers: f64,
    /// Funding, positive when received.
    pub funding: f64,
    /// Fees on fills and apart from them, as a contribution to P&L: negative
    /// when paid.
    pub fees: f64,
    /// The total less the lines above.
    pub residual: f64,
    /// P&L realised on reductions, at average cost and before fees. `None`
    /// where the opening average entry is unknown.
    pub realised: Option<f64>,
    /// The change in unrealised P&L, at average cost.
    pub unrealised_change: Option<f64>,
    /// The unrealised P&L that left with transfers, less what arrived with
    /// them.
    pub unrealised_transferred: Option<f64>,
    /// The average entry price of the closing size. `None` when flat or
    /// unknown.
    pub closing_average_entry: Option<f64>,
}

/// P&L between two UTC times: a row per position and a row per fill.
#[derive(Clone, Debug, PartialEq)]
pub struct IntradayPnl {
    /// The start of the window, inside it.
    pub start: Timestamp,
    /// The end of the window, outside it.
    pub end: Timestamp,
    /// The asset every amount is in. `None` where there are no positions.
    pub settlement: Option<String>,
    /// One row per position, in the order given.
    pub positions: Vec<PositionPnl>,
    /// One row per fill, by position and then by time.
    pub fills: Vec<FillPnl>,
}

impl IntradayPnl {
    /// The positions' totals summed.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.positions.iter().map(|p| p.total).sum()
    }

    /// The positions' residuals summed: round-off, for linear contracts.
    #[must_use]
    pub fn residual(&self) -> f64 {
        self.positions.iter().map(|p| p.residual).sum()
    }

    /// One row per position. An unavailable figure is `nan`.
    #[must_use]
    pub fn records(&self) -> Records {
        let number = |read: fn(&PositionPnl) -> f64| {
            Column::Number(self.positions.iter().map(read).collect())
        };
        Records::new(vec![
            (
                "label",
                Column::Text(self.positions.iter().map(|p| p.label.clone()).collect()),
            ),
            ("total", number(|p| p.total)),
            ("opening_move", number(|p| p.opening_move)),
            ("fills", number(|p| p.fills)),
            ("fill_edge", number(|p| p.fill_edge.unwrap_or(f64::NAN))),
            ("fill_move", number(|p| p.fill_move.unwrap_or(f64::NAN))),
            ("transfers", number(|p| p.transfers)),
            ("funding", number(|p| p.funding)),
            ("fees", number(|p| p.fees)),
            ("residual", number(|p| p.residual)),
            ("realised", number(|p| p.realised.unwrap_or(f64::NAN))),
            (
                "unrealised_change",
                number(|p| p.unrealised_change.unwrap_or(f64::NAN)),
            ),
            (
                "unrealised_transferred",
                number(|p| p.unrealised_transferred.unwrap_or(f64::NAN)),
            ),
            (
                "closing_average_entry",
                number(|p| p.closing_average_entry.unwrap_or(f64::NAN)),
            ),
        ])
    }

    /// One row per fill, its time as RFC 3339 text in UTC. An unavailable
    /// figure is `nan`.
    #[must_use]
    pub fn fill_records(&self) -> Records {
        let number =
            |read: fn(&FillPnl) -> f64| Column::Number(self.fills.iter().map(read).collect());
        Records::new(vec![
            (
                "label",
                Column::Text(self.fills.iter().map(|r| r.label.clone()).collect()),
            ),
            (
                "time",
                Column::Text(self.fills.iter().map(|r| r.fill.time.to_string()).collect()),
            ),
            ("quantity", number(|r| r.fill.quantity)),
            ("price", number(|r| r.fill.price)),
            ("edge", number(|r| r.edge.unwrap_or(f64::NAN))),
            ("market_move", number(|r| r.market_move.unwrap_or(f64::NAN))),
            ("pnl", number(|r| r.pnl)),
            ("fee", number(|r| r.fee)),
        ])
    }
}

/// Explains the P&L of `positions` from `start`, included, to `end`,
/// excluded.
///
/// A mark may be up to `max_mark_age` old at the time it is used and may not
/// come after it. A position that ends flat needs no closing mark: its moves
/// are then read to the price of the last fill or transfer, which changes how
/// the total splits and not the total.
///
/// # Errors
///
/// [`IntradayPnlError`] for an input that is invalid, for sizes that do not
/// reconcile, and for marks that cannot be used. No partial figure is given.
pub fn explain_intraday_pnl(
    positions: &[PositionActivity],
    start: Timestamp,
    end: Timestamp,
    max_mark_age: SignedDuration,
) -> Result<IntradayPnl, IntradayPnlError> {
    if end <= start {
        return Err(IntradayPnlError::EmptyWindow { start, end });
    }
    if max_mark_age.is_negative() {
        return Err(IntradayPnlError::NegativeMarkAge { max_mark_age });
    }
    let settlement = positions
        .first()
        .map(|p| p.contract.settlement().to_owned());
    let mut labels = HashSet::new();
    let mut problems = Vec::new();
    for position in positions {
        if !labels.insert(position.label.as_str()) {
            return Err(IntradayPnlError::DuplicateLabel {
                label: position.label.clone(),
            });
        }
        let found = position.contract.settlement();
        if let Some(expected) = &settlement
            && expected != found
        {
            return Err(IntradayPnlError::MixedSettlement {
                expected: expected.clone(),
                found: found.to_owned(),
                label: position.label.clone(),
            });
        }
        position.check(start, end)?;
        for (needed, mark, at) in [
            (
                position.opening_quantity != 0.0,
                position.opening_mark,
                start,
            ),
            (position.closing_quantity != 0.0, position.closing_mark, end),
        ] {
            if let Some(fault) = mark_fault(needed, mark, at, max_mark_age) {
                problems.push(MarkProblem {
                    label: position.label.clone(),
                    at,
                    fault,
                });
            }
        }
    }
    if !problems.is_empty() {
        return Err(IntradayPnlError::Marks(problems));
    }

    let mut report = IntradayPnl {
        start,
        end,
        settlement,
        positions: Vec::with_capacity(positions.len()),
        fills: Vec::new(),
    };
    for position in positions {
        let (row, fills) = position.explain();
        report.positions.push(row);
        report.fills.extend(fills);
    }
    Ok(report)
}

/// What is wrong with `mark` as the price at `at`. A mark that is not needed
/// is not read, so it has no fault.
fn mark_fault(
    needed: bool,
    mark: Option<MarkPrice>,
    at: Timestamp,
    max_mark_age: SignedDuration,
) -> Option<MarkFault> {
    if !needed {
        return None;
    }
    let Some(mark) = mark else {
        return Some(MarkFault::Missing);
    };
    let age = at.duration_since(mark.time);
    if age.is_negative() {
        Some(MarkFault::AfterValuation {
            observed: mark.time,
        })
    } else if age > max_mark_age {
        Some(MarkFault::Stale { age })
    } else {
        None
    }
}

impl PositionActivity {
    /// Checks everything but the marks' times.
    fn check(&self, start: Timestamp, end: Timestamp) -> Result<(), IntradayPnlError> {
        let quantity = |q: f64| match &self.contract {
            LinearContract::Perpetual(contract) => {
                contract
                    .check_quantity(q)
                    .map_err(|cause| IntradayPnlError::Quantity {
                        label: self.label.clone(),
                        cause,
                    })
            }
            LinearContract::Spot(_) if q.is_finite() => Ok(()),
            LinearContract::Spot(_) => Err(IntradayPnlError::InvalidNumber {
                label: self.label.clone(),
                input: "a quantity",
                value: q,
            }),
        };
        let number = |input: &'static str, value: f64, valid: bool| {
            if valid {
                Ok(())
            } else {
                Err(IntradayPnlError::InvalidNumber {
                    label: self.label.clone(),
                    input,
                    value,
                })
            }
        };
        let price = |input: &'static str, value: f64| {
            number(input, value, value.is_finite() && value > 0.0)
        };
        let inside = |time: Timestamp| {
            if (start..end).contains(&time) {
                Ok(())
            } else {
                Err(IntradayPnlError::OutsideWindow {
                    label: self.label.clone(),
                    time,
                })
            }
        };

        quantity(self.opening_quantity)?;
        quantity(self.closing_quantity)?;
        for (input, value) in [
            ("the opening mark", self.opening_mark.map(|m| m.price)),
            ("the closing mark", self.closing_mark.map(|m| m.price)),
            ("the opening average entry", self.opening_average_entry),
        ] {
            if let Some(value) = value {
                price(input, value)?;
            }
        }
        for fill in &self.fills {
            inside(fill.time)?;
            quantity(fill.quantity)?;
            price("a fill price", fill.price)?;
            number("a fill fee", fill.fee, fill.fee.is_finite())?;
            number("a fill base fee", fill.base_fee, fill.base_fee.is_finite())?;
            if let Some(reference) = fill.reference_price {
                price("a fill reference price", reference)?;
            }
        }
        for transfer in &self.transfers {
            inside(transfer.time)?;
            quantity(transfer.quantity)?;
            price("a transfer price", transfer.price)?;
            if let Some(entry) = transfer.average_entry {
                price("a transfer average entry", entry)?;
            }
        }
        for payment in &self.funding {
            inside(payment.time)?;
            number(
                "a funding amount",
                payment.amount,
                payment.amount.is_finite(),
            )?;
        }
        for fee in &self.fees {
            inside(fee.time)?;
            number("a fee amount", fee.amount, fee.amount.is_finite())?;
        }

        self.check_kind()?;
        let expected = self.opening_quantity + self.changes().sum::<f64>();
        if (expected - self.closing_quantity).abs() > self.dust() {
            return Err(IntradayPnlError::Unreconciled {
                label: self.label.clone(),
                expected,
                closing: self.closing_quantity,
            });
        }
        Ok(())
    }

    /// Refuses inputs that the kind of contract held does not take.
    fn check_kind(&self) -> Result<(), IntradayPnlError> {
        let not_for = |input, contract| {
            Err(IntradayPnlError::NotForContract {
                label: self.label.clone(),
                input,
                contract,
            })
        };
        match self.contract {
            LinearContract::Perpetual(_) => {
                if self.fills.iter().any(|f| f.base_fee != 0.0) {
                    return not_for("a base fee", "perpetual");
                }
            }
            LinearContract::Spot(_) => {
                if !self.funding.is_empty() {
                    return not_for("funding", "spot");
                }
            }
        }
        Ok(())
    }

    /// Every change in size, in no order of time.
    fn changes(&self) -> impl Iterator<Item = f64> + '_ {
        let fills = self.fills.iter().map(PositionFill::net_quantity);
        fills.chain(self.transfers.iter().map(|t| t.quantity))
    }

    /// The size below which a difference is round-off: decimal sizes such as
    /// 0.1 and 0.2 do not add up exactly in binary.
    fn dust(&self) -> f64 {
        let gross = self.opening_quantity.abs()
            + self.closing_quantity.abs()
            + self.changes().map(f64::abs).sum::<f64>();
        gross * 1e-12
    }

    /// The fills and transfers in order of time, then of sequence, then a
    /// fill first.
    fn events(&self) -> Vec<Event> {
        let fills = self.fills.iter().copied().map(Event::Fill);
        let transfers = self.transfers.iter().copied().map(Event::Transfer);
        let mut events: Vec<Event> = fills.chain(transfers).collect();
        events.sort_by_key(Event::order);
        events
    }

    /// The P&L of a position that passed [`check`](Self::check) and whose
    /// needed marks are usable.
    fn explain(&self) -> (PositionPnl, Vec<FillPnl>) {
        let notional = |quantity, price| self.contract.notional(quantity, price);
        // Folds from +0.0: an empty `sum` is −0.0, which a report would print.
        let sum = |values: &mut dyn Iterator<Item = f64>| values.fold(0.0, |a, b| a + b);
        let events = self.events();

        // A mark is read only where a size needs it, so an unusable mark
        // beside a flat end has no effect.
        let opening_price = self
            .opening_mark
            .filter(|_| self.opening_quantity != 0.0)
            .map_or(0.0, |m| m.price);
        let closing_price = if self.closing_quantity == 0.0 {
            events.last().map_or(opening_price, Event::price)
        } else {
            self.closing_mark.map_or(0.0, |m| m.price)
        };

        let rows: Vec<FillPnl> = events
            .iter()
            .filter_map(|event| match event {
                Event::Fill(fill) => Some(fill),
                Event::Transfer(_) => None,
            })
            .map(|fill| {
                let over = |from: f64, to: f64| notional(fill.net_quantity(), to - from);
                FillPnl {
                    label: self.label.clone(),
                    fill: *fill,
                    edge: fill.reference_price.map(|r| over(fill.price, r)),
                    market_move: fill.reference_price.map(|r| over(r, closing_price)),
                    pnl: over(fill.price, closing_price),
                    fee: fill.fee + notional(fill.base_fee, fill.price),
                }
            })
            .collect();

        // The total by the rule, from the sizes and cash as given.
        let funding = sum(&mut self.funding.iter().map(|p| p.amount));
        let charged = sum(&mut self.fees.iter().map(|p| p.amount));
        let traded = sum(&mut self
            .fills
            .iter()
            .map(|f| notional(f.quantity, f.price) + f.fee));
        let moved = sum(&mut self.transfers.iter().map(|t| notional(t.quantity, t.price)));
        let total = notional(self.closing_quantity, closing_price)
            - notional(self.opening_quantity, opening_price)
            - traded
            - moved
            - charged
            + funding;

        // The lines, each from its own price move.
        let opening_move = notional(self.opening_quantity, closing_price - opening_price);
        let fills = sum(&mut rows.iter().map(|r| r.pnl));
        let fees = 0.0 - sum(&mut rows.iter().map(|r| r.fee)) - charged;
        let transfers = sum(&mut self
            .transfers
            .iter()
            .map(|t| notional(t.quantity, closing_price - t.price)));
        let average = self.average_cost(&events, opening_price, closing_price);
        (
            PositionPnl {
                label: self.label.clone(),
                total,
                opening_move,
                fills,
                fill_edge: rows.iter().try_fold(0.0, |a, r| Some(a + r.edge?)),
                fill_move: rows.iter().try_fold(0.0, |a, r| Some(a + r.market_move?)),
                transfers,
                funding,
                fees,
                residual: total - (opening_move + fills + transfers + funding + fees),
                realised: average.as_ref().map(|a| a.realised),
                unrealised_change: average.as_ref().map(|a| a.unrealised_change),
                unrealised_transferred: average.as_ref().map(|a| a.unrealised_transferred),
                closing_average_entry: average.and_then(|a| a.closing_entry),
            },
            rows,
        )
    }

    /// Realised and unrealised P&L at average cost, or `None` where an average
    /// entry is needed and unknown.
    ///
    /// An increase averages into the entry and a reduction leaves it. A fill
    /// realises its reduction; a transfer carries it away unrealised. An event
    /// through zero does both: it closes the old side and opens the new one.
    fn average_cost(
        &self,
        events: &[Event],
        opening_price: f64,
        closing_price: f64,
    ) -> Option<AverageCost> {
        let notional = |quantity, price| self.contract.notional(quantity, price);
        let dust = self.dust();
        let mut quantity = self.opening_quantity;
        let mut entry = if quantity == 0.0 {
            0.0
        } else {
            self.opening_average_entry?
        };
        let opening_unrealised = notional(quantity, opening_price - entry);
        let mut realised = 0.0;
        let mut transferred = 0.0;
        for event in events {
            let change = event.quantity();
            let reduction = if quantity * change < 0.0 {
                change.abs().min(quantity.abs()).copysign(change)
            } else {
                0.0
            };
            let gain = notional(-reduction, event.price() - entry);
            let increase = change - reduction;
            let kept = quantity + reduction;
            let added_at = match event {
                Event::Fill(fill) => {
                    realised += gain;
                    fill.price
                }
                Event::Transfer(transfer) => {
                    transferred += gain;
                    if increase.abs() <= dust {
                        entry
                    } else {
                        let added_at = transfer.average_entry?;
                        transferred -= notional(increase, transfer.price - added_at);
                        added_at
                    }
                }
            };
            let after = kept + increase;
            if after.abs() <= dust {
                quantity = 0.0;
            } else {
                if increase != 0.0 {
                    entry = (kept * entry + increase * added_at) / after;
                }
                quantity = after;
            }
        }
        let flat = self.closing_quantity == 0.0;
        let closing_unrealised = if flat {
            0.0
        } else {
            notional(self.closing_quantity, closing_price - entry)
        };
        Some(AverageCost {
            realised,
            unrealised_change: closing_unrealised - opening_unrealised,
            unrealised_transferred: transferred,
            closing_entry: (!flat).then_some(entry),
        })
    }
}

/// A change in size at a price.
#[derive(Clone, Copy)]
enum Event {
    Fill(PositionFill),
    Transfer(PositionTransfer),
}

impl Event {
    fn order(&self) -> (Timestamp, i64) {
        match self {
            Self::Fill(fill) => (fill.time, fill.sequence),
            Self::Transfer(transfer) => (transfer.time, transfer.sequence),
        }
    }

    fn quantity(&self) -> f64 {
        match self {
            Self::Fill(fill) => fill.net_quantity(),
            Self::Transfer(transfer) => transfer.quantity,
        }
    }

    fn price(&self) -> f64 {
        match self {
            Self::Fill(fill) => fill.price,
            Self::Transfer(transfer) => transfer.price,
        }
    }
}

/// A position's P&L at average cost.
struct AverageCost {
    realised: f64,
    unrealised_change: f64,
    unrealised_transferred: f64,
    closing_entry: Option<f64>,
}
