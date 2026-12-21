//! Rate instruments, options, volatility stripping and swap analytics.

use super::{arm, on_view, wrap};
use crate::vocab::Named;
use crate::{PyInstrument, PyMarket, currency, err, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::statics::indices::{AnyIndex, registry as indices};
use helixrs::{
    BermudanSwaption, CrossCurrencySwap, EuropeanSwaption, ForwardRateAgreement, RateFuture,
    SwaptionEngine, SwaptionUnderlying, TenorBasisSwap, ZeroCouponSwap,
};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// Refuses a contract whose end is not after its start, naming both dates.
///
/// All four forms with explicit dates check their order. Derived forms
/// advance a positive tenor, so their end date follows their start date.
///
/// The core constructors stay infallible, on the precedent
/// `with_projection`/`with_projection_checked` states: a Rust caller has the
/// dates and the type system in front of it, and a refusal travels through the
/// form a typed-in date arrives at.
pub(super) fn ordered(start_name: &str, start: Date, end_name: &str, end: Date) -> PyResult<()> {
    if end > start {
        return Ok(());
    }
    Err(value_err(format!(
        "{end_name} {end} is not after {start_name} {start}; a stated contract \
         runs forwards"
    )))
}

/// The stated-FRA body both entry points forward to.
pub(super) fn fra_between(
    t: &helixrs::statics::templates::FraTemplate,
    accrual_start: Date,
    accrual_end: Date,
    fixing_date: Date,
    notional: f64,
    struck_rate: f64,
    receiver: bool,
) -> PyResult<PyInstrument> {
    ordered("accrual_start", accrual_start, "accrual_end", accrual_end)?;
    let mut fra = ForwardRateAgreement::new(helixrs::ForwardRateAgreementTerms {
        index: t.index.code(),
        currency: currency(&t.index.currency)?,
        accrual_start,
        accrual_end,
        fixing_date,
        day_count: t.day_count(),
        notional,
        struck_rate,
    });
    if receiver {
        fra = fra.with_side(helixrs::Side::Receiver);
    }
    Ok(wrap(AnyInstrument::Fra(fra)))
}

/// The stated-future body both entry points forward to.
pub(super) fn future_between(
    t: &helixrs::statics::templates::FutureTemplate,
    accrual_start: Date,
    accrual_end: Date,
    contracts: f64,
    traded_price: f64,
    short: bool,
    convexity_adjustment: Option<f64>,
) -> PyResult<PyInstrument> {
    ordered("accrual_start", accrual_start, "accrual_end", accrual_end)?;
    currency(&t.currency)?;
    let mut future = RateFuture::between(t, accrual_start, accrual_end, contracts, traded_price);
    if short {
        future = future.with_position(helixrs::Position::Short);
    }
    if let Some(adjustment) = convexity_adjustment {
        future = future.with_convexity_adjustment(adjustment);
    }
    Ok(wrap(AnyInstrument::RateFuture(future)))
}

/// The stated-ZCS body both entry points forward to.
pub(super) fn zcs_between(
    t: &helixrs::statics::templates::ZcsTemplate,
    effective: Date,
    maturity: Date,
    notional: f64,
    fixed_rate: f64,
    receiver: bool,
) -> PyResult<PyInstrument> {
    ordered("effective", effective, "maturity", maturity)?;
    let mut zcs = ZeroCouponSwap::between(t, effective, maturity, notional, fixed_rate);
    if receiver {
        zcs = zcs.with_side(helixrs::Side::Receiver);
    }
    Ok(wrap(AnyInstrument::Zcs(Box::new(zcs))))
}

/// The FRA body both the code-keyed function and `Template.forward_rate_agreement`
/// forward to, so the two paths cannot compute different numbers.
#[allow(
    clippy::unnecessary_wraps,
    reason = "its caller returns it beside arms that can refuse"
)]
pub(super) fn fra_on(
    t: &helixrs::statics::templates::FraTemplate,
    valuation: Date,
    forward_start: Option<crate::Tenor>,
    notional: f64,
    struck_rate: f64,
    receiver: bool,
) -> PyResult<PyInstrument> {
    let start = forward_start.map(|t| t.0);
    let mut fra = ForwardRateAgreement::from_template(t, valuation, start, notional, struck_rate);
    if receiver {
        fra = fra.with_side(helixrs::Side::Receiver);
    }
    Ok(wrap(AnyInstrument::Fra(fra)))
}

/// The listed-contract body both paths forward to.
pub(super) fn contract_on(
    t: &helixrs::statics::templates::FutureTemplate,
    year: i32,
    month: u32,
    contracts: f64,
    traded_price: f64,
    short: bool,
    convexity_adjustment: Option<f64>,
) -> PyResult<PyInstrument> {
    let mut future =
        RateFuture::for_contract(t, year, month, contracts, traded_price).map_err(err)?;
    if short {
        future = future.with_position(helixrs::Position::Short);
    }
    if let Some(adjustment) = convexity_adjustment {
        future = future.with_convexity_adjustment(adjustment);
    }
    Ok(wrap(AnyInstrument::RateFuture(future)))
}

