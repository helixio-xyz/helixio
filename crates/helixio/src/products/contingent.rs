//! Stated contracts composed from a basis swap or a fixed-rate bond.
use super::wrap;
use crate::vocab::Named;
use crate::{PyInstrument, err, stores::PyFixedRateBond};
use helixrs::{AnyInstrument, CatastropheBond, ConvertibleBond, FloatFloatSwaption};
use jiff::civil::Date;
use pyo3::prelude::*;

/// European basis option. Annual normal volatility is decimal. By default receive the spread leg.
#[pyfunction]
#[pyo3(signature = (swap, expiry, *, normal_vol, direction=Named::parsed("receive")))]
pub(crate) fn float_float_swaption_on(
    swap: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    normal_vol: f64,
    direction: Named<helixrs::Direction>,
) -> PyResult<PyInstrument> {
    let receive_spread = direction.value() == helixrs::Direction::Receive;
    let AnyInstrument::TenorBasis(swap) = swap.inner.as_ref() else {
        return Err(crate::value_err(format!(
            "float_float_swaption_on takes a TenorBasisSwap, as Template.tenor_basis_swap drafts one, not a {}",
            swap.inner.product_name()
        )));
    };
    let value = FloatFloatSwaption::new((**swap).clone(), expiry, normal_vol, receive_spread)
        .map_err(err)?;
    Ok(wrap(AnyInstrument::FloatFloatSwaption(Box::new(value))))
}

/// Maturity conversion into conversion_ratio shares per 100 face. Coupons are retained.
#[pyfunction]
#[pyo3(signature = (bond, *, equity, conversion_ratio))]
pub(crate) fn convertible_bond(
    bond: &PyFixedRateBond,
    equity: &str,
    conversion_ratio: f64,
) -> PyResult<PyInstrument> {
    let value = ConvertibleBond::new(bond.inner.clone(), equity, conversion_ratio).map_err(err)?;
    Ok(wrap(AnyInstrument::ConvertibleBond(Box::new(value))))
}

/// First event reduces remaining payments by loss_fraction. Intensity is annual ACT/365F.
#[pyfunction]
#[pyo3(signature = (bond, *, intensity, loss_fraction))]
pub(crate) fn catastrophe_bond(
    bond: &PyFixedRateBond,
    intensity: f64,
    loss_fraction: f64,
) -> PyResult<PyInstrument> {
    let value = CatastropheBond::new(bond.inner.clone(), intensity, loss_fraction).map_err(err)?;
    Ok(wrap(AnyInstrument::CatastropheBond(Box::new(value))))
}

/// American conversion from conversion_start. Spread and dividend yield are annual decimals. Calls and puts are dated prices per 100 excluding retained coupons. Supply either credit_spread or spreads as (end year, forward spread) pairs. Trigger is the minimum share price for calls and protection the fraction of positive dividends reinvested.
#[pyfunction]
#[pyo3(signature=(bond, *, equity, conversion_ratio, conversion_start, credit_spread=0.0, dividend_yield=0.0, steps=256, calls=Vec::new(), puts=Vec::new(), spreads=None, trigger=0.0, protection=0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn lattice_convertible(
    bond: &PyFixedRateBond,
    equity: &str,
    conversion_ratio: f64,
    #[pyo3(from_py_with=crate::dates_arg::date)] conversion_start: Date,
    credit_spread: f64,
    dividend_yield: f64,
    steps: u32,
    #[pyo3(from_py_with=crate::dates_arg::dated_values)] calls: Vec<(Date, f64)>,
    #[pyo3(from_py_with=crate::dates_arg::dated_values)] puts: Vec<(Date, f64)>,
    spreads: Option<Vec<(f64, f64)>>,
    trigger: f64,
    protection: f64,
) -> PyResult<PyInstrument> {
    let rights = [(true, calls), (false, puts)]
        .into_iter()
        .flat_map(|(call, dates)| {
            dates
                .into_iter()
                .map(move |(date, price)| helixrs::ConvertibleRight { date, price, call })
        })
        .collect();
    let cb = ConvertibleBond::new(bond.inner.clone(), equity, conversion_ratio)
        .map_err(err)?
        .lattice(
            conversion_start,
            credit_spread,
            dividend_yield,
            steps,
            rights,
        )
        .and_then(|note| {
            note.with_convertible_terms(spreads.unwrap_or_default(), trigger, protection)
        })
        .map_err(err)?;
    Ok(wrap(AnyInstrument::LatticeConvertible(Box::new(cb))))
}
