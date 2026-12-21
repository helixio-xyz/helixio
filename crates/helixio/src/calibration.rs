//! Calibration inputs, fitting functions and their results.

use crate::stores::PyFixedRateBond;
use crate::stores::PyInflationCurve;
use crate::stores::PySurvivalCurve;
use helixrs::Calibrated;
use helixrs::CalibrationInstrument;
use helixrs::Tolerance;
use helixrs::calibration::CurveProvenance;
use helixrs::curves::family::Curve as CoreCurve;
use helixrs::market::frame::Column;
use helixrs::marketdata::fixings::FixingStore;
use helixrs::marketdata::fx::FxRates;
use helixrs::models::hw_calibration::CalibratedSigma;
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::sync::Arc;

use crate::{
    CalibrationError, PyDiscountCurve, PyInstrument, PyMarket, calendars, err, products, records,
    value_err,
};

/// A calibrated curve and how it was reached.
#[pyclass(
    name = "Calibration",
    frozen,
    module = "helixio.calibration",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCalibration {
    curve: PyDiscountCurve,
    /// Why no ladder is reported, when none is.
    refusal: Option<&'static str>,
    solves: Vec<(usize, usize, f64)>,
    sweeps: usize,
    provenance: Option<Arc<CurveProvenance>>,
}

impl PyCalibration {
    fn from_core(out: Calibrated) -> Self {
        // A scheme that withholds its Jacobian yields a curve with no ladder
        // pinned — the state a hand-pinned curve is already in — and the
        // reason is kept so the Python side can say why rather than raise a
        // bare "no provenance".
        let refusal = out.provenance.refusal();
        let provenance = out.provenance.ladder().cloned().map(Arc::new);
        // A step curve where any calibration instrument gave its pillar an identity.
        let curve = out.curve_value();
        Self {
            curve: PyDiscountCurve {
                inner: Arc::new(curve),
                provenance: provenance.clone(),
                refit: Some(Arc::clone(&out.refit)),
            },
            provenance,
            refusal,
            solves: out
                .solves
                .iter()
                .map(|s| (s.pillar, s.iterations, s.residual))
                .collect(),
            sweeps: out.sweeps,
        }
    }
}

impl PyCalibration {
    /// The ladder, or the scheme's own reason for withholding it.
    fn ladder(&self) -> PyResult<&CurveProvenance> {
        self.provenance.as_deref().ok_or_else(|| {
            CalibrationError::new_err(
                self.refusal
                    .unwrap_or("this curve was pinned without a ladder")
                    .to_owned(),
            )
        })
    }
}

#[pymethods]
impl PyCalibration {
    fn __repr__(&self) -> String {
        format!(
            "Calibration({} calibration instruments, {} sweeps, {})",
            self.solves.len(),
            self.sweeps,
            self.curve.__repr__()
        )
    }

    /// The interpolation scheme the ladder solved under.
    pub(crate) fn interpolation(&self) -> crate::arguments::PyInterpolation {
        self.curve.interpolation()
    }

    /// The solved curve.
    pub(crate) fn curve(&self) -> PyDiscountCurve {
        self.curve.clone()
    }

    /// One row per calibration instrument in solve order: `pillar`, `iterations`, `residual`.
    ///
    /// `pillar` and `iterations` are counts, and arrive as floats: a column
    /// carries text, a number or a date, and widening that set for two
    /// diagnostic columns would change every producer of a table.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a pillar index and an iteration count, both far below 2^53; \
                  Column carries text, a number or a date, and widening that \
                  set for two diagnostic columns would touch every producer"
    )]
    pub(crate) fn solves(&self) -> records::PyRecords {
        records::PyRecords::new(vec![
            (
                "pillar",
                Column::Number(self.solves.iter().map(|(p, _, _)| *p as f64).collect()),
            ),
            (
                "iterations",
                Column::Number(self.solves.iter().map(|(_, i, _)| *i as f64).collect()),
            ),
            (
                "residual",
                Column::Number(self.solves.iter().map(|(_, _, r)| *r).collect()),
            ),
        ])
    }

    /// How many full-curve sweeps moved a pillar after the sequential pass.
    pub(crate) fn sweeps(&self) -> usize {
        self.sweeps
    }

    /// The calibration instruments this curve reprices: `(maturity, quote)` per calibration instrument, in solve
    /// order — the same order as the curve's pillars.
    fn calibration_instruments(&self) -> PyResult<records::PyRecords> {
        let rows: Vec<(Date, f64)> = self
            .ladder()?
            .entries()
            .iter()
            .map(|e| (e.maturity, e.quote))
            .collect();
        Ok(records::PyRecords::new(records::dated_records(
            "pillar", "quote", &rows,
        )))
    }

    /// `∂z/∂q` row-major: `jacobian[pillar][calibration_instrument]` is how far that pillar's
    /// parameter moves per unit move in that calibration instrument's quote.
    ///
    /// The transform behind a par-basis risk number. A caller rarely needs it
    /// directly — `Book.report` flips through it — but a desk checking a hedge
    /// ratio by hand does.
    fn jacobian(&self) -> PyResult<Vec<Vec<f64>>> {
        Ok(self.ladder()?.jacobian().to_vec())
    }

    /// Which engine built `jacobian()`: `("lanes", None)` for the tape-free
    /// forward passes, `("reverse", sweeps)` for one reverse recording read
    /// back in `sweeps` vector sweeps.
    fn jacobian_engine(&self) -> PyResult<PyJacobianEngine> {
        Ok(PyJacobianEngine {
            inner: self.ladder()?.jacobian_engine(),
        })
    }
}

/// Which engine built a calibration's Jacobian: `JacobianEngine.Lanes`, the
/// tape-free forward passes, or the reverse engine, one recording read back
/// in `sweeps()` sweeps. Read from `Calibration.jacobian_engine()`; a caller
/// never chooses it.
///
/// Written by hand rather than generated, because the reverse engine carries
/// its sweep count.
#[pyclass(
    name = "JacobianEngine",
    frozen,
    module = "helixio.calibration",
    from_py_object
)]
#[derive(Clone, Copy)]
pub struct PyJacobianEngine {
    inner: helixrs::calibration::JacobianEngine,
}

#[pymethods]
impl PyJacobianEngine {
    #[classattr]
    #[pyo3(name = "Lanes")]
    fn lanes() -> Self {
        Self {
            inner: helixrs::calibration::JacobianEngine::Lanes,
        }
    }

    /// The engine's code: `lanes` or `reverse`.
    fn code(&self) -> &'static str {
        self.inner.code()
    }

    /// How many reverse sweeps the read-back took; `None` for the lanes.
    fn sweeps(&self) -> Option<usize> {
        self.inner.sweeps()
    }

    fn __str__(&self) -> &'static str {
        self.inner.code()
    }

    fn __repr__(&self) -> String {
        match self.inner.sweeps() {
            None => "JacobianEngine.Lanes".to_owned(),
            Some(sweeps) => format!("JacobianEngine.Reverse(sweeps={sweeps})"),
        }
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .extract::<PyJacobianEngine>()
            .is_ok_and(|o| o.inner == self.inner)
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (self.inner.code(), self.inner.sweeps()).hash(&mut hasher);
        hasher.finish()
    }
}

