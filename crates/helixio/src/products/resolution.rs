//! Template lookup, family checks and dated credit references.

use crate::value_err;
use helixrs::IndexCreditDefaultSwap;
use helixrs::statics::templates::AnyTemplate;
use helixrs::statics::templates::credit::{CreditIndexFamily, CreditIndexTemplate, cds_standard};
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// The registry's own spelling of `code` — the `'static` code a template
/// source names — or the empty string where it is not registered, which the
/// caller has already refused.
pub(crate) fn registered_code(code: &str) -> &'static str {
    helixrs::statics::templates::registry::codes()
        .into_iter()
        .map(|(_, _, registered)| registered)
        .find(|registered| registered.eq_ignore_ascii_case(code.trim()))
        .unwrap_or("")
}

/// The registered template under `code`, or a refusal naming the registered codes.
pub(crate) fn template(code: &str) -> PyResult<AnyTemplate> {
    // The refusal text is the core's: the code and the registered codes.
    helixrs::template(code).map_err(|e| PyValueError::new_err(e.to_string()))
}

pub(crate) fn family_of(template: &AnyTemplate) -> &'static str {
    template.family()
}

/// The stated contract dates of a verb with two forms: `None` for the
/// derived form, the dates when every one is stated. Giving both forms, or
/// only some of the stated dates, is refused naming them.
pub(super) fn stated_dates<const N: usize>(
    verb: &str,
    derived: bool,
    derived_names: &str,
    stated: [(&str, Option<Date>); N],
) -> PyResult<Option<[Date; N]>> {
    let names = stated
        .iter()
        .map(|(n, _)| *n)
        .collect::<Vec<_>>()
        .join(", ");
    if stated.iter().all(|(_, d)| d.is_none()) {
        return Ok(None);
    }
    if derived {
        return Err(PyValueError::new_err(format!(
            "{verb} takes {derived_names} or the stated dates {names}, not both"
        )));
    }
    let missing: Vec<&str> = stated
        .iter()
        .filter(|(_, d)| d.is_none())
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(PyValueError::new_err(format!(
            "{verb}'s stated form takes {names}; missing {}",
            missing.join(", ")
        )));
    }
    Ok(Some(stated.map(|(_, d)| d.expect("checked above"))))
}

pub(crate) fn wrong_family(code: &str, found: &AnyTemplate, wanted: &str) -> PyErr {
    PyValueError::new_err(format!(
        "{code} is a {} template, not a {wanted}",
        family_of(found)
    ))
}

/// A swap's end as Python spells it: a termination **date**, or a forward
/// tenor such as `"5Y"` or `"2Y2Y"` that dates the swap from the template's
/// spot on the valuation date given in the first argument.
#[derive(FromPyObject)]
pub(crate) enum PyTermination {
    Date(Date),
    Tenor(String),
}

/// What a single-name credit builder references: a full
/// `ENTITY/SENIORITY/DOCCLAUSE` spelling as given, or a bare entity on the
/// template's standard tier and clause — the template, not the identity,
/// carries the default. Where the contract's `currency` is known, the
/// market's own key `ENTITY/SENIORITY/DOCCLAUSE/CCY` is accepted too, so one
/// curve has one spelling; its currency must be the contract's.
pub(crate) fn reference_on(
    template: &helixrs::statics::templates::credit::CdsTemplate,
    spelling: &str,
    currency: Option<helixrs::Currency>,
) -> PyResult<helixrs::ReferenceEntity> {
    if let (Some(contract), 3) = (currency, spelling.matches('/').count()) {
        return match crate::credit_id(spelling)? {
            helixrs::CreditCurveId::Name {
                reference,
                currency: quoted,
            } if quoted == contract => Ok(reference),
            helixrs::CreditCurveId::Name {
                currency: quoted, ..
            } => Err(value_err(format!(
                "{spelling} keys a curve quoted in {quoted}, and the contract is in {contract}"
            ))),
            helixrs::CreditCurveId::Index(_) => Err(value_err(format!(
                "{spelling} names an index, and a single-name contract references an entity"
            ))),
        };
    }
    template.reference(spelling).map_err(value_err)
}

/// A basket or pool constituent's market key: a full identity as given, or a
/// bare entity on `template`'s standard tier and clause in `currency`.
pub(crate) fn credit_on(
    template: &helixrs::statics::templates::credit::CdsTemplate,
    spelling: &str,
    currency: helixrs::Currency,
) -> PyResult<helixrs::CreditCurveId> {
    if spelling.contains('/') || spelling.parse::<helixrs::CreditIndexId>().is_ok() {
        crate::credit_id(spelling)
    } else {
        Ok(reference_on(template, spelling, Some(currency))?.in_currency(currency))
    }
}

/// An index's constituents as `(reference, weight)` pairs: each name a full
/// `ENTITY/SENIORITY/DOCCLAUSE` spelling as given, or a bare entity on the
/// family's standard tier and clause.
pub(crate) fn constituents_on(
    template: &helixrs::statics::templates::credit::CdsTemplate,
    constituents: Vec<(String, f64)>,
) -> PyResult<Vec<(helixrs::ReferenceEntity, f64)>> {
    constituents
        .into_iter()
        .map(|(name, weight)| Ok((reference_on(template, &name, None)?, weight)))
        .collect()
}

/// The CDS conventions an index's constituents trade under, from the index
/// contract's family; the standard template where the contract names none.
pub(super) fn constituent_template(
    index: &IndexCreditDefaultSwap,
) -> helixrs::statics::templates::credit::CdsTemplate {
    index
        .index()
        .and_then(|i| credit_index(&i.family).ok())
        .map_or_else(cds_standard, |t| t.cds)
}

/// The credit index family by name.
pub(crate) fn credit_index(family: &str) -> PyResult<CreditIndexTemplate> {
    family
        .parse::<CreditIndexFamily>()
        .map(CreditIndexFamily::template)
        .map_err(value_err)
}
