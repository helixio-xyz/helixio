//! Credit products: a `creditDefaultSwap` on one reference entity or on an
//! index, and a `creditDefaultSwapOption` on one.
//!
//! A single-name contract values on the credit identity it references:
//! entity, seniority, documentation clause and currency. The caller's
//! [`CreditReferences`] gives it by the entity's stated identifier or name.
//! Without an entry, only a contract under the 2014 Credit Derivatives
//! Definitions on a standard matrix transaction type is read, senior
//! unsecured on that type's clause; any other is refused, since valuing a
//! contract on the curve of another clause would price different terms.
//!
//! The contract is built on the standard CDS conventions and its stated
//! dates; a premium schedule those conventions do not generate (a frequency
//! other than quarterly, a roll other than the 20th, a first payment off the
//! generated one) is refused by name. An initial payment is a fee on its
//! stated date.

use std::collections::BTreeMap;

use jiff::civil::Date;

use super::Read;
use super::document::{El, FpmlError, unsupported};
use super::swaption::premiums;
use super::trade::{Component, Context};
use crate::instruments::AnyInstrument;
use crate::instruments::credit::{
    CdsOptionStyle, CreditDefaultSwap, CreditDefaultSwapOption, IndexCreditDefaultSwap,
};
use crate::statics::conventions::{RollConvention, Side};
use crate::statics::credit_identity::{CreditCurveId, DocClause, ReferenceEntity};
use crate::statics::money::Currency;
use crate::statics::securities::Seniority;
use crate::statics::templates::credit::{CreditIndexFamily, cds_standard};
use crate::statics::time::period::PeriodUnit;

/// The credit identities a caller states for the reference entities its
/// trades name, keyed by the entity's `entityId` or `entityName`.
#[derive(Clone, Debug, Default)]
pub struct CreditReferences {
    entries: BTreeMap<String, CreditCurveId>,
}

impl CreditReferences {
    /// An empty map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// This map with `key` naming `identity`.
    #[must_use]
    pub fn with(mut self, key: impl Into<String>, identity: CreditCurveId) -> Self {
        self.insert(key, identity);
        self
    }

    /// `key` names `identity`, replacing what it named.
    pub fn insert(&mut self, key: impl Into<String>, identity: CreditCurveId) {
        self.entries.insert(key.into(), identity);
    }

    /// The identity `key` names, or `None`.
    #[must_use]
    pub fn resolve(&self, key: &str) -> Option<&CreditCurveId> {
        self.entries.get(key)
    }
}

/// The identity a single-name contract references.
fn identity(
    trade: El<'_, '_>,
    entity: El<'_, '_>,
    currency: Currency,
    ctx: &Context<'_>,
) -> Result<CreditCurveId, FpmlError> {
    let keys: Vec<&str> = ["entityId", "entityName"]
        .into_iter()
        .filter_map(|k| entity.child(k).map(El::text))
        .collect();
    if let Some(found) = ctx
        .credit
        .and_then(|map| keys.iter().find_map(|k| map.resolve(k)))
    {
        return Ok(found.clone());
    }
    let documentation = trade.child("documentation");
    let definitions = documentation
        .and_then(|d| d.child("contractualDefinitions"))
        .map_or("no stated", El::text);
    let matrix = documentation
        .and_then(|d| d.child("contractualMatrix"))
        .and_then(|m| m.child("matrixTerm"))
        .map(El::text);
    let clause = match (definitions, matrix) {
        ("ISDA2014Credit", Some("StandardNorthAmericanCorporate")) => DocClause::XR14,
        ("ISDA2014Credit", Some("StandardEuropeanCorporate")) => DocClause::MM14,
        _ => {
            return Err(FpmlError::Reference {
                kind: super::document::ReferenceKind::CreditReference,
                key: format!(
                    "{} (documentation under {definitions} definitions{})",
                    keys.join(", "),
                    matrix.map_or(String::new(), |m| format!(", matrix {m}"))
                ),
            });
        }
    };
    let name = keys.first().copied().unwrap_or_default();
    Ok(ReferenceEntity::new(name, Seniority::SeniorUnSec, clause).in_currency(currency))
}

