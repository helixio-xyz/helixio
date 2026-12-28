//! Books, trade records, counterparties and trade selection.

use helixrs::Lens;
use helixrs::market::risk::RiskAxis;
use helixrs::market::store::MarketContext as CoreMarket;
use helixrs::models::hw_calibration::market_vega;
use helixrs::trading::Book as CoreBook;
use helixrs::trading::Dimension;
use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::{
    PyCarryRollReport, PyExplainReport, PyHullWhiteFit, PyInstrument, PyMarket, PyPredictedPnl,
    PyResetPnl, PyRiskFrame, PyScenario, credit_bump_err, currency, err, fpml, measures, pickling,
    pnl_err, portfolio, records, report_requests, scenario_err, sources, stores, value_err,
};

/// The `Trade` class: a named tuple of `(id, instrument, quantity)`, built
/// once. A real tuple subclass rather than a class of its own, so a trade
/// unpacks, compares and goes back into `Book.extend` as the tuple it always
/// was, and gains its three names.
pub(crate) fn trade_class(py: Python<'_>) -> PyResult<&Bound<'_, PyAny>> {
    static TRADE: pyo3::sync::PyOnceLock<Py<PyAny>> = pyo3::sync::PyOnceLock::new();
    TRADE
        .get_or_try_init(py, || {
            let base = py
                .import("collections")?
                .getattr("namedtuple")?
                .call1(("Trade", ("id", "instrument", "quantity")))?;
            // A tuple subclass keeps the three-item interface and can carry
            // the immutable native history of an unwound booking.
            let class = py
                .import("types")?
                .getattr("new_class")?
                .call1(("Trade", (&base,)))?;
            for field in ["id", "instrument", "quantity"] {
                class.setattr(field, base.getattr(field)?)?;
            }
            class.setattr("__module__", "helixio")?;
            class.setattr("__repr__", base.getattr("__repr__")?)?;
            let getter = pyo3::wrap_pyfunction!(trade_lifecycle, py)?;
            class.setattr(
                "lifecycle",
                py.import("builtins")?
                    .getattr("property")?
                    .call1((getter,))?,
            )?;
            class.setattr(
                "__doc__",
                "One position in a book: the `id` it is booked under, the \
                 `instrument` traded and the `quantity` of it, negative for a \
                 sold position. A tuple of the three in that order, read by \
                 name or unpacked.",
            )?;
            Ok(class.unbind())
        })
        .map(|class| class.bind(py))
}

fn trade_object(py: Python<'_>, t: &helixrs::Trade) -> PyResult<Py<PyAny>> {
    let instrument = PyInstrument {
        inner: t.instrument.clone(),
    };
    let obj = trade_class(py)?.call1((t.id.as_str(), instrument, t.quantity))?;
    if t.has_unwinds() {
        obj.setattr("_history", PyTradeLifecycle(t.clone()))?;
    }
    Ok(obj.unbind())
}

fn booking(obj: &Bound<'_, PyAny>) -> PyResult<helixrs::Trade> {
    let (id, instrument, quantity) = obj.extract::<(String, PyInstrument, f64)>()?;
    finite_quantity(&id, quantity)?;
    if obj.is_instance(trade_class(obj.py())?)? && obj.hasattr("_history")? {
        let history = obj.getattr("_history")?;
        let history = history.extract::<PyRef<'_, PyTradeLifecycle>>()?;
        if history.0.id != id
            || history.0.quantity != quantity
            || history.0.instrument != instrument.inner
        {
            return Err(PyValueError::new_err("trade and lifecycle disagree"));
        }
        return Ok(history.0.clone());
    }
    Ok(helixrs::Trade::new(id, instrument.inner, quantity))
}

fn bookings(trades: &[Bound<'_, PyAny>]) -> PyResult<Vec<helixrs::Trade>> {
    trades.iter().map(booking).collect()
}

/// Financing lifecycle of this booking, independent of its book.
#[pyfunction]
fn trade_lifecycle(trade: &Bound<'_, PyAny>) -> PyResult<PyTradeLifecycle> {
    booking(trade).map(PyTradeLifecycle)
}

/// Dated events and position snapshots for a single trade.
#[pyclass(name = "TradeLifecycle", module = "helixio", frozen)]
pub struct PyTradeLifecycle(helixrs::Trade);

#[pymethods]
impl PyTradeLifecycle {
    fn __repr__(&self) -> String {
        format!(
            "TradeLifecycle('{}', quantity={})",
            self.0.id, self.0.quantity
        )
    }

    /// Price the closed slice at the market close and carry USD PV to settlement.
    #[pyo3(signature=(market, *, cost_basis_usd, notional=None, settlement_date=None))]
    fn unwind_at_market(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        cost_basis_usd: f64,
        notional: Option<f64>,
        #[pyo3(from_py_with=crate::dates_arg::optional_date)] settlement_date: Option<Date>,
    ) -> PyResult<Py<PyAny>> {
        let next = py
            .detach(|| {
                self.0
                    .unwind_at_market(&market.inner, settlement_date, notional, cost_basis_usd)
            })
            .map_err(PyValueError::new_err)?;
        trade_object(py, &next)
    }

    /// Extend the current repo term, retaining scheduled interim payments.
    fn extend_repo(
        &self,
        py: Python<'_>,
        #[pyo3(from_py_with=crate::dates_arg::date)] end: Date,
    ) -> PyResult<Py<PyAny>> {
        trade_object(py, &self.0.extend_repo(end).map_err(PyValueError::new_err)?)
    }

    /// Restate the whole repo rate or floating spread, retaining unwind history.
    #[pyo3(signature=(*,rate=None,spread=None))]
    fn reprice_repo(
        &self,
        py: Python<'_>,
        rate: Option<f64>,
        spread: Option<f64>,
    ) -> PyResult<Py<PyAny>> {
        trade_object(
            py,
            &self
                .0
                .reprice_repo(rate, spread)
                .map_err(PyValueError::new_err)?,
        )
    }

    /// Start a successor on the old end date with unchanged cash and collateral.
    #[pyo3(signature=(end,*,rate=None,spread=None))]
    fn roll_repo(
        &self,
        py: Python<'_>,
        #[pyo3(from_py_with=crate::dates_arg::date)] end: Date,
        rate: Option<f64>,
        spread: Option<f64>,
    ) -> PyResult<Py<PyAny>> {
        trade_object(
            py,
            &self
                .0
                .roll_repo(end, rate, spread)
                .map_err(PyValueError::new_err)?,
        )
    }

    /// Start a successor at a scheduled reset. Settle prior cash separately.
    /// Supply clean bond prices per 100 or equity levels in constituent order.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(effective_date, prices, *, fx_rate=None,haircut=None,funding_notional=None,funding_margin=None))]
    fn reset_trs(
        &self,
        py: Python<'_>,
        #[pyo3(from_py_with=crate::dates_arg::date)] effective_date: Date,
        prices: Vec<f64>,
        fx_rate: Option<f64>,
        haircut: Option<f64>,
        funding_notional: Option<f64>,
        funding_margin: Option<f64>,
    ) -> PyResult<Py<PyAny>> {
        trade_object(
            py,
            &self
                .0
                .reset_trs(
                    effective_date,
                    prices,
                    fx_rate,
                    haircut,
                    funding_notional,
                    funding_margin,
                )
                .map_err(PyValueError::new_err)?,
        )
    }

    /// Signed quantity before any unwinds.
    #[getter]
    fn original_quantity(&self) -> f64 {
        self.0.original_quantity()
    }

    /// Return a new Trade with the closed slice recorded. Omit notional to close all.
    #[pyo3(signature=(*, effective_date, settlement_date, settlement_usd, cost_basis_usd, notional=None))]
    fn unwind(
        &self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] effective_date: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement_date: Date,
        settlement_usd: f64,
        cost_basis_usd: f64,
        notional: Option<f64>,
    ) -> PyResult<Py<PyAny>> {
        let next = self
            .0
            .unwind(
                effective_date,
                settlement_date,
                notional,
                settlement_usd,
                cost_basis_usd,
            )
            .map_err(PyValueError::new_err)?;
        trade_object(py, &next)
    }

    /// Trade through this close, or None once fully unwound.
    #[pyo3(signature = (*, as_of))]
    fn at(
        &self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> PyResult<Option<Py<PyAny>>> {
        self.0.at(as_of).map(|t| trade_object(py, &t)).transpose()
    }

    /// Effective events and their signed USD cash and realized P&L.
    ///
    /// Lifecycle events are a work in progress and are subject to change.
    #[pyo3(signature = (*, as_of))]
    fn events(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> records::PyRecords {
        records::PyRecords::new(self.0.events(as_of))
    }

    fn __reduce__<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<(Py<PyAny>, (Bound<'py, pyo3::types::PyBytes>,))> {
        let rebuild = py.get_type::<Self>().getattr("_from_state")?.unbind();
        Ok((rebuild, (pickling::saved(py, &self.0)?,)))
    }

    #[staticmethod]
    fn _from_state(py: Python<'_>, state: &[u8]) -> PyResult<Self> {
        pickling::read(py, state).map(Self)
    }
}

/// A selection over a book: what a trade *is*, never what it is worth.
#[pyclass(name = "Lens", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PyLens {
    inner: Lens,
}

/// A lens as its repr prints it: each selection by the name a caller
/// built it with, a product by its name.
fn lens_text(lens: &Lens) -> String {
    match lens {
        Lens::Product(kind) => format!("Product({:?})", kind.code()),
        Lens::And(a, b) => format!("And({}, {})", lens_text(a), lens_text(b)),
        Lens::Or(a, b) => format!("Or({}, {})", lens_text(a), lens_text(b)),
        Lens::Not(a) => format!("Not({})", lens_text(a)),
        other => format!("{other:?}"),
    }
}

#[pymethods]
impl PyLens {
    fn __repr__(&self) -> String {
        format!("Lens({})", lens_text(&self.inner))
    }

    /// Every trade.
    #[staticmethod]
    pub(crate) fn all() -> Self {
        Self { inner: Lens::All }
    }

    /// Trades in one currency.
    #[staticmethod]
    pub(crate) fn currency(currency: &str) -> PyResult<Self> {
        Ok(Self {
            inner: Lens::Currency(crate::arguments::currency(currency)?),
        })
    }

    /// Trades of one product, by its `ProductKind` or the product's name.
    #[staticmethod]
    pub(crate) fn product(name: crate::vocab::Named<helixrs::ProductKind>) -> Self {
        Self {
            inner: Lens::Product(name.value()),
        }
    }

    /// Trades whose identifier starts with `prefix`.
    #[staticmethod]
    pub(crate) fn id_prefix(prefix: &str) -> Self {
        Self {
            inner: Lens::IdPrefix(prefix.to_owned()),
        }
    }

    /// This lens and `other`.
    pub(crate) fn and_(&self, other: &PyLens) -> Self {
        Self {
            inner: self.inner.clone().and(other.inner.clone()),
        }
    }

    /// This lens or `other`.
    pub(crate) fn or_(&self, other: &PyLens) -> Self {
        Self {
            inner: self.inner.clone().or(other.inner.clone()),
        }
    }

    /// `a & b`: this lens and `other`, as `and_`.
    fn __and__(&self, other: &PyLens) -> Self {
        self.and_(other)
    }

    /// `a | b`: this lens or `other`, as `or_`.
    fn __or__(&self, other: &PyLens) -> Self {
        self.or_(other)
    }

    /// The complement of this lens.
    pub(crate) fn excluding(&self) -> Self {
        Self {
            inner: self.inner.clone().excluding(),
        }
    }

    /// `~a`: the complement of this lens, as `excluding`, so the three
    /// set operators read alike: `a & b`, `a | b`, `~a`.
    fn __invert__(&self) -> Self {
        self.excluding()
    }
}

/// A trading counterparty: its acronym and the CSA governing its trades. The
/// CSA is named by its overnight index, as `with_csa` accepts
/// one; a code naming no overnight index raises `ValueError`.
#[pyclass(name = "Counterparty", module = "helixio", from_py_object)]
#[derive(Clone)]
pub struct PyCounterparty {
    pub(crate) inner: helixrs::Counterparty,
}

#[pymethods]
impl PyCounterparty {
    #[new]
    fn new(acronym: &str, csa: &str) -> PyResult<Self> {
        let csa = helixrs::statics::templates::xccy::CsaSpec::on(csa).map_err(value_err)?;
        Ok(Self {
            inner: helixrs::Counterparty::new(acronym, csa),
        })
    }

    /// The counterparty's short identifier.
    #[getter]
    fn acronym(&self) -> String {
        self.inner.acronym().to_owned()
    }

    /// The CSA's overnight index code, as given.
    #[getter]
    fn csa(&self) -> String {
        self.inner.csa().overnight_index.code()
    }

    /// The currency the CSA posts collateral in.
    fn collateral_currency(&self) -> String {
        self.inner.collateral_currency().to_owned()
    }

    /// The discount key a trade in `currency` facing this counterparty
    /// declares: `"USD"` where the CSA is USD, `"USD-CSA-EUR"` under a EUR CSA.
    fn collateral_for(&self, currency: &str) -> PyResult<String> {
        Ok(self
            .inner
            .collateral_for(crate::arguments::currency(currency)?)
            .to_string())
    }

    fn __repr__(&self) -> String {
        format!(
            "Counterparty('{}', csa='{}')",
            self.inner.acronym(),
            self.csa()
        )
    }
}

impl PyCounterparty {
    /// The core value the draft reads.
    pub(crate) fn core(&self) -> &helixrs::Counterparty {
        &self.inner
    }
}

/// A NaN or infinite quantity turns the whole book's value to NaN, naming no
/// trade; refuse it naming the trade.
fn finite_quantity(id: &str, quantity: f64) -> PyResult<()> {
    if quantity.is_finite() {
        return Ok(());
    }
    Err(PyValueError::new_err(format!(
        "trade {id:?}: a quantity must be finite, not {quantity}"
    )))
}

/// A collection of trades valued together.
#[pyclass(name = "Book", module = "helixio", from_py_object)]
#[derive(Clone, Default)]
pub struct PyBook {
    pub(crate) inner: CoreBook,
}

impl PyBook {
    /// An empty book, for a Rust caller in this crate: Python's constructor
    /// takes the trades, market and reporting currency as well.
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// This book with `quantity` of `instrument` booked under `id` — the
    /// by-value form of `add` for a Rust caller in this crate, which holds
    /// the book itself rather than a Python reference to it.
    #[cfg(test)]
    pub(crate) fn booked(
        mut self,
        id: &str,
        instrument: &PyInstrument,
        quantity: f64,
    ) -> PyResult<Self> {
        finite_quantity(id, quantity)?;
        self.inner = self.inner.add(id, instrument.inner.clone(), quantity);
        Ok(self)
    }
}

#[pymethods]
impl PyBook {
    /// `copy.copy`: A copy is its own book: attaching a market to one leaves the other as it was.
    fn __copy__(&self) -> Self {
        self.clone()
    }

    /// `copy.deepcopy`, as `copy.copy`: what this holds is shared immutable
    /// data, so there is nothing further down to copy.
    fn __deepcopy__(&self, _memo: &Bound<'_, PyAny>) -> Self {
        self.clone()
    }

    /// `pickle` support: the book as the core's saved state — its trades,
    /// reporting and scales, and the market attached to it — with that
    /// market's source object beside it for `pickle` to save. Read back, it
    /// values and risks as it did here.
    fn __reduce__<'py>(&self, py: Python<'py>) -> PyResult<pickling::Reduced<'py>> {
        let rebuild = py.get_type::<Self>().getattr("_from_state")?.unbind();
        Ok((
            rebuild,
            (
                pickling::saved(py, &self.inner)?,
                pickling::source_of(py, self.inner.market_context()),
            ),
        ))
    }

    /// The book `__reduce__` saved. Not a constructor a caller writes.
    #[staticmethod]
    #[pyo3(signature = (state, source=None))]
    fn _from_state(
        py: Python<'_>,
        state: &[u8],
        source: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let mut inner: CoreBook = pickling::read(py, state)?;
        if let Some(market) = inner.market_context().cloned() {
            inner = inner.attach_market(pickling::reattached(market, source)?);
        }
        Ok(PyBook { inner })
    }

    /// Set `repo_valuation` to choose the book's repo convention for pricing
    /// and P&L. Explicit trade choices win. The default is discounted net cash.
    ///
    /// A book of `trades`, reporting in `reporting_currency`, on `market` — each
    /// optional, an empty book where all are omitted. `Book(trades,
    /// market=market, reporting_currency="USD")` is
    /// `Book().extend(trades).reporting_in("USD")` with `market` attached,
    /// stated once rather than as three verbs of which two change the book
    /// in place and one hands back another.
    ///
    /// `trades` is what `extend` takes and `trades()` hands back. A market
    /// attaches as `attach_market` attaches it, fetching what the book needs
    /// for the market's date where it has a data source.
    ///
    /// `name`, `portfolio`, `desk`, `business`, `trading_location` and
    /// `accounting_treatment` describe the book: free text, each unset unless
    /// stated, read back with `label` and used by a `Portfolio` to slice and
    /// group. They change no figure the book returns; `accounting_treatment`
    /// is a label like the others.
    #[new]
    #[pyo3(signature = (trades = None, *, market = None, reporting_currency = None, name = None, portfolio = None, desk = None, business = None, trading_location = None, accounting_treatment = None, repo_valuation = None, trs_funding_valuation = None))]
    #[allow(clippy::too_many_arguments)]
    fn stated(
        py: Python<'_>,
        trades: Option<Vec<Bound<'_, PyAny>>>,
        market: Option<&PyMarket>,
        reporting_currency: Option<&str>,
        name: Option<&str>,
        portfolio: Option<&str>,
        desk: Option<&str>,
        business: Option<&str>,
        trading_location: Option<&str>,
        accounting_treatment: Option<&str>,
        repo_valuation: Option<crate::vocab::Named<helixrs::RepoValuation>>,
        trs_funding_valuation: Option<crate::vocab::Named<helixrs::FundingValuation>>,
    ) -> PyResult<Self> {
        let mut inner = CoreBook::default();
        if let Some(mode) = trs_funding_valuation {
            inner = inner.with_trs_funding_valuation(mode.value());
        }
        if let Some(mode) = repo_valuation {
            inner = inner.with_repo_valuation(mode.value());
        }
        for (dimension, value) in [
            (Dimension::Name, name),
            (Dimension::Portfolio, portfolio),
            (Dimension::Desk, desk),
            (Dimension::Business, business),
            (Dimension::TradingLocation, trading_location),
            (Dimension::AccountingTreatment, accounting_treatment),
        ] {
            if let Some(value) = value {
                inner = inner.labelled(dimension, value);
            }
        }
        if let Some(trades) = trades {
            inner = inner.extend(bookings(&trades)?);
        }
        if let Some(code) = reporting_currency {
            inner = inner.reporting_in(currency(code)?);
        }
        let mut book = Self { inner };
        if let Some(market) = market {
            let as_of = market.inner.as_of();
            book.inner = std::mem::take(&mut book.inner).attach_market(market.inner.clone());
            book.ensure(py, as_of)?;
        }
        Ok(book)
    }

    /// Books `quantity` of `instrument` under `id` **in this book** and hands
    /// the same book back, so the call chains and a bare `book.add(...)`
    /// books the trade all the same. The market the book carries stays.
    ///
    /// The three verbs that build a book — `add`, `extend`, `attach_market`
    /// — change it in place. The verbs that derive another book from it —
    /// `through`, `under`, `reporting_in`, `scaled` — hand back a new one and
    /// leave it as it was; `copy.copy(book)` is the book to add to without
    /// touching this one.
    ///
    /// An `id` is a label, not a key: booking under one already in the book
    /// adds a second position beside the first and replaces nothing, as the
    /// components of one FpML trade are booked under its one identifier.
    /// Every position keeps its own row in `trades()` and `npv_by_trade()`,
    /// and a caller who wants one row per id sums them.
    ///
    /// `quantity` defaults to one: the instrument already carries its
    /// notional and its side, so a book of trades as confirmed states none.
    /// A position in several, or a sold one, states it — negative is sold.
    ///
    /// `dv01` sizes the position by its risk instead: money per basis point
    /// in the reporting currency, `10_000` for "10k". The quantity is solved
    /// on the book's market so the position's DV01 is `dv01` in magnitude; a
    /// positive target holds the instrument as built, a negative one short,
    /// and a swap's side is never changed. Give `quantity` or `dv01`, not
    /// both. A target with no market attached, a zero target, or an
    /// instrument with no rate DV01 raises `ValueError`.
    ///
    /// The book holds the instrument itself, not a copy: one instrument may be
    /// booked many times, or in many books, at the cost of a reference each.
    #[pyo3(signature = (id, instrument, quantity = None, *, dv01 = None, cds_config=None))]
    fn add<'py>(
        mut slf: PyRefMut<'py, Self>,
        id: &str,
        instrument: &PyInstrument,
        quantity: Option<f64>,
        dv01: Option<f64>,
        cds_config: Option<crate::products::PyIsdaCdsConfig>,
    ) -> PyResult<PyRefMut<'py, Self>> {
        let instrument = instrument.configured(cds_config)?;
        let quantity = match (quantity, dv01) {
            (Some(_), Some(_)) => {
                return Err(PyValueError::new_err(format!(
                    "trade {id}: give a quantity or a dv01 target, only one may be given"
                )));
            }
            // One unit is risked alone and the book is read, not copied: a
            // refusal leaves it as it was because nothing was taken from it.
            (_, Some(target)) => slf
                .inner
                .quantity_for_dv01(&instrument.inner, target)
                .map_err(sizing_err)?,
            (quantity, None) => {
                let quantity = quantity.unwrap_or(1.0);
                finite_quantity(id, quantity)?;
                quantity
            }
        };
        let book = std::mem::take(&mut slf.inner);
        slf.inner = book.add(id, std::sync::Arc::clone(&instrument.inner), quantity);
        Ok(slf)
    }

    /// Books every `(id, instrument, quantity)` of `trades` in this book, in
    /// order, and hands the same book back, as `add` does for one. A
    /// non-finite quantity is refused naming its trade, and nothing is
    /// booked.
    fn extend<'py>(
        mut slf: PyRefMut<'py, Self>,
        trades: Vec<Bound<'py, PyAny>>,
    ) -> PyResult<PyRefMut<'py, Self>> {
        let trades = bookings(&trades)?;
        slf.inner = std::mem::take(&mut slf.inner).extend(trades);
        Ok(slf)
    }

    /// A book of every trade `documents` hold, with what was not booked.
    ///
    /// Each document is its text, labelled by its one-based position, or a
    /// `(label, text)` pair. Every trade is read as `party`, its CSA from
    /// `counterparties`, its credit identities from `credit` and its bond
    /// from `securities`, as ``fpml.read_all`` reads them; each component is
    /// booked under the trade's identifier, or ``label#position`` where it
    /// states none. The book reports in `reporting_currency` where given.
    ///
    /// Returns an ``fpml.FpmlBook``: its ``book``, and its ``refusals``, a
    /// ``Records`` with the columns ``source, position, trade, element,
    /// reason``. With `strict`,
    /// the first refusal raises ``ValueError`` and nothing is booked — a
    /// ``ValueError`` as every FpML reading raises one, a document being the
    /// caller's input and no layer of the engine having run.
    #[classmethod]
    #[pyo3(signature = (documents, *, party = None, counterparties = None, credit = None, securities = None, reporting_currency = None, strict = false))]
    #[allow(clippy::too_many_arguments)]
    fn from_fpml(
        cls: &Bound<'_, pyo3::types::PyType>,
        documents: Vec<Bound<'_, PyAny>>,
        party: Option<String>,
        counterparties: Option<Vec<PyRef<'_, PyCounterparty>>>,
        credit: Option<std::collections::HashMap<String, String>>,
        securities: Option<std::collections::HashMap<String, PyRef<'_, stores::PyFixedRateBond>>>,
        reporting_currency: Option<&str>,
        strict: bool,
    ) -> PyResult<crate::fpml::PyFpmlBook> {
        let mut docs: Vec<(String, String)> = Vec::with_capacity(documents.len());
        for (n, doc) in documents.iter().enumerate() {
            match doc.extract::<(String, String)>() {
                Ok(pair) => docs.push(pair),
                Err(_) => docs.push(((n + 1).to_string(), doc.extract::<String>()?)),
            }
        }
        let borrowed: Vec<(&str, &str)> =
            docs.iter().map(|(l, t)| (l.as_str(), t.as_str())).collect();
        let options = fpml::Options::new(party, counterparties, credit, securities)?;
        let reporting_currency = reporting_currency.map(currency).transpose()?;
        // The reads touch no Python object, so other threads run during them.
        let read = cls
            .py()
            .detach(|| CoreBook::from_fpml(&borrowed, &options.read(), reporting_currency));
        if strict && let Some(first) = read.refusals.first() {
            return Err(PyValueError::new_err(first.to_string()));
        }
        let element = |e: &helixrs::fpml::FpmlError| match e {
            helixrs::fpml::FpmlError::Unsupported { element, .. }
            | helixrs::fpml::FpmlError::Missing { element, .. }
            | helixrs::fpml::FpmlError::Value { element, .. } => element.clone(),
            _ => String::new(),
        };
        let r = &read.refusals;
        let refusals = helixrs::market::frame::Records::new(vec![
            (
                "source",
                helixrs::market::frame::Column::Text(r.iter().map(|x| x.source.clone()).collect()),
            ),
            (
                "position",
                helixrs::market::frame::Column::Number(
                    #[allow(clippy::cast_precision_loss)]
                    r.iter()
                        .map(|x| x.position.map_or(f64::NAN, |p| p as f64))
                        .collect(),
                ),
            ),
            (
                "trade",
                helixrs::market::frame::Column::Text(
                    r.iter()
                        .map(|x| x.trade.clone().unwrap_or_default())
                        .collect(),
                ),
            ),
            (
                "element",
                helixrs::market::frame::Column::Text(r.iter().map(|x| element(&x.error)).collect()),
            ),
            (
                "reason",
                helixrs::market::frame::Column::Text(
                    r.iter().map(|x| x.error.to_string()).collect(),
                ),
            ),
        ]);
        Ok(crate::fpml::PyFpmlBook {
            book: Py::new(cls.py(), Self { inner: read.book })?,
            refusals: records::PyRecords::new(refusals),
        })
    }

    /// The book reporting in `currency`: every trade's value converted to that
    /// currency at the market's spot. The new book carries this book's market.
    pub(crate) fn reporting_in(&self, currency: &str) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .reporting_in(crate::arguments::currency(currency)?),
        })
    }

    /// Attaches `market` to this book **in place**, returns the same book so
    /// the call chains, and fetches what the book needs for `market`'s date
    /// (today where it has none) from the market's data source.
    ///
    /// Unlike every `with_*` on `Book`, it changes its receiver and may do IO:
    /// the market is the book's from here on, and every verb values against
    /// it. The book handed back is the receiver itself, not a copy, so
    /// `book = Book().add(...).attach_market(market)` and a bare
    /// `book.attach_market(market)` leave the same book. A market holding
    /// everything the book reads attaches without calling any source; an
    /// offline one (`with_data_source(None)`) never fetches. With no `market`,
    /// an undated `MarketContext()` carrying the default source is attached.
    #[pyo3(signature = (market = None))]
    fn attach_market<'py>(
        mut slf: PyRefMut<'py, Self>,
        market: Option<&PyMarket>,
    ) -> PyResult<PyRefMut<'py, Self>> {
        let py = slf.py();
        let market = market.map_or_else(CoreMarket::undated, |m| m.inner.clone());
        let as_of = market.as_of();
        slf.inner = std::mem::take(&mut slf.inner).attach_market(market);
        slf.ensure(py, as_of)?;
        Ok(slf)
    }

    /// The market this book carries, or `None`. A call, as every reading
    /// of a book is and as the Rust book's `market_context()` is.
    fn market_context(&self) -> Option<PyMarket> {
        self.inner
            .market_context()
            .map(|m| PyMarket { inner: m.clone() })
    }

    /// Fetches what this book reads at `as_of` from its market's data source
    /// and keeps it — the explicit form of the fetch every verb makes for a
    /// date it lacks, as the Rust book's `fetch_market_data`. An undated
    /// market is attached first where none is. On a refusal it raises the
    /// verbs' `SnapshotError` (or the source's own exception) and leaves the
    /// market as it was; `last_fetch()` says what was asked either way.
    #[pyo3(signature = (*, as_of))]
    fn fetch_market_data(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> PyResult<()> {
        if self.inner.market_context().is_none() {
            self.inner = std::mem::take(&mut self.inner).attach_market(CoreMarket::undated());
        }
        let book = &mut self.inner;
        py.detach(|| book.fetch_market_data(as_of))
            .map_err(|e| sources::snapshot_err(py, e))
    }

    /// Asks the market's data source again for every input the book's market
    /// fetched at `as_of`, and keeps the result, as `MarketContext.refresh`
    /// refreshes a market. Where the market fetched nothing at `as_of` no
    /// source is called. On a refusal it raises as `fetch_market_data` does
    /// and leaves the market as it was.
    #[pyo3(signature = (*, as_of))]
    fn refresh_market_data(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> PyResult<()> {
        let book = &mut self.inner;
        py.detach(|| book.refresh_market_data(as_of))
            .map_err(|e| sources::snapshot_err(py, e))
    }

    /// What the book's last fetch asked for and got: `family` (`strip`,
    /// `fixing`, `fx`, `unresolved`, `equity_spot`, `future_price`,
    /// `bond_quote`), `key`, `status` (`answered`, `missing`, `absent`) and
    /// `reason`, which a book's fetch leaves empty. Empty before any fetch.
    fn last_fetch(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.last_fetch().records())
    }

    /// The first half of a fetch: the `RecipeAsk` a source must answer before
    /// the demand at `as_of` can be stated, or `None` where nothing is to be
    /// asked. With `market_data_demand` and `install_market_data`, the halves an async caller
    /// drives: `recipe_ask` → `await recipes` → `market_data_demand` → `await fetch`
    /// → `install_market_data`.
    #[pyo3(signature = (*, as_of = None))]
    fn recipe_ask(
        &self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<Option<sources::PyRecipeAsk>> {
        let as_of = portfolio::default_date(py, as_of, self.inner.market_context())?;
        let ask = self
            .inner
            .recipe_ask(as_of)
            .map_err(|e| sources::snapshot_err(py, e))?;
        Ok(ask.map(|inner| sources::PyRecipeAsk { inner }))
    }

    /// The second half's start: `recipes` (a source's answer to
    /// `recipe_ask`, as `curves.RecipeSpec` values) kept as the source's
    /// recipes for `as_of`, this book's market moved to `as_of`, and that
    /// date's `Demand` — empty where nothing is missing.
    #[pyo3(signature = (*, as_of, recipes = Vec::new()))]
    fn market_data_demand(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
        recipes: Vec<PyRef<'_, sources::PyRecipeSpec>>,
    ) -> PyResult<sources::PyDemand> {
        let specs: Vec<helixrs::RecipeSpec> = recipes.iter().map(|r| r.inner.clone()).collect();
        let inner = self
            .inner
            .market_data_demand(as_of, &specs)
            .map_err(|e| sources::snapshot_err(py, e))?;
        Ok(sources::PyDemand { inner })
    }

    /// The last half: `data` (a source's answer to `demand`) built into this
    /// book's market at the demand's date and kept, and `last_fetch()`
    /// written — on a refusal as well, which raises `SnapshotError` naming
    /// every gap and leaves the market as it was.
    fn install_market_data(
        &mut self,
        py: Python<'_>,
        demand: &sources::PyDemand,
        data: &sources::PyMarketData,
    ) -> PyResult<()> {
        let (demand, data) = (demand.inner.clone(), data.inner.clone());
        let book = &mut self.inner;
        py.detach(|| book.install_market_data(&demand, &data))
            .map_err(|e| sources::snapshot_err(py, e))
    }

    /// The single flat volatility under which every option in the book,
    /// priced at it, sums to `premium` — or, with none given, to the book's
    /// own value: the quote a straddle or strangle trades at. The book must
    /// contain FX options on one pair, surface-engine European swaptions
    /// in one currency, or caps and floors on one currency cap surface.
    #[pyo3(signature = (premium = None, *, as_of = None))]
    fn implied_vol(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        premium: Option<f64>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<f64> {
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        py.detach(|| book.implied_vol(premium, as_of)).map_err(err)
    }

    /// This book on its market under `scenario`, at `as_of`: a new book whose
    /// market is the shocked one. What the book lacks at `as_of` is fetched
    /// first, so the shock always reaches the fetched market.
    #[pyo3(signature = (scenario, *, as_of = None))]
    fn under(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        scenario: &PyScenario,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<Self> {
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let (book, scenario) = (&this.inner, &scenario.inner);
        let inner = py
            .detach(|| book.under(scenario, as_of))
            .map_err(scenario_err)?;
        Ok(Self { inner })
    }

    /// A bumped sensitivity, one `(key, value)` row per credit index or
    /// entity: `kind` is `correlation` (each index's base correlation, bumped
    /// in parallel), `recovery` (each entity's market recovery, survival curve
    /// held) or `recovery-quote-held` (CDS quotes held), each the
    /// central-difference value change for a `bump`.
    #[pyo3(signature = (kind, bump = 0.01, *, as_of = None))]
    fn credit_bumps(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        kind: crate::vocab::Named<helixrs::Sensitivity>,
        bump: f64,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        let kind = kind.value();
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let rows = py
            .detach(|| book.credit_bumps(kind, bump, as_of))
            .map_err(credit_bump_err)?;
        Ok(records::PyRecords::new(records::labelled_records(
            "key", "value", &rows,
        )))
    }

    /// The step-revaluation explain of this book from its market at `start`
    /// to `end`, moving the axes in `order` (the core's default where
    /// `None`). Within one day (`start == end`) the snapshot held is the
    /// start and a fresh fetch of the same date — kept as the book's — is the
    /// end. Across days the end is the book's fetch at `end`, and the legs
    /// open with `cash`, paid after `start` and up to `end`, and `carry`,
    /// the book on `start`'s quotes rebuilt at `end` less its value at
    /// `start`.
    ///
    /// The reading between two **dates** of the market the book carries,
    /// fetching what either lacks. `risk.explain_pnl(book, before, after)` is the
    /// reading between two **markets** a caller holds — a scenario, a
    /// restated close — which does no IO and adds no cash or carry leg.
    #[pyo3(signature = (start, end, order = None))]
    fn explain_pnl(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        order: Option<Vec<crate::vocab::Named<RiskAxis>>>,
    ) -> PyResult<PyExplainReport> {
        let order = match order {
            Some(axes) => axes.into_iter().map(crate::vocab::Named::value).collect(),
            None => helixrs::default_order(),
        };
        self.ensure(py, Some(start))?;
        let book = &mut self.inner;
        let inner = py
            .detach(|| book.explain_pnl(start, end, &order))
            .map_err(|e| book_pnl_err(py, e))?;
        Ok(PyExplainReport { inner })
    }

    /// The book's carry and roll from its market's date to `horizon` — a
    /// date, or a tenor such as `"3M"` read forward from the market's date —
    /// on that market alone, with no fetch at the horizon.
    ///
    /// `cash` is what the book is paid after today and up to the horizon;
    /// `carry` its value with forwards realised (today's curves read forward
    /// to the horizon) less its value today; `roll` its value on a static
    /// curve (today's quotes rebuilt at the horizon) less that with forwards
    /// realised; `total` the three summed. Each is in money and in bp of the
    /// book's DV01. A cash bond's carry is net of funding at the market's
    /// repo curve for its currency, or else at the discount curve plus
    /// `repo_spread` (15bp by default), which the report lists as assumed.
    /// Vols, credit and inflation curves, marks, FX spots and bond spreads are
    /// held at today's values and listed as held.
    ///
    /// The market must hold quotes to rebuild: fetched from a source, or
    /// built with `MarketContext.with_recipe_quotes`. A horizon on or before
    /// the market's date raises `ValueError`.
    #[pyo3(signature = (horizon, *, repo_spread = 0.0015))]
    fn carry_roll(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        #[pyo3(from_py_with = horizon_arg)] horizon: helixrs::Horizon,
        repo_spread: f64,
    ) -> PyResult<PyCarryRollReport> {
        Self::prepare(slf, py, None)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let inner = py
            .detach(|| book.carry_roll(horizon, repo_spread))
            .map_err(|e| book_pnl_err(py, e))?;
        Ok(PyCarryRollReport { inner })
    }

    /// `carry_roll` one trade at a time, as one table: a leading `trade`
    /// column, then `leg`, `value` and `bp`, each trade's `bp` over its own
    /// DV01. The values sum across trades to the book's.
    #[pyo3(signature = (horizon, *, repo_spread = 0.0015))]
    fn carry_roll_by_trade(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        #[pyo3(from_py_with = horizon_arg)] horizon: helixrs::Horizon,
        repo_spread: f64,
    ) -> PyResult<records::PyRecords> {
        Self::prepare(slf, py, None)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let records = py
            .detach(|| book.carry_roll_by_trade(horizon, repo_spread))
            .map_err(|e| book_pnl_err(py, e))?;
        Ok(records::PyRecords::new(records))
    }

    /// The predicted explain within one day, on the terms of `explain_pnl`;
    /// across days it is refused. Between two markets a caller holds, the
    /// reading is `risk.predicted_pnl(book, before, after)`.
    fn predicted_pnl(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    ) -> PyResult<PyPredictedPnl> {
        self.ensure(py, Some(start))?;
        let book = &mut self.inner;
        let inner = py
            .detach(|| book.predicted_pnl(start, end))
            .map_err(|e| book_pnl_err(py, e))?;
        Ok(PyPredictedPnl { inner })
    }

    /// The reset P&L within one day, on the terms of `explain_pnl`; across
    /// days it is refused. Between two markets a caller holds, the reading
    /// is `risk.reset_pnl(book, before, after)`.
    fn reset_pnl(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
    ) -> PyResult<PyResetPnl> {
        self.ensure(py, Some(start))?;
        let book = &mut self.inner;
        let inner = py
            .detach(|| book.reset_pnl(start, end))
            .map_err(|e| book_pnl_err(py, e))?;
        Ok(PyResetPnl { inner })
    }

    /// A copy of this book with the fields given set: any of `name`,
    /// `portfolio`, `desk`, `business`, `trading_location` and
    /// `accounting_treatment`, as `book.labelled(desk="RATES")`. The text is
    /// kept exactly as given; empty text, or `None`, leaves the field unset.
    /// This book is left as it was, and the copy carries its market. A name
    /// outside the six raises `ValueError` listing them. No figure the book
    /// returns reads a field: `accounting_treatment` changes no number.
    #[pyo3(signature = (**fields))]
    fn labelled(&self, fields: Option<&Bound<'_, pyo3::types::PyDict>>) -> PyResult<Self> {
        let mut inner = self.inner.clone();
        for (dimension, value) in portfolio::stated_fields(fields)? {
            inner = inner.labelled(dimension, value);
        }
        Ok(Self { inner })
    }

    /// What this book holds for `field`: one of `name`, `portfolio`, `desk`,
    /// `business`, `trading_location` and `accounting_treatment`. `None`
    /// where it was never stated. Any other name raises `ValueError` listing
    /// the six.
    fn label(&self, field: crate::vocab::Named<helixrs::Dimension>) -> Option<String> {
        self.inner.label(field.value()).map(str::to_owned)
    }

    /// Whether `other` is a book of the same trades, reporting currency,
    /// scales and six descriptive fields. The market a book carries is not
    /// compared.
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .cast::<Self>()
            .ok()
            .and_then(|book| book.try_borrow().ok())
            .is_some_and(|book| book.inner == self.inner)
    }

    /// The book restricted to the trades `lens` admits, carrying this book's
    /// market.
    pub(crate) fn through(&self, lens: &PyLens) -> Self {
        Self {
            inner: self.inner.through(&lens.inner),
        }
    }

    /// The trades, as `(id, instrument, quantity)`.
    fn __repr__(&self) -> String {
        let trades = self.inner.trades();
        let ids: Vec<&str> = trades.iter().take(5).map(|t| t.id.as_str()).collect();
        let more = if trades.len() > 5 { ", …" } else { "" };
        let plural = if trades.len() == 1 { "" } else { "s" };
        if trades.is_empty() {
            "Book(no trades)".to_owned()
        } else {
            format!(
                "Book({} trade{plural}: {}{more})",
                trades.len(),
                ids.join(", ")
            )
        }
    }

    /// The book's trades in booking order, each a `Trade`: a tuple of `(id,
    /// instrument, quantity)` whose three terms are also read by name
    /// (`trade.id`, `trade.instrument`, `trade.quantity`). It unpacks and
    /// compares as the tuple it is, so `Book.extend` takes the list back.
    fn trades(&self, py: Python<'_>) -> PyResult<Vec<Py<PyAny>>> {
        self.inner
            .trades()
            .iter()
            .map(|t| trade_object(py, t))
            .collect()
    }

    /// The book's trades in booking order, each a `Trade` — `for trade in
    /// book`, as `trades()` lists them.
    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let trades = pyo3::types::PyList::new(py, self.trades(py)?)?;
        Ok(trades.call_method0("__iter__")?.unbind())
    }

    /// Whether a trade is booked under `id`. Anything but a string is in no
    /// book.
    fn __contains__(&self, id: &Bound<'_, PyAny>) -> bool {
        id.extract::<String>()
            .is_ok_and(|id| self.inner.trades().iter().any(|t| t.id == id))
    }

    /// The trade booked under `id`, as a `Trade`.
    ///
    /// An id is a label, not a key, so this reads the **one** position
    /// booked under it: an id the book does not hold raises `KeyError`
    /// naming it, and an id several positions share raises `KeyError` saying
    /// how many, since handing back the first would hide the rest — read
    /// those from `trades()`. A key that is not a string raises `TypeError`.
    fn __getitem__(&self, py: Python<'_>, id: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let Ok(id) = id.extract::<String>() else {
            let kind = id
                .get_type()
                .name()
                .map_or_else(|_| "that".to_owned(), |n| n.to_string());
            return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                "a Book is indexed by trade id, not by {kind}; for trades by position, \
                 call `trades()`"
            )));
        };
        // One walk for both the count and the position, and only the trade
        // read is made into an object: listing every trade to hand one back
        // would make a loop over a book's ids cost the square of its size.
        let mut booked = self.inner.trades().iter().filter(|t| t.id == id);
        let found = booked.next();
        let positions = usize::from(found.is_some()) + booked.count();
        match positions {
            1 => {
                let trade = found.expect("counted above");
                trade_object(py, trade)
            }
            0 => Err(pyo3::exceptions::PyKeyError::new_err(format!(
                "no trade is booked under {id}"
            ))),
            several => Err(pyo3::exceptions::PyKeyError::new_err(format!(
                "{several} positions are booked under {id}; read them from `trades()`"
            ))),
        }
    }

    /// `measures` from one risk pass at `as_of`, as `(measure, label, value,
    /// scale, curve, date)` rows in the order asked.
    ///
    /// `measures` is a list of measures, or one measure alone:
    /// `book.report(hlx.risk.rates.DV01)` is `book.report([hlx.risk.rates.DV01])`.
    ///
    /// Each measure is a preset (`hlx.risk.rates.PAR_LADDER`), a
    /// `risk.Measure` value, or a spelling — `"npv"`,
    /// `"delta:<axis>[:<basis>[:<aggregation>]][:<scale>]"`, or a preset's
    /// name. A preset asked for by name reports in its default scale
    /// unless the measure or the book states another; a spelling reports per
    /// unit unless the book states one.
    ///
    /// `measure` is the preset's name where the measure is one, and its
    /// spelling otherwise; `scale` is the unit `value` is in. The name is the
    /// **point** measured and never the route to it: `"delta:rate"` is the
    /// point `DV01` names, so its row is keyed `DV01` and differs from the
    /// preset's own only in `scale` — `unit` against `bp`, a factor of ten
    /// thousand. A report asked for both holds two `DV01` rows, told apart by
    /// that column: `report.where(measure="DV01", scale="bp")`. The label
    /// carries which row of a measure this is: empty for a measure that
    /// produces one number, and the curve, the bucket or the ladder point
    /// otherwise.
    ///
    /// A report that asks for no derivative — `"npv"` alone — is the plain
    /// valuation: nothing is recorded, and the value is `npv()` to the bit.
    /// A book of more than 256 trades is risked in blocks of up to that many,
    /// spread over the machine's cores; trades valued on a lattice, a tree or
    /// a finite pool fill a block sooner. Its value is still `npv()` to the
    /// bit and its derivatives are the same on any machine and any number of
    /// threads; they agree with a single pass over the whole book to
    /// rounding (twelve digits), not to the bit.
    #[pyo3(signature = (measures, *, as_of = None))]
    fn report(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        measures: &Bound<'_, PyAny>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        let requests = report_requests(measures)?;
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let rows = py
            .detach(|| book.report(&requests, as_of))
            .map_err(|e| match e {
                // Asking a report for what no report computes is the caller's
                // error, not a failed pass.
                helixrs::RiskError::NotInOnePass { .. } => value_err(e),
                other => err(other),
            })?;
        Ok(records::PyRecords::new(helixrs::trading::report_records(
            &rows,
        )))
    }

    /// `measures` over each position alone: the rows `report` gives a book of
    /// that one trade, under a leading `trade` column carrying its id, with
    /// the columns `trade, measure, label, value, scale, curve, date`. One
    /// risk pass per position, in booking order, on the market, reporting
    /// currency and scales this book carries; two positions booked under one
    /// id are two blocks of rows carrying that id. A first-order measure's
    /// rows sum over the trades to the book's own `report`.
    #[pyo3(signature = (measures, *, as_of = None))]
    fn report_by_trade(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        measures: &Bound<'_, PyAny>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        let requests = report_requests(measures)?;
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let records = py
            .detach(|| book.report_by_trade(&requests, as_of))
            .map_err(|e| match e {
                helixrs::RiskError::NotInOnePass { .. } => value_err(e),
                other => err(other),
            })?;
        Ok(records::PyRecords::new(records))
    }

    /// The book reporting each quantity kind in `scales` wherever a measure
    /// states no scale of its own. The new book carries this book's market.
    fn scaled(&self, scales: &measures::PyScales) -> Self {
        Self {
            inner: self.inner.clone().scaled(scales.inner),
        }
    }

    /// The catalogued measures this book's trades can answer — where its
    /// market holds a snapshot at `as_of`, only those that snapshot can
    /// supply — as the catalogue's records. Never fetches.
    #[pyo3(signature = (*, as_of = None))]
    fn available_measures(
        &self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        let as_of = portfolio::default_date(py, as_of, self.inner.market_context())?;
        let listed = self.inner.available_measures(as_of).map_err(err)?;
        Ok(records::PyRecords::new(
            helixrs::trading::presets::catalogue_records(&listed),
        ))
    }

    /// MarketContext vega per quoted swaption: `((expiry, end), vega)` rows, from
    /// **one** risk pass and the fit's quote sensitivities.
    ///
    /// The book's market must hold the fit pinned — the pass needs the model's
    /// σ as an exogenous input to have a σ row at all.
    #[pyo3(signature = (fit, *, as_of = None))]
    fn market_vega(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        fit: &PyHullWhiteFit,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let (book, calibrated) = (&this.inner, &fit.inner);
        let rows = py
            .detach(|| {
                book.risk(as_of)
                    .map(|(_, risk)| market_vega(calibrated, &risk))
            })
            .map_err(err)?;
        let rows: Vec<((Date, Date), f64)> = rows
            .into_iter()
            .map(|(point, vega)| ((point.expiry, point.end), vega))
            .collect();
        Ok(records::PyRecords::new(records::strip_records(
            "expiry", "end", "vega", &rows,
        )))
    }

    /// How many trades the book holds.
    pub(crate) fn __len__(&self) -> usize {
        self.inner.len()
    }

    /// The book's present value at `as_of` — the attached market's date where
    /// it has one, today otherwise — fetching first whatever the book lacks
    /// there from the market's data source.
    ///
    /// Instantiates the **passive** mode: nothing is recorded, and no tape
    /// exists for a caller to know about.
    ///
    /// The interpreter lock is released for the valuation, and the book is
    /// only read: several threads may value, risk and report one book at the
    /// same time, each getting the result it would get alone. That holds once
    /// the book's market is attached and needs nothing fetched at the date. A
    /// call that has to change the book — the first valuation's attach or
    /// fetch, `add`, `extend`, `attach_market` — raises `RuntimeError` while
    /// another call on the same book is in progress. The error, if any, is
    /// mapped after the lock is back.
    #[pyo3(signature = (*, as_of = None))]
    fn npv(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<f64> {
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        py.detach(|| book.npv(as_of)).map_err(err)
    }

    /// USD balances, sensitivities by curve and date, and contract bumps.
    /// Group by trade, book, counterparty, book_counterparty or total.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature=(market,*,opening=None,by="trade",counterparties=None,margin=None,trade_margin=None,variation_margin=None,pending_margin=None))]
    fn financing_report(
        &self,
        py: Python<'_>,
        market: &PyMarket,
        opening: Option<&PyMarket>,
        by: &str,
        counterparties: Option<std::collections::BTreeMap<String, String>>,
        margin: Option<&crate::exposure::PyMarginAgreement>,
        trade_margin: Option<crate::exposure::TradeMargins<'_>>,
        variation_margin: Option<crate::exposure::Balances>,
        pending_margin: Option<crate::exposure::Balances>,
    ) -> PyResult<records::PyRecords> {
        let terms = crate::exposure::financing_margin(
            margin,
            trade_margin,
            variation_margin,
            pending_margin,
        );
        py.detach(|| {
            self.inner.financing_report(
                &market.inner,
                opening.map(|m| &m.inner),
                by,
                &counterparties.unwrap_or_default(),
                &terms,
            )
        })
        .map(records::PyRecords::new)
        .map_err(|e| book_pnl_err(py, e))
    }

    /// USD financing P&L between two market snapshots, in booking order.
    /// Unwinds enter on their effective dates. The report does no fetching.
    fn financing_pnl(
        &self,
        py: Python<'_>,
        opening: &PyMarket,
        closing: &PyMarket,
    ) -> PyResult<records::PyRecords> {
        py.detach(|| self.inner.financing_pnl(&opening.inner, &closing.inner))
            .map(records::PyRecords::new)
            .map_err(|e| book_pnl_err(py, e))
    }

    /// Capture this book before recording financing unwinds.
    fn financing_lifecycle(&self) -> PyFinancingLifecycle {
        PyFinancingLifecycle(self.inner.financing_lifecycle())
    }

    /// USD financing balances and exposure by position. Pass the opening market
    /// for inception marks and FX. Otherwise assume par and use current FX.
    /// Margin terms apply per position. Positive USD balances and calls are receipts.
    #[pyo3(signature = (*, as_of=None, opening=None, margin=None, trade_margin=None, variation_margin=None, pending_margin=None))]
    #[allow(clippy::too_many_arguments)]
    fn financing_risk(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
        opening: Option<&PyMarket>,
        margin: Option<&crate::exposure::PyMarginAgreement>,
        trade_margin: Option<crate::exposure::TradeMargins<'_>>,
        variation_margin: Option<crate::exposure::Balances>,
        pending_margin: Option<crate::exposure::Balances>,
    ) -> PyResult<records::PyRecords> {
        let terms = crate::exposure::financing_margin(
            margin,
            trade_margin,
            variation_margin,
            pending_margin,
        );
        let date = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let start = opening.map(|m| &m.inner);
        let rows = py
            .detach(|| book.financing_risk_with_margin(Some(date), start, &terms))
            .map_err(err)?;
        Ok(records::PyRecords::new(rows))
    }

    /// Each trade's value at `as_of` (the market's date, else today):
    /// `trade, npv_ccy, npv_local, pnl_ccy, npv_pnl` — in the trade's own
    /// currency, quantity applied, and converted at spot into the P&L currency,
    /// the book's reporting one. `npv_pnl` sums to `npv()`. One row per
    /// position in booking order: two positions booked under one id are two
    /// rows carrying that id, not one row netted.
    #[pyo3(signature = (*, as_of = None))]
    fn npv_by_trade(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let records = py.detach(|| book.npv_by_trade(as_of)).map_err(err)?;
        Ok(records::PyRecords::new(records))
    }

    /// One risk pass at `as_of`, held as a frame: its `npv()`, its raw
    /// `risk()` rows, and `read` on any axis, in the zero or par basis, at
    /// any aggregation — without another pass per reading.
    ///
    /// Selects the reverse mode **internally**. The caller opens nothing, closes
    /// nothing, and never names a tape. A book of more than 256 trades is
    /// risked in blocks across the machine's cores, as `report` describes.
    #[pyo3(signature = (*, as_of = None))]
    fn risk(
        slf: &Bound<'_, Self>,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
    ) -> PyResult<PyRiskFrame> {
        // Note what this crate does *not* reach: nothing here imports the core's
        // `qad` module, so a tape is not merely absent from the Python surface — it is
        // unreachable from this layer. The core selects the mode, and keeps
        // a warm tape per thread behind `Book::risk`, so a Python loop over
        // this method allocates no tape after its first call.
        //
        // The interpreter lock is released for the pass, as for `npv`.
        let as_of = Self::prepare(slf, py, as_of)?;
        let this = Self::reading(slf)?;
        let book = &this.inner;
        let (risk, npv, market) = py
            .detach(|| book.risk_frame(as_of))
            .map_err(err)?
            .into_parts();
        Ok(PyRiskFrame {
            npv,
            risk,
            market,
            financing: book.financing_positions().into(),
        })
    }
}

