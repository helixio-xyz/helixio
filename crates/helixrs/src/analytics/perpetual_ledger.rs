//! A perpetual position's balances, replayed from its events.
//!
//! A [`PerpetualLedger`] holds one position's size, prices and cash at one
//! time. [`PerpetualLedger::replay`] applies events and gives the ledger at a
//! later time. The caller supplies every price, and nothing here names a venue
//! or holds its rules.
//!
//! The position is in a linear, inverse or quanto contract. Amounts are in the
//! asset it settles in, cash and fees included. The average entry and
//! settlement price of an inverse contract are harmonic averages, which keep
//! its P&L.
//!
//! # Two prices
//!
//! The average entry is what the size held was traded at. The settlement price
//! is what its P&L was last paid up to. A settlement moves the second and
//! leaves the first, so P&L already in cash is not paid again and the entry is
//! not lost.
//!
//! # Settling
//!
//! An event with a settlement price settles first: accrued funding and the P&L
//! of the whole size held, up to that price, move to cash. The event then
//! applies. A venue that settles before it changes a size states the price on
//! the trade; one that settles for a withdrawal states it on the cash movement.
//!
//! Without a settlement price a trade pays only the P&L of the size it closes,
//! and funding stays accrued until something settles it, even once the
//! position is flat.
//!
//! # Funding
//!
//! What has accrued and is not paid is `pending_funding`, what was paid is
//! [`funding_history`](PerpetualLedger::funding_history), and the two together
//! are [`cumulative_funding`](PerpetualLedger::cumulative_funding). What may
//! accrue later is [`project_funding`](PerpetualLedger::project_funding), which
//! is in none of them. A flat position accrues nothing, and funding stated for
//! one is refused.
//!
//! # Duplicates
//!
//! Every event has an identifier. One already applied, in this replay or an
//! earlier one, is ignored if it is the same event and refused if it is not.
//!
//! # Windows
//!
//! A replay includes its start and excludes its end, as in
//! [`explain_intraday_pnl`](crate::explain_intraday_pnl).

use std::collections::HashMap;
use std::fmt;

use jiff::Timestamp;

use crate::analytics::funding::{
    FundingAccrual, FundingError, FundingSource, Held, SourceBook, accrue_held,
};
use crate::analytics::intraday::FundingPayment;
use crate::instruments::perpetual::{PerpetualContract, PerpetualError};
use crate::market::frame::{Column, Records};

/// What happened to a position.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum LedgerEventKind {
    /// A trade. It may increase, reduce or reverse the position.
    Trade {
        /// The signed size, positive for a buy.
        quantity: f64,
        /// The price traded.
        price: f64,
        /// The fee paid. A rebate is negative.
        fee: f64,
    },
    /// A forced trade. It must reduce the position, and cannot reverse it.
    Liquidation {
        /// The signed size, the opposite sign to the size held.
        quantity: f64,
        /// The price traded.
        price: f64,
        /// The fee and any penalty paid.
        fee: f64,
    },
    /// A trade of the whole size held.
    Close {
        /// The price traded.
        price: f64,
        /// The fee paid. A rebate is negative.
        fee: f64,
    },
    /// A size moved in or out without a trade. It pays no cash. What is
    /// unsettled on a size sent leaves with it.
    Transfer {
        /// The signed size, positive when received.
        quantity: f64,
        /// The price it moved at. Use one price in both accounts.
        price: f64,
        /// The average entry that comes with a size received.
        average_entry: Option<f64>,
        /// The settlement price that comes with a size received.
        received_settlement_price: Option<f64>,
    },
    /// Accrued funding and P&L paid with no other change. It needs the event's
    /// settlement price.
    Settlement,
    /// Cash paid in, positive, or withdrawn, negative. It is not P&L.
    Cash {
        /// The amount.
        amount: f64,
    },
    /// Funding paid as a stated amount, positive when received, for a position
    /// whose funding is not accrued here.
    Funding {
        /// The amount.
        amount: f64,
    },
    /// A fee apart from any trade, positive when paid.
    Fee {
        /// The amount.
        amount: f64,
    },
    /// Interest on what was borrowed to hold the position, positive when paid.
    Borrowing {
        /// The amount.
        amount: f64,
    },
    /// Collateral other than cash moved in, positive, or out, at its value in
    /// the settlement asset. It changes neither cash nor P&L.
    Collateral {
        /// The value moved.
        amount: f64,
    },
}