/// The terms every contract states: protection dates, buyer, notional, coupon.
struct Terms {
    effective: Date,
    maturity: Date,
    we_buy: bool,
    currency: Currency,
    notional: f64,
    coupon: f64,
    /// The stated premium frequency; quarterly when unstated.
    frequency: crate::statics::time::period::Period,
    /// The stated roll: a day of the month, or `IMM`.
    roll: Option<String>,
    /// The stated first payment date, unadjusted.
    first_payment: Option<Date>,
}

impl Terms {
    /// Whether the stated premium terms are the standard contract's:
    /// quarterly on the twentieth (or `IMM`).
    fn standard_terms(&self) -> bool {
        self.frequency == crate::statics::time::period::Period::new(3, PeriodUnit::Month)
            && self.roll.as_deref().is_none_or(|r| r == "20" || r == "IMM")
    }

    /// The refusal of premium terms an index contract cannot carry.
    fn refuse_non_standard(&self) -> Result<(), FpmlError> {
        if self.frequency != crate::statics::time::period::Period::new(3, PeriodUnit::Month) {
            return Err(unsupported(format!(
                "periodicPayment/paymentFrequency={}",
                self.frequency
            )));
        }
        match self.roll.as_deref() {
            None | Some("20" | "IMM") => Ok(()),
            Some(other) => Err(unsupported(format!(
                "periodicPayment/rollConvention={other}"
            ))),
        }
    }
}

fn terms(cds: El<'_, '_>, ctx: &Context<'_>) -> Result<Terms, FpmlError> {
    let general = cds.req("generalTerms")?;
    let date = |name: &str| -> Result<Date, FpmlError> {
        let el = general.req(name)?;
        el.child("unadjustedDate")
            .map_or_else(|| el.date(), El::date)
    };
    let amount = cds.req("protectionTerms")?.req("calculationAmount")?;
    let fee = cds.req("feeLeg")?;
    let periodic = fee.req("periodicPayment")?;
    periodic.only(
        &[
            "paymentFrequency",
            "firstPeriodStartDate",
            "firstPaymentDate",
            "lastRegularPaymentDate",
            "rollConvention",
            "fixedAmountCalculation",
            "adjustedPaymentDates",
        ],
        None,
    )?;
    let frequency = match periodic.child("paymentFrequency") {
        None => crate::statics::time::period::Period::new(3, PeriodUnit::Month),
        Some(freq) => {
            let multiplier = freq.req("periodMultiplier")?.integer()?;
            match freq.req_text("period")? {
                "M" => crate::statics::time::period::Period::new(multiplier, PeriodUnit::Month),
                "Y" => crate::statics::time::period::Period::new(multiplier, PeriodUnit::Year),
                other => {
                    return Err(unsupported(format!(
                        "periodicPayment/paymentFrequency={multiplier}{other}"
                    )));
                }
            }
        }
    };
    Ok(Terms {
        frequency,
        roll: periodic
            .child("rollConvention")
            .map(|r| r.text().to_string()),
        first_payment: periodic
            .child("firstPaymentDate")
            .map(El::date)
            .transpose()?,
        effective: date("effectiveDate")?,
        maturity: date("scheduledTerminationDate")?,
        we_buy: ctx.is_us(general, "buyer")?,
        currency: amount.req("currency")?.parse()?,
        notional: amount.req("amount")?.decimal()?,
        coupon: periodic
            .req("fixedAmountCalculation")?
            .req("fixedRate")?
            .decimal()?,
    })
}

