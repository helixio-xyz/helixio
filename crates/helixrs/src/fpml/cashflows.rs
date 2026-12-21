//! The `cashflows` block a stream may carry: what the document itself says
//! the stream pays, read verbatim so the generated schedule can be held to it.

use jiff::civil::Date;

use super::document::{El, FpmlError};

/// One `paymentCalculationPeriod` of a stream's stated cashflows.
///
/// A compounding payment spans several calculation periods: the accrual runs
/// from the first period's start to the last period's end, the notional is
/// the first period's, and every period's fixing date is kept in order.
#[derive(Clone, Debug, PartialEq)]
pub struct StatedCashflow {
    /// The one-based swap stream the row belongs to, in document order.
    pub stream: usize,
    /// The adjusted payment date.
    pub payment_date: Date,
    /// The adjusted start of the first calculation period.
    pub accrual_start: Date,
    /// The adjusted end of the last calculation period.
    pub accrual_end: Date,
    /// The notional, where the document states one.
    pub notional: Option<f64>,
    /// The adjusted fixing dates, one per rate observation, in document order.
    pub fixing_dates: Vec<Date>,
}

/// One `principalExchange` of a stream's stated cashflows.
#[derive(Clone, Debug, PartialEq)]
pub struct StatedExchange {
    /// The one-based swap stream the exchange belongs to.
    pub stream: usize,
    /// The exchange date the block states: adjusted, else unadjusted.
    pub date: Date,
    /// The amount as stated, with the document's own sign.
    pub amount: f64,
}

/// What a stream's `cashflows` block states.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Stated {
    pub rows: Vec<StatedCashflow>,
    pub exchanges: Vec<StatedExchange>,
    /// The `cashflowsMatchParameters` flag, where the block carries one.
    pub matches_parameters: Option<bool>,
}

/// Reads stream `n`'s `cashflows` block, or nothing where it has none.
pub(crate) fn read(stream: El<'_, '_>, n: usize) -> Result<Stated, FpmlError> {
    let Some(block) = stream.child("cashflows") else {
        return Ok(Stated::default());
    };
    let matches_parameters = block
        .child("cashflowsMatchParameters")
        .map(El::boolean)
        .transpose()?;
    let exchanges = block
        .children("principalExchange")
        .map(|x| {
            Ok(StatedExchange {
                stream: n,
                // A block may state the exchange's unadjusted date alone.
                date: x
                    .child("adjustedPrincipalExchangeDate")
                    .map_or_else(|| x.req("unadjustedPrincipalExchangeDate"), Ok)?
                    .date()?,
                amount: x.req("principalExchangeAmount")?.decimal()?,
            })
        })
        .collect::<Result<_, FpmlError>>()?;
    let rows = block
        .children("paymentCalculationPeriod")
        .map(|p| row(p, n))
        .collect::<Result<_, FpmlError>>()?;
    Ok(Stated {
        rows,
        exchanges,
        matches_parameters,
    })
}

fn row(period: El<'_, '_>, n: usize) -> Result<StatedCashflow, FpmlError> {
    let payment_date = period.req("adjustedPaymentDate")?.date()?;
    let calcs: Vec<_> = period.children("calculationPeriod").collect();
    let (Some(first), Some(last)) = (calcs.first(), calcs.last()) else {
        return Err(FpmlError::Missing {
            element: "calculationPeriod".to_string(),
            under: "paymentCalculationPeriod".to_string(),
        });
    };
    let mut fixing_dates = Vec::new();
    for calc in &calcs {
        if let Some(definition) = calc.child("floatingRateDefinition") {
            for observation in definition.children("rateObservation") {
                if let Some(date) = observation.child("adjustedFixingDate") {
                    fixing_dates.push(date.date()?);
                }
            }
        }
    }
    Ok(StatedCashflow {
        stream: n,
        payment_date,
        accrual_start: first.req("adjustedStartDate")?.date()?,
        accrual_end: last.req("adjustedEndDate")?.date()?,
        notional: first.child("notionalAmount").map(El::decimal).transpose()?,
        fixing_dates,
    })
}
