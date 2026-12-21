//! Inflation derivatives, indexed bonds and market quoting conventions.

use super::{arm, on_view, wrap};
use crate::vocab::Named;
use crate::{PyInstrument, PyMarket, err, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::{InflationLinkedBond, PricingRiskFactors, YoyInflationSwap, ZeroCouponInflationSwap};
use jiff::civil::Date;
use pyo3::prelude::*;

/// An inflation-linked bond paying `real_coupon` on `face` grown by
/// `index` from `base_index`, observed `lag_months` before each date.
///
/// `payment_calendar` rolls the date each flow is paid and discounted on,
/// under `payment_convention`. It moves neither the accrual nor the index
/// observation, which is read at the accrual end — a coupon paid two days
/// late for a holiday pays the same indexed amount.
///
/// `accrual_calendar` rolls the accrual boundaries themselves under
/// `business_day_convention` — issue, coupon dates and maturity — as
/// `FixedRateBond.with_accrual_adjustment` does; each index observation is
/// read at its rolled accrual end. The default accrues unadjusted.
///
/// `outstanding` amortises the real twin, one fraction of the original face
/// per coupon period as `FixedRateBond.with_amortisation` takes it; each
/// paydown is indexed at its period's ratio and, under `redemption_floor`,
/// floored at par.
#[pyfunction]
#[pyo3(signature = (currency, index, *, base_index, real_coupon, lag_months, frequency, day_count, face, issue, maturity, redemption_floor=None, issuer=None, security_spread=None, payment_calendar=None, payment_convention=Named::parsed("following"), outstanding=None, accrual_calendar=None, business_day_convention=Named::parsed("following"), index_interpolation=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn inflation_linked_bond(
    currency: &str,
    index: &str,
    base_index: f64,
    real_coupon: f64,
    lag_months: u32,
    frequency: Named<helixrs::Frequency>,
    day_count: crate::calendars::DayCount,
    face: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] issue: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    redemption_floor: Option<bool>,
    issuer: Option<&str>,
    security_spread: Option<&str>,
    payment_calendar: Option<&crate::calendars::PyCalendar>,
    payment_convention: Named<helixrs::BusinessDayConvention>,
    outstanding: Option<Vec<f64>>,
    accrual_calendar: Option<&crate::calendars::PyCalendar>,
    business_day_convention: Named<helixrs::BusinessDayConvention>,
    index_interpolation: Option<Named<helixrs::statics::indices::price::IndexInterpolation>>,
) -> PyResult<PyInstrument> {
    let mut linker = InflationLinkedBond::new(
        crate::currency(currency)?,
        index,
        base_index,
        real_coupon,
        lag_months,
        frequency.value(),
        day_count.convention(),
        face,
        issue,
        maturity,
    )
    .map_err(err)?;
    if let Some(floored) = redemption_floor {
        linker = linker.with_redemption_floor(floored);
    }
    if let Some(issuer) = issuer {
        linker = linker.issued_by(crate::credit_id(issuer)?);
    }
    if let Some(key) = security_spread {
        linker = linker.spread_by(key);
    }
    if let Some(calendar) = accrual_calendar {
        linker = linker.with_accrual_adjustment(
            std::sync::Arc::clone(calendar.handle()),
            business_day_convention.value(),
        );
    }
    if let Some(calendar) = payment_calendar {
        linker = linker.with_payment_calendar(
            std::sync::Arc::clone(calendar.handle()),
            payment_convention.value(),
        );
    }
    if let Some(outstanding) = outstanding {
        linker = linker.with_amortisation(outstanding).map_err(err)?;
    }
    if let Some(interpolation) = index_interpolation {
        linker = linker.with_interpolation(interpolation.value());
    }
    Ok(wrap(AnyInstrument::InflationLinkedBond(Box::new(linker))))
}

