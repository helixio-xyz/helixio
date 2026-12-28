//! Market construction, data access and valuation inputs.

use crate::stores::PyBaseCorrelation;
use crate::stores::PyCreditVolSurface;
use crate::stores::PyFxVolSurface;
use crate::stores::PyInflationCurve;
use crate::stores::PyRateVolSurface;
use crate::stores::PySurvivalCurve;
use helixrs::market::frame::Column;
use helixrs::market::risk::CurveId;
use helixrs::market::store::MarketContext as CoreMarket;
use helixrs::marketdata::fixings::FixingStore;
use helixrs::marketdata::fx::CurrencyPair;
use helixrs::marketdata::fx::FxRates;
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::sync::Arc;

use crate::{
    FxQuotes, PyBook, PyCalibrationInstrument, PyCalibrationInstrumentInput, PyCounterparty,
    PyCurveRecipe, PyDiscountCurve, PyHullWhitePin, PyScenario, PyTolerance, RateSmileArg,
    calendars, calibration_instruments_of, calibration_verb_err, collateral_key, credit_id,
    credit_index_id, credit_quote_err, currency, discount_key, err, market_bond, pickling,
    quote_sheet, records, sabr, scenario_err, securities, sources, stores, surface_taken,
    tolerance_of, value_err,
};

/// The market a valuation is priced against.
#[pyclass(name = "MarketContext", module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PyMarket {
    pub(crate) inner: CoreMarket,
}

impl PyMarket {
    /// The rate curve this market pins under `id`, with what solved it, or
    /// `None`.
    fn held(&self, id: &CurveId) -> Option<PyDiscountCurve> {
        self.inner
            .curve(id)
            .map(|(curve, provenance)| PyDiscountCurve {
                inner: curve,
                provenance,
                refit: self.inner.curve_refit(id).cloned(),
            })
    }

    /// Refuses a curve as of another date than this market, naming the key.
    ///
    /// Every binder below calls this before it pins, so a misdated curve is a
    /// `ValueError` at the bind — the input never reached a valuation — where
    /// the core's infallible builders defer the same refusal to the view.
    fn check_date(&self, key: &str, reference: Date) -> PyResult<()> {
        self.inner
            .check_reference_date(key, reference)
            .map_err(|e| PyValueError::new_err(e.to_string()))
    }

    /// Pins `curve` as the inflation curve for `key`, from Rust.
    ///
    /// The sibling of [`projecting`](Self::projecting), and for the same reason:
    /// the Python entry point takes an untyped argument so it can accept a
    /// spelling or an `Index`, and the crate's own tests state a key directly
    /// rather than building a Python object to hold one.
    pub(crate) fn inflating(&self, key: &str, curve: &PyInflationCurve) -> PyResult<Self> {
        {
            use helixrs::curves::inflation::InflationCurve;
            self.check_date(
                key,
                helixrs::market::context::ResolvedInflation::<f64>::lift(&curve.inner)
                    .reference_date(),
            )?;
        }
        let pinned = helixrs::market::store::PinnedInflation::from(Arc::clone(&curve.inner));
        let pinned = match &curve.provenance {
            None => pinned,
            Some(p) => pinned
                .with_provenance(Arc::clone(p))
                .expect("a calibration's curve and ladder come out of one solve"),
        };
        Ok(Self {
            inner: self.inner.clone().with_inflation_curve(key, pinned),
        })
    }

    /// Pins `curve` as the projection curve for `index`, from Rust.
    ///
    /// The Python entry point takes an untyped argument so it can accept a code
    /// or an `Index`. This is the typed form the crate's own tests use, so they
    /// state a key directly rather than building a Python object to hold one.
    pub(crate) fn projecting(
        &self,
        index: impl Into<helixrs::ProjectionKey>,
        curve: &PyDiscountCurve,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_projection_checked(index, curve.pinned()?)
                .map_err(|e| match e {
                    // A date refusal is the caller's input, as it is on every
                    // other binder; an unknown index keeps its curve class.
                    helixrs::CurveError::ReferenceDateMismatch(_) => {
                        PyValueError::new_err(e.to_string())
                    }
                    other => err(other),
                })?,
        })
    }
}

#[pymethods]
impl PyMarket {
    /// `copy.copy`: A market never changes, so the copy is the same value under a second handle.
    fn __copy__(&self) -> Self {
        self.clone()
    }

    /// `copy.deepcopy`, as `copy.copy`: what this holds is shared immutable
    /// data, so there is nothing further down to copy.
    fn __deepcopy__(&self, _memo: &Bound<'_, PyAny>) -> Self {
        self.clone()
    }

