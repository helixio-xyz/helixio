//! An inflation swap: a fixed stream against an `inflationRateCalculation`
//! stream, read as a zero-coupon or a year-on-year inflation swap from the
//! streams' terms and dates.
//!
//! Both observe the index on the inflation stream's unadjusted period
//! boundaries and pay on them rolled under its payment date adjustments,
//! which must land on the payments the stream states.
//!
//! Zero-coupon: each stream pays once, on its accrual end. The fixed side
//! accrues simply over its one period on its stated day count, as the stream
//! states it; the inflation side pays the index ratio over the period.
//!
//! Year-on-year: both streams pay every period on the same dates, each
//! period's own accrual end, every observation read under the trade's stated
//! interpolation.

use super::document::{FpmlError, unsupported};
use super::swap::StreamLeg;
use super::trade::Context;
use crate::cashflows::coupons::AnyCoupon;
use crate::instruments::AnyInstrument;
use crate::instruments::rates::{YoyInflationSwap, ZeroCouponInflationSwap};
use crate::statics::conventions::{AccrualCompounding, BusinessDayConvention};

#[allow(clippy::too_many_lines)]
pub(crate) fn read(
    first: StreamLeg,
    second: StreamLeg,
    ctx: &Context<'_>,
) -> Result<(AnyInstrument, [usize; 2]), FpmlError> {
    let (inflation, fixed, legs) = match (first.inflation.is_some(), second.inflation.is_some()) {
        (true, false) => (first, second, [1, 0]),
        (false, true) => (second, first, [0, 1]),
        _ => return Err(unsupported("two inflation streams")),
    };
    if inflation.we_pay == fixed.we_pay {
        return Err(unsupported(
            "both streams on the same side of the reporting party",
        ));
    }
    if inflation.currency != fixed.currency {
        return Err(unsupported(format!(
            "an inflation stream in {} against a fixed stream in {}",
            inflation.currency, fixed.currency
        )));
    }
    let rates: Vec<(f64, crate::statics::daycounts::DayCountFraction)> = fixed
        .leg
        .coupons()
        .iter()
        .map(|c| match c {
            AnyCoupon::Fixed(f) => Ok((f.fixed_rate, f.day_count)),
            other => Err(unsupported(format!(
                "a {} coupon against an inflation stream",
                other.kind()
            ))),
        })
        .collect::<Result<_, _>>()?;
    let Some(&(rate, day_count)) = rates.first() else {
        return Err(unsupported("a fixed stream without coupons"));
    };
    if rates.iter().any(|(r, _)| *r != rate) {
        return Err(unsupported(
            "fixedRateSchedule/step against an inflation stream",
        ));
    }
    let terms = inflation.inflation.as_ref().expect("matched above");
    let index = terms.index.code();
    let currency = inflation.currency;
    for &(_, end, pay) in inflation.payments.iter().chain(&fixed.payments) {
        if pay != end {
            return Err(unsupported(
                "an inflation swap payment off its period's end",
            ));
        }
    }

    // Observations read the boundaries before any roll; only payments roll.
    let (Some(boundaries), Some(roll)) = (
        inflation.unadjusted.as_deref(),
        inflation.payment_adjustment.as_ref(),
    ) else {
        return Err(unsupported(
            "an inflation stream whose unadjusted and adjusted calculation periods differ in number",
        ));
    };
    let rolls = roll.convention != BusinessDayConvention::Unadjusted;
    // The rolled unadjusted end must be the payment the stream states.
    let check = |end: jiff::civil::Date, rolled: jiff::civil::Date, stated: jiff::civil::Date| {
        if rolled == stated {
            Ok(())
        } else {
            Err(unsupported(format!(
                "an inflation payment on {stated} where its unadjusted period end {end} rolls to {rolled}"
            )))
        }
    };

    let instrument = if let ([only_inflation], [only_fixed]) =
        (inflation.payments.as_slice(), fixed.payments.as_slice())
    {
        if only_inflation != only_fixed {
            return Err(unsupported("zero-coupon streams on different dates"));
        }
        let (start, end) = (boundaries[0], boundaries[boundaries.len() - 1]);
        let mut swap = ZeroCouponInflationSwap::new(
            currency,
            index,
            start,
            end,
            inflation.notional(),
            rate,
            terms.lag_months,
        )
        .accruing(day_count, AccrualCompounding::Simple)
        .with_interpolation(terms.interpolation);
        if let Some(level) = terms.base_level {
            swap = swap.with_base_index(level);
        }
        if rolls {
            swap = swap.with_payment_calendar(roll.calendar.clone(), roll.convention);
        }
        check(end, swap.payment_date(), only_inflation.2)?;
        if !fixed.we_pay {
            swap = swap.with_receives(crate::instruments::rates::InflationReceives::Fixed);
        }
        swap.collateral = ctx.collateral(currency);
        AnyInstrument::ZeroCouponInflationSwap(Box::new(swap))
    } else {
        if inflation.per_payment != 1 {
            return Err(unsupported(
                "an inflation calculationPeriodFrequency shorter than its paymentFrequency",
            ));
        }
        if inflation.payments != fixed.payments {
            return Err(unsupported(
                "year-on-year streams paying on different periods",
            ));
        }
        if terms.base_level.is_some() {
            return Err(unsupported("initialIndexLevel on a year-on-year swap"));
        }
        let mut swap = YoyInflationSwap::from_dates(
            currency,
            index,
            boundaries.to_vec(),
            inflation.notional(),
            rate,
            terms.lag_months,
        )
        .accruing(day_count)
        .with_interpolation(terms.interpolation);
        if rolls {
            swap = swap.with_payment_calendar(roll.calendar.clone(), roll.convention);
        }
        for (&end, &(_, _, stated)) in boundaries[1..].iter().zip(&inflation.payments) {
            check(end, swap.payment_date(end), stated)?;
        }
        if !fixed.we_pay {
            swap = swap.with_receives(crate::instruments::rates::InflationReceives::Fixed);
        }
        swap.collateral = ctx.collateral(currency);
        AnyInstrument::YoyInflationSwap(Box::new(swap))
    };
    Ok((instrument, legs))
}
