//! Python exception classes and conversion of core errors.

use helixrs::PnlError;
use helixrs::ScenarioError;
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::sources;

// --- the exception taxonomy ---------------------------------------------------
//
// One base, five layers, and under each layer the named refusals a caller
// branches on. A Python caller catches `HelixError` for "the library refused",
// the layer class when the handling differs by layer, or a named refusal when
// what it does next depends on it: supply the missing input, widen the solve,
// loosen the calibration, fall back to a zero-rate reading. Each
// named refusal subclasses the layer class its failure belongs to, so a
// handler catching the layer catches it.
//
// The statics-layer errors (money, day counts, periods, …) deliberately get no
// class of their own: when one causes a failure it surfaces inside the layer
// that was asked, or as `ValueError` when the caller's input never reached the
// core at all.

create_exception!(
    helixio,
    HelixError,
    PyException,
    "Base for every failure originating in the helixrs core."
);
create_exception!(
    helixio,
    CurveError,
    HelixError,
    "A curve could not be built or could not answer a query."
);
create_exception!(
    helixio,
    PricingError,
    HelixError,
    "A valuation could not be produced from the market it was given."
);
create_exception!(
    helixio,
    RiskError,
    HelixError,
    "A risk pass failed in valuation or adjoint read-back."
);
create_exception!(
    helixio,
    CalibrationError,
    HelixError,
    "The solver could not fit or verify the calibration instruments."
);
create_exception!(
    helixio,
    MarketDataError,
    HelixError,
    "A market-data lookup asked for a value that was never supplied."
);
create_exception!(
    helixio,
    MissingMarketInputError,
    PricingError,
    "A valuation found no curve, vol surface, correlation, scalar, fixing or FX rate in the market; `kind` and `key` name it as `MarketContext.contents()` lists it, `trade` the book trade it came from."
);
create_exception!(
    helixio,
    SolveError,
    PricingError,
    "A quote solve found no root in its bracket or did not converge."
);
create_exception!(
    helixio,
    ConvergenceError,
    CalibrationError,
    "A calibration or fit ran out of steps, sweeps or iterations."
);
create_exception!(
    helixio,
    NoLadderError,
    RiskError,
    "A par basis was asked of an input that no calibration instrument uses."
);
create_exception!(
    helixio,
    MissingFixingError,
    MarketDataError,
    "No fixing was published for the index on the date; `kind` and `key` name it as `MarketContext.contents()` lists it."
);
create_exception!(
    helixio,
    MissingFxRateError,
    MarketDataError,
    "No FX rate was supplied for the pair; `kind` and `key` name it as `MarketContext.contents()` lists it."
);

create_exception!(
    helixio,
    SourceError,
    MarketDataError,
    "A market-data, recipe or calendar source itself failed — transport, authentication, a payload it could not read — as distinct from a key it does not hold."
);
create_exception!(
    helixio,
    SnapshotError,
    MarketDataError,
    "A snapshot built no market: `gaps` lists every strip, fixing, spot or curve the source did not supply, as `family` and `key`."
);