impl PyBook {
    /// This book carrying `market`, attached without IO — what the crate's
    /// own tests value a book on.
    #[cfg(test)]
    pub(crate) fn on(&self, market: &PyMarket) -> BookOn {
        let book = Self {
            inner: self.inner.clone().attach_market(market.inner.clone()),
        };
        BookOn(Python::attach(|py| {
            Py::new(py, book).expect("a book becomes a Python object")
        }))
    }

    /// This book borrowed to be read. Several threads may hold it so at once;
    /// it is refused only while a call that changes the book is in progress.
    fn reading<'py>(slf: &Bound<'py, Self>) -> PyResult<PyRef<'py, Self>> {
        slf.try_borrow().map_err(|_| book_in_use())
    }

    /// [`ensure`](Self::ensure) for a verb that only reads the book: the
    /// date, with the book changed only where it has to be.
    ///
    /// A book whose market is attached and needs nothing fetched at the date
    /// is left alone and merely read, so any number of threads may be inside
    /// a reading verb on it at once. A book that needs a market attached or
    /// data fetched is borrowed exclusively for that step alone, which is
    /// refused while another thread is reading or changing it.
    fn prepare(slf: &Bound<'_, Self>, py: Python<'_>, as_of: Option<Date>) -> PyResult<Date> {
        {
            let this = Self::reading(slf)?;
            let date = portfolio::default_date(py, as_of, this.inner.market_context())?;
            let book = &this.inner;
            if py.detach(|| book.needs_no_fetch(date)) {
                return Ok(date);
            }
        }
        slf.try_borrow_mut()
            .map_err(|_| book_in_use())?
            .ensure(py, as_of)
    }

    /// Makes sure the book's market covers what the book reads at `as_of`:
    /// attaches an undated market where none is, and — where the market has a
    /// data source — fetches what is missing there, once, in place. A market
    /// with no source is left as it is, so a gap surfaces as the valuation's
    /// own refusal naming the trade. Returns the date.
    fn ensure(&mut self, py: Python<'_>, as_of: Option<Date>) -> PyResult<Date> {
        let as_of = portfolio::default_date(py, as_of, self.inner.market_context())?;
        if self.inner.market_context().is_none() {
            self.inner = std::mem::take(&mut self.inner).attach_market(CoreMarket::undated());
        }
        let offline = self
            .inner
            .market_context()
            .is_some_and(|m| m.data_source().is_none());
        if offline {
            // An offline market is left as it is: a date it does not hold is
            // the valuation's own refusal, and a failed call changes nothing.
            return Ok(as_of);
        }
        let book = &mut self.inner;
        py.detach(|| book.fetch_market_data(as_of))
            .map_err(|e| sources::snapshot_err(py, e))?;
        Ok(as_of)
    }
}

