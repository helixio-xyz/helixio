//! Curve pins, calibration instruments and quote locators.

use super::{PyTemplate, wrap, wrong_family, xccy_of};
use crate::vocab::Named;
use crate::{PyInstrument, value_err};
use helixrs::instruments::AnyInstrument;
use helixrs::statics::templates::AnyTemplate;
use jiff::civil::Date;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;

/// A curve's own reading at `date` as an instrument — the `discount_factor`
/// or the `zero_rate` of `currency`'s discount curve — for pinning a curve
/// node directly: `CalibrationInstrument.priced(date, curve_pin(...), value, 1.0)`.
#[pyfunction]
#[pyo3(signature = (currency, date, reading = Named::parsed("discount_factor")))]
pub(crate) fn curve_pin(
    currency: &str,
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    reading: Named<helixrs::CurveReading>,
) -> PyResult<PyInstrument> {
    Ok(wrap(AnyInstrument::CurvePin(helixrs::CurvePin::new(
        crate::currency(currency)?,
        date,
        reading.value(),
    ))))
}

/// The `(pillar, instrument, basis)` calibration instruments for a collateral curve, built from
/// the basis-swap `template` at `tenors` (periods such as `"1Y"`) and their
/// quoted bases, dated by the template's own conventions; what
/// `calibrate_cross_currency` takes. `template` is a registered code or a
/// `Template`, registered or customised.
#[pyfunction]
#[pyo3(signature = (template, valuation, tenors, quotes, notional, fx_rate))]
pub(crate) fn cross_currency_calibration_instruments(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    tenors: Vec<crate::Tenor>,
    quotes: Vec<f64>,
    notional: f64,
    fx_rate: f64,
) -> PyResult<Vec<(Date, PyInstrument, f64)>> {
    let tenors: Vec<helixrs::Period> = tenors.iter().map(|t| t.0).collect();
    let calibration_instruments = if let Ok(t) = template.extract::<PyRef<'_, PyTemplate>>() {
        let x = xccy_of(&t.code, &t.inner, "cross-currency calibration instruments")?;
        helixrs::cross_currency_calibration_instruments(
            x, valuation, &tenors, &quotes, notional, fx_rate,
        )
    } else {
        let code: String = template.extract()?;
        helixrs::cross_currency_calibration_instruments(
            &code, valuation, &tenors, &quotes, notional, fx_rate,
        )
    }
    .map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(calibration_instruments
        .into_iter()
        .map(|r| {
            (
                r.pillar,
                wrap(std::sync::Arc::unwrap_or_clone(r.instrument)),
                r.quote,
            )
        })
        .collect())
}

/// The `(pillar, instrument, quote)` par swap calibration instruments, built from
/// the swap `template` and `quotes` — a mapping of tenor (`"1Y"`, `"10Y"`) to
/// par rate, or a sequence of `(tenor, rate)` pairs — dated by the template's
/// own conventions and noded at each swap's final payment; what
/// `calibration.curve` takes. The calibration instruments come back in pillar order whatever
/// order the quotes were given in. `template` is a registered code or a
/// `Template`, registered or customised.
/// A template as the ladder builders take it: a `Template` value, registered
/// or customised, or a registry code resolved here — with the code either way,
/// which labels the calibration instruments and names the template in a refusal.
pub(crate) fn template_value(template: &Bound<'_, PyAny>) -> PyResult<(AnyTemplate, String)> {
    if let Ok(t) = template.extract::<PyRef<'_, PyTemplate>>() {
        return Ok((t.inner.clone(), t.code.clone()));
    }
    let code: String = template.extract()?;
    let resolved = helixrs::statics::templates::registry::lookup(&code).ok_or_else(|| {
        PyValueError::new_err(
            helixrs::products::CalibrationInstrumentBuildError::UnknownTemplate {
                code: code.clone(),
            }
            .to_string(),
        )
    })?;
    Ok((resolved, code))
}

/// Tenor-to-rate quotes as the ladder builders take them: a mapping, read in
/// insertion order, or a sequence of `(tenor, rate)` pairs. Either way the
/// tenor is a period string and the quote a number.
pub(crate) fn tenor_quotes(quotes: &Bound<'_, PyAny>) -> PyResult<Vec<(helixrs::Period, f64)>> {
    let source = if quotes.hasattr("items")? {
        quotes.call_method0("items")?
    } else {
        quotes.clone()
    };
    let mut out = Vec::new();
    for item in source.try_iter()? {
        let (tenor, rate): (crate::Tenor, f64) = item?.extract()?;
        out.push((tenor.0, rate));
    }
    Ok(out)
}

