//! The source ports crossed to Python: the records a source answers with, and
//! the adapter that lets any Python object with the right method be one.
//!
//! A Python source is **structural**: an object with `fetch(demand, as_of)`
//! is a market-data source, one with `recipes(ask)` a recipe source, one with
//! `calendars()` a calendar source — no helixio class to inherit. The ports
//! are synchronous; an `async def fetch` is driven by its caller between
//! `MarketContext.demand` and `MarketContext.with_market_data`, never from
//! here.

use jiff::civil::Date;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use helixrs::market::frame::{Column, Records};
use helixrs::statics::calendars::CalendarSpec;
use helixrs::statics::recipes::Role;
use helixrs::statics::securities::BondMeasure;
use helixrs::{
    BondQuoteMark, CreditCurveId, CreditQuoteKind, CreditQuotes, CurrencyPair, Demand,
    EquitySpotMark, FuturePriceMark, FxSpot, FxVolQuote, FxVolQuotes, Gap, ListedFutureId, Locator,
    MarketData, MarketDataSource, Period, ProjectionSpec, RecipeAsk, RecipeSource, RecipeSpec,
    SnapshotError, SourceError, StripQuotes, WindowSpec,
};

use crate::records::PyRecords;
use crate::{
    PyCurveRecipe, SnapshotError as PySnapshotError, SourceError as PySourceError, err, value_err,
};

// --- Bond quotes -----------------------------------------------------------------

/// A bond measure as Python spells it: `clean`, `dirty`, `yield` or `spread`.
pub(crate) fn measure_name(measure: BondMeasure) -> &'static str {
    match measure {
        BondMeasure::CleanPrice => "clean",
        BondMeasure::DirtyPrice => "dirty",
        BondMeasure::Yield => "yield",
        BondMeasure::Spread => "spread",
    }
}

/// The measure a spelling names, or `ValueError` listing the accepted ones.
pub(crate) fn measure_of(spelled: &str) -> PyResult<BondMeasure> {
    spelled.parse::<BondMeasure>().map_err(value_err)
}

/// The core's `(id, value, measure, observed)` rows as quotes.
pub(crate) fn bond_quote_marks(
    rows: Vec<(String, f64, String, Date)>,
) -> PyResult<Vec<BondQuoteMark>> {
    rows.into_iter()
        .map(|(id, value, measure, observed)| {
            Ok(BondQuoteMark {
                id,
                value,
                measure: measure_of(&measure)?,
                observed,
            })
        })
        .collect()
}

/// Quotes as a table: `id`, `observed`, `value`, `measure`.
pub(crate) fn bond_quote_records(quotes: &[BondQuoteMark]) -> PyRecords {
    PyRecords::new(Records::new(vec![
        (
            "id",
            Column::Text(quotes.iter().map(|q| q.id.clone()).collect()),
        ),
        (
            "observed",
            Column::Date(quotes.iter().map(|q| Some(q.observed)).collect()),
        ),
        (
            "value",
            Column::Number(quotes.iter().map(|q| q.value).collect()),
        ),
        (
            "measure",
            Column::Text(
                quotes
                    .iter()
                    .map(|q| measure_name(q.measure).to_owned())
                    .collect(),
            ),
        ),
    ]))
}

// --- The demand ------------------------------------------------------------------

/// What a book needs from outside to price on a market: quote strips by
/// template, fixings by series and date, FX spots by pair, equity spots by
/// name, listed-future prices by contract, bond quotes by security
/// identifier, credit curves by their full identity — and the curves no
/// recipe builds.
/// `MarketContext.demand(book)` derives one, `MarketContext.demand_of(keys)`
/// states one from explicit keys; a source's `fetch(demand, as_of)` answers
/// it.
#[pyclass(name = "Demand", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyDemand {
    pub(crate) inner: Demand,
}

#[pymethods]
impl PyDemand {
    /// Whether this demand asks a source for anything: a strip, a fixing, a
    /// spot, an equity spot, a future price, a bond quote, a credit curve or
    /// an FX vol surface. An async caller skips its fetch where it does not.
    fn asks(&self) -> bool {
        self.inner.asks()
    }

    /// The date the market is as of.
    #[getter]
    fn as_of(&self) -> Date {
        self.inner.as_of
    }

    /// The currency the book reports in, where it has one.
    #[getter]
    fn reporting(&self) -> Option<String> {
        self.inner.reporting.map(|c| c.code().to_owned())
    }

    /// The collateral keys the snapshot builds, in build order.
    #[getter]
    fn keys(&self) -> Vec<String> {
        self.inner.keys.iter().map(ToString::to_string).collect()
    }

    /// The quote strips: `key` (the collateral key whose recipe names the
    /// template) and `template`.
    #[getter]
    fn strips(&self) -> PyRecords {
        PyRecords::new(Records::new(vec![
            (
                "key",
                Column::Text(
                    self.inner
                        .strips
                        .iter()
                        .map(|s| s.key.to_string())
                        .collect(),
                ),
            ),
            (
                "template",
                Column::Text(
                    self.inner
                        .strips
                        .iter()
                        .map(|s| s.template.clone())
                        .collect(),
                ),
            ),
        ]))
    }

    /// The fixings a valuation reads: `series` and `date`.
    #[getter]
    fn fixings(&self) -> PyRecords {
        PyRecords::new(Records::new(vec![
            (
                "series",
                Column::Text(self.inner.fixings.iter().map(|(s, _)| s.clone()).collect()),
            ),
            (
                "date",
                Column::Date(self.inner.fixings.iter().map(|(_, d)| Some(*d)).collect()),
            ),
        ]))
    }

    /// The FX spots, each in its conventional quotation (`EUR/USD`).
    #[getter]
    fn fx(&self) -> Vec<String> {
        self.inner.fx.iter().map(ToString::to_string).collect()
    }

