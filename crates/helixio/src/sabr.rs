//! The SABR rate smile: the surface, the spec and fit that build one from a
//! grid, the forwards a fit reads, and one point of the smile.

use jiff::civil::Date;
use pyo3::prelude::*;

use crate::records::PyRecords;
use crate::stores::PyRateVolSurface;
use crate::vocab::Named;
use crate::{PyMarket, err, value_err};

crate::vocab::simple_vocabulary! {
    /// The expansion a SABR smile is read under: Hagan's lognormal
    /// (`HaganLognormal`), Hagan's normal (`HaganNormal`), or the normal
    /// β = 0 form that reads a negative forward (`NormalBetaZero`).
    PySabrFormula, helixrs::SabrFormula, "SabrFormula", "helixio.vols", "a SABR formula";
    HaganLognormal,
    HaganNormal,
    NormalBetaZero,
}

/// A SABR rate smile over expiry × tenor: σ_ATM, ρ and ν at each node, β and
/// the shift stated once, α by default implied at each read from the ATM vol at the
/// read's own forward. Pinned with `with_swaption_vols` or `with_cap_vols`
/// beside a grid.
#[pyclass(
    name = "SabrVolSurface",
    frozen,
    module = "helixio.vols",
    from_py_object
)]
#[derive(Clone)]
pub struct PySabrVolSurface {
    pub(crate) inner: helixrs::SabrVolSurface,
}

#[pymethods]
impl PySabrVolSurface {
    fn __repr__(&self) -> String {
        format!(
            "SabrVolSurface({} expiries × {} tenors, {}, beta {}, shift {}{})",
            self.inner.expiries().len(),
            self.inner.tenors().len(),
            self.inner.formula().code(),
            self.inner.beta(),
            self.inner.shift(),
            if self.inner.is_fitted() {
                ", fitted"
            } else {
                ""
            }
        )
    }

    /// A surface from ascending `expiries` and `tenors`, both in years, the
    /// `formula`, CEV exponent `beta` and displacement `shift`, and one row
    /// per expiry of ATM vols, ρs and νs, in tenor order.
    #[new]
    #[pyo3(signature = (expiries, tenors, formula, beta, shift, atm_vols, rhos, nus))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        expiries: Vec<f64>,
        tenors: Vec<f64>,
        formula: Named<helixrs::SabrFormula>,
        beta: f64,
        shift: f64,
        atm_vols: Vec<Vec<f64>>,
        rhos: Vec<Vec<f64>>,
        nus: Vec<Vec<f64>>,
    ) -> PyResult<Self> {
        helixrs::SabrVolSurface::new(helixrs::SabrVolSurfaceTerms {
            expiries,
            tenors,
            formula: formula.value(),
            beta,
            shift,
            atm_vols: &atm_vols,
            rhos: &rhos,
            nus: &nus,
        })
        .map(|inner| Self { inner })
        .map_err(value_err)
    }

    /// Return a surface interpolating alpha at fixed expiry-by-tenor reference forwards.
    fn with_alpha_interpolation(&self, forwards: Vec<Vec<f64>>) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_alpha_interpolation(&forwards)
                .map_err(value_err)?,
        })
    }

    /// Whether reads interpolate alpha at fixed node forwards.
    fn interpolates_alpha(&self) -> bool {
        self.inner.interpolates_alpha()
    }

    /// The expiry pillars, in years.
    fn expiries(&self) -> Vec<f64> {
        self.inner.expiries().to_vec()
    }

    /// The tenor pillars, in years.
    fn tenors(&self) -> Vec<f64> {
        self.inner.tenors().to_vec()
    }

    /// The formula's spelling.
    fn formula(&self) -> PySabrFormula {
        self.inner.formula().into()
    }

    /// The CEV exponent.
    fn beta(&self) -> f64 {
        self.inner.beta()
    }

    /// The displacement.
    fn shift(&self) -> f64 {
        self.inner.shift()
    }

    /// The convention the formula's vols are quoted in: `normal` or
    /// `lognormal`.
    fn vol_convention(&self) -> crate::stores::PyVolConvention {
        self.inner.convention().into()
    }

    /// The node parameters `(atm_vol, rho, nu)` at `(expiry_years,
    /// tenor_years)`: bilinear between nodes, flat beyond the edges.
    fn node_parameters(&self, expiry_years: f64, tenor_years: f64) -> (f64, f64, f64) {
        self.inner
            .view::<f64>()
            .node_parameters(expiry_years, tenor_years)
    }

    /// The smile's vol at `(expiry_years, tenor_years)` for `strike` at
    /// `forward`, in the formula's convention.
    fn vol(&self, expiry_years: f64, tenor_years: f64, forward: f64, strike: f64) -> PyResult<f64> {
        self.inner
            .view::<f64>()
            .vol_at(expiry_years, tenor_years, forward, strike)
            .map_err(value_err)
    }

    /// Whether the surface was fitted, carrying the quote Jacobian a par
    /// vega reads; one stated by its parameters was not.
    fn is_fitted(&self) -> bool {
        self.inner.is_fitted()
    }
}

