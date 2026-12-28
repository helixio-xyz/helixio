//! One constructor per product family — the binding's spelling of the core's
//! own constructors.
//!
//! Conventions come from the shared registry by template code or family name
//! and are restated nowhere here. Options that are builder methods on the Rust
//! product are keyword arguments whose default applies no builder, so the
//! binding cannot hold a default the core does not have. Every function
//! returns the one `Instrument` handle; `Instrument.product()` names the
//! family for anyone who needs to dispatch.

mod bond_futures;
mod bonds;
mod builder;
mod contingent;
mod credit;
mod curve_helpers;
mod equity;
mod financing;
mod fx;
mod inflation;
mod models;
mod mortgage;
mod rates;
mod repack;
mod resolution;
mod scheduled;
mod structured;
mod template_methods;
mod vocabularies;

use crate::{PyInstrument, PyMarket, err};
use helixrs::instruments::AnyInstrument;
use helixrs::{PricingError, PricingRiskFactors, PricingView};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

pub(crate) use bond_futures::*;
pub(crate) use bonds::*;
pub(crate) use builder::*;
pub(crate) use contingent::*;
pub(crate) use credit::*;
pub(crate) use curve_helpers::*;
pub(crate) use equity::*;
pub(crate) use financing::*;
pub(crate) use fx::*;
pub(crate) use inflation::*;
pub(crate) use models::*;
pub(crate) use mortgage::*;
pub(crate) use rates::*;
pub(crate) use repack::*;
pub(crate) use resolution::*;
pub(crate) use scheduled::*;
pub(crate) use structured::*;
pub(crate) use template_methods::*;
pub(crate) use vocabularies::*;

pub(crate) fn wrap(inner: impl Into<std::sync::Arc<AnyInstrument>>) -> PyInstrument {
    let inner = inner.into();
    #[cfg(test)]
    crate::product_parity::built(inner.product_name());
    PyInstrument { inner }
}