/// A `creditDefaultSwap` as the contract it is, with its initial payment.
#[allow(clippy::too_many_lines)]
fn contract(
    trade: El<'_, '_>,
    cds: El<'_, '_>,
    trade_date: Date,
    exercised_after: Option<Date>,
    ctx: &Context<'_>,
) -> Result<(AnyInstrument, Vec<AnyInstrument>), FpmlError> {
    let general = cds.req("generalTerms")?;
    // A basket or a tranche is a portfolio product this reader does not
    // represent, whatever else the contract states.
    for node in general.0.descendants().filter(roxmltree::Node::is_element) {
        let name = node.tag_name().name();
        if matches!(name, "basketReferenceInformation" | "tranche") {
            return Err(unsupported(format!("creditDefaultSwap/{name}")));
        }
    }
    let mut t = terms(cds, ctx)?;
    // An option's contract protects from its exercise, whatever start the
    // swap it confers states.
    if let Some(expiry) = exercised_after {
        t.effective = t.effective.max(expiry + jiff::Span::new().days(1));
    }
    let template = cds_standard();
    let start = |c: CreditDefaultSwap| -> Result<CreditDefaultSwap, FpmlError> {
        // A stated start after the step-in is a forward start.
        if t.effective > c.effective {
            c.with_protection_start(t.effective)
                .map_err(|e| FpmlError::Build(e.to_string()))
        } else {
            Ok(c)
        }
    };
    let recovery = cds
        .child("cashSettlementTerms")
        .and_then(|c| c.child("recoveryFactor"))
        .map(El::decimal)
        .transpose()?;
    let instrument = if let Some(index) = general.child("indexReferenceInformation") {
        t.refuse_non_standard()?;
        index.only(
            &[
                "indexName",
                "indexId",
                "indexSeries",
                "indexAnnexVersion",
                "indexAnnexDate",
                "indexAnnexSource",
                "excludedReferenceEntity",
            ],
            None,
        )?;
        let name = index.req_text("indexName")?;
        let family = index_family(name)?;
        let series = u32::try_from(index.req("indexSeries")?.integer()?)
            .map_err(|_| index.bad_value("not a series"))?;
        let mut idx = IndexCreditDefaultSwap::standard_maturing(
            &family.template(),
            trade_date,
            series,
            t.maturity,
            t.notional,
            t.we_buy,
        );
        if let Some(version) = index.child("indexAnnexVersion") {
            idx = idx.with_version(
                u32::try_from(version.integer()?)
                    .map_err(|_| version.bad_value("not a version"))?,
            );
        }
        idx.cds = start(idx.cds)?;
        idx.cds.collateral = ctx.collateral(t.currency);
        if let Some(r) = recovery {
            idx = idx.with_fixed_recovery(r);
        }
        AnyInstrument::IndexCds(Box::new(idx))
    } else {
        let info = general.req("referenceInformation")?;
        let obligation = info.child("referenceObligation");
        if let Some(o) = obligation
            && let Some(kind) = o
                .elements()
                .find(|e| matches!(e.name(), "loan" | "mortgage"))
        {
            return Err(unsupported(format!("referenceObligation/{}", kind.name())));
        }
        let credit = identity(trade, info.req("referenceEntity")?, t.currency, ctx)?;
        let standard = CreditDefaultSwap::standard(
            &template,
            trade_date,
            credit.clone(),
            t.currency,
            t.maturity,
            t.notional,
        )
        .with_coupon(t.coupon)
        .with_side(if t.we_buy {
            crate::ProtectionSide::Buyer
        } else {
            crate::ProtectionSide::Seller
        })
        .build()
        .map_err(|e| FpmlError::Build(e.to_string()))?;
        // The standard schedule where the stated terms are its own and its
        // first payment is the stated one (within the roll to a business
        // day); otherwise the contract's own schedule from its effective
        // date, as a pre-2009 confirmation states it.
        let first_matches = t.first_payment.is_none_or(|stated| {
            standard
                .premium
                .payment_dates()
                .first()
                .is_some_and(|g| i64::from((*g - stated).get_days()).abs() <= 3)
        });
        let mut c = if t.standard_terms() && first_matches {
            start(standard)?
        } else {
            let roll = match t.roll.as_deref() {
                None => RollConvention::DayOfMonth(
                    u8::try_from(t.maturity.day()).expect("a day of the month"),
                ),
                Some("IMM") => RollConvention::ImmTwentieth,
                Some(day) => match day.parse::<u8>() {
                    Ok(n) if (1..=30).contains(&n) => RollConvention::DayOfMonth(n),
                    _ => {
                        return Err(unsupported(format!("periodicPayment/rollConvention={day}")));
                    }
                },
            };
            CreditDefaultSwap::standard(
                &template, trade_date, credit, t.currency, t.maturity, t.notional,
            )
            .with_coupon(t.coupon)
            .with_stated_schedule(t.effective, t.first_payment, t.frequency, roll)
            .with_side(if t.we_buy {
                crate::ProtectionSide::Buyer
            } else {
                crate::ProtectionSide::Seller
            })
            .build()
            .map_err(|e| FpmlError::Build(e.to_string()))?
        };
        c.collateral = ctx.collateral(t.currency);
        if let Some(r) = recovery {
            c = c.with_fixed_recovery(r);
        }
        AnyInstrument::Cds(c)
    };
    let settlement = match &instrument {
        AnyInstrument::Cds(c) => c.cash_settlement,
        AnyInstrument::IndexCds(i) => i.cds.cash_settlement,
        _ => None,
    };
    let fees = match cds.req("feeLeg")?.child("initialPayment") {
        Some(p) => initial_payment(p, settlement, ctx)?.into_iter().collect(),
        None => Vec::new(),
    };
    Ok((instrument, fees))
}