    /// The curves the book reads that no recipe builds: `curve` and `reason`.
    #[getter]
    fn unresolved(&self) -> PyRecords {
        PyRecords::new(Records::new(vec![
            (
                "curve",
                Column::Text(
                    self.inner
                        .unresolved
                        .iter()
                        .map(|u| u.curve.to_string())
                        .collect(),
                ),
            ),
            (
                "reason",
                Column::Text(
                    self.inner
                        .unresolved
                        .iter()
                        .map(|u| u.reason.clone())
                        .collect(),
                ),
            ),
        ]))
    }

    /// What the book declares that sources do not serve yet.
    #[getter]
    fn out_of_scope(&self) -> Vec<String> {
        self.inner.out_of_scope.clone()
    }

    /// The equities whose quoted spot the market lacks, by name.
    #[getter]
    fn equity_spots(&self) -> Vec<String> {
        self.inner.equity_spots.clone()
    }

    /// The listed futures whose quoted price the market lacks, each as its
    /// contract code (`CBOT-ZN-2027-03`).
    #[getter]
    fn future_prices(&self) -> Vec<String> {
        self.inner
            .future_prices
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    /// The securities whose quote the market lacks, each by its canonical
    /// identifier: one for every security spread a trade reads that the
    /// market does not pin, where it holds a security under that key.
    #[getter]
    fn bond_quotes(&self) -> Vec<String> {
        self.inner.bond_quotes.clone()
    }

    /// The credit curves the book reads that the market does not hold, each
    /// by its full identity: `ENTITY/SENIORITY/DOCCLAUSE/CCY` for a single
    /// name, `FAMILY.SERIESvVERSION` for an index. `MarketData` takes each
    /// spelling back unchanged. The discount curve of each one's currency is
    /// demanded with it, among `keys` and `strips`.
    #[getter]
    fn credit(&self) -> Vec<String> {
        self.inner.credit.iter().map(ToString::to_string).collect()
    }

    /// The FX vol surfaces the book reads that the market does not hold, each
    /// by the pair its FX vol template states (`EUR/USD`). `MarketData`
    /// answers each with the numbers the market quotes, by tenor and quote
    /// name; the template gives them their dates and conventions.
    #[getter]
    fn fx_vols(&self) -> Vec<String> {
        self.inner.fx_vols.iter().map(ToString::to_string).collect()
    }

    /// The keys a recipe source is asked about.
    fn recipe_ask(&self) -> PyRecipeAsk {
        PyRecipeAsk {
            inner: self.inner.recipe_ask(),
        }
    }

    fn __repr__(&self) -> String {
        format!(
            "Demand(as_of={}, strips={}, fixings={}, fx={}, unresolved={})",
            self.inner.as_of,
            self.inner.strips.len(),
            self.inner.fixings.len(),
            self.inner.fx.len(),
            self.inner.unresolved.len()
        )
    }
}

/// What a recipe source is asked about: the date and the collateral keys a
/// book reads.
///
/// `keys` lists only the keys the trades declare. A key built from other
/// keys — a currency under foreign collateral, built from both currencies'
/// own curves — needs their recipes too, and the ask does not name them: a
/// source returns the recipes its answer depends on along with the ones
/// asked for. A recipe for a key not asked about is accepted and used like
/// any other.
#[pyclass(name = "RecipeAsk", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyRecipeAsk {
    pub(crate) inner: RecipeAsk,
}

#[pymethods]
impl PyRecipeAsk {
    /// The date the market is as of.
    #[getter]
    fn as_of(&self) -> Date {
        self.inner.as_of
    }

    /// The collateral keys the book's trades declare.
    #[getter]
    fn keys(&self) -> Vec<String> {
        self.inner.keys.iter().map(ToString::to_string).collect()
    }

    fn __repr__(&self) -> String {
        format!(
            "RecipeAsk(as_of={}, keys={:?})",
            self.inner.as_of,
            self.keys()
        )
    }
}

// --- The answer ------------------------------------------------------------------

/// What a source answered: strips, fixings, spots and marks, each stamped
/// with the date it was observed. Anything a demand names and this does not
/// carry is a gap — a source never pads.
///
/// `strips` is a list of `(template, observed, [(locator, value), ...])`, a
/// locator spelled as a quote sheet spells it (`"5Y"`, `"2027-03-18"`,
/// `"SEP27"`, a window) or given as a date. A rate-future pillar may be
/// `(locator, price, convexity)`, its convexity adjustment a decimal rate the
/// curve fits the futures rate less; `fixings` is a list of
/// `(series, date, value)`; `fx` a list of `(pair, observed, rate)`, the pair
/// as `"EUR/USD"` or `"EURUSD"`, in either orientation; `equity_spots` a list
/// of `(name, observed, price)`; `future_prices` a list of
/// `(contract, observed, price)`, the contract as `"CBOT-ZN-2027-03"`;
/// `bond_quotes` a list of `(id, observed, value, measure)`, the measure
/// `"clean"` or `"dirty"` (a price per 100 face), `"yield"` or `"spread"` (a
/// decimal); `credit` a list of
/// `(identity, observed, recovery, coupon, [(tenor, quote, kind), ...])`, one
/// per credit curve: the identity as a demand's `credit` spells it, the
/// recovery the quotes assume, and one quote for each tenor the source
/// chooses, in increasing order. A quote's kind is `"spread"` (a par spread,
/// as a decimal), `"quoted"` (a quoted, or conventional, spread as a decimal:
/// the flat spread the market quotes the standard contract at, converted to
/// that contract's upfront at the ladder's coupon) or `"upfront"` (a fraction
/// of notional, positive where the protection buyer pays); `coupon` is the
/// running coupon the upfronts and quoted spreads are quoted against, as a
/// decimal, and may be `None` only for a ladder of par spreads; `fx_vols` a
/// list of `(pair, observed, [(tenor, quote, value), ...])`, one per FX vol
/// surface: the pair as a demand's `fx_vols` spells it, and each number the
/// market quotes under its tenor (`"3M"`) and quote name (`"ATM"`, `"25RR"`,
/// `"25BF"`, `"10RR"`, `"10BF"`), as a decimal vol.
/// Every list defaults to empty, so a source states only the families it
/// serves.
#[pyclass(name = "MarketData", frozen, module = "helixio", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyMarketData {
    pub(crate) inner: MarketData,
}