/// The rate-future body both paths forward to.
pub(super) fn future_on(
    t: &helixrs::statics::templates::FutureTemplate,
    valuation: Date,
    contracts: f64,
    traded_price: f64,
    short: bool,
    convexity_adjustment: Option<f64>,
) -> PyInstrument {
    let mut future = RateFuture::from_template(t, valuation, contracts, traded_price);
    if short {
        future = future.with_position(helixrs::Position::Short);
    }
    if let Some(adjustment) = convexity_adjustment {
        future = future.with_convexity_adjustment(adjustment);
    }
    wrap(AnyInstrument::RateFuture(future))
}

/// The zero-coupon-swap body both paths forward to.
#[allow(
    clippy::unnecessary_wraps,
    reason = "its caller returns it beside arms that can refuse"
)]
pub(super) fn zcs_on(
    t: &helixrs::statics::templates::ZcsTemplate,
    valuation: Date,
    tenor: crate::Tenor,
    notional: f64,
    fixed_rate: f64,
    receiver: bool,
) -> PyResult<PyInstrument> {
    let mut zcs = ZeroCouponSwap::from_template(t, valuation, tenor.0, notional, fixed_rate);
    if receiver {
        zcs = zcs.with_side(helixrs::Side::Receiver);
    }
    Ok(wrap(AnyInstrument::Zcs(Box::new(zcs))))
}

/// A fixed-versus-floating swap from two legs — an amortising, stepped or
/// otherwise nonstandard swap built coupon by coupon, booked as one trade.
///
/// The currency and index are read off the coupons; the collateral is the two
/// legs' shared discount key. Legs on two keys are refused here, and every
/// other pair that is not a swap is refused by the core, naming why.
#[pyfunction]
pub(crate) fn swap_from_legs(
    fixed: &crate::legs::PyLeg,
    floating: &crate::legs::PyLeg,
) -> PyResult<PyInstrument> {
    let (fixed, fixed_key) = fixed.parts();
    let (floating, floating_key) = floating.parts();
    if fixed_key != floating_key {
        return Err(PyValueError::new_err(format!(
            "the legs are discounted on {fixed_key} and {floating_key}; a swap is collateralised once"
        )));
    }
    helixrs::swap_from_legs(fixed.clone(), floating.clone(), fixed_key.clone())
        .map(wrap)
        .map_err(err)
}

/// The tenor-basis body both paths forward to.
pub(super) fn basis_on(
    t: &helixrs::statics::templates::TenorBasisTemplate,
    effective: Date,
    termination: Date,
    notional: f64,
    spread: f64,
) -> PyResult<PyInstrument> {
    ordered("effective", effective, "termination", termination)?;
    let swap =
        TenorBasisSwap::from_template(t, effective, termination, notional, spread).map_err(err)?;
    Ok(wrap(AnyInstrument::TenorBasis(Box::new(swap))))
}

/// The quote a template's quoted leg takes: `spread=` where it floats,
/// `fixed_rate=` where it is fixed; the other is refused by name, as is
/// giving neither.
pub(super) fn xccy_quote(
    t: &helixrs::statics::templates::xccy::XccySwapTemplate,
    spread: Option<f64>,
    fixed_rate: Option<f64>,
) -> PyResult<f64> {
    use helixrs::statics::templates::xccy::XccyLegKind;
    let quoted = t.leg(t.quoted_spread_leg);
    let fixed = matches!(quoted.kind, XccyLegKind::Fixed);
    match (fixed, spread, fixed_rate) {
        (false, Some(s), None) => Ok(s),
        (true, None, Some(k)) => Ok(k),
        (false, _, Some(_)) => Err(value_err(format!(
            "{}: the quoted {} leg floats and takes spread=, not fixed_rate=",
            t.name, quoted.currency
        ))),
        (true, Some(_), _) => Err(value_err(format!(
            "{}: the quoted {} leg is fixed and takes fixed_rate=, not spread=",
            t.name, quoted.currency
        ))),
        (false, None, None) => Err(value_err(format!(
            "{}: the quoted {} leg floats; give spread=",
            t.name, quoted.currency
        ))),
        (true, None, None) => Err(value_err(format!(
            "{}: the quoted {} leg is fixed; give fixed_rate=",
            t.name, quoted.currency
        ))),
    }
}

/// The cross-currency body both paths forward to.
pub(super) fn xccy_on(
    t: &helixrs::statics::templates::xccy::XccySwapTemplate,
    effective: Date,
    termination: Date,
    notional: f64,
    fx_rate: f64,
    quote: f64,
    pays_quoted_leg: bool,
) -> PyResult<PyInstrument> {
    let mut swap =
        CrossCurrencySwap::from_template(t, effective, termination, notional, fx_rate, quote)
            .map_err(value_err)?;
    if pays_quoted_leg {
        swap = swap.reversed();
    }
    Ok(wrap(AnyInstrument::CrossCurrency(Box::new(swap))))
}