/// A CDS `initialPayment` as a dated amount on our side: on its stated
/// date, else on the contract's standard cash-settlement date.
fn initial_payment(
    el: El<'_, '_>,
    settlement: Option<Date>,
    ctx: &Context<'_>,
) -> Result<Option<AnyInstrument>, FpmlError> {
    let pays = ctx.is_us(el, "payer")?;
    if !pays && !ctx.is_us(el, "receiver")? {
        return Ok(None);
    }
    let date = match (
        el.child("adjustedPaymentDate"),
        el.child("adjustablePaymentDate"),
    ) {
        (Some(d), _) | (None, Some(d)) => d.date()?,
        (None, None) => settlement.ok_or_else(|| FpmlError::Missing {
            element: "adjustedPaymentDate".to_string(),
            under: "initialPayment".to_string(),
        })?,
    };
    let amount = el.req("paymentAmount")?;
    let currency: Currency = amount.req("currency")?.parse()?;
    let value = amount.req("amount")?.decimal()?;
    let mut fee =
        crate::instruments::fee::Fee::new(currency, date, if pays { -value } else { value });
    fee.collateral = ctx.collateral(currency);
    Ok(Some(AnyInstrument::Fee(Box::new(fee))))
}

/// The index family a CDS index name states: CDX North America Investment
/// Grade or High Yield, iTraxx Europe main or Crossover; sector and
/// sub-indices are refused.
fn index_family(name: &str) -> Result<CreditIndexFamily, FpmlError> {
    let compact: String = name
        .to_ascii_uppercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let without_series = compact
        .split('.')
        .next()
        .unwrap_or(&compact)
        .trim()
        .to_string();
    let words: Vec<&str> = without_series
        .trim_start_matches("DOW JONES ")
        .split(" SERIES")
        .next()
        .unwrap_or("")
        .split(' ')
        .collect();
    match words.as_slice() {
        ["CDX", "NA", "IG"] => Ok(CreditIndexFamily::CdxNaIg),
        ["CDX", "NA", "HY"] => Ok(CreditIndexFamily::CdxNaHy),
        ["ITRAXX", "EUROPE"] => Ok(CreditIndexFamily::ItraxxEurope),
        ["ITRAXX", "EUROPE", "CROSSOVER"] | ["ITRAXX", "CROSSOVER" | "XOVER"] => {
            Ok(CreditIndexFamily::ItraxxXover)
        }
        _ => Err(unsupported(format!("indexName={name}"))),
    }
}

/// Reads a `creditDefaultSwap`: the contract, its initial payment a fee.
pub(crate) fn read_cds<'a, 'd>(
    trade: El<'_, '_>,
    cds: El<'a, 'd>,
    trade_date: Date,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    cds.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "generalTerms",
            "feeLeg",
            "protectionTerms",
            "cashSettlementTerms",
            "physicalSettlementTerms",
        ],
        None,
    )?;
    let (instrument, fees) = contract(trade, cds, trade_date, None, ctx)?;
    let mut components = vec![Component::product(instrument)];
    for (n, fee) in fees.into_iter().enumerate() {
        components.push(Component {
            suffix: format!("/fee/{}", n + 1),
            instrument: fee,
            quantity: 1.0,
        });
    }
    Ok(Read {
        components,
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    })
}

