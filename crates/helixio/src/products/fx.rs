//! FX forwards, swaps, options and volatility conventions.

use super::wrap;
use crate::vocab::Named;
use crate::{PyInstrument, currency, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::{FxForward, FxOption, FxOptionDiagnostics, FxSwap, Strike};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// The settlement index of a non-deliverable forward or option as Python
/// spells it: an FX key as a string, an `Index` value, which settles under the
/// name its fixings are published under, or a `(reference_key,
/// settlement_key)` tuple for a cross of two keys through USD.
#[derive(FromPyObject)]
pub(crate) enum PySettlementIndex {
    Name(String),
    Index(crate::indices::PyIndex),
    Cross((String, String)),
}

impl PySettlementIndex {
    /// The fixing source the instrument reads its settlement rate from.
    fn source(self) -> PyResult<helixrs::instruments::fx::FixingSource> {
        use helixrs::instruments::fx::FixingSource;
        Ok(match self {
            PySettlementIndex::Name(name) => FixingSource::Single(name),
            PySettlementIndex::Index(index) => FixingSource::Single(index.fixing_name()),
            PySettlementIndex::Cross((reference, settlement)) => {
                FixingSource::cross(reference.as_str(), settlement.as_str()).map_err(|e| {
                    PyValueError::new_err(format!("({reference}, {settlement}): {e}"))
                })?
            }
        })
    }
}

/// A cash settlement's three terms, all or none.
fn cash_terms(
    settlement_index: Option<PySettlementIndex>,
    fixing_date: Option<Date>,
    settlement_currency: Option<&str>,
) -> PyResult<
    Option<(
        helixrs::instruments::fx::FixingSource,
        Date,
        helixrs::Currency,
    )>,
> {
    match (settlement_index, fixing_date, settlement_currency) {
        (None, None, None) => Ok(None),
        (Some(index), Some(fixing), Some(settle)) => {
            Ok(Some((index.source()?, fixing, currency(settle)?)))
        }
        _ => Err(PyValueError::new_err(
            "cash settlement needs settlement_index, fixing_date and settlement_currency together",
        )),
    }
}

impl From<&str> for PySettlementIndex {
    fn from(name: &str) -> Self {
        PySettlementIndex::Name(name.to_owned())
    }
}

/// An FX forward buying `base_amount` of `base` against `quote` at
/// `contract_rate` on `value_date`; cash-settled — a non-deliverable
/// forward — when a settlement index (an FX key or an `Index`), a fixing
/// date and a settlement currency are all given.
#[pyfunction]
#[pyo3(signature = (base, quote, *, base_amount, contract_rate=None, value_date, settlement_index=None, fixing_date=None, settlement_currency=None, quote_amount=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fx_forward(
    base: &str,
    quote: &str,
    base_amount: f64,
    contract_rate: Option<f64>,
    #[pyo3(from_py_with = crate::dates_arg::date)] value_date: Date,
    settlement_index: Option<PySettlementIndex>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] fixing_date: Option<Date>,
    settlement_currency: Option<&str>,
    quote_amount: Option<f64>,
) -> PyResult<PyInstrument> {
    // A forward may be stated as its two amounts; the rate is their ratio.
    let contract_rate = match (contract_rate, quote_amount) {
        (Some(rate), None) => rate,
        (None, Some(_)) if base_amount == 0.0 => {
            return Err(PyValueError::new_err(
                "fx_forward: a zero base_amount states no rate for quote_amount to divide",
            ));
        }
        (None, Some(amount)) => amount.abs() / base_amount.abs(),
        _ => {
            return Err(PyValueError::new_err(
                "fx_forward takes contract_rate or quote_amount, exactly one",
            ));
        }
    };
    let forward = FxForward::new(
        currency(base)?,
        currency(quote)?,
        base_amount,
        contract_rate,
        value_date,
    );
    let forward = match cash_terms(settlement_index, fixing_date, settlement_currency)? {
        None => forward,
        Some((index, fixing, settle)) => forward
            .cash_settled(index, fixing, settle)
            .map_err(value_err)?,
    };
    Ok(wrap(AnyInstrument::FxForward(forward)))
}

pub(crate) fn forward_of(instrument: &PyInstrument, leg: &str) -> PyResult<FxForward> {
    match &*instrument.inner {
        AnyInstrument::FxForward(forward) => Ok(forward.clone()),
        other => Err(PyValueError::new_err(format!(
            "the {leg} leg is a {}, not an FX forward",
            other.product_name()
        ))),
    }
}