impl LedgerEventKind {
    /// Its name in [`PerpetualLedger::records`].
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Trade { .. } => "trade",
            Self::Liquidation { .. } => "liquidation",
            Self::Close { .. } => "close",
            Self::Transfer { .. } => "transfer",
            Self::Settlement => "settlement",
            Self::Cash { .. } => "cash",
            Self::Funding { .. } => "funding",
            Self::Fee { .. } => "fee",
            Self::Borrowing { .. } => "borrowing",
            Self::Collateral { .. } => "collateral",
        }
    }

    pub(super) fn changes_size(&self) -> bool {
        matches!(
            self,
            Self::Trade { .. }
                | Self::Liquidation { .. }
                | Self::Close { .. }
                | Self::Transfer { .. }
        )
    }
}

/// One event of one position.
#[derive(Clone, Debug, PartialEq)]
pub struct LedgerEvent {
    /// The caller's identifier, unique within the position.
    pub id: String,
    /// When it happened.
    pub time: Timestamp,
    /// Its place among the events at one time: the lower applies first. Where
    /// equal, events apply in the order given.
    pub sequence: i64,
    /// The price the size held settles at before the event applies, where it
    /// does.
    pub settlement_price: Option<f64>,
    /// What happened.
    pub kind: LedgerEventKind,
}

/// A position's size, prices and cash. Amounts are in the settlement asset.
///
/// Every field from `trading_settled` on is a running total from the opening
/// balance. `cash` is its opening value plus `trading_settled`,
/// `funding_settled` and `cash_moved` less `fees` and `borrowing`, each since
/// the opening.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LedgerBalance {
    /// The signed size held, positive for long.
    pub quantity: f64,
    /// The average price the size held was traded at. `None` when flat.
    pub average_entry: Option<f64>,
    /// The price the P&L of the size held was last paid up to, averaged where
    /// parts of the size differ. `None` when flat.
    pub settlement_price: Option<f64>,
    /// Funding accrued and not yet settled, positive when owed to the position.
    pub pending_funding: f64,
    /// The settled cash.
    pub cash: f64,
    /// Trading P&L paid into cash, before fees.
    pub trading_settled: f64,
    /// Funding paid into cash, positive when received.
    pub funding_settled: f64,
    /// Fees paid, positive when paid.
    pub fees: f64,
    /// Cash paid in less cash withdrawn.
    pub cash_moved: f64,
    /// Interest paid on borrowing, positive when paid.
    pub borrowing: f64,
    /// The value of collateral other than cash moved in less that moved out,
    /// each at the time it moved. It is no part of `cash`.
    pub collateral_moved: f64,
    /// Unsettled P&L that left with transfers, less what arrived with them.
    pub unsettled_transferred: f64,
    /// P&L on sizes closed by trades, measured from the average entry and
    /// before fees. It differs from `trading_settled`, which also counts P&L
    /// settled on a size still held.
    pub realised: f64,
}

/// One event as it was applied.
#[derive(Clone, Debug, PartialEq)]
pub struct LedgerEntry {
    /// The event.
    pub event: LedgerEvent,
    /// The change in size.
    pub change: f64,
    /// Trading P&L paid into cash, by the settlement and the trade together.
    pub trading: f64,
    /// Funding paid into cash.
    pub funding: f64,
    /// The fee paid.
    pub fee: f64,
    /// Cash paid in or withdrawn.
    pub cash_moved: f64,
    /// Interest paid on borrowing.
    pub borrowing: f64,
    /// The value of collateral other than cash moved.
    pub collateral_moved: f64,
    /// The size after the event.
    pub quantity: f64,
    /// The average entry after the event.
    pub average_entry: Option<f64>,
    /// The settlement price after the event.
    pub settlement_price: Option<f64>,
    /// The cash after the event.
    pub cash: f64,
}