/// Which quantity a calibration instrument's quote is: `QuoteKind.Par` (a par rate),
/// `QuoteKind.Spread`, or a price, whose `money_per_quote()` scales the
/// quote to the instrument's money. Read from `CalibrationInstrument.kind()`; the constructor
/// that built the calibration instrument decides it.
///
/// Written by hand rather than generated, because a priced quote carries its
/// scale and settlement date.
#[pyclass(
    name = "QuoteKind",
    frozen,
    module = "helixio.calibration",
    from_py_object
)]
#[derive(Clone, Copy)]
pub struct PyQuoteKind {
    inner: helixrs::calibration::QuoteKind,
}

#[pymethods]
impl PyQuoteKind {
    #[classattr]
    #[pyo3(name = "Par")]
    fn par() -> Self {
        Self {
            inner: helixrs::calibration::QuoteKind::Par,
        }
    }

    #[classattr]
    #[pyo3(name = "Spread")]
    fn spread() -> Self {
        Self {
            inner: helixrs::calibration::QuoteKind::Spread,
        }
    }

    /// The kind's code: `par`, `spread` or `priced`.
    fn code(&self) -> &'static str {
        self.inner.code()
    }

    /// Money per unit of quote, where the quote is a price; `None` otherwise.
    fn money_per_quote(&self) -> Option<f64> {
        self.inner.money_per_quote()
    }

    /// The date a price is for, where one is stated; `None` otherwise.
    fn settlement(&self) -> Option<Date> {
        self.inner.settlement()
    }

    fn __str__(&self) -> &'static str {
        self.inner.code()
    }

    fn __repr__(&self) -> String {
        match self.inner.money_per_quote() {
            None if self.inner.code() == "par" => "QuoteKind.Par".to_owned(),
            None => "QuoteKind.Spread".to_owned(),
            Some(scale) => format!("QuoteKind.Priced(money_per_quote={scale})"),
        }
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .extract::<PyQuoteKind>()
            .is_ok_and(|o| o.inner == self.inner)
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.inner.code().hash(&mut hasher);
        self.inner
            .money_per_quote()
            .map(f64::to_bits)
            .hash(&mut hasher);
        hasher.finish()
    }
}

/// How hard a ladder solver tries: a residual in the instrument's units, a
/// Newton step on the parameter, and the iteration, backtrack and sweep
/// budgets — the core's defaults unless overridden.
#[pyclass(
    name = "Tolerance",
    frozen,
    module = "helixio.calibration",
    from_py_object
)]
#[derive(Clone, Copy)]
pub struct PyTolerance {
    pub(crate) inner: Tolerance,
}

#[pymethods]
impl PyTolerance {
    fn __repr__(&self) -> String {
        format!(
            "Tolerance(residual={:e}, step={:e}, max_iterations={}, max_backtracks={}, max_sweeps={})",
            self.residual(),
            self.step(),
            self.max_iterations(),
            self.max_backtracks(),
            self.max_sweeps()
        )
    }

    #[new]
    #[pyo3(signature = (residual = None, step = None, max_iterations = None, max_backtracks = None, max_sweeps = None))]
    fn new(
        residual: Option<f64>,
        step: Option<f64>,
        max_iterations: Option<usize>,
        max_backtracks: Option<usize>,
        max_sweeps: Option<usize>,
    ) -> Self {
        let d = Tolerance::default();
        Self {
            inner: Tolerance {
                residual: residual.unwrap_or(d.residual),
                step: step.unwrap_or(d.step),
                max_iterations: max_iterations.unwrap_or(d.max_iterations),
                max_backtracks: max_backtracks.unwrap_or(d.max_backtracks),
                max_sweeps: max_sweeps.unwrap_or(d.max_sweeps),
            },
        }
    }

    /// Residual below which a pillar is solved, in the instrument's units.
    fn residual(&self) -> f64 {
        self.inner.residual
    }

    /// Newton step below which the parameter is taken as converged.
    fn step(&self) -> f64 {
        self.inner.step
    }

    /// Iterations allowed per pillar.
    fn max_iterations(&self) -> usize {
        self.inner.max_iterations
    }

    /// Halvings allowed of one Newton step.
    fn max_backtracks(&self) -> usize {
        self.inner.max_backtracks
    }

    /// Full-curve sweeps allowed after the sequential pass.
    fn max_sweeps(&self) -> usize {
        self.inner.max_sweeps
    }
}

/// A recipe key as the market spells it: a currency, else a named CSA. The
/// parse is total, so there is nothing to refuse.
pub(crate) fn collateral_key(key: &str) -> helixrs::CollateralSpec {
    key.parse().expect("a collateral key parses totally")
}

/// The sheet a desk reads, `{template: {locator: value}}`, as the core's
/// [`helixrs::QuoteSheet`] — one parser for the recipe verb and its binder.
/// A rate future's value is its price, or `(price, convexity)` to state the
/// convexity adjustment the curve fits the futures rate less.
pub(crate) fn quote_sheet(
    quotes: &Bound<'_, pyo3::types::PyDict>,
) -> PyResult<helixrs::QuoteSheet> {
    let mut sheet = helixrs::QuoteSheet::new();
    for (template, entries) in quotes.iter() {
        let template: String = template
            .extract()
            // not-a-core-error: the dict's shape is Python's; the core sees a sheet.
            .map_err(|_| PyValueError::new_err("a sheet is keyed by template code"))?;
        // not-a-core-error: the dict's shape is Python's; the core sees a sheet.
        let entries = entries.cast::<pyo3::types::PyDict>().map_err(|_| {
            PyValueError::new_err(format!(
                "{template}: a template's quotes are a {{locator: value}} dict"
            ))
        })?;
        for (locator, value) in entries.iter() {
            let locator = products::sheet_locator_of(&locator)?;
            // A rate future's quote may be `(price, convexity)`.
            if let Ok((price, convexity)) = value.extract::<(f64, f64)>() {
                sheet.push_with_convexity(&template, locator, price, convexity);
                continue;
            }
            let value: f64 = value.extract()?;
            sheet.push(&template, locator, value);
        }
    }
    Ok(sheet)
}

/// How a market-pinning calibration verb raises: the market's own missing-curve
/// refusal as it would come from a valuation; an overlap, an unbuildable
/// ladder or an unresolvable recipe as `ValueError`;
/// the solve's own failures as themselves.
pub(crate) fn calibration_verb_err(e: helixrs::CalibrationError) -> PyErr {
    match e {
        helixrs::CalibrationError::Pricing(p) => err(p),
        helixrs::CalibrationError::CalibrationInstruments(_)
        | helixrs::CalibrationError::OverlappingPillars { .. }
        | helixrs::CalibrationError::StepRequiresLogLinear { .. }
        | helixrs::CalibrationError::Recipe(_) => PyValueError::new_err(e.to_string()),
        other => err(other),
    }
}

/// The core's default unless a tolerance was given.
pub(crate) fn tolerance_of(tolerance: Option<&PyTolerance>) -> Tolerance {
    tolerance.map_or_else(Tolerance::default, |t| t.inner)
}

