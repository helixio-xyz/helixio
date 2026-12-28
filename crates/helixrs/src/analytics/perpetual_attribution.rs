//! What each perpetual trade earned, and how that compares with a venue's
//! statement of the subaccount that holds them.
//!
//! A trade here is one [`PerpetualLedger`]: a position with its increases,
//! reductions, settlements and close. [`attribute_perpetual`] splits its P&L
//! between two of its ledgers. [`reconcile_subaccount`] sums the trades of one
//! subaccount, compares each figure with the statement, and keeps the trades.
//!
//! # P&L and movements
//!
//! P&L is trading, funding, fees and borrowing. Cash and collateral moved in or
//! out are shown beside it and are no part of it.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use jiff::Timestamp;

use crate::analytics::perpetual_ledger::PerpetualLedger;
use crate::market::frame::{Column, Records};

/// One trade's P&L and movements between two times, in the settlement asset.
/// Fees and borrowing are positive when paid, and the rest when received.
///
/// `closing_cash` is `opening_cash` plus `trading_settled`, `funding_settled`
/// and `cash_moved` less `fees` and `borrowing`.
#[derive(Clone, Debug, PartialEq)]
pub struct TradeAttribution {
    /// The caller's name for the trade.
    pub trade: String,
    /// The instrument, as the venue's statement names it.
    pub instrument: String,
    /// The asset every amount is in.
    pub settlement: String,
    /// The time it opens at.
    pub start: Timestamp,
    /// The time it closes at.
    pub end: Timestamp,
    /// The signed size at the end.
    pub quantity: f64,
    /// Trading P&L paid into cash.
    pub trading_settled: f64,
    /// Trading P&L earned and not paid: the change in unsettled P&L, with what
    /// left in transfers added back.
    pub trading_unsettled: f64,
    /// Funding paid into cash.
    pub funding_settled: f64,
    /// The change in funding accrued and not paid.
    pub funding_unsettled: f64,
    /// Funding accrued and not paid at the end.
    pub pending_funding: f64,
    /// Fees paid.
    pub fees: f64,
    /// Interest paid on borrowing.
    pub borrowing: f64,
    /// Cash paid in less cash withdrawn. It is not P&L.
    pub cash_moved: f64,
    /// Collateral other than cash moved in less that moved out. It is neither
    /// P&L nor cash.
    pub collateral_moved: f64,
    /// The settled cash at the start.
    pub opening_cash: f64,
    /// The settled cash at the end.
    pub closing_cash: f64,
}

impl TradeAttribution {
    /// Trading P&L, settled or not, before fees.
    #[must_use]
    pub fn trading(&self) -> f64 {
        self.trading_settled + self.trading_unsettled
    }

    /// Funding, settled or not.
    #[must_use]
    pub fn funding(&self) -> f64 {
        self.funding_settled + self.funding_unsettled
    }

    /// The P&L: trading and funding less fees and borrowing.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.trading() + self.funding() - self.fees - self.borrowing
    }
}

/// A position on a venue's statement.
#[derive(Clone, Debug, PartialEq)]
pub struct StatementPosition {
    /// The instrument, as the venue names it.
    pub instrument: String,
    /// The signed size.
    pub quantity: f64,
}

/// A venue's statement of one subaccount over a window. An amount the venue
/// does not state is `None` and is not compared. Signs are as in
/// [`TradeAttribution`].
#[derive(Clone, Debug, PartialEq)]
pub struct SubaccountStatement {
    /// The subaccount.
    pub subaccount: String,
    /// The asset every amount is in.
    pub settlement: String,
    /// When it starts.
    pub start: Timestamp,
    /// When it ends.
    pub end: Timestamp,
    /// Every position held at the end. One left out is taken as flat.
    pub positions: Vec<StatementPosition>,
    /// The settled cash at the start.
    pub opening_cash: Option<f64>,
    /// Trading P&L paid into cash.
    pub trading_settled: Option<f64>,
    /// Funding paid into cash.
    pub funding_settled: Option<f64>,
    /// Fees paid.
    pub fees: Option<f64>,
    /// Interest paid on borrowing.
    pub borrowing: Option<f64>,
    /// Cash paid in less cash withdrawn.
    pub cash_moved: Option<f64>,
    /// Collateral other than cash moved in less that moved out.
    pub collateral_moved: Option<f64>,
    /// The settled cash at the end.
    pub closing_cash: Option<f64>,
    /// Funding accrued and not paid at the end.
    pub pending_funding: Option<f64>,
}

