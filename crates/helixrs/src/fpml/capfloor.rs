//! A `capFloor`, a `fra`, a `bulletPayment` and a `termDeposit`.
//!
//! A cap or floor is read on the coupons of its own `capFloorStream`, so the
//! options share every fixing, accrual and payment date the stream states.
//! A strike schedule that steps is one strip per run of equal strike, and a
//! collar is its cap and its floor, bought and sold.

use super::Read;
use super::document::{El, FpmlError, unsupported};
use super::index;
use super::swap::{Adjustment, Offset, stream};
use super::trade::{Component, Context, payment};
use crate::cashflows::coupons::AnyCoupon;
use crate::instruments::AnyInstrument;
use crate::instruments::cap_floor::{CapFloorKind, InterestRateCapFloor};
use crate::instruments::rates::ForwardRateAgreement;
use crate::statics::indices::{AnyIndex, registry};
use crate::statics::money::Currency;

/// Reads a `capFloor`: one strip per run of equal strike for each of its cap
/// and floor schedules, then its premiums and additional payments as fees.
pub(crate) fn read_cap_floor<'a, 'd>(
    cap_floor: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    cap_floor.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "capFloorStream",
            "premium",
            "additionalPayment",
        ],
        None,
    )?;
    let read = stream(cap_floor.req("capFloorStream")?, 1, &ctx.us)?;
    if read.bounds.is_empty() {
        return Err(FpmlError::Missing {
            element: "capRateSchedule or floorRateSchedule".to_string(),
            under: "capFloorStream".to_string(),
        });
    }
    let code = read
        .index
        .clone()
        .ok_or_else(|| unsupported("a capFloorStream without a floating rate"))?;
    let tenor_years = match registry::lookup(&code) {
        Some(AnyIndex::Ibor(i)) => i.tenor.in_months().map(|m| f64::from(m) / 12.0),
        _ => None,
    }
    .ok_or_else(|| unsupported(format!("a cap or floor on {code}")))?;
    let coupons: Vec<AnyCoupon> = read.leg.coupons().to_vec();
    let mut components = Vec::new();
    let mut count = [0usize; 2];
    for bound in &read.bounds {
        let kind = if bound.cap {
            CapFloorKind::Cap
        } else {
            CapFloorKind::Floor
        };
        // We buy when the buying role is ours: the stream's receiver where
        // the receiver buys, its payer otherwise.
        let we_buy = bound.receiver_buys != read.we_pay;
        let mut runs: Vec<(f64, Vec<AnyCoupon>)> = Vec::new();
        for coupon in &coupons {
            let AnyCoupon::Ibor(c) = coupon else {
                return Err(unsupported(format!(
                    "a {} coupon in a capFloorStream",
                    coupon.kind()
                )));
            };
            let strike = bound.strikes.at(c.accrual_start);
            match runs.last_mut() {
                Some((s, run)) if *s == strike => run.push(coupon.clone()),
                _ => runs.push((strike, vec![coupon.clone()])),
            }
        }
        for (strike, run) in runs {
            let strip = InterestRateCapFloor::on_coupons(
                run,
                strike,
                kind,
                read.currency,
                code.clone(),
                tenor_years,
                ctx.collateral(read.currency),
            )
            .map_err(|e| FpmlError::Build(e.to_string()))?;
            let slot = usize::from(!bound.cap);
            count[slot] += 1;
            components.push(Component {
                suffix: if components.is_empty() {
                    String::new()
                } else {
                    format!(
                        "/{}/{}",
                        if bound.cap { "cap" } else { "floor" },
                        count[slot]
                    )
                },
                instrument: AnyInstrument::InterestRateCapFloor(Box::new(strip)),
                quantity: if we_buy { 1.0 } else { -1.0 },
            });
        }
    }
    let mut fees = 0;
    for (kind, name) in [("premium", "premium"), ("fee", "additionalPayment")] {
        for p in cap_floor.children(name) {
            if let Some(fee) = payment(p, ctx)? {
                fees += 1;
                components.push(Component {
                    suffix: format!("/{kind}/{fees}"),
                    instrument: fee,
                    quantity: 1.0,
                });
            }
        }
    }
    Ok(Read {
        components,
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    })
}