/// The par swap calibration instruments, each carrying the tenor it was quoted at:
/// the swap `template`'s swap from its spot date to each tenor at the quoted
/// fixed rate, noded at its final payment date, in pillar order — what
/// `calibration.curve` takes. `quotes` is a mapping of tenor to rate or a list
/// of `(tenor, rate)` pairs; `template` a registered code or a `Template`.
#[pyfunction]
#[pyo3(signature = (template, valuation, quotes, notional = 1.0))]
pub(crate) fn par_calibration_instruments(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    quotes: &Bound<'_, PyAny>,
    notional: f64,
) -> PyResult<Vec<crate::PyCalibrationInstrument>> {
    let quotes = tenor_quotes(quotes)?;
    let tenors: Vec<helixrs::Period> = quotes.iter().map(|(t, _)| *t).collect();
    let rates: Vec<f64> = quotes.iter().map(|(_, q)| *q).collect();
    let (template, code) = template_value(template)?;
    let calibration_instruments = helixrs::par_calibration_instruments(
        (&code, &template),
        valuation,
        &tenors,
        &rates,
        notional,
    )
    .map_err(|e| PyValueError::new_err(e.to_string()))?;
    Ok(calibration_instruments
        .into_iter()
        .map(|inner| crate::PyCalibrationInstrument { inner })
        .collect())
}

// --- curve helpers: template-dated calibration instruments -----------------------------------------
//
// A helper is a `CalibrationInstrument`: a real instrument dated by its template with its quote
// declared, which is what `calibration.curve` and
// `MarketContext.with_curve_helpers` take. One function per pillar kind, each
// returning one calibration instrument, so a desk's quote sheet reads as a list.

fn calibration_instrument_err(e: helixrs::CalibrationInstrumentBuildError) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// A money-market deposit calibration instrument: lent on `valuation`, maturing `tenor` on under
/// the template's calendar and convention, on its day count, quoted at `rate`.
/// Labelled by its tenor.
#[pyfunction]
#[pyo3(signature = (template, valuation, tenor, rate, *, notional = 1.0))]
pub(crate) fn deposit(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    tenor: crate::Tenor,
    rate: f64,
    notional: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let inner = helixrs::deposit_calibration_instrument(
        &code, &template, valuation, tenor.0, rate, notional,
    )
    .map_err(calibration_instrument_err)?;
    Ok(crate::PyCalibrationInstrument { inner })
}

/// A forward-rate-agreement calibration instrument: the accrual starts `start` after the index's
/// spot date and runs one index period, quoted at `rate`. Labelled `3x6`.
#[pyfunction]
#[pyo3(signature = (template, valuation, start, rate, *, notional = 1.0))]
pub(crate) fn fra(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    start: crate::Tenor,
    rate: f64,
    notional: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let inner =
        helixrs::fra_calibration_instrument(&code, &template, valuation, start.0, rate, notional)
            .map_err(calibration_instrument_err)?;
    Ok(crate::PyCalibrationInstrument { inner })
}

/// A listed rate-future calibration instrument, quoted at its **price** (`95.90`): the curve fits
/// the futures rate `(100 − price)/100` less `convexity`. `contract` is an IMM
/// code (`"DEC26"`), a `"YYYY-MM"` month, or an explicit `(start, end)` window.
/// `convexity` is a decimal adjustment, or `"model"` to read the market's
/// Hull-White model at solve time; zero is a statement that future and
/// forward coincide, not a neutral default. Labelled by the contract.
#[pyfunction]
#[pyo3(signature = (template, contract, price, *, convexity = None, contracts = 1.0))]
pub(crate) fn future(
    template: &Bound<'_, PyAny>,
    contract: &Bound<'_, PyAny>,
    price: f64,
    convexity: Option<&Bound<'_, PyAny>>,
    contracts: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let contract = if let Ok(spelled) = contract.extract::<String>() {
        helixrs::FutureContract::parse(&spelled).map_err(calibration_instrument_err)?
    } else if let Ok((start, end)) = contract.extract::<(Date, Date)>() {
        helixrs::FutureContract::Window { start, end }
    } else {
        return Err(value_err(
            "a futures contract is an IMM code such as \"DEC26\", a \"YYYY-MM\" month, or a \
             (start, end) pair of dates",
        ));
    };
    let (adjustment, model) = match convexity {
        None => (0.0, false),
        Some(c) => match c.extract::<f64>() {
            Ok(adjustment) => (adjustment, false),
            Err(_) if c.extract::<String>().is_ok_and(|s| s == "model") => (0.0, true),
            Err(_) => {
                return Err(value_err(
                    "convexity is a decimal adjustment or the word \"model\"",
                ));
            }
        },
    };
    let mut inner = helixrs::future_calibration_instrument(
        &code, &template, contract, price, adjustment, contracts,
    )
    .map_err(calibration_instrument_err)?;
    if model && let AnyInstrument::RateFuture(f) = &*inner.instrument {
        inner.instrument = std::sync::Arc::new(AnyInstrument::RateFuture(
            f.clone().with_hull_white_convexity(),
        ));
    }
    Ok(crate::PyCalibrationInstrument { inner })
}