impl SubaccountStatement {
    /// A statement with no position and no amount stated, to fill in with
    /// `..SubaccountStatement::new(…)`.
    #[must_use]
    pub fn new(
        subaccount: impl Into<String>,
        settlement: impl Into<String>,
        start: Timestamp,
        end: Timestamp,
    ) -> Self {
        Self {
            subaccount: subaccount.into(),
            settlement: settlement.into(),
            start,
            end,
            positions: Vec::new(),
            opening_cash: None,
            trading_settled: None,
            funding_settled: None,
            fees: None,
            borrowing: None,
            cash_moved: None,
            collateral_moved: None,
            closing_cash: None,
            pending_funding: None,
        }
    }
}

/// One figure of a subaccount beside the statement's.
#[derive(Clone, Debug, PartialEq)]
pub struct StatementLine {
    /// `quantity`, or the name of an amount in [`SubaccountStatement`].
    pub item: &'static str,
    /// The instrument, for a quantity.
    pub instrument: Option<String>,
    /// The trades summed.
    pub trades: f64,
    /// The statement's figure, where it states one.
    pub statement: Option<f64>,
}

impl StatementLine {
    /// The statement less the trades. `None` where the statement is silent.
    #[must_use]
    pub fn difference(&self) -> Option<f64> {
        self.statement.map(|stated| stated - self.trades)
    }
}

/// A subaccount's trades beside its statement.
#[derive(Clone, Debug, PartialEq)]
pub struct SubaccountReconciliation {
    /// The subaccount.
    pub subaccount: String,
    /// The asset every amount is in.
    pub settlement: String,
    /// One line per instrument and then one per amount.
    pub lines: Vec<StatementLine>,
    /// The trades, as given.
    pub trades: Vec<TradeAttribution>,
}

/// An attribution or a reconciliation that was refused.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum AttributionError {
    /// The closing ledger is not the opening one replayed further.
    NotOneLife {
        /// The trade.
        trade: String,
    },
    /// A size is held and there is no mark for it.
    NoMark {
        /// The trade.
        trade: String,
        /// When it is held.
        at: Timestamp,
    },
    /// A number that is not valid.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// Two trades, or two statement positions, carry one name.
    Duplicate {
        /// The name repeated.
        name: String,
    },
    /// A trade settles in another asset than the statement.
    MixedSettlement {
        /// The trade.
        trade: String,
        /// The statement's asset.
        expected: String,
        /// The trade's.
        found: String,
    },
    /// A trade's window is not the statement's.
    OtherWindow {
        /// The trade.
        trade: String,
    },
}

impl fmt::Display for AttributionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOneLife { trade } => write!(
                f,
                "{trade}: the closing ledger is not the opening ledger replayed further"
            ),
            Self::NoMark { trade, at } => {
                write!(f, "{trade}: a size is held at {at} and no mark is given")
            }
            Self::InvalidNumber { input, value } => write!(f, "{input} is not valid, got {value}"),
            Self::Duplicate { name } => write!(f, "{name} is given twice"),
            Self::MixedSettlement {
                trade,
                expected,
                found,
            } => write!(
                f,
                "{trade} settles in {found} and the statement is in {expected}; reconcile each \
                 settlement asset separately"
            ),
            Self::OtherWindow { trade } => {
                write!(f, "{trade} covers a different window from the statement")
            }
        }
    }
}

impl std::error::Error for AttributionError {}