/// How a grid is fitted to SABR: the formula, β and the shift, all stated,
/// and the acceptance — the RMS vol error as a fraction of a slice's mean
/// quote — with the Halton restarts a slice may spend reaching it.
#[pyclass(name = "SabrSpec", frozen, module = "helixio.vols", from_py_object)]
#[derive(Clone)]
pub struct PySabrSpec {
    pub(crate) inner: helixrs::SabrSpec,
}

#[pymethods]
impl PySabrSpec {
    fn __repr__(&self) -> String {
        format!(
            "SabrSpec({}, beta {}, shift {}, accept {}, max_restarts {})",
            self.inner.formula.code(),
            self.inner.beta,
            self.inner.shift,
            self.inner.accept,
            self.inner.max_restarts
        )
    }

    #[new]
    #[pyo3(signature = (formula, beta, shift, *, accept = 2e-3, max_restarts = 20, vega_weighted = true, interpolate_alpha = false))]
    fn new(
        formula: Named<helixrs::SabrFormula>,
        beta: f64,
        shift: f64,
        accept: f64,
        max_restarts: usize,
        vega_weighted: bool,
        interpolate_alpha: bool,
    ) -> PyResult<Self> {
        let mut spec = helixrs::SabrSpec::new(formula.value(), beta, shift).map_err(value_err)?;
        spec.vega_weighted = vega_weighted;
        spec.interpolate_alpha = interpolate_alpha;
        Ok(Self {
            inner: spec.with_accept(accept).with_max_restarts(max_restarts),
        })
    }

    /// The formula's spelling.
    #[getter]
    fn formula(&self) -> PySabrFormula {
        self.inner.formula.into()
    }

    /// The CEV exponent.
    #[getter]
    fn beta(&self) -> f64 {
        self.inner.beta
    }

    /// The displacement.
    #[getter]
    fn shift(&self) -> f64 {
        self.inner.shift
    }

    /// The acceptance, as a fraction of a slice's mean quote.
    #[getter]
    fn accept(&self) -> f64 {
        self.inner.accept
    }

    /// Use normalized vega weights when true and equal weights otherwise.
    #[getter]
    fn vega_weighted(&self) -> bool {
        self.inner.vega_weighted
    }

    /// Interpolate alpha using fixed calibration forwards when enabled.
    #[getter]
    fn interpolate_alpha(&self) -> bool {
        self.inner.interpolate_alpha
    }

    /// The Halton restarts a slice may spend.
    #[getter]
    fn max_restarts(&self) -> usize {
        self.inner.max_restarts
    }
}

/// A fitted SABR surface and the diagnostics of each slice that built it.
#[pyclass(name = "SabrFit", frozen, module = "helixio.vols")]
pub struct PySabrFit {
    inner: helixrs::SabrFit,
}

