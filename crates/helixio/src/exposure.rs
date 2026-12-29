//! Exposure profiles from netting-set valuation paths.
use crate::records::PyRecords;
use helixrs::ExposureProfile;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::BTreeMap;

/// Weighted net exposures by future year fraction in one reporting currency.
#[pyclass(name = "ExposureProfile", module = "helixio", frozen)]
pub struct PyExposureProfile(ExposureProfile);

#[pymethods]
impl PyExposureProfile {
    #[allow(clippy::unused_self)]
    fn __repr__(&self) -> &'static str {
        "ExposureProfile(exposure paths on a time grid)"
    }

    #[new]
    #[pyo3(signature=(times, paths, *, weights=None, quantile=0.95))]
    fn new(
        py: Python<'_>,
        times: Vec<f64>,
        paths: Vec<Vec<f64>>,
        weights: Option<Vec<f64>>,
        quantile: f64,
    ) -> PyResult<Self> {
        py.detach(|| ExposureProfile::new(&times, &paths, weights.as_deref(), quantile))
            .map(Self)
            .map_err(PyValueError::new_err)
    }

    /// Years, expected positive and negative magnitudes, and potential future exposure.
    fn records(&self) -> PyRecords {
        PyRecords::new(self.0.records())
    }

    /// Return positive costs cva and fva, benefit dva and signed net adjustment.
    #[pyo3(signature=(discounts,counterparty_survival,own_survival,funding_spreads,*,counterparty_recovery,own_recovery))]
    fn adjustments(
        &self,
        discounts: Vec<f64>,
        counterparty_survival: Vec<f64>,
        own_survival: Vec<f64>,
        funding_spreads: Vec<f64>,
        counterparty_recovery: f64,
        own_recovery: f64,
    ) -> PyResult<BTreeMap<&'static str, f64>> {
        let r = self
            .0
            .adjustments(
                &discounts,
                &counterparty_survival,
                &own_survival,
                &funding_spreads,
                counterparty_recovery,
                own_recovery,
            )
            .map_err(PyValueError::new_err)?;
        Ok(amounts(r))
    }

    /// Pair every value path with its own counterparty survival curve.
    #[pyo3(signature=(discounts,conditional_survival,own_survival,funding_spreads,*,counterparty_recovery,own_recovery))]
    #[allow(clippy::too_many_arguments)]
    fn wrong_way_adjustments(
        &self,
        py: Python<'_>,
        discounts: Vec<f64>,
        conditional_survival: Vec<Vec<f64>>,
        own_survival: Vec<f64>,
        funding_spreads: Vec<f64>,
        counterparty_recovery: f64,
        own_recovery: f64,
    ) -> PyResult<PyWrongWayRisk> {
        py.detach(|| {
            self.0.wrong_way_adjustments(
                &discounts,
                &conditional_survival,
                &own_survival,
                &funding_spreads,
                counterparty_recovery,
                own_recovery,
            )
        })
        .map(PyWrongWayRisk)
        .map_err(PyValueError::new_err)
    }
}

fn amounts(r: helixrs::ValuationAdjustments) -> BTreeMap<&'static str, f64> {
    BTreeMap::from([
        ("cva", r.cva),
        ("dva", r.dva),
        ("fva", r.fva),
        ("net", r.net()),
    ])
}

/// Conditional valuation and its matched independent control.
#[pyclass(name = "WrongWayRisk", module = "helixio", frozen)]
pub struct PyWrongWayRisk(helixrs::WrongWayRisk);

#[pymethods]
impl PyWrongWayRisk {
    fn __repr__(&self) -> String {
        format!("WrongWayRisk(cva_change={})", self.0.cva_change())
    }

    /// Path-weighted CVA, DVA, FVA and net adjustment.
    #[getter]
    fn conditional(&self) -> BTreeMap<&'static str, f64> {
        amounts(self.0.conditional)
    }
    /// Adjustments at the marginal survival curve under independence.
    #[getter]
    fn independent(&self) -> BTreeMap<&'static str, f64> {
        amounts(self.0.independent)
    }
    /// Average counterparty survival probabilities at each profile time.
    #[getter]
    fn marginal_survival(&self) -> Vec<f64> {
        self.0.marginal_survival.clone()
    }
    /// Conditional CVA less independent CVA in reporting currency.
    #[getter]
    fn cva_change(&self) -> f64 {
        self.0.cva_change()
    }
}