/// The swap a swaption confers, from the handle the package built it as.
fn swaption_underlying(instrument: &PyInstrument) -> PyResult<SwaptionUnderlying> {
    match &*instrument.inner {
        AnyInstrument::Vanilla(s) if s.fixed.price_index().is_some() => Err(PyValueError::new_err(
            "a periodic CPI swap cannot underlie a rate swaption",
        )),
        AnyInstrument::Vanilla(s) => Ok(SwaptionUnderlying::Vanilla(s.clone())),
        AnyInstrument::Ois(s) => Ok(SwaptionUnderlying::Ois(s.clone())),
        other => Err(PyValueError::new_err(format!(
            "a swaption's underlying is a vanilla or overnight swap, not a {}",
            other.product_name()
        ))),
    }
}

/// A European swaption on `underlying`, exercised into it at `expiry`.
#[pyfunction]
#[pyo3(signature = (underlying, expiry, *, strike, side, engine=Named::parsed("surface"), settlement=Named::parsed("physical")))]
pub(crate) fn european_swaption(
    underlying: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
    strike: f64,
    side: Named<helixrs::Side>,
    engine: Named<helixrs::SwaptionEngine>,
    settlement: Named<helixrs::SwaptionSettlement>,
) -> PyResult<PyInstrument> {
    let swaption = EuropeanSwaption::new(
        swaption_underlying(underlying)?,
        expiry,
        strike,
        side.value(),
    )
    .map_err(value_err)?;
    let swaption = match engine.value() {
        SwaptionEngine::Surface => swaption,
        SwaptionEngine::HullWhite => swaption.with_engine(SwaptionEngine::HullWhite),
    };
    let settlement = settlement.value();
    Ok(wrap(AnyInstrument::EuropeanSwaption(Box::new(
        swaption.with_settlement(settlement),
    ))))
}

/// A Bermudan swaption on `underlying`, exercisable on each of
/// `exercise_dates` — priced on the Hull–White lattice, so its market needs
/// the model pinned.
#[pyfunction]
#[pyo3(signature = (underlying, exercise_dates, *, strike, side))]
pub(crate) fn bermudan_swaption(
    underlying: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::dates)] exercise_dates: Vec<Date>,
    strike: f64,
    side: Named<helixrs::Side>,
) -> PyResult<PyInstrument> {
    let swaption = BermudanSwaption::new(
        swaption_underlying(underlying)?,
        exercise_dates,
        strike,
        side.value(),
    )
    .map_err(value_err)?;
    Ok(wrap(AnyInstrument::BermudanSwaption(Box::new(swaption))))
}

/// `swap` — a vanilla or overnight swap — cancellable on `exercise_dates` by
/// `callable_by`: `"holder"` (a right bought) or `"counterparty"` (a right
/// sold). Valued as the swap plus a Bermudan struck at its fixed rate on the
/// Hull-White lattice, so its market needs the
/// model pinned.
#[pyfunction]
#[pyo3(signature = (swap, exercise_dates, *, callable_by = Named::parsed("holder")))]
pub(crate) fn callable_swap(
    swap: &PyInstrument,
    #[pyo3(from_py_with = crate::dates_arg::dates)] exercise_dates: Vec<Date>,
    callable_by: Named<helixrs::instruments::swaptions::CallableBy>,
) -> PyResult<PyInstrument> {
    let callable = helixrs::instruments::swaptions::CallableSwap::new(
        swaption_underlying(swap)?,
        exercise_dates,
        callable_by.value(),
    )
    .map_err(value_err)?;
    Ok(wrap(AnyInstrument::CallableSwap(Box::new(callable))))
}

/// A registered term index, or the refusal naming what was asked for.
fn term_index(index: &str, what: &str) -> PyResult<helixrs::IborIndex> {
    match indices::lookup(index) {
        Some(AnyIndex::Ibor(ibor)) => Ok(ibor),
        Some(_) => Err(PyValueError::new_err(format!(
            "{index} is not a term index; {what} resets on one"
        ))),
        None => {
            let known: Vec<&str> = indices::index_codes()
                .into_iter()
                .map(|(_, _, code)| code)
                .collect();
            Err(PyValueError::new_err(format!(
                "{index} is not a registered index; known: {}",
                known.join(", ")
            )))
        }
    }
}