/// Reads a `creditDefaultSwapOption`: an option on its contract, its premium
/// a fee.
pub(crate) fn read_option<'a, 'd>(
    trade: El<'_, '_>,
    option: El<'a, 'd>,
    trade_date: Date,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    option.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "buyerPartyReference",
            "sellerPartyReference",
            "optionType",
            "premium",
            "europeanExercise",
            "exerciseProcedure",
            "feature",
            "notionalReference",
            "settlementType",
            // Where the exercised contract is cleared: booking, not value.
            "clearingInstructions",
            "strike",
            "creditDefaultSwap",
        ],
        None,
    )?;
    let cds = option.req("creditDefaultSwap")?;
    let expiry = super::swaption::adjusted(
        option
            .req("europeanExercise")?
            .req("expirationDate")?
            .req("adjustableDate")?,
    )?;
    let (underlying, _) = contract(trade, cds, trade_date, Some(expiry), ctx)?;
    let kind = match option.req_text("optionType")? {
        "Payer" | "Call" => Side::Payer,
        "Receiver" | "Put" => Side::Receiver,
        other => return Err(unsupported(format!("optionType={other}"))),
    };
    let strike = option.req("strike")?;
    let strike = if let Some(spread) = strike.child("spread") {
        spread.decimal()?
    } else {
        let href = strike
            .req("strikeReference")?
            .attr("href")
            .ok_or_else(|| strike.bad_value("strikeReference without an href"))?;
        strike
            .0
            .document()
            .descendants()
            .find(|n| n.is_element() && n.attribute("id") == Some(href))
            .map(El)
            .ok_or_else(|| strike.bad_value("no element carries the strikeReference id"))?
            .decimal()?
    };
    let knocks_out = option
        .child("feature")
        .is_some_and(|f| f.child("knock").is_some_and(|k| k.has("knockOut")));
    let (contract, style) = match underlying {
        AnyInstrument::Cds(c) => (
            c,
            if knocks_out {
                CdsOptionStyle::SingleName
            } else {
                CdsOptionStyle::FrontEndProtection
            },
        ),
        AnyInstrument::IndexCds(i) => (i.cds, CdsOptionStyle::Index),
        _ => unreachable!("contract reads a CDS"),
    };
    let short = !ctx.is_us(option, "buyer")?;
    let built = CreditDefaultSwapOption::new(contract, expiry, strike, kind, short, style)
        .map_err(|e| FpmlError::Build(e.to_string()))?;
    let mut components = vec![Component::product(AnyInstrument::CdsOption(Box::new(
        built,
    )))];
    for (n, fee) in premiums(option, ctx)?.into_iter().enumerate() {
        components.push(Component {
            suffix: format!("/premium/{}", n + 1),
            instrument: fee,
            quantity: 1.0,
        });
    }
    Ok(Read {
        components,
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An index name reads as its family, with or without the publisher's
    /// prefix and the series that follows it.
    #[test]
    fn an_index_name_reads_as_its_family() {
        let rows = [
            ("CDX NA IG Series 46", CreditIndexFamily::CdxNaIg),
            ("CDX NA HY Series 47", CreditIndexFamily::CdxNaHy),
            ("Dow Jones CDX NA HY Series 47", CreditIndexFamily::CdxNaHy),
            ("iTraxx Europe Series 46", CreditIndexFamily::ItraxxEurope),
            (
                "iTraxx Europe Crossover Series 46",
                CreditIndexFamily::ItraxxXover,
            ),
            ("iTraxx Crossover Series 46", CreditIndexFamily::ItraxxXover),
        ];
        for (name, family) in rows {
            assert_eq!(index_family(name).ok(), Some(family), "{name}");
        }
    }

    /// A sector or sub-index is not one of the families.
    #[test]
    fn a_sub_index_is_refused() {
        assert!(index_family("CDX NA IG HVOL Series 46").is_err());
        assert!(index_family("iTraxx Europe Senior Financials Series 46").is_err());
    }
}
