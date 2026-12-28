//! Pickling engine objects: a market, an instrument or a book as the core's
//! saved state (`helixrs::persist`), so one built in this process is the same
//! value in a worker process.
//!
//! The state is the whole value — curves with the ladders they were solved
//! from, shared handles still shared, so risk read after a round trip is risk
//! read before it. A market's data source is the caller's Python object, not
//! engine state: it travels beside the bytes for `pickle` to save as it saves
//! any object, and is attached again when the market is read back. A source
//! `pickle` cannot save fails the pickle, naming it.
//!
//! The state is compressed with the standard library's `zlib` at its fastest
//! level: a schedule's day numbers and rates repeat, and a seven-year
//! overnight swap's 39 kB come to 6 kB — the difference a pool of workers
//! sent a large book pays for in transfer.

use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use helixrs::persist::PersistError;

/// Pickle reconstruction callable and its arguments, the saved state and data source.
pub(crate) type Reduced<'py> = (Py<PyAny>, (Bound<'py, PyBytes>, Py<PyAny>));

/// `pickle.PicklingError` or `pickle.UnpicklingError` carrying `error`.
fn pickle_error(py: Python<'_>, which: &str, error: &PersistError) -> PyErr {
    let raised = py
        .import("pickle")
        .and_then(|m| m.getattr(which))
        .and_then(|class| class.call1((error.to_string(),)));
    match raised {
        Ok(instance) => PyErr::from_value(instance),
        Err(_) => PyException::new_err(error.to_string()),
    }
}

/// `value` as the bytes a pickle carries.
pub(crate) fn saved<'py, T: serde::Serialize + Sync>(
    py: Python<'py>,
    value: &T,
) -> PyResult<Bound<'py, PyBytes>> {
    let bytes = match py.detach(|| helixrs::persist::to_bytes(value)) {
        Ok(bytes) => bytes,
        Err(error) => return Err(pickle_error(py, "PicklingError", &error)),
    };
    let zlib = py.import("zlib")?;
    Ok(zlib
        .call_method1("compress", (PyBytes::new(py, &bytes), 1))?
        .cast_into::<PyBytes>()?)
}

/// The value `saved` wrote.
pub(crate) fn read<T: serde::de::DeserializeOwned + Send>(
    py: Python<'_>,
    state: &[u8],
) -> PyResult<T> {
    let zlib = py.import("zlib")?;
    // The one-shot decoder silently ignores everything after the first stream.
    let decoder = zlib.call_method0("decompressobj")?;
    let Ok(raw) = decoder.call_method1("decompress", (PyBytes::new(py, state),)) else {
        return Err(pickle_error(py, "UnpicklingError", &PersistError::NotState));
    };
    if !decoder.getattr("eof")?.is_truthy()? {
        return Err(pickle_error(py, "UnpicklingError", &PersistError::NotState));
    }
    if decoder.getattr("unused_data")?.is_truthy()? {
        return Err(pickle_error(
            py,
            "UnpicklingError",
            &PersistError::Malformed("trailing bytes after compressed state".into()),
        ));
    }
    let raw = raw.cast_into::<PyBytes>()?;
    let bytes = raw.as_bytes();
    py.detach(|| helixrs::persist::from_bytes(bytes))
        .map_err(|error| pickle_error(py, "UnpicklingError", &error))
}

/// The market's source object, where it fetches from one built from Python.
pub(crate) fn source_of(
    py: Python<'_>,
    market: Option<&helixrs::market::store::MarketContext>,
) -> Py<PyAny> {
    market
        .and_then(helixrs::market::store::MarketContext::data_source)
        .and_then(|s| crate::sources::source_object(py, s))
        .unwrap_or_else(|| py.None())
}

/// `market` fetching from `source` again, where one travelled with it.
pub(crate) fn reattached(
    market: helixrs::market::store::MarketContext,
    source: Option<&Bound<'_, PyAny>>,
) -> PyResult<helixrs::market::store::MarketContext> {
    match source {
        Some(object) if !object.is_none() => {
            Ok(market.with_data_source(Some(crate::sources::data_source(object)?)))
        }
        _ => Ok(market),
    }
}
