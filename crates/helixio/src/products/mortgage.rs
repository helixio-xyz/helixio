//! Fixed-rate pass-throughs and their deterministic scenario readings.
use super::{arm, wrap};
use crate::vocab::Named;
use crate::{PyInstrument, records::PyRecords, value_err};
use helixrs::AnyInstrument;
use helixrs::instruments::mortgage::{self, MortgageConventions};
use helixrs::instruments::mortgage::{MortgagePool, MortgageTerms, Prepayment};
use jiff::civil::Date;
use pyo3::prelude::*;

fn assumption(cpr: Option<f64>, psa: Option<f64>) -> PyResult<Prepayment> {
    match (cpr, psa) {
        (Some(c), None) => Ok(Prepayment::Cpr(c)),
        (None, Some(p)) => Ok(Prepayment::Psa(p)),
        _ => Err(value_err("specify exactly one of cpr and psa")),
    }
}

fn pool<'a>(instrument: &'a PyInstrument, name: &str) -> PyResult<&'a MortgagePool> {
    arm(instrument, name, "MortgagePool", |i| match i {
        AnyInstrument::MortgagePool(p) => Some(p.as_ref()),
        _ => None,
    })
}

/// Fixed-rate pass-through starting with original_balance times factor.
/// Coupons and CPR are annual decimals. PSA is in percent (100 is standard).
/// Supply one speed. Same-month pools require one extra month and repeat PSA age one.
/// Use whole periods. Interest uses equal periods or day_count on unadjusted dates.
/// Roll payments after delay_days using the calendar or weekends only.
#[pyfunction]
#[pyo3(signature=(currency,start,*,original_months,remaining_months,original_balance,wac,pass_through,factor=1.0,delay_days=0,cpr=None,psa=None,frequency=Named::parsed("1M"),day_count=None,payment_calendar=None,payment_convention=Named::parsed("NONE"),same_month=false))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn mortgage_pool(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
    original_months: u32,
    remaining_months: u32,
    original_balance: f64,
    wac: f64,
    pass_through: f64,
    factor: f64,
    delay_days: u32,
    cpr: Option<f64>,
    psa: Option<f64>,
    frequency: Named<helixrs::Frequency>,
    day_count: Option<crate::calendars::DayCount>,
    payment_calendar: Option<String>,
    payment_convention: Named<helixrs::BusinessDayConvention>,
    same_month: bool,
) -> PyResult<PyInstrument> {
    let terms = MortgageTerms {
        currency: crate::currency(currency)?,
        start,
        original_months,
        remaining_months,
        original_balance,
        wac,
        pass_through,
        factor,
        delay_days,
    };
    let p = MortgagePool::with_conventions(
        terms,
        assumption(cpr, psa)?,
        MortgageConventions {
            frequency: frequency.value(),
            day_count: day_count.map(crate::calendars::DayCount::convention),
            payment_calendar,
            payment_convention: payment_convention.value(),
            same_month,
        },
    )
    .map_err(value_err)?;
    Ok(wrap(AnyInstrument::MortgagePool(Box::new(p))))
}

/// Reproject the original terms with a new annual decimal CPR or PSA percent.
#[pyfunction]
#[pyo3(signature=(instrument,*,cpr=None,psa=None))]
pub(crate) fn mortgage_scenario(
    instrument: &PyInstrument,
    cpr: Option<f64>,
    psa: Option<f64>,
) -> PyResult<PyInstrument> {
    let p = pool(instrument, "mortgage_scenario")?
        .mortgage_scenario(assumption(cpr, psa)?)
        .map_err(value_err)?;
    Ok(wrap(AnyInstrument::MortgagePool(Box::new(p))))
}

/// Period balances, final-month CPR and SMM, interest and principal components.
#[pyfunction]
pub(crate) fn mortgage_cashflows(instrument: &PyInstrument) -> PyResult<PyRecords> {
    Ok(PyRecords::new(
        pool(instrument, "mortgage_cashflows")?.mortgage_cashflows(),
    ))
}

/// Principal-weighted ACT/365F years to payment, excluding payments through settlement.
#[pyfunction]
pub(crate) fn mortgage_wal(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
) -> PyResult<f64> {
    pool(instrument, "mortgage_wal")?
        .mortgage_wal(settlement)
        .map_err(value_err)
}

/// Dirty price per 100 of unpaid principal at a monthly-compounded annual decimal yield.
#[pyfunction]
pub(crate) fn mortgage_price(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    annual_yield: f64,
) -> PyResult<f64> {
    pool(instrument, "mortgage_price")?
        .mortgage_price(settlement, annual_yield)
        .map_err(value_err)
}

/// Invert mortgage_price using ACT/365F to delayed payments strictly after settlement.
#[pyfunction]
pub(crate) fn mortgage_yield(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    price: f64,
) -> PyResult<f64> {
    pool(instrument, "mortgage_yield")?
        .mortgage_yield(settlement, price)
        .map_err(value_err)
}