/// Every exception class the module registers, by name.
pub(crate) fn register_exceptions(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add("HelixError", py.get_type::<HelixError>())?;
    m.add("CurveError", py.get_type::<CurveError>())?;
    m.add("PricingError", py.get_type::<PricingError>())?;
    m.add("RiskError", py.get_type::<RiskError>())?;
    m.add("CalibrationError", py.get_type::<CalibrationError>())?;
    m.add("MarketDataError", py.get_type::<MarketDataError>())?;
    m.add(
        "MissingMarketInputError",
        py.get_type::<MissingMarketInputError>(),
    )?;
    m.add("SolveError", py.get_type::<SolveError>())?;
    m.add("ConvergenceError", py.get_type::<ConvergenceError>())?;
    m.add("NoLadderError", py.get_type::<NoLadderError>())?;
    m.add("MissingFixingError", py.get_type::<MissingFixingError>())?;
    m.add("MissingFxRateError", py.get_type::<MissingFxRateError>())?;
    m.add("SourceError", py.get_type::<SourceError>())?;
    m.add("SnapshotError", py.get_type::<SnapshotError>())?;
    // The attributes a raised instance carries, declared on the class so the
    // class states its shape; every raise sets them on the instance.
    for class in [
        py.get_type::<MissingMarketInputError>(),
        py.get_type::<MissingFixingError>(),
        py.get_type::<MissingFxRateError>(),
    ] {
        class.setattr("kind", py.None())?;
        class.setattr("key", py.None())?;
    }
    py.get_type::<MissingMarketInputError>()
        .setattr("trade", py.None())?;
    // A missing fixing or FX rate is a market-data refusal **and** a missing
    // market input: one `except MissingMarketInputError` catches every input
    // a market does not hold, whichever layer found it missing. The layer
    // class stays first, so each is still directly under `MarketDataError`.
    for class in [
        py.get_type::<MissingFixingError>(),
        py.get_type::<MissingFxRateError>(),
    ] {
        class.setattr(
            "__bases__",
            (
                py.get_type::<MarketDataError>(),
                py.get_type::<MissingMarketInputError>(),
            ),
        )?;
    }
    py.get_type::<SnapshotError>().setattr("gaps", py.None())?;
    Ok(())
}