/// A book as Python holds it, for the crate's own tests: the reading verbs
/// borrow the book through its Python object, so a test reaches them through
/// one, under the names the verbs have.
#[cfg(test)]
pub(crate) struct BookOn(Py<PyBook>);

#[cfg(test)]
impl BookOn {
    pub(crate) fn npv(&self, py: Python<'_>, as_of: Option<Date>) -> PyResult<f64> {
        PyBook::npv(self.0.bind(py), py, as_of)
    }

    pub(crate) fn risk(&self, py: Python<'_>, as_of: Option<Date>) -> PyResult<PyRiskFrame> {
        PyBook::risk(self.0.bind(py), py, as_of)
    }

    pub(crate) fn report(
        &self,
        py: Python<'_>,
        measures: &Bound<'_, PyAny>,
        as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        PyBook::report(self.0.bind(py), py, measures, as_of)
    }

    pub(crate) fn under(
        &self,
        py: Python<'_>,
        scenario: &PyScenario,
        as_of: Option<Date>,
    ) -> PyResult<BookOn> {
        let shocked = PyBook::under(self.0.bind(py), py, scenario, as_of)?;
        Ok(BookOn(Py::new(py, shocked)?))
    }

    pub(crate) fn market_vega(
        &self,
        py: Python<'_>,
        fit: &PyHullWhiteFit,
        as_of: Option<Date>,
    ) -> PyResult<records::PyRecords> {
        PyBook::market_vega(self.0.bind(py), py, fit, as_of)
    }
}