/// A swap calibration instrument on an OIS or IRS template: at a tenor, the template's par
/// swap from spot, noded at its final payment — one calibration instrument of `par_calibration_instruments`; over
/// a window — `(start, end)` as dates or contract codes, or the string
/// spellings `"2027-09-15 - 2027-12-15"` and `"SEP27 - DEC27"` — the one-period
/// forward swap over it on an OIS template, noded at the window end with no
/// meeting identity. On an NDS template, at a tenor, the template's NDS at
/// that par rate, marking its index's projection against the held settlement
/// and offshore discounts.
#[pyfunction]
#[pyo3(signature = (template, valuation, locator, rate, *, notional = 1.0))]
pub(crate) fn swap(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    locator: &Bound<'_, PyAny>,
    rate: f64,
    notional: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    use helixrs::Locator;
    let (template, code) = template_value(template)?;
    let nds = matches!(template, AnyTemplate::Nds(_));
    let inner = match sheet_locator_of(locator)? {
        // An NDS par rate marks its index's projection against the held
        // settlement and offshore discounts, as the recipe path reads it.
        Locator::Tenor(tenor) if nds => helixrs::products::nds_calibration_instrument(
            &code, &template, valuation, tenor, rate, notional,
        )
        .map_err(calibration_instrument_err)?
        .solving_projection(),
        Locator::Tenor(tenor) => helixrs::par_calibration_instruments(
            (&code, &template),
            valuation,
            &[tenor],
            &[rate],
            notional,
        )
        .map_err(calibration_instrument_err)?
        .pop()
        .ok_or_else(|| value_err("the template built no swap"))?,
        Locator::Window(..) if nds => {
            return Err(PyTypeError::new_err(format!(
                "an NDS helper takes a tenor, not a window: {code} marks its index from spot"
            )));
        }
        Locator::Window(a, b) => helixrs::window_calibration_instrument(
            &code,
            &template,
            a.date().map_err(calibration_instrument_err)?,
            b.date().map_err(calibration_instrument_err)?,
            rate,
            notional,
        )
        .map_err(calibration_instrument_err)?,
        other => {
            return Err(PyTypeError::new_err(format!(
                "a swap helper takes a tenor or a window, not a {}",
                other.shape()
            )));
        }
    };
    Ok(crate::PyCalibrationInstrument { inner })
}

/// A tenor basis calibration instrument: the template's basis swap from spot to `tenor` carrying
/// `spread` on its spread leg, declared as a spread calibration instrument.
#[pyfunction]
#[pyo3(signature = (template, valuation, tenor, spread, *, notional = 1.0))]
pub(crate) fn tenor_basis(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    tenor: crate::Tenor,
    spread: f64,
    notional: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let inner = helixrs::tenor_basis_calibration_instrument(
        &code, &template, valuation, tenor.0, spread, notional,
    )
    .map_err(calibration_instrument_err)?;
    Ok(crate::PyCalibrationInstrument { inner })
}

/// A cross-currency basis calibration instrument: the template's swap from spot to `tenor`
/// carrying `basis` on its quoted leg, the other leg's notional at `fx_rate`
/// (units of the other currency per one of the quoted) — one calibration instrument of
/// `cross_currency_calibration_instruments`.
#[pyfunction]
#[pyo3(signature = (template, valuation, tenor, basis, *, fx_rate, notional = 1.0))]
pub(crate) fn xccy_basis(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    tenor: crate::Tenor,
    basis: f64,
    fx_rate: f64,
    notional: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let AnyTemplate::Xccy(t) = &template else {
        return Err(wrong_family(&code, &template, "cross-currency swap"));
    };
    let mut calibration_instruments = helixrs::cross_currency_calibration_instruments(
        t,
        valuation,
        &[tenor.0],
        &[basis],
        notional,
        fx_rate,
    )
    .map_err(calibration_instrument_err)?;
    let inner = calibration_instruments
        .pop()
        .ok_or_else(|| value_err("the template built no swap"))?;
    Ok(crate::PyCalibrationInstrument { inner })
}