/// A raised exception carrying the missing input's listing row as `kind` and
/// `key`, and — for a valuation's refusal — the book trade it came from as
/// `trade` (`None` outside a book).
///
/// The attributes are set on the instance; `args[0]` stays the core's text.
fn with_missing(raised: PyErr, (kind, key): (&'static str, String), trade: Trade<'_>) -> PyErr {
    Python::attach(|py| {
        let value = raised.value(py);
        // Setting an attribute on a fresh exception instance cannot fail: an
        // exception carries a `__dict__`.
        let _ = value.setattr("kind", kind);
        let _ = value.setattr("key", key);
        if let Trade::Carried(trade) = trade {
            let _ = value.setattr("trade", trade);
        }
    });
    raised
}

/// Whether a missing-input exception carries a `trade` attribute: a
/// valuation's refusal does (the trade, or `None` outside a book), a lookup's
/// does not.
enum Trade<'a> {
    Carried(Option<&'a str>),
    Absent,
}

/// A core error that knows which exception it raises as.
///
/// The mapping is by *type*, then by the core's own classifiers, so the
/// compiler — not a string match — decides the exception class: a new core
/// error type is a compile error here until it is placed, and a new variant is
/// a compile error in the core's exhaustive classifier (`missing_input`,
/// `is_unsolved`, `is_unconverged`, `lacks_ladder`) until it is classified.
/// The message is the core's own rendering: a typed core error already names
/// the curve, the date or the key it is about, and restating it here would
/// give the Python user a worse message than the Rust one.
pub(crate) trait CoreError: std::fmt::Display {
    /// This refusal's exception, carrying `message`.
    fn raise(&self, message: String) -> PyErr;

    /// Whether this failure is the caller's input rather than the layer's own
    /// — raised as `ValueError` whatever the layer, with the core's text.
    fn is_caller_input(&self) -> bool {
        false
    }

    /// The core error this one wraps, if it wraps one: raised as the Python
    /// exception's `__cause__`, so a caller reaches the failure that caused
    /// the one it caught, as Rust's `source()` does.
    fn cause(&self) -> Option<&(dyn std::error::Error + 'static)> {
        None
    }
}

impl CoreError for helixrs::CurveError {
    fn raise(&self, message: String) -> PyErr {
        match self {
            helixrs::CurveError::MarketData(e) => e.raise(message),
            _ => CurveError::new_err(message),
        }
    }
    fn is_caller_input(&self) -> bool {
        helixrs::CurveError::is_caller_input(self)
    }
}

impl CoreError for helixrs::PricingError {
    fn raise(&self, message: String) -> PyErr {
        if let Some(row) = self.missing_input() {
            with_missing(
                MissingMarketInputError::new_err(message),
                row,
                Trade::Carried(self.trade()),
            )
        } else if self.is_unsolved() {
            SolveError::new_err(message)
        } else {
            PricingError::new_err(message)
        }
    }
    fn cause(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(self)
    }
}

impl CoreError for helixrs::BondFutureError {
    fn raise(&self, message: String) -> PyErr {
        PricingError::new_err(message)
    }
    fn cause(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(self)
    }
    fn is_caller_input(&self) -> bool {
        helixrs::BondFutureError::is_caller_input(self)
    }
}

// Raised only while a contract is being built from the caller's terms, so
// every variant is an input mistake.
impl CoreError for helixrs::RateFutureError {
    fn raise(&self, message: String) -> PyErr {
        PyValueError::new_err(message)
    }
}

// Raised only while a contract is being built from the caller's terms, so
// every variant is an input mistake.
impl CoreError for helixrs::SwapLegsError {
    fn raise(&self, message: String) -> PyErr {
        PyValueError::new_err(message)
    }
}

// Raised only while a contract is being built from the caller's terms, so
// every variant is an input mistake.
impl CoreError for helixrs::cashflows::legs::StubInterpolationError {
    fn raise(&self, message: String) -> PyErr {
        PyValueError::new_err(message)
    }
}

impl CoreError for helixrs::market::cms::SwapIndexError {
    fn raise(&self, message: String) -> PyErr {
        PyValueError::new_err(message)
    }
}

impl CoreError for helixrs::market::cms::CmsSwapError {
    fn raise(&self, message: String) -> PyErr {
        PyValueError::new_err(message)
    }
}

// Raised only while a contract is being built from the caller's terms, so
// every variant is an input mistake.
impl CoreError for helixrs::CapFloorError {
    fn raise(&self, message: String) -> PyErr {
        PyValueError::new_err(message)
    }
}

// The yield-space failures. A solve that found no answer is a `SolveError`
// — a pricing failure, never a NaN handed back to a caller who asked for a
// quote; the other arms stay the pricing layer's.

// Every variant is a solve that found no yield.
impl CoreError for helixrs::NoSingleBasis {
    fn raise(&self, message: String) -> PyErr {
        PyValueError::new_err(message)
    }
    fn is_caller_input(&self) -> bool {
        true
    }
}

impl CoreError for helixrs::BondReadingError {
    fn raise(&self, message: String) -> PyErr {
        use helixrs::BondReadingError as E;
        match self {
            E::Pricing(e) => e.raise(message),
            E::Yield(e) => e.raise(message),
            E::CallYield(e) => e.raise(message),
            E::Product(_) | E::Basis(_) | E::NoExerciseOn { .. } => PyValueError::new_err(message),
            _ => PricingError::new_err(message),
        }
    }
    fn is_caller_input(&self) -> bool {
        use helixrs::BondReadingError as E;
        match self {
            E::Pricing(e) => e.is_caller_input(),
            E::Yield(e) => e.is_caller_input(),
            E::CallYield(e) => e.is_caller_input(),
            E::Product(_) | E::Basis(_) | E::NoExerciseOn { .. } => true,
            _ => false,
        }
    }
    fn cause(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(self)
    }
}

impl CoreError for helixrs::CreditAdjustmentError {
    fn raise(&self, message: String) -> PyErr {
        match self {
            Self::Pricing(e) => e.raise(message),
            _ => PyValueError::new_err(message),
        }
    }
    fn is_caller_input(&self) -> bool {
        match self {
            Self::Pricing(e) => e.is_caller_input(),
            _ => true,
        }
    }
    fn cause(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(self)
    }
}

impl CoreError for helixrs::YieldSolveError {
    fn raise(&self, message: String) -> PyErr {
        SolveError::new_err(message)
    }
}

impl CoreError for helixrs::SpreadSolveError {
    fn raise(&self, message: String) -> PyErr {
        if self.is_unsolved() {
            SolveError::new_err(message)
        } else {
            PricingError::new_err(message)
        }
    }
}

impl CoreError for helixrs::CallYieldError {
    fn raise(&self, message: String) -> PyErr {
        if self.is_unsolved() {
            SolveError::new_err(message)
        } else {
            PricingError::new_err(message)
        }
    }
}

impl CoreError for helixrs::instruments::bonds::linker::LinkerQuoteError {
    fn raise(&self, message: String) -> PyErr {
        use helixrs::instruments::bonds::linker::LinkerQuoteError as E;
        // A street quote reads the same index store a valuation does: a
        // missing published print is the caller's missing input, raised as the
        // pricing path raises it, with `kind` and `key` set.
        if let E::Curve(helixrs::CurveError::MarketData(e)) = self
            && let Some(row) = e.missing_input()
        {
            return with_missing(
                MissingMarketInputError::new_err(message),
                row,
                Trade::Carried(None),
            );
        }
        if self.is_unsolved() {
            SolveError::new_err(message)
        } else {
            PricingError::new_err(message)
        }
    }
}

// A fit that produced no curve. Raised as a *calibration* failure rather than a
// pricing one: what failed is the construction of a curve, which is what
// `calibrate` reports through too.
impl CoreError for helixrs::curves::fit::FitError {
    fn raise(&self, message: String) -> PyErr {
        if self.is_unconverged() {
            ConvergenceError::new_err(message)
        } else {
            CalibrationError::new_err(message)
        }
    }
}

impl CoreError for helixrs::RiskError {
    fn raise(&self, message: String) -> PyErr {
        // A book with no snapshot at the date is one cause whichever verb
        // met it, so a risk pass raises it as `npv` does: a caller's one
        // handler for an unattached market covers every verb on the book.
        if let helixrs::RiskError::Pricing(unattached @ helixrs::PricingError::NoSnapshot { .. }) =
            self
        {
            return unattached.raise(message);
        }
        if self.lacks_ladder() {
            NoLadderError::new_err(message)
        } else {
            RiskError::new_err(message)
        }
    }
    fn cause(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(self)
    }
}

impl CoreError for helixrs::CalibrationError {
    fn raise(&self, message: String) -> PyErr {
        if self.is_unconverged() {
            ConvergenceError::new_err(message)
        } else {
            CalibrationError::new_err(message)
        }
    }
    fn cause(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(self)
    }
}

impl CoreError for helixrs::MarketDataError {
    fn raise(&self, message: String) -> PyErr {
        let class = match self {
            helixrs::MarketDataError::MissingFixing { .. } => MissingFixingError::new_err,
            helixrs::MarketDataError::MissingFxRate { .. } => MissingFxRateError::new_err,
            _ => MarketDataError::new_err,
        };
        match self.missing_input() {
            Some(row) => with_missing(class(message), row, Trade::Absent),
            None => class(message),
        }
    }
}

/// A credit bump that could not be taken: a revaluation keeps its own class,
/// and a bump out of its input's domain is a risk-pass failure.
pub(crate) fn credit_bump_err(e: helixrs::CreditBumpError) -> PyErr {
    match e {
        helixrs::CreditBumpError::Pricing(inner) => err(inner),
        other => RiskError::new_err(other.to_string()),
    }
}

/// Turns a core error into its Python exception, message forwarded.
///
/// A failure the core classifies as the caller's input is Python's
/// `ValueError`, whatever layer raised it: an unknown index or a backwards
/// contract is the same kind of mistake as an unknown currency code.
pub(crate) fn err<E: CoreError>(e: E) -> PyErr {
    if e.is_caller_input() {
        return PyValueError::new_err(e.to_string());
    }
    let raised = e.raise(e.to_string());
    if let Some(source) = e.cause() {
        Python::attach(|py| raised.set_cause(py, Some(chained(py, source))));
    }
    raised
}

/// A core error's source chain as Python exceptions, each link raised as its
/// own class — the one it raises as when raised directly — with its own core
/// message and the next link its cause.
fn chained(py: Python<'_>, e: &(dyn std::error::Error + 'static)) -> PyErr {
    let message = e.to_string();
    let link = if let Some(x) = e.downcast_ref::<helixrs::MarketDataError>() {
        x.raise(message)
    } else if let Some(x) = e.downcast_ref::<helixrs::CurveError>() {
        x.raise(message)
    } else if let Some(x) = e.downcast_ref::<helixrs::PricingError>() {
        x.raise(message)
    } else if e.is::<helixrs::cashflows::primitives::CashflowError>() {
        PricingError::new_err(message)
    } else if let Some(x) = e.downcast_ref::<helixrs::RiskError>() {
        x.raise(message)
    } else if let Some(x) = e.downcast_ref::<helixrs::CalibrationError>() {
        x.raise(message)
    } else {
        HelixError::new_err(message)
    };
    if let Some(next) = e.source() {
        link.set_cause(py, Some(chained(py, next)));
    }
    link
}