/// Whether an inflation swap's holder receives the fixed leg: `receives`
/// names the leg, `"inflation"` (the default) or `"fixed"`.
fn receives_fixed(receives: Option<Named<helixrs::InflationReceives>>) -> bool {
    receives.map(Named::value) == Some(helixrs::InflationReceives::Fixed)
}

/// The terms the core refuses at valuation, refused here before the swap is
/// built: a maturity after the base date and finite amounts.
fn checked_inflation_terms(
    base_date: Date,
    maturity: Date,
    notional: f64,
    fixed_rate: f64,
) -> PyResult<()> {
    if maturity <= base_date {
        return Err(crate::value_err(format!(
            "an inflation swap's maturity must be after its base date, not {maturity} on or before {base_date}"
        )));
    }
    if !notional.is_finite() {
        return Err(crate::value_err(format!(
            "a notional must be finite, not {notional}"
        )));
    }
    if !fixed_rate.is_finite() {
        return Err(crate::value_err(format!(
            "a fixed rate must be finite, not {fixed_rate}"
        )));
    }
    Ok(())
}

/// A zero-coupon inflation swap on `index`: one payment each side at
/// `maturity`, the inflation side paying the index's growth from `base_date`
/// and the fixed side the growth `fixed_rate` implies.
///
/// Both dates are **observed** — each read `lag_months` earlier, a published
/// fixing before the curve — on the same rule an inflation-linked bond's
/// coupons are indexed by, unless `base_index` freezes an agreed base level onto the trade.
///
/// `accrual_compounding` names how the fixed rate accrues over the life, in the core's
/// own vocabulary; a zero-coupon inflation swap is quoted compounded. A
/// whole-year fixed side is `day_count="ACT/ACT.AFB"`, which counts a
/// whole number of years as exactly that number, whatever leap days they cross.
///
/// `payment_calendar` rolls the payment date under `payment_convention`: both
/// sides pay and discount on the rolled maturity, and the index is still
/// observed for the unadjusted one.
#[pyfunction]
#[pyo3(signature = (currency, index, base_date, maturity, *, notional, fixed_rate, lag_months=3, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED"), accrual_compounding=Named::parsed("Compounded"), base_index=None, receives=None, index_interpolation=None, payment_calendar=None, payment_convention=Named::parsed("following")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn zero_coupon_inflation_swap(
    currency: &str,
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] base_date: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    notional: f64,
    fixed_rate: f64,
    lag_months: u32,
    day_count: crate::calendars::DayCount,
    accrual_compounding: Named<helixrs::AccrualCompounding>,
    base_index: Option<f64>,
    receives: Option<Named<helixrs::InflationReceives>>,
    index_interpolation: Option<Named<helixrs::statics::indices::price::IndexInterpolation>>,
    payment_calendar: Option<&crate::calendars::PyCalendar>,
    payment_convention: Named<helixrs::BusinessDayConvention>,
) -> PyResult<PyInstrument> {
    let receiver = receives_fixed(receives);
    checked_inflation_terms(base_date, maturity, notional, fixed_rate)?;
    let mut swap = ZeroCouponInflationSwap::new(
        crate::currency(currency)?,
        index,
        base_date,
        maturity,
        notional,
        fixed_rate,
        lag_months,
    )
    .accruing(day_count.convention(), accrual_compounding.value());
    if receiver {
        swap = swap.with_receives(helixrs::InflationReceives::Fixed);
    }
    if let Some(level) = base_index {
        if !(level.is_finite() && level > 0.0) {
            return Err(crate::value_err(format!(
                "an agreed base index level must be finite and positive, not {level}"
            )));
        }
        swap = swap.with_base_index(level);
    }
    if let Some(interpolation) = index_interpolation {
        swap = swap.with_interpolation(interpolation.value());
    }
    if let Some(calendar) = payment_calendar {
        swap = swap.with_payment_calendar(
            std::sync::Arc::clone(calendar.handle()),
            payment_convention.value(),
        );
    }
    Ok(wrap(AnyInstrument::ZeroCouponInflationSwap(Box::new(swap))))
}

