//! The swap wrappers: a `swaption` on its swap, a `cancelableProvision`
//! cancelling one, and an `earlyTerminationProvision` ending one at market.
//!
//! A wrapper is represented, never stripped: a swaption is a European or
//! Bermudan swaption, a cancelable swap a callable swap. An early
//! termination settled in cash at the swap's market value, mandatory or at a
//! party's option, transfers no value on exercise, so the trade reads as the
//! full swap. Exercise helixio does not value (American) is refused by name.

use jiff::civil::Date;

use super::Read;
use super::document::{El, FpmlError, unsupported};
use super::swap::{Adjustment, Offset, read as read_swap};
use super::trade::{Component, Context, payment};
use crate::cashflows::coupons::{AnyCoupon, Direction};
use crate::instruments::AnyInstrument;
use crate::instruments::swaptions::{
    BermudanSwaption, CallableBy, CallableSwap, EuropeanSwaption, SwaptionSettlement,
    SwaptionUnderlying,
};
use crate::statics::conventions::Side;

/// The adjusted dates `el` states: an `adjustableDate`, `adjustableDates`,
/// a `relativeDate` or `relativeDates` off another dated element, or its own
/// `unadjustedDate` and `dateAdjustments`.
pub(crate) fn dates(el: El<'_, '_>) -> Result<Vec<Date>, FpmlError> {
    // A bare date element, such as a `tradeDate` a relative date points at.
    if el.elements().next().is_none() {
        return Ok(vec![el.date()?]);
    }
    if let Some(one) = el.child("adjustableDate") {
        return dates(one);
    }
    if let Some(many) = el.child("adjustableDates") {
        let adjustment = Adjustment::read(many.req("dateAdjustments")?)?;
        return many
            .children("unadjustedDate")
            .map(|d| Ok(adjustment.apply(d.date()?)))
            .collect();
    }
    if let Some(relative) = el
        .child("relativeDate")
        .or_else(|| el.child("relativeDates"))
    {
        let href = relative
            .req("dateRelativeTo")?
            .attr("href")
            .ok_or_else(|| relative.bad_value("dateRelativeTo without an href"))?;
        let base = referenced(relative, href)?;
        let offset = Offset::read(relative, None)?;
        let adjustment = Adjustment::read(relative)?;
        return Ok(base
            .into_iter()
            .map(|d| offset.from(d, &adjustment))
            .collect());
    }
    if let Some(adjusted) = el.child("adjustedDate") {
        return Ok(vec![adjusted.date()?]);
    }
    let unadjusted = el.req("unadjustedDate")?.date()?;
    let adjustment = Adjustment::read(el.req("dateAdjustments")?)?;
    Ok(vec![adjustment.apply(unadjusted)])
}

/// The one adjusted date `el` states.
pub(crate) fn adjusted(el: El<'_, '_>) -> Result<Date, FpmlError> {
    match dates(el)?.as_slice() {
        [one] => Ok(*one),
        _ => Err(unsupported(format!(
            "{} with more than one date",
            el.name()
        ))),
    }
}

/// The dates of the element carrying `id`: an exercise's expiry, or the
/// element's own dates.
fn referenced(from: El<'_, '_>, id: &str) -> Result<Vec<Date>, FpmlError> {
    let target = from
        .0
        .document()
        .descendants()
        .find(|n| n.is_element() && n.attribute("id") == Some(id))
        .map(El)
        .ok_or_else(|| FpmlError::Value {
            element: "dateRelativeTo".to_string(),
            text: id.to_string(),
            reason: "no element carries that id".to_string(),
        })?;
    match target.name() {
        "europeanExercise" => dates(target.req("expirationDate")?),
        _ => dates(target),
    }
}

/// The exercise dates an exercise element states, refusing American.
fn exercise_dates(owner: El<'_, '_>) -> Result<(Vec<Date>, bool), FpmlError> {
    if owner.has("americanExercise") {
        return Err(unsupported(format!("{}/americanExercise", owner.name())));
    }
    if let Some(european) = owner.child("europeanExercise") {
        return Ok((dates(european.req("expirationDate")?)?, true));
    }
    if let Some(bermuda) = owner.child("bermudaExercise") {
        return Ok((dates(bermuda.req("bermudaExerciseDates")?)?, false));
    }
    Err(FpmlError::Missing {
        element: "europeanExercise or bermudaExercise".to_string(),
        under: owner.name().to_string(),
    })
}

/// The swap as a swaption's underlying, with its uniform fixed rate.
fn underlying(swap: AnyInstrument) -> Result<(SwaptionUnderlying, f64), FpmlError> {
    let underlying = match swap {
        AnyInstrument::Vanilla(s) => SwaptionUnderlying::Vanilla(s),
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s),
        other => {
            return Err(unsupported(format!(
                "an option on a {}",
                other.product_name()
            )));
        }
    };
    let mut rates = underlying.fixed().coupons().iter().filter_map(|c| match c {
        AnyCoupon::Fixed(f) => Some(f.fixed_rate),
        _ => None,
    });
    let strike = rates
        .next()
        .ok_or_else(|| unsupported("an option on a swap without fixed coupons"))?;
    if rates.any(|r| r != strike) {
        return Err(unsupported("fixedRateSchedule/step under an option"));
    }
    Ok((underlying, strike))
}