#[pymethods]
impl PySabrFit {
    fn __repr__(&self) -> String {
        let accepted = self.inner.slices.iter().filter(|s| s.accepted).count();
        format!(
            "SabrFit({} slices, {accepted} accepted)",
            self.inner.slices.len()
        )
    }

    /// The fitted surface, carrying its quote Jacobian.
    #[getter]
    fn surface(&self) -> PySabrVolSurface {
        PySabrVolSurface {
            inner: self.inner.surface.clone(),
        }
    }

    /// One row per slice: node, forward, parameters, errors, restarts, and
    /// whether it was accepted and passed the butterfly check.
    fn diagnostics(&self) -> PyRecords {
        PyRecords::new(self.inner.diagnostics())
    }
}

/// Fits SABR to every node of the smiled `grid`, each at its forward —
/// `forwards[expiry][tenor]` — under `spec`.
#[pyfunction]
pub(crate) fn calibrate_sabr(
    py: Python<'_>,
    grid: &PyRateVolSurface,
    forwards: Vec<Vec<f64>>,
    spec: &PySabrSpec,
) -> PyResult<PySabrFit> {
    py.detach(|| helixrs::calibrate_sabr(&grid.inner, &forwards, &spec.inner))
        .map(|inner| PySabrFit { inner })
        .map_err(value_err)
}

/// Fits SABR on a dense ATM matrix `atm` with a sparse smile `cube`: σ_ATM
/// from the matrix at every node, ρ and ν fitted at the cube's nodes and read
/// onto the matrix's. Every cube node must be a matrix node.
#[pyfunction]
pub(crate) fn calibrate_sabr_with_atm(
    py: Python<'_>,
    atm: &PyRateVolSurface,
    atm_forwards: Vec<Vec<f64>>,
    cube: &PyRateVolSurface,
    cube_forwards: Vec<Vec<f64>>,
    spec: &PySabrSpec,
) -> PyResult<PySabrFit> {
    py.detach(|| {
        helixrs::calibrate_sabr_with_atm(
            &atm.inner,
            &atm_forwards,
            &cube.inner,
            &cube_forwards,
            &spec.inner,
        )
    })
    .map(|inner| PySabrFit { inner })
    .map_err(value_err)
}

/// One point of a SABR smile: the vol at `strike` for `forward` and
/// `expiry_years`, in `formula`'s convention.
#[pyfunction]
#[pyo3(signature = (formula, forward, strike, expiry_years, alpha, beta, rho, nu, shift = 0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn sabr_implied_vol(
    formula: Named<helixrs::SabrFormula>,
    forward: f64,
    strike: f64,
    expiry_years: f64,
    alpha: f64,
    beta: f64,
    rho: f64,
    nu: f64,
    shift: f64,
) -> PyResult<f64> {
    let params = helixrs::SabrParams {
        alpha,
        beta,
        rho,
        nu,
        shift,
    };
    helixrs::sabr_implied_vol(formula.value(), forward, strike, expiry_years, &params)
        .map_err(value_err)
}

/// The α that reproduces `atm_vol` at `forward` under `formula`.
#[pyfunction]
#[pyo3(signature = (formula, forward, atm_vol, expiry_years, beta, rho, nu, shift = 0.0))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn alpha_from_atm(
    formula: Named<helixrs::SabrFormula>,
    forward: f64,
    atm_vol: f64,
    expiry_years: f64,
    beta: f64,
    rho: f64,
    nu: f64,
    shift: f64,
) -> PyResult<f64> {
    helixrs::alpha_from_atm(
        formula.value(),
        forward,
        atm_vol,
        expiry_years,
        beta,
        rho,
        nu,
        shift,
    )
    .map_err(value_err)
}

