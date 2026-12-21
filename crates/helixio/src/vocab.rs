//! How a closed vocabulary crosses the boundary as a typed value.
//!
//! Every convention a caller names — a business-day convention, a frequency, a
//! day count — is a closed set in the core, parsed by the core's own `FromStr`.
//! The string has always crossed; this module lets the *value* cross beside it,
//! so a notebook can complete `Frequency.SemiAnnual` where it typed
//! `"SemiAnnual"`, without taking the string away from anyone.
//!
//! Two pieces, and a rule between them:
//!
//! - [`Crossing`] says which Python class a core vocabulary reaches Python as,
//!   and how a value of that class and a spelling each become the core value.
//! - [`Named`] is the parameter type an entry point declares. Its
//!   `FromPyObject` accepts the class or the string, and refuses anything else
//!   naming both, so the two accepted forms are visible to pyo3, to the stub
//!   and to the reader of the signature.
//!
//! The rule: the class is a *spelling* of the core value, never a second
//! vocabulary. A member's `code()` is the string the parser would have taken,
//! and the parser and the class agree because both are generated from the
//! core's declaration. Nothing here restates an accepted list.
//!
//! [`simple_vocabulary!`] generates the class for a vocabulary that carries no
//! payload. A vocabulary that does — a frequency of `n` days, a roll on the
//! `n`th — is a frozen value class written by hand on the same template, in
//! the module that owns it.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// A core vocabulary that reaches Python as a class.
pub(crate) trait Crossing: Sized {
    /// The Python class a value of this vocabulary crosses as.
    type Py: for<'a, 'py> FromPyObject<'a, 'py>;
    /// The vocabulary, named for a refusal: "a business-day convention".
    const LABEL: &'static str;
    /// The class, named for a refusal: "BusinessDayConvention".
    const CLASS: &'static str;
    /// The core value a class instance carries. Fallible for the one case
    /// where a class value has no reading in the target — `Frequency.Once`
    /// where a recurring period is wanted.
    fn from_class(value: Self::Py) -> PyResult<Self>;
    /// The core value a spelling names, with the core's own rejection.
    fn from_spelling(spelling: &str) -> PyResult<Self>;
    /// The core value another class carries where the vocabulary takes one
    /// beside its own — a frequency slot takes a `Period` — or `None`.
    fn from_other(_ob: &Bound<'_, PyAny>) -> Option<Self> {
        None
    }
}

/// A vocabulary value as a Python caller names it: the class, or its spelling.
///
/// An extractable newtype rather than a `&Bound<PyAny>` parameter, for one
/// reason: a `&Bound` can only be built while holding the GIL, and the crate's
/// own Rust tests call these entry points directly with no `Python` token.
/// This keeps the two accepted forms visible to pyo3 **and** leaves a Rust
/// caller able to state one — [`Named::parsed`] — without a typed sibling per
/// entry point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Named<T>(pub(crate) T);

impl<T: Crossing> Named<T> {
    /// The core value this names.
    pub(crate) fn value(self) -> T {
        self.0
    }

    /// A value a Rust caller states directly.
    ///
    /// # Panics
    /// If `spelling` is not in the vocabulary — a caller in this crate writes
    /// the spelling itself, so a bad one is a bug rather than input.
    pub(crate) fn parsed(spelling: &str) -> Self {
        match T::from_spelling(spelling) {
            Ok(value) => Named(value),
            Err(e) => panic!("{spelling:?} is not {}: {e}", T::LABEL),
        }
    }
}

impl<'py, T: Crossing> FromPyObject<'_, 'py> for Named<T> {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(spelling) = ob.extract::<String>() {
            return T::from_spelling(&spelling).map(Named);
        }
        if let Ok(value) = ob.extract::<T::Py>() {
            return T::from_class(value).map(Named);
        }
        if let Some(value) = T::from_other(&ob) {
            return Ok(Named(value));
        }
        let got = ob
            .get_type()
            .name()
            .map_or_else(|_| "an object".to_owned(), |n| n.to_string());
        Err(PyValueError::new_err(format!(
            "{} is a {} or its spelling as a string; got {got}",
            T::LABEL,
            T::CLASS,
        )))
    }
}

