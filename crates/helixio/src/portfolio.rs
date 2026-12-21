//! `Portfolio`: several books on one shared market, sliced and grouped by the
//! books' metadata, consolidated into one book, and reported and explained by
//! group. Every figure is the core's; this file marshals.

use jiff::civil::Date;
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyString, PyTuple};

use helixrs::trading::{Dimension, Portfolio, PortfolioExplain};
use helixrs::{MarketContext, RiskAxis};

use crate::{
    PyBook, PyExplainReport, PyMarket, book_pnl_err, currency, err, pickling, records,
    report_requests, sources, value_err,
};

/// The date a verb values at: `as_of` where given, else the attached
/// `market`'s date, else today.
pub(crate) fn default_date(
    py: Python<'_>,
    as_of: Option<Date>,
    market: Option<&MarketContext>,
) -> PyResult<Date> {
    if let Some(as_of) = as_of {
        return Ok(as_of);
    }
    if let Some(date) = market.and_then(MarketContext::as_of) {
        return Ok(date);
    }
    py.import("datetime")?
        .getattr("date")?
        .call_method0("today")?
        .extract()
}

/// The dimension `name` spells, or `ValueError` listing the six.
pub(crate) fn dimension(name: &str) -> PyResult<Dimension> {
    name.parse().map_err(value_err)
}

/// Keyword arguments naming book fields, as `(dimension, text)`: `None` is
/// read as empty text, which unsets or selects the unset.
pub(crate) fn stated_fields(
    fields: Option<&Bound<'_, PyDict>>,
) -> PyResult<Vec<(Dimension, String)>> {
    let Some(fields) = fields else {
        return Ok(Vec::new());
    };
    let mut stated = Vec::with_capacity(fields.len());
    for (name, value) in fields {
        let name: String = name.extract()?;
        let dimension = dimension(&name)?;
        let text = if value.is_none() {
            String::new()
        } else {
            value.extract::<String>().map_err(|_| {
                PyTypeError::new_err(format!("{name} takes text, not {}", type_name(&value)))
            })?
        };
        stated.push((dimension, text));
    }
    Ok(stated)
}

fn type_name(value: &Bound<'_, PyAny>) -> String {
    value
        .get_type()
        .name()
        .map_or_else(|_| "that".to_owned(), |name| name.to_string())
}

/// The dimensions `by` names: `None` for none, one name, or several.
fn dimensions(by: Option<&Bound<'_, PyAny>>) -> PyResult<Vec<Dimension>> {
    let Some(by) = by.filter(|by| !by.is_none()) else {
        return Ok(Vec::new());
    };
    if let Ok(one) = by.cast::<PyString>() {
        return Ok(vec![dimension(one.to_str()?)?]);
    }
    by.try_iter()?
        .map(|name| dimension(&name?.extract::<String>()?))
        .collect()
}

/// Several books held on one market and in one reporting currency.
///
/// The portfolio owns both: a market, reporting currency or scales a member
/// book carries itself are not read. Slice it with `matching`, group it with
/// `by`, and read it as one book with `consolidated`; `report` and
/// `explain_pnl` give value, risk and P&L by group from one call.
#[pyclass(name = "Portfolio", module = "helixio", from_py_object)]
#[derive(Clone, Default)]
pub struct PyPortfolio {
    inner: Portfolio,
}

impl PyPortfolio {
    /// Makes sure the portfolio's market covers what all its books read at
    /// `as_of`, as a book's verbs do: an undated market is attached where
    /// none is, and a market with a data source fetches what is missing,
    /// once, for the whole portfolio. An offline market is left as it is.
    fn ensure(&mut self, py: Python<'_>, as_of: Option<Date>) -> PyResult<Date> {
        let as_of = default_date(py, as_of, self.inner.market_context())?;
        if self.inner.market_context().is_none() {
            self.inner = std::mem::take(&mut self.inner).attach_market(MarketContext::undated());
        }
        let offline = self
            .inner
            .market_context()
            .is_some_and(|m| m.data_source().is_none());
        if offline {
            return Ok(as_of);
        }
        let portfolio = &mut self.inner;
        py.detach(|| portfolio.fetch_market_data(as_of))
            .map_err(|e| sources::snapshot_err(py, e))?;
        Ok(as_of)
    }
}

