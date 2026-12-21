//! Analytic kernels, Hull–White models and calibration.

use super::arm;
use crate::vocab::Named;
use crate::{PyHullWhiteFit, PyInstrument, PyMarket, err, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::models::hw_calibration;
use jiff::civil::Date;
use pyo3::prelude::*;

/// The Black-76 forward-lognormal price, undiscounted: `kind` is `call` or
/// `put`. A forward that isn't positive, or a negative strike, is refused; a
/// zero strike prices the call at the forward and the put at zero.
#[pyfunction]
pub(crate) fn black76(
    forward: f64,
    strike: f64,
    vol: f64,
    expiry_years: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
) -> PyResult<f64> {
    helixrs::models::analytic::black76(forward, strike, vol, expiry_years, kind.value())
        .map_err(value_err)
}

/// The Bachelier (normal) forward price, undiscounted; defined for negative
/// forwards and strikes.
#[pyfunction]
pub(crate) fn bachelier(
    forward: f64,
    strike: f64,
    vol: f64,
    expiry_years: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
) -> f64 {
    helixrs::models::analytic::bachelier(forward, strike, vol, expiry_years, kind.value())
}

/// The Black-76 volatility implying `price`, or `None` where no volatility
/// does — a reading off a price, not a valuation.
#[pyfunction]
pub(crate) fn black76_implied_vol(
    price: f64,
    forward: f64,
    strike: f64,
    expiry_years: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
) -> Option<f64> {
    helixrs::models::analytic::black76_implied_vol(
        price,
        forward,
        strike,
        expiry_years,
        kind.value(),
    )
}

/// The standard normal cumulative distribution.
#[pyfunction]
pub(crate) fn norm_cdf(x: f64) -> f64 {
    helixrs::models::credit::norm_cdf(x)
}

/// The inverse of the standard normal cumulative distribution.
#[pyfunction]
pub(crate) fn inv_norm_cdf(p: f64) -> f64 {
    helixrs::models::credit::inv_norm_cdf(p)
}

/// The large-homogeneous-pool expected tranche loss as a pool-loss fraction:
/// `E[min(max(L − attach, 0), detach − attach)]` for unconditional default
/// probability `pd`, loss given default `lgd` and asset correlation `rho`
/// under the one-factor Gaussian copula, or the double-t with `factor_dof`
/// and `idiosyncratic_dof` (both or neither).
#[pyfunction]
#[pyo3(signature = (pd, lgd, attach, detach, rho, *, factor_dof=None, idiosyncratic_dof=None))]
pub(crate) fn expected_tranche_loss(
    pd: f64,
    lgd: f64,
    attach: f64,
    detach: f64,
    rho: f64,
    factor_dof: Option<f64>,
    idiosyncratic_dof: Option<f64>,
) -> PyResult<f64> {
    if !((0.0..=1.0).contains(&attach) && attach < detach && detach <= 1.0) {
        return Err(value_err(format!(
            "tranche bounds need 0 <= attach < detach <= 1, not {attach} and {detach}"
        )));
    }
    correlation_in_range(rho)?;
    let copula = helixrs::Copula::from_degrees_of_freedom(factor_dof, idiosyncratic_dof)
        .map_err(value_err)?;
    Ok(helixrs::expected_tranche_loss(
        pd, lgd, attach, detach, rho, copula,
    ))
}

/// `P(fewer than n defaults)` for a finite basket under the one-factor
/// Gaussian copula, or the double-t with `factor_dof` and
/// `idiosyncratic_dof` (both or neither), from each constituent's own
/// default probability `pds` and the asset correlation `rho`.
#[pyfunction]
#[pyo3(signature = (pds, rho, n, *, factor_dof=None, idiosyncratic_dof=None))]
pub(crate) fn basket_survival_probability(
    pds: Vec<f64>,
    rho: f64,
    n: usize,
    factor_dof: Option<f64>,
    idiosyncratic_dof: Option<f64>,
) -> PyResult<f64> {
    if n < 1 || n > pds.len() {
        return Err(value_err(format!(
            "trigger rank {n} outside 1..={} for a basket of {} names",
            pds.len(),
            pds.len()
        )));
    }
    correlation_in_range(rho)?;
    let copula = helixrs::Copula::from_degrees_of_freedom(factor_dof, idiosyncratic_dof)
        .map_err(value_err)?;
    Ok(helixrs::basket_survival_probability(&pds, rho, n, copula))
}

/// The copula kernels take a correlation in `[0, 1)`; the core asserts it,
/// the binding refuses it as a value error.
fn correlation_in_range(rho: f64) -> PyResult<()> {
    if (0.0..1.0).contains(&rho) {
        Ok(())
    } else {
        Err(value_err(format!("correlation {rho} outside [0, 1)")))
    }
}

/// A Hull-White volatility as Python states it: one float, or `(t_end, σ)`
/// pieces with interval ends in years, the last piece extending flat.
#[derive(FromPyObject)]
pub(crate) enum PySigmaInput {
    Flat(f64),
    Pieces(Vec<(f64, f64)>),
}

/// A validated one-factor Hull-White model: mean reversion `a` and a
/// volatility — flat, or a piecewise-constant term — the value a calibration
/// writes and a caller pins.
#[pyclass(name = "HullWhite", frozen, module = "helixio.models", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyHullWhite {
    inner: helixrs::HullWhite,
}