type StripRow<'py> = (String, Date, Vec<Bound<'py, PyAny>>);

/// `(identity, observed, recovery, coupon, [(tenor, quote, kind), ...])`.
type CreditRow<'py> = (
    String,
    Bound<'py, PyAny>,
    f64,
    Option<f64>,
    Vec<(crate::Tenor, f64, crate::vocab::Named<CreditQuoteKind>)>,
);

/// Credit rows as ladders: the identity, each tenor and each kind read as
/// the core spells them, a refusal naming what was given and what is
/// accepted.
fn credit_quotes(rows: Vec<CreditRow<'_>>) -> PyResult<Vec<CreditQuotes>> {
    rows.into_iter()
        .map(|(identity, observed, recovery, coupon, entries)| {
            Ok(CreditQuotes {
                credit: identity.parse::<CreditCurveId>().map_err(value_err)?,
                observed: crate::dates_arg::date(&observed)?,
                recovery,
                coupon,
                entries: credit_entries(entries),
            })
        })
        .collect()
}

/// `(pair, observed, [(tenor, quote, value), ...])`.
type FxVolRow<'py> = (String, Bound<'py, PyAny>, Vec<(crate::Tenor, String, f64)>);

/// FX vol rows as the core holds them: the pair, each tenor and each quote
/// name read as the core spells them, a refusal naming what was given.
fn fx_vol_quotes(rows: Vec<FxVolRow<'_>>) -> PyResult<Vec<FxVolQuotes>> {
    rows.into_iter()
        .map(|(pair, observed, entries)| {
            Ok(FxVolQuotes {
                pair: pair.parse::<CurrencyPair>().map_err(value_err)?,
                observed: crate::dates_arg::date(&observed)?,
                entries: entries
                    .into_iter()
                    .map(|(tenor, quote, value)| {
                        Ok((
                            tenor.0,
                            quote.parse::<FxVolQuote>().map_err(value_err)?,
                            value,
                        ))
                    })
                    .collect::<PyResult<_>>()?,
            })
        })
        .collect()
}

/// A credit ladder's `(tenor, quote, kind)` entries as the core holds them:
/// each tenor and each kind read as the core spells them, a refusal naming
/// what was given and what is accepted.
pub(crate) fn credit_entries(
    entries: Vec<(crate::Tenor, f64, crate::vocab::Named<CreditQuoteKind>)>,
) -> Vec<(Period, f64, CreditQuoteKind)> {
    entries
        .into_iter()
        .map(|(tenor, quote, kind)| (tenor.0, quote, kind.value()))
        .collect()
}

/// The conventional quotation of a currency pair, as a demand lists it:
/// `conventional_pair("USD/EUR")` is `"EUR/USD"`. The pair is spelled
/// `"EUR/USD"` or `"EURUSD"`, in either orientation.
///
/// What a source keying its spots by pair asks: a demand names each spot
/// under this spelling and no other. Text that names no two currencies
/// raises `ValueError`.
#[pyfunction]
pub(crate) fn conventional_pair(pair: &str) -> PyResult<String> {
    let pair = pair.parse::<CurrencyPair>().map_err(value_err)?;
    Ok(helixrs::conventional_pair(pair.base, pair.quote).to_string())
}

/// The canonical spelling of a locator — where a quote sits on its curve: a
/// tenor (`"5Y"`), a date, a contract code (`"SEP27"`) or a window
/// (`"SEP27 - DEC27"`). `locator` is a `str` or a `datetime.date`.
///
/// Accepts exactly what `MarketData` accepts as a strip pillar's locator and
/// refuses anything else with the `ValueError` `MarketData` raises for it,
/// so a source checks its own keys without building an answer.
#[pyfunction]
#[pyo3(name = "locator")]
pub(crate) fn locator_spelling(locator: &Bound<'_, PyAny>) -> PyResult<String> {
    self::locator(locator).map(|l| l.to_string())
}

/// A listed-future contract code read into `(exchange, root, year, month)`:
/// `listed_future_id("CBOT-ZN-2027-03")` is `("CBOT", "ZN", 2027, 3)`.
///
/// Accepts exactly the codes a demand lists under `future_prices` and
/// `MarketData` carries, and refuses anything else with a `ValueError`
/// naming the part at fault: the shape, the exchange, the root, the year or
/// the month.
#[pyfunction]
pub(crate) fn listed_future_id(contract: &str) -> PyResult<(String, String, i32, u32)> {
    let id = contract.parse::<ListedFutureId>().map_err(value_err)?;
    Ok((
        id.exchange().code().to_owned(),
        id.root().to_owned(),
        id.year(),
        id.month(),
    ))
}

/// One strip pillar as a source spells it: `(locator, value)`, or for a rate
/// future `(locator, price, convexity)` — the convexity adjustment a decimal
/// rate the curve fits the futures rate less.
fn strip_entry(entry: &Bound<'_, PyAny>) -> PyResult<(Locator, f64, Option<f64>)> {
    if let Ok((at, value, convexity)) = entry.extract::<(Bound<'_, PyAny>, f64, f64)>() {
        return Ok((locator(&at)?, value, Some(convexity)));
    }
    let (at, value) = entry.extract::<(Bound<'_, PyAny>, f64)>().map_err(|_| {
        // not-a-core-error: the tuple's shape is Python's; the core never saw it.
        pyo3::exceptions::PyTypeError::new_err(
            "a strip pillar is (locator, value), or (locator, price, convexity) for a rate future",
        )
    })?;
    Ok((locator(&at)?, value, None))
}