/// A priced calibration instrument on a bullet bond from a market quote: `measure` is
/// `clean` or `dirty` (per cent of par; `clean_price` and `dirty_price` are
/// read alike, as a bond quote's measure is) or `yield` (a decimal under
/// `yield_convention`, `default` being the bond's own frequency); the pillar is the
/// bond's maturity and the money per unit quote is `face / 100`. A `spread`
/// is refused: it presupposes the benchmark the calibration instrument would calibrate.
/// `reference` is the quote's settlement, which may follow the curve's own
/// reference date: the ladder then compares the quote with the bond's value
/// forwarded to it.
#[pyfunction]
#[pyo3(signature = (bond, quote, measure, reference, yield_convention = crate::vocab::Named::parsed("default"), day_count = None))]
pub(crate) fn bond_calibration_instrument(
    bond: &PyFixedRateBond,
    quote: f64,
    measure: crate::vocab::Named<helixrs::statics::securities::BondMeasure>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    yield_convention: crate::vocab::Named<helixrs::YieldQuoteConvention>,
    day_count: Option<crate::calendars::DayCount>,
) -> PyResult<PyCalibrationInstrument> {
    use helixrs::instruments::bonds::dirty_price;
    let b = &bond.inner;
    // The quote is per 100 of the face alive at `reference` — the market's
    // convention, and the reported one for a bullet — so a price the pricing
    // body reports is restated before it is compared with one.
    let fraction = b.outstanding_fraction(reference);
    if fraction <= 0.0 {
        return Err(PyValueError::new_err(format!(
            "no face is outstanding on {reference}; there is nothing to quote against"
        )));
    }
    let quoted = |per_100_original: f64| per_100_original / fraction;
    // The core's vocabulary reads the measure, so a calibration instrument and a bond quote
    // accept the same spellings.
    let dirty = match measure.value() {
        helixrs::statics::securities::BondMeasure::CleanPrice => {
            quote + quoted(b.accrued(reference))
        }
        helixrs::statics::securities::BondMeasure::DirtyPrice => quote,
        helixrs::statics::securities::BondMeasure::Yield => {
            let basis = crate::stores::parse_yield_basis(yield_convention, b.frequency, day_count)?;
            quoted(dirty_price(b, quote, reference, basis))
        }
        helixrs::statics::securities::BondMeasure::Spread => {
            return Err(PyValueError::new_err(
                "a spread quote presupposes the benchmark this calibration_instrument would calibrate; \
                 bond_calibration_instrument takes a clean price, a dirty price or a yield",
            ));
        }
    };
    let instrument = helixrs::AnyInstrument::Callable(Box::new(helixrs::CallableBond::new(
        b.clone(),
        Vec::new(),
    )));
    Ok(PyCalibrationInstrument {
        // A price per 100 of the current face buys `current_face/100` of money.
        // The quote is for `reference`; the ladder compares it with the
        // bond's value forwarded there on the curve under solve.
        inner: CalibrationInstrument::priced_for_settlement(
            b.maturity(),
            instrument,
            dirty,
            b.current_face(reference) / 100.0,
            reference,
        ),
    })
}

/// A calibration instrument declares its pillar, underlying instrument and quote kind.
/// A three-element tuple is shorthand for a par quote.
#[pyclass(
    name = "CalibrationInstrument",
    frozen,
    module = "helixio.calibration",
    from_py_object
)]
#[derive(Clone)]
pub struct PyCalibrationInstrument {
    pub(crate) inner: CalibrationInstrument,
}

#[pymethods]
impl PyCalibrationInstrument {
    fn __repr__(&self) -> String {
        format!(
            "CalibrationInstrument.{}({}, quote={}, {})",
            self.inner.kind.code(),
            self.pillar(),
            self.quote(),
            self.instrument().__repr__()
        )
    }

    /// Use the quoted par rate and target zero present value.
    #[staticmethod]
    fn par(
        #[pyo3(from_py_with = crate::dates_arg::date)] pillar: Date,
        instrument: &PyInstrument,
        quote: f64,
    ) -> Self {
        Self {
            inner: CalibrationInstrument::par(pillar, (*instrument.inner).clone(), quote),
        }
    }

    /// Apply the spread to the floating leg and target zero present value.
    #[staticmethod]
    fn spread(
        #[pyo3(from_py_with = crate::dates_arg::date)] pillar: Date,
        instrument: &PyInstrument,
        quote: f64,
    ) -> Self {
        Self {
            inner: CalibrationInstrument::spread(pillar, (*instrument.inner).clone(), quote),
        }
    }

    /// A calibration instrument at a price: the instrument is worth `quote × money_per_quote`,
    /// on `settlement` when the price is for a later date than the curve's
    /// reference — a bond quoted T+1 — and today otherwise.
    #[staticmethod]
    #[pyo3(signature = (pillar, instrument, quote, money_per_quote, settlement = None))]
    fn priced(
        #[pyo3(from_py_with = crate::dates_arg::date)] pillar: Date,
        instrument: &PyInstrument,
        quote: f64,
        money_per_quote: f64,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] settlement: Option<Date>,
    ) -> Self {
        let instrument = (*instrument.inner).clone();
        Self {
            inner: match settlement {
                Some(date) => CalibrationInstrument::priced_for_settlement(
                    pillar,
                    instrument,
                    quote,
                    money_per_quote,
                    date,
                ),
                None => CalibrationInstrument::priced(pillar, instrument, quote, money_per_quote),
            },
        }
    }

    /// An upfront-quoted credit default swap: the contract without its
    /// upfront, priced at `upfront` per unit notional.
    #[staticmethod]
    fn upfront(
        #[pyo3(from_py_with = crate::dates_arg::date)] pillar: Date,
        cds: &PyInstrument,
        upfront: f64,
    ) -> PyResult<Self> {
        if !matches!(
            *cds.inner,
            helixrs::AnyInstrument::Cds(_)
                | helixrs::AnyInstrument::ConfiguredCds(_)
                | helixrs::AnyInstrument::IndexCds(_)
        ) {
            return Err(PyValueError::new_err(format!(
                "CalibrationInstrument.upfront takes a credit default swap, not a {}",
                cds.inner.product_name()
            )));
        }
        Ok(Self {
            inner: CalibrationInstrument::upfront(pillar, (*cds.inner).clone(), upfront),
        })
    }

    /// The pillar date.
    fn pillar(&self) -> Date {
        self.inner.pillar
    }

    /// The underlying instrument, to be priced back on a solved curve.
    fn instrument(&self) -> PyInstrument {
        PyInstrument {
            inner: std::sync::Arc::clone(&self.inner.instrument),
        }
    }

    /// The declared quote, in its own units.
    fn quote(&self) -> f64 {
        self.inner.quote
    }

    /// Which quantity the quote is: `QuoteKind.Par`, `QuoteKind.Spread` or a
    /// price carrying its scale.
    fn kind(&self) -> PyQuoteKind {
        PyQuoteKind {
            inner: self.inner.kind,
        }
    }

    /// The tenor the calibration instrument was quoted at (`5Y`), where it was built from one —
    /// what labels its column of a par ladder beside the pillar date.
    fn tenor(&self) -> Option<String> {
        self.inner.tenor.map(|t| t.to_string())
    }

    /// How a ladder labels this calibration instrument's column: its tenor (``5Y``), else the
    /// label it was built with — a futures contract (``DEC26``), a FRA's months
    /// (``3x6``) — else its pillar date.
    fn label(&self) -> String {
        self.inner.column_label()
    }
}