/// A call that could not borrow the book because another thread holds it.
fn book_in_use() -> PyErr {
    pyo3::exceptions::PyRuntimeError::new_err(
        "the book is in use by another thread: a call that changes it (adding a trade, \
         attaching a market, or fetching its market's data on a first valuation) cannot run \
         while another call on the same book is in progress",
    )
}

/// A book's P&L refusal: across days a `ValueError` naming the missing legs,
/// a fetch's refusal as a snapshot's, the attribution's as `pnl_err`, and a
/// risk pass's through the shared mapper — so a curve with no ladder is
/// `NoLadderError` here as it is from the risk verb itself, cause chained.
pub(crate) fn book_pnl_err(py: Python<'_>, e: helixrs::BookPnlError) -> PyErr {
    match e {
        helixrs::BookPnlError::Pricing(inner) => err(inner),
        helixrs::BookPnlError::Snapshot(inner) => sources::snapshot_err(py, inner),
        helixrs::BookPnlError::Pnl(inner) => pnl_err(inner),
        helixrs::BookPnlError::Risk(inner) => err(inner),
        helixrs::BookPnlError::AcrossDays { .. }
        | helixrs::BookPnlError::Backward { .. }
        | helixrs::BookPnlError::NothingToRoll { .. }
        | helixrs::BookPnlError::HorizonNotAfter { .. } => PyValueError::new_err(e.to_string()),
        // A failure named after this was written is the library's refusal,
        // not known to be the caller's input: the general class.
        other => crate::exceptions::HelixError::new_err(other.to_string()),
    }
}