fn locator(spelled: &Bound<'_, PyAny>) -> PyResult<Locator> {
    if let Ok(date) = spelled.extract::<Date>() {
        return Ok(Locator::Date(date));
    }
    // not-a-core-error: the argument's Python type is wrong; the core never saw it.
    let text: String = spelled.extract().map_err(|_| {
        PyValueError::new_err("a locator is a sheet spelling such as \"5Y\" or a date")
    })?;
    Locator::parse(&text).map_err(value_err)
}

#[pymethods]
impl PyMarketData {
    #[new]
    #[pyo3(signature = (strips=Vec::new(), fixings=Vec::new(), fx=Vec::new(), equity_spots=Vec::new(), future_prices=Vec::new(), bond_quotes=Vec::new(), credit=Vec::new(), fx_vols=Vec::new()))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        strips: Vec<StripRow<'_>>,
        #[pyo3(from_py_with = crate::dates_arg::named_dated_values)] fixings: Vec<(
            String,
            Date,
            f64,
        )>,
        #[pyo3(from_py_with = crate::dates_arg::named_values_dated)] fx: Vec<(String, f64, Date)>,
        #[pyo3(from_py_with = crate::dates_arg::named_values_dated)] equity_spots: Vec<(
            String,
            f64,
            Date,
        )>,
        #[pyo3(from_py_with = crate::dates_arg::named_values_dated)] future_prices: Vec<(
            String,
            f64,
            Date,
        )>,
        #[pyo3(from_py_with = crate::dates_arg::named_tagged_values_dated)] bond_quotes: Vec<(
            String,
            f64,
            String,
            Date,
        )>,
        credit: Vec<CreditRow<'_>>,
        fx_vols: Vec<FxVolRow<'_>>,
    ) -> PyResult<Self> {
        let strips = strips
            .into_iter()
            .map(|(template, observed, entries)| {
                let mut quotes = Vec::with_capacity(entries.len());
                let mut convexity = Vec::new();
                for entry in &entries {
                    let (at, value, adjustment) = strip_entry(entry)?;
                    if let Some(adjustment) = adjustment {
                        convexity.push((at.clone(), adjustment));
                    }
                    quotes.push((at, value));
                }
                Ok(StripQuotes {
                    template,
                    observed,
                    entries: quotes,
                    convexity,
                })
            })
            .collect::<PyResult<_>>()?;
        let fx = fx
            .into_iter()
            .map(|(pair, rate, observed)| {
                Ok(FxSpot {
                    pair: pair.parse::<CurrencyPair>().map_err(value_err)?,
                    rate,
                    observed,
                })
            })
            .collect::<PyResult<_>>()?;
        let equity_spots = equity_spots
            .into_iter()
            .map(|(name, price, observed)| EquitySpotMark {
                name,
                price,
                observed,
            })
            .collect();
        let future_prices = future_prices
            .into_iter()
            .map(|(contract, price, observed)| {
                Ok(FuturePriceMark {
                    contract: contract.parse::<ListedFutureId>().map_err(value_err)?,
                    price,
                    observed,
                })
            })
            .collect::<PyResult<_>>()?;
        Ok(PyMarketData {
            inner: MarketData {
                strips,
                fixings,
                fx,
                equity_spots,
                future_prices,
                bond_quotes: bond_quote_marks(bond_quotes)?,
                credit: credit_quotes(credit)?,
                fx_vols: fx_vol_quotes(fx_vols)?,
            },
        })
    }

    /// The FX vol quotes: `pair`, `tenor`, `quote`, `value`, `observed` — one
    /// row a quote.
    #[getter]
    fn fx_vols(&self) -> PyRecords {
        let rows: Vec<(&FxVolQuotes, &(Period, FxVolQuote, f64))> = self
            .inner
            .fx_vols
            .iter()
            .flat_map(|q| q.entries.iter().map(move |e| (q, e)))
            .collect();
        PyRecords::new(Records::new(vec![
            (
                "pair",
                Column::Text(rows.iter().map(|(q, _)| q.pair.to_string()).collect()),
            ),
            (
                "tenor",
                Column::Text(rows.iter().map(|(_, e)| e.0.to_string()).collect()),
            ),
            (
                "quote",
                Column::Text(rows.iter().map(|(_, e)| e.1.to_string()).collect()),
            ),
            (
                "value",
                Column::Number(rows.iter().map(|(_, e)| e.2).collect()),
            ),
            (
                "observed",
                Column::Date(rows.iter().map(|(q, _)| Some(q.observed)).collect()),
            ),
        ]))
    }

    /// The credit ladders: `credit`, `tenor`, `quote`, `kind`, `recovery`,
    /// `coupon`, `observed` — one row a tenor. `coupon` is NaN on a ladder
    /// that states none.
    #[getter]
    fn credit(&self) -> PyRecords {
        let rows: Vec<(&CreditQuotes, &(Period, f64, CreditQuoteKind))> = self
            .inner
            .credit
            .iter()
            .flat_map(|q| q.entries.iter().map(move |e| (q, e)))
            .collect();
        PyRecords::new(Records::new(vec![
            (
                "credit",
                Column::Text(rows.iter().map(|(q, _)| q.credit.to_string()).collect()),
            ),
            (
                "tenor",
                Column::Text(rows.iter().map(|(_, e)| e.0.to_string()).collect()),
            ),
            (
                "quote",
                Column::Number(rows.iter().map(|(_, e)| e.1).collect()),
            ),
            (
                "kind",
                Column::Text(rows.iter().map(|(_, e)| e.2.code().to_owned()).collect()),
            ),
            (
                "recovery",
                Column::Number(rows.iter().map(|(q, _)| q.recovery).collect()),
            ),
            (
                "coupon",
                Column::Number(
                    rows.iter()
                        .map(|(q, _)| q.coupon.unwrap_or(f64::NAN))
                        .collect(),
                ),
            ),
            (
                "observed",
                Column::Date(rows.iter().map(|(q, _)| Some(q.observed)).collect()),
            ),
        ]))
    }

    /// The bond quotes: `id`, `observed`, `value`, `measure`.
    #[getter]
    fn bond_quotes(&self) -> PyRecords {
        bond_quote_records(&self.inner.bond_quotes)
    }

    /// The strips: `template`, `observed`, `locator`, `value`, `convexity` —
    /// one row a pillar. `convexity` is the adjustment a rate future was
    /// answered with, NaN on a pillar that states none.
    #[getter]
    fn strips(&self) -> PyRecords {
        let rows: Vec<(&StripQuotes, &(Locator, f64))> = self
            .inner
            .strips
            .iter()
            .flat_map(|s| s.entries.iter().map(move |e| (s, e)))
            .collect();
        PyRecords::new(Records::new(vec![
            (
                "template",
                Column::Text(rows.iter().map(|(s, _)| s.template.clone()).collect()),
            ),
            (
                "observed",
                Column::Date(rows.iter().map(|(s, _)| Some(s.observed)).collect()),
            ),
            (
                "locator",
                Column::Text(rows.iter().map(|(_, (l, _))| l.to_string()).collect()),
            ),
            (
                "value",
                Column::Number(rows.iter().map(|(_, (_, v))| *v).collect()),
            ),
            (
                "convexity",
                Column::Number(
                    rows.iter()
                        .map(|(s, (l, _))| {
                            s.convexity
                                .iter()
                                .find(|(at, _)| at == l)
                                .map_or(f64::NAN, |(_, c)| *c)
                        })
                        .collect(),
                ),
            ),
        ]))
    }

    /// The fixings: `series`, `date`, `value`.
    #[getter]
    fn fixings(&self) -> PyRecords {
        let f = &self.inner.fixings;
        PyRecords::new(Records::new(vec![
            (
                "series",
                Column::Text(f.iter().map(|(s, _, _)| s.clone()).collect()),
            ),
            (
                "date",
                Column::Date(f.iter().map(|(_, d, _)| Some(*d)).collect()),
            ),
            (
                "value",
                Column::Number(f.iter().map(|(_, _, v)| *v).collect()),
            ),
        ]))
    }

    /// The spots: `pair`, `observed`, `rate`.
    #[getter]
    fn fx(&self) -> PyRecords {
        let f = &self.inner.fx;
        PyRecords::new(Records::new(vec![
            (
                "pair",
                Column::Text(f.iter().map(|s| s.pair.to_string()).collect()),
            ),
            (
                "observed",
                Column::Date(f.iter().map(|s| Some(s.observed)).collect()),
            ),
            ("rate", Column::Number(f.iter().map(|s| s.rate).collect())),
        ]))
    }

    /// The equity spots: `name`, `observed`, `price`.
    #[getter]
    fn equity_spots(&self) -> PyRecords {
        let m = &self.inner.equity_spots;
        PyRecords::new(Records::new(vec![
            (
                "name",
                Column::Text(m.iter().map(|s| s.name.clone()).collect()),
            ),
            (
                "observed",
                Column::Date(m.iter().map(|s| Some(s.observed)).collect()),
            ),
            ("price", Column::Number(m.iter().map(|s| s.price).collect())),
        ]))
    }

    /// The listed-future prices: `contract`, `observed`, `price`.
    #[getter]
    fn future_prices(&self) -> PyRecords {
        let m = &self.inner.future_prices;
        PyRecords::new(Records::new(vec![
            (
                "contract",
                Column::Text(m.iter().map(|s| s.contract.to_string()).collect()),
            ),
            (
                "observed",
                Column::Date(m.iter().map(|s| Some(s.observed)).collect()),
            ),
            ("price", Column::Number(m.iter().map(|s| s.price).collect())),
        ]))
    }

    fn __repr__(&self) -> String {
        format!(
            "MarketData(strips={}, fixings={}, fx={}, equity_spots={}, future_prices={}, \
             bond_quotes={}, credit={}, fx_vols={})",
            self.inner.strips.len(),
            self.inner.fixings.len(),
            self.inner.fx.len(),
            self.inner.equity_spots.len(),
            self.inner.future_prices.len(),
            self.inner.bond_quotes.len(),
            self.inner.credit.len(),
            self.inner.fx_vols.len()
        )
    }
}