/// What a calibrator accepts per calibration instrument: a declared `CalibrationInstrument`, or the par triple.
/// Read once per calibration instrument at the boundary and consumed at once, so the triple's
/// inline instrument is not boxed.
#[derive(FromPyObject)]
pub(crate) enum PyCalibrationInstrumentInput {
    CalibrationInstrument(PyCalibrationInstrument),
    Triple((Date, PyInstrument, f64)),
}

impl From<(Date, PyInstrument, f64)> for PyCalibrationInstrumentInput {
    fn from(triple: (Date, PyInstrument, f64)) -> Self {
        PyCalibrationInstrumentInput::Triple(triple)
    }
}

/// Triples as calibration instrument inputs — what the parity tests hand a calibrator directly.
#[cfg(test)]
pub(crate) fn calibration_instrument_inputs(
    triples: Vec<(Date, PyInstrument, f64)>,
) -> Vec<PyCalibrationInstrumentInput> {
    triples
        .into_iter()
        .map(PyCalibrationInstrumentInput::from)
        .collect()
}

pub(crate) fn calibration_instruments_of(
    calibration_instruments: Vec<PyCalibrationInstrumentInput>,
) -> Vec<CalibrationInstrument> {
    calibration_instruments
        .into_iter()
        .map(|r| match r {
            PyCalibrationInstrumentInput::CalibrationInstrument(r) => r.inner,
            PyCalibrationInstrumentInput::Triple((pillar, instrument, quote)) => {
                CalibrationInstrument::par(
                    pillar,
                    std::sync::Arc::unwrap_or_clone(instrument.inner),
                    quote,
                )
            }
        })
        .collect()
}

fn stores_of(market: Option<&PyMarket>) -> (FixingStore, FxRates) {
    market.map_or_else(
        || (FixingStore::new(), FxRates::new()),
        |m| (m.inner.fixings().clone(), m.inner.fx().clone()),
    )
}

/// Fits a curve to the target value of each calibration instrument.
/// Pass a calibration instrument or a par tuple `(pillar_date, instrument, quote)`.
#[pyfunction]
#[pyo3(name = "curve")]
#[pyo3(signature = (reference, calibration_instruments, *, discount = None, market = None, interpolation = crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"), tolerance = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    calibration_instruments: Vec<PyCalibrationInstrumentInput>,
    discount: Option<&PyDiscountCurve>,
    market: Option<&PyMarket>,
    interpolation: crate::vocab::Named<helixrs::curves::interp::Interpolation>,
    tolerance: Option<&PyTolerance>,
) -> PyResult<PyCalibration> {
    let scheme = interpolation.value();
    let calibration_instruments = calibration_instruments_of(calibration_instruments);
    let (fixings, fx) = stores_of(market);
    // One entry point for both forms: the two differ only in whether the
    // caller supplies a curve to solve on, which `calibrate_smoothed` already
    // takes as an option.
    let supplied = discount.map(|d| (Arc::clone(&d.inner), d.provenance.clone()));
    let out = py
        .detach(|| match supplied.as_ref() {
            Some((disc, ladder)) => helixrs::calibrate_with_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &calibration_instruments,
                helixrs::Upstream {
                    curve: disc,
                    ladder: ladder.as_ref(),
                },
                &helixrs::CalibrationOptions {
                    tolerance: tolerance_of(tolerance),
                    scheme,
                    ..Default::default()
                },
            ),
            None => helixrs::calibrate_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &calibration_instruments,
                &helixrs::CalibrationOptions {
                    tolerance: tolerance_of(tolerance),
                    scheme,
                    ..Default::default()
                },
            ),
        })
        .map_err(err)?;
    Ok(PyCalibration::from_core(out))
}

/// Several curves solved together, each under the first role it was given,
/// in the order given; with the Newton iterations taken and the largest
/// calibration instrument residual left.
#[pyclass(name = "JointCalibration", frozen, module = "helixio.calibration")]
pub struct PyJointCalibration {
    curves: Vec<(String, PyDiscountCurve)>,
    iterations: usize,
    residual: f64,
}

#[pymethods]
impl PyJointCalibration {
    fn __repr__(&self) -> String {
        let roles: Vec<&str> = self.curves.iter().map(|(r, _)| r.as_str()).collect();
        format!(
            "JointCalibration([{}], {} iterations, residual {:e})",
            roles.join(", "),
            self.iterations,
            self.residual
        )
    }

    /// The solved curves as `(role, DiscountCurve)` pairs, in the order given.
    fn curves(&self) -> Vec<(String, PyDiscountCurve)> {
        self.curves.clone()
    }

    /// The curve solved under `role`, spelled as the curves argument spelled
    /// it (`"discount(EUR)"`); a role no curve carries is a `ValueError`.
    fn curve(&self, role: &str) -> PyResult<PyDiscountCurve> {
        let wanted = role.parse::<helixrs::CurveId>().map_err(value_err)?;
        self.curves
            .iter()
            .find(|(r, _)| r.parse::<helixrs::CurveId>().is_ok_and(|r| r == wanted))
            .map(|(_, c)| c.clone())
            .ok_or_else(|| PyValueError::new_err(format!("no curve was solved under {role}")))
    }

    /// The Newton iterations the joint solve took.
    fn iterations(&self) -> usize {
        self.iterations
    }

    /// The largest absolute calibration instrument residual at the solution.
    fn residual(&self) -> f64 {
        self.residual
    }
}

/// One role or several: a curve's roles as a Python caller writes them.
pub(crate) struct RolesArg(Vec<String>);

impl<'py> FromPyObject<'_, 'py> for RolesArg {
    type Error = PyErr;

    fn extract(ob: pyo3::Borrowed<'_, 'py, PyAny>) -> PyResult<Self> {
        if let Ok(one) = ob.extract::<String>() {
            return Ok(RolesArg(vec![one]));
        }
        Ok(RolesArg(ob.extract::<Vec<String>>()?))
    }
}

/// Solves several curves together: `curves` are `(roles, calibration_instruments)` pairs, a
/// role spelled as a risk row spells a curve (`"discount(EUR)"`,
/// `"projection(EUR-EURIBOR-3M)"`) — one, or a list for a curve pinned under
/// several (a self-discounting overnight curve is both) — and the calibration instruments as
/// `calibrate` takes them.
/// Returns a `JointCalibration` holding each solved curve under its role, in
/// the order given — the answer
/// the sequential solve gives where the ladders can be ordered, and one where
/// they cannot (a discount curve quoted only through basis swaps).
#[pyfunction]
#[pyo3(name = "joint_curves")]
#[pyo3(signature = (reference, curves, *, market = None, interpolation = crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"), tolerance = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_jointly(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    curves: Vec<(RolesArg, Vec<PyCalibrationInstrumentInput>)>,
    market: Option<&PyMarket>,
    interpolation: crate::vocab::Named<helixrs::curves::interp::Interpolation>,
    tolerance: Option<&PyTolerance>,
) -> PyResult<PyJointCalibration> {
    let scheme = interpolation.value();
    let (fixings, fx) = stores_of(market);
    let curves = curves
        .into_iter()
        .map(|(roles, calibration_instruments)| {
            Ok(helixrs::JointCurve {
                roles: roles
                    .0
                    .iter()
                    .map(|r| r.parse::<helixrs::CurveId>().map_err(value_err))
                    .collect::<PyResult<Vec<_>>>()?,
                calibration_instruments: calibration_instruments_of(calibration_instruments),
            })
        })
        .collect::<PyResult<Vec<_>>>()?;
    let tolerance = tolerance_of(tolerance);
    let out = py
        .detach(|| {
            helixrs::calibrate_jointly_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &curves,
                &helixrs::CalibrationOptions {
                    tolerance,
                    scheme,
                    ..Default::default()
                },
            )
        })
        .map_err(err)?;
    Ok(PyJointCalibration {
        curves: out
            .curves
            .into_iter()
            .map(|(role, curve)| {
                (
                    role.to_string(),
                    PyDiscountCurve::from_curve(CoreCurve::Piecewise(curve)),
                )
            })
            .collect(),
        iterations: out.iterations,
        residual: out.residual,
    })
}