/// Register the public constructors in their original order.
pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(cms_rate_bond, m)?)?;
    m.add_function(wrap_pyfunction!(amortising_cms_rate_bond, m)?)?;
    m.add_function(wrap_pyfunction!(generic_bond, m)?)?;
    m.add_function(wrap_pyfunction!(float_float_swap, m)?)?;
    m.add_function(wrap_pyfunction!(nonstandard_swap, m)?)?;
    m.add_function(wrap_pyfunction!(nonstandard_swaption, m)?)?;
    m.add_function(wrap_pyfunction!(periodic_cpi_swap, m)?)?;
    m.add_function(wrap_pyfunction!(multiple_reset_swap, m)?)?;
    m.add_function(wrap_pyfunction!(float_float_swaption_on, m)?)?;
    m.add_function(wrap_pyfunction!(lattice_convertible, m)?)?;
    m.add_function(wrap_pyfunction!(convertible_bond, m)?)?;
    m.add_function(wrap_pyfunction!(catastrophe_bond, m)?)?;
    register_repack(m)?;
    m.add_function(wrap_pyfunction!(fixed_rate_bond, m)?)?;
    m.add_class::<PyTemplate>()?;
    m.add_class::<PyProductBuilder>()?;
    m.add("template", wrap_pyfunction!(template_by_code, m)?)?;
    m.add("templates", wrap_pyfunction!(templates, m)?)?;
    m.add_function(wrap_pyfunction!(swap_from_legs, m)?)?;
    m.add_function(wrap_pyfunction!(cme_conversion_factor, m)?)?;
    m.add_function(wrap_pyfunction!(eurex_conversion_factor, m)?)?;
    m.add_function(wrap_pyfunction!(eurex_btp_conversion_factor, m)?)?;
    m.add_function(wrap_pyfunction!(eurex_chf_conversion_factor, m)?)?;
    m.add_function(wrap_pyfunction!(ice_gilt_conversion_factor, m)?)?;
    m.add_function(wrap_pyfunction!(meeting_ois, m)?)?;
    m.add(
        "cross_currency_template",
        wrap_pyfunction!(cross_currency_template, m)?,
    )?;
    m.add("swap_template", wrap_pyfunction!(swap_template, m)?)?;
    m.add_function(wrap_pyfunction!(european_swaption, m)?)?;
    m.add_function(wrap_pyfunction!(bermudan_swaption, m)?)?;
    m.add_function(wrap_pyfunction!(callable_swap, m)?)?;
    m.add_function(wrap_pyfunction!(bond_option, m)?)?;
    m.add_class::<PyBondFuture>()?;
    m.add_function(wrap_pyfunction!(bond_future, m)?)?;
    m.add_function(wrap_pyfunction!(payment_in_kind_bond, m)?)?;
    m.add_function(wrap_pyfunction!(zero_coupon_bond, m)?)?;
    m.add_function(wrap_pyfunction!(zero_coupon_quotes, m)?)?;
    m.add_function(wrap_pyfunction!(zero_coupon_inflation_swap, m)?)?;
    m.add_function(wrap_pyfunction!(yoy_inflation_swap, m)?)?;
    m.add_function(wrap_pyfunction!(yoy_inflation_cap_floor, m)?)?;
    m.add_function(wrap_pyfunction!(zero_coupon_inflation_cap_floor, m)?)?;
    m.add_function(wrap_pyfunction!(bond_future_option, m)?)?;
    m.add_function(wrap_pyfunction!(bond_future_option_from_template, m)?)?;
    m.add_function(wrap_pyfunction!(
        weekly_bond_future_option_from_template,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(asset_swap, m)?)?;
    m.add_function(wrap_pyfunction!(credit_default_swap, m)?)?;
    m.add_function(wrap_pyfunction!(index_credit_default_swap, m)?)?;
    m.add_function(wrap_pyfunction!(credit_linked_note, m)?)?;
    m.add_function(wrap_pyfunction!(credit_linked_swap, m)?)?;
    m.add_class::<PyCreditLinkedSwapDiagnostics>()?;
    m.add_function(wrap_pyfunction!(credit_default_swap_option, m)?)?;
    m.add_function(wrap_pyfunction!(cdo_tranche, m)?)?;
    m.add_function(wrap_pyfunction!(nth_to_default_swap, m)?)?;
    m.add_function(wrap_pyfunction!(curve_pin, m)?)?;
    m.add_function(wrap_pyfunction!(fx_forward, m)?)?;
    m.add_function(wrap_pyfunction!(fx_swap, m)?)?;
    m.add_function(wrap_pyfunction!(fx_digital, m)?)?;
    m.add_function(wrap_pyfunction!(fx_geometric_asian, m)?)?;
    m.add_function(wrap_pyfunction!(fx_quanto, m)?)?;
    m.add_function(wrap_pyfunction!(fx_option, m)?)?;
    m.add_function(wrap_pyfunction!(callable_bond, m)?)?;
    m.add_function(wrap_pyfunction!(floating_rate_note, m)?)?;
    m.add_function(wrap_pyfunction!(interest_rate_cap_floor, m)?)?;
    m.add("strip_caplet_vols", wrap_pyfunction!(strip_caplet_vols, m)?)?;
    m.add(
        "strip_caplet_smile",
        wrap_pyfunction!(strip_caplet_smile, m)?,
    )?;
    m.add_function(wrap_pyfunction!(inflation_linked_bond, m)?)?;
    m.add_function(wrap_pyfunction!(bond_forward, m)?)?;
    m.add_function(wrap_pyfunction!(trs_settlement_fixings, m)?)?;
    m.add_function(wrap_pyfunction!(trs_funding, m)?)?;
    m.add_function(wrap_pyfunction!(repo_margin, m)?)?;
    m.add_function(wrap_pyfunction!(reallocate_repo, m)?)?;
    m.add_function(wrap_pyfunction!(repo_margin_call, m)?)?;
    m.add_function(wrap_pyfunction!(substitute_repo_collateral, m)?)?;
    m.add_function(wrap_pyfunction!(terminate_repo, m)?)?;
    m.add_function(wrap_pyfunction!(tri_party_allocation, m)?)?;
    m.add_function(wrap_pyfunction!(package_par_rate, m)?)?;
    m.add_function(wrap_pyfunction!(package_value, m)?)?;
    m.add_function(wrap_pyfunction!(bond_total_return_swap, m)?)?;
    m.add_function(wrap_pyfunction!(equity_total_return_swap, m)?)?;
    m.add_function(wrap_pyfunction!(equity_basket_total_return_swap, m)?)?;
    m.add_function(wrap_pyfunction!(basket_option, m)?)?;
    m.add_function(wrap_pyfunction!(equity_option, m)?)?;
    m.add_function(wrap_pyfunction!(fee, m)?)?;
    m.add_function(wrap_pyfunction!(money_market, m)?)?;
    m.add_function(wrap_pyfunction!(credit_linked_money_market, m)?)?;
    m.add_function(wrap_pyfunction!(callable_money_market, m)?)?;
    m.add_function(wrap_pyfunction!(straddle, m)?)?;
    m.add_function(wrap_pyfunction!(bond_basket_total_return_swap, m)?)?;
    m.add_function(wrap_pyfunction!(cross_currency_calibration_instruments, m)?)?;
    m.add_function(wrap_pyfunction!(par_calibration_instruments, m)?)?;
    register_curve_helpers(m)?;
    Ok(())
}