/// One perpetual position's balances at one time, and the events that gave
/// them.
#[derive(Clone, Debug, PartialEq)]
pub struct PerpetualLedger {
    contract: PerpetualContract,
    time: Timestamp,
    /// What it opened with, and when.
    opened: (Timestamp, LedgerBalance),
    balance: LedgerBalance,
    entries: Vec<LedgerEntry>,
    /// The largest size since the position was last flat, which sets what is
    /// round-off.
    peak: f64,
}

/// A replay that was refused. The ledger it started from is unchanged.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LedgerError {
    /// An opening balance with a number that is not finite, or a size held
    /// without a positive average entry and settlement price.
    Opening {
        /// The input refused.
        input: &'static str,
    },
    /// The replay does not end after the ledger's time.
    EmptyWindow {
        /// The ledger's time.
        start: Timestamp,
        /// The end given.
        end: Timestamp,
    },
    /// An event has a blank identifier.
    BlankId {
        /// When the event happened.
        time: Timestamp,
    },
    /// A number that is not finite, or outside what it may be.
    InvalidNumber {
        /// The event.
        id: String,
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// A size the contract refuses.
    Quantity {
        /// The event, or `None` for the opening balance.
        id: Option<String>,
        /// The contract's reason.
        cause: PerpetualError,
    },
    /// Two different events carry one identifier.
    ConflictingEvent {
        /// The identifier.
        id: String,
    },
    /// A new event is before the ledger's time, or not before the replay's end.
    OutsideWindow {
        /// The event.
        id: String,
        /// When it happened.
        time: Timestamp,
    },
    /// A settlement with no settlement price, or a size received with no
    /// average entry or settlement price.
    MissingPrice {
        /// The event.
        id: String,
        /// The price missing.
        input: &'static str,
    },
    /// A close with nothing held, or a liquidation that does not reduce the
    /// size held.
    NothingToReduce {
        /// The event.
        id: String,
        /// The size held.
        held: f64,
    },
    /// A funding amount is stated and funding is accrued too, which would pay
    /// it twice.
    FundingTwice {
        /// The event.
        id: String,
    },
    /// A funding amount is stated for a position that is flat, as after its
    /// close.
    FundingWhenFlat {
        /// The event.
        id: String,
    },
    /// Funding that could not be accrued.
    Funding(FundingError),
}

impl fmt::Display for LedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opening { input } => write!(f, "the opening {input} is missing or not valid"),
            Self::EmptyWindow { start, end } => write!(
                f,
                "the replay must end after the ledger's time, got {start} to {end}"
            ),
            Self::BlankId { time } => write!(f, "the event at {time} has a blank id"),
            Self::InvalidNumber { id, input, value } => {
                write!(f, "event {id}: {input} is not valid, got {value}")
            }
            Self::Quantity { id, cause } => match id {
                Some(id) => write!(f, "event {id}: {cause}"),
                None => write!(f, "the opening balance: {cause}"),
            },
            Self::ConflictingEvent { id } => {
                write!(f, "event {id} is given twice with different details")
            }
            Self::OutsideWindow { id, time } => write!(
                f,
                "event {id} at {time} is outside the replay, which includes the ledger's time and \
                 excludes its end"
            ),
            Self::MissingPrice { id, input } => write!(f, "event {id} needs {input}"),
            Self::NothingToReduce { id, held } => {
                write!(f, "event {id} does not reduce the size held, {held}")
            }
            Self::FundingTwice { id } => write!(
                f,
                "event {id} states a funding amount while funding is accrued from rates or an \
                 index; give one or the other"
            ),
            Self::FundingWhenFlat { id } => write!(
                f,
                "event {id} states funding while no size is held; funding owed at a close belongs \
                 before it"
            ),
            Self::Funding(cause) => write!(f, "{cause}"),
        }
    }
}

