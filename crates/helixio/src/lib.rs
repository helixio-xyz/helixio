//! Python bindings for [`helixrs`].
//!
//! This crate **marshals and does not calculate**. Every number it returns is
//! produced by a `helixrs` entry point; no pricing, calibration or risk logic
//! originates here. That rule is what makes the Python surface the `f64`
//! instantiation of the Rust one rather than a separate library that resembles
//! it — and it is checkable, not aspirational: the tests assert that what
//! Python gets back is **bit-identical** to what the core produces, which
//! nothing that recomputed on this side would survive.
//!
//! # Recording stays private
//!
//! Python callers never encounter an AD tape, and there is no way to reach
//! one: a value-only call instantiates the passive mode and activates nothing,
//! and a risk call selects the reverse mode internally and returns numbers.
//!
//! Only the QAD binding uses differentiation entry points directly. It
//! captures operations from Python and replays them on Rust scalars.

// pyo3 extracts arguments as owned values; a `&[T]` parameter has no
// extractor, so every list argument arrives as a `Vec` the function reads once.
#![allow(clippy::needless_pass_by_value)]
// Python-private methods such as `_from_state` keep their leading underscore,
// and the pyo3 method tables refer to them by that name.
#![allow(clippy::used_underscore_items)]

use pyo3::prelude::*;

mod arguments;
mod book;
mod calendars;
mod calibration;
mod crypto_option;
mod curves;
mod dates_arg;
mod delta_hedge;
mod exceptions;
mod exposure;
mod fpml;
mod funding;
mod indices;
mod instrument;
mod intraday;
mod intraday_fixings;
mod account_margin;
mod liquidation;
mod swap_credit;
mod legs;
mod listed_vol;
mod option_quotes;
mod price_distribution;
mod market;
mod market_bond;
mod measures;
mod named_records;
mod named_results;
mod perpetual_contract;
mod perpetual_definition;
mod perpetual_ledger;
mod perpetual_marks;
mod perpetual_report;
mod pickling;
mod pnl;
mod portfolio;
mod portfolio_margin;
mod products;
mod qad;
mod records;
mod risk;
mod sabr;
mod scenarios;
mod securities;
mod sources;
mod standard_margin;
mod stores;
mod vocab;

/// Erase the concrete Python type while propagating conversion errors.
pub(crate) fn to_python<'py, T: pyo3::IntoPyObject<'py>>(
    py: Python<'py>,
    value: T,
) -> PyResult<Py<PyAny>> {
    use pyo3::IntoPyObjectExt;
    value.into_py_any(py)
}

#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod product_parity;
#[cfg(test)]
mod structural_tests;

#[cfg(test)]
use calibration::calibration_instrument_inputs;

use arguments::PyInterpolation;
use book::{PyBook, PyCounterparty, PyLens};
pub(crate) use calendars::Tenor;
use calibration::{
    PyCalibratedBaseCorrelation, PyCalibratedInflation, PyCalibratedSurvival, PyCalibration,
    PyCalibrationInstrument, PyHullWhiteFit, PyJointCalibration, PySmoothedCalibration,
    PyTolerance,
};
use curves::{PyCurveRecipe, PyDiscountCurve};
use exceptions::{
    CalibrationError, MissingMarketInputError, PricingError, SnapshotError, SolveError, SourceError,
};
use instrument::PyInstrument;
use market::PyMarket;
use pnl::{PyCarryRollReport, PyExplainReport, PyPredictedPnl, PyReconciliation, PyResetPnl};
use risk::{PyMeasure, PyRiskFrame};
use scenarios::{PyScenario, PySelector};

use arguments::{
    FxQuotes, RateSmileArg, axis_name, collateral, credit_id, credit_index_id, currency,
    discount_key, parse_day_count, parse_period, report_requests, selector, surface_taken,
};
use book::{book_pnl_err, trade_class};
use calibration::{
    PyCalibrationInstrumentInput, PyHullWhitePin, bond_calibration_instrument, calibrate,
    calibrate_base_correlation, calibrate_cross_currency, calibrate_inflation, calibrate_jointly,
    calibrate_smoothed, calibrate_survival, calibrate_survival_density, calibration_instruments_of,
    calibration_verb_err, collateral_key, lagged_observation, quote_sheet, tolerance_of,
};
use exceptions::{
    credit_bump_err, credit_quote_err, err, pnl_err, register_exceptions, scenario_err, value_err,
};
use instrument::{swap_from_builder, vanilla_swap};
use pnl::{default_order, explain_pnl, predicted_pnl, reconcile, reset_pnl};
use risk::{PyAggregation, PyBasis, PyRiskAxis, PySensitivity, PyShiftType, delta};
use stores::{
    PyBaseCorrelation, PyCreditVolSurface, PyFixedRateBond, PyFxVolSurface, PyInflationCurve,
    PyRateVolSurface, PySurvivalCurve,
};