// --- Reference data as data ------------------------------------------------------

/// A calendar stated as data, for `dates.ingest_calendars`: the code it binds,
/// the holidays it closes, and the days that are not business days (Saturday
/// and Sunday where `weekend` names none).
#[pyclass(
    name = "CalendarSpec",
    frozen,
    module = "helixio.dates",
    from_py_object
)]
#[derive(Clone)]
pub(crate) struct PyCalendarSpec {
    pub(crate) inner: CalendarSpec,
}

#[pymethods]
impl PyCalendarSpec {
    #[new]
    #[pyo3(signature = (code, holidays, weekend=None))]
    fn new(
        code: String,
        #[pyo3(from_py_with = crate::dates_arg::dates)] holidays: Vec<Date>,
        weekend: Option<Vec<crate::vocab::Named<helixrs::DayOfWeek>>>,
    ) -> PyResult<Self> {
        Ok(PyCalendarSpec {
            inner: CalendarSpec::new(code, holidays)
                .with_weekmask(crate::calendars::weekmask_of(weekend)?),
        })
    }

    /// The code the calendar binds.
    #[getter]
    fn code(&self) -> String {
        self.inner.code.clone()
    }

    /// The holidays it closes.
    #[getter]
    fn holidays(&self) -> Vec<Date> {
        self.inner.holidays.clone()
    }

    fn __repr__(&self) -> String {
        format!(
            "CalendarSpec({:?}, {} holidays)",
            self.inner.code,
            self.inner.holidays.len()
        )
    }
}

/// A curve recipe stated as data, validated exactly as the recipe builder
/// validates it: the collateral key, the currency, the discount segments as
/// `(role, template)` in order, per projection index `"telescoping"` or the
/// template of its own strip, the windows as `(template, start, end)`, and an
/// optional triangulation hub.
#[pyclass(name = "RecipeSpec", frozen, module = "helixio.curves", from_py_object)]
#[derive(Clone)]
pub(crate) struct PyRecipeSpec {
    pub(crate) inner: RecipeSpec,
}