pub(crate) type TradeMargins<'py> = BTreeMap<String, Option<PyRef<'py, PyMarginAgreement>>>;
pub(crate) type Balances = BTreeMap<String, f64>;

pub(crate) fn financing_margin(
    default: Option<&PyMarginAgreement>,
    overrides: Option<TradeMargins<'_>>,
    settled: Option<Balances>,
    pending: Option<Balances>,
) -> helixrs::trading::FinancingMargin {
    helixrs::trading::FinancingMargin {
        default: default.map(|a| a.0),
        overrides: overrides
            .unwrap_or_default()
            .into_iter()
            .map(|(id, a)| (id, a.map(|x| x.0)))
            .collect(),
        settled: settled.unwrap_or_default(),
        pending: pending.unwrap_or_default(),
    }
}

/// Two-way cash or security margin. Timing parameters count observations on the supplied grid.
#[pyclass(name = "MarginAgreement", module = "helixio", frozen)]
pub struct PyMarginAgreement(pub(crate) helixrs::MarginAgreement);

#[pymethods]
impl PyMarginAgreement {
    fn __repr__(&self) -> String {
        format!(
            "MarginAgreement(counterparty_threshold={}, own_threshold={}, minimum_transfer={}, independent_amount={})",
            self.0.counterparty_threshold,
            self.0.own_threshold,
            self.0.minimum_transfer,
            self.0.independent_amount
        )
    }

    #[new]
    #[pyo3(signature=(*,counterparty_threshold=0.,own_threshold=0.,minimum_transfer=0.,independent_amount=0.,initial_balance=0.,call_every=1,settlement_lag=0,margin_period=0))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        counterparty_threshold: f64,
        own_threshold: f64,
        minimum_transfer: f64,
        independent_amount: f64,
        initial_balance: f64,
        call_every: usize,
        settlement_lag: usize,
        margin_period: usize,
    ) -> PyResult<Self> {
        let agreement = helixrs::MarginAgreement {
            counterparty_threshold,
            own_threshold,
            minimum_transfer,
            independent_amount,
            initial_balance,
            call_every,
            settlement_lag,
            margin_period,
        };
        agreement.validate().map_err(PyValueError::new_err)?;
        Ok(Self(agreement))
    }

    /// Signed calls, settled and closeout balances, and net values by step.
    fn schedule(&self, values: Vec<f64>) -> PyResult<PyRecords> {
        self.0
            .schedule(&values)
            .map(PyRecords::new)
            .map_err(PyValueError::new_err)
    }

    /// Apply margin independently to each pre-collateral netting-set path.
    #[pyo3(signature=(times,paths,*,weights=None,quantile=0.95))]
    fn profile(
        &self,
        py: Python<'_>,
        times: Vec<f64>,
        paths: Vec<Vec<f64>>,
        weights: Option<Vec<f64>>,
        quantile: f64,
    ) -> PyResult<PyExposureProfile> {
        py.detach(|| self.0.profile(&times, &paths, weights.as_deref(), quantile))
            .map(PyExposureProfile)
            .map_err(PyValueError::new_err)
    }

    /// Return one row per asset and observation, including the net portfolio value.
    fn basket_schedule(
        &self,
        py: Python<'_>,
        times: Vec<f64>,
        values: Vec<f64>,
        basket: &PyCollateralBasket,
    ) -> PyResult<PyRecords> {
        py.detach(|| self.0.basket_schedule(&times, &values, &basket.0))
            .map(PyRecords::new)
            .map_err(PyValueError::new_err)
    }

    /// Apply one collateral basket per supplied netting-set value path.
    #[pyo3(signature=(times,paths,baskets,*,weights=None,quantile=0.95))]
    fn basket_profile(
        &self,
        py: Python<'_>,
        times: Vec<f64>,
        paths: Vec<Vec<f64>>,
        baskets: Vec<PyCollateralBasket>,
        weights: Option<Vec<f64>>,
        quantile: f64,
    ) -> PyResult<PyExposureProfile> {
        let baskets: Vec<_> = baskets.into_iter().map(|b| b.0).collect();
        py.detach(|| {
            self.0
                .basket_profile(&times, &paths, &baskets, weights.as_deref(), quantile)
        })
        .map(PyExposureProfile)
        .map_err(PyValueError::new_err)
    }

    /// Mark settled and frozen collateral at each observation's price and haircut.
    fn collateral_schedule(
        &self,
        times: Vec<f64>,
        values: Vec<f64>,
        asset: &PyCollateralPath,
    ) -> PyResult<PyRecords> {
        self.0
            .collateral_schedule(&times, &values, &asset.0)
            .map(PyRecords::new)
            .map_err(PyValueError::new_err)
    }

    /// Apply one collateral path per signed value path before computing exposure.
    #[pyo3(signature=(times,paths,assets,*,weights=None,quantile=0.95))]
    fn collateral_profile(
        &self,
        py: Python<'_>,
        times: Vec<f64>,
        paths: Vec<Vec<f64>>,
        assets: Vec<PyCollateralPath>,
        weights: Option<Vec<f64>>,
        quantile: f64,
    ) -> PyResult<PyExposureProfile> {
        let collateral: Vec<_> = assets.into_iter().map(|a| a.0).collect();
        py.detach(|| {
            self.0
                .collateral_profile(&times, &paths, &collateral, weights.as_deref(), quantile)
        })
        .map(PyExposureProfile)
        .map_err(PyValueError::new_err)
    }
}