/// Calibrates the discount curve of the calibration instruments' **receive leg under its
/// collateral** — EUR under a USD CSA from EUR/USD basis swaps — from
/// `(pillar, instrument, basis)` calibration instruments, against the pay leg's discount and
/// both legs' projection curves; the FX spot comes from `market`.
#[pyfunction]
#[pyo3(name = "cross_currency")]
#[pyo3(signature = (reference, calibration_instruments, *, pay_discount, pay_projection, recv_projection, market = None, interpolation = crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"), tolerance = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_cross_currency(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    calibration_instruments: Vec<PyCalibrationInstrumentInput>,
    pay_discount: &PyDiscountCurve,
    pay_projection: &PyDiscountCurve,
    recv_projection: Option<&PyDiscountCurve>,
    market: Option<&PyMarket>,
    interpolation: crate::vocab::Named<helixrs::curves::interp::Interpolation>,
    tolerance: Option<&PyTolerance>,
) -> PyResult<PyCalibration> {
    let scheme = interpolation.value();
    let calibration_instruments: Vec<CalibrationInstrument> = calibration_instruments
        .into_iter()
        .map(|r| match r {
            PyCalibrationInstrumentInput::CalibrationInstrument(r) => r.inner,
            PyCalibrationInstrumentInput::Triple((pillar, instrument, basis)) => {
                CalibrationInstrument::spread(
                    pillar,
                    std::sync::Arc::unwrap_or_clone(instrument.inner),
                    basis,
                )
            }
        })
        .collect();
    let (fixings, fx) = stores_of(market);
    let (disc, fwd, second) = (
        pay_discount.upstream(),
        pay_projection.upstream(),
        recv_projection.map(PyDiscountCurve::upstream),
    );
    let out = py
        .detach(|| {
            helixrs::calibrate_cross_currency_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &calibration_instruments,
                disc,
                fwd,
                second,
                &helixrs::CalibrationOptions {
                    tolerance: tolerance_of(tolerance),
                    scheme,
                    ..Default::default()
                },
            )
        })
        .map_err(err)?;
    Ok(PyCalibration::from_core(out))
}

// --- the smoothed fit -----------------------------------------------------------------

/// A discount curve fitted globally, trading repricing error for forward
/// smoothness; it carries no ladder because it reprices no calibration instrument exactly.
#[pyclass(name = "SmoothedCalibration", frozen, module = "helixio.calibration")]
pub struct PySmoothedCalibration {
    curve: PyDiscountCurve,
    residuals: Vec<(Date, f64, f64)>,
    roughness: f64,
    smoothness: f64,
    iterations: usize,
}

#[pymethods]
impl PySmoothedCalibration {
    fn __repr__(&self) -> String {
        format!(
            "SmoothedCalibration({} bonds, roughness {:.3e}, {})",
            self.residuals.len(),
            self.roughness,
            self.curve.__repr__()
        )
    }

    /// The fitted curve.
    fn curve(&self) -> PyDiscountCurve {
        self.curve.clone()
    }

    /// One row per calibration instrument in solve order: `pillar`, `quote`, and `residual` —
    /// the repriced quote less the declared one, in the quote's units.
    fn residuals(&self) -> records::PyRecords {
        records::PyRecords::new(vec![
            (
                "pillar",
                Column::Date(self.residuals.iter().map(|(p, _, _)| Some(*p)).collect()),
            ),
            (
                "quote",
                Column::Number(self.residuals.iter().map(|(_, q, _)| *q).collect()),
            ),
            (
                "residual",
                Column::Number(self.residuals.iter().map(|(_, _, r)| *r).collect()),
            ),
        ])
    }

    /// The sum of squared jumps in the segment forward at the interior pillars.
    fn roughness(&self) -> f64 {
        self.roughness
    }

    /// The smoothness the curve was fitted at.
    fn smoothness(&self) -> f64 {
        self.smoothness
    }

    /// Levenberg–Marquardt iterations that proposed an accepted step.
    fn iterations(&self) -> usize {
        self.iterations
    }
}

/// Fits a log-linear curve to `(pillar, instrument, quote)` calibration instruments globally,
/// minimising the quote residuals plus `smoothness` times the squared jumps
/// in the segment forward; self-discounting, or projecting over `discount`.
#[pyfunction]
#[pyo3(name = "smoothed_curve")]
#[pyo3(signature = (reference, calibration_instruments, *, smoothness, discount = None, market = None, interpolation = crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"), tolerance = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_smoothed(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    calibration_instruments: Vec<PyCalibrationInstrumentInput>,
    smoothness: f64,
    discount: Option<&PyDiscountCurve>,
    market: Option<&PyMarket>,
    interpolation: crate::vocab::Named<helixrs::curves::interp::Interpolation>,
    tolerance: Option<&PyTolerance>,
) -> PyResult<PySmoothedCalibration> {
    let scheme = interpolation.value();
    let calibration_instruments = calibration_instruments_of(calibration_instruments);
    let (fixings, fx) = stores_of(market);
    let disc: Option<&CoreCurve> = discount.map(|d| &*d.inner);
    let out = py
        .detach(|| {
            helixrs::calibrate_smoothed_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &calibration_instruments,
                disc,
                smoothness,
                &helixrs::CalibrationOptions {
                    tolerance: tolerance_of(tolerance),
                    scheme,
                    ..Default::default()
                },
            )
        })
        .map_err(err)?;
    Ok(PySmoothedCalibration {
        curve: PyDiscountCurve {
            inner: Arc::new(CoreCurve::Piecewise(out.curve)),
            provenance: None,
            refit: None,
        },
        residuals: calibration_instruments
            .iter()
            .zip(&out.residuals)
            .map(|(r, res)| (r.pillar, r.quote, *res))
            .collect(),
        roughness: out.roughness,
        smoothness: out.smoothness,
        iterations: out.iterations,
    })
}

// --- the tranche bootstrap ------------------------------------------------------------

/// A base-correlation curve solved from a tranche capital structure, and how
/// it was reached.
#[pyclass(
    name = "CalibratedBaseCorrelation",
    frozen,
    module = "helixio.calibration"
)]
pub struct PyCalibratedBaseCorrelation {
    curve: crate::stores::PyBaseCorrelation,
    solves: Vec<(usize, usize, f64)>,
}

#[pymethods]
impl PyCalibratedBaseCorrelation {
    fn __repr__(&self) -> String {
        format!(
            "CalibratedBaseCorrelation({} calibration instruments, {})",
            self.solves.len(),
            self.curve.__repr__()
        )
    }

    /// The solved curve: one correlation per detachment.
    fn curve(&self) -> crate::stores::PyBaseCorrelation {
        self.curve.clone()
    }