/// Caplet vols stripped from term cap quotes on a registered term `index`:
/// `quotes` are `(termination, vol)` pairs ascending in termination, each the
/// flat vol the cap from `effective` to that date is quoted at; `strike` is
/// the caps' common strike, or each cap's own at-the-money rate when omitted.
/// The surface returned reprices every quoted cap exactly, pinned with
/// `with_cap_vols`.
#[pyfunction]
#[pyo3(name = "caplet_vols")]
#[pyo3(signature = (index, effective, quotes, *, market, vol_convention = Named::parsed("normal"), strike = None, first_caplet_excluded = true, scheme = Named::parsed("constant"), tolerance = None, frequency = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn strip_caplet_vols(
    py: Python<'_>,
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::dated_values)] quotes: Vec<(Date, f64)>,
    market: &PyMarket,
    vol_convention: Named<helixrs::VolConvention>,
    strike: Option<f64>,
    first_caplet_excluded: bool,
    scheme: Named<helixrs::StripScheme>,
    tolerance: Option<&crate::PyTolerance>,
    frequency: Option<Named<helixrs::Period>>,
) -> PyResult<crate::stores::PyRateVolSurface> {
    let convention = vol_convention.value();
    let scheme = scheme.value();
    let quotes: Vec<helixrs::CapQuote> = quotes
        .into_iter()
        .map(|(termination, vol)| helixrs::CapQuote { termination, vol })
        .collect();
    let tolerance = tolerance.map_or_else(helixrs::Tolerance::default, |t| t.inner);
    let core = &market.inner;
    let surface = match indices::lookup(index) {
        Some(AnyIndex::Ibor(ibor)) => {
            if frequency.is_some() {
                return Err(PyValueError::new_err(format!(
                    "{index} is a term index; its caps come from its own tenor, so it takes no frequency"
                )));
            }
            py.detach(|| {
                helixrs::strip_caplet_vols(
                    &ibor,
                    effective,
                    &quotes,
                    strike,
                    first_caplet_excluded,
                    scheme,
                    convention,
                    core,
                    tolerance,
                )
            })
            .map_err(err)?
        }
        Some(AnyIndex::Overnight(on)) => {
            let Some(frequency) = frequency else {
                return Err(PyValueError::new_err(format!(
                    "{index} is an overnight index; stripping its caps needs a coupon frequency"
                )));
            };
            let frequency = frequency.value();
            py.detach(|| {
                helixrs::strip_overnight_caplet_vols(
                    &on, effective, frequency, &quotes, strike, scheme, convention, core, tolerance,
                )
            })
            .map_err(err)?
        }
        Some(_) => {
            return Err(PyValueError::new_err(format!(
                "{index} is not a rate index; a cap resets on one"
            )));
        }
        None => {
            let known: Vec<&str> = indices::index_codes()
                .into_iter()
                .map(|(_, _, code)| code)
                .collect();
            return Err(PyValueError::new_err(format!(
                "{index} is not a registered index; known: {}",
                known.join(", ")
            )));
        }
    };
    Ok(crate::stores::PyRateVolSurface { inner: surface })
}

/// Caplet vols from a quoted cap matrix: one surface carrying a smile, in
/// which each strike column is the caplet ladder stripped at that strike.
///
/// `terminations` are ascending, `strikes` ascending absolute rates, and
/// `vols` carries one row of flat term vols per termination with one entry
/// per strike — the grid a cap market quotes. Every quoted cap reprices off
/// the surface returned, pinned with `with_cap_vols`.
#[pyfunction]
#[pyo3(name = "caplet_smile")]
#[pyo3(signature = (index, effective, terminations, strikes, vols, *, market, vol_convention = Named::parsed("normal"), first_caplet_excluded = true, scheme = Named::parsed("constant"), tolerance = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn strip_caplet_smile(
    py: Python<'_>,
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::dates)] terminations: Vec<Date>,
    strikes: Vec<f64>,
    vols: Vec<Vec<f64>>,
    market: &PyMarket,
    vol_convention: Named<helixrs::VolConvention>,
    first_caplet_excluded: bool,
    scheme: Named<helixrs::StripScheme>,
    tolerance: Option<&crate::PyTolerance>,
) -> PyResult<crate::stores::PyRateVolSurface> {
    let ibor = term_index(index, "a cap")?;
    let convention = vol_convention.value();
    let scheme = scheme.value();
    let tolerance = tolerance.map_or_else(helixrs::Tolerance::default, |t| t.inner);
    let core = &market.inner;
    let surface = py
        .detach(|| {
            helixrs::strip_caplet_smile(
                &ibor,
                effective,
                &terminations,
                &strikes,
                &vols,
                first_caplet_excluded,
                scheme,
                convention,
                core,
                tolerance,
            )
        })
        .map_err(err)?;
    Ok(crate::stores::PyRateVolSurface { inner: surface })
}