/// Resolves `instrument`'s declaration against `market` and runs `f` on the
/// passive view, with the lock released — the same seam a valuation uses.
fn on_view<T: Send>(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    f: impl FnOnce(&PricingView<'_, f64>) -> Result<T, PricingError> + Send,
) -> PyResult<T> {
    let (product, core) = (&instrument.inner, &market.inner);
    py.detach(|| {
        let lifted = core.lift::<f64>();
        let view = core.view(&lifted)?;
        let resolved = view.resolve(&product.risk_factors()?)?;
        f(&resolved)
    })
    .map_err(err)
}

/// What `instrument` resolved to on `market`, as its product's diagnostics
/// class: `Instrument.diagnostics`.
pub(crate) fn diagnostics(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<Py<PyAny>> {
    use helixrs::Diagnostics;
    let (product, core) = (&instrument.inner, &market.inner);
    let diagnostics = py.detach(|| product.diagnostics(core)).map_err(err)?;
    match diagnostics {
        Diagnostics::BondOption(inner) => crate::to_python(py, PyBondOptionDiagnostics { inner }),
        Diagnostics::BondFutureOption(inner) => {
            crate::to_python(py, PyBondFutureOptionDiagnostics { inner })
        }
        Diagnostics::FxOption(inner) => crate::to_python(py, PyFxOptionDiagnostics { inner }),
        Diagnostics::Cds(inner) => crate::to_python(py, PyCdsDiagnostics { inner }),
        Diagnostics::CreditLinkedSwap(inner) => {
            crate::to_python(py, PyCreditLinkedSwapDiagnostics { inner })
        }
        _ => Err(PyValueError::new_err(format!(
            "diagnostics has no Python class for {}",
            product.product_name()
        ))),
    }
}

/// The product arm `name` works on, or a `ValueError` naming the product it
/// takes — `wanted`, as `Instrument.product()` reports one — and the one it
/// was given.
fn arm<'a, T>(
    instrument: &'a PyInstrument,
    name: &str,
    wanted: &str,
    pick: impl FnOnce(&'a AnyInstrument) -> Option<&'a T>,
) -> PyResult<&'a T> {
    pick(&instrument.inner).ok_or_else(|| {
        PyValueError::new_err(format!(
            "{name} takes a {wanted}, not a {}",
            instrument.inner.product_name()
        ))
    })
}

/// Registers the readings of the bond option and the bond future option.
fn register_bond_option_readings(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyBondOptionDiagnostics>()?;
    m.add_class::<PyBondFutureOptionDiagnostics>()?;
    Ok(())
}

/// Registers the structured note's constructor and readings.
fn register_structured_notes(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(convertible_risk, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_burnout, m)?)?;
    m.add_function(wrap_pyfunction!(fx_path_risk, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_pool, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_scenario, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_cashflows, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_price_at_oas, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_oas, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_oas_risk, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_wal, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_price, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_yield, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_monthly_yield, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_bond_equivalent_yield, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_sifma_yield, m)?)?;
    m.add_function(wrap_pyfunction!(mortgage_sifma_price, m)?)?;
    m.add_function(wrap_pyfunction!(structured_note, m)?)?;
    m.add_function(wrap_pyfunction!(note_dirty_price, m)?)?;
    m.add_function(wrap_pyfunction!(note_z_spread, m)?)?;
    Ok(())
}