/// A position that could not be sized to a DV01: the risk pass's failure as
/// a `RiskError`, every other refusal a `ValueError` naming what to fix.
fn sizing_err(e: helixrs::SizingError) -> PyErr {
    match e {
        // Through the shared mapper, so a curve with no ladder is
        // `NoLadderError`, with its cause, as it is from the risk verb.
        helixrs::SizingError::Risk(inner) => err(inner),
        // No market, a zero target, no rate risk: each says what to fix.
        other => PyValueError::new_err(other.to_string()),
    }
}

/// A carry and roll's horizon: a `datetime.date`, an ISO date, or a tenor
/// such as `"3M"`.
fn horizon_arg(ob: &Bound<'_, PyAny>) -> PyResult<helixrs::Horizon> {
    if let Ok(text) = ob.extract::<String>() {
        return text.parse::<helixrs::Horizon>().map_err(crate::value_err);
    }
    crate::dates_arg::date(ob).map(helixrs::Horizon::Date)
}

/// A snapshot of booked trades with reusable workers for aggregate risk.
/// Pass a fully pinned market to each risk call. Construct a new pool after
/// changing the book. The tape target in bytes is per worker and can be exceeded.
#[pyclass(name = "RiskPool", module = "helixio")]
pub struct PyRiskPool {
    financing: std::sync::Arc<helixrs::trading::FinancingRisk>,
    book: std::sync::Arc<CoreBook>,
    workers: helixrs::RiskPool,
}