/// What a credit ladder stated directly, or a conversion, raises: a
/// malformed ladder is the caller's argument, so `ValueError`; anything else
/// as a fetch raises it.
pub(crate) fn credit_quote_err(py: Python<'_>, e: helixrs::SnapshotError) -> PyErr {
    match e {
        helixrs::SnapshotError::Malformed(_) => value_err(e),
        other => sources::snapshot_err(py, other),
    }
}

pub(crate) fn value_err<E: std::fmt::Display>(e: E) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// A P&L failure: two markets of different shape, or differing by more than
/// an attribution can move, are the caller's `ValueError`; a pricing, risk or curve failure inside the attribution keeps
/// its own class.
pub(crate) fn pnl_err(e: PnlError) -> PyErr {
    match e {
        PnlError::LayoutMismatch(_)
        | PnlError::MoveOutsideParameters { .. }
        | PnlError::ValuationDateMismatch { .. } => PyValueError::new_err(e.to_string()),
        PnlError::Pricing(inner) => err(inner),
        PnlError::Risk(inner) => err(inner),
        PnlError::Curve(inner) => err(inner),
        // Every error enum is `#[non_exhaustive]`, and this arm is what that
        // buys: a failure named after this was written still reaches the
        // caller, carrying its own message, instead of making the crate that
        // named it a major version. It is the library's general class, not
        // `ValueError`: nothing here knows the caller's input caused it.
        other => HelixError::new_err(other.to_string()),
    }
}