/// A year-on-year inflation swap on `index`: a strip of annual index ratios
/// against a strip of fixed coupons, each period settling on its own end date.
///
/// The boundaries run annually from `base_date` up to and including `maturity`,
/// unadjusted, and each observation reads them so: rolling a boundary would
/// move what a daily-interpolated index reads. `payment_calendar` rolls only
/// each period's payment date, under `payment_convention`. A whole-year fixed
/// side is `day_count="ACT/ACT.AFB"`.
#[pyfunction]
#[pyo3(signature = (currency, index, base_date, maturity, *, notional, fixed_rate, lag_months=3, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED"), receives=None, index_interpolation=None, payment_calendar=None, payment_convention=Named::parsed("following")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn yoy_inflation_swap(
    currency: &str,
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] base_date: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    notional: f64,
    fixed_rate: f64,
    lag_months: u32,
    day_count: crate::calendars::DayCount,
    receives: Option<Named<helixrs::InflationReceives>>,
    index_interpolation: Option<Named<helixrs::statics::indices::price::IndexInterpolation>>,
    payment_calendar: Option<&crate::calendars::PyCalendar>,
    payment_convention: Named<helixrs::BusinessDayConvention>,
) -> PyResult<PyInstrument> {
    let receiver = receives_fixed(receives);
    checked_inflation_terms(base_date, maturity, notional, fixed_rate)?;
    let mut swap = YoyInflationSwap::new(
        crate::currency(currency)?,
        index,
        base_date,
        maturity,
        notional,
        fixed_rate,
        lag_months,
    )
    .accruing(day_count.convention());
    if receiver {
        swap = swap.with_receives(helixrs::InflationReceives::Fixed);
    }
    if let Some(interpolation) = index_interpolation {
        swap = swap.with_interpolation(interpolation.value());
    }
    if let Some(calendar) = payment_calendar {
        swap = swap.with_payment_calendar(
            std::sync::Arc::clone(calendar.handle()),
            payment_convention.value(),
        );
    }
    Ok(wrap(AnyInstrument::YoyInflationSwap(Box::new(swap))))
}

/// A year-on-year inflation cap or floor on `index`: a strip of options on
/// the index's annual growth `I(end)/I(start) − 1`, struck at `strike`;
/// `kind` is `cap` or `floor`. The periods are the year-on-year swap's on the
/// same dates — annual from `base_date` up to and including `maturity`,
/// unadjusted — each observed `lag_months` back and accruing on `day_count`
/// (ACT/365F when `None`). Each optionlet reads the index's YoY vol surface
/// (`MarketContext.with_yoy_vols`). `payment_calendar` rolls each period's
/// payment under `payment_convention`, as the swap's does; the observations
/// stay unadjusted.
#[pyfunction]
#[pyo3(signature = (currency, index, base_date, maturity, *, notional, strike, kind=Named::parsed("cap"), lag_months=3, day_count=None, payment_calendar=None, payment_convention=Named::parsed("following")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn yoy_inflation_cap_floor(
    currency: &str,
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] base_date: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    notional: f64,
    strike: f64,
    kind: Named<helixrs::CapFloorKind>,
    lag_months: u32,
    day_count: Option<crate::calendars::DayCount>,
    payment_calendar: Option<&crate::calendars::PyCalendar>,
    payment_convention: Named<helixrs::BusinessDayConvention>,
) -> PyResult<PyInstrument> {
    let mut strip = helixrs::YoyInflationCapFloor::new(helixrs::YoyInflationCapFloorTerms {
        currency: crate::currency(currency)?,
        index: index.into(),
        base_date,
        maturity,
        notional,
        strike,
        kind: kind.value(),
        lag_months,
    })
    .map_err(err)?;
    if let Some(day_count) = day_count {
        strip = strip.accruing(day_count.convention());
    }
    if let Some(calendar) = payment_calendar {
        strip = strip.with_payment_calendar(
            std::sync::Arc::clone(calendar.handle()),
            payment_convention.value(),
        );
    }
    Ok(wrap(AnyInstrument::YoyInflationCapFloor(Box::new(strip))))
}