/// `text` under a Python format `spec`, as `str` formats it: what lets a
/// member pad in an f-string (`f"{member:<10}"`).
pub(crate) fn format_spelling(py: Python<'_>, text: &str, spec: &str) -> PyResult<String> {
    pyo3::types::PyString::new(py, text)
        .call_method1("__format__", (spec,))?
        .extract()
}

/// A core vocabulary with no payload, crossing as a pyo3 simple enum.
///
/// One member per listed Rust variant, spelled as the variant unless renamed
/// with `=> "Name"` (a Rust `None` cannot be spelled `Class.None` in Python).
/// The member `repr`s as `Class.Member`, `str`s as its `code()`, compares
/// equal to itself and to its integer discriminant only, and hashes. The class
/// lists its members with `members()` and builds one from a spelling with
/// `parse()`, both reading the same declaration as the parser. A trailing
/// `; methods { … }` block adds the methods one class carries beyond those.
macro_rules! simple_vocabulary {
    (
        $(#[$doc:meta])*
        $py:ident, $core:path, $name:literal, $module:literal, $label:literal;
        $( $variant:ident $(=> $rename:literal)? ),+ $(,)?
        $(; methods { $($extra:tt)* })?
    ) => {
        $(#[$doc])*
        #[pyclass(eq, eq_int, frozen, hash, name = $name, module = $module, from_py_object)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub(crate) enum $py {
            $( $(#[pyo3(name = $rename)])? $variant, )+
        }

        impl From<$py> for $core {
            fn from(value: $py) -> Self {
                match value { $( $py::$variant => <$core>::$variant, )+ }
            }
        }

        impl From<$core> for $py {
            fn from(value: $core) -> Self {
                match value {
                    $( <$core>::$variant => $py::$variant, )+
                    // A `#[non_exhaustive]` core enum needs the arm; for a
                    // closed one it is unreachable, and a variant the class
                    // does not name is a bug in the class, not input.
                    #[allow(unreachable_patterns)]
                    other => unreachable!("{} has no member for {other:?}", $name),
                }
            }
        }

        /// A member prints as its code, as `str()` does in Python.
        impl std::fmt::Display for $py {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", <$core>::from(*self).code())
            }
        }

        impl $py {
            /// The member's Python spelling.
            fn member(self) -> &'static str {
                match self {
                    $( $py::$variant => $crate::vocab::simple_vocabulary!(@name $variant $(, $rename)?), )+
                }
            }
        }

        #[allow(
            clippy::trivially_copy_pass_by_ref,
            reason = "pyo3 receives a method's `self` by reference; the enum is Copy for the caller's sake, not for this one"
        )]
        #[pymethods]
        impl $py {
            /// The member a spelling names, as `parse` reads it.
            #[new]
            fn new(spelling: &str) -> PyResult<Self> {
                Self::parse(spelling)
            }

            fn __repr__(&self) -> String {
                format!("{}.{}", $name, self.member())
            }

            fn __str__(&self) -> String {
                self.code()
            }

            /// A member formats as its code does, so `f"{member:<10}"`
            /// pads the spelling.
            fn __format__(&self, py: Python<'_>, spec: &str) -> PyResult<String> {
                $crate::vocab::format_spelling(py, &self.code(), spec)
            }

            /// The core's canonical code — the string the parser would take.
            fn code(&self) -> String {
                <$core>::from(*self).code().to_string()
            }

            /// Every member, in the core's declaration order.
            #[staticmethod]
            fn members() -> Vec<$py> {
                <$core>::members().iter().copied().map(Into::into).collect()
            }

            /// The member a spelling names — any string the core's parser
            /// takes — or `ValueError` listing the accepted spellings.
            #[staticmethod]
            fn parse(spelling: &str) -> PyResult<$py> {
                <$core as $crate::vocab::Crossing>::from_spelling(spelling).map(Into::into)
            }

            $($($extra)*)?
        }

        impl $crate::vocab::Crossing for $core {
            type Py = $py;
            const LABEL: &'static str = $label;
            const CLASS: &'static str = $name;
            fn from_class(value: $py) -> PyResult<Self> {
                Ok(value.into())
            }
            fn from_spelling(spelling: &str) -> PyResult<Self> {
                spelling.parse().map_err($crate::value_err)
            }
        }
    };
    (@name $variant:ident) => { stringify!($variant) };
    (@name $variant:ident, $rename:literal) => { $rename };
}
pub(crate) use simple_vocabulary;