#[pymethods]
impl PyRecipeSpec {
    #[new]
    #[pyo3(signature = (key, currency, discount=Vec::new(), projection=None, windows=Vec::new(), via=None, overlap=crate::vocab::Named::parsed("trim")))]
    fn new(
        key: &str,
        currency: String,
        discount: Vec<(crate::vocab::Named<Role>, String)>,
        projection: Option<&Bound<'_, PyDict>>,
        #[pyo3(from_py_with = crate::dates_arg::named_date_pairs)] windows: Vec<(
            String,
            Date,
            Date,
        )>,
        via: Option<String>,
        overlap: crate::vocab::Named<helixrs::statics::recipes::Overlap>,
    ) -> PyResult<Self> {
        let mut spec = RecipeSpec::new(key.parse().map_err(value_err)?, currency);
        for (role, template) in discount {
            spec.discount.push((role.value(), template));
        }
        if let Some(projection) = projection {
            for (index, source) in projection.iter() {
                let index: String = index.extract()?;
                let source: String = source.extract()?;
                let source = if source.eq_ignore_ascii_case("telescoping") {
                    ProjectionSpec::Telescoping
                } else {
                    ProjectionSpec::Strip(source)
                };
                spec.projection.insert(index, source);
            }
        }
        spec.windows = windows
            .into_iter()
            .map(|(template, start, end)| WindowSpec {
                template,
                start,
                end,
            })
            .collect();
        spec.via = via;
        spec.overlap = overlap.value();
        Ok(PyRecipeSpec { inner: spec })
    }

    /// The spec stating `recipe` under `key` — the inverse of `to_recipe`.
    #[staticmethod]
    fn of(key: &str, recipe: &PyCurveRecipe) -> PyResult<Self> {
        Ok(PyRecipeSpec {
            inner: RecipeSpec::of(key.parse().map_err(value_err)?, &recipe.inner),
        })
    }

    /// The recipe this spec states. A refused template raises `ValueError`
    /// naming the spec's key.
    fn to_recipe(&self) -> PyResult<PyCurveRecipe> {
        Ok(PyCurveRecipe {
            inner: self.inner.to_recipe().map_err(value_err)?,
        })
    }

    /// The collateral key.
    #[getter]
    fn key(&self) -> String {
        self.inner.key.to_string()
    }

    /// What binding a sheet does where the segments overlap: `"trim"`,
    /// `"refuse"` or `"allow"`.
    #[getter]
    fn overlap(&self) -> crate::products::PyOverlap {
        self.inner.overlap.into()
    }

    fn __repr__(&self) -> String {
        format!(
            "RecipeSpec({:?}, {:?}, discount={:?})",
            self.inner.key.to_string(),
            self.inner.currency,
            self.inner
                .discount
                .iter()
                .map(|(r, t)| (r.name(), t.as_str()))
                .collect::<Vec<_>>()
        )
    }
}

// --- The adapter -----------------------------------------------------------------

/// A Python object as a source: whichever of `fetch`, `recipes`, `calendars`
/// it has. Each call takes the GIL; an exception it raises becomes a
/// `SourceError` naming the object's type.
pub(crate) struct PySource {
    object: Py<PyAny>,
    name: String,
}

impl PySource {
    pub(crate) fn new(object: &Bound<'_, PyAny>) -> PyResult<Self> {
        let name = object.get_type().qualname()?.to_string();
        Ok(PySource {
            object: object.clone().unbind(),
            name,
        })
    }

    pub(crate) fn has(&self, py: Python<'_>, method: &str) -> bool {
        self.object
            .bind(py)
            .getattr(method)
            .is_ok_and(|m| m.is_callable())
    }

    fn failed(&self, py: Python<'_>, e: &PyErr) -> SourceError {
        RAISED.with(|r| *r.borrow_mut() = Some(e.clone_ref(py)));
        SourceError::Source {
            source: self.name.clone(),
            message: e.value(py).to_string(),
        }
    }

    fn malformed(&self, detail: impl Into<String>) -> SourceError {
        SourceError::Malformed {
            source: self.name.clone(),
            detail: detail.into(),
        }
    }

    /// Calls `method`; a coroutine back is closed and refused, since a port
    /// never drives an event loop.
    fn call<'py>(
        &self,
        py: Python<'py>,
        method: &str,
        args: impl pyo3::call::PyCallArgs<'py>,
    ) -> Result<Bound<'py, PyAny>, SourceError> {
        let out = self
            .object
            .bind(py)
            .call_method1(method, args)
            .map_err(|e| self.failed(py, &e))?;
        let is_coroutine = py
            .import("inspect")
            .and_then(|inspect| inspect.call_method1("isawaitable", (&out,)))
            .and_then(|b| b.extract::<bool>())
            .unwrap_or(false);
        if is_coroutine {
            let _ = out.call_method0("close");
            return Err(self.malformed(format!(
                "{method} returned an awaitable; an async source drives the book's \
                 halves itself: `ask = book.recipe_ask(as_of)`, \
                 `specs = await source.recipes(ask)`, \
                 `demand = book.market_data_demand(as_of, specs)`, \
                 `data = await source.fetch(demand, as_of)`, \
                 `book.install_market_data(demand, data)` (MarketContext.demand and \
                 with_market_data are the market-level split)"
            )));
        }
        Ok(out)
    }
}