/// A zero-coupon inflation cap or floor on `index`: at `maturity` it pays
/// `notional · max(ω(I(T)/I(T0) − (1+strike)^τ), 0)`, `ω` one for a cap and
/// minus one for a floor, `strike` the annualised zero-coupon rate and `τ` the
/// `day_count` (ACT/365F when `None`) from `base_date` to `maturity` — the
/// year fraction the zero-coupon inflation swap on the same dates compounds
/// its fixed rate over, so a cap less a floor is that swap. Both levels are
/// observed `lag_months` back; the option reads the index's CPI vol surface
/// (`MarketContext.with_cpi_vols`): Black on the forward ratio,
/// or Bachelier on it. `payment_calendar` rolls the payment date under
/// `payment_convention`, as the swap's does; the index is still observed
/// for the unadjusted maturity.
#[pyfunction]
#[pyo3(signature = (currency, index, base_date, maturity, *, notional, strike, kind=Named::parsed("cap"), lag_months=3, day_count=None, payment_calendar=None, payment_convention=Named::parsed("following")))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn zero_coupon_inflation_cap_floor(
    currency: &str,
    index: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] base_date: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] maturity: Date,
    notional: f64,
    strike: f64,
    kind: Named<helixrs::CapFloorKind>,
    lag_months: u32,
    day_count: Option<crate::calendars::DayCount>,
    payment_calendar: Option<&crate::calendars::PyCalendar>,
    payment_convention: Named<helixrs::BusinessDayConvention>,
) -> PyResult<PyInstrument> {
    let mut option =
        helixrs::ZeroCouponInflationCapFloor::new(helixrs::ZeroCouponInflationCapFloorTerms {
            currency: crate::currency(currency)?,
            index: index.into(),
            base_date,
            maturity,
            notional,
            strike,
            kind: kind.value(),
            lag_months,
        })
        .map_err(err)?;
    if let Some(day_count) = day_count {
        option = option.accruing(day_count.convention());
    }
    if let Some(calendar) = payment_calendar {
        option = option.with_payment_calendar(
            std::sync::Arc::clone(calendar.handle()),
            payment_convention.value(),
        );
    }
    Ok(wrap(AnyInstrument::ZeroCouponInflationCapFloor(Box::new(
        option,
    ))))
}