/// A cap or floor on a registered `index`: a strip of options on the index's
/// own coupons from `effective` to `termination`, on `notional`, struck at
/// `strike`; `kind` is `cap` or `floor`.
///
/// A term index generates the strip on its own tenor and each caplet fixes at
/// its period's start. An **overnight** index needs `frequency` — the coupon
/// frequency, such as `"3M"` — and each coupon compounds the index's daily
/// prints, so its caplet is not known until its period ends.
///
/// `first_caplet_excluded` left unstated follows the caplet strippers, so a
/// cap reprices on the surface stripped from its quote: a term index drops
/// the first caplet, whose rate is fixed at trade, and an overnight index
/// keeps it. `True` or `False` states it either way.
#[pyfunction]
#[pyo3(signature = (index, effective, termination, *, notional, strike, kind=Named::parsed("cap"), first_caplet_excluded=None, frequency=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn interest_rate_cap_floor(
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
    notional: f64,
    strike: f64,
    kind: Named<helixrs::CapFloorKind>,
    first_caplet_excluded: Option<bool>,
    frequency: Option<Named<helixrs::Period>>,
) -> PyResult<PyInstrument> {
    let kind = kind.value();
    // Unstated, the first caplet is treated as the caplet strippers treat
    // it, so a cap and the surface stripped for it agree: dropped on a term
    // index, whose first rate is fixed at trade, and kept on an overnight
    // one, whose first coupon is still compounding.
    let first_caplet_excluded = first_caplet_excluded
        .unwrap_or_else(|| matches!(indices::lookup(index), Some(AnyIndex::Ibor(_))));
    let mut strip = match indices::lookup(index) {
        Some(AnyIndex::Ibor(ibor)) => {
            if frequency.is_some() {
                return Err(PyValueError::new_err(format!(
                    "{index} is a term index; its coupons come from its own tenor, so it takes no frequency"
                )));
            }
            helixrs::InterestRateCapFloor::new(
                &ibor,
                effective,
                termination,
                notional,
                strike,
                kind,
            )
            .map_err(err)?
        }
        Some(AnyIndex::Overnight(on)) => {
            let Some(frequency) = frequency else {
                return Err(PyValueError::new_err(format!(
                    "{index} is an overnight index; a cap on it needs a coupon frequency"
                )));
            };
            helixrs::InterestRateCapFloor::on_overnight(
                &on,
                effective,
                termination,
                frequency.value(),
                notional,
                strike,
                kind,
            )
            .map_err(err)?
        }
        Some(_) => {
            return Err(PyValueError::new_err(format!(
                "{index} is not a rate index; a cap or floor resets on one"
            )));
        }
        None => {
            let known: Vec<&str> = indices::index_codes()
                .into_iter()
                .map(|(_, _, code)| code)
                .collect();
            return Err(PyValueError::new_err(format!(
                "{index} is not a registered index; known: {}",
                known.join(", ")
            )));
        }
    };
    if first_caplet_excluded {
        strip = strip.without_first_caplet().map_err(err)?;
    }
    Ok(wrap(AnyInstrument::InterestRateCapFloor(Box::new(strip))))
}

/// The FRA's settlement amount — the discounted difference between the
/// projected and the struck rate on the notional.
#[pyfunction]
pub(crate) fn fra_settlement(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    let fra = arm(
        instrument,
        "fra_settlement",
        "ForwardRateAgreement",
        |i| match i {
            AnyInstrument::Fra(f) => Some(f),
            _ => None,
        },
    )?;
    on_view(py, instrument, market, |v| helixrs::fra_settlement(fra, v))
}

/// The future's fair price, `100 − rate`, convexity-adjusted as the contract
/// says.
#[pyfunction]
pub(crate) fn futures_price(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    let future = arm(instrument, "futures_price", "RateFuture", |i| match i {
        AnyInstrument::RateFuture(f) => Some(f),
        _ => None,
    })?;
    on_view(py, instrument, market, |v| {
        helixrs::futures_price(future, v)
    })
}

/// The future's convexity adjustment as a rate: its futures rate less the
/// forward rate of the same contract with no adjustment.
#[pyfunction]
pub(crate) fn futures_convexity(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    let future = arm(instrument, "futures_convexity", "RateFuture", |i| match i {
        AnyInstrument::RateFuture(f) => Some(f),
        _ => None,
    })?;
    on_view(py, instrument, market, |v| {
        helixrs::futures_convexity(future, v)
    })
}

/// The forward rate covered interest parity implies for an FX forward.
#[pyfunction]
pub(crate) fn fair_forward_rate(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
) -> PyResult<f64> {
    let forward = arm(instrument, "fair_forward_rate", "FxForward", |i| match i {
        AnyInstrument::FxForward(f) => Some(f),
        _ => None,
    })?;
    on_view(py, instrument, market, |v| {
        helixrs::fair_forward_rate(forward, v)
    })
}