impl std::error::Error for LedgerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Quantity { cause, .. } => Some(cause),
            Self::Funding(cause) => Some(cause),
            _ => None,
        }
    }
}

impl LedgerEvent {
    /// Refuses what no position could take, whatever it holds.
    fn check(&self, contract: &PerpetualContract) -> Result<(), LedgerError> {
        let number = |input, value: f64, valid: bool| {
            if value.is_finite() && valid {
                Ok(())
            } else {
                Err(LedgerError::InvalidNumber {
                    id: self.id.clone(),
                    input,
                    value,
                })
            }
        };
        let price = |input, value: f64| number(input, value, value > 0.0);
        let size = |quantity: f64| {
            number("the quantity", quantity, quantity != 0.0)?;
            contract
                .check_quantity(quantity)
                .map_err(|cause| LedgerError::Quantity {
                    id: Some(self.id.clone()),
                    cause,
                })
        };
        if self.id.trim().is_empty() {
            return Err(LedgerError::BlankId { time: self.time });
        }
        if let Some(value) = self.settlement_price {
            price("the settlement price", value)?;
        }
        match self.kind {
            LedgerEventKind::Trade {
                quantity,
                price: traded,
                fee,
            }
            | LedgerEventKind::Liquidation {
                quantity,
                price: traded,
                fee,
            } => {
                size(quantity)?;
                price("the price", traded)?;
                number("the fee", fee, true)
            }
            LedgerEventKind::Close { price: traded, fee } => {
                price("the price", traded)?;
                number("the fee", fee, true)
            }
            LedgerEventKind::Transfer {
                quantity,
                price: moved,
                average_entry,
                received_settlement_price,
            } => {
                size(quantity)?;
                price("the price", moved)?;
                price("the average entry", average_entry.unwrap_or(moved))?;
                price(
                    "the received settlement price",
                    received_settlement_price.unwrap_or(moved),
                )
            }
            LedgerEventKind::Settlement if self.settlement_price.is_none() => {
                Err(LedgerError::MissingPrice {
                    id: self.id.clone(),
                    input: "a settlement price",
                })
            }
            LedgerEventKind::Settlement => Ok(()),
            LedgerEventKind::Cash { amount }
            | LedgerEventKind::Funding { amount }
            | LedgerEventKind::Fee { amount }
            | LedgerEventKind::Borrowing { amount }
            | LedgerEventKind::Collateral { amount } => number("the amount", amount, true),
        }
    }
}

impl PerpetualLedger {
    /// A ledger at `time`, before any event at that time. Use
    /// `LedgerBalance::default()` for a position that starts flat with no cash.
    ///
    /// # Errors
    ///
    /// [`LedgerError`] for a number that is not finite, a size the contract
    /// refuses, or a size held without its average entry and settlement price.
    pub fn new(
        contract: impl Into<PerpetualContract>,
        time: Timestamp,
        opening: LedgerBalance,
    ) -> Result<Self, LedgerError> {
        let contract = contract.into();
        contract
            .check_quantity(opening.quantity)
            .map_err(|cause| LedgerError::Quantity { id: None, cause })?;
        for (input, value) in [
            ("pending funding", opening.pending_funding),
            ("cash", opening.cash),
            ("trading settled", opening.trading_settled),
            ("funding settled", opening.funding_settled),
            ("fees", opening.fees),
            ("cash moved", opening.cash_moved),
            ("borrowing", opening.borrowing),
            ("collateral moved", opening.collateral_moved),
            ("unsettled transferred", opening.unsettled_transferred),
            ("realised", opening.realised),
        ] {
            if !value.is_finite() {
                return Err(LedgerError::Opening { input });
            }
        }
        let mut balance = opening;
        if balance.quantity == 0.0 {
            balance.average_entry = None;
            balance.settlement_price = None;
        } else {
            for (input, price) in [
                ("average entry", balance.average_entry),
                ("settlement price", balance.settlement_price),
            ] {
                if !price.is_some_and(|p| p.is_finite() && p > 0.0) {
                    return Err(LedgerError::Opening { input });
                }
            }
        }
        Ok(Self {
            contract,
            time,
            opened: (time, balance),
            balance,
            entries: Vec::new(),
            peak: opening.quantity.abs(),
        })
    }