#[pymethods]
impl PyPortfolio {
    /// A portfolio of `books`, in that order, on `market` and reporting in
    /// `reporting_currency`: each optional, an empty portfolio where all are omitted.
    /// A market attaches as `attach_market` attaches it. The market a book
    /// carries itself is not read.
    #[new]
    #[pyo3(signature = (books = None, *, market = None, reporting_currency = None))]
    fn stated(
        py: Python<'_>,
        books: Option<Vec<PyRef<'_, PyBook>>>,
        market: Option<&PyMarket>,
        reporting_currency: Option<&str>,
    ) -> PyResult<Self> {
        let books = books
            .unwrap_or_default()
            .iter()
            .map(|book| book.inner.clone())
            .collect();
        let mut inner = Portfolio::of(books);
        if let Some(code) = reporting_currency {
            inner = inner.reporting_in(currency(code)?);
        }
        let mut portfolio = Self { inner };
        if let Some(market) = market {
            let as_of = market.inner.as_of();
            portfolio.inner =
                std::mem::take(&mut portfolio.inner).attach_market(market.inner.clone());
            portfolio.ensure(py, as_of)?;
        }
        Ok(portfolio)
    }

    /// `copy.copy`: a copy is its own portfolio.
    fn __copy__(&self) -> Self {
        self.clone()
    }

    /// `copy.deepcopy`, as `copy.copy`: what this holds is shared immutable
    /// data.
    fn __deepcopy__(&self, _memo: &Bound<'_, PyAny>) -> Self {
        self.clone()
    }

    /// `pickle` support: the portfolio as the core's saved state, with its
    /// market's source object beside it, as a book pickles.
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

    /// The portfolio `__reduce__` saved. Not a constructor a caller writes.
    #[staticmethod]
    #[pyo3(signature = (state, source=None))]
    fn _from_state(
        py: Python<'_>,
        state: &[u8],
        source: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let mut inner: Portfolio = pickling::read(py, state)?;
        if let Some(market) = inner.market_context().cloned() {
            inner = inner.attach_market(pickling::reattached(market, source)?);
        }
        Ok(Self { inner })
    }

