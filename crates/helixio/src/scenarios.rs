//! Market selectors and scenario shifts.

use helixrs::Scenario;
use helixrs::Selector;
use helixrs::Shift;
use helixrs::market::risk::RiskAxis;
use jiff::civil::Date;
use pyo3::prelude::*;

use crate::{selector, value_err};

/// A named perturbation of the market, in the units its quotes are made in.
///
/// A shift is the move of the selected input's **quote**: a continuously
/// compounded zero rate for a discount, projection, repo or security-spread
/// curve, a hazard for a credit curve. Legs apply in order, so two legs on one
/// input compose.
#[pyclass(name = "Scenario", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PyScenario {
    pub(crate) inner: Scenario,
}

/// What a scenario leg moves, as a typed value: built from named parts so an
/// editor completes it and a misspelt part is refused where it is written,
/// before any scenario runs. Every method that takes a selector takes this or
/// its spelling, and `code()` is the spelling `parse` reads back.
#[pyclass(name = "Selector", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PySelector {
    inner: Selector,
}

impl PySelector {
    /// The selector `spelling` names, by the core's own parser: each
    /// constructor composes the spelling the core prints, so the typed form
    /// and the string cannot name different inputs.
    fn spelled(spelling: &str) -> PyResult<Self> {
        Ok(Self {
            inner: selector(spelling)?,
        })
    }

    /// The spelling the core's parser reads back to this selector.
    fn spelling(&self) -> String {
        match &self.inner {
            Selector::Axis(axis) => axis.to_string(),
            other => other.to_string(),
        }
    }
}

#[pymethods]
impl PySelector {
    /// The selector `spelling` names — any selector a scenario takes as a
    /// string, including the ones with no constructor here. Anything else
    /// raises `ValueError` listing the accepted shapes.
    #[staticmethod]
    fn parse(spelling: &str) -> PyResult<Self> {
        Self::spelled(spelling)
    }

    /// Every input on one risk axis: `Selector.axis("rate")`.
    #[staticmethod]
    fn axis(axis: crate::vocab::Named<RiskAxis>) -> PyResult<Self> {
        Self::spelled(&axis.value().to_string())
    }

    /// The discount curve under collateral `key`: `discount(USD)`.
    #[staticmethod]
    fn discount(key: &str) -> PyResult<Self> {
        Self::spelled(&format!("discount({key})"))
    }

    /// The projection curve of `index`: `projection(USD-SOFR)`.
    #[staticmethod]
    fn projection(index: &str) -> PyResult<Self> {
        Self::spelled(&format!("projection({index})"))
    }

    /// The survival curve of the credit `reference`.
    #[staticmethod]
    fn credit(reference: &str) -> PyResult<Self> {
        Self::spelled(&format!("credit({reference})"))
    }

    /// The inflation curve of the price `index`.
    #[staticmethod]
    fn inflation(index: &str) -> PyResult<Self> {
        Self::spelled(&format!("inflation({index})"))
    }

    /// The repo curve under `key`.
    #[staticmethod]
    fn repo(key: &str) -> PyResult<Self> {
        Self::spelled(&format!("repo({key})"))
    }

    /// The security spread curve under `key`.
    #[staticmethod]
    fn security_spread(key: &str) -> PyResult<Self> {
        Self::spelled(&format!("security-spread({key})"))
    }

    /// The quoted FX spot of `base`/`quote`, in the direction written.
    #[staticmethod]
    fn fx(base: &str, quote: &str) -> PyResult<Self> {
        Self::spelled(&format!("fx({base}/{quote})"))
    }

    /// The vol surface of the pair `base`/`quote`.
    #[staticmethod]
    fn fx_vol(base: &str, quote: &str) -> PyResult<Self> {
        Self::spelled(&format!("fx_vol({base}/{quote})"))
    }

    /// The risk reversal of the pair's smile, moved in vol points.
    #[staticmethod]
    fn fx_risk_reversal(base: &str, quote: &str) -> PyResult<Self> {
        Self::spelled(&format!("fx_rr({base}/{quote})"))
    }