/// The forward swap rate per `(expiry, tenor)` on `market`: the par rate of
/// the swap `template` drafts starting each expiry after spot and running each
/// tenor. One row per expiry, one value per tenor.
#[pyfunction]
pub(crate) fn swaption_forwards(
    market: &PyMarket,
    template: crate::products::TemplateCode,
    expiries: Vec<Named<helixrs::Period>>,
    tenors: Vec<Named<helixrs::Period>>,
) -> PyResult<Vec<Vec<f64>>> {
    let t = helixrs::statics::templates::registry::template(&template).map_err(value_err)?;
    let expiries: Vec<helixrs::Period> = expiries.into_iter().map(Named::value).collect();
    let tenors: Vec<helixrs::Period> = tenors.into_iter().map(Named::value).collect();
    helixrs::swaption_forwards(&market.inner, &t, &expiries, &tenors).map_err(err)
}

/// Each caplet's expiry (years) and forward on `market` for the cap on the
/// term `index` from `effective` to `termination`, filtered to the rows the
/// caplet stripper strips; the forwards one per row.
#[pyfunction]
#[pyo3(signature = (index, effective, termination, *, market, first_caplet_excluded = true))]
pub(crate) fn caplet_forwards(
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
    market: &PyMarket,
    first_caplet_excluded: bool,
) -> PyResult<(Vec<f64>, Vec<Vec<f64>>)> {
    let Some(helixrs::AnyIndex::Ibor(ibor)) = helixrs::statics::indices::registry::lookup(index)
    else {
        return Err(value_err(format!("{index} is not a registered term index")));
    };
    helixrs::caplet_forwards(
        &market.inner,
        &ibor,
        effective,
        termination,
        first_caplet_excluded,
    )
    .map_err(err)
}