    /// Whether `other` is a portfolio of equal books in the same order,
    /// reporting in the same currency. The market is not compared.
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .cast::<Self>()
            .ok()
            .and_then(|portfolio| portfolio.try_borrow().ok())
            .is_some_and(|portfolio| portfolio.inner == self.inner)
    }

    fn __repr__(&self) -> String {
        let books = self.inner.books();
        let trades: usize = books.iter().map(helixrs::Book::len).sum();
        format!(
            "Portfolio({} book{}, {trades} trade{})",
            books.len(),
            if books.len() == 1 { "" } else { "s" },
            if trades == 1 { "" } else { "s" },
        )
    }

    /// How many books the portfolio holds.
    fn __len__(&self) -> usize {
        self.inner.len()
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

    /// The member books, in portfolio order. Each carries its trades and its
    /// fields and no market: value a member through `by("name")` or
    /// `matching(...)`, which hand back books on the portfolio's market.
    fn books(&self) -> Vec<PyBook> {
        self.inner
            .books()
            .iter()
            .map(|book| PyBook {
                inner: book.clone(),
            })
            .collect()
    }

    /// The portfolio reporting in `currency`: every figure it gives, and every
    /// book it hands back, is converted to that currency at the market's
    /// spots. Needed where the trades are in more than one currency.
    fn reporting_in(&self, currency: &str) -> PyResult<Self> {
        Ok(Self {
            inner: self
                .inner
                .clone()
                .reporting_in(crate::arguments::currency(currency)?),
        })
    }

    /// Attaches `market` to this portfolio **in place**, returns the same
    /// portfolio, and fetches what all its books need for `market`'s date
    /// from the market's data source, as `Book.attach_market` does. With no
    /// `market`, an undated `MarketContext()` carrying the default source.
    #[pyo3(signature = (market = None))]
    fn attach_market<'py>(
        mut slf: PyRefMut<'py, Self>,
        market: Option<&PyMarket>,
    ) -> PyResult<PyRefMut<'py, Self>> {
        let py = slf.py();
        let market = market.map_or_else(MarketContext::undated, |m| m.inner.clone());
        let as_of = market.as_of();
        slf.inner = std::mem::take(&mut slf.inner).attach_market(market);
        slf.ensure(py, as_of)?;
        Ok(slf)
    }

    /// The market this portfolio carries, or `None`.
    fn market_context(&self) -> Option<PyMarket> {
        self.inner
            .market_context()
            .map(|m| PyMarket { inner: m.clone() })
    }

    /// Fetches what the whole portfolio reads at `as_of` from its market's
    /// data source and keeps it: one fetch for all the books, and none where
    /// the market already holds everything. On a refusal the market is left
    /// as it was.
    #[pyo3(signature = (*, as_of))]
    fn fetch_market_data(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> PyResult<()> {
        if self.inner.market_context().is_none() {
            self.inner = std::mem::take(&mut self.inner).attach_market(MarketContext::undated());
        }
        let portfolio = &mut self.inner;
        py.detach(|| portfolio.fetch_market_data(as_of))
            .map_err(|e| sources::snapshot_err(py, e))
    }

    /// Asks the market's data source again for every input the portfolio's
    /// market fetched at `as_of`, and keeps the result, as
    /// `Book.refresh_market_data` does for one book. On a refusal the market
    /// is left as it was.
    #[pyo3(signature = (*, as_of))]
    fn refresh_market_data(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] as_of: Date,
    ) -> PyResult<()> {
        let portfolio = &mut self.inner;
        py.detach(|| portfolio.refresh_market_data(as_of))
            .map_err(|e| sources::snapshot_err(py, e))
    }

    /// The portfolio of the member books that hold every value given, as
    /// `portfolio.matching(desk="RATES", trading_location="LDN")`, in their
    /// original order and on the same market and reporting currency. Values
    /// are compared exactly. Empty text, or `None`, selects the books where
    /// the field is unset. A selection no book meets is an empty portfolio.
    /// A name outside `name`, `portfolio`, `desk`, `business`,
    /// `trading_location` and `accounting_treatment` raises `ValueError`.
    #[pyo3(signature = (**fields))]
    fn matching(&self, fields: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let stated = stated_fields(fields)?;
        let fields: Vec<(Dimension, &str)> = stated
            .iter()
            .map(|(dimension, value)| (*dimension, value.as_str()))
            .collect();
        Ok(Self {
            inner: self.inner.matching(&fields),
        })
    }

    /// One book per distinct combination of the fields named, as
    /// `portfolio.by("desk", "trading_location")`: a list of `(key, book)`,
    /// in the order each combination first appears among the member books.
    /// `key` is a tuple with one text per field, empty where a book leaves
    /// the field unset. Each book holds its members' trades, is on the
    /// portfolio's market and reporting currency, and carries the fields its
    /// members share, so every book verb applies to a group. With no field
    /// there is one group, the consolidated book.
    #[pyo3(signature = (*fields))]
    fn by(
        &self,
        py: Python<'_>,
        fields: &Bound<'_, PyTuple>,
    ) -> PyResult<Vec<(Py<PyAny>, PyBook)>> {
        let fields = fields
            .iter()
            .map(|name| Ok(name.extract::<crate::vocab::Named<Dimension>>()?.value()))
            .collect::<PyResult<Vec<_>>>()?;
        self.inner
            .by(&fields)
            .into_iter()
            .map(|(key, book)| {
                Ok((
                    PyTuple::new(py, key)?.into_any().unbind(),
                    PyBook { inner: book },
                ))
            })
            .collect()
    }

    /// One book holding every member book's trades, member by member in
    /// portfolio order, on the portfolio's market and reporting currency.
    /// Its value and risk are those of a book built from the same trades:
    /// risk is one pass over all of them, netted across books. Instruments
    /// are shared with the member books, not copied.
    fn consolidated(&self) -> PyBook {
        PyBook {
            inner: self.inner.consolidated(),
        }
    }

    /// `measures` by group: the rows `Book.report` gives each group's book,
    /// under one leading text column per field named in `by`, the groups in
    /// the order `by(...)` gives them. `by` is a field name or a list of
    /// them; without it the table is the consolidated book's report, with no
    /// leading column. Each group is one risk pass over its own trades, so a
    /// first-order measure sums across the groups to the consolidated figure.
    /// `as_of` defaults to the market's date, and what the portfolio lacks
    /// there is fetched once for all its books.
    #[pyo3(signature = (measures, *, as_of = None, by = None))]
    fn report(
        &mut self,
        py: Python<'_>,
        measures: &Bound<'_, PyAny>,
        #[pyo3(from_py_with = crate::dates_arg::optional_date)] as_of: Option<Date>,
        by: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<records::PyRecords> {
        let requests = report_requests(measures)?;
        let by = dimensions(by)?;
        let as_of = self.ensure(py, as_of)?;
        let portfolio = &self.inner;
        let table = py
            .detach(|| portfolio.report(&requests, as_of, &by))
            .map_err(|e| match e {
                helixrs::RiskError::NotInOnePass { .. } => value_err(e),
                other => err(other),
            })?;
        Ok(records::PyRecords::new(table))
    }

    /// The P&L explain of the portfolio from `start` to `end`, and each
    /// group's legs, on the terms of `Book.explain_pnl`.
    ///
    /// The portfolio fetches each date once for all its books, whatever
    /// `by` names, and explains the whole and every group between the same
    /// two markets, so each leg summed over the groups is the portfolio's.
    /// `total()` is the portfolio's own `ExplainReport`; `records()` is the
    /// groups' legs as one table. `by` is a field name or a list of them.
    /// The portfolio keeps the ending market, so a later call at `end`
    /// fetches nothing; where the explain fails it keeps the market it had.
    #[pyo3(signature = (start, end, order = None, *, by = None))]
    fn explain_pnl(
        &mut self,
        py: Python<'_>,
        #[pyo3(from_py_with = crate::dates_arg::date)] start: Date,
        #[pyo3(from_py_with = crate::dates_arg::date)] end: Date,
        order: Option<Vec<crate::vocab::Named<RiskAxis>>>,
        by: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<PyPortfolioExplain> {
        let order = match order {
            Some(axes) => axes.into_iter().map(crate::vocab::Named::value).collect(),
            None => helixrs::default_order(),
        };
        let by = dimensions(by)?;
        self.ensure(py, Some(start))?;
        let portfolio = &mut self.inner;
        let inner = py
            .detach(|| portfolio.explain_pnl(start, end, &order, &by))
            .map_err(|e| book_pnl_err(py, e))?;
        Ok(PyPortfolioExplain { inner })
    }
}

/// A portfolio's P&L explain: the whole's, and each group's legs.
#[pyclass(
    name = "PortfolioExplain",
    frozen,
    module = "helixio.risk",
    from_py_object
)]
#[derive(Clone)]
pub struct PyPortfolioExplain {
    inner: PortfolioExplain,
}

#[pymethods]
impl PyPortfolioExplain {
    fn __repr__(&self) -> String {
        let total = self.inner.total();
        format!(
            "PortfolioExplain(actual={:.2}, explained={:.2}, {} group rows)",
            total.actual(),
            total.explained(),
            self.inner.records().len()
        )
    }

    /// The portfolio's own explain, as `Book.explain_pnl` gives it for the
    /// consolidated book: its starting value, ending value, cash and legs.
    fn total(&self) -> PyExplainReport {
        PyExplainReport {
            inner: self.inner.total().clone(),
        }
    }

    /// The groups' legs as one table: a text column per field grouped by,
    /// then `axis` and `value` as `ExplainReport.records()` names them. Each
    /// group lists the legs the portfolio's explain lists, in that order.
    /// With no grouping the table is the portfolio's own legs.
    fn records(&self) -> records::PyRecords {
        records::PyRecords::new(self.inner.records().clone())
    }
}
