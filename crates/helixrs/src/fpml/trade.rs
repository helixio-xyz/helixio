//! The trade model: who "us" is, what the trade is called, whom it faces,
//! what it discounts under, and the dated amounts it books beside its
//! product.
//!
//! Everything here is resolved before a product is built, so a product mapper
//! receives the collateral a currency discounts under rather than building on
//! a default and being re-pointed afterwards.

use jiff::civil::Date;

use super::document::{El, FpmlError};
use crate::instruments::AnyInstrument;
use crate::instruments::fee::Fee;
use crate::statics::calendars::lookup;
use crate::statics::collateral::CollateralSpec;
use crate::statics::counterparty::{Counterparties, Counterparty};
use crate::statics::money::Currency;
use crate::statics::security_master::Securities;
use crate::trading::Trade;

/// Which party of a document reports: the one whose side every leg is read
/// from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PartySelector {
    /// The first party the document declares.
    #[default]
    First,
    /// The party whose `id` attribute, or any of whose `partyId` values, is
    /// this text: a document-local id (`party1`), an LEI, a BIC.
    Id(String),
}

/// What a read needs beyond the document: the reporting party, and the
/// reference data the trade's terms point into.
#[derive(Clone, Default)]
pub struct ReadOptions<'a> {
    /// The reporting party.
    pub party: PartySelector,
    /// The counterparty master, looked up by each of the counterparty's
    /// identifiers in turn. `None` discounts every component on its own
    /// currency's collateral.
    pub counterparties: Option<&'a Counterparties>,
    /// The security master a bond or equity reference resolves in.
    pub securities: Option<&'a Securities>,
    /// The credit identities the reference entities resolve to.
    pub credit: Option<&'a super::credit::CreditReferences>,
}

/// One party as the document states it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartyRef {
    /// The party's `id` attribute, local to its document.
    pub id: String,
    /// Its `partyId` values, in document order.
    pub party_ids: Vec<String>,
    /// Its `partyName`, where stated.
    pub name: Option<String>,
}

impl PartyRef {
    fn read(party: El<'_, '_>) -> Self {
        Self {
            id: party.attr("id").unwrap_or_default().to_string(),
            party_ids: party
                .children("partyId")
                .map(|p| p.text().to_string())
                .collect(),
            name: party.child("partyName").map(|n| n.text().to_string()),
        }
    }

    /// Every identifier a selector or a master key may match: the `id`
    /// attribute, then the `partyId` values.
    fn keys(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.id.as_str()).chain(self.party_ids.iter().map(String::as_str))
    }
}

/// One component a trade books: its product, or a dated amount beside it.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    /// Appended to the trade's identifier: empty for the product,
    /// `/fee/1`, `/premium/1`, `/floor/1` for the rest.
    pub suffix: String,
    /// What is booked.
    pub instrument: AnyInstrument,
    /// How much: 1 where the instrument carries its own side, -1 for one
    /// without a side the reporting party sells.
    pub quantity: f64,
}

impl Component {
    /// The product component, on the reporting party's side.
    pub(crate) fn product(instrument: AnyInstrument) -> Self {
        Self {
            suffix: String::new(),
            instrument,
            quantity: 1.0,
        }
    }

    /// The component as a booked trade under `id`.
    #[must_use]
    pub fn trade(&self, id: &str) -> Trade {
        Trade::new(
            format!("{id}{}", self.suffix),
            self.instrument.clone(),
            self.quantity,
        )
    }
}

/// The parties of a document and which of them reports.
pub(crate) struct Parties {
    pub(crate) all: Vec<PartyRef>,
    pub(crate) us: PartyRef,
}

impl Parties {
    /// Resolves `selector` against the document's `party` elements.
    pub(crate) fn read(root: El<'_, '_>, selector: &PartySelector) -> Result<Self, FpmlError> {
        let all: Vec<PartyRef> = root
            .0
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "party" && n.has_attribute("id"))
            .map(|n| PartyRef::read(El(n)))
            .collect();
        let us = match selector {
            PartySelector::First => all.first().cloned().ok_or_else(|| FpmlError::Missing {
                element: "party".to_string(),
                under: root.name().to_string(),
            })?,
            PartySelector::Id(key) => {
                let matched: Vec<&PartyRef> =
                    all.iter().filter(|p| p.keys().any(|k| k == key)).collect();
                match matched.as_slice() {
                    [one] => (*one).clone(),
                    _ => {
                        return Err(FpmlError::Party {
                            selector: key.clone(),
                            matched: matched.len(),
                            parties: all.iter().map(|p| p.id.clone()).collect(),
                        });
                    }
                }
            }
        };
        Ok(Self { all, us })
    }
}

/// What every product mapper reads besides its own element.
pub(crate) struct Context<'a> {
    /// The reporting party's `id` attribute, as party references `href` it.
    pub(crate) us: String,
    /// The counterparty's master entry, where a master was supplied.
    counterparty: Option<&'a Counterparty>,
    /// The credit identities, where a map was supplied.
    pub(crate) credit: Option<&'a super::credit::CreditReferences>,
    /// The security master, where one was supplied.
    pub(crate) securities: Option<&'a Securities>,
}

impl Context<'_> {
    /// The collateral a component in `currency` discounts under: the
    /// counterparty's CSA where a master names it, the currency's own
    /// otherwise.
    pub(crate) fn collateral(&self, currency: Currency) -> CollateralSpec {
        self.counterparty
            .map_or(CollateralSpec::Currency(currency), |c| {
                c.collateral_for(currency)
            })
    }

    /// Whether the element's `{role}PartyReference` points at the reporting
    /// party.
    pub(crate) fn is_us(&self, el: El<'_, '_>, role: &str) -> Result<bool, FpmlError> {
        Ok(el.req(&format!("{role}PartyReference"))?.attr("href") == Some(self.us.as_str()))
    }
}