    /// One row per tranche in solve order: `pillar` (the tranche index),
    /// `iterations`, `residual`.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a tranche index and an iteration count, both far below 2^53; \
                  Column carries text, a number or a date, and widening that \
                  set for two diagnostic columns would touch every producer"
    )]
    fn solves(&self) -> records::PyRecords {
        records::PyRecords::new(vec![
            (
                "pillar",
                Column::Number(self.solves.iter().map(|(p, _, _)| *p as f64).collect()),
            ),
            (
                "iterations",
                Column::Number(self.solves.iter().map(|(_, i, _)| *i as f64).collect()),
            ),
            (
                "residual",
                Column::Number(self.solves.iter().map(|(_, _, r)| *r).collect()),
            ),
        ])
    }
}

/// Calibrates a base-correlation curve from a contiguous capital structure of
/// `cdo_tranche(...)` instruments, each carrying its own quote, on the index's
/// `discount` and `survival` curves. `recovery` is the index's market
/// recovery; a tranche that fixes its own needs none.
#[pyfunction]
#[pyo3(name = "base_correlation")]
#[pyo3(signature = (discount, survival, tranches, recovery = None, tolerance = None))]
pub(crate) fn calibrate_base_correlation(
    py: Python<'_>,
    discount: &PyDiscountCurve,
    survival: &PySurvivalCurve,
    tranches: Vec<PyInstrument>,
    recovery: Option<f64>,
    tolerance: Option<&PyTolerance>,
) -> PyResult<PyCalibratedBaseCorrelation> {
    let tranches = tranches
        .iter()
        .map(|instrument| match &*instrument.inner {
            helixrs::AnyInstrument::CdoTranche(t) => Ok(t.as_ref().clone()),
            other => Err(PyValueError::new_err(format!(
                "calibrate_base_correlation takes CDO tranches, not a {}",
                other.product_name()
            ))),
        })
        .collect::<PyResult<Vec<_>>>()?;
    let (disc, surv) = (&discount.inner, &survival.inner);
    let out = py
        .detach(|| {
            helixrs::calibrate_base_correlation(
                disc,
                surv,
                recovery,
                &tranches,
                tolerance_of(tolerance),
            )
        })
        .map_err(err)?;
    Ok(PyCalibratedBaseCorrelation {
        curve: crate::stores::PyBaseCorrelation {
            inner: Arc::new(out.curve),
        },
        solves: out
            .solves
            .iter()
            .map(|s| (s.pillar, s.iterations, s.residual))
            .collect(),
    })
}

// --- the inflation ladder -------------------------------------------------------------

/// An inflation curve solved from zero-coupon inflation swaps,
/// and how it was reached.
#[pyclass(name = "CalibratedInflation", frozen, module = "helixio.calibration")]
pub struct PyCalibratedInflation {
    curve: PyInflationCurve,
    solves: Vec<(usize, usize, f64)>,
    provenance: Arc<CurveProvenance>,
}

#[pymethods]
impl PyCalibratedInflation {
    fn __repr__(&self) -> String {
        format!(
            "CalibratedInflation({} calibration instruments, {})",
            self.solves.len(),
            self.curve.__repr__()
        )
    }

    /// The solved curve: one index-level node per calibration instrument, retaining its calibration instruments.
    fn curve(&self) -> PyInflationCurve {
        self.curve.clone()
    }

    /// One row per calibration instrument in solve order: `pillar`, `iterations`, `residual`.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a pillar index and an iteration count, both far below 2^53; \
                  Column carries text, a number or a date, and widening that \
                  set for two diagnostic columns would touch every producer"
    )]
    fn solves(&self) -> records::PyRecords {
        records::PyRecords::new(vec![
            (
                "pillar",
                Column::Number(self.solves.iter().map(|(p, _, _)| *p as f64).collect()),
            ),
            (
                "iterations",
                Column::Number(self.solves.iter().map(|(_, i, _)| *i as f64).collect()),
            ),
            (
                "residual",
                Column::Number(self.solves.iter().map(|(_, _, r)| *r).collect()),
            ),
        ])
    }

    /// The calibration instruments this curve reprices: `pillar` and `quote` per calibration instrument.
    fn calibration_instruments(&self) -> records::PyRecords {
        let rows: Vec<(Date, f64)> = self
            .provenance
            .entries()
            .iter()
            .map(|e| (e.maturity, e.quote))
            .collect();
        records::PyRecords::new(records::dated_records("pillar", "quote", &rows))
    }

    /// `∂level/∂q` row-major: `jacobian[node][calibration_instrument]`.
    fn jacobian(&self) -> Vec<Vec<f64>> {
        self.provenance.jacobian().to_vec()
    }
}

/// The observation date a lag of `lag_months` puts before `date` — where an
/// inflation swap reads the index, and therefore where its calibration instrument's pillar sits.
#[pyfunction]
pub(crate) fn lagged_observation(
    #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    lag_months: u32,
) -> PyResult<Date> {
    // The core's form expects a traded date; this one takes any.
    jiff::Span::new()
        .try_months(lag_months)
        .and_then(|span| date.checked_sub(span))
        .ok()
        .ok_or_else(|| value_err(format!("{lag_months} months before {date} is no date")))
        .and_then(calendars::representable)
}

/// Calibrates an inflation curve from `(pillar, instrument, quote)` calibration instruments of
/// zero-coupon inflation swaps — the pillar at each swap's lagged observation
/// — discounted on `discount`, reading the base fixings from `market`.
#[pyfunction]
#[pyo3(name = "inflation")]
#[pyo3(signature = (reference, calibration_instruments, *, discount, market = None, level_interpolation = crate::vocab::Named::parsed("linear"), day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED"), tolerance = None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_inflation(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    calibration_instruments: Vec<PyCalibrationInstrumentInput>,
    discount: Option<&PyDiscountCurve>,
    market: Option<&PyMarket>,
    level_interpolation: crate::vocab::Named<helixrs::LevelInterpolation>,
    day_count: crate::calendars::DayCount,
    tolerance: Option<&PyTolerance>,
) -> PyResult<PyCalibratedInflation> {
    let interp = level_interpolation.value();
    let day_count = day_count.convention();
    let calibration_instruments = calibration_instruments_of(calibration_instruments);
    let (fixings, fx) = stores_of(market);
    // A zero-coupon swap pays once, so its discount factor cancels in the
    // fair rate and any nominal curve solves the same levels; a year-on-year
    // swap's periods discount apart, and it needs the curve stated.
    let zero_rate;
    let disc = if let Some(curve) = discount {
        curve.upstream()
    } else {
        if let Some(calibration_instrument) = calibration_instruments.iter().find(|r| {
            !matches!(
                *r.instrument,
                helixrs::AnyInstrument::ZeroCouponInflationSwap(_)
            )
        }) {
            return Err(value_err(format!(
                "a {} calibration_instrument's value depends on discounting; calibration.inflation needs \
                 a nominal curve unless every calibration_instrument is a zero-coupon inflation swap",
                calibration_instrument.instrument.product_name()
            )));
        }
        zero_rate = helixrs::Curve::flat(reference, 0.0, helixrs::DayCountFraction::Act365Fixed)
            .map_err(err)?;
        helixrs::Upstream::from(&zero_rate)
    };
    let out = py
        .detach(|| {
            helixrs::calibrate_inflation_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &calibration_instruments,
                disc,
                interp,
                day_count,
                &helixrs::CalibrationOptions {
                    tolerance: tolerance_of(tolerance),
                    ..Default::default()
                },
            )
        })
        .map_err(err)?;
    let provenance = Arc::new(
        out.provenance
            .ladder()
            .cloned()
            .expect("level interpolation records exact adjoints, so a ladder is always reported"),
    );
    Ok(PyCalibratedInflation {
        curve: PyInflationCurve {
            inner: Arc::new(helixrs::Inflation::Piecewise(out.curve)),
            provenance: Some(Arc::clone(&provenance)),
        },
        solves: out
            .solves
            .iter()
            .map(|s| (s.pillar, s.iterations, s.residual))
            .collect(),
        provenance,
    })
}