/// Registers every analytic on the module.
// One line per analytic: a list, not logic, so its length is the catalogue's.
#[allow(clippy::too_many_lines)]
pub(crate) fn register_analytics(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(fra_settlement, m)?)?;
    m.add_function(wrap_pyfunction!(futures_price, m)?)?;
    m.add_function(wrap_pyfunction!(futures_convexity, m)?)?;
    m.add_function(wrap_pyfunction!(fair_forward_rate, m)?)?;
    m.add_function(wrap_pyfunction!(cms_rate, m)?)?;
    m.add_function(wrap_pyfunction!(cms_option, m)?)?;
    m.add_function(wrap_pyfunction!(cms_coupon_rate, m)?)?;
    m.add_function(wrap_pyfunction!(cms_spread_coupon_rate, m)?)?;
    m.add_function(wrap_pyfunction!(cms_spread_option, m)?)?;
    m.add_function(wrap_pyfunction!(cms_swap, m)?)?;
    m.add_function(wrap_pyfunction!(trs_fair_margin, m)?)?;
    m.add_function(wrap_pyfunction!(callable_oas, m)?)?;
    m.add_function(wrap_pyfunction!(clean_price_at_oas, m)?)?;
    m.add_function(wrap_pyfunction!(note_components, m)?)?;
    m.add_function(wrap_pyfunction!(index_intrinsic, m)?)?;
    m.add_function(wrap_pyfunction!(index_skew, m)?)?;
    m.add_function(wrap_pyfunction!(on_the_run, m)?)?;
    m.add_function(wrap_pyfunction!(after_credit_event, m)?)?;
    m.add_class::<PyIndexSettlement>()?;
    m.add_class::<PyTrancheSettlement>()?;
    m.add_function(wrap_pyfunction!(series_roll, m)?)?;
    m.add_function(wrap_pyfunction!(series_maturity, m)?)?;
    m.add_class::<PyIndexSkew>()?;
    m.add_function(wrap_pyfunction!(cds_option_value, m)?)?;
    m.add_function(wrap_pyfunction!(cds_option_implied_vol, m)?)?;
    m.add_function(wrap_pyfunction!(tranche_correlation_risk, m)?)?;
    m.add_function(wrap_pyfunction!(cds_jump_to_default, m)?)?;
    m.add_function(wrap_pyfunction!(index_ratio, m)?)?;
    m.add_function(wrap_pyfunction!(forward_price, m)?)?;
    m.add_class::<PyCdsDiagnostics>()?;
    m.add_class::<PyIsdaCdsConfig>()?;
    m.add_class::<PyFxOptionDiagnostics>()?;
    m.add_function(wrap_pyfunction!(premium_contract, m)?)?;
    register_bond_option_readings(m)?;
    m.add_class::<PyDeliverableAnalysis>()?;
    m.add_class::<PyBondFutureAnalysis>()?;
    m.add(
        "bond_future_analysis",
        wrap_pyfunction!(bond_future_analysis, m)?,
    )?;
    m.add_function(wrap_pyfunction!(bond_future_position, m)?)?;
    m.add_function(wrap_pyfunction!(fx_delta, m)?)?;
    m.add_function(wrap_pyfunction!(black76, m)?)?;
    m.add_function(wrap_pyfunction!(bachelier, m)?)?;
    m.add_function(wrap_pyfunction!(black76_implied_vol, m)?)?;
    m.add_function(wrap_pyfunction!(norm_cdf, m)?)?;
    m.add_function(wrap_pyfunction!(inv_norm_cdf, m)?)?;
    m.add_function(wrap_pyfunction!(expected_tranche_loss, m)?)?;
    m.add_function(wrap_pyfunction!(basket_survival_probability, m)?)?;
    m.add_function(wrap_pyfunction!(payer_swaption, m)?)?;
    m.add_function(wrap_pyfunction!(receiver_swaption, m)?)?;
    m.add_class::<PyHullWhite>()?;
    m.add_class::<PyGaussian2>()?;
    m.add_function(wrap_pyfunction!(bermudan_convergence, m)?)?;
    m.add_function(wrap_pyfunction!(bermudan_cross_risk, m)?)?;
    m.add_function(wrap_pyfunction!(least_squares_mc, m)?)?;
    m.add_function(wrap_pyfunction!(risk_coordinates, m)?)?;
    m.add_function(wrap_pyfunction!(scheduled_callable_swap, m)?)?;
    m.add_class::<PyBermudanPortfolio>()?;
    m.add_function(wrap_pyfunction!(bermudan_gaussian, m)?)?;
    m.add_function(wrap_pyfunction!(bermudan_quote_risk, m)?)?;
    m.add_function(wrap_pyfunction!(ratchet_rates, m)?)?;
    m.add_class::<PyHullWhiteLattice>()?;
    m.add_function(wrap_pyfunction!(discount_bond_affine, m)?)?;
    m.add_function(wrap_pyfunction!(zero_bond_option, m)?)?;
    m.add_function(wrap_pyfunction!(sigma_from_price, m)?)?;
    m.add_function(wrap_pyfunction!(coupon_bond_option, m)?)?;
    m.add_function(wrap_pyfunction!(instantaneous_forward, m)?)?;
    m.add_function(wrap_pyfunction!(compounded_oas, m)?)?;
    m.add_function(wrap_pyfunction!(strike_from_delta, m)?)?;
    m.add_function(wrap_pyfunction!(atm_delta_neutral_strike, m)?)?;
    m.add_function(wrap_pyfunction!(strip_from_callable, m)?)?;
    m.add(
        "calibrate_hull_white",
        wrap_pyfunction!(calibrate_hull_white, m)?,
    )?;
    m.add(
        "calibrate_hull_white_to_strip",
        wrap_pyfunction!(calibrate_hull_white_to_strip, m)?,
    )?;
    m.add(
        "calibrate_hull_white_joint",
        wrap_pyfunction!(calibrate_hull_white_joint, m)?,
    )?;
    m.add(
        "calibrate_hull_white_and_pin",
        wrap_pyfunction!(calibrate_hull_white_and_pin, m)?,
    )?;
    m.add("bond_z_spread", wrap_pyfunction!(bond_z_spread, m)?)?;
    m.add(
        "bond_spread_over_curve",
        wrap_pyfunction!(bond_spread_over_curve, m)?,
    )?;
    m.add_function(wrap_pyfunction!(pv_weighted_time, m)?)?;
    m.add("curve_yield_at", wrap_pyfunction!(curve_yield_at, m)?)?;
    m.add_function(wrap_pyfunction!(risky_value, m)?)?;
    m.add_function(wrap_pyfunction!(frn_discount_margin, m)?)?;
    m.add_function(wrap_pyfunction!(yield_convention_status, m)?)?;
    register_structured_notes(m)?;
    m.add_function(wrap_pyfunction!(hull_white_convexity_bias, m)?)?;
    m.add_function(wrap_pyfunction!(frn_simple_margin, m)?)?;
    m.add_function(wrap_pyfunction!(frn_spread_duration, m)?)?;
    m.add_function(wrap_pyfunction!(yield_to_call, m)?)?;
    m.add_function(wrap_pyfunction!(pik_capitalisations, m)?)?;
    m.add_function(wrap_pyfunction!(pik_accreted_face, m)?)?;
    m.add_function(wrap_pyfunction!(settlement_date, m)?)?;
    m.add_function(wrap_pyfunction!(pik_accreted_redemption, m)?)?;
    m.add_function(wrap_pyfunction!(yield_to_worst, m)?)?;
    m.add_function(wrap_pyfunction!(yield_to_maturity_scenario, m)?)?;
    m.add_function(wrap_pyfunction!(swap_conventions, m)?)?;
    m.add_function(wrap_pyfunction!(effective_risk, m)?)?;
    m.add_function(wrap_pyfunction!(street_index_ratio, m)?)?;
    m.add(
        "linker_real_price_from_real_yield",
        wrap_pyfunction!(linker_real_price_from_real_yield, m)?,
    )?;
    m.add(
        "linker_real_yield_from_real_price",
        wrap_pyfunction!(linker_real_yield_from_real_price, m)?,
    )?;
    m.add_function(wrap_pyfunction!(uk_money_yield_from_real_yield, m)?)?;
    m.add_function(wrap_pyfunction!(uk_money_dirty_price_from_real_yield, m)?)?;
    m.add_function(wrap_pyfunction!(anbima_nominal_value, m)?)?;
    m.add_function(wrap_pyfunction!(australian_indexation_factor, m)?)?;
    m.add_function(wrap_pyfunction!(reference_index, m)?)?;
    m.add_function(wrap_pyfunction!(uk_money_accrued, m)?)?;
    m.add_function(wrap_pyfunction!(uk_real_yield_from_money_yield, m)?)?;
    m.add_function(wrap_pyfunction!(uk_real_yield_from_money_dirty_price, m)?)?;
    m.add_class::<PyAnbimaQuote>()?;
    m.add_function(wrap_pyfunction!(anbima_price_from_real_yield, m)?)?;
    m.add_function(wrap_pyfunction!(anbima_real_yield_from_price, m)?)?;
    m.add_function(wrap_pyfunction!(australian_coupon_factor, m)?)?;
    m.add_function(wrap_pyfunction!(australian_price_from_real_yield, m)?)?;
    m.add_function(wrap_pyfunction!(australian_real_yield_from_price, m)?)?;
    m.add("linker_invoice", wrap_pyfunction!(linker_invoice, m)?)?;
    m.add_class::<PyBondFitRow>()?;
    m.add_function(wrap_pyfunction!(fit_bond_curve, m)?)?;
    Ok(())
}
