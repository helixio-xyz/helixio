//! Profit and loss reports, attribution and reconciliation.

use helixrs::ExplainReport;
use helixrs::PredictedPnl;
use helixrs::Reconciliation;
use helixrs::ResetPnl;
use helixrs::market::frame::Column;
use helixrs::market::risk::RiskAxis;
use jiff::civil::Date;
use pyo3::prelude::*;

use crate::{PyBook, PyMarket, axis_name, pnl_err, records};

// --- P&L attribution ---------------------------------------------------------------

/// The predicted explain: first order from risk plus one directional
/// second-order pass.
#[pyclass(name = "PredictedPnl", frozen, module = "helixio.risk", from_py_object)]
#[derive(Clone)]
pub struct PyPredictedPnl {
    pub(crate) inner: PredictedPnl,
}

#[pymethods]
impl PyPredictedPnl {
    fn __repr__(&self) -> String {
        format!(
            "PredictedPnl(actual={:.2}, first_order={:.2}, quadratic={:.2}, residual={:.2})",
            self.actual(),
            self.first_order(),
            self.quadratic(),
            self.residual()
        )
    }

    /// Each market input's contribution, `(input, risk × move)`.
    pub(crate) fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.records())
    }

    /// The rows summed by axis, `(axis, contribution)`; `None` for an input
    /// on no axis.
    fn by_axis(&self) -> records::PyRecords {
        let rows: Vec<(String, f64)> = self
            .inner
            .by_axis()
            .into_iter()
            .map(|(a, v)| (axis_name(a).unwrap_or_default(), v))
            .collect();
        records::PyRecords::new(records::labelled_records("axis", "value", &rows))
    }

    /// The sum of the first-order rows.
    pub(crate) fn first_order(&self) -> f64 {
        self.inner.first_order()
    }

    /// The one-pass second-order term along the move.
    pub(crate) fn quadratic(&self) -> f64 {
        self.inner.quadratic
    }

    /// The quadratic's own-gamma terms, `(axis, value)` per axis group that
    /// moved, an empty axis for the inputs on no axis: `½ d_aᵀ H d_a` from one
    /// second-order pass along the move restricted to the group.
    fn own_gamma(&self) -> records::PyRecords {
        let rows: Vec<(String, f64)> = self
            .inner
            .gamma
            .own
            .iter()
            .map(|(a, v)| (axis_name(*a).unwrap_or_default(), *v))
            .collect();
        records::PyRecords::new(records::labelled_records("axis", "value", &rows))
    }

    /// The quadratic's cross-gamma terms, `(axis, other, value)` per pair of
    /// moved groups, one symmetric number each: `d_aᵀ H d_b`, by the
    /// polarisation identity from the passes along each group and along both.
    fn cross_gamma(&self) -> records::PyRecords {
        let cross = &self.inner.gamma.cross;
        records::PyRecords::new(vec![
            (
                "axis",
                Column::Text(
                    cross
                        .iter()
                        .map(|(a, _, _)| axis_name(*a).unwrap_or_default())
                        .collect(),
                ),
            ),
            (
                "other",
                Column::Text(
                    cross
                        .iter()
                        .map(|(_, b, _)| axis_name(*b).unwrap_or_default())
                        .collect(),
                ),
            ),
            (
                "value",
                Column::Number(cross.iter().map(|(_, _, v)| *v).collect()),
            ),
        ])
    }

    /// `quadratic` less the own and cross terms: round-off, reported as a
    /// health check of the split.
    fn gamma_closure(&self) -> f64 {
        self.inner.gamma.closure
    }

    /// The reset step: the exact revaluation from each new print's forecast
    /// to the print, for the prints `after` holds and `before` does not; zero
    /// when there are none. `resets + first_order + quadratic + residual` is
    /// `actual`.
    fn resets(&self) -> f64 {
        self.inner.resets
    }

    /// The value before the move.
    fn before(&self) -> f64 {
        self.inner.before
    }

    /// The value after the move.
    fn after(&self) -> f64 {
        self.inner.after
    }

    /// `after − before`.
    pub(crate) fn actual(&self) -> f64 {
        self.inner.actual()
    }

    /// What first and second order together leave unexplained.
    pub(crate) fn residual(&self) -> f64 {
        self.inner.residual
    }
}

/// The step-revaluation explain: the prints that became known first, then one
/// leg per axis in order, telescoping exactly from the value before to the
/// value after.
#[pyclass(
    name = "ExplainReport",
    frozen,
    module = "helixio.risk",
    from_py_object
)]
#[derive(Clone)]
pub struct PyExplainReport {
    pub(crate) inner: ExplainReport,
}

#[pymethods]
impl PyExplainReport {
    fn __repr__(&self) -> String {
        format!(
            "ExplainReport(actual={:.2}, explained={:.2}, order=[{}])",
            self.actual(),
            self.explained(),
            self.order().join(", ")
        )
    }