/// Runs `f` under an initialised interpreter and the lock — what a test needs
/// to call the `#[pymethods]` that release the lock for their valuation.
#[cfg(test)]
fn gil<T>(f: impl FnOnce(Python<'_>) -> T) -> T {
    Python::initialize();
    Python::attach(f)
}

/// The closed vocabularies that cross as classes, in one place: a class a
/// module forgets to register is a class the stub declares and the module
/// lacks, which `test_stub_parity.py` names.
fn register_vocabularies(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyInterpolation>()?;
    m.add_class::<PyRiskAxis>()?;
    m.add_class::<PyShiftType>()?;
    m.add_class::<PyBasis>()?;
    m.add_class::<PyAggregation>()?;
    m.add_class::<PyMeasure>()?;
    m.add_function(wrap_pyfunction!(delta, m)?)?;
    m.add_class::<calendars::PyBusinessDayConvention>()?;
    m.add_class::<calendars::PyFrequency>()?;
    m.add_class::<calendars::PyPeriod>()?;
    m.add_function(wrap_pyfunction!(calendars::meeting_dates, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::turn_dates, m)?)?;
    m.add_class::<calendars::PyRollConvention>()?;
    m.add_class::<calendars::PyJointCalendarRule>()?;
    m.add_class::<calendars::PyDateGenerationRule>()?;
    m.add_class::<calendars::PyDayOfWeek>()?;
    m.add_class::<calendars::PyImmCycle>()?;
    m.add_class::<products::PyCouponDiscounting>()?;
    m.add_class::<products::PyPriceBasis>()?;
    m.add_class::<products::PyCallKind>()?;
    m.add_class::<products::PyDayType>()?;
    m.add_class::<products::PyBondStrikeKind>()?;
    m.add_class::<products::PyAccrualOnDefault>()?;
    m.add_class::<products::PyLegRole>()?;
    m.add_class::<products::PyDefaultPaymentTime>()?;
    m.add_class::<stores::PyLevelInterpolation>()?;
    m.add_class::<stores::PyYieldConvention>()?;
    m.add_class::<stores::PyDeltaConvention>()?;
    m.add_class::<stores::PyVolConvention>()?;
    m.add_class::<stores::PyStrikeAxis>()?;
    m.add_class::<products::PyOptionKind>()?;
    m.add_class::<products::PyBarrierKind>()?;
    m.add_class::<products::PySigmaShape>()?;
    m.add_class::<products::PyCdsOptionStyle>()?;
    m.add_class::<products::PyCdsStrikeType>()?;
    m.add_class::<products::PySwaptionSettlement>()?;
    m.add_class::<products::PySwaptionEngine>()?;
    m.add_class::<products::PyBondOptionEngine>()?;
    m.add_class::<products::PyPremiumStyle>()?;
    m.add_class::<products::PyExerciseStyle>()?;
    m.add_class::<products::PyCapFloorKind>()?;
    m.add_class::<products::PyAssetSwapKind>()?;
    m.add_class::<products::PyCmeMaturityRounding>()?;
    m.add_class::<products::PyStripScheme>()?;
    m.add_class::<products::PySide>()?;
    m.add_class::<products::PyTrsFunding>()?;
    m.add_class::<products::PyTrsCouponTreatment>()?;
    m.add_class::<products::PyReinvestmentHorizon>()?;
    m.add_class::<products::PyFundingValuation>()?;
    m.add_class::<products::PyFundingDiscounting>()?;
    m.add_class::<products::PyRepoValuation>()?;
    m.add_class::<products::PyRepoSide>()?;
    m.add_class::<products::PyLoanSide>()?;
    m.add_class::<products::PyCallableBy>()?;
    m.add_class::<products::PyAmortisation>()?;
    m.add_class::<products::PyMoneyMarketKind>()?;
    m.add_class::<products::PyMoneyMarketDirection>()?;
    m.add_class::<products::PyCurveReading>()?;
    m.add_class::<products::PyMeetingNode>()?;
    register_more_vocabularies(m)
}

/// The second half of [`register_vocabularies`], split to keep each short.
fn register_more_vocabularies(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<products::PyIndexInterpolation>()?;
    m.add_class::<products::PyInflationReceives>()?;
    m.add_class::<products::PyMonthObservation>()?;
    m.add_class::<products::PyLinkerConvention>()?;
    m.add_class::<products::PyFittedFormKind>()?;
    m.add_class::<products::PyFitWeights>()?;
    m.add_class::<products::PyStubPeriodType>()?;
    m.add_class::<products::PyTurnPeriod>()?;
    m.add_class::<products::PyPeriodUnit>()?;
    m.add_class::<products::PyIborProjection>()?;
    m.add_class::<products::PyFixingWindowRule>()?;
    m.add_class::<products::PySwapLeg>()?;
    m.add_class::<products::PyCompounding>()?;
    m.add_class::<products::PyAccrualBias>()?;
    m.add_class::<products::PyForwardsInCouponPeriod>()?;
    m.add_class::<products::PyNumericalFix>()?;
    m.add_class::<products::PySettlementDateFlows>()?;
    m.add_class::<products::PyCreditIndexFamily>()?;
    m.add_class::<products::PyCreditQuoteKind>()?;
    m.add_class::<products::PySeniority>()?;
    m.add_class::<products::PyDocClause>()?;
    m.add_class::<products::PyBondMeasure>()?;
    m.add_class::<products::PyCouponType>()?;
    m.add_class::<products::PyQuoteUnits>()?;
    m.add_class::<products::PyStreetYieldConvention>()?;
    m.add_class::<products::PyDimension>()?;
    m.add_class::<products::PyQuantityKind>()?;
    m.add_class::<products::PyAssetClass>()?;
    m.add_class::<products::PyCarryRollLeg>()?;
    m.add_class::<products::PyMarketKind>()?;
    m.add_class::<products::PyRole>()?;
    m.add_class::<products::PyOverlap>()?;
    m.add_class::<products::PyFuturesExchange>()?;
    m.add_class::<products::PySabrParameter>()?;
    m.add_class::<products::PySabrRegistry>()?;
    m.add_class::<products::PyAtmConvention>()?;
    m.add_class::<products::PyButterflyForm>()?;
    m.add_class::<legs::PyStubRule>()?;
    m.add_class::<products::PyCouponTreatment>()?;
    m.add_class::<products::PyLoanCollateral>()?;
    m.add_class::<products::PyBasketMethod>()?;
    m.add_class::<products::PyXccyLegSide>()?;
    m.add_class::<products::PyTemplateFamily>()?;
    m.add_class::<products::PyIndexKind>()?;
    m.add_class::<products::PyColumnKind>()?;
    m.add_class::<products::PyReferenceKind>()?;
    m.add_class::<products::PyRepoTier>()?;
    m.add_class::<products::PyProductKind>()?;
    m.add_class::<products::PyPosition>()?;
    m.add_class::<products::PyProtectionSide>()?;
    m.add_class::<products::PyTotalReturnSide>()?;
    m.add_class::<products::PyBarrierAction>()?;
    m.add_class::<PySensitivity>()?;
    Ok(())
}

/// Registers one binding per line.
macro_rules! bindings {
    ($m:ident; $( $kind:ident $($path:ident)::+; )+) => {
        $( bindings!(@$kind $m, $($path)::+); )+
    };
    (@class $m:ident, $path:path) => { $m.add_class::<$path>()?; };
    (@function $m:ident, $path:path) => { $m.add_function(wrap_pyfunction!($path, $m)?)?; };
}

/// New bindings go here, one `class` or `function` line each, in no set order.
/// rustfmt leaves the lines whole, so Git can merge this file line by line
/// (`.gitattributes`). Name the type by its module path instead of a `use`.
fn register_listed(m: &Bound<'_, PyModule>) -> PyResult<()> {
    bindings! { m;
        class intraday_fixings::PyIntradayFixing;
        class intraday_fixings::PyIntradayFixings;
        class account_margin::PyPortfolioMarketRules;
        class account_margin::PyPortfolioCollateralRule;
        class account_margin::PyPortfolioManagerRules;
        class account_margin::PyMarginRulebook;
        class account_margin::PyManagerAssignment;
        class account_margin::PySubaccount;
        class account_margin::PyEffectiveManager;
        class account_margin::PyAccountMargin;
        class account_margin::PyStressedAccountMargin;
        class account_margin::PySnapshotFigure;
        class account_margin::PyMarginSnapshot;
        class account_margin::PyMarginComparison;
        function account_margin::resolve_subaccount_manager;
        function account_margin::account_margin;
        function account_margin::compare_margins;
        function account_margin::compare_to_snapshot;
        class liquidation::PyShockRange;
        class liquidation::PyLiquidationBoundary;
        class liquidation::PyPartialClose;
        class liquidation::PyPartialCloseout;
        function liquidation::shock_margin_account;
        function liquidation::liquidation_boundary;
        function liquidation::partial_closeout;
        class swap_credit::PySwapCreditAdjustments;
        function swap_credit::swap_credit_adjustments;
        class perpetual_marks::PyBookLevel;
        class perpetual_marks::PyOrderBook;
        class perpetual_marks::PyImpactNotional;
        class perpetual_marks::PyImpactPrices;
        function perpetual_marks::impact_prices;
        class perpetual_marks::PyMarkProfile;
        class perpetual_marks::PyMarkObservation;
        class perpetual_marks::PyReconstructedMark;
        class perpetual_marks::PyMarkComparison;
        function perpetual_marks::reconstruct_mark;
        function perpetual_marks::reconcile_marks;
        class price_distribution::PyPriceDistribution;
        class price_distribution::PyPriceMoments;
        class option_quotes::PyQuoteWeighting;
        class option_quotes::PyImpliedForward;
        class option_quotes::PyPreparedOptionChain;
        function option_quotes::implied_forward;
        function option_quotes::prepare_option_chain;
    }
    Ok(())
}

/// The `helixio._core` extension module — the native half of the `helixio`
/// package. The name is private on purpose: the package re-exports everything,
/// and no caller imports this module directly.
#[pymodule]
#[pyo3(name = "_core")]
#[allow(clippy::too_many_lines)]
fn helixio_core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", helixrs::version())?;
    qad::register(m)?;
    m.add("Trade", trade_class(m.py())?)?;
    m.add_class::<records::PyRecords>()?;
    m.add_class::<PyDiscountCurve>()?;
    m.add_class::<PyCurveRecipe>()?;
    m.add_class::<PyMarket>()?;
    m.add_class::<PyInstrument>()?;
    m.add_class::<PyBook>()?;
    m.add_class::<book::PyFinancingLifecycle>()?;
    m.add_class::<book::PyTradeLifecycle>()?;
    m.add_class::<exposure::PyExposureProfile>()?;
    m.add_class::<exposure::PyMarginAgreement>()?;
    m.add_class::<exposure::PyCollateralPath>()?;
    m.add_class::<exposure::PyCollateralAsset>()?;
    m.add_class::<exposure::PyCollateralBasket>()?;
    m.add_class::<exposure::PyWrongWayRisk>()?;
    m.add_class::<book::PyBookCache>()?;
    m.add_class::<book::PyRiskPool>()?;
    m.add_class::<portfolio::PyPortfolio>()?;
    m.add_class::<portfolio::PyPortfolioExplain>()?;
    m.add_class::<PyCounterparty>()?;
    m.add_class::<calendars::PyMeetingSchedule>()?;
    m.add_class::<calendars::PyCentralBank>()?;
    m.add_class::<PyLens>()?;
    m.add_class::<PyScenario>()?;
    m.add_class::<PySelector>()?;
    m.add_class::<PySurvivalCurve>()?;
    m.add_class::<stores::PySpreadCurve>()?;
    m.add_class::<stores::PyRepoSpreadCurve>()?;
    m.add_class::<PyInflationCurve>()?;
    m.add_class::<PyBaseCorrelation>()?;
    m.add_class::<stores::PyCmsSpreadCorrelationCurve>()?;
    m.add_class::<PyCreditVolSurface>()?;
    m.add_class::<PyFxVolSurface>()?;
    m.add_class::<crate::stores::PyFxVolSmile>()?;
    m.add_class::<PyRateVolSurface>()?;
    m.add_class::<stores::PyYoyVolSurface>()?;
    m.add_class::<stores::PyCpiVolSurface>()?;
    m.add_class::<stores::PyFutureOptionVolSurface>()?;
    m.add_class::<PyFixedRateBond>()?;
    register_vocabularies(m)?;
    m.add_class::<crate::stores::PyYieldMoments>()?;
    m.add_class::<crate::named_results::PyZeroCouponQuotes>()?;
    m.add_class::<crate::named_results::PyLinkerInvoice>()?;
    m.add_class::<crate::named_results::PyRepoMargin>()?;
    m.add_class::<crate::named_results::PyNoteComponents>()?;
    m.add_class::<crate::named_results::PyLatticeMoments>()?;
    m.add_class::<crate::named_results::PyCdsOptionValue>()?;
    m.add_class::<crate::named_results::PyIndexIntrinsic>()?;
    m.add_function(wrap_pyfunction!(vanilla_swap, m)?)?;
    m.add_class::<fpml::PyFpmlBook>()?;
    m.add_class::<fpml::PyFpmlTrade>()?;
    m.add_class::<fpml::PyStatedCashflow>()?;
    m.add("fpml_read", wrap_pyfunction!(fpml::fpml_read, m)?)?;
    m.add("fpml_read_all", wrap_pyfunction!(fpml::fpml_read_all, m)?)?;
    m.add("fpml_complete", wrap_pyfunction!(fpml::fpml_complete, m)?)?;
    m.add("calibrate", wrap_pyfunction!(calibrate, m)?)?;
    m.add("calibrate_jointly", wrap_pyfunction!(calibrate_jointly, m)?)?;
    m.add_class::<PyCalibration>()?;
    m.add_class::<PyJointCalibration>()?;
    m.add_class::<PyCalibrationInstrument>()?;
    m.add_class::<calibration::PyQuoteKind>()?;
    m.add_class::<calibration::PyJacobianEngine>()?;
    m.add_class::<PyTolerance>()?;
    m.add_function(wrap_pyfunction!(bond_calibration_instrument, m)?)?;
    m.add_class::<PyRiskFrame>()?;
    m.add(
        "calibrate_survival",
        wrap_pyfunction!(calibrate_survival, m)?,
    )?;
    m.add(
        "calibrate_survival_density",
        wrap_pyfunction!(calibrate_survival_density, m)?,
    )?;
    m.add(
        "calibrate_inflation",
        wrap_pyfunction!(calibrate_inflation, m)?,
    )?;
    m.add_class::<PyCalibratedInflation>()?;
    m.add_function(wrap_pyfunction!(lagged_observation, m)?)?;
    m.add(
        "calibrate_cross_currency",
        wrap_pyfunction!(calibrate_cross_currency, m)?,
    )?;
    m.add(
        "calibrate_base_correlation",
        wrap_pyfunction!(calibrate_base_correlation, m)?,
    )?;
    m.add(
        "calibrate_smoothed",
        wrap_pyfunction!(calibrate_smoothed, m)?,
    )?;
    m.add_class::<PySmoothedCalibration>()?;
    m.add_class::<PyCalibratedBaseCorrelation>()?;
    m.add_class::<PyCalibratedSurvival>()?;
    m.add_class::<PyHullWhiteFit>()?;
    m.add_class::<PyPredictedPnl>()?;
    m.add_class::<PyExplainReport>()?;
    m.add_class::<PyCarryRollReport>()?;
    m.add_class::<PyReconciliation>()?;
    m.add_class::<PyResetPnl>()?;
    m.add_class::<intraday::PyLinearPerpetual>()?;
    m.add_class::<intraday::PySpotPair>()?;
    m.add_class::<crypto_option::PyCryptoOption>()?;
    m.add_class::<crypto_option::PyWindowValue>()?;
    m.add_class::<crypto_option::PySettlementWindow>()?;
    m.add_class::<crypto_option::PyCryptoOptionLedger>()?;
    m.add_class::<intraday::PyListedOption>()?;
    m.add_class::<intraday::PyOptionMarket>()?;
    m.add_class::<intraday::PyOptionSettlement>()?;
    m.add_class::<listed_vol::PyOptionQuoteConvention>()?;
    m.add_class::<listed_vol::PySmileDynamics>()?;
    m.add_class::<listed_vol::PySviParameters>()?;
    m.add_class::<listed_vol::PyListedVolSlice>()?;
    m.add_class::<listed_vol::PyListedVolSurface>()?;
    m.add_class::<listed_vol::PyListedOptionGreeks>()?;
    m.add_class::<listed_vol::PyOptionChain>()?;
    m.add_class::<listed_vol::PyListedVolFit>()?;
    m.add_function(wrap_pyfunction!(listed_vol::calibrate_listed_vols, m)?)?;
    m.add_class::<intraday::PyMarkPrice>()?;
    m.add_class::<intraday::PyPositionTransfer>()?;
    m.add_class::<intraday::PyPositionFill>()?;
    m.add_class::<intraday::PyFundingPayment>()?;
    m.add_class::<intraday::PyFeePayment>()?;
    m.add_class::<intraday::PyPositionActivity>()?;
    m.add_class::<intraday::PyIntradayPnl>()?;
    m.add_function(wrap_pyfunction!(intraday::explain_intraday_pnl, m)?)?;
    m.add_class::<funding::PyFundingPolicy>()?;
    m.add_class::<funding::PyFundingRate>()?;
    m.add_class::<funding::PyFundingIndex>()?;
    m.add_class::<funding::PyFundingAccrual>()?;
    m.add_function(wrap_pyfunction!(funding::funding_premium, m)?)?;
    m.add_function(wrap_pyfunction!(funding::accrue_funding, m)?)?;
    m.add_function(wrap_pyfunction!(funding::periodic_funding, m)?)?;
    m.add_class::<perpetual_ledger::PyLedgerEvent>()?;
    m.add_class::<perpetual_ledger::PyPerpetualLedger>()?;
    m.add_class::<perpetual_contract::PyInversePerpetual>()?;
    m.add_class::<perpetual_contract::PyQuantoPerpetual>()?;
    m.add_class::<perpetual_definition::PyTermEvidence>()?;
    m.add_class::<perpetual_definition::PyPerpetualDefinition>()?;
    m.add_class::<perpetual_definition::PyPerpetualDefinitions>()?;
    m.add_class::<perpetual_report::PyPerpetualPrices>()?;
    m.add_class::<perpetual_report::PyPerpetualValuation>()?;
    m.add_function(wrap_pyfunction!(perpetual_report::value_perpetual, m)?)?;
    m.add_class::<perpetual_report::PyTradeAttribution>()?;
    m.add_function(wrap_pyfunction!(perpetual_report::attribute_perpetual, m)?)?;
    m.add_class::<perpetual_report::PySubaccountStatement>()?;
    m.add_class::<perpetual_report::PyStatementLine>()?;
    m.add_class::<perpetual_report::PySubaccountReconciliation>()?;
    m.add_function(wrap_pyfunction!(perpetual_report::reconcile_subaccount, m)?)?;
    m.add_class::<delta_hedge::PyPackageLeg>()?;
    m.add_class::<delta_hedge::PyOptionPackage>()?;
    m.add_class::<delta_hedge::PyLegExecution>()?;
    m.add_class::<delta_hedge::PyLegObservation>()?;
    m.add_class::<delta_hedge::PyPackageObservation>()?;
    m.add_class::<delta_hedge::PyPerpetualHedge>()?;
    m.add_class::<delta_hedge::PyHedgeAttribution>()?;
    m.add_class::<delta_hedge::PyHedgePnl>()?;
    m.add_class::<delta_hedge::PyDeltaHedgeReport>()?;
    m.add_function(wrap_pyfunction!(delta_hedge::replay_delta_hedge, m)?)?;
    m.add_class::<portfolio_margin::PyMarginVolShock>()?;
    m.add_class::<portfolio_margin::PyMarginRate>()?;
    m.add_class::<portfolio_margin::PyMarginScenario>()?;
    m.add_class::<portfolio_margin::PyVolShockRules>()?;
    m.add_class::<portfolio_margin::PySkewRules>()?;
    m.add_class::<portfolio_margin::PyForwardRules>()?;
    m.add_class::<portfolio_margin::PyOptionDiscountRules>()?;
    m.add_class::<portfolio_margin::PyUnderlyingMarginRules>()?;
    m.add_class::<portfolio_margin::PyAccountMarginRules>()?;
    m.add_class::<portfolio_margin::PyMarginOption>()?;
    m.add_class::<portfolio_margin::PyMarginPerpetual>()?;
    m.add_class::<portfolio_margin::PyMarginCollateral>()?;
    m.add_class::<portfolio_margin::PyMarginBucket>()?;
    m.add_class::<portfolio_margin::PyMarginAccount>()?;
    m.add_class::<portfolio_margin::PyPortfolioMargin>()?;
    m.add_class::<portfolio_margin::PyUnderlyingStress>()?;
    m.add_class::<portfolio_margin::PyCloseoutAssumption>()?;
    m.add_class::<portfolio_margin::PyMarginStress>()?;
    m.add_function(wrap_pyfunction!(portfolio_margin::portfolio_margin, m)?)?;
    m.add_function(wrap_pyfunction!(
        portfolio_margin::stress_margin_account,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(portfolio_margin::closeout_cost, m)?)?;
    m.add_class::<standard_margin::PyShortOptionRules>()?;
    m.add_class::<standard_margin::PyStandardMarketRules>()?;
    m.add_class::<standard_margin::PyCollateralRule>()?;
    m.add_class::<standard_margin::PyStandardMarginRules>()?;
    m.add_class::<standard_margin::PyMarginManager>()?;
    m.add_class::<standard_margin::PyRiskUniverse>()?;
    m.add_class::<standard_margin::PyCollateralBalance>()?;
    m.add_class::<standard_margin::PyOpenOrder>()?;
    m.add_class::<standard_margin::PyStandardMarket>()?;
    m.add_class::<standard_margin::PyStandardMarginAccount>()?;
    m.add_class::<standard_margin::PyStandardMargin>()?;
    m.add_function(wrap_pyfunction!(
        standard_margin::resolve_margin_manager,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(standard_margin::standard_margin, m)?)?;
    m.add_function(wrap_pyfunction!(predicted_pnl, m)?)?;
    m.add_function(wrap_pyfunction!(reset_pnl, m)?)?;
    m.add_function(wrap_pyfunction!(explain_pnl, m)?)?;
    m.add_function(wrap_pyfunction!(reconcile, m)?)?;
    m.add_function(wrap_pyfunction!(default_order, m)?)?;
    // The date substrate.
    m.add_class::<indices::PyIndex>()?;
    m.add_class::<calendars::PyCalendar>()?;
    m.add_class::<sources::PyDemand>()?;
    m.add_class::<sources::PyRecipeAsk>()?;
    m.add_class::<sources::PyMarketData>()?;
    m.add_class::<sources::PyCalendarSpec>()?;
    m.add_class::<sources::PyRecipeSpec>()?;
    m.add_class::<securities::PyBondSpec>()?;
    m.add_class::<market_bond::PyMarketBond>()?;
    m.add("bond_readings", wrap_pyfunction!(market_bond::readings, m)?)?;
    m.add_class::<securities::PySecurityAsk>()?;
    m.add_class::<securities::PySecurityAnswer>()?;
    m.add_function(wrap_pyfunction!(sources::set_data_source, m)?)?;
    m.add_function(wrap_pyfunction!(sources::default_data_source, m)?)?;
    m.add_function(wrap_pyfunction!(sources::ingest_calendars, m)?)?;
    m.add_function(wrap_pyfunction!(sources::ingested_calendars, m)?)?;
    m.add_function(wrap_pyfunction!(sources::registered_calendars, m)?)?;
    m.add_function(wrap_pyfunction!(sources::conventional_pair, m)?)?;
    m.add_function(wrap_pyfunction!(sources::locator_spelling, m)?)?;
    m.add_function(wrap_pyfunction!(sources::listed_future_id, m)?)?;
    m.add_class::<calendars::PySchedule>()?;
    m.add_class::<calendars::PyDayCountFraction>()?;
    m.add_function(wrap_pyfunction!(calendars::schedule, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::add_period, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::last_day_of_month, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::roll, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::nth_weekday, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::next_weekday, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::is_imm_date, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::imm_date, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::next_imm_date, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::prior_imm_date, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::imm_code_of, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::imm_code_to_dates, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::next_cds_imm_date, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::prior_cds_imm_date, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::cds_standard_maturity, m)?)?;
    m.add_function(wrap_pyfunction!(calendars::parse_forward_tenor, m)?)?;
    products::register(m)?;
    sabr::register(m)?;
    products::register_analytics(m)?;
    legs::register(m)?;
    measures::register(m)?;
    register_exceptions(m)?;
    register_listed(m)?;
    Ok(())
}