    /// The contract held.
    #[must_use]
    pub fn contract(&self) -> &PerpetualContract {
        &self.contract
    }

    /// The time the balances are at. An event at this time is not yet applied
    /// unless it is in [`entries`](Self::entries).
    #[must_use]
    pub fn time(&self) -> Timestamp {
        self.time
    }

    /// The balances.
    #[must_use]
    pub fn balance(&self) -> &LedgerBalance {
        &self.balance
    }

    /// The events applied, in the order they applied.
    #[must_use]
    pub fn entries(&self) -> &[LedgerEntry] {
        &self.entries
    }

    /// Whether `later` is this ledger replayed further, or this ledger itself.
    pub(crate) fn leads_to(&self, later: &Self) -> bool {
        self.contract == later.contract
            && self.opened == later.opened
            && self.time <= later.time
            && later.entries.starts_with(&self.entries)
    }

    /// The funding paid, one payment per event that paid any, in the order they
    /// applied. It covers the events in [`entries`](Self::entries).
    #[must_use]
    pub fn funding_history(&self) -> Vec<FundingPayment> {
        self.entries
            .iter()
            .filter(|entry| entry.funding != 0.0)
            .map(|entry| FundingPayment {
                time: entry.event.time,
                amount: entry.funding,
            })
            .collect()
    }

    /// Funding settled and pending together, positive when received.
    #[must_use]
    pub fn cumulative_funding(&self) -> f64 {
        self.balance.funding_settled + self.balance.pending_funding
    }