/// A scenario failure: a selector or shape the scenario has no shock for is
/// the caller's `ValueError`; a malformed shock or a pricer failure keeps its
/// own class.
pub(crate) fn scenario_err(e: ScenarioError) -> PyErr {
    match e {
        ScenarioError::UnsupportedSelector { .. }
        | ScenarioError::UnsupportedShape { .. }
        | ScenarioError::TriangulatedCurve { .. }
        | ScenarioError::UnquotedPair { .. }
        | ScenarioError::NonPositiveVol { .. }
        | ScenarioError::UnsupportedShiftType { .. }
        | ScenarioError::NonPositiveSpot { .. }
        | ScenarioError::UnquotedFuture { .. }
        | ScenarioError::NonPositivePrice { .. }
        | ScenarioError::NoQuotes { .. }
        | ScenarioError::CreditModel { .. } => PyValueError::new_err(e.to_string()),
        ScenarioError::Curve(inner) => err(inner),
        ScenarioError::Pricing(inner) => err(inner),
        // A ladder that does not solve at moved quotes failed to build a
        // curve, as `calibrate` reports — as the class its calibration
        // refusal raises; the message names the leg.
        ScenarioError::Refit { ref source, .. } => source.raise(e.to_string()),
        // As `pnl_err`: a new failure reaches the caller rather than the
        // compiler, as the library's general class.
        other => HelixError::new_err(other.to_string()),
    }
}