/// The CMS rate on the swap index `template` at `tenor`, fixing on `fixing_date`
/// and paid on `payment_date`: the index swap's forward and the rate convexity-
/// adjusted by the linear terminal swap rate model at `mean_reversion`, as
/// `(forward, rate)`.
#[pyfunction]
#[pyo3(signature = (template, tenor, fixing_date, payment_date, *, market, mean_reversion = 0.01))]
pub(crate) fn cms_rate(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    #[pyo3(from_py_with = crate::dates_arg::date)] fixing_date: jiff::civil::Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: jiff::civil::Date,
    market: &PyMarket,
    mean_reversion: f64,
) -> PyResult<(f64, f64)> {
    let tenor = tenor.0;
    let index = helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(crate::err)?;
    let projection = index.projection();
    let core = &market.inner;
    let lifted = core.lift::<f64>();
    let view = core.view(&lifted).map_err(crate::err)?;
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .map_err(crate::err)?;
    let got = helixrs::market::cms::cms_rate(
        &index,
        fixing_date,
        payment_date,
        mean_reversion,
        &resolved,
    )
    .map_err(crate::err)?;
    Ok((got.forward, got.rate))
}

/// The payoff a CMS coupon carries, from the keywords a Python caller spells
/// it with: a collar (`cap`, `floor`) or a digital (`call`, `put` as
/// `Leg.with_digital` takes them, `naked`, `gap`), or none. A coupon carries
/// one payoff, so both at once is refused.
fn cms_payoff(
    cap: Option<f64>,
    floor: Option<f64>,
    call: Option<(f64, Option<f64>, bool)>,
    put: Option<(f64, Option<f64>, bool)>,
    naked: bool,
    gap: f64,
) -> PyResult<Option<helixrs::cashflows::coupons::RatePayoff>> {
    use helixrs::cashflows::coupons::RatePayoff;
    let collar = cap.is_some() || floor.is_some();
    let digital = call.is_some() || put.is_some();
    if collar && digital {
        return Err(PyValueError::new_err(
            "a CMS coupon carries a collar or a digital, not both",
        ));
    }
    if collar {
        let collar = helixrs::Collar::new(cap, floor).map_err(value_err)?;
        return Ok(Some(RatePayoff::Collar(collar)));
    }
    if digital {
        let side = |(strike, payoff, long): (f64, Option<f64>, bool)| helixrs::DigitalStrike {
            strike,
            payoff,
            long,
        };
        let digital =
            helixrs::Digital::new(call.map(side), put.map(side), naked, gap).map_err(value_err)?;
        return Ok(Some(RatePayoff::Digital(digital)));
    }
    Ok(None)
}

/// What one CMS coupon on the swap index `template` at `tenor`, fixing on
/// `fixing_date` and paid on `payment_date`, pays as a rate: `gearing·CMS + spread`,
/// with a collar (`cap`, `floor`) or a digital (`call`, `put`, `naked`,
/// `gap`, spelled as `Leg.with_digital` spells them) on it, each option
/// replicated off the swaption smile under linear TSR at `mean_reversion`.
#[pyfunction]
#[pyo3(signature = (template, tenor, fixing_date, payment_date, *, market, mean_reversion = 0.01, gearing = 1.0, spread = 0.0, cap = None, floor = None, call = None, put = None, naked = false, gap = helixrs::Digital::DEFAULT_GAP))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_coupon_rate(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    #[pyo3(from_py_with = crate::dates_arg::date)] fixing_date: jiff::civil::Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: jiff::civil::Date,
    market: &PyMarket,
    mean_reversion: f64,
    gearing: f64,
    spread: f64,
    cap: Option<f64>,
    floor: Option<f64>,
    call: Option<(f64, Option<f64>, bool)>,
    put: Option<(f64, Option<f64>, bool)>,
    naked: bool,
    gap: f64,
) -> PyResult<f64> {
    let payoff = cms_payoff(cap, floor, call, put, naked, gap)?;
    let tenor = tenor.0;
    let index = helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(crate::err)?;
    let projection = index.projection();
    let core = &market.inner;
    let lifted = core.lift::<f64>();
    let view = core.view(&lifted).map_err(crate::err)?;
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .map_err(crate::err)?;
    helixrs::market::cms::cms_coupon_rate(
        &index,
        fixing_date,
        payment_date,
        mean_reversion,
        gearing,
        spread,
        payoff.as_ref(),
        &resolved,
    )
    .map_err(crate::err)
}