/// Splits what `trade` earned between two of its ledgers. `closing` is
/// `opening` replayed further. A mark is needed at an end where a size is held.
///
/// # Errors
///
/// [`AttributionError`] where the ledgers are not one trade's, or a mark is
/// missing or not positive and finite.
pub fn attribute_perpetual(
    trade: &str,
    instrument: &str,
    opening: &PerpetualLedger,
    closing: &PerpetualLedger,
    opening_mark: Option<f64>,
    closing_mark: Option<f64>,
) -> Result<TradeAttribution, AttributionError> {
    if !opening.leads_to(closing) {
        return Err(AttributionError::NotOneLife {
            trade: trade.to_owned(),
        });
    }
    let unsettled = |ledger: &PerpetualLedger, mark: Option<f64>, input| match mark {
        Some(value) if !(value.is_finite() && value > 0.0) => {
            Err(AttributionError::InvalidNumber { input, value })
        }
        Some(mark) => Ok(ledger.unsettled(mark)),
        None if ledger.balance().quantity == 0.0 => Ok(0.0),
        None => Err(AttributionError::NoMark {
            trade: trade.to_owned(),
            at: ledger.time(),
        }),
    };
    let opened = unsettled(opening, opening_mark, "opening_mark")?;
    let closed = unsettled(closing, closing_mark, "closing_mark")?;
    let (from, to) = (opening.balance(), closing.balance());
    Ok(TradeAttribution {
        trade: trade.to_owned(),
        instrument: instrument.to_owned(),
        settlement: closing.contract().terms().settlement.clone(),
        start: opening.time(),
        end: closing.time(),
        quantity: to.quantity,
        trading_settled: to.trading_settled - from.trading_settled,
        trading_unsettled: closed - opened + to.unsettled_transferred - from.unsettled_transferred,
        funding_settled: to.funding_settled - from.funding_settled,
        funding_unsettled: to.pending_funding - from.pending_funding,
        pending_funding: to.pending_funding,
        fees: to.fees - from.fees,
        borrowing: to.borrowing - from.borrowing,
        cash_moved: to.cash_moved - from.cash_moved,
        collateral_moved: to.collateral_moved - from.collateral_moved,
        opening_cash: from.cash,
        closing_cash: to.cash,
    })
}

/// Reads one amount of a trade.
type Amount = fn(&TradeAttribution) -> f64;