/// Reads a `swaption`: a European or Bermudan swaption on its swap, its
/// premium as a fee, a straddle as a payer and a receiver.
pub(crate) fn read<'a, 'd>(
    swaption: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    swaption.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "buyerPartyReference",
            "sellerPartyReference",
            "premium",
            "europeanExercise",
            "bermudaExercise",
            "americanExercise",
            "exerciseProcedure",
            "calculationAgent",
            "cashSettlement",
            "physicalSettlement",
            "swaptionStraddle",
            "swaptionAdjustedDates",
            "swap",
        ],
        None,
    )?;
    let swap = swaption.req("swap")?;
    let (instrument, legs) = read_swap(swap, ctx)?;
    let (swap_instrument, strike) = underlying(instrument.clone())?;
    let (exercise, european) = exercise_dates(swaption)?;
    let we_buy = ctx.is_us(swaption, "buyer")?;
    // The underlying is read from our side: the buyer pays fixed where we
    // pay fixed and buy, or receive fixed and sell.
    let we_pay_fixed = swap_instrument.fixed().direction() == Direction::Pay;
    let kind = if we_pay_fixed == we_buy {
        Side::Payer
    } else {
        Side::Receiver
    };
    let quantity = if we_buy { 1.0 } else { -1.0 };
    let build = |kind: Side| -> Result<AnyInstrument, FpmlError> {
        let built =
            |e: crate::instruments::swaptions::SwaptionError| FpmlError::Build(e.to_string());
        if european {
            let [expiry] = exercise.as_slice() else {
                return Err(unsupported("europeanExercise with more than one expiry"));
            };
            let mut option = EuropeanSwaption::new(swap_instrument.clone(), *expiry, strike, kind)
                .map_err(built)?;
            if let Some(cash) = swaption.child("cashSettlement") {
                cash_method(cash)?;
                option = option.with_settlement(SwaptionSettlement::Cash);
            }
            Ok(AnyInstrument::EuropeanSwaption(Box::new(option)))
        } else {
            if swaption.has("cashSettlement") {
                return Err(unsupported("swaption/cashSettlement under bermudaExercise"));
            }
            Ok(AnyInstrument::BermudanSwaption(Box::new(
                BermudanSwaption::new(swap_instrument.clone(), exercise.clone(), strike, kind)
                    .map_err(built)?,
            )))
        }
    };
    let mut components = vec![Component {
        suffix: String::new(),
        instrument: build(kind)?,
        quantity,
    }];
    if swaption
        .child("swaptionStraddle")
        .map(El::boolean)
        .transpose()?
        == Some(true)
    {
        let other = match kind {
            Side::Payer => Side::Receiver,
            Side::Receiver => Side::Payer,
        };
        components.push(Component {
            suffix: "/straddle/1".to_string(),
            instrument: build(other)?,
            quantity,
        });
    }
    for (n, fee) in premiums(swaption, ctx)?.into_iter().enumerate() {
        components.push(Component {
            suffix: format!("/premium/{}", n + 1),
            instrument: fee,
            quantity: 1.0,
        });
    }
    Ok(Read {
        components,
        underlying: Some(instrument),
        streams: Some(swap),
        leg_of_stream: legs.to_vec(),
    })
}

/// The premiums an option states, each as a dated amount on our side.
pub(crate) fn premiums(
    option: El<'_, '_>,
    ctx: &Context<'_>,
) -> Result<Vec<AnyInstrument>, FpmlError> {
    Ok(option
        .children("premium")
        .map(|p| payment(p, ctx))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect())
}

/// The cash settlement method helixio values: par yield curve, unadjusted.
fn cash_method(cash: El<'_, '_>) -> Result<(), FpmlError> {
    match cash.elements().find(|e| e.name().ends_with("Method")) {
        Some(m) if m.name() == "parYieldCurveUnadjustedMethod" => Ok(()),
        Some(m) => Err(unsupported(format!("cashSettlement/{}", m.name()))),
        None => Err(FpmlError::Missing {
            element: "a cash settlement method".to_string(),
            under: "cashSettlement".to_string(),
        }),
    }
}

/// A swap read with its provisions: cancelable as a callable swap, early
/// termination at market as the swap itself.
pub(crate) fn provisions(
    swap: El<'_, '_>,
    instrument: AnyInstrument,
    ctx: &Context<'_>,
) -> Result<(AnyInstrument, Option<AnyInstrument>), FpmlError> {
    if let Some(termination) = swap.child("earlyTerminationProvision") {
        for kind in termination.elements() {
            match kind.name() {
                "mandatoryEarlyTermination" | "optionalEarlyTermination"
                    if kind.has("cashSettlement") => {}
                "mandatoryEarlyTermination" | "optionalEarlyTermination" => {
                    return Err(unsupported(format!(
                        "{} without cashSettlement",
                        kind.name()
                    )));
                }
                // Dates the agent fixes for the exercise; no economics.
                "mandatoryEarlyTerminationDateTenor" | "optionalEarlyTerminationParameters" => {}
                other => return Err(unsupported(format!("earlyTerminationProvision/{other}"))),
            }
            if kind.name() == "optionalEarlyTermination" {
                exercise_dates(kind)?;
            }
        }
    }
    let Some(cancel) = swap.child("cancelableProvision") else {
        return Ok((instrument, None));
    };
    let (swap_instrument, _) = underlying(instrument.clone())?;
    let (exercise, _) = exercise_dates(cancel)?;
    let callable_by = if ctx.is_us(cancel, "buyer")? {
        CallableBy::Holder
    } else {
        CallableBy::Counterparty
    };
    let callable = CallableSwap::new(swap_instrument, exercise, callable_by)
        .map_err(|e| FpmlError::Build(e.to_string()))?;
    Ok((
        AnyInstrument::CallableSwap(Box::new(callable)),
        Some(instrument),
    ))
}