/// A Python object as a market's data source: its `fetch`, and its `recipes`
/// and `securities` where it has those methods.
pub(crate) fn data_source(object: &Bound<'_, PyAny>) -> PyResult<helixrs::DataSource> {
    let py = object.py();
    let source = std::sync::Arc::new(PySource::new(object)?);
    if !source.has(py, "fetch") {
        return Err(pyo3::exceptions::PyTypeError::new_err(format!(
            "a data source needs a fetch(demand, as_of) method; {} has none",
            source.name
        )));
    }
    let serves_recipes = source.has(py, "recipes");
    let serves_securities = source.has(py, "securities");
    let fetch: std::sync::Arc<dyn MarketDataSource> = source.clone();
    let origin: std::sync::Arc<dyn std::any::Any + Send + Sync> = source.clone();
    let mut data = helixrs::DataSource::new(fetch).with_origin(origin);
    if serves_recipes {
        let recipes: std::sync::Arc<dyn helixrs::RecipeSource> = source.clone();
        data = data.with_recipes(recipes);
    }
    if serves_securities {
        let securities: std::sync::Arc<dyn helixrs::SecuritySource> = source;
        data = data.with_securities(securities);
    }
    Ok(data)
}

/// The Python object `source` was built from, where it was built from one.
pub(crate) fn source_object(py: Python<'_>, source: &helixrs::DataSource) -> Option<Py<PyAny>> {
    source
        .origin()
        .and_then(|origin| origin.downcast_ref::<PySource>())
        .map(|s| s.object.clone_ref(py))
}

/// Sets the process-wide default data source — any object with
/// `fetch(demand, as_of)`, and `recipes(ask)` where it serves recipes — or,
/// with `None`, clears it. A market copies the default when it is built
/// (`MarketContext(...)`); one built before this call keeps the source it had.
#[pyfunction]
#[pyo3(signature = (source))]
pub(crate) fn set_data_source(source: Option<&Bound<'_, PyAny>>) -> PyResult<()> {
    helixrs::set_data_source(source.map(data_source).transpose()?);
    Ok(())
}

/// The process-wide default data source — the object `set_data_source` was
/// given — or `None` where none is set. What a market built now would fetch
/// from; a market's own is `MarketContext.data_source()`.
#[pyfunction]
#[pyo3(name = "data_source")]
pub(crate) fn default_data_source(py: Python<'_>) -> Option<Py<PyAny>> {
    helixrs::data_source().and_then(|source| source_object(py, &source))
}

impl PySource {
    /// The object's answer to `demand` through `method`: `fetch`, or
    /// `refresh` where the object has one.
    fn market_data(
        &self,
        py: Python<'_>,
        method: &str,
        demand: &Demand,
        as_of: Date,
    ) -> Result<MarketData, SourceError> {
        let d = PyDemand {
            inner: demand.clone(),
        };
        let out = self.call(py, method, (d, as_of))?;
        out.extract::<PyRef<'_, PyMarketData>>()
            .map(|m| m.inner.clone())
            // not-a-core-error: the source returned the wrong Python type.
            .map_err(|_| self.malformed(format!("{method} must return a helixio.MarketData")))
    }

    /// The object's answer to `ask` through `method`: `securities`, or
    /// `refresh_securities` where the object has one.
    fn security_answer(
        &self,
        py: Python<'_>,
        method: &str,
        ask: &helixrs::SecurityAsk,
    ) -> Result<helixrs::SecurityAnswer, SourceError> {
        let a = crate::securities::PySecurityAsk { inner: ask.clone() };
        let out = self.call(py, method, (a,))?;
        // not-a-core-error: the source returned the wrong Python type.
        crate::securities::answered(&out).ok_or_else(|| {
            self.malformed(format!(
                "{method} must return a mapping of each asked identifier to a \
                 helixio.bonds.BondSpec, or a helixio.SecurityAnswer"
            ))
        })
    }
}

impl MarketDataSource for PySource {
    fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        Python::attach(|py| self.market_data(py, "fetch", demand, as_of))
    }

    /// The object's own `refresh(demand, as_of)` where it has one; its
    /// `fetch` otherwise.
    fn refresh(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        Python::attach(|py| {
            let method = if self.has(py, "refresh") {
                "refresh"
            } else {
                "fetch"
            };
            self.market_data(py, method, demand, as_of)
        })
    }
}

impl RecipeSource for PySource {
    fn recipes(&self, ask: &RecipeAsk) -> Result<Vec<RecipeSpec>, SourceError> {
        Python::attach(|py| {
            let a = PyRecipeAsk { inner: ask.clone() };
            let out = self.call(py, "recipes", (a,))?;
            out.extract::<Vec<PyRef<'_, PyRecipeSpec>>>()
                .map(|v| v.iter().map(|s| s.inner.clone()).collect())
                // not-a-core-error: the source returned the wrong Python type.
                .map_err(|_| {
                    self.malformed("recipes must return a list of helixio.curves.RecipeSpec")
                })
        })
    }
}

impl helixrs::SecuritySource for PySource {
    fn securities(
        &self,
        ask: &helixrs::SecurityAsk,
    ) -> Result<helixrs::SecurityAnswer, SourceError> {
        Python::attach(|py| self.security_answer(py, "securities", ask))
    }

    /// The object's own `refresh_securities(ask)` where it has one; its
    /// `securities` otherwise.
    fn refresh_securities(
        &self,
        ask: &helixrs::SecurityAsk,
    ) -> Result<helixrs::SecurityAnswer, SourceError> {
        Python::attach(|py| {
            let method = if self.has(py, "refresh_securities") {
                "refresh_securities"
            } else {
                "securities"
            };
            self.security_answer(py, method, ask)
        })
    }
}

impl helixrs::CalendarSource for PySource {
    fn calendars(&self) -> Result<Vec<CalendarSpec>, SourceError> {
        Python::attach(|py| {
            let out = self.call(py, "calendars", ())?;
            out.extract::<Vec<PyRef<'_, PyCalendarSpec>>>()
                .map(|v| v.iter().map(|s| s.inner.clone()).collect())
                // not-a-core-error: the source returned the wrong Python type.
                .map_err(|_| {
                    self.malformed("calendars must return a list of helixio.dates.CalendarSpec")
                })
        })
    }
}

// --- Errors ----------------------------------------------------------------------