#[pymethods]
impl PyHullWhite {
    /// A model with mean reversion `a` (strictly positive) and volatility
    /// `sigma`: a non-negative float, or `(t_end, σ)` pieces with strictly
    /// increasing positive ends in years.
    #[new]
    fn new(mean_reversion: f64, sigma: PySigmaInput) -> PyResult<Self> {
        let term = match sigma {
            PySigmaInput::Flat(sigma) => helixrs::SigmaTerm::Flat(sigma),
            PySigmaInput::Pieces(pieces) => {
                let (ends, values) = pieces.into_iter().unzip();
                helixrs::SigmaTerm::pieces(ends, values).map_err(value_err)?
            }
        };
        Ok(Self {
            inner: helixrs::HullWhite::with_term(mean_reversion, term).map_err(value_err)?,
        })
    }
    /// Mean-reversion speed `a`.
    #[getter]
    fn mean_reversion(&self) -> f64 {
        self.inner.mean_reversion
    }
    /// Short-rate volatility: the float for a flat model, the `(t_end, σ)`
    /// pieces otherwise.
    #[getter]
    fn sigma(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        match &self.inner.sigma {
            helixrs::SigmaTerm::Flat(sigma) => crate::to_python(py, sigma),
            helixrs::SigmaTerm::Pieces { ends, values } => crate::to_python(
                py,
                ends.iter()
                    .copied()
                    .zip(values.iter().copied())
                    .collect::<Vec<(f64, f64)>>(),
            ),
        }
    }
    /// `B(t, T) = (1 − e^{−a(T−t)}) / a`, the model's duration factor, in
    /// years.
    fn b(&self, t: f64, maturity: f64) -> f64 {
        self.inner.b(t, maturity)
    }
    /// The volatility of the `bond_maturity` discount bond seen from `expiry_years`,
    /// both in years; zero when the option has no life or the bond matures at
    /// expiry.
    fn bond_option_vol(&self, expiry_years: f64, bond_maturity: f64) -> f64 {
        self.inner.bond_option_vol(expiry_years, bond_maturity)
    }
    /// `V(s, t)`: the variance of the model's Gaussian factor at `t` given
    /// its state at `s`, both in years.
    fn variance(&self, s: f64, t: f64) -> f64 {
        self.inner.variance(s, t)
    }
    /// `C(t)`: the drift convexity `Cov(∫₀ᵗ x, x_t)`, the displacement over
    /// the forward at `t` years.
    fn drift_convexity(&self, t: f64) -> f64 {
        self.inner.drift_convexity(t)
    }
    /// `I(s, t)`: the variance of `∫ₛᵗ x` given the state at `s`.
    fn integrated_variance(&self, s: f64, t: f64) -> f64 {
        self.inner.integrated_variance(s, t)
    }
    /// `Λ`: the futures convexity exponent of a term rate fixing at `t` and
    /// running to `maturity` (years), `E[1/P(t, T)] = P(0, t)/P(0, T)·e^Λ`.
    fn convexity_exponent(&self, t: f64, maturity: f64) -> f64 {
        self.inner.convexity_exponent(t, maturity)
    }
    /// The compounded futures convexity exponent from `start` to `end`
    /// (years): what `with_hull_white_convexity` applies to a futures rate
    /// compounded in arrears.
    fn compounded_convexity_exponent(&self, start: f64, end: f64) -> f64 {
        self.inner.compounded_convexity_exponent(start, end)
    }
    fn __repr__(&self) -> String {
        match &self.inner.sigma {
            helixrs::SigmaTerm::Flat(sigma) => format!(
                "HullWhite(mean_reversion {}, sigma {sigma})",
                self.inner.mean_reversion
            ),
            helixrs::SigmaTerm::Pieces { values, .. } => format!(
                "HullWhite(mean_reversion {}, sigma term of {} pieces)",
                self.inner.mean_reversion,
                values.len()
            ),
        }
    }
}