/// An FX swap: a near forward and an opposite far forward on one pair.
#[pyfunction]
pub(crate) fn fx_swap(near: &PyInstrument, far: &PyInstrument) -> PyResult<PyInstrument> {
    let swap =
        FxSwap::new(forward_of(near, "near")?, forward_of(far, "far")?).map_err(value_err)?;
    Ok(wrap(AnyInstrument::FxSwap(swap)))
}

/// A vanilla FX option on `base_amount` of `base`, struck at an absolute
/// `strike`, at the option's own unsigned `delta` under the surface's
/// convention, resolved against the smile, or as the `quote_amount` exchanged
/// for `base_amount` — exactly one of the three;
/// cash-settled — a non-deliverable option — when a settlement index (an FX
/// key, an `Index` or a cross tuple), a fixing date and a settlement currency
/// are all given. `exercise="american"` values it exercisable on any day to
/// expiry, by Barone-Adesi–Whaley on today's spot and the forward.
/// `collateral` books it under one collateral currency: a leg in that
/// currency on its own curve, the other on its currency's curve under that
/// collateral — a EUR/USD option under `"USD"` reads `EUR-CSA-USD`, whose
/// forward is the market's outright. Omitted, each leg reads its own
/// currency's curve.
#[pyfunction]
#[pyo3(signature = (base, quote, *, base_amount, kind, expiry, value_date, strike=None, delta=None, settlement_index=None, fixing_date=None, settlement_currency=None, quote_amount=None, exercise=Named::parsed("european"), collateral=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fx_option(
    base: &str,
    quote: &str,
    base_amount: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] value_date: Date,
    strike: Option<f64>,
    delta: Option<f64>,
    settlement_index: Option<PySettlementIndex>,
    #[pyo3(from_py_with = crate::dates_arg::optional_date)] fixing_date: Option<Date>,
    settlement_currency: Option<&str>,
    quote_amount: Option<f64>,
    exercise: Named<helixrs::ExerciseStyle>,
    collateral: Option<&str>,
) -> PyResult<PyInstrument> {
    let strike = match (strike, delta, quote_amount) {
        (Some(k), None, None) => Strike::Absolute(k),
        (None, Some(d), None) => Strike::AtDelta(d),
        (None, None, Some(_)) if base_amount == 0.0 => {
            return Err(PyValueError::new_err(
                "fx_option: a zero base_amount states no strike for quote_amount to divide",
            ));
        }
        (None, None, Some(amount)) => Strike::Absolute(amount / base_amount),
        _ => {
            return Err(PyValueError::new_err(
                "an option is struck at exactly one of strike, delta or quote_amount",
            ));
        }
    };
    let option = FxOption::new(
        currency(base)?,
        currency(quote)?,
        base_amount,
        kind.value(),
        expiry,
        value_date,
        strike,
    );
    let option = option
        .with_exercise(exercise.value())
        .map_err(crate::value_err)?;
    let option = match cash_terms(settlement_index, fixing_date, settlement_currency)? {
        None => option,
        Some((index, fixing, settle)) => option
            .cash_settled(index, fixing, settle)
            .map_err(value_err)?,
    };
    let option = match collateral {
        None => option,
        Some(code) => {
            let posted = crate::collateral(code)?;
            let under = |ccy: helixrs::Currency| {
                if ccy == posted {
                    helixrs::CollateralSpec::Currency(ccy)
                } else {
                    helixrs::CollateralSpec::under_csa(ccy, posted)
                }
            };
            let (base, quote) = (option.base, option.quote);
            option.with_collateral(under(base), under(quote))
        }
    };
    Ok(wrap(AnyInstrument::FxOption(option)))
}

/// What an FX option resolved to when it was priced: the forward, the
/// absolute strike, the surface vol at it, the signed delta, the expiry.
#[pyclass(
    name = "FxOptionDiagnostics",
    frozen,
    module = "helixio.fx",
    from_py_object
)]
#[derive(Clone)]
pub struct PyFxOptionDiagnostics {
    pub(super) inner: FxOptionDiagnostics,
}

#[pymethods]
impl PyFxOptionDiagnostics {
    fn __repr__(&self) -> String {
        format!(
            "FxOptionDiagnostics(forward={:.6}, strike={:.6}, vol={:.6}, delta={:.6}, expiry_years={:.6})",
            self.forward(),
            self.strike(),
            self.vol(),
            self.delta(),
            self.expiry_years()
        )
    }

    /// The covered-interest-parity forward to delivery, quote per one base.
    #[getter]
    pub(crate) fn forward(&self) -> f64 {
        self.inner.forward
    }

    /// The absolute strike the option priced at.
    #[getter]
    pub(crate) fn strike(&self) -> f64 {
        self.inner.strike
    }

    /// The vol read off the surface at that strike.
    #[getter]
    pub(crate) fn vol(&self) -> f64 {
        self.inner.vol
    }