/// Dirty price per 100 at a continuous ACT/365F spread. Rate volatility and refinance margin are annual decimals. Response adds CPR per unit of refinancing incentive.
#[pyfunction]
#[pyo3(signature=(instrument,curve,spread,*,volatility=0.0,margin=0.0,response=0.0))]
pub(crate) fn mortgage_price_at_oas(
    py: Python<'_>,
    instrument: &PyInstrument,
    curve: &crate::curves::PyDiscountCurve,
    spread: f64,
    volatility: f64,
    margin: f64,
    response: f64,
) -> PyResult<f64> {
    let p = pool(instrument, "mortgage_price_at_oas")?;
    let c = &curve.inner;
    py.detach(|| {
        p.mortgage_price_at_oas(
            &c.view(),
            helixrs::Refinancing {
                volatility,
                margin,
                response,
            },
            spread,
        )
    })
    .map_err(value_err)
}

/// Solve the continuous ACT/365F spread at a dirty price per 100. The refinance incentive excludes the spread.
#[pyfunction]
#[pyo3(signature=(instrument,curve,price,*,volatility=0.0,margin=0.0,response=0.0))]
pub(crate) fn mortgage_oas(
    py: Python<'_>,
    instrument: &PyInstrument,
    curve: &crate::curves::PyDiscountCurve,
    price: f64,
    volatility: f64,
    margin: f64,
    response: f64,
) -> PyResult<f64> {
    let p = pool(instrument, "mortgage_oas")?;
    let c = &curve.inner;
    py.detach(|| {
        p.mortgage_oas(
            &c.view(),
            helixrs::Refinancing {
                volatility,
                margin,
                response,
            },
            price,
        )
    })
    .map_err(value_err)
}

/// Reprice at fixed OAS under parallel, key-year and refinance margin shocks. Bump is decimal.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature=(instrument,curve,spread,*,keys=None,bump=0.0001,volatility=0.0,margin=0.0,response=0.0))]
pub(crate) fn mortgage_oas_risk(
    py: Python<'_>,
    instrument: &PyInstrument,
    curve: &crate::curves::PyDiscountCurve,
    spread: f64,
    keys: Option<Vec<f64>>,
    bump: f64,
    volatility: f64,
    margin: f64,
    response: f64,
) -> PyResult<PyRecords> {
    let p = pool(instrument, "mortgage_oas_risk")?;
    let c = &curve.inner;
    py.detach(|| {
        p.mortgage_oas_risk(
            &c.view(),
            helixrs::Refinancing {
                volatility,
                margin,
                response,
            },
            spread,
            keys.as_deref().unwrap_or_default(),
            bump,
        )
    })
    .map(PyRecords::new)
    .map_err(value_err)
}

/// Two-cohort burnout. Supply spread or price and read per-period discounted slow share and payment PV per 100.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature=(instrument,curve,*,slow_share,slow_response,response,spread=None,price=None,volatility=0.0,margin=0.0))]
pub(crate) fn mortgage_burnout(
    py: Python<'_>,
    instrument: &PyInstrument,
    curve: &crate::curves::PyDiscountCurve,
    slow_share: f64,
    slow_response: f64,
    response: f64,
    spread: Option<f64>,
    price: Option<f64>,
    volatility: f64,
    margin: f64,
) -> PyResult<PyRecords> {
    let p = pool(instrument, "mortgage_burnout")?;
    let c = &curve.inner;
    py.detach(|| {
        p.mortgage_burnout(
            &c.view(),
            helixrs::Refinancing {
                volatility,
                margin,
                response,
            },
            slow_share,
            slow_response,
            spread,
            price,
        )
    })
    .map(PyRecords::new)
    .map_err(value_err)
}

/// SIFMA clean price per 100 at a semiannual bond-equivalent yield.
#[pyfunction]
pub(crate) fn mortgage_sifma_price(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    bond_equivalent: f64,
) -> PyResult<f64> {
    pool(instrument, "mortgage_sifma_price")?
        .mortgage_sifma_price(settlement, bond_equivalent)
        .map_err(value_err)
}

/// Semiannual bond-equivalent yield from a SIFMA clean price per 100.
#[pyfunction]
pub(crate) fn mortgage_sifma_yield(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    price: f64,
) -> PyResult<f64> {
    pool(instrument, "mortgage_sifma_yield")?
        .mortgage_sifma_yield(settlement, price)
        .map_err(value_err)
}

/// Convert an annual nominal monthly yield to a semiannual bond-equivalent yield.
#[pyfunction]
pub(crate) fn mortgage_bond_equivalent_yield(monthly: f64) -> PyResult<f64> {
    mortgage::mortgage_bond_equivalent_yield(monthly).map_err(value_err)
}

/// Convert a semiannual bond-equivalent yield to an annual nominal monthly yield.
#[pyfunction]
pub(crate) fn mortgage_monthly_yield(bond_equivalent: f64) -> PyResult<f64> {
    mortgage::mortgage_monthly_yield(bond_equivalent).map_err(value_err)
}