/// An FX-swap calibration instrument: the template's FX swap, the near leg today at `spot`, the
/// far leg `tenor` from the spot date at the quoted outright (`outright=`) or
/// at the spot plus `points=` — exactly one of the two. The calibration instrument solves the
/// foreign currency's discount under the template's collateral currency, and
/// its quote is the outright the swap's fair far rate verifies.
#[pyfunction]
#[pyo3(name = "fx_swap", signature = (template, valuation, tenor, *, spot, outright = None, points = None, notional = 1.0))]
pub(crate) fn fx_swap_helper(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    tenor: crate::Tenor,
    spot: f64,
    outright: Option<f64>,
    points: Option<f64>,
    notional: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let quote = match (outright, points) {
        (Some(f), None) => helixrs::FxSwapQuote::Outright(f),
        (None, Some(p)) => helixrs::FxSwapQuote::Points(p),
        _ => {
            return Err(value_err(
                "an FX swap is quoted at exactly one of outright= and points=",
            ));
        }
    };
    let inner = helixrs::fx_swap_calibration_instrument(
        &code, &template, valuation, tenor.0, quote, notional, spot,
    )
    .map_err(calibration_instrument_err)?;
    Ok(crate::PyCalibrationInstrument { inner })
}

/// A meeting window as Python spells it: a `(start, end)` pair of dates, an
/// integer ordinal (the n-th seeded meeting after the valuation date) or a
/// meeting date.
/// Where a quote sits, in a sheet's spellings: a string (`"4Y"`, `"SEP27"`,
/// `"2027-03-18"`, `"2026-10-29 - 2026-12-10"`, `"SEP27 - DEC27"`), a date, or
/// a pair of dates or contract codes.
pub(crate) fn sheet_locator_of(locator: &Bound<'_, PyAny>) -> PyResult<helixrs::Locator> {
    use helixrs::{Locator, WindowEnd};
    fn end_of(v: &Bound<'_, PyAny>) -> PyResult<WindowEnd> {
        if let Ok(date) = v.extract::<Date>() {
            return Ok(WindowEnd::Date(date));
        }
        // not-a-core-error: a Python value of the wrong type never reaches the core.
        let spelling: String = v.extract().map_err(|_| {
            PyTypeError::new_err("a window end is a date or a contract code such as SEP27")
        })?;
        if let Ok(date) = spelling.trim().parse::<Date>() {
            return Ok(WindowEnd::Date(date));
        }
        let end = WindowEnd::Contract(spelling.trim().to_ascii_uppercase());
        end.date().map_err(calibration_instrument_err)?;
        Ok(end)
    }
    if let Ok(spelling) = locator.extract::<String>() {
        return Locator::parse(&spelling).map_err(calibration_instrument_err);
    }
    if let Ok(date) = locator.extract::<Date>() {
        return Ok(Locator::Date(date));
    }
    if let Ok((a, b)) = locator.extract::<(Bound<'_, PyAny>, Bound<'_, PyAny>)>() {
        return Ok(Locator::Window(end_of(&a)?, end_of(&b)?));
    }
    Err(PyTypeError::new_err(
        "a locator is a tenor, a date, a contract code, or a window as a string or a (start, end) pair",
    ))
}

fn locator_of(locator: &Bound<'_, PyAny>) -> PyResult<helixrs::MeetingLocator> {
    if let Ok((start, end)) = locator.extract::<(Date, Date)>() {
        return Ok(helixrs::MeetingLocator::Window { start, end });
    }
    if let Ok(date) = locator.extract::<Date>() {
        return Ok(helixrs::MeetingLocator::Meeting(date));
    }
    if let Ok(n) = locator.extract::<u32>() {
        return Ok(helixrs::MeetingLocator::Ordinal(n));
    }
    Err(PyTypeError::new_err(
        "a meeting window is a (start, end) pair of dates, an ordinal or a meeting date",
    ))
}