/// The linker's index ratio at `date`: the lagged index level over the base.
#[pyfunction]
pub(crate) fn index_ratio(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<f64> {
    let linker = arm(
        instrument,
        "index_ratio",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_view(py, instrument, market, |v| linker.index_ratio(v, date))
}

/// The linker's **street** index ratio at `date`, by its market's convention.
///
/// Distinct from `index_ratio`, which is the observation the bond's *value*
/// is built from. This is the rule its *quote* is expressed in: most markets
/// interpolate daily inside the lagged month and then round by their own
/// published chain.
#[pyfunction]
pub(crate) fn street_index_ratio(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    linker_convention: Named<helixrs::statics::calc_methods::LinkerConvention>,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<f64> {
    let linker = arm(
        instrument,
        "street_index_ratio",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let c = linker_convention.value();
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::street_index_ratio(linker, c, date, fixings, curve)
            .map_err(helixrs::instruments::bonds::linker::LinkerQuoteError::Curve)
    })
}

/// The real dirty or clean price at a street real yield — TIPS, Canadian RRBs
/// and UK gilts at the three-month lag.
#[pyfunction]
#[pyo3(name = "real_price_from_real_yield")]
#[pyo3(signature = (instrument, linker_convention, real_yield, settlement, price_basis = Named::parsed("clean")))]
pub(crate) fn linker_real_price_from_real_yield(
    instrument: &PyInstrument,
    linker_convention: Named<helixrs::statics::calc_methods::LinkerConvention>,
    real_yield: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    price_basis: Named<helixrs::statics::securities::PriceBasis>,
) -> PyResult<f64> {
    let linker = arm(
        instrument,
        "linker_real_price_from_real_yield",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let c = linker_convention.value();
    let b = price_basis.value();
    helixrs::instruments::bonds::linker::real_price_from_real_yield(
        linker, c, real_yield, settlement, b,
    )
    .map_err(err)
}

/// The street real yield implied by a real **clean** quote.
#[pyfunction]
#[pyo3(name = "real_yield_from_real_price")]
pub(crate) fn linker_real_yield_from_real_price(
    instrument: &PyInstrument,
    linker_convention: Named<helixrs::statics::calc_methods::LinkerConvention>,
    real_clean: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
) -> PyResult<f64> {
    let linker = arm(
        instrument,
        "linker_real_yield_from_real_price",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let c = linker_convention.value();
    helixrs::instruments::bonds::linker::real_yield_from_real_price(
        linker, c, real_clean, settlement,
    )
    .map_err(err)
}

/// The DMO money yield a real yield implies under an assumed inflation rate.
#[pyfunction]
#[pyo3(signature = (real_yield, assumed_inflation = None))]
pub(crate) fn uk_money_yield_from_real_yield(
    real_yield: f64,
    assumed_inflation: Option<f64>,
) -> f64 {
    let pi =
        assumed_inflation.unwrap_or(helixrs::instruments::bonds::linker::DMO_ASSUMED_INFLATION);
    helixrs::instruments::bonds::linker::uk_money_yield_from_real_yield(real_yield, pi)
}

/// The UK **money** dirty price at a semiannual real yield.
#[pyfunction]
#[pyo3(signature = (instrument, market, real_yield, settlement, assumed_inflation = None))]
pub(crate) fn uk_money_dirty_price_from_real_yield(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    real_yield: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    assumed_inflation: Option<f64>,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "uk_money_dirty_price_from_real_yield",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::uk_money_dirty_price_from_real_yield(
            linker,
            LinkerConvention::UkDmo,
            real_yield,
            settlement,
            fixings,
            curve,
            assumed_inflation,
        )
    })
}

/// The ANBIMA VNA at `date`.
#[pyfunction]
pub(crate) fn anbima_nominal_value(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "anbima_nominal_value",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::anbima_nominal_value(
            linker,
            LinkerConvention::AnbimaBus252,
            date,
            fixings,
            curve,
        )
    })
}

/// The Australian `Kt` indexation factor at `date`, in ratio form.
#[pyfunction]
pub(crate) fn australian_indexation_factor(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "australian_indexation_factor",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::australian_indexation_factor(
            linker,
            LinkerConvention::AustralianKt,
            date,
            fixings,
            curve,
        )
    })
}

/// The **street** reference index at `date` under a named observation.
///
/// `observation` is `"flat"` — one published figure for the lagged month —
/// or `"daily"` — interpolated between the lagged month and the next by the
/// day-of-month fraction. This is what a *quote* reads; `index_ratio` is
/// what the bond's *value* is built from, and the two need not agree.
#[pyfunction]
pub(crate) fn reference_index(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    observation: Named<helixrs::MonthObservation>,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
) -> PyResult<f64> {
    let linker = arm(
        instrument,
        "reference_index",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let observed = observation.value();
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::reference_index(linker, date, observed, fixings, curve)
            .map_err(helixrs::instruments::bonds::linker::LinkerQuoteError::Curve)
    })
}

/// The UK **money** accrued per 100 at `settlement`.
///
/// Three-month-lag gilts scale the real accrued by the settlement index ratio;
/// eight-month-lag gilts scale by the current dividend's known or projected
/// money ratio, at the DMO's assumed inflation unless one is given.
#[pyfunction]
#[pyo3(signature = (instrument, market, settlement, assumed_inflation = None))]
pub(crate) fn uk_money_accrued(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    assumed_inflation: Option<f64>,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "uk_money_accrued",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::uk_money_accrued(
            linker,
            LinkerConvention::UkDmo,
            settlement,
            fixings,
            curve,
            assumed_inflation,
        )
    })
}

