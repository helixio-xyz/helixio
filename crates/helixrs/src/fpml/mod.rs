//! An FpML 5 confirmation-view reader: a trade document into a helixio
//! instrument, with the cashflows the document itself states kept beside it.
//!
//! The reader is the one place FpML element names appear. It walks the
//! elements it needs with a read-only DOM, assembles legs coupon by coupon
//! through the constructors every other product uses, and refuses by name
//! any element that would change the economics and that it does not map:
//! a silent default is the one answer a confirmation reader must never give.
//!
//! A trade is read as the trade model states it: the reporting party is
//! chosen by the caller ([`PartySelector`]), the trade carries its
//! identifier, its counterparty and the CSA it discounts under, and it books
//! its product beside every fee, premium and additional payment as
//! [`Component`]s. [`read_all`] reads every trade of a document, each to its
//! own result, so one refusal does not cost the others.
//!
//! Products dispatch by element in one closed match: `swap`, `swaption`,
//! `capFloor`, `fra`, `bulletPayment`, `termDeposit`, `fxSingleLeg`, `fxSwap`,
//! `fxOption`, a `strategy` of FX products, `creditDefaultSwap`,
//! `creditDefaultSwapOption`, `bondOption`, `repo`, `equityOption` and
//! `returnSwap`. Any other product element is refused by name. The swap
//! mapper reads a pair of streams — fixed against a floating (IBOR or
//! overnight) rate, two floating rates as a basis swap, or fixed against an
//! inflation index — in one currency or two, with stated stub dates, notional
//! and rate step schedules, an interpolated initial stub, compounding of
//! calculation periods into a longer payment period, business-day payment and
//! fixing offsets, principal exchanges, an FX-linked notional and
//! non-deliverable settlement. A wrapper's
//! underlying swap is kept as [`FpmlTrade::underlying`], whose legs
//! [`FpmlTrade::stream_instrument`] gives for the stated cashflows to be
//! checked against.
//!
//! [`complete`] goes the other way for a stream's stated cashflows: it prices
//! the trade on a market and writes each row's year fraction, rates, amount,
//! discount factor and present value back into the document's own text.

mod book;
mod capfloor;
mod cashflows;
mod credit;
mod document;
mod fx;
pub mod index;
mod inflation;
mod security;
mod settlement;
mod swap;
mod swaption;
mod trade;
mod writer;

use jiff::civil::Date;

pub use book::{FpmlBook, Refusal};
pub use cashflows::{StatedCashflow, StatedExchange};
pub use credit::CreditReferences;
pub use document::{FpmlError, NAMESPACE, ReferenceKind};
pub use trade::{Component, PartyRef, PartySelector, ReadOptions};
pub use writer::complete;

use crate::instruments::AnyInstrument;
use crate::trading::Trade;
use document::El;
use trade::{Header, Parties};

/// A trade read from an FpML document.
#[derive(Clone, Debug, PartialEq)]
pub struct FpmlTrade {
    /// The reporting party's `tradeId`, else the first the header states.
    pub id: Option<String>,
    /// The reporting party.
    pub reporting_party: PartyRef,
    /// The party the product faces, where it names one besides us.
    pub counterparty: Option<PartyRef>,
    /// The instrument the product was read into: the first component's.
    pub instrument: AnyInstrument,
    /// Every component the trade books, the product first.
    pub components: Vec<Component>,
    /// The swap a wrapper (a swaption, a cancelable or early-termination
    /// provision) is written on, where the product is one.
    pub underlying: Option<AnyInstrument>,
    /// The trade date from the trade header.
    pub trade_date: Date,
    /// The zero-based index into the stream instrument's legs each one-based
    /// stream was read into: a swap orders its legs by role, not as the
    /// document orders its streams.
    pub leg_of_stream: Vec<usize>,
    /// Every stream's stated cashflow rows, in document order; empty where
    /// no stream carries a `cashflows` block.
    pub stated_cashflows: Vec<StatedCashflow>,
    /// Every stream's stated principal exchanges, in document order.
    pub stated_exchanges: Vec<StatedExchange>,
    /// Whether the document claims its stated cashflows match its
    /// parameters: `Some(false)` when any stream says they do not, `Some(true)`
    /// when every stream that states cashflows says they do, `None` where no
    /// stream states the flag.
    pub cashflows_match_parameters: Option<bool>,
}

impl FpmlTrade {
    /// The instrument whose legs the swap streams were read into: the
    /// underlying of a wrapper, the product otherwise.
    #[must_use]
    pub fn stream_instrument(&self) -> &AnyInstrument {
        self.underlying.as_ref().unwrap_or(&self.instrument)
    }

    /// The components as booked trades under `id`.
    #[must_use]
    pub fn trades_as(&self, id: &str) -> Vec<Trade> {
        self.components.iter().map(|c| c.trade(id)).collect()
    }
}

/// Elements of `trade` that carry no economics and are passed over.
/// `otherPartyPayment` is read separately, as a fee where we pay or receive.
const TRADE_METADATA: &[&str] = &[
    "tradeHeader",
    "documentation",
    "calculationAgent",
    "calculationAgentBusinessCenter",
    "governingLaw",
    "collateral",
    "approvals",
    "otherPartyPayment",
    "brokerPartyReference",
    "determiningParty",
    "hedgingParty",
];