thread_local! {
    /// The exception a Python source last raised on this thread. The core's
    /// `SourceError` cannot hold it, and the source runs on the thread that
    /// maps the error back once the core returns.
    static RAISED: std::cell::RefCell<Option<PyErr>> = const { std::cell::RefCell::new(None) };
}

/// A source's failure as `SourceError`, the source's own exception as its
/// `__cause__` — or that exception itself where it is no `Exception` (a
/// `KeyboardInterrupt`, a `SystemExit`), so a retry on `SourceError` never
/// swallows an interrupt.
pub(crate) fn source_err(e: &SourceError) -> PyErr {
    let raised = RAISED.with(|r| r.borrow_mut().take());
    Python::attach(|py| {
        // Only the exception this failure carries the message of: a stale one
        // from an earlier call is never attached.
        let cause = raised.filter(|c| {
            matches!(e, SourceError::Source { message, .. } if *message == c.value(py).to_string())
        });
        if let Some(cause) = &cause
            && !cause.is_instance_of::<pyo3::exceptions::PyException>(py)
        {
            return cause.clone_ref(py);
        }
        let mapped = PySourceError::new_err(e.to_string());
        mapped.set_cause(py, cause);
        mapped
    })
}

/// A snapshot's refusal: gaps, a stamp from the future and malformed data as
/// `SnapshotError` carrying a `gaps` table (`family`, `key`) — the family
/// `strip`, `fixing`, `fx`, `unresolved`, `equity_spot`, `future_price`,
/// `bond_quote`, `credit` or, from a keyed fetch's security ask, `security`;
/// a source's failure as `SourceError`; a curve that did not solve — a credit
/// curve among them — or a pricing failure, in its own layer; a key no source
/// serves as `ValueError`.
pub(crate) fn snapshot_err(py: Python<'_>, e: SnapshotError) -> PyErr {
    let gaps: Vec<(&'static str, String)> = match &e {
        SnapshotError::Gaps(gaps) => gaps
            .iter()
            .map(|g| match g {
                Gap::Strip(k) => ("strip", k.to_string()),
                Gap::Fixing { series, date } => ("fixing", format!("{series} {date}")),
                Gap::Fx(pair) => ("fx", pair.clone()),
                Gap::Unresolved(u) => ("unresolved", u.curve.to_string()),
                Gap::EquitySpot(name) => ("equity_spot", name.clone()),
                Gap::FuturePrice(contract) => ("future_price", contract.to_string()),
                Gap::BondQuote(id) => ("bond_quote", id.clone()),
                Gap::Credit(credit) => ("credit", credit.to_string()),
                Gap::FxVol(pair) => ("fx_vol", pair.clone()),
                _ => ("other", g.to_string()),
            })
            .collect(),
        SnapshotError::Source(source) => return source_err(source),
        SnapshotError::Calibration { error, .. } | SnapshotError::Credit { error, .. } => {
            // The layer's class, the key in the message, the solve's own
            // refusal — a `ConvergenceError` among them — as its cause.
            let raised = crate::CalibrationError::new_err(e.to_string());
            raised.set_cause(py, Some(err((**error).clone())));
            return raised;
        }
        SnapshotError::Pricing(p) => return err(p.clone()),
        SnapshotError::Key(key) => return value_err(key),
        SnapshotError::Securities(fill) => return crate::securities::fill_err(py, fill),
        _ => Vec::new(),
    };
    let raised = PySnapshotError::new_err(e.to_string());
    let table = PyRecords::new(Records::new(vec![
        (
            "family",
            Column::Text(gaps.iter().map(|(f, _)| (*f).to_owned()).collect()),
        ),
        (
            "key",
            Column::Text(gaps.into_iter().map(|(_, k)| k).collect()),
        ),
    ]));
    let _ = raised.value(py).setattr("gaps", table);
    raised
}

// --- Calendars -------------------------------------------------------------------

/// Binds every calendar `source` states, process-wide: a list of
/// `CalendarSpec`, or any object with a `calendars()` method returning one.
///
/// An ingested calendar **overrides** — a code already ingested is replaced,
/// a shipped centre of the same code is shadowed — and every lookup
/// afterwards, including a template's when a trade is drafted, answers with
/// it. No calendar anyone holds changes: a trade drafted before the ingest
/// keeps its dates. Ingest calendars before drafting the trades that should
/// roll on them.
#[pyfunction]
pub(crate) fn ingest_calendars(source: &Bound<'_, PyAny>) -> PyResult<()> {
    use helixrs::CalendarSource;
    let specs: Vec<CalendarSpec> =
        if let Ok(list) = source.extract::<Vec<PyRef<'_, PyCalendarSpec>>>() {
            list.iter().map(|s| s.inner.clone()).collect()
        } else {
            PySource::new(source)?
                .calendars()
                .map_err(|e| source_err(&e))?
        };
    helixrs::ingest_calendars(&specs).map_err(value_err)
}

/// The codes ingested this process, sorted — what a run records to say which
/// calendars it added or overrode.
#[pyfunction]
pub(crate) fn ingested_calendars() -> Vec<String> {
    helixrs::ingested_calendars()
}

/// Every calendar helixio ships, sorted by code: records with the columns
/// ``code``, ``name`` and ``weekend``, the weekend as weekday names joined
/// by a comma. Calendars ingested in the process are not in it.
#[pyfunction]
pub(crate) fn registered_calendars() -> PyRecords {
    const DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let rows = helixrs::registered_calendars();
    let text =
        |f: fn(&helixrs::RegisteredCalendar) -> String| Column::Text(rows.iter().map(f).collect());
    PyRecords::new(Records::new(vec![
        ("code", text(|r| r.code.to_string())),
        ("name", text(|r| r.name.to_string())),
        (
            "weekend",
            text(|r| {
                DAYS.iter()
                    .zip(r.weekend)
                    .filter(|(_, off)| *off)
                    .map(|(day, _)| *day)
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
        ),
    ]))
}