/// Reads a `fra`: an FRA on its index from its adjusted dates, fixing the
/// stated offset before its effective date, on the buyer's side.
pub(crate) fn read_fra<'a, 'd>(
    fra: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    fra.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "buyerPartyReference",
            "sellerPartyReference",
            "adjustedEffectiveDate",
            "adjustedTerminationDate",
            "paymentDate",
            "fixingDateOffset",
            "dayCountFraction",
            "calculationPeriodNumberOfDays",
            "notional",
            "fixedRate",
            "floatingRateIndex",
            "indexTenor",
            "fraDiscounting",
        ],
        None,
    )?;
    match fra.child("fraDiscounting").map(El::text) {
        None | Some("ISDA") => {}
        Some(other) => return Err(unsupported(format!("fraDiscounting={other}"))),
    }
    if fra.children("indexTenor").count() != 1 {
        return Err(unsupported("fra with an interpolated indexTenor"));
    }
    let start = fra.req("adjustedEffectiveDate")?.date()?;
    let end = fra.req("adjustedTerminationDate")?.date()?;
    let offset = fra.req("fixingDateOffset")?;
    let fixing = Offset::read(offset, None)?.from(start, &Adjustment::read(offset)?);
    let notional = fra.req("notional")?;
    let currency: Currency = notional.req("currency")?.parse()?;
    let tenor = fra.req("indexTenor")?;
    let tenor = crate::statics::time::period::Period::new(
        tenor.req("periodMultiplier")?.integer()?,
        match tenor.req_text("period")? {
            "M" => crate::statics::time::period::PeriodUnit::Month,
            "W" => crate::statics::time::period::PeriodUnit::Week,
            "Y" => crate::statics::time::period::PeriodUnit::Year,
            "D" => crate::statics::time::period::PeriodUnit::Day,
            _ => return Err(tenor.req("period")?.bad_value("not D, W, M or Y")),
        },
    );
    let index = index::resolve(fra.req_text("floatingRateIndex")?, &tenor)?;
    let mut contract = ForwardRateAgreement::new(crate::ForwardRateAgreementTerms {
        index: index.code(),
        currency,
        accrual_start: start,
        accrual_end: end,
        fixing_date: fixing,
        day_count: fra.req("dayCountFraction")?.parse()?,
        notional: notional.req("amount")?.decimal()?,
        struck_rate: fra.req("fixedRate")?.decimal()?,
    });
    contract.collateral = ctx.collateral(currency);
    if !ctx.is_us(fra, "buyer")? {
        contract = contract.with_side(crate::statics::conventions::Side::Receiver);
    }
    Ok(Read {
        components: vec![Component::product(AnyInstrument::Fra(contract))],
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    })
}

/// Reads a `termDeposit`: a money-market deposit over its stated dates, lent
/// by the payer (the depositor) and borrowed by the receiver (the taker). The
/// stated `interest` and `payment` flows are what the terms imply and are not
/// read; a dual-currency deposit's `features` is refused by name.
pub(crate) fn read_term_deposit<'a, 'd>(
    deposit: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    deposit.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "payerPartyReference",
            "receiverPartyReference",
            "startDate",
            "maturityDate",
            "principal",
            "fixedRate",
            "dayCountFraction",
            "interest",
            "payment",
        ],
        None,
    )?;
    let principal = deposit.req("principal")?;
    let currency: Currency = principal.req("currency")?.parse()?;
    let direction = if ctx.is_us(deposit, "payer")? {
        crate::MoneyMarketDirection::Lend
    } else {
        crate::MoneyMarketDirection::Borrow
    };
    let mut contract = crate::MoneyMarket::over(
        crate::MoneyMarketKind::Deposit,
        direction,
        currency,
        deposit.req("startDate")?.date()?,
        deposit.req("maturityDate")?.date()?,
        deposit.req("dayCountFraction")?.parse()?,
        principal.req("amount")?.decimal()?,
        deposit.req("fixedRate")?.decimal()?,
    );
    contract.collateral = ctx.collateral(currency);
    Ok(Read {
        components: vec![Component::product(AnyInstrument::MoneyMarket(Box::new(
            contract,
        )))],
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    })
}

/// Reads a `bulletPayment`: its one payment as a dated amount on our side.
pub(crate) fn read_bullet<'a, 'd>(
    bullet: El<'a, 'd>,
    ctx: &Context<'_>,
) -> Result<Read<'a, 'd>, FpmlError> {
    bullet.only(
        &[
            "productType",
            "productId",
            "primaryAssetClass",
            "secondaryAssetClass",
            "payment",
        ],
        None,
    )?;
    let fee = payment(bullet.req("payment")?, ctx)?.ok_or_else(|| {
        unsupported("a bulletPayment the reporting party neither pays nor receives")
    })?;
    Ok(Read {
        components: vec![Component::product(fee)],
        underlying: None,
        streams: None,
        leg_of_stream: Vec::new(),
    })
}