    /// The butterfly of the pair's smile, moved in vol points.
    #[staticmethod]
    fn fx_butterfly(base: &str, quote: &str) -> PyResult<Self> {
        Self::spelled(&format!("fx_bf({base}/{quote})"))
    }

    /// The par quotes a rate curve was calibrated from, the curve solved
    /// again from them: `Selector.rate_quotes(Selector.discount("USD"))`.
    /// `curve` is a discount or projection selector, or its spelling.
    #[staticmethod]
    fn rate_quotes(curve: SelectorArg) -> PyResult<Self> {
        Self::spelled(&format!("rate_quotes({})", curve.spelling()))
    }

    /// The CDS quotes the survival curve of `reference` was calibrated from,
    /// the curve solved again from them.
    #[staticmethod]
    fn credit_quotes(reference: &str) -> PyResult<Self> {
        Self::spelled(&format!("credit_quotes({reference})"))
    }

    /// The quoted price of the listed future `contract`.
    #[staticmethod]
    fn future_price(contract: &str) -> PyResult<Self> {
        Self::spelled(&format!("future_price({contract})"))
    }

    /// The selector's spelling, which `parse` reads back to the same value
    /// and every selector argument takes in its place.
    fn code(&self) -> String {
        self.spelling()
    }

    fn __eq__(&self, other: &Self) -> bool {
        self.inner == other.inner
    }

    fn __repr__(&self) -> String {
        format!("Selector({})", self.spelling())
    }
}

/// A selector as a caller states it: its spelling, or the typed value.
pub(crate) enum SelectorArg {
    Spelled(String),
    Typed(Selector, String),
}

impl SelectorArg {
    fn spelling(&self) -> &str {
        match self {
            SelectorArg::Spelled(spelling) | SelectorArg::Typed(_, spelling) => spelling,
        }
    }

    fn resolved(self) -> PyResult<Selector> {
        match self {
            SelectorArg::Spelled(spelling) => selector(&spelling),
            SelectorArg::Typed(selector, _) => Ok(selector),
        }
    }
}

impl<'py> FromPyObject<'_, 'py> for SelectorArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(typed) = ob.cast::<PySelector>() {
            let typed = typed.get();
            return Ok(SelectorArg::Typed(typed.inner.clone(), typed.spelling()));
        }
        ob.extract().map(SelectorArg::Spelled)
    }
}

impl From<&str> for SelectorArg {
    fn from(spelling: &str) -> Self {
        SelectorArg::Spelled(spelling.to_owned())
    }
}

impl PyScenario {
    fn extended(
        &self,
        selector: SelectorArg,
        shift: Shift,
        shift_type: Option<crate::vocab::Named<helixrs::ShiftType>>,
    ) -> PyResult<Self> {
        let selector = selector.resolved()?;
        let scenario = self.inner.clone();
        Ok(Self {
            inner: match shift_type {
                Some(t) => scenario.with_shift_type(selector, shift, t.value()),
                None => scenario.with(selector, shift),
            },
        })
    }
}

#[pymethods]
impl PyScenario {
    fn __repr__(&self) -> String {
        format!("Scenario({:?}, {} legs)", self.inner.label, self.__len__())
    }

    /// A scenario with no legs, reported under `label`.
    #[new]
    pub(crate) fn new(label: &str) -> Self {
        Self {
            inner: Scenario::new(label),
        }
    }

    /// Every rate curve's zero rate moved by `shift`, reported under `label`.
    ///
    /// Discount and projection curves both: the scenario
    /// `Scenario(label).shift("rate", shift)`.
    #[staticmethod]
    pub(crate) fn parallel(label: &str, shift: f64) -> Self {
        Self {
            inner: Scenario::parallel(label, shift),
        }
    }