/// A meeting-dated overnight swap on a meeting-OIS template: one fixed coupon
/// at `fixed_rate` on the template's fixed day count against one compounded
/// overnight coupon over the window `locator` names — a `(start, end)` pair,
/// the n-th decision after `trade_date` closing at the next, or a decision
/// date closing at the next, the ordinal and the decision resolving to effective
/// dates against `schedule` or the seeded one — both paid the template's
/// payment lag after the window end (two business days for USD, as its OIS
/// pays). It is an overnight indexed swap over one period, and prices, quotes
/// and risks as one.
#[pyfunction]
#[pyo3(signature = (template, trade_date, locator, *, fixed_rate, notional = 1.0, schedule = None))]
pub(crate) fn meeting_ois(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] trade_date: Date,
    locator: &Bound<'_, PyAny>,
    fixed_rate: f64,
    notional: f64,
    schedule: Option<PyRef<'_, crate::calendars::PyMeetingSchedule>>,
) -> PyResult<PyInstrument> {
    let (template, code) = template_value(template)?;
    let swap = helixrs::meeting_overnight_swap(
        &code,
        &template,
        trade_date,
        locator_of(locator)?,
        fixed_rate,
        notional,
        schedule.as_ref().map(|s| &s.inner),
    )
    .map_err(calibration_instrument_err)?;
    Ok(wrap(AnyInstrument::Ois(swap)))
}

/// A meeting calibration instrument: the meeting-dated swap `locator` names at `rate`, noded at
/// the window's end (where its accrual ends, not where it pays: the knot is
/// the decision), its pillar carrying the deciding meeting so the solved
/// curve is a step curve and risk reads per decision; labelled by bank and
/// meeting date (`FED 2026-12-09`).
#[pyfunction]
#[pyo3(signature = (template, valuation, locator, rate, *, notional = 1.0, schedule = None))]
pub(crate) fn meeting(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] valuation: Date,
    locator: &Bound<'_, PyAny>,
    rate: f64,
    notional: f64,
    schedule: Option<PyRef<'_, crate::calendars::PyMeetingSchedule>>,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let inner = helixrs::meeting_calibration_instrument(
        &code,
        &template,
        valuation,
        locator_of(locator)?,
        rate,
        notional,
        schedule.as_ref().map(|s| &s.inner),
    )
    .map_err(calibration_instrument_err)?;
    Ok(crate::PyCalibrationInstrument { inner })
}

/// A turn calibration instrument: the window `[start, end]` on a meeting-OIS template quoted at
/// `segment_rate`, the simple forward over the window — the surrounding level
/// plus the jump, as a desk states a year-end turn — noded at `end` and
/// carrying the turn as its pillar's identity; labelled `turn <start>`. A
/// turn is a window: the ladder needs a pillar at `start` too, which a meeting
/// calibration instrument ending there supplies.
#[pyfunction]
#[pyo3(signature = (template, start, end, segment_rate, *, notional = 1.0))]
pub(crate) fn turn(
    template: &Bound<'_, PyAny>,
    #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
    #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    segment_rate: f64,
    notional: f64,
) -> PyResult<crate::PyCalibrationInstrument> {
    let (template, code) = template_value(template)?;
    let inner =
        helixrs::turn_calibration_instrument(&code, &template, start, end, segment_rate, notional)
            .map_err(calibration_instrument_err)?;
    Ok(crate::PyCalibrationInstrument { inner })
}

/// The `calibration.helpers` module: one function per pillar kind.
pub(crate) fn register_curve_helpers(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let sub = PyModule::new(py, "curve_helpers")?;
    sub.add_function(wrap_pyfunction!(deposit, &sub)?)?;
    sub.add_function(wrap_pyfunction!(fra, &sub)?)?;
    sub.add_function(wrap_pyfunction!(future, &sub)?)?;
    sub.add_function(wrap_pyfunction!(swap, &sub)?)?;
    sub.add_function(wrap_pyfunction!(tenor_basis, &sub)?)?;
    sub.add_function(wrap_pyfunction!(xccy_basis, &sub)?)?;
    sub.add_function(wrap_pyfunction!(fx_swap_helper, &sub)?)?;
    sub.add_function(wrap_pyfunction!(meeting, &sub)?)?;
    sub.add_function(wrap_pyfunction!(turn, &sub)?)?;
    sub.add(
        "__all__",
        vec![
            "deposit",
            "fra",
            "future",
            "swap",
            "tenor_basis",
            "fx_swap",
            "xccy_basis",
            "meeting",
            "turn",
        ],
    )?;
    m.add("curve_helpers", sub)?;
    Ok(())
}