/// The real yield a DMO money yield implies — the inverse of `uk_money_yield_from_real_yield`.
#[pyfunction]
#[pyo3(signature = (money_yield, assumed_inflation = None))]
pub(crate) fn uk_real_yield_from_money_yield(
    money_yield: f64,
    assumed_inflation: Option<f64>,
) -> f64 {
    let pi =
        assumed_inflation.unwrap_or(helixrs::instruments::bonds::linker::DMO_ASSUMED_INFLATION);
    helixrs::instruments::bonds::linker::uk_real_yield_from_money_yield(money_yield, pi)
}

/// The semiannual real yield implied by a UK **money** dirty price — the
/// inverse of `uk_money_dirty_price_from_real_yield`.
#[pyfunction]
#[pyo3(signature = (instrument, market, money_dirty, settlement, assumed_inflation = None))]
pub(crate) fn uk_real_yield_from_money_dirty_price(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    money_dirty: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    assumed_inflation: Option<f64>,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "uk_real_yield_from_money_dirty_price",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::uk_real_yield_from_money_dirty_price(
            linker,
            LinkerConvention::UkDmo,
            money_dirty,
            settlement,
            fixings,
            curve,
            assumed_inflation,
        )
    })
}

/// An ANBIMA quotation: its discounted parcels, the *cotação* and the unit
/// price, each at the truncation the market publishes.
#[pyclass(
    name = "AnbimaQuote",
    frozen,
    module = "helixio.linker",
    from_py_object
)]
#[derive(Clone)]
pub(crate) struct PyAnbimaQuote {
    inner: helixrs::instruments::bonds::linker::AnbimaQuote,
}

#[pymethods]
impl PyAnbimaQuote {
    /// The quotation per cent of VNA, truncated to four decimals.
    #[getter]
    fn cotacao(&self) -> f64 {
        self.inner.cotacao
    }
    /// The unit price (PU) `VNA · cotação / 100`, truncated to six decimals.
    #[getter]
    fn unit_price(&self) -> f64 {
        self.inner.price
    }
    /// The parcels in payment order as `(date, du, pv)`: the payment date,
    /// business days from settlement inclusive to payment exclusive, and the
    /// discounted flow rounded to ten decimals.
    #[getter]
    fn parcels(&self) -> Vec<(Date, i64, f64)> {
        self.inner
            .parcels
            .iter()
            .map(|p| (p.date, p.du, p.pv))
            .collect()
    }
    fn __repr__(&self) -> String {
        format!(
            "AnbimaQuote(cotacao {:.4}, price {:.6}, {} parcels)",
            self.inner.cotacao,
            self.inner.price,
            self.inner.parcels.len()
        )
    }
}

/// The VNA a caller passed, or the curve-based one at `settlement`.
fn anbima_vna_or(
    linker: &helixrs::instruments::bonds::InflationLinkedBond,
    settlement: Date,
    vna: Option<f64>,
    fixings: &helixrs::marketdata::fixings::FixingsView<'_, f64>,
    curve: &dyn helixrs::curves::inflation::InflationCurve<f64>,
) -> Result<f64, helixrs::instruments::bonds::linker::LinkerQuoteError> {
    use helixrs::statics::calc_methods::LinkerConvention;
    match vna {
        Some(v) => Ok(v),
        None => helixrs::instruments::bonds::linker::anbima_nominal_value(
            linker,
            LinkerConvention::AnbimaBus252,
            settlement,
            fixings,
            curve,
        ),
    }
}