    /// What the size held would accrue from the ledger's time to `end` under
    /// `funding`, paid at each of `payments`, if the size never changed. It
    /// opens at zero: what is pending now is not in it. A flat position projects
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`LedgerError`] where `end` is not after the ledger's time, a payment is
    /// outside the projection, or the funding cannot be accrued.
    pub fn project_funding(
        &self,
        funding: FundingSource<'_>,
        payments: &[Timestamp],
        end: Timestamp,
    ) -> Result<FundingAccrual, LedgerError> {
        if end <= self.time {
            return Err(LedgerError::EmptyWindow {
                start: self.time,
                end,
            });
        }
        let held = Held::steady(
            self.contract.settlement(),
            self.contract.funding_multiplier(),
            self.balance.quantity,
        );
        SourceBook::read(funding, self.contract.is_inverse())
            .and_then(|book| accrue_held(&held, &book, payments, 0.0, self.time, end))
            .map_err(LedgerError::Funding)
    }

    /// The P&L of the size held from its settlement price to `mark`: what a
    /// settlement there would pay, funding apart.
    #[must_use]
    pub fn unsettled(&self, mark: f64) -> f64 {
        self.gain(self.balance.settlement_price, mark)
    }

    /// The P&L of the size held from its average entry to `mark`. Part of it
    /// may be settled already.
    #[must_use]
    pub fn unrealised(&self, mark: f64) -> f64 {
        self.gain(self.balance.average_entry, mark)
    }

    /// Cash, accrued funding and unsettled P&L at `mark` together.
    #[must_use]
    pub fn equity(&self, mark: f64) -> f64 {
        self.balance.cash + self.balance.pending_funding + self.unsettled(mark)
    }

    fn gain(&self, from: Option<f64>, to: f64) -> f64 {
        from.map_or(0.0, |from| {
            self.contract.gain(self.balance.quantity, from, to) + 0.0
        })
    }

    /// The ledger at `end`, after `events` in any order.
    ///
    /// Funding accrues from `funding` on the size held between events, and none
    /// accrues while the position is flat. An index needs a level at the
    /// ledger's time, at `end`, and at each event that settles or changes the
    /// size, wherever a size is held on either side. Without a source, state
    /// funding as [`LedgerEventKind::Funding`] events.
    ///
    /// # Errors
    ///
    /// [`LedgerError`] for an invalid or conflicting event, a new event outside
    /// the replay, or funding that cannot be accrued.
    pub fn replay(
        &self,
        events: &[LedgerEvent],
        funding: Option<FundingSource<'_>>,
        end: Timestamp,
    ) -> Result<Self, LedgerError> {
        if end <= self.time {
            return Err(LedgerError::EmptyWindow {
                start: self.time,
                end,
            });
        }
        let book = funding
            .map(|source| SourceBook::read(source, self.contract.is_inverse()))
            .transpose()
            .map_err(LedgerError::Funding)?;
        let new = self.new_events(events, end)?;

        let mut next = self.clone();
        for event in new {
            if book.is_some() && matches!(event.kind, LedgerEventKind::Funding { .. }) {
                return Err(LedgerError::FundingTwice {
                    id: event.id.clone(),
                });
            }
            if event.settlement_price.is_some() || event.kind.changes_size() {
                next.accrue(book.as_ref(), event.time)?;
            }
            next.apply(event)?;
        }
        next.accrue(book.as_ref(), end)?;
        Ok(next)
    }

    /// The events not applied before, checked and in order.
    fn new_events<'a>(
        &self,
        events: &'a [LedgerEvent],
        end: Timestamp,
    ) -> Result<Vec<&'a LedgerEvent>, LedgerError> {
        let mut seen: HashMap<&str, &LedgerEvent> = self
            .entries
            .iter()
            .map(|entry| (entry.event.id.as_str(), &entry.event))
            .collect();
        let mut new = Vec::new();
        for event in events {
            event.check(&self.contract)?;
            if let Some(&first) = seen.get(event.id.as_str()) {
                if first != event {
                    return Err(LedgerError::ConflictingEvent {
                        id: event.id.clone(),
                    });
                }
                continue;
            }
            if !(self.time..end).contains(&event.time) {
                return Err(LedgerError::OutsideWindow {
                    id: event.id.clone(),
                    time: event.time,
                });
            }
            seen.insert(&event.id, event);
            new.push(event);
        }
        new.sort_by_key(|event| (event.time, event.sequence));
        Ok(new)
    }

    /// Accrues funding on the size held up to `to`.
    fn accrue(&mut self, book: Option<&SourceBook>, to: Timestamp) -> Result<(), LedgerError> {
        if let Some(book) = book
            && self.balance.quantity != 0.0
            && to > self.time
        {
            let per_unit = book.over(self.time, to).map_err(LedgerError::Funding)?;
            self.balance.pending_funding -=
                self.balance.quantity * self.contract.funding_multiplier() * per_unit;
        }
        self.time = to;
        Ok(())
    }

    fn apply(&mut self, event: &LedgerEvent) -> Result<(), LedgerError> {
        let before = self.balance;
        if let Some(price) = event.settlement_price {
            self.settle(price);
        }
        let held = self.balance.quantity;
        let refused = || {
            Err(LedgerError::NothingToReduce {
                id: event.id.clone(),
                held,
            })
        };
        match event.kind {
            LedgerEventKind::Trade {
                quantity,
                price,
                fee,
            } => {
                self.trade(quantity, price);
                self.charge(fee);
            }
            LedgerEventKind::Liquidation {
                quantity,
                price,
                fee,
            } => {
                let dust = self.dust(quantity);
                if held * quantity >= 0.0 || quantity.abs() > held.abs() + dust {
                    return refused();
                }
                self.trade(quantity, price);
                self.charge(fee);
            }
            LedgerEventKind::Close { price, fee } => {
                if held == 0.0 {
                    return refused();
                }
                self.trade(-held, price);
                self.charge(fee);
            }
            LedgerEventKind::Transfer {
                quantity,
                price,
                average_entry,
                received_settlement_price,
            } => self.transfer(
                &event.id,
                quantity,
                price,
                average_entry,
                received_settlement_price,
            )?,
            LedgerEventKind::Settlement => {}
            LedgerEventKind::Cash { amount } => {
                self.balance.cash += amount;
                self.balance.cash_moved += amount;
            }
            LedgerEventKind::Funding { amount } => {
                if held == 0.0 {
                    return Err(LedgerError::FundingWhenFlat {
                        id: event.id.clone(),
                    });
                }
                self.pay_funding(amount);
            }
            LedgerEventKind::Fee { amount } => self.charge(amount),
            LedgerEventKind::Borrowing { amount } => {
                self.balance.cash -= amount;
                self.balance.borrowing += amount;
            }
            LedgerEventKind::Collateral { amount } => self.balance.collateral_moved += amount,
        }
        let after = self.balance;
        self.entries.push(LedgerEntry {
            event: event.clone(),
            change: after.quantity - before.quantity,
            trading: after.trading_settled - before.trading_settled,
            funding: after.funding_settled - before.funding_settled,
            fee: after.fees - before.fees,
            cash_moved: after.cash_moved - before.cash_moved,
            borrowing: after.borrowing - before.borrowing,
            collateral_moved: after.collateral_moved - before.collateral_moved,
            quantity: after.quantity,
            average_entry: after.average_entry,
            settlement_price: after.settlement_price,
            cash: after.cash,
        });
        Ok(())
    }

    /// Pays accrued funding and the P&L of the size held up to `price`.
    fn settle(&mut self, price: f64) {
        self.pay_trading(self.unsettled(price));
        if self.balance.quantity != 0.0 {
            self.balance.settlement_price = Some(price);
        }
        let funding = std::mem::take(&mut self.balance.pending_funding);
        self.pay_funding(funding);
    }

    fn trade(&mut self, quantity: f64, price: f64) {
        let split = self.split(quantity);
        let gain = self.closing_gain(split, price);
        self.pay_trading(gain.settled);
        self.balance.realised += gain.entry;
        self.resize(quantity, split, Basis::at(price));
    }

    /// Moves a size in or out at `price`, with what is unsettled on it.
    fn transfer(
        &mut self,
        id: &str,
        quantity: f64,
        price: f64,
        average_entry: Option<f64>,
        received_settlement_price: Option<f64>,
    ) -> Result<(), LedgerError> {
        let split = self.split(quantity);
        let received = if split.increase == 0.0 {
            Basis::at(price)
        } else {
            let needed = |given: Option<f64>, input| {
                given.ok_or_else(|| LedgerError::MissingPrice {
                    id: id.to_owned(),
                    input,
                })
            };
            Basis {
                entry: needed(average_entry, "the average entry of the size received")?,
                settled: needed(
                    received_settlement_price,
                    "the settlement price of the size received",
                )?,
            }
        };
        self.balance.unsettled_transferred += self.closing_gain(split, price).settled
            - self.contract.gain(split.increase, received.settled, price);
        self.resize(quantity, split, received);
        Ok(())
    }

    fn pay_trading(&mut self, amount: f64) {
        self.balance.cash += amount;
        self.balance.trading_settled += amount;
    }

    fn pay_funding(&mut self, amount: f64) {
        self.balance.cash += amount;
        self.balance.funding_settled += amount;
    }

    fn charge(&mut self, fee: f64) {
        self.balance.cash -= fee;
        self.balance.fees += fee;
    }

    /// The size below which a difference is round-off: decimal sizes such as
    /// 0.1 and 0.2 do not add up exactly in binary.
    fn dust(&self, change: f64) -> f64 {
        self.peak.max(change.abs()) * 1e-12
    }

    fn split(&self, change: f64) -> Split {
        let held = self.balance.quantity;
        if (held + change).abs() <= self.dust(change) {
            return Split {
                closed: held,
                increase: 0.0,
            };
        }
        let closed = if held * change < 0.0 {
            change.abs().min(held.abs()).copysign(held)
        } else {
            0.0
        };
        Split {
            closed,
            increase: change + closed,
        }
    }

    /// The P&L at `price` of the size closed, from each of its two prices.
    fn closing_gain(&self, split: Split, price: f64) -> Basis {
        let gain = |from: Option<f64>| {
            from.map_or(0.0, |from| self.contract.gain(split.closed, from, price))
        };
        Basis {
            entry: gain(self.balance.average_entry),
            settled: gain(self.balance.settlement_price),
        }
    }

    /// Changes the size, averaging what is added into both prices.
    fn resize(&mut self, change: f64, split: Split, added: Basis) {
        let kept = self.balance.quantity - split.closed;
        let after = kept + split.increase;
        if after == 0.0 {
            self.balance.quantity = 0.0;
            self.balance.average_entry = None;
            self.balance.settlement_price = None;
            self.peak = 0.0;
            return;
        }
        if split.increase != 0.0 {
            let average = |old: Option<f64>, new: f64| match old {
                Some(old) if kept != 0.0 => {
                    Some(self.contract.average(kept, old, split.increase, new))
                }
                _ => Some(new),
            };
            self.balance.average_entry = average(self.balance.average_entry, added.entry);
            self.balance.settlement_price = average(self.balance.settlement_price, added.settled);
        }
        self.balance.quantity = after;
        self.peak = self.peak.max(after.abs()).max(change.abs());
    }

    /// One row per event applied, amounts positive when received except `fee`
    /// and `borrowing`, which are positive when paid. `quantity`, the prices and `cash` are after
    /// the event. A price is `nan` when flat.
    #[must_use]
    pub fn records(&self) -> Records {
        let column =
            |read: fn(&LedgerEntry) -> f64| Column::Number(self.entries.iter().map(read).collect());
        let text = |read: fn(&LedgerEntry) -> String| {
            Column::Text(self.entries.iter().map(read).collect())
        };
        Records::new(vec![
            ("time", text(|e| e.event.time.to_string())),
            ("id", text(|e| e.event.id.clone())),
            ("kind", text(|e| e.event.kind.name().to_owned())),
            ("change", column(|e| e.change)),
            ("trading", column(|e| e.trading)),
            ("funding", column(|e| e.funding)),
            ("fee", column(|e| e.fee)),
            ("cash_moved", column(|e| e.cash_moved)),
            ("quantity", column(|e| e.quantity)),
            (
                "average_entry",
                column(|e| e.average_entry.unwrap_or(f64::NAN)),
            ),
            (
                "settlement_price",
                column(|e| e.settlement_price.unwrap_or(f64::NAN)),
            ),
            ("cash", column(|e| e.cash)),
            ("borrowing", column(|e| e.borrowing)),
            ("collateral_moved", column(|e| e.collateral_moved)),
        ])
    }
}

/// A change in size, as the part of the held size it closes and the part it
/// adds. Both are signed.
#[derive(Clone, Copy)]
struct Split {
    closed: f64,
    increase: f64,
}

/// The two prices of a size, or an amount measured from each.
#[derive(Clone, Copy)]
struct Basis {
    entry: f64,
    settled: f64,
}

impl Basis {
    fn at(price: f64) -> Self {
        Self {
            entry: price,
            settled: price,
        }
    }
}