    /// The legs, `(axis, contribution)`: across days `cash` and `carry`
    /// first, then `resets` where the ending market publishes prints the
    /// starting one lacks, then the axes, and last the empty-axis leg, what
    /// no axis explains.
    pub(crate) fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.records())
    }

    /// The axis order the legs were taken in.
    pub(crate) fn order(&self) -> Vec<String> {
        self.inner.order.iter().map(ToString::to_string).collect()
    }

    /// The value before the move.
    fn before(&self) -> f64 {
        self.inner.before
    }

    /// The value after the move.
    fn after(&self) -> f64 {
        self.inner.after
    }

    /// The cash paid between the two dates; zero within one day.
    fn cash(&self) -> f64 {
        self.inner.cash
    }

    /// `after − before + cash`.
    fn actual(&self) -> f64 {
        self.inner.actual()
    }

    /// The sum of the legs.
    pub(crate) fn explained(&self) -> f64 {
        self.inner.explained()
    }
}

/// A book's carry and roll to a horizon: `cash`, `carry`, `roll` and
/// `total`, each in money and in bp of the book's DV01, with the inputs held
/// at today's values and those assumed.
#[pyclass(
    name = "CarryRollReport",
    frozen,
    module = "helixio.risk",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCarryRollReport {
    pub(crate) inner: helixrs::CarryRollReport,
}

#[pymethods]
impl PyCarryRollReport {
    fn __repr__(&self) -> String {
        use helixrs::CarryRollLeg as L;
        format!(
            "CarryRollReport(horizon={}, cash={:.2}, carry={:.2}, roll={:.2}, total={:.2})",
            self.inner.horizon,
            self.inner.amount(L::Cash),
            self.inner.amount(L::Carry),
            self.inner.amount(L::Roll),
            self.inner.amount(L::Total)
        )
    }

    /// The legs as a table: `leg` (`cash`, `carry`, `roll`, `total`),
    /// `value` in the reporting currency, and `bp`, the value over the
    /// magnitude of the book's DV01 — NaN where the book has none.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.records())
    }

    /// The money amount of `leg`: `"cash"`, `"carry"`, `"roll"` or `"total"`.
    fn amount(&self, leg: crate::vocab::Named<helixrs::CarryRollLeg>) -> f64 {
        self.inner.amount(leg.value())
    }

    /// `leg` in basis points of the book's DV01, or `None` where the book
    /// has no DV01.
    fn bp(&self, leg: crate::vocab::Named<helixrs::CarryRollLeg>) -> Option<f64> {
        self.inner.bp(leg.value())
    }

    /// The market's date.
    fn as_of(&self) -> Date {
        self.inner.as_of
    }

    /// The horizon, as a date.
    fn horizon(&self) -> Date {
        self.inner.horizon
    }

    /// The currency every value is in; `None` for an empty book.
    fn currency(&self) -> Option<String> {
        self.inner.currency.map(|c| c.to_string())
    }

    /// The book's DV01 today, money per basis point, signed as the risk pass
    /// reports it.
    fn dv01(&self) -> f64 {
        self.inner.dv01
    }

    /// The inputs held at today's values at the horizon, by identity.
    fn held(&self) -> Vec<String> {
        self.inner.held.clone()
    }

    /// The inputs assumed rather than read, such as
    /// `"repo(ZAR) = discount(ZAR) + 15bp flat"`.
    fn assumed(&self) -> Vec<String> {
        self.inner.assumed.clone()
    }
}

/// The two explains aligned by axis.
#[pyclass(
    name = "Reconciliation",
    frozen,
    module = "helixio.risk",
    from_py_object
)]
#[derive(Clone)]
pub struct PyReconciliation {
    inner: Reconciliation,
}

#[pymethods]
impl PyReconciliation {
    fn __repr__(&self) -> String {
        format!(
            "Reconciliation(total_difference={:.2})",
            self.total_difference()
        )
    }

    /// `(axis, predicted, explained, difference, own_gamma, cross_gamma,
    /// residual)` per leg: the first-order term from risk, the ladder's leg,
    /// the leg less the prediction, and that difference decomposed into the
    /// leg's own gamma, its cross gamma with the axes moved before it, and
    /// the residual the two leave. The `resets` row, present when a print
    /// became known, has both terms equal to the reset step and the three
    /// decomposed terms zero.
    pub(crate) fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.records())
    }

    /// The sum of the rows' differences.
    pub(crate) fn total_difference(&self) -> f64 {
        self.inner.total_difference()
    }

    /// The sum of the rows' residuals: the prediction's closure plus residual
    /// within round-off.
    fn total_residual(&self) -> f64 {
        self.inner.total_residual()
    }
}

/// The reset step read per print: what each print the ending market holds and
/// the starting market does not made against the forecast it replaced.
#[pyclass(name = "ResetPnl", frozen, module = "helixio.risk", from_py_object)]
#[derive(Clone)]
pub struct PyResetPnl {
    pub(crate) inner: ResetPnl,
}