/// Prices and optional haircuts include time zero. Rates are annual decimals per interval.
#[pyclass(name = "CollateralPath", module = "helixio", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyCollateralPath(helixrs::CollateralPath);

#[pymethods]
impl PyCollateralPath {
    #[allow(clippy::unused_self)]
    fn __repr__(&self) -> &'static str {
        "CollateralPath(prices, haircuts and rates on a grid)"
    }

    #[new]
    #[pyo3(signature=(prices,*,haircuts=None,rates=None))]
    fn new(
        prices: Vec<f64>,
        haircuts: Option<Vec<f64>>,
        rates: Option<Vec<f64>>,
    ) -> PyResult<Self> {
        helixrs::CollateralPath::new(prices, haircuts, rates)
            .map(Self)
            .map_err(PyValueError::new_err)
    }
}

/// Deliverable collateral with annual net costs and optional unit and concentration caps.
#[pyclass(name = "CollateralAsset", module = "helixio", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyCollateralAsset(helixrs::CollateralAsset);

#[pymethods]
impl PyCollateralAsset {
    #[allow(clippy::unused_self)]
    fn __repr__(&self) -> &'static str {
        "CollateralAsset(an eligible asset and its path)"
    }

    #[new]
    #[pyo3(signature=(name,path,costs,*,limit=1.,inventory=None,group=None,switching_fee=0.,lot_size=None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        name: String,
        path: &PyCollateralPath,
        costs: Vec<f64>,
        limit: f64,
        inventory: Option<f64>,
        group: Option<String>,
        switching_fee: f64,
        lot_size: Option<f64>,
    ) -> PyResult<Self> {
        helixrs::CollateralAsset::new(name, path.0.clone(), costs, limit, inventory, group)
            .and_then(|a| a.with_delivery_terms(switching_fee, lot_size))
            .map(Self)
            .map_err(PyValueError::new_err)
    }
}

/// Cost-aware collateral allocation under asset and group limits.
#[pyclass(name = "CollateralBasket", module = "helixio", frozen, from_py_object)]
#[derive(Clone)]
pub struct PyCollateralBasket(helixrs::CollateralBasket);

#[pymethods]
impl PyCollateralBasket {
    #[allow(clippy::unused_self)]
    fn __repr__(&self) -> &'static str {
        "CollateralBasket(eligible assets and their limits)"
    }

    #[new]
    #[pyo3(signature=(assets,*,group_limits=None,substitute=true,holding_years=1.))]
    fn new(
        assets: Vec<PyCollateralAsset>,
        group_limits: Option<BTreeMap<String, f64>>,
        substitute: bool,
        holding_years: f64,
    ) -> PyResult<Self> {
        helixrs::CollateralBasket::new(
            assets.into_iter().map(|a| a.0).collect(),
            group_limits.unwrap_or_default(),
            substitute,
        )
        .and_then(|b| b.with_holding_years(holding_years))
        .map(Self)
        .map_err(PyValueError::new_err)
    }
}