// --- the credit ladder ----------------------------------------------------------------

/// A survival curve solved from credit default swaps, and how it
/// was reached.
#[pyclass(name = "CalibratedSurvival", frozen, module = "helixio.calibration")]
pub struct PyCalibratedSurvival {
    curve: PySurvivalCurve,
    solves: Vec<(usize, usize, f64)>,
    provenance: Arc<CurveProvenance>,
}

impl PyCalibratedSurvival {
    /// A solved credit ladder, whichever family it solved in: the curve
    /// carries its ladder and refit into `with_credit_curve`.
    fn solved(
        curve: helixrs::Survival,
        solves: &[helixrs::calibration::PillarSolve],
        provenance: &helixrs::calibration::Provenance,
        refit: &Arc<helixrs::calibration::SurvivalRefit>,
    ) -> Self {
        let provenance = Arc::new(
            provenance
                .ladder()
                .cloned()
                .expect("both credit families record exact adjoints, so a ladder is reported"),
        );
        PyCalibratedSurvival {
            curve: PySurvivalCurve {
                inner: Arc::new(curve),
                provenance: Some(Arc::clone(&provenance)),
                refit: Some(Arc::clone(refit)),
            },
            solves: solves
                .iter()
                .map(|s| (s.pillar, s.iterations, s.residual))
                .collect(),
            provenance,
        }
    }
}

#[pymethods]
impl PyCalibratedSurvival {
    /// Resolved single-name CDS valuation settings.
    #[getter]
    fn cds_config(&self) -> Option<crate::products::PyIsdaCdsConfig> {
        self.curve
            .refit
            .as_ref()?
            .cds_config()
            .map(crate::products::PyIsdaCdsConfig)
    }
    fn __repr__(&self) -> String {
        format!(
            "CalibratedSurvival({} calibration instruments, {})",
            self.solves.len(),
            self.curve.__repr__()
        )
    }

    /// The solved curve — ISDA piecewise-flat hazards, or a default
    /// density — one parameter per calibration instrument, preserving the calibration inputs for
    /// `with_credit_curve`.
    fn curve(&self) -> PySurvivalCurve {
        self.curve.clone()
    }

    /// The calibration instruments this curve reprices: `pillar` and `quote` per calibration instrument, in
    /// solve order — the same order as the curve's parameters.
    fn calibration_instruments(&self) -> records::PyRecords {
        let rows: Vec<(Date, f64)> = self
            .provenance
            .entries()
            .iter()
            .map(|e| (e.maturity, e.quote))
            .collect();
        records::PyRecords::new(records::dated_records("pillar", "quote", &rows))
    }

    /// `∂p/∂q` row-major: `jacobian[parameter][calibration_instrument]` is how far that
    /// parameter — a segment's hazard, or a pillar's density — moves per
    /// unit move in that calibration instrument's quote.
    fn jacobian(&self) -> Vec<Vec<f64>> {
        self.provenance.jacobian().to_vec()
    }

    /// One row per calibration instrument in solve order: `pillar`, `iterations`, `residual`.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a pillar index and an iteration count, both far below 2^53; \
                  Column carries text, a number or a date, and widening that \
                  set for two diagnostic columns would touch every producer"
    )]
    fn solves(&self) -> records::PyRecords {
        records::PyRecords::new(vec![
            (
                "pillar",
                Column::Number(self.solves.iter().map(|(p, _, _)| *p as f64).collect()),
            ),
            (
                "iterations",
                Column::Number(self.solves.iter().map(|(_, i, _)| *i as f64).collect()),
            ),
            (
                "residual",
                Column::Number(self.solves.iter().map(|(_, _, r)| *r).collect()),
            ),
        ])
    }
}

/// Calibrates a default-density survival curve to a ladder of credit default
/// swaps — one density per pillar, the first segment flat — discounted on
/// `discount`; the calibration instruments as `calibrate_survival` takes them, and the result
/// the `CalibratedSurvival` it returns, ladder and refit included.
#[pyfunction]
#[pyo3(name = "survival_density")]
#[pyo3(signature = (reference, calibration_instruments, *, discount, recovery = None, market = None, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED"), tolerance = None, cds_config=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_survival_density(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    calibration_instruments: Vec<PyCalibrationInstrumentInput>,
    discount: &PyDiscountCurve,
    recovery: Option<f64>,
    market: Option<&PyMarket>,
    day_count: crate::calendars::DayCount,
    tolerance: Option<&PyTolerance>,
    cds_config: Option<crate::products::PyIsdaCdsConfig>,
) -> PyResult<PyCalibratedSurvival> {
    let day_count = day_count.convention();
    let calibration_instruments = calibration_instruments_of(calibration_instruments);
    let calibration_instruments = match cds_config {
        Some(c) => {
            c.0.configure_calibration_instruments(&calibration_instruments)
                .map_err(err)?
        }
        None => calibration_instruments,
    };
    let (fixings, fx) = stores_of(market);
    let disc = discount.upstream();
    let tolerance = tolerance_of(tolerance);
    let out = py
        .detach(|| {
            helixrs::calibrate_survival_density_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &calibration_instruments,
                disc,
                recovery,
                day_count,
                &helixrs::CalibrationOptions {
                    tolerance,
                    ..Default::default()
                },
            )
        })
        .map_err(err)?;
    Ok(PyCalibratedSurvival::solved(
        helixrs::Survival::Density(out.curve),
        &out.solves,
        &out.provenance,
        &out.refit,
    ))
}

/// Calibrates an ISDA survival curve from `(maturity, instrument, spread)`
/// calibration instruments of spread-quoted credit default swaps, discounted on an already-built
/// `discount` curve. `recovery` is the entity's market recovery; a contract
/// that fixes its own needs none.
#[pyfunction]
#[pyo3(name = "survival")]
#[pyo3(signature = (reference, calibration_instruments, *, discount, recovery = None, market = None, day_count = crate::calendars::DayCount::parsed("ACT/365.FIXED"), tolerance = None, cds_config=None))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_survival(
    py: Python<'_>,
    #[pyo3(from_py_with = crate::dates_arg::date)] reference: Date,
    calibration_instruments: Vec<PyCalibrationInstrumentInput>,
    discount: &PyDiscountCurve,
    recovery: Option<f64>,
    market: Option<&PyMarket>,
    day_count: crate::calendars::DayCount,
    tolerance: Option<&PyTolerance>,
    cds_config: Option<crate::products::PyIsdaCdsConfig>,
) -> PyResult<PyCalibratedSurvival> {
    let day_count = day_count.convention();
    let calibration_instruments = calibration_instruments_of(calibration_instruments);
    let calibration_instruments = match cds_config {
        Some(c) => {
            c.0.configure_calibration_instruments(&calibration_instruments)
                .map_err(err)?
        }
        None => calibration_instruments,
    };
    let (fixings, fx) = stores_of(market);
    let disc = discount.upstream();
    let out = py
        .detach(|| {
            helixrs::calibrate_survival_on(
                &helixrs::MarketContext::new(reference)
                    .with_fixings(fixings.clone())
                    .with_fx_rates(fx.clone()),
                &calibration_instruments,
                disc,
                recovery,
                day_count,
                &helixrs::CalibrationOptions {
                    tolerance: tolerance_of(tolerance),
                    ..Default::default()
                },
            )
        })
        .map_err(err)?;
    Ok(PyCalibratedSurvival::solved(
        helixrs::Survival::Isda(out.curve),
        &out.solves,
        &out.provenance,
        &out.refit,
    ))
}