    /// The signed delta at that strike under the surface's convention.
    #[getter]
    pub(crate) fn delta(&self) -> f64 {
        self.inner.delta
    }

    /// Time to expiry in the surface's measure, years.
    #[getter]
    pub(crate) fn expiry_years(&self) -> f64 {
        self.inner.expiry_years
    }
}

/// The Garman–Kohlhagen delta of a `kind` option at `strike`, under
/// `delta_convention` — the core's `delta`, named for its market here.
#[pyfunction]
pub(crate) fn fx_delta(
    forward: f64,
    strike: f64,
    vol: f64,
    expiry_years: f64,
    df_base: f64,
    delta_convention: Named<helixrs::DeltaConvention>,
    kind: Named<helixrs::models::analytic::OptionKind>,
) -> f64 {
    helixrs::delta(
        forward,
        strike,
        vol,
        expiry_years,
        df_base,
        delta_convention.value(),
        kind.value(),
    )
}

/// The strike whose signed delta is `target` under `delta_convention` — calls
/// positive, puts negative.
#[pyfunction]
pub(crate) fn strike_from_delta(
    target: f64,
    forward: f64,
    vol: f64,
    expiry_years: f64,
    df_base: f64,
    delta_convention: Named<helixrs::DeltaConvention>,
) -> PyResult<f64> {
    helixrs::strike_from_delta(
        target,
        forward,
        vol,
        expiry_years,
        df_base,
        delta_convention.value(),
    )
    .map_err(value_err)
}

/// The delta-neutral at-the-money strike under `delta_convention`.
#[pyfunction]
pub(crate) fn atm_delta_neutral_strike(
    forward: f64,
    vol: f64,
    expiry_years: f64,
    delta_convention: Named<helixrs::DeltaConvention>,
) -> f64 {
    helixrs::atm_delta_neutral_strike(forward, vol, expiry_years, delta_convention.value())
}

/// Cash digital paying one quote unit per unit of notional strictly in the money at expiry.
#[pyfunction]
#[pyo3(signature=(base,quote,*,base_amount,kind,expiry,strike))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fx_digital(
    base: &str,
    quote: &str,
    base_amount: f64,
    kind: Named<helixrs::OptionKind>,
    #[pyo3(from_py_with=crate::dates_arg::date)] expiry: Date,
    strike: f64,
) -> PyResult<PyInstrument> {
    let trade = helixrs::FxExotic::new(
        currency(base)?,
        currency(quote)?,
        base_amount,
        kind.value(),
        expiry,
        strike,
        helixrs::FxPayoff::Digital,
    )
    .map_err(crate::err)?;
    Ok(wrap(AnyInstrument::FxExotic(Box::new(trade))))
}

/// European option on continuously sampled geometric mean FX from valuation to expiry at flat equivalent carry and volatility.
#[pyfunction]
#[pyo3(signature=(base,quote,*,base_amount,kind,expiry,strike))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fx_geometric_asian(
    base: &str,
    quote: &str,
    base_amount: f64,
    kind: Named<helixrs::OptionKind>,
    #[pyo3(from_py_with=crate::dates_arg::date)] expiry: Date,
    strike: f64,
) -> PyResult<PyInstrument> {
    let trade = helixrs::FxExotic::new(
        currency(base)?,
        currency(quote)?,
        base_amount,
        kind.value(),
        expiry,
        strike,
        helixrs::FxPayoff::GeometricAsian,
    )
    .map_err(crate::err)?;
    Ok(wrap(AnyInstrument::FxExotic(Box::new(trade))))
}

/// European FX option paid in a third currency at fixed conversion units per quote. Supply annual cross volatility and correlation with settlement per quote.
#[pyfunction]
#[pyo3(signature=(base,quote,*,base_amount,kind,expiry,strike, settlement, conversion, cross_vol, correlation))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fx_quanto(
    base: &str,
    quote: &str,
    base_amount: f64,
    kind: Named<helixrs::OptionKind>,
    #[pyo3(from_py_with=crate::dates_arg::date)] expiry: Date,
    strike: f64,
    settlement: &str,
    conversion: f64,
    cross_vol: f64,
    correlation: f64,
) -> PyResult<PyInstrument> {
    let trade = helixrs::FxExotic::new(
        currency(base)?,
        currency(quote)?,
        base_amount,
        kind.value(),
        expiry,
        strike,
        helixrs::FxPayoff::Quanto {
            settlement: currency(settlement)?,
            conversion,
            cross_vol,
            correlation,
        },
    )
    .map_err(crate::err)?;
    Ok(wrap(AnyInstrument::FxExotic(Box::new(trade))))
}