    /// This scenario with `amount` added to every quote `selector` admits —
    /// an axis name (`"rate"`, `"credit"`), a curve (`"projection(USD-SOFR)"`),
    /// a surface, an FX smile's shape (`"fx_rr(EUR/USD)"`, `"fx_bf(EUR/USD)"`,
    /// moved in vol points), or a CMS spread correlation
    /// (`"cms_spread_correlation(EUR-EURIBOR-6M-IRS-10Y/EUR-EURIBOR-6M-IRS-2Y)"`,
    /// moved absolutely). `shift_type` (`"relative"` or `"absolute"`) asks
    /// for the other move
    /// where an input has one — a vol in vol points; unset, each input keeps
    /// its own convention.
    #[pyo3(signature = (selector, amount, *, shift_type = None))]
    pub(crate) fn shift(
        &self,
        selector: SelectorArg,
        amount: f64,
        shift_type: Option<crate::vocab::Named<helixrs::ShiftType>>,
    ) -> PyResult<Self> {
        self.extended(selector, Shift::Parallel(amount), shift_type)
    }

    /// This scenario with a slope leg: `level + per_year·(τ − pivot_years)`,
    /// τ in years from the curve's own reference date — or, for a vol or a
    /// CMS spread correlation term structure, the node's expiry in years
    /// Act/365F (a flat correlation mark takes a parallel shift only).
    #[pyo3(signature = (selector, level, per_year, pivot_years, *, shift_type = None))]
    pub(crate) fn slope(
        &self,
        selector: SelectorArg,
        level: f64,
        per_year: f64,
        pivot_years: f64,
        shift_type: Option<crate::vocab::Named<helixrs::ShiftType>>,
    ) -> PyResult<Self> {
        self.extended(
            selector,
            Shift::Slope {
                level,
                per_year,
                pivot_years,
            },
            shift_type,
        )
    }

    /// This scenario with a bucket leg: `amount` at the pillars — or, for a
    /// vol or a CMS spread correlation term structure, the expiries — between
    /// `start` and `end`, and nothing outside them.
    #[pyo3(signature = (selector, start, end, amount, *, shift_type = None))]
    pub(crate) fn bucket(
        &self,
        selector: SelectorArg,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        amount: f64,
        shift_type: Option<crate::vocab::Named<helixrs::ShiftType>>,
    ) -> PyResult<Self> {
        self.extended(
            selector,
            Shift::Bucket {
                from: start,
                to: end,
                shift: amount,
            },
            shift_type,
        )
    }

    /// This scenario with a tent leg: `amount` at `peak`, falling linearly to
    /// nothing at `left` and at `right`; a missing corner holds `amount` flat
    /// on its side. One bucket of a triangular sensitivity ladder.
    #[pyo3(signature = (selector, peak, amount, *, left = None, right = None, shift_type = None))]
    fn tent(
        &self,
        selector: SelectorArg,
        #[pyo3(from_py_with = crate::dates_arg::date)] peak: Date,
        amount: f64,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] left: Option<Date>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] right: Option<Date>,
        shift_type: Option<crate::vocab::Named<helixrs::ShiftType>>,
    ) -> PyResult<Self> {
        if left.is_some_and(|l| l >= peak) || right.is_some_and(|r| r <= peak) {
            return Err(value_err(
                "a tent's left corner is before its peak and its right after",
            ));
        }
        self.extended(
            selector,
            Shift::Tent {
                left,
                peak,
                right,
                shift: amount,
            },
            shift_type,
        )
    }

    /// This scenario moving FX-implied curves' spots with every FX leg and
    /// holding their outrights, so an FX shock's P&L is the one the AD FX
    /// delta predicts. By default the implied curves' rates are held instead.
    fn holding_outrights(&self) -> Self {
        Self {
            inner: self.inner.clone().holding_outrights(),
        }
    }

    /// What a report keys this scenario's row by.
    fn label(&self) -> String {
        self.inner.label.clone()
    }

    /// How many legs the scenario carries.
    fn __len__(&self) -> usize {
        self.inner.legs.len()
    }
}