/// The side a swap-like product was booked on, which the caller must state.
///
/// The parameter is optional in the signature only so that leaving it out is
/// refused here, in words, rather than by the interpreter naming the
/// parameter alone: a swap booked on a side nobody chose prices the wrong
/// direction without complaint.
pub(crate) fn stated_side(
    side: Option<Named<helixrs::Side>>,
    product: &str,
) -> PyResult<helixrs::Side> {
    side.map(Named::value).ok_or_else(|| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "{product} needs a side: \"payer\" pays the fixed rate, \"receiver\" receives it"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use helixrs::BusinessDayConvention;

    #[test]
    fn a_rust_caller_states_a_value_by_its_spelling() {
        let named = Named::<BusinessDayConvention>::parsed("ModFollowing");
        assert_eq!(named.value(), BusinessDayConvention::ModifiedFollowing);
    }

    #[test]
    #[should_panic(expected = "is not a business-day convention")]
    fn a_rust_caller_who_misspells_has_a_bug() {
        let _ = Named::<BusinessDayConvention>::parsed("Sideways");
    }

    #[test]
    fn the_extractor_takes_the_class_or_the_string_and_refuses_the_rest() {
        Python::initialize();
        Python::attach(|py| {
            let class = Py::new(py, crate::calendars::PyBusinessDayConvention::Following)
                .unwrap()
                .into_bound(py)
                .into_any();
            let from_class: Named<BusinessDayConvention> = class.extract().unwrap();
            assert_eq!(from_class.value(), BusinessDayConvention::Following);

            let spelled = pyo3::types::PyString::new(py, "following").into_any();
            let from_string: Named<BusinessDayConvention> = spelled.extract().unwrap();
            assert_eq!(from_string.value(), BusinessDayConvention::Following);

            let wrong = crate::to_python(py, 15i32)
                .expect("convert test input")
                .into_bound(py);
            let err = wrong
                .extract::<Named<BusinessDayConvention>>()
                .expect_err("an int names no convention");
            let message = err.to_string();
            assert!(message.contains("BusinessDayConvention"), "{message}");
            assert!(message.contains("string"), "{message}");
            assert!(message.contains("int"), "{message}");
        });
    }

    #[test]
    fn a_class_lists_its_members_and_parses_a_spelling() {
        Python::initialize();
        Python::attach(|py| {
            let class = py.get_type::<crate::calendars::PyBusinessDayConvention>();
            let members: Vec<crate::calendars::PyBusinessDayConvention> =
                class.call_method0("members").unwrap().extract().unwrap();
            assert_eq!(members.len(), 7);
            assert_eq!(
                members[0],
                crate::calendars::PyBusinessDayConvention::Following
            );
            let parsed: crate::calendars::PyBusinessDayConvention = class
                .call_method1("parse", ("MODFOLLOWING",))
                .unwrap()
                .extract()
                .unwrap();
            assert_eq!(
                parsed,
                crate::calendars::PyBusinessDayConvention::ModifiedFollowing
            );
            let err = class
                .call_method1("parse", ("Sideways",))
                .unwrap_err()
                .to_string();
            assert!(err.contains("MODFOLLOWING"), "{err}");
        });
    }

    #[test]
    fn a_member_reprs_as_its_address_and_codes_as_the_core() {
        Python::initialize();
        Python::attach(|py| {
            let member = Py::new(py, crate::calendars::PyBusinessDayConvention::Unadjusted)
                .unwrap()
                .into_bound(py)
                .into_any();
            let repr: String = member.repr().unwrap().extract().unwrap();
            assert_eq!(repr, "BusinessDayConvention.Unadjusted");
            let code: String = member.call_method0("code").unwrap().extract().unwrap();
            assert_eq!(code, "NONE");
            let is_str: bool = member
                .rich_compare("NONE", pyo3::basic::CompareOp::Eq)
                .unwrap()
                .is_truthy()
                .unwrap();
            assert!(!is_str, "a member is not its string");
        });
    }
}