/// The ANBIMA quotation at a real yield `real_yield` (per annum, decimal), discounting
/// on BUS/252 over `calendar` with the published truncation chain.
///
/// `vna` is the published face value at settlement; omitted, the curve-based
/// VNA at `settlement` stands in.
#[pyfunction]
#[pyo3(signature = (instrument, market, real_yield, settlement, calendar, vna = None))]
pub(crate) fn anbima_price_from_real_yield(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    real_yield: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    calendar: &crate::calendars::PyCalendar,
    vna: Option<f64>,
) -> PyResult<PyAnbimaQuote> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "anbima_price_from_real_yield",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let cal = calendar.handle().clone();
    let inner = on_linker_view(py, instrument, market, |fixings, curve| {
        let vna = anbima_vna_or(linker, settlement, vna, fixings, curve)?;
        helixrs::instruments::bonds::linker::anbima_price_from_real_yield(
            linker,
            LinkerConvention::AnbimaBus252,
            real_yield,
            settlement,
            vna,
            cal.as_ref(),
        )
    })?;
    Ok(PyAnbimaQuote { inner })
}

/// The real yield implied by an ANBIMA unit price, by bisection over the exact
/// truncation chain. The chain makes the price a step function of the yield,
/// so the solve lands on the step containing the quote.
#[pyfunction]
#[pyo3(signature = (instrument, market, price, settlement, calendar, vna = None))]
pub(crate) fn anbima_real_yield_from_price(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    price: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    calendar: &crate::calendars::PyCalendar,
    vna: Option<f64>,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "anbima_real_yield_from_price",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let cal = calendar.handle().clone();
    on_linker_view(py, instrument, market, |fixings, curve| {
        let vna = anbima_vna_or(linker, settlement, vna, fixings, curve)?;
        helixrs::instruments::bonds::linker::anbima_real_yield_from_price(
            linker,
            LinkerConvention::AnbimaBus252,
            price,
            settlement,
            vna,
            cal.as_ref(),
        )
    })
}

/// The AOFM `p` for the payment at `next_coupon`: half the percentage CPI
/// movement over the two quarters ending two quarters before that payment's
/// quarter, rounded to two places.
#[pyfunction]
pub(crate) fn australian_coupon_factor(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    #[pyo3(from_py_with = crate::dates_arg::date)] next_coupon: Date,
) -> PyResult<f64> {
    let linker = arm(
        instrument,
        "australian_coupon_factor",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::australian_coupon_factor(
            linker,
            next_coupon,
            fixings,
            curve,
        )
        .map_err(helixrs::instruments::bonds::linker::LinkerQuoteError::Curve)
    })
}

/// The `Kt` a caller passed, or the curve-based one at `settlement`.
fn australian_kt_or(
    linker: &helixrs::instruments::bonds::InflationLinkedBond,
    settlement: Date,
    kt: Option<f64>,
    fixings: &helixrs::marketdata::fixings::FixingsView<'_, f64>,
    curve: &dyn helixrs::curves::inflation::InflationCurve<f64>,
) -> Result<f64, helixrs::instruments::bonds::linker::LinkerQuoteError> {
    use helixrs::statics::calc_methods::LinkerConvention;
    match kt {
        Some(k) => Ok(k),
        None => helixrs::instruments::bonds::linker::australian_indexation_factor(
            linker,
            LinkerConvention::AustralianKt,
            settlement,
            fixings,
            curve,
        ),
    }
}

/// The AOFM price per 100 face at a quarterly-compounded real yield.
///
/// `kt` is the **published** indexation factor at the next interest date;
/// omitted, the curve-based `Kt` at `settlement` stands in.
#[pyfunction]
#[pyo3(signature = (instrument, market, real_yield, settlement, kt = None))]
pub(crate) fn australian_price_from_real_yield(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    real_yield: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    kt: Option<f64>,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "australian_price_from_real_yield",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        let kt = australian_kt_or(linker, settlement, kt, fixings, curve)?;
        helixrs::instruments::bonds::linker::australian_price_from_real_yield(
            linker,
            LinkerConvention::AustralianKt,
            real_yield,
            settlement,
            kt,
            fixings,
            curve,
        )
    })
}