/// Compares the `trades` of one subaccount with its `statement`.
///
/// Cash that belongs to no trade, such as a deposit to the subaccount, can be
/// held in a ledger that never trades and given as a trade of its own.
///
/// # Errors
///
/// [`AttributionError`] for a repeated trade or instrument, a trade in another
/// asset or over another window, or a stated number that is not finite.
pub fn reconcile_subaccount(
    trades: &[TradeAttribution],
    statement: &SubaccountStatement,
) -> Result<SubaccountReconciliation, AttributionError> {
    let mut names = HashSet::new();
    // Each instrument's size in the trades and in the statement.
    let mut sizes: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for t in trades {
        if !names.insert(t.trade.as_str()) {
            return Err(AttributionError::Duplicate {
                name: t.trade.clone(),
            });
        }
        if t.settlement != statement.settlement {
            return Err(AttributionError::MixedSettlement {
                trade: t.trade.clone(),
                expected: statement.settlement.clone(),
                found: t.settlement.clone(),
            });
        }
        if (t.start, t.end) != (statement.start, statement.end) {
            return Err(AttributionError::OtherWindow {
                trade: t.trade.clone(),
            });
        }
        sizes.entry(&t.instrument).or_default().0 += t.quantity;
    }
    let mut stated = HashSet::new();
    for position in &statement.positions {
        if !stated.insert(position.instrument.as_str()) {
            return Err(AttributionError::Duplicate {
                name: position.instrument.clone(),
            });
        }
        if !position.quantity.is_finite() {
            return Err(AttributionError::InvalidNumber {
                input: "a statement quantity",
                value: position.quantity,
            });
        }
        sizes.entry(&position.instrument).or_default().1 = position.quantity;
    }
    let mut lines: Vec<StatementLine> = sizes
        .into_iter()
        .map(|(instrument, (held, stated))| StatementLine {
            item: "quantity",
            instrument: Some(instrument.to_owned()),
            trades: held,
            statement: Some(stated),
        })
        .collect();
    let amounts: [(&'static str, Amount, Option<f64>); 9] = [
        ("opening_cash", |t| t.opening_cash, statement.opening_cash),
        (
            "trading_settled",
            |t| t.trading_settled,
            statement.trading_settled,
        ),
        (
            "funding_settled",
            |t| t.funding_settled,
            statement.funding_settled,
        ),
        ("fees", |t| t.fees, statement.fees),
        ("borrowing", |t| t.borrowing, statement.borrowing),
        ("cash_moved", |t| t.cash_moved, statement.cash_moved),
        (
            "collateral_moved",
            |t| t.collateral_moved,
            statement.collateral_moved,
        ),
        ("closing_cash", |t| t.closing_cash, statement.closing_cash),
        (
            "pending_funding",
            |t| t.pending_funding,
            statement.pending_funding,
        ),
    ];
    for (item, read, stated) in amounts {
        if let Some(value) = stated
            && !value.is_finite()
        {
            return Err(AttributionError::InvalidNumber { input: item, value });
        }
        lines.push(StatementLine {
            item,
            instrument: None,
            trades: trades.iter().map(read).sum::<f64>() + 0.0,
            statement: stated,
        });
    }
    Ok(SubaccountReconciliation {
        subaccount: statement.subaccount.clone(),
        settlement: statement.settlement.clone(),
        lines,
        trades: trades.to_vec(),
    })
}

impl SubaccountReconciliation {
    /// The lines that differ from the statement by more than `tolerance`,
    /// either way. A line the statement is silent on is not among them.
    #[must_use]
    pub fn differences(&self, tolerance: f64) -> Vec<&StatementLine> {
        self.lines
            .iter()
            .filter(|line| line.difference().is_some_and(|d| d.abs() > tolerance))
            .collect()
    }

    /// One row per line. `difference` is the statement less the trades. It and
    /// `statement` are `nan` where the statement is silent, and `instrument` is
    /// empty for an amount.
    #[must_use]
    pub fn records(&self) -> Records {
        let number =
            |read: fn(&StatementLine) -> f64| Column::Number(self.lines.iter().map(read).collect());
        let text = |read: fn(&StatementLine) -> String| {
            Column::Text(self.lines.iter().map(read).collect())
        };
        Records::new(vec![
            ("item", text(|l| l.item.to_owned())),
            (
                "instrument",
                text(|l| l.instrument.clone().unwrap_or_default()),
            ),
            ("trades", number(|l| l.trades)),
            ("statement", number(|l| l.statement.unwrap_or(f64::NAN))),
            ("difference", number(|l| l.difference().unwrap_or(f64::NAN))),
        ])
    }

    /// One row per trade, its P&L in `total` and the parts of it beside the
    /// cash and collateral moved.
    #[must_use]
    pub fn trade_records(&self) -> Records {
        let number = |read: fn(&TradeAttribution) -> f64| {
            Column::Number(self.trades.iter().map(read).collect())
        };
        let text = |read: fn(&TradeAttribution) -> String| {
            Column::Text(self.trades.iter().map(read).collect())
        };
        Records::new(vec![
            ("trade", text(|t| t.trade.clone())),
            ("instrument", text(|t| t.instrument.clone())),
            ("quantity", number(|t| t.quantity)),
            ("total", number(TradeAttribution::total)),
            ("trading", number(TradeAttribution::trading)),
            ("funding", number(TradeAttribution::funding)),
            ("fees", number(|t| t.fees)),
            ("borrowing", number(|t| t.borrowing)),
            ("cash_moved", number(|t| t.cash_moved)),
            ("collateral_moved", number(|t| t.collateral_moved)),
            ("pending_funding", number(|t| t.pending_funding)),
            ("closing_cash", number(|t| t.closing_cash)),
        ])
    }
}