/// Reads the first trade of an FpML 5 confirmation document, as the first
/// party the document declares.
///
/// # Errors
/// [`FpmlError`] naming what could not be read: a namespace other than the
/// confirmation view, a missing element, an element the reader does not
/// support, an index the registry does not carry, a value that does not
/// parse, or terms that do not build into a schedule or a swap.
pub fn read(text: &str) -> Result<FpmlTrade, FpmlError> {
    let doc = document::parse(text)?;
    let root = El(doc.root_element());
    let first = trades(root).next().ok_or_else(|| FpmlError::Missing {
        element: "trade".to_string(),
        under: root.name().to_string(),
    })?;
    let parties = Parties::read(root, &PartySelector::First)?;
    read_trade(first, &parties, &ReadOptions::default())
}

/// Reads every trade of an FpML 5 confirmation document, in document order,
/// as the party `options` selects.
///
/// # Errors
/// The outer [`FpmlError`] where the document itself cannot be read: not
/// well-formed, another namespace, or a selector matching no party or more
/// than one. Each inner error is that trade's refusal.
pub fn read_all(
    text: &str,
    options: &ReadOptions<'_>,
) -> Result<Vec<Result<FpmlTrade, FpmlError>>, FpmlError> {
    let doc = document::parse(text)?;
    let root = El(doc.root_element());
    let parties = Parties::read(root, &options.party)?;
    Ok(trades(root)
        .map(|trade| read_trade(trade, &parties, options))
        .collect())
}

/// The document's `trade` elements, outermost only.
fn trades<'a, 'd>(root: El<'a, 'd>) -> impl Iterator<Item = El<'a, 'd>> {
    root.0
        .descendants()
        .filter(|n| {
            n.is_element()
                && n.tag_name().name() == "trade"
                && !n
                    .ancestors()
                    .skip(1)
                    .any(|a| a.tag_name().name() == "trade")
        })
        .map(El)
}

fn read_trade(
    trade: El<'_, '_>,
    parties: &Parties,
    options: &ReadOptions<'_>,
) -> Result<FpmlTrade, FpmlError> {
    let products: Vec<El<'_, '_>> = trade
        .elements()
        .filter(|e| !TRADE_METADATA.contains(&e.name()))
        .collect();
    let product = match products.as_slice() {
        [one] => *one,
        [] => {
            return Err(FpmlError::Missing {
                element: "product".to_string(),
                under: "trade".to_string(),
            });
        }
        [_, second, ..] => {
            return Err(FpmlError::Unsupported {
                element: format!("trade/{}", second.name()),
                stream: None,
            });
        }
    };
    let header = Header::read(trade, product, parties, options)?;
    let ctx = &header.context;

    let mut read = match product.name() {
        "swap" => swap::read_product(product, ctx)?,
        "swaption" => swaption::read(product, ctx)?,
        "capFloor" => capfloor::read_cap_floor(product, ctx)?,
        "fra" => capfloor::read_fra(product, ctx)?,
        "bulletPayment" => capfloor::read_bullet(product, ctx)?,
        "termDeposit" => capfloor::read_term_deposit(product, ctx)?,
        "fxSingleLeg" | "fxSwap" | "fxOption" | "strategy" => fx::read(product, ctx)?,
        "creditDefaultSwap" => credit::read_cds(trade, product, header.trade_date, ctx)?,
        "creditDefaultSwapOption" => credit::read_option(trade, product, header.trade_date, ctx)?,
        "bondOption" => security::read_bond_option(product, ctx)?,
        "repo" => security::read_repo(product, ctx)?,
        "equityOption" => security::read_equity_option(product, ctx)?,
        "returnSwap" => security::read_return_swap(product, ctx)?,
        other => {
            return Err(FpmlError::Unsupported {
                element: format!("trade/{other}"),
                stream: None,
            });
        }
    };

    let mut fees = 0;
    for payment in trade.children("otherPartyPayment") {
        if let Some(fee) = trade::payment(payment, ctx)? {
            fees += 1;
            read.components.push(Component {
                suffix: format!("/fee/{fees}"),
                instrument: fee,
                quantity: 1.0,
            });
        }
    }

    let mut stated_cashflows = Vec::new();
    let mut stated_exchanges = Vec::new();
    let mut cashflows_match_parameters = None;
    if let Some(swap) = read.streams {
        for (i, stream) in swap.children("swapStream").enumerate() {
            let stated = cashflows::read(stream, i + 1)?;
            stated_cashflows.extend(stated.rows);
            stated_exchanges.extend(stated.exchanges);
            if let Some(flag) = stated.matches_parameters {
                cashflows_match_parameters =
                    Some(cashflows_match_parameters.unwrap_or(true) && flag);
            }
        }
    }
    Ok(FpmlTrade {
        id: header.id,
        reporting_party: parties.us.clone(),
        counterparty: header.counterparty,
        instrument: read.components[0].instrument.clone(),
        components: read.components,
        underlying: read.underlying,
        trade_date: header.trade_date,
        leg_of_stream: read.leg_of_stream,
        stated_cashflows,
        stated_exchanges,
        cashflows_match_parameters,
    })
}

/// What a product mapper returns: the components it books, the swap whose
/// streams carry stated cashflows, and how its streams map to legs.
pub(crate) struct Read<'a, 'd> {
    pub(crate) components: Vec<Component>,
    pub(crate) underlying: Option<AnyInstrument>,
    pub(crate) streams: Option<El<'a, 'd>>,
    pub(crate) leg_of_stream: Vec<usize>,
}