/// The affine factors `(A, B)` of the model's discount bond seen from `t`:
/// `P(t, maturity; r) = A · e^{−B·r}`.
#[pyfunction]
pub(crate) fn discount_bond_affine(
    model: &PyHullWhite,
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] t: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
) -> PyResult<(f64, f64)> {
    let view = curve.inner.view::<f64>();
    helixrs::discount_bond_affine(&model.inner.lift::<f64>(), &view, t, maturity)
        .map_err(crate::err)
}

/// A European option on a zero-coupon bond under Hull-White, per unit face:
/// the closed form on the `bond_maturity` discount bond, struck at `strike`,
/// exercised at `expiry`. `kind` is `"call"` or `"put"`.
#[pyfunction]
pub(crate) fn zero_bond_option(
    model: &PyHullWhite,
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] bond_maturity: Date,
    strike: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
) -> PyResult<f64> {
    let kind = kind.value();
    let view = curve.inner.view::<f64>();
    helixrs::zero_bond_option(
        &model.inner.lift::<f64>(),
        &view,
        expiry,
        bond_maturity,
        strike,
        kind,
    )
    .map_err(crate::err)
}

/// The Hull-White σ at which the zero-bond option prices at `target_price`,
/// as `(sigma, d_sigma_d_price, price)` — the implicit-function derivative of
/// the fit beside it — or `None` where no σ reaches the price. `model`'s mean
/// reversion is held; its σ is ignored.
#[pyfunction]
pub(crate) fn sigma_from_price(
    model: &PyHullWhite,
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] bond_maturity: Date,
    strike: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
    target_price: f64,
) -> Option<(f64, f64, f64)> {
    let view = curve.inner.view::<f64>();
    helixrs::models::short_rate::sigma_from_price(
        &model.inner,
        &view,
        expiry,
        bond_maturity,
        strike,
        kind.value(),
        target_price,
    )
    .map(|p| (p.value, p.d_value_d_price, p.price))
}

/// A European option on a coupon bond under Hull-White by Jamshidian's
/// decomposition, per unit face. `coupons` are per unit face, one per
/// `pay_dates` entry, and include the redemption on the last date; `strike`
/// is in the same units. `kind` is `"call"` or `"put"`.
#[pyfunction]
pub(crate) fn coupon_bond_option(
    model: &PyHullWhite,
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    #[pyo3(from_py_with = crate::dates_arg::dates)] pay_dates: Vec<Date>,
    coupons: Vec<f64>,
    strike: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
) -> PyResult<f64> {
    let kind = kind.value();
    let view = curve.inner.view::<f64>();
    helixrs::coupon_bond_option(
        &model.inner.lift::<f64>(),
        &view,
        expiry,
        &pay_dates,
        &coupons,
        strike,
        kind,
    )
    .map_err(crate::err)
}