// --- the Hull–White fit ------------------------------------------------------------

/// A Hull–White volatility as `with_hull_white` takes it: a float, or
/// `(date, σ)` pieces.
#[derive(FromPyObject)]
pub(crate) enum PyHullWhitePin {
    Flat(f64),
    Dated(Vec<(Date, f64)>),
}

/// A fitted Hull–White volatility and what the fit knows about it.
#[pyclass(
    name = "HullWhiteFit",
    frozen,
    module = "helixio.calibration",
    from_py_object
)]
#[derive(Clone)]
pub struct PyHullWhiteFit {
    pub(crate) inner: CalibratedSigma,
}

#[pymethods]
impl PyHullWhiteFit {
    fn __repr__(&self) -> String {
        let sigma = match self.inner.flat() {
            Some(sigma) => format!("sigma={sigma:.6}"),
            None => format!("sigma term of {} pieces", self.inner.piece_ends.len()),
        };
        format!(
            "HullWhiteFit({}, {sigma}, mean_reversion={:.6}, {} evaluations)",
            self.currency(),
            self.mean_reversion(),
            self.evaluations()
        )
    }

    /// The fitted volatility: a float for a flat fit, a `Records` of `end`
    /// and `sigma` — one row per piece — for a piecewise one.
    pub(crate) fn sigma(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        match &self.inner.sigma {
            helixrs::SigmaTerm::Flat(sigma) => crate::to_python(py, sigma),
            helixrs::SigmaTerm::Pieces { values, .. } => crate::to_python(
                py,
                records::PyRecords::new(vec![
                    (
                        "end",
                        Column::Date(self.inner.piece_ends.iter().map(|d| Some(*d)).collect()),
                    ),
                    ("sigma", Column::Number(values.clone())),
                ]),
            ),
        }
    }

    /// The shape the fit ran in, `flat` or `piecewise`.
    fn shape(&self) -> crate::products::PySigmaShape {
        self.inner.shape.into()
    }

    /// The fixed or jointly fitted mean reversion.
    pub(crate) fn mean_reversion(&self) -> f64 {
        self.inner.mean_reversion
    }

    /// The currency whose curve and quotes were fitted.
    pub(crate) fn currency(&self) -> String {
        self.inner.currency.code().into()
    }

    /// Number of objective evaluations used by the solver.
    pub(crate) fn evaluations(&self) -> usize {
        self.inner.evaluations
    }

    /// The strip points read at the money off the currency's swaption surface,
    /// because no flat vol was pinned for them, as `(expiry, end)` pairs. They
    /// carry no quote sensitivity: there is no quote to move.
    fn surface_points(&self) -> Vec<(Date, Date)> {
        self.inner
            .surface_points
            .iter()
            .map(|p| (p.expiry, p.end))
            .collect()
    }

    /// One row per strip point: `(expiry, end, market, model, vol_misfit)`.
    pub(crate) fn fits(&self) -> records::PyRecords {
        let f = &self.inner.fits;
        records::PyRecords::new(vec![
            (
                "expiry",
                Column::Date(f.iter().map(|f| Some(f.point.expiry)).collect()),
            ),
            (
                "end",
                Column::Date(f.iter().map(|f| Some(f.point.end)).collect()),
            ),
            (
                "market",
                Column::Number(f.iter().map(|f| f.market).collect()),
            ),
            ("model", Column::Number(f.iter().map(|f| f.model).collect())),
            (
                "vol_misfit",
                Column::Number(f.iter().map(|f| f.vol_misfit).collect()),
            ),
        ])
    }

    /// Joint fits add d_mean_reversion_d_vol. Sigma sensitivities follow from the optimality condition
    /// rather than a re-calibration: one row per quote, `expiry`, `end`,
    /// `d_sigma_d_vol` for a flat fit; one row per (piece, quote) pair, with
    /// the piece's end date first as `piece`, for a piecewise one. A point read
    /// off the swaption surface (`surface_points`) has no quote and no row.
    pub(crate) fn quote_sensitivities(&self) -> records::PyRecords {
        let fits = &self.inner.fits;
        // A point read off the surface has no quote to be sensitive to.
        let pinned = |f: &&helixrs::InstrumentFit| !self.inner.surface_points.contains(&f.point);
        match self.inner.shape {
            helixrs::SigmaShape::Flat => {
                if let Some(da) = &self.inner.d_mean_reversion_d_vol {
                    let mut expiry = Vec::new();
                    let mut end = Vec::new();
                    let mut sigma = Vec::new();
                    let mut speed = Vec::new();
                    for (i, f) in fits.iter().enumerate().filter(|(_, f)| pinned(f)) {
                        expiry.push(Some(f.point.expiry));
                        end.push(Some(f.point.end));
                        sigma.push(self.inner.d_sigma_d_vol[0][i]);
                        speed.push(da[i]);
                    }
                    return records::PyRecords::new(vec![
                        ("expiry", Column::Date(expiry)),
                        ("end", Column::Date(end)),
                        ("d_sigma_d_vol", Column::Number(sigma)),
                        ("d_mean_reversion_d_vol", Column::Number(speed)),
                    ]);
                }
                let rows: Vec<((Date, Date), f64)> = fits
                    .iter()
                    .zip(&self.inner.d_sigma_d_vol[0])
                    .filter(|(f, _)| pinned(f))
                    .map(|(f, d)| ((f.point.expiry, f.point.end), *d))
                    .collect();
                records::PyRecords::new(records::strip_records(
                    "expiry",
                    "end",
                    "d_sigma_d_vol",
                    &rows,
                ))
            }
            helixrs::SigmaShape::Piecewise => {
                let (mut piece, mut expiry, mut end, mut value) =
                    (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                for (row, piece_end) in self.inner.d_sigma_d_vol.iter().zip(&self.inner.piece_ends)
                {
                    for (f, d) in fits.iter().zip(row).filter(|(f, _)| pinned(f)) {
                        piece.push(Some(*piece_end));
                        expiry.push(Some(f.point.expiry));
                        end.push(Some(f.point.end));
                        value.push(*d);
                    }
                }
                records::PyRecords::new(vec![
                    ("piece", Column::Date(piece)),
                    ("expiry", Column::Date(expiry)),
                    ("end", Column::Date(end)),
                    ("d_sigma_d_vol", Column::Number(value)),
                ])
            }
        }
    }
}