    /// `pickle` support: the market as the core's saved state, curves with
    /// their ladders and every snapshot it holds, and the object it fetches
    /// from beside it for `pickle` to save — read back the same market,
    /// fetching from that object again.
    fn __reduce__<'py>(&self, py: Python<'py>) -> PyResult<pickling::Reduced<'py>> {
        let rebuild = py.get_type::<Self>().getattr("_from_state")?.unbind();
        Ok((
            rebuild,
            (
                pickling::saved(py, &self.inner)?,
                pickling::source_of(py, Some(&self.inner)),
            ),
        ))
    }

    /// The market `__reduce__` saved. Not a constructor a caller writes.
    #[staticmethod]
    #[pyo3(signature = (state, source=None))]
    fn _from_state(
        py: Python<'_>,
        state: &[u8],
        source: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        Ok(PyMarket {
            inner: pickling::reattached(pickling::read(py, state)?, source)?,
        })
    }

    /// An empty market as of `as_of` — or, with no date, an undated market
    /// holding reference data only (recipes, counterparties, meeting
    /// schedules, the data source) and the fixing history.
    ///
    /// A market holds a snapshot per date and is *at* one of them: every curve
    /// pinned is checked against that date, and an undated market takes no
    /// dated input until it is moved to a date with `on`. The process default
    /// data source (`hlx.set_data_source`) is copied in here.
    #[new]
    #[pyo3(signature = (as_of = None))]
    pub(crate) fn new(
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> Self {
        PyMarket {
            inner: as_of.map_or_else(CoreMarket::undated, CoreMarket::new),
        }
    }

    /// The date this market is at, or `None` for an undated market.
    fn as_of(&self) -> Option<Date> {
        self.inner.as_of()
    }

    /// This market at `date`: the same reference data and fixing history,
    /// with the snapshot held at `date` current (an empty one where none is
    /// held). The snapshot current until now is kept, and comes back when the
    /// market is moved to its date again.
    fn on(&self, #[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> Self {
        PyMarket {
            inner: self.inner.clone().on(date),
        }
    }

    /// The dates this market holds a snapshot for, the current one included.
    fn dates(&self) -> Vec<Date> {
        self.inner.dates()
    }

    /// This market without its snapshot at `date`.
    fn without(&self, #[pyo3(from_py_with = crate::dates_arg::date)] date: Date) -> Self {
        PyMarket {
            inner: self.inner.clone().without(date),
        }
    }

    /// Every version of every print the market has seen, as `(index, date,
    /// known_on, source, value)`: `known_on` the date the version was known
    /// on, `source` `"fetched"` or `"pinned"` — a pin, known from the market's
    /// date when it was given, is read over any fetched version.
    fn fixing_history(&self) -> records::PyRecords {
        let rows = self.inner.fixing_history().versions();
        records::PyRecords::new(vec![
            (
                "index",
                Column::Text(rows.iter().map(|r| r.0.to_owned()).collect()),
            ),
            (
                "date",
                Column::Date(rows.iter().map(|r| Some(r.1)).collect()),
            ),
            (
                "known_on",
                Column::Date(rows.iter().map(|r| Some(r.2)).collect()),
            ),
            (
                "source",
                Column::Text(
                    rows.iter()
                        .map(|r| if r.3 { "pinned" } else { "fetched" }.to_owned())
                        .collect(),
                ),
            ),
            ("value", Column::Number(rows.iter().map(|r| r.4).collect())),
        ])
    }

    /// The object this market fetches from, or `None` where it is offline or
    /// none was ever set.
    fn data_source(&self, py: Python<'_>) -> Option<Py<PyAny>> {
        self.inner
            .data_source()
            .and_then(|s| sources::source_object(py, s))
    }

    /// This market fetching from `source` — any object with `fetch(demand,
    /// as_of)`, and `recipes(ask)` where it serves recipes — or, with `None`,
    /// offline: it never fetches, even where a default source is set.
    #[pyo3(signature = (source))]
    fn with_data_source(&self, source: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        let source = source.map(sources::data_source).transpose()?;
        Ok(PyMarket {
            inner: self.inner.clone().with_data_source(source),
        })
    }

    /// This market with every curve a list of helpers solves pinned under its
    /// roles. A helper is a `CalibrationInstrument` from `calibration.helpers` (or `par_calibration_instruments`,
    /// `cross_currency_calibration_instruments`, `bond_calibration_instrument`); the calibration instruments are grouped by the curve
    /// each solves — an overnight index's calibration instruments pin `discount(ccy)` and
    /// `projection(index)` as one curve, a term index's pin its projection over
    /// the discount this market holds, a deposit's pin `discount(ccy)`, a tenor
    /// basis calibration instrument pins its spread leg's projection over the held discount and
    /// base projection, a cross-currency basis calibration instrument pins the quoted leg's
    /// collateral discount — solved in turn, or together where one group reads
    /// a curve another solves. Two calibration instruments on one pillar raise `ValueError`
    /// naming both; a held curve this market lacks raises
    /// `MissingMarketInputError` naming it. `with_recipe_quotes` is this verb
    /// on the helpers a quote sheet binds to.
    #[pyo3(signature = (calibration_instruments, *, notional = 1.0, interpolation = crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"), tolerance = None))]
    #[allow(clippy::too_many_arguments)]
    fn with_curve_helpers(
        &self,
        py: Python<'_>,
        calibration_instruments: Vec<PyCalibrationInstrumentInput>,
        notional: f64,
        interpolation: crate::vocab::Named<helixrs::curves::interp::Interpolation>,
        tolerance: Option<&PyTolerance>,
    ) -> PyResult<Self> {
        let calibration_instruments = calibration_instruments_of(calibration_instruments);
        let options = helixrs::CalibrationOptions {
            notional,
            scheme: interpolation.value(),
            tolerance: tolerance_of(tolerance),
        };
        let market = self.inner.clone();
        let (pinned, _solves) = py
            .detach(|| {
                helixrs::calibrate_curve_helpers(&market, &calibration_instruments, &options)
            })
            .map_err(calibration_verb_err)?;
        Ok(Self { inner: pinned })
    }

    /// This market with the curves its recipe for `key` describes solved
    /// from `quotes` and pinned. `quotes` is the sheet as a desk reads it,
    /// `{template: {locator: value}}`: a locator is a tenor (`"4Y"`), a
    /// contract code (`"SEP27"`), a decision date, or a window as
    /// `"2026-10-29 - 2026-12-10"`, `"SEP27 - DEC27"`, or a `(start, end)`
    /// pair; the sheet is the grid. A rate future's value is its price, or
    /// `(price, convexity)` to state the convexity adjustment as a decimal
    /// rate: the curve fits the futures rate less it, and a price alone is an
    /// adjustment of zero. A template the recipe does not list, or a
    /// locator shape the template cannot take, raises `ValueError` naming it;
    /// so does an adjustment on a template that is not a rate future.
    #[pyo3(signature = (key, quotes, *, notional = 1.0, interpolation = crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"), tolerance = None))]
    #[allow(clippy::too_many_arguments)]
    fn with_recipe_quotes(
        &self,
        py: Python<'_>,
        key: &str,
        quotes: &Bound<'_, pyo3::types::PyDict>,
        notional: f64,
        interpolation: crate::vocab::Named<helixrs::curves::interp::Interpolation>,
        tolerance: Option<&PyTolerance>,
    ) -> PyResult<Self> {
        let spec = collateral_key(key);
        let sheet = quote_sheet(quotes)?;
        let options = helixrs::CalibrationOptions {
            notional,
            scheme: interpolation.value(),
            tolerance: tolerance_of(tolerance),
        };
        let market = self.inner.clone();
        let pinned = py
            .detach(|| market.with_recipe_quotes_using(&spec, &sheet, &options))
            .map_err(calibration_verb_err)?;
        Ok(Self { inner: pinned })
    }

    /// What `book` needs from outside to price on this market: the quote
    /// strips its curves' recipes name, the fixings its resets read, the FX
    /// spots its currencies convert through — and the curves no recipe
    /// builds. What this market already holds is not demanded. A source's
    /// `fetch(demand, as_of)` answers it.
    fn demand(&self, book: &PyBook) -> PyResult<sources::PyDemand> {
        Ok(sources::PyDemand {
            inner: self.inner.demand(&book.inner).map_err(err)?,
        })
    }

    /// What a source must answer for this market to hold `keys` — a list of
    /// `(kind, key)` pairs spelled as `contents()` lists them — with no book.
    /// The kinds are `discount`, `projection`, `fx`, `fixing`
    /// (`SERIES@YYYY-MM-DD`), `equity_spot`, `future_price`, `security` and
    /// `bond_quote`; any other raises `ValueError` naming it. A key this
    /// market already holds is not demanded, and a `security` key demands
    /// nothing here: `fetch` fills it from the source's `securities(ask)`.
    fn demand_of(&self, keys: Vec<(String, String)>) -> PyResult<sources::PyDemand> {
        Ok(sources::PyDemand {
            inner: self.inner.demand_of(&keys).map_err(value_err)?,
        })
    }

    /// This market with what it lacks fetched from its data source, in one
    /// call: `what` is a `Book` — everything its trades read — or a list of
    /// `(kind, key)` pairs spelled as `contents()` lists them
    /// (`[("discount", "USD"), ("fx", "EUR/USD")]`). The source's recipes
    /// where it serves them, the demand, one `fetch`, and the build. The
    /// receiver is unchanged. A `security` key, and the security of a
    /// `bond_quote` key the market does not hold, is asked of the source's
    /// `securities(ask)` first, so a quote's bond is held before its spread
    /// is solved; an identifier it does not answer raises `SnapshotError`
    /// naming it under the `security` family, before any `fetch`.
    ///
    /// Where nothing is missing no source is called. With no source, or
    /// offline, every demanded input is a gap. Raises `SnapshotError` whose
    /// `gaps` names every gap at once, `SourceError` with the source's own
    /// exception as its `__cause__`, and `ValueError` for a kind no source
    /// serves — before any call.
    fn fetch(&self, py: Python<'_>, what: &Bound<'_, PyAny>) -> PyResult<Self> {
        let market = self.inner.clone();
        let fetched = if let Ok(book) = what.extract::<PyRef<'_, PyBook>>() {
            let book = book.inner.clone();
            py.detach(|| market.fetch(&book))
        } else {
            // not-a-core-error: the argument's Python type is wrong; the core never saw it.
            let keys: Vec<(String, String)> = what.extract().map_err(|_| {
                pyo3::exceptions::PyTypeError::new_err(
                    "fetch takes a Book or a list of (kind, key) pairs as contents() lists them",
                )
            })?;
            py.detach(|| market.fetch_keys(&keys))
        };
        Ok(Self {
            inner: fetched.map_err(|e| sources::snapshot_err(py, e))?,
        })
    }

    /// This market with every input it fetched at its date asked of its data
    /// source again and rebuilt from the new answer, in one call. The
    /// receiver is unchanged, as are the snapshots at other dates. A source
    /// with a `refresh(demand, as_of)` method is asked through it, and any
    /// other through `fetch`; a bond quote that answer leaves out is asked of
    /// `refresh_securities(ask)`, or `securities(ask)`, where the source has
    /// one.
    ///
    /// An input pinned after it was fetched is neither asked nor replaced.
    /// Recipes are not asked again. A fixing printed differently replaces the
    /// version this date learnt. Where the market fetched nothing at its date
    /// no source is called. With no source, or offline, every fetched input
    /// is a gap. Raises `SnapshotError` whose `gaps` names every input no
    /// longer answered, and `SourceError` with the source's own exception as
    /// its `__cause__`.
    fn refresh(&self, py: Python<'_>) -> PyResult<Self> {
        let market = self.inner.clone();
        Ok(Self {
            inner: py
                .detach(|| market.refresh())
                .map_err(|e| sources::snapshot_err(py, e))?,
        })
    }

    /// This market with the recipes `source` (any object with a
    /// `recipes(ask)` method) holds for `book`'s keys joined in — only for
    /// keys this market's own recipes do not set, so the caller's win and a
    /// source's beat the shipped ones. The first step of `snapshot`, for an
    /// async connector that runs the rest itself.
    fn with_recipes_from(
        &self,
        py: Python<'_>,
        book: &PyBook,
        source: &Bound<'_, PyAny>,
    ) -> PyResult<Self> {
        let source = sources::PySource::new(source)?;
        Ok(Self {
            inner: self
                .inner
                .with_recipes_from(&book.inner, &source)
                .map_err(|e| sources::snapshot_err(py, e))?,
        })
    }

    /// This market holding `securities` — `bonds.BondSpec` values — in its
    /// security master, each under its own identifier with its aliases
    /// resolving to it. A security already held under an identifier is
    /// replaced, aliases included. The master is reference data: an undated
    /// market takes it, and every date the market holds sees it.
    ///
    /// An identifier or alias that already names a different security raises
    /// `ValueError` naming both, and the receiver is unchanged.
    fn with_securities(
        &self,
        securities: Vec<PyRef<'_, securities::PyBondSpec>>,
    ) -> PyResult<Self> {
        let specs: Vec<helixrs::BondStatic> = securities.iter().map(|s| s.inner.clone()).collect();
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_securities(specs)
                .map_err(value_err)?,
        })
    }

    /// The specification held under `id` — a canonical identifier or an
    /// alias.
    ///
    /// Raises:
    /// `MissingMarketInputError` naming `id` where no security is held under
    /// it; `try_security` hands back `None` instead.
    fn security(&self, id: &str) -> PyResult<securities::PyBondSpec> {
        self.inner
            .security(id)
            .map(|inner| securities::PyBondSpec { inner })
            .map_err(err)
    }

    /// The specification held under `id`, or `None` where the market holds
    /// none: absence as an ordinary answer, as `try_fixing` gives it.
    fn try_security(&self, id: &str) -> Option<securities::PyBondSpec> {
        self.inner
            .try_security(id)
            .map(|inner| securities::PyBondSpec { inner })
    }

    /// This market holding `value` as the quote of the security `id` — a
    /// canonical identifier or an alias — and the flat security spread that
    /// quote implies pinned under the security's canonical identifier, so a
    /// bond built with `security_spread=<that identifier>` values to the
    /// quote.
    ///
    /// `measure` says what `value` is: `"clean"` or `"dirty"`, a price per
    /// 100 face at the bond's settlement date; `"yield"`, a decimal on the
    /// security's own yield convention; or `"spread"`, a decimal pinned as it
    /// is. A price or a yield is solved as `bonds.z_spread` solves it, over
    /// the discount curve of the bond's currency, which this market must
    /// hold; pinning that curve again solves the spread again from the held
    /// quote.
    ///
    /// The derived spread is flat, so it reports no security-spread risk; pin
    /// a dated curve with `with_security_spread` for that.
    ///
    /// Raises:
    /// `MissingMarketInputError` naming `id` where no security is held under
    /// it, or naming the currency's discount curve where the market does not
    /// hold it; `PricingError` on an undated market; `SolveError` where no
    /// spread reprices the quote; `ValueError` for a measure that is none of
    /// the four.
    fn with_bond_quote(
        &self,
        py: Python<'_>,
        id: &str,
        value: f64,
        measure: crate::vocab::Named<helixrs::statics::securities::BondMeasure>,
    ) -> PyResult<Self> {
        let measure = measure.value();
        let market = &self.inner;
        Ok(Self {
            inner: py
                .detach(|| market.clone().with_bond_quote(id, value, measure))
                .map_err(err)?,
        })
    }

    /// The quote held for the security `id` — a canonical identifier or an
    /// alias — as `(value, measure)`, the measure a `BondMeasure`.
    ///
    /// Raises:
    /// `MissingMarketInputError` naming `id` where the market holds no quote
    /// for it; `try_bond_quote` hands back `None` instead.
    fn bond_quote(&self, id: &str) -> PyResult<(f64, crate::products::PyBondMeasure)> {
        self.inner
            .bond_quote(id)
            .map(|(value, measure)| (value, crate::products::PyBondMeasure::from(measure)))
            .map_err(err)
    }

    /// The quote held for the security `id` as `(value, measure)`, or `None`
    /// where the market holds none.
    fn try_bond_quote(&self, id: &str) -> Option<(f64, crate::products::PyBondMeasure)> {
        self.inner
            .try_bond_quote(id)
            .map(|(value, measure)| (value, measure.into()))
    }

    /// The bond held, or fetchable, under `id` — an ISIN, a FIGI, a ticker
    /// or any alias — at this market's date, as `bonds([id])` resolves it.
    /// This market is unchanged; the `bonds.MarketBond` returned holds the
    /// market it built.
    ///
    /// Raises:
    /// As `bonds`.
    fn bond(&self, py: Python<'_>, id: &str) -> PyResult<market_bond::PyMarketBond> {
        let market = self.inner.clone();
        let id = id.to_owned();
        py.detach(|| market.bond(&id))
            .map(|inner| market_bond::PyMarketBond { inner })
            .map_err(|e| market_bond::market_bond_err(py, e))
    }

    /// One `bonds.MarketBond` per identifier, in the order asked. What this
    /// market lacks is fetched from its own data source in two calls at
    /// most, however many bonds are asked: the statics it does not hold
    /// (its `securities(ask)`), then one `fetch` of the discount curve of
    /// every currency it does not hold and the quote of every bond with
    /// neither a quote nor a pinned spread. Where it holds everything, no
    /// source is called. This market is unchanged.
    ///
    /// Raises:
    /// `PricingError` on an undated market, before any call; `SnapshotError`
    /// whose `gaps` names every unanswered identifier under the `security`
    /// family, or every unanswered curve and quote, at once; `SourceError`
    /// where a source raised; the market's own refusal where a quote binds
    /// no spread.
    fn bonds(&self, py: Python<'_>, ids: Vec<String>) -> PyResult<Vec<market_bond::PyMarketBond>> {
        let market = self.inner.clone();
        py.detach(|| market.bonds(&ids))
            .map(|held| {
                held.into_iter()
                    .map(|inner| market_bond::PyMarketBond { inner })
                    .collect()
            })
            .map_err(|e| market_bond::market_bond_err(py, e))
    }

    /// What this market's last fetch asked for and got: `family`, `key`,
    /// `status` (`answered`, `missing`, `absent`, `unbound`) and `reason` —
    /// written by `fetch` and by `with_securities_from`, and empty on a
    /// market no fetch built. A book keeps its own in `Book.last_fetch`.
    fn last_fetch(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.last_fetch().records())
    }

    /// This market with the securities `source` holds for `ids` in its
    /// master. `source` is any object with a `securities(ask)` method
    /// returning a mapping of each asked identifier to its `bonds.BondSpec`,
    /// or a `SecurityAnswer` carrying quotes beside them;
    /// omitted, it is the market's own data source. The source is asked only
    /// for identifiers the market does not already hold, under any of their
    /// identifiers, and not at all where it holds every one. An identifier
    /// answered by a specification that does not itself list it is kept as an
    /// alias of that security.
    ///
    /// A security's reference data is always the latest the source holds.
    ///
    /// With `quotes` (the default), on a dated market, each identifier named
    /// whose security has neither a held quote nor a pinned spread also gets
    /// its quote at the market's date, bound as `with_bond_quote` binds it:
    /// `ask.quotes_as_of` is that date, quotes the source answers in a
    /// `SecurityAnswer` are bound directly, and the rest are asked of the
    /// market's own data source in one `fetch`. A market at a past date gets
    /// that date's price. An undated market, and `quotes=False`, fill
    /// reference data only. A quote that cannot be bound does not lose the
    /// reference data: the market comes back, and `last_fetch()` lists each
    /// identifier under the `bond_quote` family as `answered`, `missing` or
    /// `unbound` with the reason — the bond currency's discount curve not
    /// held, say. No curve is ever fetched here.
    ///
    /// Raises:
    /// `SnapshotError` whose `gaps` lists every identifier the source did not
    /// answer, as `family` `security`; `SourceError` where a source raised,
    /// its exception the cause; `ValueError` naming a specification the bond
    /// builder refuses, or one claiming an identifier another security holds.
    #[pyo3(signature = (ids, source = None, quotes = true))]
    fn with_securities_from(
        &self,
        py: Python<'_>,
        ids: Vec<String>,
        source: Option<&Bound<'_, PyAny>>,
        quotes: bool,
    ) -> PyResult<Self> {
        let filled = if let Some(object) = source {
            let source = sources::PySource::new(object)?;
            if !source.has(py, "securities") {
                return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                    "a security source needs a securities(ask) method; {} has none",
                    object.get_type().qualname()?
                )));
            }
            py.detach(|| self.inner.with_securities_from(&ids, &source, quotes))
        } else {
            let port = self
                .inner
                .data_source()
                .and_then(helixrs::DataSource::securities)
                .ok_or_else(|| {
                    PyValueError::new_err(
                        "with_securities_from needs a source: pass one, or give the market \
                         a data source with a securities(ask) method",
                    )
                })?;
            py.detach(|| self.inner.with_securities_from(&ids, port, quotes))
        };
        Ok(Self {
            inner: filled.map_err(|e| securities::fill_err(py, &e))?,
        })
    }

    /// This market with what `data` carries of `demand` built in — spots,
    /// fixings, then every curve — or, where anything demanded is missing, a
    /// `SnapshotError` whose `gaps` names every one. The receiver is
    /// unchanged. The last step of `snapshot`, and where an async connector
    /// hands back what it awaited.
    fn with_market_data(
        &self,
        py: Python<'_>,
        demand: &sources::PyDemand,
        data: &sources::PyMarketData,
    ) -> PyResult<Self> {
        let market = self.inner.clone();
        let (demand, data) = (demand.inner.clone(), data.inner.clone());
        Ok(Self {
            inner: py
                .detach(|| market.with_market_data(&demand, &data))
                .map_err(|e| sources::snapshot_err(py, e))?,
        })
    }

    /// The helpers `quotes` binds to under this market's recipe for `key`, in
    /// sheet order and unsolved, each built on `notional` — what
    /// `with_recipe_quotes` solves, for checking that every quote reprices on
    /// the market it marked. `with_recipe_quotes(key, quotes)` is
    /// `with_curve_helpers(recipe_calibration_instruments(key, quotes))`. Refuses exactly as
    /// `with_recipe_quotes` does, with the same `ValueError`.
    #[pyo3(signature = (key, quotes, *, notional = 1.0))]
    fn recipe_calibration_instruments(
        &self,
        key: &str,
        quotes: &Bound<'_, pyo3::types::PyDict>,
        notional: f64,
    ) -> PyResult<Vec<PyCalibrationInstrument>> {
        let sheet = quote_sheet(quotes)?;
        let calibration_instruments = helixrs::recipe_calibration_instruments_at(
            &self.inner,
            &collateral_key(key),
            &sheet,
            notional,
        )
        .map_err(value_err)?;
        Ok(calibration_instruments
            .into_iter()
            .map(|inner| PyCalibrationInstrument { inner })
            .collect())
    }

    /// The quotes each recipe-built curve was solved without, as overlapping
    /// an earlier segment of its recipe: one row per quote, with `curve` (the
    /// discount curve the recipe solved, as `curve()` spells it), `template`,
    /// `locator`, `value`, `overlapped_by` (the kept quote whose pillar it
    /// overlaps) and `handover` (that pillar). Empty where no recipe build
    /// dropped a quote, and for a curve pinned again since.
    fn dropped_quotes(&self) -> records::PyRecords {
        let rows = self.inner.dropped_quotes();
        records::PyRecords::new(vec![
            (
                "curve",
                Column::Text(rows.iter().map(|(id, _)| id.to_string()).collect()),
            ),
            (
                "template",
                Column::Text(rows.iter().map(|(_, q)| q.template.clone()).collect()),
            ),
            (
                "locator",
                Column::Text(rows.iter().map(|(_, q)| q.locator.to_string()).collect()),
            ),
            (
                "value",
                Column::Number(rows.iter().map(|(_, q)| q.value).collect()),
            ),
            (
                "overlapped_by",
                Column::Text(rows.iter().map(|(_, q)| q.overlapped_by.clone()).collect()),
            ),
            (
                "handover",
                Column::Date(rows.iter().map(|(_, q)| Some(q.handover)).collect()),
            ),
        ])
    }

    /// Pins `curve` as the discount curve for cash flows in `currency` under
    /// `collateral` — the currency's own curve where `collateral` is omitted
    /// or is `currency`, the key `{currency}-CSA-{collateral}` otherwise.
    #[pyo3(signature = (currency, curve, *, collateral=None))]
    pub(crate) fn with_discount(
        &self,
        currency: &str,
        curve: &PyDiscountCurve,
        collateral: Option<&str>,
    ) -> PyResult<Self> {
        let key = discount_key(currency, collateral)?;
        self.check_date(&key.to_string(), curve.reference_date())?;
        Ok(Self {
            inner: self.inner.clone().with_discount(key, curve.pinned()?),
        })
    }

    /// Pins `curve` as the projection curve for `index`.
    ///
    /// `index` is either a registry code — checked, and refused naming the
    /// registered set if it names nothing — or an `Index`, which has already
    /// established what it is and needs no lookup. An index built from
    /// conventions is therefore pinnable without being registered first; the
    /// check exists to catch a mistyped string, and a value is not one.
    fn with_projection(&self, index: &Bound<'_, PyAny>, curve: &PyDiscountCurve) -> PyResult<Self> {
        self.projecting(crate::indices::projection_key(index)?, curve)
    }

    /// Pins `curve` as the repo (financing) curve under `key`.
    pub(crate) fn with_repo_curve(&self, key: &str, curve: &PyDiscountCurve) -> PyResult<Self> {
        self.check_date(key, curve.reference_date())?;
        Ok(Self {
            inner: self.inner.clone().with_repo_curve(key, curve.pinned()?),
        })
    }

    /// Pins `spread` under `repo(KEY)` declared over `over` — a discount key
    /// spelled `discount(USD)` or another repo key spelled `repo(USD)` — so a
    /// special sits over GC and GC over the overnight curve. Resolving the key
    /// adds the spreads in simple-rate space, `1/P = 1/P_base + Σ s·τ`; the
    /// base's risk stays on its own axis and each spread's lands on the repo
    /// axis. `spread` is a `RepoSpreadCurve`, or a curve read back from
    /// `curve("repo(KEY)")`.
    pub(crate) fn with_repo_spread(
        &self,
        key: &str,
        spread: &Bound<'_, PyAny>,
        over: &str,
    ) -> PyResult<Self> {
        let spread = if let Ok(s) = spread.extract::<stores::PyRepoSpreadCurve>() {
            s.inner
        } else if let Ok(c) = spread.extract::<PyRef<'_, PyDiscountCurve>>() {
            Arc::clone(&c.inner)
        } else {
            return Err(pyo3::exceptions::PyTypeError::new_err(
                "with_repo_spread takes a RepoSpreadCurve",
            ));
        };
        if !matches!(spread.as_ref(), helixrs::Curve::RepoSpread(_)) {
            return Err(PyValueError::new_err(format!(
                "repo({key}) takes a repo spread; pin a whole repo curve with with_repo_curve"
            )));
        }
        let parsed: helixrs::CurveId = over
            .parse()
            .map_err(|e| PyValueError::new_err(format!("{e}")))?;
        if !matches!(
            parsed,
            helixrs::CurveId::Discount(_) | helixrs::CurveId::Repo(_)
        ) {
            return Err(PyValueError::new_err(format!(
                "repo({key}) can only be declared over discount(...) or repo(...), not {over}"
            )));
        }
        {
            use helixrs::YieldCurve;
            self.check_date(
                key,
                helixrs::market::context::ResolvedCurve::<f64>::lift(&spread).reference_date(),
            )?;
        }
        Ok(Self {
            inner: self.inner.clone().with_repo_spread(key, spread, parsed),
        })
    }

    /// Cash flows in `currency` under `collateral` discounted through hub
    /// currency `via`: `discount({currency}-CSA-{collateral})` reads
    /// `D(collateral) · D(currency under via) / D(collateral under via)`,
    /// composed at pricing from the three keys, so its risk lands on them.
    #[pyo3(signature = (currency, via, *, collateral))]
    fn with_discount_via(&self, currency: &str, via: &str, collateral: &str) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_discount_via(
                    crate::currency(currency)?,
                    crate::currency(via)?,
                    crate::collateral(collateral)?,
                )
                .map_err(|e| PyValueError::new_err(e.to_string()))?,
        })
    }

    /// The hub `currency` under `collateral` was declared derived through
    /// (`with_discount_via`), or `None` for a curve held any other way —
    /// beside its `discount` row in `contents()`, what declares it again.
    #[pyo3(signature = (currency, *, collateral))]
    fn discount_via(&self, currency: &str, collateral: &str) -> PyResult<Option<String>> {
        Ok(self
            .inner
            .discount_via(crate::currency(currency)?, crate::collateral(collateral)?)
            .map(|c| c.code().to_owned()))
    }

    /// The key `repo(KEY)` is declared over — `discount(USD)`, `repo(USD)` —
    /// or `None` for a whole repo curve or an absent key.
    fn repo_base(&self, key: &str) -> Option<String> {
        self.inner.repo_base(key).map(ToString::to_string)
    }

    /// Pins `curve` as the security spread under `key` — dated or flat.
    pub(crate) fn with_security_spread(
        &self,
        key: &str,
        curve: &stores::PySpreadCurve,
    ) -> PyResult<Self> {
        {
            use helixrs::YieldCurve;
            self.check_date(
                key,
                helixrs::market::context::ResolvedCurve::<f64>::lift(&curve.inner).reference_date(),
            )?;
        }
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_security_spread(key, Arc::clone(&curve.inner)),
        })
    }

    /// Pins the survival curve under `reference` — a credit identity spelled
    /// `ENTITY/SENIORITY/DOCCLAUSE/CCY` for a single name or
    /// `FAMILY.SERIESvVERSION` for an index — with its market recovery when
    /// given. A bare entity is refused: the identity fills no tier or clause
    /// in, so two curves on one issuer cannot collide.
    #[pyo3(signature = (reference, curve, recovery = None))]
    pub(crate) fn with_credit_curve(
        &self,
        reference: &str,
        curve: &PySurvivalCurve,
        recovery: Option<f64>,
    ) -> PyResult<Self> {
        let id = credit_id(reference)?;
        {
            use helixrs::curves::survival::SurvivalProbability;
            self.check_date(
                reference,
                helixrs::market::context::ResolvedCredit::<f64>::lift(&curve.inner, None)
                    .reference_date(),
            )?;
        }
        let pinned = helixrs::market::store::PinnedSurvival::from(Arc::clone(&curve.inner));
        let pinned = match &curve.provenance {
            None => pinned,
            Some(p) => pinned
                .with_provenance(Arc::clone(p))
                .expect("a bootstrap's curve and ladder come out of one solve"),
        };
        let pinned = match &curve.refit {
            None => pinned,
            Some(refit) => pinned.with_refit(Arc::clone(refit)),
        };
        Ok(Self {
            inner: self.inner.clone().with_credit_curve(id, pinned, recovery),
        })
    }

    /// This market with the survival curve a ladder of CDS quotes implies
    /// pinned under `reference`, with `recovery` — the build a fetch runs for a
    /// credit curve a source answers, with the quotes in hand and no source.
    ///
    /// `quotes` is a list of `(tenor, quote, kind)` in increasing tenor, as
    /// `MarketData(credit=...)` takes them: `"spread"` a par spread, `"quoted"`
    /// a quoted (conventional) spread, `"upfront"` a fraction of notional,
    /// positive where the protection buyer pays. `coupon` is the running
    /// coupon the upfronts and quoted spreads are quoted against, required
    /// where the ladder holds either. Each tenor is the standard contract of
    /// the identity on this market's date — an index series on its own
    /// maturity — solved on the own-collateral discount curve of the curve's
    /// currency, which the market must hold.
    ///
    /// A quoted spread is converted to an upfront first (`quoted_to_upfront`)
    /// and **pinned as that upfront**: a `credit_quotes(...)` scenario on the
    /// curve moves upfronts for those tenors, not spreads.
    ///
    /// Replaces a curve already held under `reference`. Raises `ValueError` for a
    /// ladder that states no curve or a market without the discount curve, and
    /// `CalibrationError` naming the curve where the ladder does not solve.
    #[pyo3(signature = (reference, quotes, *, recovery, coupon = None))]
    fn with_credit_quotes(
        &self,
        py: Python<'_>,
        reference: &str,
        quotes: Vec<(
            crate::Tenor,
            f64,
            crate::vocab::Named<helixrs::CreditQuoteKind>,
        )>,
        recovery: f64,
        coupon: Option<f64>,
    ) -> PyResult<Self> {
        let ladder = helixrs::CreditQuotes {
            credit: credit_id(reference)?,
            observed: self.inner.reference_date(),
            recovery,
            coupon,
            entries: sources::credit_entries(quotes),
        };
        let market = self.inner.clone();
        let built = py.detach(|| {
            market.with_credit_quotes_using(&ladder, &helixrs::CalibrationOptions::default())
        });
        Ok(Self {
            inner: built.map_err(|e| credit_quote_err(py, e))?,
        })
    }

    /// The upfront a quoted (conventional) `spread` means for the standard
    /// contract of `reference` at `tenor`, carrying `coupon`: a fraction of
    /// notional, positive where the protection buyer pays.
    ///
    /// The market's conversion: the one flat hazard at which the contract
    /// struck at `spread` is worth nothing at `recovery`, and the upfront of
    /// the contract at `coupon` on it, discounted on the own-collateral curve
    /// of the curve's currency. It is what a fetch does to a `"quoted"` entry.
    /// Pins nothing. Raises `ValueError` for a number that is not one, a
    /// recovery outside `[0, 1)`, a tenor the contract does not have, or a
    /// market without the discount curve.
    #[pyo3(signature = (reference, tenor, spread, *, coupon, recovery))]
    fn quoted_to_upfront(
        &self,
        py: Python<'_>,
        reference: &str,
        tenor: crate::Tenor,
        spread: f64,
        coupon: f64,
        recovery: f64,
    ) -> PyResult<f64> {
        let id = credit_id(reference)?;
        let tenor = tenor.0;
        py.detach(|| {
            self.inner.quoted_to_upfront_using(
                &id,
                tenor,
                spread,
                coupon,
                recovery,
                &helixrs::CalibrationOptions::default(),
            )
        })
        .map_err(|e| credit_quote_err(py, e))
    }

    /// The quoted (conventional) spread an `upfront` means for the standard
    /// contract of `reference` at `tenor`, carrying `coupon`: the inverse of
    /// `quoted_to_upfront`, on the same flat hazard. Pins nothing, and raises
    /// as it does.
    #[pyo3(signature = (reference, tenor, upfront, *, coupon, recovery))]
    fn upfront_to_quoted(
        &self,
        py: Python<'_>,
        reference: &str,
        tenor: crate::Tenor,
        upfront: f64,
        coupon: f64,
        recovery: f64,
    ) -> PyResult<f64> {
        let id = credit_id(reference)?;
        let tenor = tenor.0;
        py.detach(|| {
            self.inner.upfront_to_quoted_using(
                &id,
                tenor,
                upfront,
                coupon,
                recovery,
                &helixrs::CalibrationOptions::default(),
            )
        })
        .map_err(|e| credit_quote_err(py, e))
    }

    /// Pins `curve` as the index-level curve for inflation `index`.
    fn with_inflation_curve(
        &self,
        index: &Bound<'_, PyAny>,
        curve: &PyInflationCurve,
    ) -> PyResult<Self> {
        self.inflating(&crate::indices::inflation_key(index)?, curve)
    }

    /// Pins `surface` as the credit vol surface for `reference` — the identity
    /// its credit curve is under, a single name's or an index's — what a CDS
    /// option on it reads.
    pub(crate) fn with_credit_vols(
        &self,
        reference: &str,
        surface: &PyCreditVolSurface,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_credit_vols(credit_id(reference)?, surface.inner.clone()),
        })
    }

    /// Pins `curve` as the base-correlation skew for the credit index
    /// `credit_index`, spelled `FAMILY.SERIESvVERSION` (`"CDX.NA.IG.46v1"`).
    pub(crate) fn with_base_correlation(
        &self,
        credit_index: &str,
        curve: &PyBaseCorrelation,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_base_correlation(credit_index_id(credit_index)?, Arc::clone(&curve.inner)),
        })
    }

    /// Pins a basket's asset correlation under `key` — what an nth-to-default
    /// basket booked with `correlation_key=key` reads — as one risk parameter
    /// on the correlation axis. A correlation outside `[0, 1)` raises
    /// `ValueError`.
    fn with_basket_correlation(&self, key: &str, correlation: f64) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_basket_correlation(key, correlation)
                .map_err(value_err)?,
        })
    }

    /// Pins a credit index's Amraoui–Hitier recovery floor — what a tranche
    /// booked with `recovery_floor="Market"` on that index reads — as one
    /// risk parameter on the recovery axis. `credit_index` is the index the
    /// base correlation is keyed by (`"CDX.NA.IG.46v1"`). A floor outside
    /// `[0, 1)` raises `ValueError`.
    fn with_recovery_floor(&self, credit_index: &str, floor: f64) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_recovery_floor(credit_index_id(credit_index)?, floor)
                .map_err(value_err)?,
        })
    }

    /// Pins a credit index's double-t degrees of freedom — what a tranche
    /// booked with `factor_dof="Market", idiosyncratic_dof="Market"` on that
    /// index reads — as two risk parameters on the correlation axis. A degree
    /// of freedom not above 2 raises `ValueError`.
    fn with_copula_dof(
        &self,
        credit_index: &str,
        factor_dof: f64,
        idiosyncratic_dof: f64,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_copula_dof(
                    credit_index_id(credit_index)?,
                    factor_dof,
                    idiosyncratic_dof,
                )
                .map_err(value_err)?,
        })
    }

    /// Pins the correlation between two swap indices' rates — what a CMS
    /// spread coupon booked with `correlation="Market"` on those indices
    /// reads — on the correlation axis. `index` and `other` are swap-index
    /// codes (`"EUR-EURIBOR-6M-IRS-10Y"`), in either order. `correlation` is a
    /// number (the flat mark, one risk parameter) or a
    /// `curves.CmsSpreadCorrelationCurve` by option expiry (one per pillar,
    /// read at each coupon's fixing). A correlation outside `[-1, 1]` raises
    /// `ValueError`.
    fn with_cms_spread_correlation(
        &self,
        index: &str,
        other: &str,
        correlation: stores::PyCmsSpreadCorrelationInput,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_cms_spread_correlation(
                    index,
                    other,
                    helixrs::CmsSpreadCorrelationCurve::from(correlation),
                )
                .map_err(value_err)?,
        })
    }

    /// Pins past fixings as `(index, date, value)` observations.
    ///
    /// They replace the prints pinned before; a print pinned again keeps what
    /// earlier dates knew of it, so pinning the full set each day leaves every
    /// earlier date as it was.
    ///
    /// The key is validated where it is published, exactly as `with_projection`
    /// validates its own — the two binders key the same namespace. A string
    /// must be a registered index code in its registered casing, or a
    /// well-formed FX key such as `"FX-EURUSD"` (FX fixings are a namespace no
    /// registry holds, so their keys are checked for shape); anything else
    /// raises naming the offending observation and the registered indices,
    /// because a fixing stored under a spelling no coupon carries is never
    /// read. An `Index` value publishes without a lookup, under the name a leg
    /// on that index would carry, and so does a string naming a curve this
    /// market already pins — an inflation key, or the code of a bespoke index
    /// bound as a value.
    pub(crate) fn with_fixings(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::keyed_dated_values)] observations: Vec<(
            Bound<'_, PyAny>,
            Date,
            f64,
        )>,
    ) -> PyResult<Self> {
        let observations = observations
            .iter()
            .map(|(key, date, value)| {
                let key = match crate::indices::fixing_key(key)? {
                    // A key this market already pins a curve under is the
                    // caller's namespace, not a typo to catch: an inflation
                    // level is published under the string `with_inflation_curve`
                    // took, and a bespoke rate index bound as a value pins its
                    // projection under the name its legs carry — both drawn
                    // from no registry, both read back under that spelling.
                    helixrs::FixingKey::Typed(s)
                        if self.inner.has_inflation(&s) || self.inner.has_projection(&s) =>
                    {
                        helixrs::FixingKey::Resolved(s)
                    }
                    other => other,
                };
                Ok((key, *date, *value))
            })
            .collect::<PyResult<Vec<_>>>()?;
        let store = FixingStore::from_observations_checked(&observations).map_err(err)?;
        Ok(Self {
            inner: self.inner.clone().with_fixings(store),
        })
    }

    /// The rate `index` fixed at on `date`.
    ///
    /// Raises when the observation was never published, naming both — a
    /// historical reset that should have been observed and was not is a data
    /// problem, and returning a zero or projecting one hides it. Use
    /// `try_fixing` where absence is an ordinary answer.
    ///
    /// The key is the one the observation was pinned under, which is also the
    /// one the pricer reads: a coupon carries the index string its leg was built
    /// from, and the store is keyed by that string literally. Reading under a
    /// different spelling of the same index would hand back a number the pricer
    /// could not find.
    fn fixing(
        &self,
        index: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> PyResult<f64> {
        self.inner.fixing(index, date).map_err(err)
    }

    /// The rate `index` fixed at on `date`, or `None` if it was never published.
    ///
    /// For deciding *whether* a reset has been observed, where absence is an
    /// ordinary answer rather than a failure. The distinction the core draws
    /// between absent and failed survives the crossing.
    fn try_fixing(
        &self,
        index: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> Option<f64> {
        self.inner.try_fixing(index, date)
    }

    /// This market carrying `schedule` as the bank's calendar of decisions:
    /// reference data, not a market input, so it moves no value and leaves
    /// equality untouched. A policy window opened on one of its effective
    /// dates is named by that decision on the curve, in risk rows and in the
    /// par ladder; where no schedule is pinned the seeded one answers.
    fn with_meetings(&self, schedule: &calendars::PyMeetingSchedule) -> Self {
        PyMarket {
            inner: self.inner.clone().with_meetings(schedule.inner.clone()),
        }
    }

    /// The schedule pinned for `bank`, the seeded one where none is, or
    /// `None` for a bank with neither.
    fn try_meetings(
        &self,
        bank: crate::vocab::Named<helixrs::CentralBank>,
    ) -> Option<calendars::PyMeetingSchedule> {
        self.inner
            .try_meetings(&bank.value())
            .map(|inner| calendars::PyMeetingSchedule { inner })
    }

    /// This market carrying `counterparties` as the master a draft's
    /// counterparty is resolved from: reference data, not a market input, so
    /// it moves no value and leaves equality untouched.
    fn with_counterparties(&self, counterparties: Vec<PyRef<'_, PyCounterparty>>) -> Self {
        let master = counterparties
            .iter()
            .fold(helixrs::Counterparties::new(), |m, c| {
                m.with(c.inner.clone())
            });
        PyMarket {
            inner: self.inner.clone().with_counterparties(master),
        }
    }

    /// The counterparty under `acronym`, or `None` on a market given no
    /// master or an acronym it does not hold.
    fn try_counterparty(&self, acronym: &str) -> Option<PyCounterparty> {
        self.inner
            .try_counterparty(acronym)
            .map(|c| PyCounterparty { inner: c.clone() })
    }

    /// How the curves this market does **not** hold would be built, as
    /// `(key, curve, role, template, window)`.
    ///
    /// One row per recipe segment, plus one per projection source. The
    /// `key` column carries the canonical collateral spelling, so every listed
    /// row is addressable through `recipe` rather than merely readable. A
    /// bare market lists the shipped base.
    fn recipes(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.recipes())
    }

    /// Every stored input's identifier, as `(kind, key)` pairs.
    ///
    /// The kinds name the pins that fill the stores, so a row reads as the call
    /// that would put it back, and the keys are the spellings a risk row prints
    /// and a scenario leg parses — so every listed row is **addressable**, not
    /// merely readable.
    ///
    /// Recipes are not listed: they describe curves this market does *not*
    /// hold, and are read through `recipes()` and `recipe(key)`. The `as_of`
    /// date is not a row either — every market has one, so it is a property of
    /// the listing rather than an entry in it, and `as_of()` reports it.
    fn contents(&self) -> Vec<(String, String)> {
        self.inner
            .contents()
            .into_iter()
            .map(|(kind, key)| (kind.to_owned(), key))
            .collect()
    }

    fn __repr__(&self) -> String {
        let mut by_kind: std::collections::BTreeMap<&str, Vec<String>> =
            std::collections::BTreeMap::new();
        let contents = self.inner.contents();
        for (kind, key) in &contents {
            by_kind.entry(kind).or_default().push(key.clone());
        }
        // The date leads: a market holding nothing still says what it is a
        // market as of — or that it has no date yet — and which other dates
        // it holds snapshots for.
        let mut parts = vec![
            self.inner
                .as_of()
                .map_or_else(|| "undated".to_owned(), |d| d.to_string()),
        ];
        let others: Vec<String> = self
            .inner
            .dates()
            .into_iter()
            .filter(|d| Some(*d) != self.inner.as_of())
            .map(|d| d.to_string())
            .collect();
        if !others.is_empty() {
            parts.push(format!("also holds: {}", others.join(", ")));
        }
        for (kind, keys) in by_kind {
            // A fixing store is a count, not a list: a market carrying a year
            // of observations would otherwise print a page.
            if kind == "fixing" {
                parts.push(format!("fixings: {}", keys.len()));
            } else {
                parts.push(format!("{kind}: {}", keys.join(", ")));
            }
        }
        format!("MarketContext({})", parts.join("; "))
    }

    fn __eq__(&self, other: &Self) -> bool {
        self.inner == other.inner
    }

    /// The discount factor a trade financed on `repo(KEY)` reads on `date`: a
    /// spread chain composed onto its base, `1/P = 1/P_base + Σ s·τ`, as
    /// pricing composes it; a whole repo curve as pinned. `curve("repo(KEY)")`
    /// reads back what was pinned, which for a spread is the spread alone.
    fn repo_discount(
        &self,
        key: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
    ) -> PyResult<f64> {
        self.inner.repo_discount(key, date).map_err(err)
    }

    /// The discount factor cash flows in `currency` under `collateral` read
    /// on `date`, as pricing reads it: a curve derived via a hub composed from
    /// its three sources, any other as pinned. `collateral` defaults to the
    /// currency's own.
    #[pyo3(signature = (currency, date, *, collateral=None))]
    fn discount_factor(
        &self,
        currency: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] date: Date,
        collateral: Option<&str>,
    ) -> PyResult<f64> {
        let ccy = crate::currency(currency)?;
        let coll = collateral
            .map(crate::collateral)
            .transpose()?
            .unwrap_or(ccy);
        self.inner.discount_factor(ccy, coll, date).map_err(err)
    }

    /// The curve pinned under `id`, with the ladder it was pinned with
    /// reattached — so a curve read out of one market and pinned into another
    /// still carries the par risk a ladder reads.
    ///
    /// `id` is the spelling `contents()` lists and a risk row prints, e.g.
    /// `discount(USD)` or `projection(USD-SOFR)`.
    ///
    /// Raises:
    ///
    /// `ValueError` for an unparseable id; `PricingError` naming the held keys
    /// for a curve this market does not hold. A `credit(...)` or
    /// `inflation(...)` id is refused naming the reader that serves it — those
    /// are different curve types and cross as different classes.
    fn curve(&self, id: &str) -> PyResult<PyDiscountCurve> {
        let parsed: helixrs::CurveId = id
            .parse()
            .map_err(|e| PyValueError::new_err(format!("{e}")))?;
        match parsed {
            helixrs::CurveId::Credit(entity) => {
                return Err(PyValueError::new_err(format!(
                    "credit({entity}) is a survival curve, not a discount curve; \
                     read it with credit_curve({entity:?})"
                )));
            }
            helixrs::CurveId::Inflation(index) => {
                return Err(PyValueError::new_err(format!(
                    "inflation({index}) is an inflation curve, not a discount curve; \
                     read it with inflation_curve({index:?})"
                )));
            }
            _ => {}
        }
        let (curve, provenance) = self
            .inner
            .curve(&parsed)
            .ok_or_else(|| err(self.inner.missing_curve(&parsed)))?;
        Ok(PyDiscountCurve {
            inner: curve,
            provenance,
            refit: self.inner.curve_refit(&parsed).cloned(),
        })
    }

    /// The survival curve and stated recovery pinned for `entity`.
    ///
    /// The recovery comes back with the curve because it is the assumption the
    /// quote carries: a survival curve without it has unrecoverable units.
    ///
    /// Raises:
    /// `PricingError` naming the identity where the market pins no credit
    /// for it; `ValueError` for a spelling that is no identity.
    fn credit_curve(&self, reference: &str) -> PyResult<(PySurvivalCurve, Option<f64>)> {
        let id = credit_id(reference)?;
        let (curve, recovery) = self.inner.credit_curve(&id).map_err(err)?;
        let provenance = self.inner.provenance(&CurveId::Credit(id.clone())).cloned();
        Ok((
            PySurvivalCurve {
                inner: curve,
                provenance,
                refit: self.inner.survival_refit(&id).cloned(),
            },
            recovery,
        ))
    }

    /// The credit volatility surface pinned for `reference`.
    ///
    /// Raises:
    /// `PricingError` naming the identity where the market pins no surface.
    fn credit_vols(&self, reference: &str) -> PyResult<PyCreditVolSurface> {
        let id = credit_id(reference)?;
        self.inner
            .credit_vols(&id)
            .cloned()
            .map(|inner| PyCreditVolSurface { inner })
            .map_err(err)
    }

    /// The base correlation pinned under `credit_index`.
    ///
    /// Raises:
    /// `PricingError` naming the index where the market pins none.
    fn base_correlation(&self, credit_index: &str) -> PyResult<stores::PyBaseCorrelation> {
        let index = credit_index_id(credit_index)?;
        self.inner
            .base_correlation(&index)
            .map(|inner| stores::PyBaseCorrelation { inner })
            .ok_or_else(|| err(helixrs::PricingError::MissingBaseCorrelation { index }))
    }

    /// The basket correlation pinned under `key`.
    ///
    /// Raises:
    /// `PricingError` naming the key where the market pins none.
    fn basket_correlation(&self, key: &str) -> PyResult<f64> {
        self.inner.basket_correlation(key).ok_or_else(|| {
            err(helixrs::PricingError::MissingBasketCorrelation {
                basket: key.to_owned(),
            })
        })
    }

    /// The recovery floor pinned for `credit_index`.
    ///
    /// Raises:
    /// `PricingError` naming the index where the market pins none.
    fn recovery_floor(&self, credit_index: &str) -> PyResult<f64> {
        let index = credit_index_id(credit_index)?;
        self.inner
            .recovery_floor(&index)
            .ok_or_else(|| err(helixrs::PricingError::MissingRecoveryFloor { index }))
    }

    /// The double-t degrees of freedom `(factor_dof, idiosyncratic_dof)`
    /// pinned for `credit_index`.
    ///
    /// Raises:
    /// `PricingError` naming the index where the market pins none.
    fn copula_dof(&self, credit_index: &str) -> PyResult<(f64, f64)> {
        let index = credit_index_id(credit_index)?;
        self.inner
            .copula_dof(&index)
            .ok_or_else(|| err(helixrs::PricingError::MissingCopulaDof { index }))
    }

    /// The CMS spread correlation pinned for the swap indices `index` and
    /// `other`, in either order — the flat mark or the term structure.
    ///
    /// Raises:
    /// `PricingError` naming the pair where the market pins none.
    fn cms_spread_correlation(
        &self,
        index: &str,
        other: &str,
    ) -> PyResult<stores::PyCmsSpreadCorrelationCurve> {
        self.inner
            .cms_spread_correlation(index, other)
            .map(|curve| stores::PyCmsSpreadCorrelationCurve {
                inner: curve.clone(),
            })
            .ok_or_else(|| {
                err(helixrs::PricingError::missing_cms_spread_correlation(
                    index, other,
                ))
            })
    }

    /// The FX rate pinned for `base`/`quote`, as it was given.
    ///
    /// **What was pinned, not what can be derived.** A cross the market reaches
    /// only by triangulating through a pivot is a valuation-time derivation;
    /// this reports the input, so a market can be rebuilt from its own
    /// contents without inventing quotes it never held. A pinned `EURUSD` does
    /// not make `USDEUR` readable here.
    ///
    /// Raises:
    /// `PricingError` naming the pair where the market pins no quote for it.
    fn fx_rate(&self, base: &str, quote: &str) -> PyResult<f64> {
        let pair = helixrs::CurrencyPair::new(currency(base)?, currency(quote)?);
        self.inner.fx_rate(pair).ok_or_else(|| {
            err(helixrs::MarketDataError::MissingFxRate {
                pair: pair.to_string().into_boxed_str(),
            })
        })
    }

    /// The date the quote for `base`/`quote` settles on: the pair's spot
    /// date off the market's reference date, as the pin dated it. `None`
    /// where the market holds no quote for the pair.
    fn fx_settlement(&self, base: &str, quote: &str) -> PyResult<Option<Date>> {
        Ok(self.inner.fx_settlement(helixrs::CurrencyPair::new(
            currency(base)?,
            currency(quote)?,
        )))
    }

    /// The rate `base`/`quote` converts at today: the quote carried from its
    /// settlement date through each currency's discount curve under
    /// `collateral` where the market holds one, and its own curve otherwise
    /// — each currency's own where `collateral` is omitted. What a valuation
    /// converts a foreign value at, and what a book translates under a
    /// trade's collateral; `fx_rate` is the quote itself.
    #[pyo3(signature = (base, quote, *, collateral = None))]
    fn fx_rate_today(&self, base: &str, quote: &str, collateral: Option<&str>) -> PyResult<f64> {
        let pair = helixrs::CurrencyPair::new(currency(base)?, currency(quote)?);
        match collateral {
            Some(collateral) => self
                .inner
                .fx_rate_today_under(pair, currency(collateral)?)
                .map_err(err),
            None => self
                .inner
                .fx_rate_today(pair, pair.base, pair.quote)
                .map_err(err),
        }
    }

    /// The FX volatility surface pinned for `base`/`quote`.
    ///
    /// Takes the pair because the store holds one surface per pair, which is
    /// what `with_fx_vols` puts there — the surface carries its own pair.
    ///
    /// Raises:
    /// `PricingError` naming the pair where the market pins no surface.
    fn fx_vols(&self, base: &str, quote: &str) -> PyResult<stores::PyFxVolSurface> {
        let pair = helixrs::CurrencyPair::new(currency(base)?, currency(quote)?);
        self.inner
            .fx_vols(pair)
            .cloned()
            .map(|inner| stores::PyFxVolSurface { inner })
            .map_err(err)
    }

    /// The swaption volatility surface pinned for `currency`.
    ///
    /// Raises:
    /// `PricingError` naming the currency where the market pins no surface.
    fn swaption_vols(&self, currency: &str) -> PyResult<stores::PyRateVolSurface> {
        let ccy = crate::currency(currency)?;
        self.inner
            .swaption_vols(ccy)
            .cloned()
            .map(|inner| stores::PyRateVolSurface { inner })
            .map_err(err)
    }

    /// The bond-yield volatility surface pinned under `key`: a currency
    /// code, or the security an option names.
    ///
    /// Raises:
    /// `PricingError` naming the key where the market pins no surface.
    fn bond_yield_vols(&self, key: &str) -> PyResult<stores::PyRateVolSurface> {
        self.inner
            .bond_yield_vols(key)
            .cloned()
            .map(|inner| stores::PyRateVolSurface { inner })
            .map_err(err)
    }

    /// The cap volatility surface pinned for `currency`.
    ///
    /// Raises:
    /// `PricingError` naming the currency where the market pins no surface.
    fn cap_vols(&self, currency: &str) -> PyResult<stores::PyRateVolSurface> {
        let ccy = crate::currency(currency)?;
        self.inner
            .cap_vols(ccy)
            .cloned()
            .map(|inner| stores::PyRateVolSurface { inner })
            .map_err(err)
    }

    /// The year-on-year inflation optionlet vol surface pinned for the price
    /// index `index`.
    ///
    /// Raises:
    /// `PricingError` naming the index where the market pins no surface.
    fn yoy_vols(&self, index: &str) -> PyResult<stores::PyYoyVolSurface> {
        self.inner
            .yoy_vols(index)
            .cloned()
            .map(|inner| stores::PyYoyVolSurface { inner })
            .map_err(err)
    }

    /// The zero-coupon CPI option vol surface pinned for the price index
    /// `index`.
    ///
    /// Raises:
    /// `PricingError` naming the index where the market pins no surface.
    fn cpi_vols(&self, index: &str) -> PyResult<stores::PyCpiVolSurface> {
        self.inner
            .cpi_vols(index)
            .cloned()
            .map(|inner| stores::PyCpiVolSurface { inner })
            .map_err(err)
    }

    /// The option vol surface pinned for the listed future `contract`
    /// (`"CBOT-ZN-2027-03"`).
    ///
    /// Raises:
    /// `PricingError` naming the contract where the market pins no surface;
    /// `ValueError` for a contract that does not parse.
    fn future_option_vols(&self, contract: &str) -> PyResult<stores::PyFutureOptionVolSurface> {
        let contract = contract
            .parse::<helixrs::ListedFutureId>()
            .map_err(value_err)?;
        self.inner
            .future_option_vols(&contract)
            .cloned()
            .map(|inner| stores::PyFutureOptionVolSurface { inner })
            .map_err(err)
    }

    /// The option vol surface pinned for the equity.
    ///
    /// Raises:
    /// `PricingError` naming the equity where the market pins no surface.
    fn equity_vols(&self, equity: &str) -> PyResult<stores::PyFutureOptionVolSurface> {
        self.inner
            .equity_vols(equity)
            .cloned()
            .map(|inner| stores::PyFutureOptionVolSurface { inner })
            .map_err(err)
    }

    /// The quoted spot of `equity`.
    ///
    /// A reading of a market input raises where the market does not hold
    /// it, as `fixing` and `fx_rate` do; `try_equity_spot` is the reading for
    /// a caller asking *whether* it is held.
    ///
    /// Raises:
    /// `MissingMarketInputError` naming the equity where no spot is pinned.
    fn equity_spot(&self, equity: &str) -> PyResult<f64> {
        self.inner.equity_spot(equity).ok_or_else(|| {
            err(helixrs::PricingError::MissingEquitySpot {
                name: equity.to_owned(),
            })
        })
    }

    /// The quoted spot of `equity`, or `None` where the market pins none:
    /// absence as an ordinary answer, as `try_fixing` gives it.
    fn try_equity_spot(&self, equity: &str) -> Option<f64> {
        self.inner.equity_spot(equity)
    }

    /// The quoted price of the listed future `contract`, per 100.
    ///
    /// Raises:
    /// `MissingMarketInputError` naming the contract where no price is
    /// pinned; `try_future_price` hands back `None` instead.
    fn future_price(&self, contract: &str) -> PyResult<f64> {
        let contract = contract
            .parse::<helixrs::ListedFutureId>()
            .map_err(value_err)?;
        self.inner
            .future_price(&contract)
            .ok_or_else(|| err(helixrs::PricingError::MissingFuturePrice { contract }))
    }

    /// The quoted price of the listed future `contract`, per 100, or `None`
    /// where the market pins none. A code that names no contract still
    /// raises `ValueError`: that is a misspelling, not an absence.
    fn try_future_price(&self, contract: &str) -> PyResult<Option<f64>> {
        let contract = contract
            .parse::<helixrs::ListedFutureId>()
            .map_err(value_err)?;
        Ok(self.inner.future_price(&contract))
    }

    /// The spot pinned for `base`/`quote`, or `None` where the market pins
    /// no quote for the pair — `fx_rate` with absence as an ordinary answer.
    /// What was pinned, not what can be derived, as `fx_rate` reads it.
    fn try_fx_rate(&self, base: &str, quote: &str) -> PyResult<Option<f64>> {
        let pair = helixrs::CurrencyPair::new(currency(base)?, currency(quote)?);
        Ok(self.inner.fx_rate(pair))
    }

    /// The inflation curve pinned under `index`.
    ///
    /// Raises:
    /// `PricingError` naming the index where the market pins no inflation curve.
    fn inflation_curve(&self, index: &str) -> PyResult<PyInflationCurve> {
        let curve = self.inner.inflation_curve(index).ok_or_else(|| {
            err(self
                .inner
                .missing_curve(&CurveId::Inflation(index.to_owned())))
        })?;
        let provenance = self
            .inner
            .provenance(&CurveId::Inflation(index.to_owned()))
            .cloned();
        Ok(PyInflationCurve {
            inner: curve,
            provenance,
        })
    }

    /// How a curve under `key` would be built, as a one-line summary, or `None`
    /// where this market carries no recipe for it.
    ///
    /// `key` is the collateral spelling a discount pin and a risk row use —
    /// `"USD"`, or `"EUR-CSA-USD"` for a cross-collateral key. A key naming no
    /// currency pair has no recipe, because the registry is keyed by pairs.
    fn try_recipe(&self, key: &str) -> Option<PyCurveRecipe> {
        let spec: helixrs::CollateralSpec = key.parse().expect("total");
        self.inner
            .try_recipe(&spec)
            .map(|inner| PyCurveRecipe { inner })
    }

    /// Every fixing as known on this market's date, as `(index, date,
    /// value)`: for each print dated on or before it, the latest version known
    /// on or before it.
    ///
    /// The shape `with_fixings` accepts, so the pair round-trips: a market's
    /// observations can be read out and pinned back unchanged.
    fn fixings(&self) -> records::PyRecords {
        let store = self.inner.fixings();
        let rows: Vec<(String, Date, f64)> = store
            .parameter_keys()
            .into_iter()
            .zip(store.parameters())
            .map(|((index, date), value)| (index.to_owned(), date, *value))
            .collect();
        records::PyRecords::new(vec![
            (
                "index",
                Column::Text(rows.iter().map(|(i, _, _)| i.clone()).collect()),
            ),
            (
                "date",
                Column::Date(rows.iter().map(|(_, d, _)| Some(*d)).collect()),
            ),
            (
                "value",
                Column::Number(rows.iter().map(|(_, _, v)| *v).collect()),
            ),
        ])
    }

    /// Pins spot FX: `rate` units of `quote` per one `base`, as a mapping of
    /// pair to rate (`{"EUR/USD": 1.0850}`, the pair spelled as every reading
    /// prints it) or as a list of `(base, quote, rate)` quotes. A pair that
    /// does not parse, or a currency that is not one, raises `ValueError`.
    pub(crate) fn with_fx_rates(&self, quotes: FxQuotes) -> PyResult<Self> {
        let quotes = match quotes {
            FxQuotes::ByPair(by_pair) => by_pair
                .iter()
                .map(|(pair, rate)| Ok((pair.parse::<CurrencyPair>().map_err(value_err)?, *rate)))
                .collect::<PyResult<Vec<_>>>()?,
            FxQuotes::Triples(triples) => triples
                .iter()
                .map(|(base, quote, rate)| {
                    Ok((CurrencyPair::new(currency(base)?, currency(quote)?), *rate))
                })
                .collect::<PyResult<Vec<_>>>()?,
        };
        let rates = FxRates::from_quotes(&quotes).map_err(err)?;
        Ok(Self {
            inner: self.inner.clone().with_fx_rates(rates),
        })
    }

    /// Pins a currency's swaption volatility surface — a grid
    /// (`RateVolSurface`) or a SABR smile (`SabrVolSurface`) — what a
    /// European swaption reads.
    pub(crate) fn with_swaption_vols(
        &self,
        currency: &str,
        surface: RateSmileArg,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_swaption_vols(crate::currency(currency)?, surface.0),
        })
    }

    /// Pins a bond yield volatility surface under `key` — a currency code,
    /// or the security an option names: the same grid type, read at a
    /// forward modified duration on its second axis.
    pub(crate) fn with_bond_yield_vols(&self, key: &str, surface: &PyRateVolSurface) -> Self {
        Self {
            inner: self
                .inner
                .clone()
                .with_bond_yield_vols(key, surface.inner.clone()),
        }
    }

    /// Pins a currency's cap volatility surface — a grid (`RateVolSurface`)
    /// or a SABR smile (`SabrVolSurface`) — read at each caplet's fixing and
    /// the index tenor on its second axis.
    pub(crate) fn with_cap_vols(&self, currency: &str, surface: RateSmileArg) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_cap_vols(crate::currency(currency)?, surface.0),
        })
    }

    /// Pins a price index's year-on-year inflation optionlet vol surface —
    /// what a YoY cap, floor or collared YoY coupon on `index` reads.
    pub(crate) fn with_yoy_vols(&self, index: &str, surface: &stores::PyYoyVolSurface) -> Self {
        Self {
            inner: self
                .inner
                .clone()
                .with_yoy_vols(index, surface.inner.clone()),
        }
    }

    /// Pins the listed future `contract`'s quoted price, per 100 face — one
    /// lifted input on the futures-price axis, what an option on the future
    /// reads as its underlying.
    pub(crate) fn with_future_price(&self, contract: &str, price: f64) -> PyResult<Self> {
        let contract = contract
            .parse::<helixrs::ListedFutureId>()
            .map_err(value_err)?;
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_future_price(contract, price)
                .map_err(value_err)?,
        })
    }

    /// Pins the equity's quoted spot — one lifted input on the equity axis,
    /// what an equity total return swap reads.
    pub(crate) fn with_equity_spot(&self, equity: &str, price: f64) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_equity_spot(equity, price)
                .map_err(value_err)?,
        })
    }

    /// Pins the equity's option vol surface — listed expiry × strike, what
    /// every option on the equity reads.
    pub(crate) fn with_equity_vols(
        &self,
        equity: &str,
        surface: &stores::PyFutureOptionVolSurface,
    ) -> Self {
        Self {
            inner: self
                .inner
                .clone()
                .with_equity_vols(equity, surface.inner.clone()),
        }
    }

    /// Pins the listed future `contract`'s option vol surface — what every
    /// option exercising into it reads.
    pub(crate) fn with_future_option_vols(
        &self,
        contract: &str,
        surface: &stores::PyFutureOptionVolSurface,
    ) -> PyResult<Self> {
        let contract = contract
            .parse::<helixrs::ListedFutureId>()
            .map_err(value_err)?;
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_future_option_vols(contract, surface.inner.clone()),
        })
    }

    /// Pins a price index's zero-coupon CPI option vol surface — what a
    /// zero-coupon inflation cap, floor or collared CPI notional on `index`
    /// reads.
    pub(crate) fn with_cpi_vols(&self, index: &str, surface: &stores::PyCpiVolSurface) -> Self {
        Self {
            inner: self
                .inner
                .clone()
                .with_cpi_vols(index, surface.inner.clone()),
        }
    }

    /// The volatility surface pinned under `id` — the `kind(key)` spelling a
    /// `contents()` row composes into, `swaption_vol(USD)` or
    /// `fx_vol(EUR/USD)` — as the class that kind is pinned as. One reader
    /// over every surface, as `curve(id)` is over every rate curve; each
    /// kind's own reader (`swaption_vols`, `fx_vols`, ...) reads the same
    /// store. A rate smile comes back as the grid or the SABR surface it was
    /// pinned as.
    ///
    /// Raises:
    /// `ValueError` for a spelling that names no surface;
    /// `MissingMarketInputError` naming the kind and key where the market
    /// pins none.
    fn vols(&self, py: Python<'_>, id: &str) -> PyResult<Py<PyAny>> {
        use helixrs::VolSurfaceId as Id;
        use helixrs::marketdata::rate_vol::RateSmileRef;
        use pyo3::IntoPyObjectExt;
        let smile = |smile: RateSmileRef<'_>| match smile {
            RateSmileRef::Grid(grid) => stores::PyRateVolSurface {
                inner: grid.clone(),
            }
            .into_py_any(py),
            RateSmileRef::Sabr(sabr) => sabr::PySabrVolSurface {
                inner: sabr.clone(),
            }
            .into_py_any(py),
        };
        Ok(match id.parse::<Id>().map_err(value_err)? {
            Id::Fx(pair) => stores::PyFxVolSurface {
                inner: self.inner.fx_vols(pair).map_err(err)?.clone(),
            }
            .into_py_any(py)?,
            Id::Swaption(ccy) => smile(self.inner.swaption_smile(ccy).map_err(err)?)?,
            Id::Cap(ccy) => smile(self.inner.cap_smile(ccy).map_err(err)?)?,
            Id::BondYield(key) => self.bond_yield_vols(&key)?.into_py_any(py)?,
            Id::Credit(credit) => PyCreditVolSurface {
                inner: self.inner.credit_vols(&credit).map_err(err)?.clone(),
            }
            .into_py_any(py)?,
            Id::YoyInflation(index) => self.yoy_vols(&index)?.into_py_any(py)?,
            Id::CpiInflation(index) => self.cpi_vols(&index)?.into_py_any(py)?,
            Id::FutureOption(contract) => stores::PyFutureOptionVolSurface {
                inner: self
                    .inner
                    .future_option_vols(&contract)
                    .map_err(err)?
                    .clone(),
            }
            .into_py_any(py)?,
            Id::Equity(name) => self.equity_vols(&name)?.into_py_any(py)?,
        })
    }

    /// Pins `surface` under `id`, the `kind(key)` spelling `vols` reads and a
    /// `contents()` row composes into — so a surface read from one market
    /// pins into another under the row that listed it:
    /// `other.with_vols(id, market.vols(id))`. Each kind's own binder
    /// (`with_swaption_vols`, `with_fx_vols`, ...) fills the same store.
    ///
    /// Raises:
    /// `ValueError` for a spelling that names no surface, or an FX surface
    /// on another pair than the id names; `TypeError` naming the class the
    /// kind takes where `surface` is another.
    fn with_vols(&self, id: &str, surface: &Bound<'_, PyAny>) -> PyResult<Self> {
        use helixrs::VolSurfaceId as Id;
        let smile = |surface: &Bound<'_, PyAny>| {
            surface.extract::<RateSmileArg>().map_err(|_| {
                pyo3::exceptions::PyTypeError::new_err(format!(
                    "{id} takes a RateVolSurface or a SabrVolSurface"
                ))
            })
        };
        let inner = self.inner.clone();
        let inner = match id.parse::<Id>().map_err(value_err)? {
            Id::Fx(pair) => {
                let surface = surface_taken::<PyFxVolSurface>(surface, id, "an FxVolSurface")?;
                let surface = surface.borrow().inner.clone();
                if surface.pair() != pair {
                    return Err(PyValueError::new_err(format!(
                        "{id} names another pair than the surface's {}",
                        surface.pair()
                    )));
                }
                inner.with_fx_vols(surface)
            }
            Id::Swaption(ccy) => inner.with_swaption_vols(ccy, smile(surface)?.0),
            Id::Cap(ccy) => inner.with_cap_vols(ccy, smile(surface)?.0),
            Id::BondYield(key) => inner.with_bond_yield_vols(
                key,
                surface_taken::<PyRateVolSurface>(surface, id, "a RateVolSurface")?
                    .borrow()
                    .inner
                    .clone(),
            ),
            Id::Credit(credit) => inner.with_credit_vols(
                credit,
                surface_taken::<PyCreditVolSurface>(surface, id, "a CreditVolSurface")?
                    .borrow()
                    .inner
                    .clone(),
            ),
            Id::YoyInflation(index) => inner.with_yoy_vols(
                &index,
                surface_taken::<stores::PyYoyVolSurface>(surface, id, "a YoyVolSurface")?
                    .borrow()
                    .inner
                    .clone(),
            ),
            Id::CpiInflation(index) => inner.with_cpi_vols(
                &index,
                surface_taken::<stores::PyCpiVolSurface>(surface, id, "a CpiVolSurface")?
                    .borrow()
                    .inner
                    .clone(),
            ),
            Id::FutureOption(contract) => inner.with_future_option_vols(
                contract,
                surface_taken::<stores::PyFutureOptionVolSurface>(
                    surface,
                    id,
                    "a FutureOptionVolSurface",
                )?
                .borrow()
                .inner
                .clone(),
            ),
            Id::Equity(name) => inner.with_equity_vols(
                &name,
                surface_taken::<stores::PyFutureOptionVolSurface>(
                    surface,
                    id,
                    "a FutureOptionVolSurface",
                )?
                .borrow()
                .inner
                .clone(),
            ),
        };
        Ok(Self { inner })
    }

    /// Pins an FX volatility surface.
    pub(crate) fn with_fx_vols(&self, surface: &PyFxVolSurface) -> Self {
        Self {
            inner: self.inner.clone().with_fx_vols(surface.inner.clone()),
        }
    }

    /// Pins `reference`'s Gaussian intensity — its mean reversion, volatility and
    /// correlation with `currency`'s Hull–White factor — under the labels a
    /// correlated repack gap reads.
    pub(crate) fn with_credit_intensity(
        &self,
        reference: &str,
        currency: &str,
        mean_reversion: f64,
        vol: f64,
        correlation: f64,
    ) -> PyResult<Self> {
        let (id, ccy) = (credit_id(reference)?, crate::currency(currency)?);
        Ok(Self {
            inner: self.inner.clone().with_credit_intensity(
                &id,
                ccy,
                mean_reversion,
                vol,
                correlation,
            ),
        })
    }

    /// Pins the correlation between the FX pair `base`/`quote` and
    /// `currency`'s Hull–White factor, which a cross-currency repack
    /// simulation reads on the correlation axis.
    fn with_fx_rate_correlation(
        &self,
        base: &str,
        quote: &str,
        currency: &str,
        correlation: f64,
    ) -> PyResult<Self> {
        let pair = helixrs::CurrencyPair::new(crate::currency(base)?, crate::currency(quote)?);
        Ok(Self {
            inner: self.inner.clone().with_fx_rate_correlation(
                pair,
                crate::currency(currency)?,
                correlation,
            ),
        })
    }

    /// Pins the correlation between the FX pair `base`/`quote` and
    /// `reference`'s intensity.
    fn with_fx_credit_correlation(
        &self,
        base: &str,
        quote: &str,
        reference: &str,
        correlation: f64,
    ) -> PyResult<Self> {
        let pair = helixrs::CurrencyPair::new(crate::currency(base)?, crate::currency(quote)?);
        Ok(Self {
            inner: self.inner.clone().with_fx_credit_correlation(
                pair,
                &credit_id(reference)?,
                correlation,
            ),
        })
    }

    /// Pins the correlation between two currencies' Hull–White factors.
    fn with_rate_correlation(
        &self,
        currency: &str,
        other: &str,
        correlation: f64,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self.inner.clone().with_rate_correlation(
                crate::currency(currency)?,
                crate::currency(other)?,
                correlation,
            ),
        })
    }

    /// Pins `reference`'s crises — the rate `κ` they arrive at, the mean
    /// `m` of the spread jump each brings, and the probability `p` that one
    /// defaults the issuer at once — under the labels a simulated repack gap
    /// reads.
    fn with_credit_crisis(
        &self,
        reference: &str,
        rate: f64,
        jump_mean: f64,
        default_probability: f64,
    ) -> PyResult<Self> {
        let id = credit_id(reference)?;
        Ok(Self {
            inner: self
                .inner
                .clone()
                .with_credit_crisis(&id, rate, jump_mean, default_probability),
        })
    }

    /// Pins the Hull–White mean reversion and volatility for `currency`'s rates:
    /// `sigma` a float, or `(date, σ)` pieces — each date its piece's interval
    /// end, the last extending flat. Pinning either spelling removes the
    /// other for the currency.
    pub(crate) fn with_hull_white(
        &self,
        currency: &str,
        mean_reversion: f64,
        sigma: PyHullWhitePin,
    ) -> PyResult<Self> {
        let ccy = crate::currency(currency)?;
        let pin = match sigma {
            PyHullWhitePin::Flat(sigma) => helixrs::SigmaPin::Flat(sigma),
            PyHullWhitePin::Dated(pieces) => helixrs::SigmaPin::Dated(pieces),
        };
        Ok(Self {
            inner: self.inner.clone().with_hull_white(ccy, mean_reversion, pin),
        })
    }

    /// Pins an exogenous input under `label` — a number the market watches
    /// and risks on its own axis.
    fn with_pinned_input(&self, label: &str, value: f64) -> Self {
        Self {
            inner: self.inner.clone().with_pinned_input(label, value),
        }
    }

    /// Pins one ATM swaption's normal volatility, for the option expiring at
    /// `expiry` on a swap ending at `end` — under the label the core spells,
    /// which is what a Hull–White calibration looks for.
    ///
    /// Named `with_flat_swaption_vol` rather than `with_swaption_vol` because
    /// it pins a **single point**, where `with_swaption_vols` pins a whole
    /// surface. Two members one letter apart that take different data are a
    /// pair a caller cannot tell apart by reading.
    pub(crate) fn with_flat_swaption_vol(
        &self,
        currency: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] expiry: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        normal_vol: f64,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: self.inner.clone().with_flat_swaption_vol(
                crate::currency(currency)?,
                expiry,
                end,
                normal_vol,
            ),
        })
    }

    /// The schedule pinned for `bank`, or the seeded one where none is.
    ///
    /// Raises:
    /// `PricingError` naming the bank where the market carries neither;
    /// `try_meetings` returns `None` instead.
    fn meetings(
        &self,
        bank: crate::vocab::Named<helixrs::CentralBank>,
    ) -> PyResult<calendars::PyMeetingSchedule> {
        self.inner
            .meetings(&bank.value())
            .map(|inner| calendars::PyMeetingSchedule { inner })
            .map_err(err)
    }

    /// The counterparty under `acronym`.
    ///
    /// Raises:
    /// `PricingError` naming the acronym on a market given no master or one
    /// that does not hold it; `try_counterparty` returns `None` instead.
    fn counterparty(&self, acronym: &str) -> PyResult<PyCounterparty> {
        self.inner
            .counterparty(acronym)
            .map(|c| PyCounterparty { inner: c.clone() })
            .map_err(err)
    }

    /// How a curve under `key` would be built, as a one-line summary. `key`
    /// is the collateral spelling a discount pin and a risk row use — `"USD"`,
    /// or `"EUR-CSA-USD"` for a cross-collateral key.
    ///
    /// Raises:
    /// `PricingError` naming the key where this market carries no recipe for
    /// it; `try_recipe` returns `None` instead.
    fn recipe(&self, key: &str) -> PyResult<PyCurveRecipe> {
        let spec: helixrs::CollateralSpec = key.parse().expect("total");
        self.inner
            .recipe(&spec)
            .map(|inner| PyCurveRecipe { inner })
            .map_err(err)
    }

    /// The value pinned under `label`.
    ///
    /// Raises:
    /// `PricingError` naming the label where the market pins nothing under
    /// it; `try_pinned_input` returns `None` instead.
    fn pinned_input(&self, label: &str) -> PyResult<f64> {
        self.inner.pinned_input(label).map_err(err)
    }

    /// The Hull–White parameters pinned for `currency`, as `(mean_reversion,
    /// sigma)` — `sigma` a float, or the `(date, σ)` pieces by interval end.
    /// The shape `with_hull_white` takes, so the pair pins back unchanged.
    ///
    /// Raises:
    /// `PricingError` naming the missing label where the market pins none;
    /// `try_hull_white` returns `None` instead.
    fn hull_white(&self, py: Python<'_>, currency: &str) -> PyResult<(f64, Py<PyAny>)> {
        let currency = crate::currency(currency)?;
        self.inner.hull_white(currency).map_err(err)?;
        self.try_hull_white(py, currency.code())?
            .ok_or_else(|| PyValueError::new_err("the Hull-White pin was read and then lost"))
    }

    /// The Gaussian intensity pinned for `reference` against `currency`'s
    /// Hull–White factor, as `(mean_reversion, vol, correlation)`.
    ///
    /// Raises:
    /// `PricingError` naming the missing label where the market pins none;
    /// `try_credit_intensity` returns `None` instead.
    fn credit_intensity(&self, reference: &str, currency: &str) -> PyResult<(f64, f64, f64)> {
        self.inner
            .credit_intensity(&credit_id(reference)?, crate::currency(currency)?)
            .map_err(err)
    }

    /// The crises pinned for `reference`, as `(rate, jump_mean,
    /// default_probability)`.
    ///
    /// Raises:
    /// `PricingError` naming the missing label where the market pins none;
    /// `try_credit_crisis` returns `None` instead.
    fn credit_crisis(&self, reference: &str) -> PyResult<(f64, f64, f64)> {
        self.inner
            .credit_crisis(&credit_id(reference)?)
            .map_err(err)
    }

    /// The correlation pinned between the FX pair `base`/`quote` and
    /// `currency`'s Hull–White factor.
    ///
    /// Raises:
    /// `PricingError` naming its label where the market pins none;
    /// `try_fx_rate_correlation` returns `None` instead.
    fn fx_rate_correlation(&self, base: &str, quote: &str, currency: &str) -> PyResult<f64> {
        let pair = helixrs::CurrencyPair::new(crate::currency(base)?, crate::currency(quote)?);
        self.inner
            .fx_rate_correlation(pair, crate::currency(currency)?)
            .map_err(err)
    }

    /// The correlation pinned between the FX pair `base`/`quote` and
    /// `reference`'s intensity.
    ///
    /// Raises:
    /// `PricingError` naming its label where the market pins none;
    /// `try_fx_credit_correlation` returns `None` instead.
    fn fx_credit_correlation(&self, base: &str, quote: &str, reference: &str) -> PyResult<f64> {
        let pair = helixrs::CurrencyPair::new(crate::currency(base)?, crate::currency(quote)?);
        self.inner
            .fx_credit_correlation(pair, &credit_id(reference)?)
            .map_err(err)
    }

    /// The correlation pinned between two currencies' Hull–White factors, in
    /// either order.
    ///
    /// Raises:
    /// `PricingError` naming its label where the market pins none;
    /// `try_rate_correlation` returns `None` instead.
    fn rate_correlation(&self, currency: &str, other: &str) -> PyResult<f64> {
        self.inner
            .rate_correlation(crate::currency(currency)?, crate::currency(other)?)
            .map_err(err)
    }

    /// The discount curve pinned for `currency` under `collateral` — what
    /// `with_discount` took, keyed as it keys.
    ///
    /// Raises:
    /// `PricingError` naming `discount(KEY)` where the market pins none;
    /// `try_discount` returns `None` instead.
    #[pyo3(signature = (currency, *, collateral=None))]
    fn discount(&self, currency: &str, collateral: Option<&str>) -> PyResult<PyDiscountCurve> {
        let id = CurveId::Discount(discount_key(currency, collateral)?);
        self.held(&id)
            .ok_or_else(|| err(self.inner.missing_curve(&id)))
    }

    /// The discount curve pinned for `currency` under `collateral`, or
    /// `None`.
    #[pyo3(signature = (currency, *, collateral=None))]
    fn try_discount(
        &self,
        currency: &str,
        collateral: Option<&str>,
    ) -> PyResult<Option<PyDiscountCurve>> {
        Ok(self.held(&CurveId::Discount(discount_key(currency, collateral)?)))
    }

    /// The projection curve pinned for `index` — what `with_projection` took.
    ///
    /// Raises:
    /// `PricingError` naming `projection(INDEX)` where the market pins none;
    /// `try_projection` returns `None` instead.
    fn projection(&self, index: &Bound<'_, PyAny>) -> PyResult<PyDiscountCurve> {
        let id = CurveId::Projection(crate::indices::projection_key(index)?.as_str().to_owned());
        self.held(&id)
            .ok_or_else(|| err(self.inner.missing_curve(&id)))
    }

    /// The projection curve pinned for `index`, or `None`.
    fn try_projection(&self, index: &Bound<'_, PyAny>) -> PyResult<Option<PyDiscountCurve>> {
        Ok(self.held(&CurveId::Projection(
            crate::indices::projection_key(index)?.as_str().to_owned(),
        )))
    }

    /// The whole repo curve pinned under `key` — what `with_repo_curve` took.
    /// A key holding a spread is read with `repo_spread`.
    ///
    /// Raises:
    /// `PricingError` naming `repo(KEY)` where the market pins no whole curve
    /// under it; `try_repo_curve` returns `None` instead.
    fn repo_curve(&self, key: &str) -> PyResult<PyDiscountCurve> {
        let id = CurveId::Repo(key.to_owned());
        self.try_repo_curve(key)
            .ok_or_else(|| err(self.inner.missing_curve(&id)))
    }

    /// The whole repo curve pinned under `key`, or `None`.
    fn try_repo_curve(&self, key: &str) -> Option<PyDiscountCurve> {
        self.inner.try_repo_curve(key)?;
        self.held(&CurveId::Repo(key.to_owned()))
    }

    /// The spread pinned under `repo(KEY)` and the key it sits over, as
    /// `(spread, over)` — what `with_repo_spread` took.
    ///
    /// Raises:
    /// `PricingError` naming `repo(KEY)` where the market pins no spread
    /// under it; `try_repo_spread` returns `None` instead.
    fn repo_spread(&self, key: &str) -> PyResult<(stores::PyRepoSpreadCurve, String)> {
        self.try_repo_spread(key)
            .ok_or_else(|| err(self.inner.missing_curve(&CurveId::Repo(key.to_owned()))))
    }

    /// The spread pinned under `repo(KEY)` and the key it sits over, or
    /// `None`.
    fn try_repo_spread(&self, key: &str) -> Option<(stores::PyRepoSpreadCurve, String)> {
        self.inner
            .try_repo_spread(key)
            .map(|(inner, over)| (stores::PyRepoSpreadCurve { inner }, over.to_string()))
    }

    /// The security spread curve pinned under `key` — what
    /// `with_security_spread` took.
    ///
    /// Raises:
    /// `PricingError` naming `security_spread(KEY)` where the market pins
    /// none; `try_security_spread` returns `None` instead.
    fn security_spread(&self, key: &str) -> PyResult<stores::PySpreadCurve> {
        self.try_security_spread(key).ok_or_else(|| {
            err(self
                .inner
                .missing_curve(&CurveId::SecuritySpread(key.to_owned())))
        })
    }

    /// The security spread curve pinned under `key`, or `None`.
    fn try_security_spread(&self, key: &str) -> Option<stores::PySpreadCurve> {
        self.inner
            .try_security_spread(key)
            .map(|inner| stores::PySpreadCurve { inner })
    }

    /// The value pinned under `label`, or `None` if the market carries none.
    pub(crate) fn try_pinned_input(&self, label: &str) -> Option<f64> {
        self.inner.try_pinned_input(label)
    }

    /// The Hull–White parameters pinned for `currency`, as `(mean_reversion,
    /// sigma)` — `sigma` a float, or the `(date, σ)` pieces by interval end —
    /// or `None` where the market pins none. The shape `with_hull_white`
    /// takes, so the pair pins back unchanged.
    fn try_hull_white(&self, py: Python<'_>, currency: &str) -> PyResult<Option<(f64, Py<PyAny>)>> {
        self.inner
            .try_hull_white(crate::currency(currency)?)
            .map(|(mean_reversion, sigma)| {
                let sigma = match sigma {
                    helixrs::SigmaPin::Flat(sigma) => crate::to_python(py, sigma),
                    helixrs::SigmaPin::Dated(pieces) => crate::to_python(py, pieces),
                }?;
                Ok((mean_reversion, sigma))
            })
            .transpose()
    }

    /// The Gaussian intensity pinned for `reference` against `currency`'s
    /// Hull–White factor, as `(mean_reversion, vol, correlation)`, or `None`
    /// where the market pins none.
    fn try_credit_intensity(
        &self,
        reference: &str,
        currency: &str,
    ) -> PyResult<Option<(f64, f64, f64)>> {
        Ok(self
            .inner
            .try_credit_intensity(&credit_id(reference)?, crate::currency(currency)?))
    }

    /// The crises pinned for `reference`, as `(rate, jump_mean,
    /// default_probability)`, or `None` where the market pins none.
    fn try_credit_crisis(&self, reference: &str) -> PyResult<Option<(f64, f64, f64)>> {
        Ok(self.inner.try_credit_crisis(&credit_id(reference)?))
    }

    /// The correlation pinned between the FX pair `base`/`quote` and
    /// `currency`'s Hull–White factor, or `None`.
    fn try_fx_rate_correlation(
        &self,
        base: &str,
        quote: &str,
        currency: &str,
    ) -> PyResult<Option<f64>> {
        let pair = helixrs::CurrencyPair::new(crate::currency(base)?, crate::currency(quote)?);
        Ok(self
            .inner
            .try_fx_rate_correlation(pair, crate::currency(currency)?))
    }

    /// The correlation pinned between the FX pair `base`/`quote` and
    /// `reference`'s intensity, or `None`.
    fn try_fx_credit_correlation(
        &self,
        base: &str,
        quote: &str,
        reference: &str,
    ) -> PyResult<Option<f64>> {
        let pair = helixrs::CurrencyPair::new(crate::currency(base)?, crate::currency(quote)?);
        Ok(self
            .inner
            .try_fx_credit_correlation(pair, &credit_id(reference)?))
    }

    /// The correlation pinned between two currencies' Hull–White factors, in
    /// either order, or `None`.
    fn try_rate_correlation(&self, currency: &str, other: &str) -> PyResult<Option<f64>> {
        Ok(self
            .inner
            .try_rate_correlation(crate::currency(currency)?, crate::currency(other)?))
    }

    /// Every pinned FX spot, as a mapping of pair to rate in the direction
    /// each was given (`{"EUR/USD": 1.0850}`) — the shape `with_fx_rates`
    /// takes, so the pair round-trips.
    fn fx_rates(&self) -> std::collections::BTreeMap<String, f64> {
        self.inner
            .fx_rates()
            .into_iter()
            .map(|(pair, rate)| (pair.to_string(), rate))
            .collect()
    }

    /// Every counterparty of the master this market carries, by acronym;
    /// empty on a market given none.
    fn counterparties(&self) -> Vec<PyCounterparty> {
        self.inner
            .counterparties()
            .into_iter()
            .map(|c| PyCounterparty { inner: c.clone() })
            .collect()
    }

    /// Whether this market holds the input `contents()` would list as
    /// `(kind, key)` — `has("discount", "USD")`, `has("fx", "EUR/USD")`,
    /// `has("swaption_vol", "EUR")`. The question every `try_*` reader asks,
    /// for any input; a key `contents()` never prints is `False`. A kind
    /// that is not one `contents()` can print raises `ValueError` listing
    /// the kinds, so a misspelt kind is not mistaken for an absent input.
    fn has(&self, kind: crate::vocab::Named<helixrs::MarketKind>, key: &str) -> bool {
        self.inner.has(kind.value(), key)
    }

    /// This market under `scenario`: every admitted input wrapped in its
    /// family's shock, everything else carried through.
    ///
    /// A market like any other — value, risk, report and attribution all run
    /// against it, and it lifts to the base's parameter vector, so a risk
    /// vector taken under a scenario lines up with the base's row for row.
    /// The receiver is untouched.
    pub(crate) fn under(&self, py: Python<'_>, scenario: &PyScenario) -> PyResult<Self> {
        let (market, scenario) = (&self.inner, &scenario.inner);
        Ok(Self {
            inner: py.detach(|| market.under(scenario)).map_err(scenario_err)?,
        })
    }
}