/// What one CMS spread coupon still to fix pays, as a rate:
/// `gearing·(CMS(tenor) − CMS(minus_tenor)) + spread` on the swap index
/// `template`, the two rates joined by `correlation` — a number, or
/// `"Market"` for the market's mark for the pair — with a collar or a
/// digital on it spelled as `Leg.with_digital` spells one.
#[pyfunction]
#[pyo3(signature = (template, tenor, minus_tenor, fixing_date, payment_date, *, market, correlation, mean_reversion = 0.01, gearing = 1.0, spread = 0.0, cap = None, floor = None, call = None, put = None, naked = false, gap = helixrs::Digital::DEFAULT_GAP))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_spread_coupon_rate(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    minus_tenor: crate::Tenor,
    #[pyo3(from_py_with = crate::dates_arg::date)] fixing_date: jiff::civil::Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: jiff::civil::Date,
    market: &PyMarket,
    correlation: crate::legs::SpreadCorrelationArg,
    mean_reversion: f64,
    gearing: f64,
    spread: f64,
    cap: Option<f64>,
    floor: Option<f64>,
    call: Option<(f64, Option<f64>, bool)>,
    put: Option<(f64, Option<f64>, bool)>,
    naked: bool,
    gap: f64,
) -> PyResult<f64> {
    let payoff = cms_payoff(cap, floor, call, put, naked, gap)?;
    let index = |tenor: crate::Tenor| -> PyResult<helixrs::market::cms::SwapIndex> {
        let tenor = tenor.0;
        helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(crate::err)
    };
    let (first, second) = (index(tenor)?, index(minus_tenor)?);
    let projection = first.projection();
    let (first_code, second_code) = (first.code(), second.code());
    let mut factors = first.risk_factors(&projection);
    if correlation.0 == helixrs::CmsSpreadCorrelation::Market {
        factors = factors.with_cms_spread_correlation(&first_code, &second_code);
    }
    let core = &market.inner;
    let lifted = core.lift::<f64>();
    let view = core.view(&lifted).map_err(crate::err)?;
    let resolved = view.resolve(&factors).map_err(crate::err)?;
    helixrs::market::cms::cms_spread_coupon_rate(
        &first,
        &second,
        fixing_date,
        payment_date,
        mean_reversion,
        correlation.0,
        gearing,
        spread,
        payoff.as_ref(),
        &resolved,
    )
    .map_err(crate::err)
}

/// An option on the spread of two CMS rates on the swap index `template`,
/// `CMS(tenor) − CMS(minus_tenor)`, fixing on `fixing_date` and paid on `payment_date`,
/// as a rate: a call pays `(S₁ − S₂ − strike)⁺`, a put `(strike − S₁ + S₂)⁺`.
/// The two rates are joined by `correlation`, a number or `"Market"`.
#[pyfunction]
#[pyo3(signature = (template, tenor, minus_tenor, fixing_date, payment_date, *, market, correlation, strike, kind, mean_reversion = 0.01))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_spread_option(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    minus_tenor: crate::Tenor,
    #[pyo3(from_py_with = crate::dates_arg::date)] fixing_date: jiff::civil::Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: jiff::civil::Date,
    market: &PyMarket,
    correlation: crate::legs::SpreadCorrelationArg,
    strike: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
    mean_reversion: f64,
) -> PyResult<f64> {
    let index = |tenor: crate::Tenor| -> PyResult<helixrs::market::cms::SwapIndex> {
        let tenor = tenor.0;
        helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(crate::err)
    };
    let (first, second) = (index(tenor)?, index(minus_tenor)?);
    let projection = first.projection();
    let (first_code, second_code) = (first.code(), second.code());
    let mut factors = first.risk_factors(&projection);
    if correlation.0 == helixrs::CmsSpreadCorrelation::Market {
        factors = factors.with_cms_spread_correlation(&first_code, &second_code);
    }
    let core = &market.inner;
    let lifted = core.lift::<f64>();
    let view = core.view(&lifted).map_err(crate::err)?;
    let resolved = view.resolve(&factors).map_err(crate::err)?;
    helixrs::market::cms::cms_spread_option(
        &first,
        &second,
        fixing_date,
        payment_date,
        mean_reversion,
        correlation.0,
        strike,
        kind.value(),
        &resolved,
    )
    .map_err(crate::err)
}

/// A CMS caplet (`kind="Call"`) or floorlet on the swap index `template` at
/// `tenor` and `strike`, fixing on `fixing_date` and paid on `payment_date`, as a rate:
/// replicated off the swaption smile under the linear terminal swap rate model
/// at `mean_reversion`.
#[pyfunction]
#[pyo3(signature = (template, tenor, fixing_date, payment_date, *, market, strike, kind, mean_reversion = 0.01))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_option(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    #[pyo3(from_py_with = crate::dates_arg::date)] fixing_date: jiff::civil::Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] payment_date: jiff::civil::Date,
    market: &PyMarket,
    strike: f64,
    kind: Named<helixrs::models::analytic::OptionKind>,
    mean_reversion: f64,
) -> PyResult<f64> {
    let tenor = tenor.0;
    let index = helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(crate::err)?;
    let projection = index.projection();
    let core = &market.inner;
    let lifted = core.lift::<f64>();
    let view = core.view(&lifted).map_err(crate::err)?;
    let resolved = view
        .resolve(&index.risk_factors(&projection))
        .map_err(crate::err)?;
    helixrs::market::cms::cms_option(
        &index,
        fixing_date,
        payment_date,
        mean_reversion,
        strike,
        kind.value(),
        &resolved,
    )
    .map_err(crate::err)
}

