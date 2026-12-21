//! Named records: a structured input taken as a dict keyed by field name.
//!
//! A positional tuple makes the caller remember an order the signature never
//! shows. A record names each field, refuses a key it does not know and names
//! the one it misses, so a row reads the same where it is written and where
//! it is refused.

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

/// One named record being read: `what` it is, for the refusals, and its dict.
pub(crate) struct Record<'py> {
    what: &'static str,
    dict: Bound<'py, PyDict>,
}

/// The keys a record takes, as its refusals spell them.
fn spelled(required: &[&str], optional: &[&str]) -> String {
    let quote = |keys: &[&str]| {
        keys.iter()
            .map(|k| format!("{k:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if optional.is_empty() {
        quote(required)
    } else {
        format!("{} and optionally {}", quote(required), quote(optional))
    }
}

impl<'py> Record<'py> {
    /// `value` as the record `what`, holding every `required` key and no key
    /// outside `required` and `optional`.
    ///
    /// # Errors
    /// `TypeError` for anything but a dict, a tuple included; `ValueError`
    /// naming an unknown key or a missing one.
    pub(crate) fn of(
        value: &Bound<'py, PyAny>,
        what: &'static str,
        required: &[&str],
        optional: &[&str],
    ) -> PyResult<Self> {
        let Ok(dict) = value.cast::<PyDict>() else {
            return Err(PyTypeError::new_err(format!(
                "{what} is a dict with keys {}, not a {}",
                spelled(required, optional),
                value.get_type().name()?
            )));
        };
        for key in dict.keys() {
            let name: String = key.extract().map_err(|_| {
                PyTypeError::new_err(format!(
                    "{what} is keyed by field name: its keys are {}",
                    spelled(required, optional)
                ))
            })?;
            if !required.contains(&name.as_str()) && !optional.contains(&name.as_str()) {
                return Err(PyValueError::new_err(format!(
                    "{what} has no key {name:?}: its keys are {}",
                    spelled(required, optional)
                )));
            }
        }
        for key in required {
            if dict.get_item(key)?.is_none() {
                return Err(PyValueError::new_err(format!(
                    "{what} states no {key:?}: its keys are {}",
                    spelled(required, optional)
                )));
            }
        }
        Ok(Self {
            what,
            dict: dict.clone(),
        })
    }

    /// A `TypeError` from reading `key`, naming the record and the field; any
    /// other error is the field's own and is left as it is.
    fn named(&self, key: &str, error: PyErr) -> PyErr {
        Python::attach(|py| {
            if error.is_instance_of::<PyTypeError>(py) {
                PyTypeError::new_err(format!("{}'s {key:?}: {}", self.what, error.value(py)))
            } else {
                error
            }
        })
    }

    /// The required field `key`, read by `read`.
    pub(crate) fn field<T>(
        &self,
        key: &str,
        read: impl FnOnce(&Bound<'py, PyAny>) -> PyResult<T>,
    ) -> PyResult<T> {
        let value = self
            .dict
            .get_item(key)?
            .ok_or_else(|| PyValueError::new_err(format!("{} states no {key:?}", self.what)))?;
        read(&value).map_err(|e| self.named(key, e))
    }

    /// The optional field `key`, read by `read`; absent and `None` alike are
    /// `None`.
    pub(crate) fn optional<T>(
        &self,
        key: &str,
        read: impl FnOnce(&Bound<'py, PyAny>) -> PyResult<T>,
    ) -> PyResult<Option<T>> {
        match self.dict.get_item(key)? {
            Some(value) if !value.is_none() => {
                read(&value).map(Some).map_err(|e| self.named(key, e))
            }
            _ => Ok(None),
        }
    }
}