#[pymethods]
impl PyRiskPool {
    fn __repr__(&self) -> String {
        format!("RiskPool({} trades)", self.book.trades().len())
    }

    #[new]
    #[pyo3(signature=(book, *, workers=4, tape_bytes=4_194_304))]
    fn new(book: &PyBook, workers: usize, tape_bytes: usize) -> PyResult<Self> {
        let workers = helixrs::RiskPool::new(workers, tape_bytes)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        Ok(Self {
            financing: book.inner.financing_positions().into(),
            book: std::sync::Arc::new(book.inner.clone()),
            workers,
        })
    }

    /// Value the snapshot on the supplied market, with no implicit fetching.
    fn risk_on(&mut self, py: Python<'_>, market: &PyMarket) -> PyResult<PyRiskFrame> {
        let snapshot = std::sync::Arc::new(market.inner.clone());
        let (npv, risk) = py
            .detach(|| self.workers.risk_on(&self.book, &snapshot))
            .map_err(err)?;
        Ok(PyRiskFrame {
            npv,
            risk,
            market: market.inner.clone(),
            financing: self.financing.clone(),
        })
    }
}

/// Snapshot a book and a fully pinned market for independent scenario calls.
#[pyclass(name = "BookCache", module = "helixio", frozen)]
pub struct PyBookCache {
    financing: std::sync::Arc<helixrs::trading::FinancingRisk>,
    cache: std::sync::Arc<helixrs::BookCache>,
    pool: helixrs::ScenarioPool,
}