/// The instantaneous forward `f(0, date)` off `curve`: a centred difference
/// of `−ln P(0, ·)` over a week, the stencil the lattice fit uses.
#[pyfunction]
pub(crate) fn instantaneous_forward(
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<f64> {
    let view = curve.inner.view::<f64>();
    helixrs::instantaneous_forward(&view, date).map_err(crate::err)
}

/// A **continuously compounded** spread quoted at a periodic `frequency`:
/// `m·(e^{s/m} − 1)`. The lattice's OAS is continuous; this is presentation.
#[pyfunction]
pub(crate) fn compounded_oas(oas: f64, frequency: Named<helixrs::Frequency>) -> f64 {
    helixrs::compounded_oas(oas, frequency.value())
}

/// A unit payment at one grid step — the smallest asset that shows the fit.
struct UnitPayoff {
    last: usize,
}

impl helixrs::DiscretizedAsset<f64> for UnitPayoff {
    fn last_step(&self) -> usize {
        self.last
    }
    fn adjust_values(&self, step: usize, _: &helixrs::HullWhiteLattice<f64>, values: &mut [f64]) {
        if step == self.last {
            values.fill(1.0);
        }
    }
}

/// The Hull-White trinomial lattice, built and curve-fitted on construction.
///
/// The grid runs from the curve's reference date to `horizon` at
/// `steps_per_year`, with every `mandatory` date placed on a slice exactly.
#[pyclass(name = "HullWhiteLattice", frozen, module = "helixio.models")]
pub(crate) struct PyHullWhiteLattice {
    inner: helixrs::HullWhiteLattice<f64>,
}

#[pymethods]
impl PyHullWhiteLattice {
    #[new]
    #[pyo3(signature = (model, curve, horizon, steps_per_year = helixrs::models::lattice::DEFAULT_STEPS_PER_YEAR, mandatory = None))]
    fn new(
        model: &PyHullWhite,
        curve: &crate::PyDiscountCurve,
        #[pyo3(from_py_with = crate::dates_arg::date)] horizon: Date,
        steps_per_year: u32,
        #[pyo3(from_py_with = crate::dates_arg::optional_dates)] mandatory: Option<Vec<Date>>,
    ) -> PyResult<Self> {
        use helixrs::curves::discount::YieldCurve;
        let view = curve.inner.view::<f64>();
        let grid = helixrs::TimeGrid::build_with_mandatory(
            view.reference_date(),
            horizon,
            steps_per_year,
            mandatory.as_deref().unwrap_or(&[]),
        )
        .map_err(crate::err)?;
        let inner = helixrs::HullWhiteLattice::build(model.inner.lift::<f64>(), grid, &view)
            .map_err(crate::err)?;
        Ok(Self { inner })
    }
    /// The number of steps; there are `n_steps + 1` slices.
    fn n_steps(&self) -> usize {
        self.inner.grid().n_steps()
    }
    /// The slice dates, the reference date first.
    fn dates(&self) -> Vec<Date> {
        self.inner.grid().dates.clone()
    }
    /// The slice times in years from the reference date.
    fn times(&self) -> Vec<f64> {
        self.inner.grid().times.clone()
    }
    /// The slice index of `date`: exact on a grid date, else the nearest
    /// slice, or `None` outside the grid.
    fn step_of(&self, #[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> Option<usize> {
        self.inner.grid().step_of(date)
    }
    /// The node levels `j` at `step`, from `−half_width` to `half_width`.
    fn levels(&self, step: usize) -> PyResult<Vec<i64>> {
        self.check_step(step)?;
        Ok(self.inner.levels(step).collect())
    }
    /// The short rate at node `(step, level)`.
    fn node_rate(&self, step: usize, level: i64) -> PyResult<f64> {
        self.check_step(step)?;
        let hw = self.inner.levels(step).last().unwrap_or(0);
        if level.abs() > hw {
            return Err(value_err(format!(
                "level {level} is outside the lattice at step {step}, whose levels run from {} to {hw}",
                -hw
            )));
        }
        Ok(self.inner.node_rate(step, level))
    }
    /// A unit payment at `maturity` rolled back to the root under a
    /// continuously compounded spread `oas` — the lattice's discount factor.
    #[pyo3(signature = (maturity, oas = 0.0))]
    fn discount_bond(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
        oas: f64,
    ) -> PyResult<f64> {
        let last = self
            .inner
            .grid()
            .step_of(maturity)
            .ok_or_else(|| value_err(format!("{maturity} is outside the lattice grid")))?;
        Ok(self.inner.rollback(&UnitPayoff { last }, oas))
    }
    fn __repr__(&self) -> String {
        let grid = self.inner.grid();
        format!(
            "HullWhiteLattice({} steps, {} to {})",
            grid.n_steps(),
            grid.dates[0],
            grid.dates[grid.n_steps()]
        )
    }
}

impl PyHullWhiteLattice {
    fn check_step(&self, step: usize) -> PyResult<()> {
        let n = self.inner.grid().n_steps();
        if step > n {
            return Err(value_err(format!(
                "step {step} is outside the lattice, whose steps run from 0 to {n}"
            )));
        }
        Ok(())
    }
}

/// A European payer swaption under Hull-White, per unit notional: the
/// par-struck put on the coupon bond paying `fixed_rate × accrual` on
/// `pay_dates` plus redemption, on `curve`.
#[pyfunction]
pub(crate) fn payer_swaption(
    mean_reversion: f64,
    sigma: f64,
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    #[pyo3(from_py_with = crate::dates_arg::dates)] pay_dates: Vec<Date>,
    accruals: Vec<f64>,
    fixed_rate: f64,
) -> PyResult<f64> {
    let view = curve.inner.view::<f64>();
    helixrs::models::short_rate::payer_swaption(
        &helixrs::HullWhiteParameters::flat(mean_reversion, sigma),
        &view,
        expiry,
        &pay_dates,
        &accruals,
        fixed_rate,
    )
    .map_err(crate::err)
}

/// A European receiver swaption under Hull-White, per unit notional: the
/// par-struck call on the same coupon bond as `payer_swaption`.
#[pyfunction]
pub(crate) fn receiver_swaption(
    mean_reversion: f64,
    sigma: f64,
    curve: &crate::PyDiscountCurve,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    #[pyo3(from_py_with = crate::dates_arg::dates)] pay_dates: Vec<Date>,
    accruals: Vec<f64>,
    fixed_rate: f64,
) -> PyResult<f64> {
    let view = curve.inner.view::<f64>();
    helixrs::models::short_rate::receiver_swaption(
        &helixrs::HullWhiteParameters::flat(mean_reversion, sigma),
        &view,
        expiry,
        &pay_dates,
        &accruals,
        fixed_rate,
    )
    .map_err(crate::err)
}

/// The co-terminal swaption strip a callable implies: one `(expiry, end)`
/// per exercisable call, each running to the bond's maturity.
#[pyfunction]
pub(crate) fn strip_from_callable(
    instrument: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
) -> PyResult<Vec<(Date, Date)>> {
    let bond = arm(
        instrument,
        "strip_from_callable",
        "CallableBond",
        |i| match i {
            AnyInstrument::Callable(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    Ok(hw_calibration::strip_from_callable(bond, valuation)
        .into_iter()
        .map(|point| (point.expiry, point.end))
        .collect())
}

/// Fits Hull–White's volatility to the ATM normal vols `market` quotes on
/// the strip `instrument` implies, holding `mean_reversion` fixed — flat by
/// least squares, or `shape="piecewise"` for one piece per strip expiry.
#[pyfunction]
#[pyo3(name = "hull_white")]
#[pyo3(signature = (market, instrument, mean_reversion, shape = Named(helixrs::SigmaShape::Flat)))]
pub(crate) fn calibrate_hull_white(
    py: Python<'_>,
    market: &PyMarket,
    instrument: &PyInstrument,
    mean_reversion: f64,
    shape: Named<helixrs::SigmaShape>,
) -> PyResult<PyHullWhiteFit> {
    let shape = shape.value();
    let bond = arm(
        instrument,
        "calibrate_hull_white",
        "CallableBond",
        |i| match i {
            AnyInstrument::Callable(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let core = &market.inner;
    let inner = py
        .detach(|| hw_calibration::calibrate_hull_white(core, bond, mean_reversion, shape))
        .map_err(err)?;
    Ok(PyHullWhiteFit { inner })
}

/// Fit positive flat sigma and mean reversion together from at least two
/// independent ATM swaption quotes. The fit minimizes squared price errors.
/// Quote sensitivities include both fitted parameters in strip order.
#[pyfunction]
#[pyo3(name = "hull_white_joint", signature = (market, currency, strip, *, collateral = None))]
pub(crate) fn calibrate_hull_white_joint(
    py: Python<'_>,
    market: &PyMarket,
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date_pairs)] strip: Vec<(Date, Date)>,
    collateral: Option<&str>,
) -> PyResult<PyHullWhiteFit> {
    let ccy = currency.parse().map_err(value_err)?;
    let coll = collateral.unwrap_or(currency).parse().map_err(value_err)?;
    let points: Vec<_> = strip
        .into_iter()
        .map(|(expiry, end)| hw_calibration::StripPoint { expiry, end })
        .collect();
    let core = &market.inner;
    let inner = py
        .detach(|| {
            hw_calibration::calibrate_hull_white_joint(
                core,
                ccy,
                helixrs::CollateralSpec::Currency(coll),
                &points,
            )
        })
        .map_err(err)?;
    Ok(PyHullWhiteFit { inner })
}

/// Fits Hull–White's volatility to the ATM normal vols `market` quotes on an
/// explicit strip of `(expiry, end)` pairs, holding `mean_reversion` fixed —
/// the input `calibration.hull_white` derives from a callable, supplied
/// directly. `collateral` names the discounting currency; `currency`'s own
/// when `None`.
#[pyfunction]
#[pyo3(name = "hull_white_strip")]
#[pyo3(signature = (market, currency, strip, mean_reversion, *, collateral = None, shape = Named(helixrs::SigmaShape::Flat)))]
pub(crate) fn calibrate_hull_white_to_strip(
    py: Python<'_>,
    market: &PyMarket,
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date_pairs)] strip: Vec<(Date, Date)>,
    mean_reversion: f64,
    collateral: Option<&str>,
    shape: Named<helixrs::SigmaShape>,
) -> PyResult<PyHullWhiteFit> {
    let shape = shape.value();
    let ccy: helixrs::Currency = currency.parse().map_err(value_err)?;
    let coll: helixrs::Currency = collateral.unwrap_or(currency).parse().map_err(value_err)?;
    let points: Vec<hw_calibration::StripPoint> = strip
        .into_iter()
        .map(|(expiry, end)| hw_calibration::StripPoint { expiry, end })
        .collect();
    let core = &market.inner;
    let inner = py
        .detach(|| {
            hw_calibration::calibrate_hull_white_to_strip(
                core,
                ccy,
                helixrs::CollateralSpec::Currency(coll),
                &points,
                mean_reversion,
                shape,
            )
        })
        .map_err(err)?;
    Ok(PyHullWhiteFit { inner })
}

/// The fit, and the market with its σ and mean reversion pinned — ready to
/// price the callable it was fitted to.
#[pyfunction]
#[pyo3(name = "hull_white_pinned")]
#[pyo3(signature = (market, instrument, mean_reversion, shape = Named(helixrs::SigmaShape::Flat)))]
pub(crate) fn calibrate_hull_white_and_pin(
    py: Python<'_>,
    market: &PyMarket,
    instrument: &PyInstrument,
    mean_reversion: f64,
    shape: Named<helixrs::SigmaShape>,
) -> PyResult<(PyMarket, PyHullWhiteFit)> {
    let shape = shape.value();
    let bond = arm(
        instrument,
        "calibrate_hull_white_and_pin",
        "CallableBond",
        |i| match i {
            AnyInstrument::Callable(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let core = &market.inner;
    let (pinned, inner) = py
        .detach(|| hw_calibration::calibrate_hull_white_and_pin(core, bond, mean_reversion, shape))
        .map_err(err)?;
    Ok((PyMarket { inner: pinned }, PyHullWhiteFit { inner }))
}

fn bermudan(instrument: &PyInstrument) -> PyResult<&helixrs::BermudanSwaption> {
    arm(
        instrument,
        "Bermudan pricing",
        "BermudanSwaption",
        |i| match i {
            AnyInstrument::BermudanSwaption(b) => Some(b.as_ref()),
            _ => None,
        },
    )
}

/// A reusable shared tree for one market snapshot.
#[pyclass(name = "BermudanPortfolio", frozen, module = "helixio.models")]
pub(crate) struct PyBermudanPortfolio {
    inner: helixrs::BermudanPortfolio,
}

type Regions = Vec<(Date, Vec<(f64, f64)>)>;
fn bad_index() -> PyErr {
    pyo3::exceptions::PyIndexError::new_err("invalid Bermudan position")
}
#[pymethods]
impl PyBermudanPortfolio {
    #[new]
    #[pyo3(signature=(market,options,steps=None))]
    fn new(
        py: Python<'_>,
        market: &PyMarket,
        options: Vec<PyInstrument>,
        steps: Option<u32>,
    ) -> PyResult<Self> {
        let trades = options.iter().map(bermudan).collect::<PyResult<Vec<_>>>()?;
        let core = &market.inner;
        let inner = py
            .detach(|| helixrs::BermudanPortfolio::new(core, &trades, steps))
            .map_err(err)?;
        Ok(Self { inner })
    }
    fn __repr__(&self) -> String {
        format!("BermudanPortfolio({} steps)", self.inner.n_steps())
    }

    /// Number of intervals on the shared tree.
    #[getter]
    fn n_steps(&self) -> usize {
        self.inner.n_steps()
    }
    /// Return values in portfolio order on the shared tree.
    fn prices(&self, py: Python<'_>) -> Vec<f64> {
        py.detach(|| self.inner.prices())
    }
    /// Return one value by zero-based portfolio index.
    fn npv(&self, py: Python<'_>, index: usize) -> PyResult<f64> {
        py.detach(|| self.inner.npv(index)).ok_or_else(bad_index)
    }
    /// Return each exercise date and its inclusive short-rate intervals on the market curve. Ties continue.
    fn exercise_regions(&self, py: Python<'_>, index: usize) -> PyResult<Regions> {
        Ok(py
            .detach(|| self.inner.exercise_regions(index))
            .ok_or_else(bad_index)?
            .into_iter()
            .map(|r| (r.date, r.intervals))
            .collect())
    }
}

/// Integrate a Bermudan over eight Gaussian standard deviations on either side of the mean.
#[pyfunction]
#[pyo3(signature=(market,instrument,half_grid=256))]
pub(crate) fn bermudan_gaussian(
    py: Python<'_>,
    market: &PyMarket,
    instrument: &PyInstrument,
    half_grid: u32,
) -> PyResult<f64> {
    use helixrs::PricingRiskFactors;
    let trade = bermudan(instrument)?;
    let core = &market.inner;
    py.detach(|| {
        let lift = core.lift::<f64>();
        let mv = core.view(&lift)?;
        trade.gaussian_npv(&mv.resolve(&trade.risk_factors()?)?, half_grid)
    })
    .map_err(err)
}

type QuoteRisk = (f64, Vec<(Date, Date, f64)>);
/// Return price and (expiry, end, sensitivity) rows per unit normal volatility for explicit quotes.
#[pyfunction]
pub(crate) fn bermudan_quote_risk(
    py: Python<'_>,
    market: &PyMarket,
    instrument: &PyInstrument,
    fit: &PyHullWhiteFit,
) -> PyResult<QuoteRisk> {
    let trade = bermudan(instrument)?;
    let core = &market.inner;
    let fit = &fit.inner;
    let (price, rows) = py.detach(|| trade.quote_risk(core, fit)).map_err(err)?;
    Ok((
        price,
        rows.into_iter()
            .map(|(p, v)| (p.expiry, p.end, v))
            .collect(),
    ))
}

/// Clamp each all-in reset relative to the previous paid rate along a single path.
#[pyfunction]
pub(crate) fn ratchet_rates(
    previous: f64,
    max_up: f64,
    max_down: f64,
    rates: Vec<f64>,
) -> PyResult<Vec<f64>> {
    helixrs::ratchet_rates(previous, max_up, max_down, &rates).map_err(value_err)
}

/// Two-factor Gaussian short rates fitted to the supplied discount curve.
#[pyclass(name = "Gaussian2", frozen, module = "helixio.models")]
pub(crate) struct PyGaussian2 {
    inner: helixrs::Gaussian2,
}
type PeriodTerms = (f64, f64, f64, Option<f64>);
type StateRow = ([f64; 3], Option<f64>, f64);
#[pymethods]
impl PyGaussian2 {
    #[new]
    fn new(a: f64, b: f64, sigma: f64, eta: f64, rho: f64) -> PyResult<Self> {
        Ok(Self {
            inner: helixrs::Gaussian2::new(a, b, sigma, eta, rho).map_err(value_err)?,
        })
    }
    fn __repr__(&self) -> String {
        format!("{:?}", self.inner)
    }
    /// Return out-of-sample value and standard error under G2++.
    #[pyo3(signature=(market,instrument,*,paths=32768,seed=42))]
    fn bermudan_lsm(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        instrument: &PyInstrument,
        paths: usize,
        seed: u64,
    ) -> PyResult<(f64, f64)> {
        let option = bermudan(instrument)?;
        let core = &market.inner;
        py.detach(|| self.inner.bermudan_lsm(core, option, paths, seed))
            .map_err(err)
    }

    /// Receive ratcheted resets, pay fixed. Settlements are signed to the holder.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(curve,dates,periods,limits,*,callable_by=Named::parsed("holder"),paths=32768,seed=42))]
    fn ratchet_swap(
        &self,
        py: Python<'_>,
        curve: &crate::PyDiscountCurve,
        #[pyo3(from_py_with=crate::dates_arg::dates)] dates: Vec<Date>,
        periods: Vec<PeriodTerms>,
        limits: (f64, f64, f64),
        callable_by: Named<helixrs::CallableBy>,
        paths: usize,
        seed: u64,
    ) -> PyResult<(f64, f64)> {
        let owner = callable_by.value();
        let disc = &curve.inner;
        py.detach(|| {
            self.inner.ratchet_swap(
                &disc.view::<f64>(),
                &dates,
                &periods,
                limits,
                owner,
                paths,
                seed,
            )
        })
        .map_err(err)
    }
}

/// Rows by date and path of state, exercise amount or None, and cash if continued.
#[pyfunction]
pub(crate) fn least_squares_mc(py: Python<'_>, rows: Vec<Vec<StateRow>>) -> PyResult<(f64, f64)> {
    py.detach(|| helixrs::least_squares_mc(&rows)).map_err(err)
}

/// Stored parameter labels in directional risk order.
#[pyfunction]
pub(crate) fn risk_coordinates(market: &PyMarket) -> PyResult<Vec<String>> {
    let lift = market.inner.lift::<f64>();
    Ok(market
        .inner
        .view(&lift)
        .map_err(err)?
        .input_ids()
        .iter()
        .map(ToString::to_string)
        .collect())
}

/// NPV, dx, dy, dxx, dyy, dxy for two stored-input directions.
#[pyfunction]
pub(crate) fn bermudan_cross_risk(
    py: Python<'_>,
    market: &PyMarket,
    instrument: &PyInstrument,
    x: Vec<f64>,
    y: Vec<f64>,
) -> PyResult<Vec<f64>> {
    let option = bermudan(instrument)?;
    let core = &market.inner;
    py.detach(|| option.cross_risk(core, &x, &y))
        .map(|v| v.to_vec())
        .map_err(err)
}

/// Return steps, value and short-rate exercise intervals for each resolution.
#[pyfunction]
pub(crate) fn bermudan_convergence(
    py: Python<'_>,
    market: &PyMarket,
    instrument: &PyInstrument,
    steps: Vec<u32>,
) -> PyResult<Vec<(u32, f64, Regions)>> {
    let option = bermudan(instrument)?;
    let core = &market.inner;
    let results = py
        .detach(|| helixrs::BermudanPortfolio::convergence(core, option, &steps))
        .map_err(err)?;
    Ok(results
        .into_iter()
        .map(|(n, pv, rows)| {
            (
                n,
                pv,
                rows.into_iter().map(|r| (r.date, r.intervals)).collect(),
            )
        })
        .collect())
}