/// The parties a product's party references name, other than `us`.
fn referenced_parties(product: El<'_, '_>, us: &str) -> (bool, Vec<String>) {
    let mut others: Vec<String> = Vec::new();
    let mut ours = false;
    for node in product.0.descendants().filter(roxmltree::Node::is_element) {
        let name = node.tag_name().name();
        // The calculation agent, and the clearing house an exercised option's
        // swap is cleared at, are not parties to the product.
        if !name.ends_with("PartyReference")
            || matches!(
                name,
                "calculationAgentPartyReference"
                    | "predeterminedClearingOrganizationPartyReference"
            )
        {
            continue;
        }
        let Some(href) = node.attribute("href") else {
            continue;
        };
        if href == us {
            ours = true;
        } else if !others.iter().any(|o| o == href) {
            others.push(href.to_string());
        }
    }
    (ours, others)
}

/// The trade-level reading: identifier, trade date, counterparty and the
/// context a product is built in.
pub(crate) struct Header<'a> {
    pub(crate) id: Option<String>,
    pub(crate) trade_date: Date,
    pub(crate) counterparty: Option<PartyRef>,
    pub(crate) context: Context<'a>,
}

impl<'a> Header<'a> {
    pub(crate) fn read(
        trade: El<'_, '_>,
        product: El<'_, '_>,
        parties: &Parties,
        options: &ReadOptions<'a>,
    ) -> Result<Self, FpmlError> {
        let header = trade.req("tradeHeader")?;
        let trade_date = header.req("tradeDate")?.date()?;
        let us = parties.us.id.clone();
        let identifiers: Vec<El<'_, '_>> = header.children("partyTradeIdentifier").collect();
        let ours = identifiers
            .iter()
            .find(|p| p.child("partyReference").and_then(|r| r.attr("href")) == Some(us.as_str()));
        let id = ours
            .and_then(|p| p.child("tradeId"))
            .or_else(|| identifiers.iter().find_map(|p| p.child("tradeId")))
            .map(|t| t.text().to_string());

        let (we_trade, others) = referenced_parties(product, &us);
        if !we_trade {
            return Err(FpmlError::Party {
                selector: format!("{us} as a party to the product"),
                matched: 0,
                parties: others,
            });
        }
        let counterparty = match others.as_slice() {
            [] => None,
            [one] => parties.all.iter().find(|p| &p.id == one).cloned(),
            _ => {
                return Err(FpmlError::Unsupported {
                    element: format!("product facing parties {}", others.join(", ")),
                    stream: None,
                });
            }
        };
        let master = match (options.counterparties, &counterparty) {
            (Some(master), Some(them)) => {
                Some(them.keys().find_map(|k| master.resolve(k)).ok_or_else(|| {
                    FpmlError::Reference {
                        kind: super::document::ReferenceKind::Counterparty,
                        key: them.keys().collect::<Vec<_>>().join(", "),
                    }
                })?)
            }
            _ => None,
        };
        Ok(Self {
            id,
            trade_date,
            counterparty,
            context: Context {
                us,
                counterparty: master,
                credit: options.credit,
                securities: options.securities,
            },
        })
    }
}

/// A `Payment`-shaped element (`additionalPayment`, `premium`,
/// `otherPartyPayment`) as a dated amount signed for the reporting party, or
/// `None` where the reporting party neither pays nor receives it.
pub(crate) fn payment(
    el: El<'_, '_>,
    ctx: &Context<'_>,
) -> Result<Option<AnyInstrument>, FpmlError> {
    let pays = ctx.is_us(el, "payer")?;
    let receives = ctx.is_us(el, "receiver")?;
    if !pays && !receives {
        return Ok(None);
    }
    let amount = el.req("paymentAmount")?;
    let currency: Currency = amount.req("currency")?.parse()?;
    let value = amount.req("amount")?.decimal()?;
    let date = payment_date(el)?;
    let mut fee = Fee::new(currency, date, if receives { value } else { -value });
    fee.collateral = ctx.collateral(currency);
    Ok(Some(AnyInstrument::Fee(Box::new(fee))))
}

/// The adjusted date a `Payment` states: `adjustedPaymentDate`, else
/// `paymentDate` rolled under its own adjustments.
fn payment_date(el: El<'_, '_>) -> Result<Date, FpmlError> {
    if let Some(adjusted) = el.child("adjustedPaymentDate") {
        return adjusted.date();
    }
    let date = el.req("paymentDate")?;
    if date.has("adjustableDate") || date.has("relativeDate") {
        return super::swaption::adjusted(date);
    }
    if let Some(adjusted) = date.child("adjustedDate") {
        return adjusted.date();
    }
    let unadjusted = date.req("unadjustedDate")?.date()?;
    let Some(adjustments) = date.child("dateAdjustments") else {
        return Ok(unadjusted);
    };
    let convention: crate::statics::conventions::BusinessDayConvention =
        adjustments.req("businessDayConvention")?.parse()?;
    let centres = adjustments.referenced("businessCenters");
    let codes: Vec<&str> = match &centres {
        Ok(c) => c.children("businessCenter").map(El::text).collect(),
        Err(_) => vec!["EVERYDAY"],
    };
    let calendar = lookup(&codes.join(",")).map_err(|e| FpmlError::Build(e.to_string()))?;
    Ok(calendar.adjust(unadjusted, convention))
}