/// Registers the SABR classes and functions.
pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PySabrFormula>()?;
    m.add_class::<PySabrVolSurface>()?;
    m.add_class::<PySabrSpec>()?;
    m.add_class::<PySabrFit>()?;
    m.add_function(wrap_pyfunction!(calibrate_sabr, m)?)?;
    m.add_function(wrap_pyfunction!(calibrate_sabr_with_atm, m)?)?;
    m.add_function(wrap_pyfunction!(sabr_implied_vol, m)?)?;
    m.add_function(wrap_pyfunction!(alpha_from_atm, m)?)?;
    m.add_function(wrap_pyfunction!(swaption_forwards, m)?)?;
    m.add_function(wrap_pyfunction!(caplet_forwards, m)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spreads, forwards (expiry × tenor), and the vols per node per spread.
    type Cube = (Vec<f64>, Vec<Vec<f64>>, Vec<Vec<Vec<f64>>>);

    /// A normal SABR smile at four nodes, quoted at spreads to the forward.
    fn cube_vols() -> Cube {
        let spreads = vec![-0.01, -0.005, 0.0, 0.005, 0.01, 0.02];
        let forwards = vec![vec![0.032, 0.034], vec![0.033, 0.035]];
        let cells = forwards
            .iter()
            .enumerate()
            .map(|(e, row)| {
                row.iter()
                    .enumerate()
                    .map(|(j, &f)| {
                        let t = [1.0, 2.0][e];
                        let (rho, nu) = ([-0.25, -0.15][j], [0.40, 0.35][e]);
                        let atm = [[0.0085, 0.0090], [0.0090, 0.0095]][e][j];
                        let p = helixrs::SabrParams {
                            alpha: helixrs::alpha_from_atm(
                                helixrs::SabrFormula::HaganNormal,
                                f,
                                atm,
                                t,
                                0.5,
                                rho,
                                nu,
                                0.01,
                            )
                            .unwrap(),
                            beta: 0.5,
                            rho,
                            nu,
                            shift: 0.01,
                        };
                        spreads
                            .iter()
                            .zip([1.0004, 0.9997, 1.0, 1.0003, 0.9995, 1.0006])
                            .map(|(&s, wiggle)| {
                                wiggle
                                    * helixrs::sabr_implied_vol(
                                        helixrs::SabrFormula::HaganNormal,
                                        f,
                                        f + s,
                                        t,
                                        &p,
                                    )
                                    .unwrap()
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();
        (spreads, forwards, cells)
    }

    /// The binding's fit, its diagnostics and its reads are the core's, bit
    /// for bit.
    #[test]
    fn the_binding_fits_and_reads_what_the_core_does() {
        let (spreads, forwards, cells) = cube_vols();
        let grid = PyRateVolSurface::cube(
            vec![1.0, 2.0],
            vec![5.0, 10.0],
            spreads.clone(),
            cells.clone(),
            Named::parsed("normal"),
            Named::parsed("spread_to_atm"),
        )
        .unwrap();
        let spec = PySabrSpec::new(
            Named::parsed("hagan_normal"),
            0.5,
            0.01,
            2e-3,
            20,
            true,
            false,
        )
        .unwrap();
        let py_fit = crate::gil(|py| calibrate_sabr(py, &grid, forwards.clone(), &spec)).unwrap();

        let core_grid = helixrs::RateVolSurface::cube(
            vec![1.0, 2.0],
            vec![5.0, 10.0],
            spreads,
            &cells,
            helixrs::VolConvention::Normal,
        )
        .unwrap()
        .over_the_forward();
        let core_spec =
            helixrs::SabrSpec::new(helixrs::SabrFormula::HaganNormal, 0.5, 0.01).unwrap();
        let core_fit = helixrs::calibrate_sabr(&core_grid, &forwards, &core_spec).unwrap();
        assert_eq!(py_fit.inner, core_fit);
        let (py_rows, core_rows) = (py_fit.diagnostics(), PyRecords::new(core_fit.diagnostics()));
        for column in ["atm_vol", "rho", "nu", "alpha", "rms_error", "restarts"] {
            assert_eq!(
                py_rows.numbers(column),
                core_rows.numbers(column),
                "{column}"
            );
        }
        for column in ["atm", "accepted", "butterfly"] {
            assert_eq!(py_rows.text(column), core_rows.text(column), "{column}");
        }

        let surface = py_fit.surface();
        assert!(surface.is_fitted());
        let core_read = core_fit
            .surface
            .view::<f64>()
            .vol_at(1.5, 7.0, 0.0335, 0.04)
            .unwrap();
        assert_eq!(surface.vol(1.5, 7.0, 0.0335, 0.04).unwrap(), core_read);
        assert_eq!(
            surface.node_parameters(1.5, 7.0),
            core_fit.surface.view::<f64>().node_parameters(1.5, 7.0)
        );
    }

    #[test]
    fn one_smile_point_is_the_cores() {
        let p = helixrs::SabrParams {
            alpha: 0.3,
            beta: 0.6,
            rho: 0.01,
            nu: 0.02,
            shift: 0.0,
        };
        let core =
            helixrs::sabr_implied_vol(helixrs::SabrFormula::HaganLognormal, 0.039, 0.05, 1.0, &p)
                .unwrap();
        let py = sabr_implied_vol(
            Named::parsed("hagan_lognormal"),
            0.039,
            0.05,
            1.0,
            0.3,
            0.6,
            0.01,
            0.02,
            0.0,
        )
        .unwrap();
        assert_eq!(py, core);
        let alpha = alpha_from_atm(
            Named::parsed("hagan_lognormal"),
            0.039,
            core,
            1.0,
            0.6,
            0.01,
            0.02,
            0.0,
        )
        .unwrap();
        assert_eq!(
            alpha,
            helixrs::alpha_from_atm(
                helixrs::SabrFormula::HaganLognormal,
                0.039,
                core,
                1.0,
                0.6,
                0.01,
                0.02,
                0.0
            )
            .unwrap()
        );
    }

    #[test]
    fn beta_is_refused_out_of_range() {
        assert!(
            PySabrSpec::new(
                Named::parsed("hagan_normal"),
                1.5,
                0.0,
                2e-3,
                20,
                true,
                false
            )
            .is_err()
        );
    }
}