#[pymethods]
impl PyResetPnl {
    fn __repr__(&self) -> String {
        format!(
            "ResetPnl(prints={}, total={:.2})",
            self.inner.rows.len(),
            self.inner.total
        )
    }

    /// One row per print published or restated, in date order: `index`,
    /// `date`, `forecast` (what the print replaced — the index's own forecast
    /// off the starting market's projection curve, at the curve's reference
    /// date where the print is dated before it, or the value the starting
    /// market held for a restated print), `print`, `move_bp`, `risk_bp` (the
    /// book's sensitivity to the print on the ending market, per basis point)
    /// and `pnl`, the exact revaluation from the forecast to the print with
    /// the earlier prints already published.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.records())
    }

    /// The book's value with each print standing at the forecast it
    /// replaced: what the book carried while the prints were projected.
    fn before(&self) -> f64 {
        self.inner.before
    }

    /// The book's value with every print published.
    fn after(&self) -> f64 {
        self.inner.after
    }

    /// The step itself, `after − before`, which the rows' `pnl` sum to and
    /// the explain's `resets` leg carries.
    fn total(&self) -> f64 {
        self.inner.total
    }
}

/// The reset P&L of `book` from `start` to `end`: one row per print `end`
/// holds and `start` does not, or holds at another value, each the exact
/// revaluation from the forecast it replaced to the print, beside the move
/// and the book's sensitivity to it.
///
/// Raises `ValueError` where the two markets are valued on different days, or
/// differ by anything other than the prints.
///
/// The reading between two **markets** the caller holds, with no IO.
/// `Book.reset_pnl(start, end)` reads the same step off the market the
/// book carries, fetching the later print itself.
#[pyfunction]
pub(crate) fn reset_pnl(
    py: Python<'_>,
    book: &PyBook,
    start: &PyMarket,
    end: &PyMarket,
) -> PyResult<PyResetPnl> {
    let (b, m0, m1) = (&book.inner, &start.inner, &end.inner);
    let inner = py
        .detach(|| helixrs::reset_pnl(b, m0, m1))
        .map_err(pnl_err)?;
    Ok(PyResetPnl { inner })
}

/// The predicted explain of `book` between two markets of the same shape, a
/// print the `end` market alone holds being the reset step rather than a
/// difference of shape.
///
/// Raises `ValueError` where `end` differs from `start` by more than its
/// parameters — a market under a scenario, whose shock the risk vector has no
/// coordinate for; `explain_pnl` attributes such a move.
///
/// The reading between two **markets** the caller holds, with no IO.
/// `Book.predicted_pnl(start, end)` reads it off the market the book
/// carries, fetching what it lacks.
#[pyfunction]
pub(crate) fn predicted_pnl(
    py: Python<'_>,
    book: &PyBook,
    start: &PyMarket,
    end: &PyMarket,
) -> PyResult<PyPredictedPnl> {
    let (b, m0, m1) = (&book.inner, &start.inner, &end.inner);
    let inner = py
        .detach(|| helixrs::predicted_pnl(b, m0, m1))
        .map_err(pnl_err)?;
    Ok(PyPredictedPnl { inner })
}

/// The step-revaluation explain of `book` between two markets, moving the
/// axes in `order` (the core's default order when `None`).
///
/// Each step takes the axis's curves as `end` holds them — a scenario's
/// shock included — and its parameters at `end`'s values, so a market under
/// a scenario is explained on the axes the scenario moved, and the last step
/// is `book.npv(after)` exactly.
///
/// The reading between two **markets** the caller holds, with no IO and
/// nothing but the markets' difference explained. `Book.explain_pnl(start,
/// end)` reads between two **dates** of the market the book carries: it
/// fetches what either lacks and, across days, opens with `cash` and `carry`.
#[pyfunction]
#[pyo3(signature = (book, start, end, order = None))]
pub(crate) fn explain_pnl(
    py: Python<'_>,
    book: &PyBook,
    start: &PyMarket,
    end: &PyMarket,
    order: Option<Vec<crate::vocab::Named<RiskAxis>>>,
) -> PyResult<PyExplainReport> {
    let order = match order {
        Some(axes) => axes.into_iter().map(crate::vocab::Named::value).collect(),
        None => helixrs::default_order(),
    };
    let (b, m0, m1) = (&book.inner, &start.inner, &end.inner);
    let inner = py
        .detach(|| helixrs::explain_pnl(b, m0, m1, &order))
        .map_err(pnl_err)?;
    Ok(PyExplainReport { inner })
}

/// The two explains aligned by axis.
#[pyfunction]
pub(crate) fn reconcile(
    predicted: &PyPredictedPnl,
    explained: &PyExplainReport,
) -> PyReconciliation {
    PyReconciliation {
        inner: helixrs::reconcile(&predicted.inner, &explained.inner),
    }
}

/// The axis order `explain_pnl` uses when given none.
#[pyfunction]
pub(crate) fn default_order() -> Vec<String> {
    helixrs::default_order()
        .iter()
        .map(ToString::to_string)
        .collect()
}
