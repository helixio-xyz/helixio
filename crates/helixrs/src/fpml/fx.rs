//! FX products: `fxSingleLeg` (spot, forward, NDF), `fxSwap`, a European or
//! American vanilla `fxOption` (NDO included), and a `strategy` of them.
//!
//! A forward's base is the quoted pair's first currency where the rate is
//! quoted per unit of it, the second otherwise; its amounts are the stated
//! ones, signed for the reporting party. An option is on its put currency
//! where the strike is quoted in call currency per put currency, and on its
//! call currency otherwise, so the strike is always quote per base.

use jiff::civil::Date;

use super::Read;
use super::document::{El, FpmlError, built, unsupported};
use super::settlement::pair_source;
use super::swaption::premiums;
use super::trade::{Component, Context};
use crate::instruments::AnyInstrument;
use crate::instruments::fx::{FxForward, FxOption, FxSwap, Strike};
use crate::models::analytic::OptionKind;
use crate::statics::money::Currency;

/// One `exchangedCurrency`: its currency, its amount, and whether we receive.
fn exchanged(el: El<'_, '_>, ctx: &Context<'_>) -> Result<(Currency, f64, bool), FpmlError> {
    let amount = el.req("paymentAmount")?;
    Ok((
        amount.req("currency")?.parse()?,
        amount.req("amount")?.decimal()?,
        ctx.is_us(el, "receiver")?,
    ))
}

/// The fixing a `fixing` element states: its series and its date.
fn fixing(
    fixing: El<'_, '_>,
    reference: Currency,
    settlement: Currency,
) -> Result<(String, Date), FpmlError> {
    let source = fixing
        .child("fxSpotRateSource")
        .and_then(|s| s.child("primaryRateSource"))
        .map_or_else(
            || "an unstated source".to_string(),
            |p| {
                format!(
                    "{} {}",
                    p.child("rateSource").map_or("", |e| e.text()),
                    p.child("rateSourcePage").map_or("", |e| e.text())
                )
            },
        );
    Ok((
        pair_source(reference, settlement, source.trim())?,
        fixing.req("fixingDate")?.date()?,
    ))
}

/// A leg of FX: an `fxSingleLeg`, or one leg of an `fxSwap`.
fn forward(leg: El<'_, '_>, ctx: &Context<'_>) -> Result<FxForward, FpmlError> {
    leg.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "exchangedCurrency1",
            "exchangedCurrency2",
            "dealtCurrency",
            "tenorPeriod",
            "tradeIdentifierReference",
            "valueDate",
            "exchangeRate",
            "nonDeliverableSettlement",
            // What the agent does when the fixing fails to print.
            "disruption",
        ],
        None,
    )?;
    let one = exchanged(leg.req("exchangedCurrency1")?, ctx)?;
    let two = exchanged(leg.req("exchangedCurrency2")?, ctx)?;
    if one.2 == two.2 {
        return Err(unsupported("both currencies received by the same party"));
    }
    let pair = leg.req("exchangeRate")?.req("quotedCurrencyPair")?;
    let first: Currency = pair.req("currency1")?.parse()?;
    let base_is_first = match pair.req_text("quoteBasis")? {
        "Currency2PerCurrency1" => true,
        "Currency1PerCurrency2" => false,
        other => return Err(unsupported(format!("quoteBasis={other}"))),
    };
    let base_ccy = if base_is_first {
        first
    } else {
        pair.req("currency2")?.parse()?
    };
    let (base, quote) = if one.0 == base_ccy {
        (one, two)
    } else {
        (two, one)
    };
    if base.0 != base_ccy {
        return Err(unsupported("an exchangeRate on another pair"));
    }
    let base_amount = if base.2 { base.1 } else { -base.1 };
    let mut fwd = FxForward::new(
        base.0,
        quote.0,
        base_amount,
        quote.1 / base.1,
        leg.req("valueDate")?.date()?,
    )
    .with_collateral(ctx.collateral(base.0), ctx.collateral(quote.0));
    if let Some(nd) = leg.child("nonDeliverableSettlement") {
        let settle: Currency = nd.req("settlementCurrency")?.parse()?;
        let reference = if settle == base.0 { quote.0 } else { base.0 };
        let (source, date) = fixing(nd.req("fixing")?, reference, settle)?;
        fwd = fwd
            .cash_settled(source.as_str(), date, settle)
            .map_err(built)?;
    }
    Ok(fwd)
}