/// A CMS swap: a leg paying the CMS rate of the swap index `template` at
/// `tenor` each period of `schedule` — fixing in advance, geared and spread,
/// accruing on `day_count` — against `other` on the opposite side. The linear
/// TSR convexity adjustment is taken at `mean_reversion`. `cap` and `floor`
/// collar every CMS coupon's rate `gearing·CMS + spread`; `call`, `put`,
/// `naked` and `gap` put a digital on it, spelled as `Leg.with_digital`
/// spells one.
#[pyfunction]
#[pyo3(signature = (template, tenor, schedule, day_count, *, notional, other, gearing=1.0, spread=0.0, mean_reversion=0.01, direction=Named::parsed("receive"), cap=None, floor=None, call=None, put=None, naked=false, gap=helixrs::Digital::DEFAULT_GAP))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn cms_swap(
    template: crate::products::TemplateCode,
    tenor: crate::Tenor,
    schedule: &crate::calendars::PySchedule,
    day_count: crate::calendars::DayCount,
    notional: f64,
    other: &crate::legs::PyLeg,
    gearing: f64,
    spread: f64,
    mean_reversion: f64,
    direction: Named<helixrs::Direction>,
    cap: Option<f64>,
    floor: Option<f64>,
    call: Option<(f64, Option<f64>, bool)>,
    put: Option<(f64, Option<f64>, bool)>,
    naked: bool,
    gap: f64,
) -> PyResult<PyInstrument> {
    let payoff = cms_payoff(cap, floor, call, put, naked, gap)?;
    let tenor = tenor.0;
    let direction = direction.value();
    let index = helixrs::market::cms::SwapIndex::new(&template, tenor).map_err(err)?;
    let (leg, key) = other.parts();
    let swap = helixrs::market::cms::CmsSwap::new(helixrs::CmsSwapTerms {
        index,
        schedule: schedule.core(),
        day_count: day_count.convention(),
        notional,
        gearing,
        spread,
        mean_reversion,
        direction,
        other: leg.clone(),
    })
    .map_err(err)?;
    let swap = match payoff {
        Some(payoff) => swap.with_payoff(payoff).map_err(value_err)?,
        None => swap,
    };
    let own = helixrs::CollateralSpec::Currency(swap.currency());
    if key != &own {
        return Err(PyValueError::new_err(format!(
            "the other leg is discounted on {key} and the CMS swap on {own}; a swap is \
             collateralised once"
        )));
    }
    Ok(wrap(AnyInstrument::CmsSwap(Box::new(swap))))
}

/// The conventions a swap booked between `effective` and `termination` on
/// `template` (a registered overnight swap template code) or on `index` (a
/// registered index code, whose family decides the swap) will carry, as a
/// table of `field` and `value` — read before anything is booked, from the
/// same builder `vanilla_swap` books through. Exactly one of the two is
/// named.
#[pyfunction]
#[pyo3(signature = (effective, termination, *, template = None, index = None))]
pub(crate) fn swap_conventions(
    #[pyo3(from_py_with = crate::dates_arg::date)] effective: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] termination: Date,
    template: Option<crate::products::TemplateCode>,
    index: Option<&str>,
) -> PyResult<crate::records::PyRecords> {
    use helixrs::market::frame::Column;
    let builder = match (template.as_deref(), index) {
        (Some(code), None) => {
            helixrs::swap_builder_on_overnight_template(effective, termination, code)
        }
        (None, Some(code)) => helixrs::swap_builder_on_index(effective, termination, code),
        _ => {
            return Err(value_err(
                "swap_conventions takes exactly one of template= or index=",
            ));
        }
    }
    .map_err(value_err)?;
    let rows = builder.conventions();
    Ok(crate::records::PyRecords::new(vec![
        (
            "field",
            Column::Text(rows.iter().map(|(f, _)| (*f).to_owned()).collect()),
        ),
        (
            "value",
            Column::Text(rows.into_iter().map(|(_, v)| v).collect()),
        ),
    ]))
}

/// Convert a nonstandard swaption into a cancellable scheduled swap.
#[pyfunction]
#[pyo3(signature=(option,*,callable_by=Named::parsed("holder")))]
pub(crate) fn scheduled_callable_swap(
    option: &PyInstrument,
    callable_by: Named<helixrs::CallableBy>,
) -> PyResult<PyInstrument> {
    let trade = arm(
        option,
        "scheduled_callable_swap",
        "BermudanSwaption",
        |i| match i {
            AnyInstrument::BermudanSwaption(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let swap = helixrs::CallableSwap::scheduled(trade, callable_by.value()).map_err(value_err)?;
    Ok(wrap(AnyInstrument::CallableSwap(Box::new(swap))))
}
