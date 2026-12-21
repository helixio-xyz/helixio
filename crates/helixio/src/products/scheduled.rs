//! Builders for explicitly scheduled contracts.
use super::wrap;
use crate::{PyInstrument, legs::PyLeg, value_err};
use jiff::civil::Date;
use pyo3::prelude::*;

pub(super) fn common(a: &PyLeg, b: &PyLeg) -> PyResult<helixrs::CollateralSpec> {
    let (_, key) = a.parts();
    if key != b.parts().1 {
        return Err(value_err("both legs must have the same discount key"));
    }
    Ok(key.clone())
}
/// Receive CMS coupons and redeem a fraction of face at maturity.
#[pyfunction]
#[pyo3(signature = (template, coupons, *, redemption=1.0))]
pub(crate) fn cms_rate_bond(
    template: super::TemplateArg,
    coupons: &PyLeg,
    redemption: f64,
) -> PyResult<PyInstrument> {
    let terms = template.inner;

    terms
        .cms_rate_bond(coupons.parts().0, coupons.parts().1.clone(), redemption)
        .map(wrap)
        .map_err(value_err)
}
/// Return CMS principal reductions on the corresponding payment dates.
#[pyfunction]
#[pyo3(signature = (template, coupons))]
pub(crate) fn amortising_cms_rate_bond(
    template: super::TemplateArg,
    coupons: &PyLeg,
) -> PyResult<PyInstrument> {
    let terms = template.inner;

    terms
        .amortising_cms_rate_bond(coupons.parts().0, coupons.parts().1.clone())
        .map(wrap)
        .map_err(value_err)
}
/// Build a bond from received coupons or explicit payments including principal.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
#[pyo3(signature=(template,coupons,*,face=None,issue=None,settlement_days=0,ex_days=0,maturity=None,compounds_per_year=0,include_today=false))]
pub(crate) fn generic_bond(
    template: super::TemplateArg,
    coupons: &crate::legs::PyLeg,
    face: Option<f64>,
    #[pyo3(from_py_with=crate::dates_arg::optional_date)] issue: Option<jiff::civil::Date>,
    settlement_days: u16,
    ex_days: u16,
    #[pyo3(from_py_with=crate::dates_arg::optional_date)] maturity: Option<jiff::civil::Date>,
    compounds_per_year: u16,
    include_today: bool,
) -> PyResult<PyInstrument> {
    template
        .inner
        .generic_bond(
            coupons.parts().0,
            coupons.parts().1.clone(),
            face,
            issue,
            settlement_days,
            ex_days,
            maturity,
            compounds_per_year,
            include_today,
        )
        .map(wrap)
        .map_err(value_err)
}
/// Pair two floating legs with explicit per-period terms and optional principal exchanges.
#[pyfunction]
#[pyo3(signature = (template, leg1, leg2, *, intermediate_exchange=false, final_exchange=false))]
pub(crate) fn float_float_swap(
    template: super::TemplateArg,
    leg1: &PyLeg,
    leg2: &PyLeg,
    intermediate_exchange: bool,
    final_exchange: bool,
) -> PyResult<PyInstrument> {
    let terms = template.inner;

    terms
        .float_float_swap(
            leg1.parts().0,
            leg2.parts().0,
            common(leg1, leg2)?,
            intermediate_exchange,
            final_exchange,
        )
        .map(wrap)
        .map_err(value_err)
}
/// Build a swap with explicit per-period terms and optional principal exchanges.
#[pyfunction]
#[pyo3(signature = (template, fixed, floating, *, intermediate_exchange=false, final_exchange=false))]
pub(crate) fn nonstandard_swap(
    template: super::TemplateArg,
    fixed: &PyLeg,
    floating: &PyLeg,
    intermediate_exchange: bool,
    final_exchange: bool,
) -> PyResult<PyInstrument> {
    let terms = template.inner;

    terms
        .nonstandard_swap(
            fixed.parts().0,
            floating.parts().0,
            common(fixed, floating)?,
            intermediate_exchange,
            final_exchange,
        )
        .map(wrap)
        .map_err(value_err)
}
/// Enter the remaining scheduled swap on exercise. Rebates are signed cash amounts.
#[pyfunction]
#[pyo3(signature = (template, swap, exercise_dates, *, rebates=None, rebate_lag=0))]
pub(crate) fn nonstandard_swaption(
    template: super::TemplateArg,
    swap: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::dates)] exercise_dates: Vec<Date>,
    rebates: Option<Vec<f64>>,
    rebate_lag: u16,
) -> PyResult<PyInstrument> {
    let terms = template.inner;
    let rebates = rebates.unwrap_or_else(|| vec![0.0; exercise_dates.len()]);
    terms
        .nonstandard_swaption(swap.inner.as_ref(), exercise_dates, rebates, rebate_lag)
        .map(wrap)
        .map_err(value_err)
}
/// Exchange indexed real coupons and CPI principal against IBOR funding.
#[pyfunction]
#[pyo3(signature = (template, indexed, funding, *, growth_only=true))]
pub(crate) fn periodic_cpi_swap(
    template: super::TemplateArg,
    indexed: &PyLeg,
    funding: &PyLeg,
    growth_only: bool,
) -> PyResult<PyInstrument> {
    let terms = template.inner;

    terms
        .periodic_cpi_swap(
            indexed.parts().0,
            funding.parts().0,
            common(indexed, funding)?,
            growth_only,
        )
        .map(wrap)
        .map_err(value_err)
}
/// Exchange a fixed strip against multi-reset coupons with explicit compounding.
#[pyfunction]
#[pyo3(signature = (template, fixed, floating))]
pub(crate) fn multiple_reset_swap(
    template: super::TemplateArg,
    fixed: &PyLeg,
    floating: &PyLeg,
) -> PyResult<PyInstrument> {
    let terms = template.inner;

    terms
        .multiple_reset_swap(
            fixed.parts().0,
            floating.parts().0,
            common(fixed, floating)?,
        )
        .map(wrap)
        .map_err(value_err)
}