/// A European or American vanilla `fxOption`, its quantity from the buyer.
fn option(el: El<'_, '_>, ctx: &Context<'_>) -> Result<(AnyInstrument, f64), FpmlError> {
    el.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "buyerPartyReference",
            "sellerPartyReference",
            "europeanExercise",
            "americanExercise",
            "putCurrencyAmount",
            "callCurrencyAmount",
            "strike",
            "spotRate",
            "premium",
            "cashSettlement",
            "strategyComponentIdentifier",
        ],
        None,
    )?;
    // Limitation: an American option is exercisable from today, whatever
    // commencement date it states, and delivers on its latest value date.
    let american = el.child("americanExercise");
    let (expiry, delivery) = if let Some(a) = american {
        (
            a.req("expiryDate")?.date()?,
            a.req("latestValueDate")?.date()?,
        )
    } else {
        let exercise = el.req("europeanExercise")?;
        (
            exercise.req("expiryDate")?.date()?,
            exercise.req("valueDate")?.date()?,
        )
    };
    let amount = |name: &str| -> Result<(Currency, f64), FpmlError> {
        let a = el.req(name)?;
        Ok((a.req("currency")?.parse()?, a.req("amount")?.decimal()?))
    };
    let (put, call) = (amount("putCurrencyAmount")?, amount("callCurrencyAmount")?);
    let strike = el.req("strike")?;
    let rate = strike.req("rate")?.decimal()?;
    // The strike is quote per base: on the put currency where it is quoted
    // in call per put, a put on it; on the call currency otherwise, a call.
    let (base, quote, kind) = match strike.req_text("strikeQuoteBasis")? {
        "CallCurrencyPerPutCurrency" => (put, call, OptionKind::Put),
        "PutCurrencyPerCallCurrency" => (call, put, OptionKind::Call),
        other => return Err(unsupported(format!("strikeQuoteBasis={other}"))),
    };
    let mut opt = FxOption::new(
        base.0,
        quote.0,
        base.1,
        kind,
        expiry,
        delivery,
        Strike::Absolute(rate),
    );
    if american.is_some() {
        opt = opt.american();
    }
    opt.base_collateral = ctx.collateral(base.0);
    opt.quote_collateral = ctx.collateral(quote.0);
    if let Some(cash) = el.child("cashSettlement") {
        let settle: Currency = cash.req("settlementCurrency")?.parse()?;
        let reference = if settle == base.0 { quote.0 } else { base.0 };
        let (source, date) = fixing(cash.req("fixing")?, reference, settle)?;
        opt = opt
            .cash_settled(source.as_str(), date, settle)
            .map_err(built)?;
    }
    let quantity = if ctx.is_us(el, "buyer")? { 1.0 } else { -1.0 };
    Ok((AnyInstrument::FxOption(opt), quantity))
}

/// The components one FX product books, the product first, premiums after.
fn components(el: El<'_, '_>, ctx: &Context<'_>) -> Result<Vec<Component>, FpmlError> {
    let mut out = match el.name() {
        "fxSingleLeg" => vec![Component::product(AnyInstrument::FxForward(forward(
            el, ctx,
        )?))],
        "fxSwap" => {
            el.only(
                &[
                    "productType",
                    "productId",
                    "primaryAssetClass",
                    "secondaryAssetClass",
                    "nearLeg",
                    "farLeg",
                ],
                None,
            )?;
            let swap = FxSwap::new(
                forward(el.req("nearLeg")?, ctx)?,
                forward(el.req("farLeg")?, ctx)?,
            )
            .map_err(built)?;
            vec![Component::product(AnyInstrument::FxSwap(swap))]
        }
        "fxOption" => {
            let (instrument, quantity) = option(el, ctx)?;
            vec![Component {
                suffix: String::new(),
                instrument,
                quantity,
            }]
        }
        other => return Err(unsupported(format!("trade/{other}"))),
    };
    for (n, fee) in premiums(el, ctx)?.into_iter().enumerate() {
        out.push(Component {
            suffix: format!("/premium/{}", n + 1),
            instrument: fee,
            quantity: 1.0,
        });
    }
    Ok(out)
}

/// Reads an FX product, or a `strategy` of them, one component set per leg.
pub(crate) fn read<'a, 'd>(el: El<'a, 'd>, ctx: &Context<'_>) -> Result<Read<'a, 'd>, FpmlError> {
    let components = if el.name() == "strategy" {
        let mut all: Vec<Component> = Vec::new();
        let mut legs = 0;
        for child in el.elements() {
            match child.name() {
                "productType"
                | "productId"
                | "primaryAssetClass"
                | "secondaryAssetClass"
                | "strategyComponentIdentifier"
                | "premiumProductReference" => continue,
                "fxSingleLeg" | "fxSwap" | "fxOption" => {}
                other => return Err(unsupported(format!("strategy/{other}"))),
            }
            legs += 1;
            for mut c in components(child, ctx)? {
                if legs > 1 {
                    c.suffix = format!("/leg/{legs}{}", c.suffix);
                }
                all.push(c);
            }
        }
        all
    } else {
        components(el, ctx)?
    };
    Ok(Read {
        components,
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    })
}