#[pymethods]
impl PyBookCache {
    #[allow(clippy::unused_self)]
    fn __repr__(&self) -> &'static str {
        "BookCache(a book priced once on its base market)"
    }

    #[new]
    #[pyo3(signature=(book,base,*,workers=4))]
    fn new(py: Python<'_>, book: &PyBook, base: &PyMarket, workers: usize) -> PyResult<Self> {
        let pool = helixrs::ScenarioPool::new(workers)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let cache = py
            .detach(|| {
                helixrs::BookCache::new(book.inner.clone().into(), base.inner.clone().into())
            })
            .map_err(err)?;
        Ok(Self {
            financing: book.inner.financing_positions().into(),
            cache: cache.into(),
            pool,
        })
    }

    /// Reporting-currency value and number of repriced trades.
    fn npv_on(&self, py: Python<'_>, market: &PyMarket) -> PyResult<(f64, usize)> {
        py.detach(|| self.cache.npv_on(&market.inner)).map_err(err)
    }

    /// Value independent markets concurrently in input order.
    fn prices(&self, py: Python<'_>, markets: Vec<PyMarket>) -> PyResult<Vec<(f64, usize)>> {
        let snapshots: Vec<_> = markets.into_iter().map(|m| m.inner.into()).collect();
        py.detach(|| self.pool.prices(&self.cache, &snapshots))
            .map_err(err)
    }

    /// Risk frame and repriced count. The first partial call also records base risk.
    fn risk_on(&self, py: Python<'_>, market: &PyMarket) -> PyResult<(PyRiskFrame, usize)> {
        let (npv, risk, count) = py
            .detach(|| self.cache.risk_on(&market.inner))
            .map_err(err)?;
        Ok((
            PyRiskFrame {
                npv,
                risk,
                market: market.inner.clone(),
                financing: self.financing.clone(),
            },
            count,
        ))
    }
}