/// The quarterly-compounded real yield implied by an AOFM price. As with the
/// ANBIMA quote, the published rounding makes the price a step function of the
/// yield, so the solve lands on the step containing the quote.
#[pyfunction]
#[pyo3(signature = (instrument, market, price, settlement, kt = None))]
pub(crate) fn australian_real_yield_from_price(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    price: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
    kt: Option<f64>,
) -> PyResult<f64> {
    use helixrs::statics::calc_methods::LinkerConvention;
    let linker = arm(
        instrument,
        "australian_real_yield_from_price",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    on_linker_view(py, instrument, market, |fixings, curve| {
        let kt = australian_kt_or(linker, settlement, kt, fixings, curve)?;
        helixrs::instruments::bonds::linker::australian_real_yield_from_price(
            linker,
            LinkerConvention::AustralianKt,
            price,
            settlement,
            kt,
            fixings,
            curve,
        )
    })
}

/// The linker's settlement invoice at a real clean quote: `(index_ratio,
/// clean, accrued, dirty)` per 100 nominal.
#[pyfunction]
#[pyo3(name = "invoice")]
pub(crate) fn linker_invoice(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    linker_convention: Named<helixrs::statics::calc_methods::LinkerConvention>,
    real_clean: f64,
    #[pyo3(from_py_with = crate::dates_arg::date)] settlement: Date,
) -> PyResult<crate::named_results::PyLinkerInvoice> {
    let linker = arm(
        instrument,
        "linker_invoice",
        "InflationLinkedBond",
        |i| match i {
            AnyInstrument::InflationLinkedBond(b) => Some(b.as_ref()),
            _ => None,
        },
    )?;
    let c = linker_convention.value();
    let inv = on_linker_view(py, instrument, market, |fixings, curve| {
        helixrs::instruments::bonds::linker::invoice(
            linker, c, real_clean, settlement, fixings, curve,
        )
    })?;
    Ok(inv.into())
}

/// Resolve the fixings and inflation curve a linker street measure reads.
///
/// The street rules take `(fixings, curve)` directly rather than a pricing
/// view: they are quote arithmetic, not valuation, and nothing about them is
/// mode-generic.
fn on_linker_view<T: Send>(
    py: Python<'_>,
    instrument: &PyInstrument,
    market: &PyMarket,
    f: impl FnOnce(
        &helixrs::marketdata::fixings::FixingsView<'_, f64>,
        &dyn helixrs::curves::inflation::InflationCurve<f64>,
    ) -> Result<T, helixrs::instruments::bonds::linker::LinkerQuoteError>
    + Send,
) -> PyResult<T> {
    let (product, core) = (&instrument.inner, &market.inner);
    py.detach(|| {
        let lifted = core.lift::<f64>();
        let view = core.view(&lifted).map_err(err)?;
        let mut needs = product.risk_factors().map_err(err)?;
        // A reading of published months needs no curve: with none pinned, the
        // prints answer, and a month without one is refused below by name.
        let pinned = needs
            .inflation
            .is_some_and(|index| core.inflation_curve(index).is_some());
        if !pinned {
            needs.inflation = None;
        }
        let resolved = view.resolve(&needs).map_err(err)?;
        match resolved.inflation.as_ref() {
            Some(inflation) => f(&resolved.fixings, inflation).map_err(err),
            // A refusal to read, not a failed valuation: a ValueError, as the
            // other refusals here are.
            None => f(&resolved.fixings, &NoInflationCurve).map_err(value_err),
        }
    })
}

/// The curve a linker reading gets where none is pinned: every query refuses,
/// so only a month without a published print ever reaches it.
struct NoInflationCurve;

impl helixrs::curves::inflation::InflationCurve<f64> for NoInflationCurve {
    fn reference_date(&self) -> Date {
        Date::MIN
    }

    fn index_level(&self, _: Date) -> Result<f64, helixrs::CurveError> {
        Err(helixrs::CurveError::Malformed(
            "no inflation curve is pinned for this linker, and a month it reads has no published print",
        ))
    }

    fn base_date(&self) -> Date {
        Date::MIN
    }
}
