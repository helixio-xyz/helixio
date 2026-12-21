//! A date as a Python caller states one: a `datetime.date`, or its ISO
//! spelling `"YYYY-MM-DD"`.
//!
//! Every dated argument the binding takes is read through one of these, named
//! on the parameter with `#[pyo3(from_py_with = ...)]`, so the Rust type stays
//! `Date`. Both spellings of a day produce the same value.
//!
//! A `datetime.datetime` contributes only its date. An invalid ISO calendar
//! date raises `ValueError` with the offending string. Other types raise
//! `TypeError`.

use jiff::civil::Date;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;

/// One date, read from either spelling.
pub(crate) struct DateArg(pub(crate) Date);

impl<'py> FromPyObject<'_, 'py> for DateArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(date) = ob.extract::<Date>() {
            return Ok(Self(date));
        }
        if let Ok(text) = ob.extract::<String>() {
            return match Date::strptime("%Y-%m-%d", text.trim()) {
                Ok(date) => Ok(Self(date)),
                Err(reason) => Err(PyValueError::new_err(format!(
                    "{text:?} is not a date ({reason}); write it as YYYY-MM-DD, as \"2026-09-25\""
                ))),
            };
        }
        let kind = ob
            .get_type()
            .name()
            .map_or_else(|_| "that".to_owned(), |n| n.to_string());
        Err(PyTypeError::new_err(format!(
            "a date is a datetime.date or its spelling \"YYYY-MM-DD\"; got {kind}"
        )))
    }
}

/// `date`.
pub(crate) fn date(ob: &Bound<'_, PyAny>) -> PyResult<Date> {
    Ok(ob.extract::<DateArg>()?.0)
}

/// `date | None`.
pub(crate) fn optional_date(ob: &Bound<'_, PyAny>) -> PyResult<Option<Date>> {
    if ob.is_none() {
        return Ok(None);
    }
    date(ob).map(Some)
}

/// `[date, ...]`.
pub(crate) fn dates(ob: &Bound<'_, PyAny>) -> PyResult<Vec<Date>> {
    Ok(ob
        .extract::<Vec<DateArg>>()?
        .into_iter()
        .map(|d| d.0)
        .collect())
}

/// `[date, ...] | None`.
pub(crate) fn optional_dates(ob: &Bound<'_, PyAny>) -> PyResult<Option<Vec<Date>>> {
    if ob.is_none() {
        return Ok(None);
    }
    dates(ob).map(Some)
}

/// `[(date, value), ...]` — pillars, prints, a schedule of amounts.
pub(crate) fn dated_values(ob: &Bound<'_, PyAny>) -> PyResult<Vec<(Date, f64)>> {
    Ok(ob
        .extract::<Vec<(DateArg, f64)>>()?
        .into_iter()
        .map(|(d, v)| (d.0, v))
        .collect())
}

/// `[(date, date), ...]` — windows, periods.
pub(crate) fn date_pairs(ob: &Bound<'_, PyAny>) -> PyResult<Vec<(Date, Date)>> {
    Ok(ob
        .extract::<Vec<(DateArg, DateArg)>>()?
        .into_iter()
        .map(|(a, b)| (a.0, b.0))
        .collect())
}

/// `[(date, text), ...]`.
pub(crate) fn dated_texts(ob: &Bound<'_, PyAny>) -> PyResult<Vec<(Date, String)>> {
    Ok(ob
        .extract::<Vec<(DateArg, String)>>()?
        .into_iter()
        .map(|(d, t)| (d.0, t))
        .collect())
}

/// `[(text, date, value), ...]` — fixings as `(index, date, value)`.
pub(crate) fn named_dated_values(ob: &Bound<'_, PyAny>) -> PyResult<Vec<(String, Date, f64)>> {
    Ok(ob
        .extract::<Vec<(String, DateArg, f64)>>()?
        .into_iter()
        .map(|(t, d, v)| (t, d.0, v))
        .collect())
}

/// `[(text, date, value), ...]` — spots as `(pair, observed, rate)`, handed
/// on as the core's `(key, value, observed)`.
pub(crate) fn named_values_dated(ob: &Bound<'_, PyAny>) -> PyResult<Vec<(String, f64, Date)>> {
    Ok(ob
        .extract::<Vec<(String, DateArg, f64)>>()?
        .into_iter()
        .map(|(t, d, v)| (t, v, d.0))
        .collect())
}

/// `[(text, date, value, tag), ...]` — bond quotes as
/// `(id, observed, value, measure)`, handed on as the core's
/// `(id, value, measure, observed)`.
pub(crate) fn named_tagged_values_dated(
    ob: &Bound<'_, PyAny>,
) -> PyResult<Vec<(String, f64, String, Date)>> {
    Ok(ob
        .extract::<Vec<(String, DateArg, f64, String)>>()?
        .into_iter()
        .map(|(t, d, v, tag)| (t, v, tag, d.0))
        .collect())
}

/// `[(text, date, date), ...]` — windows under a name.
pub(crate) fn named_date_pairs(ob: &Bound<'_, PyAny>) -> PyResult<Vec<(String, Date, Date)>> {
    Ok(ob
        .extract::<Vec<(String, DateArg, DateArg)>>()?
        .into_iter()
        .map(|(t, a, b)| (t, a.0, b.0))
        .collect())
}

/// `[(key, date, value), ...]` with the key left as the object given — a
/// fixing's index as its code or an `Index`, which the caller reads further.
pub(crate) fn keyed_dated_values<'py>(
    ob: &Bound<'py, PyAny>,
) -> PyResult<Vec<(Bound<'py, PyAny>, Date, f64)>> {
    Ok(ob
        .extract::<Vec<(Bound<'py, PyAny>, DateArg, f64)>>()?
        .into_iter()
        .map(|(k, d, v)| (k, d.0, v))
        .collect())
}