/// An immutable history of financing unwinds on the original book.
#[pyclass(name = "FinancingLifecycle", module = "helixio", frozen)]
pub struct PyFinancingLifecycle(helixrs::trading::FinancingLifecycle);

#[pymethods]
impl PyFinancingLifecycle {
    #[allow(clippy::unused_self)]
    fn __repr__(&self) -> &'static str {
        "FinancingLifecycle(a book and its unwinds)"
    }

    /// Return a new history. Omit notional for a full unwind. Cash and basis
    /// are signed USD totals for the closed slice, positive for receipts and long basis.
    #[pyo3(signature=(trade, *, effective_date, settlement_date, settlement_usd, cost_basis_usd, notional=None))]
    fn unwind(
        &self,
        trade: &str,
        #[pyo3(from_py_with = crate::dates_arg::date)] effective_date: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] settlement_date: Date,
        settlement_usd: f64,
        cost_basis_usd: f64,
        notional: Option<f64>,
    ) -> PyResult<Self> {
        self.0
            .unwind(
                trade,
                effective_date,
                settlement_date,
                notional,
                settlement_usd,
                cost_basis_usd,
            )
            .map(Self)
            .map_err(PyValueError::new_err)
    }

    /// Remaining positions on the effective date, excluding closeout cash.
    #[pyo3(signature = (*, as_of))]
    fn book_at(&self, #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date) -> PyBook {
        PyBook {
            inner: self.0.book_at(as_of),
        }
    }

    /// Effective unwinds with realized P&L, pending and settled USD cash.
    ///
    /// Lifecycle events are a work in progress and are subject to change.
    #[pyo3(signature = (*, as_of))]
    fn events(
        &self,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> records::PyRecords {
        records::PyRecords::new(self.0.events(as_of))
    }
}
