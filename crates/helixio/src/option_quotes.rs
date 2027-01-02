//! Raw option quotes, and the chain and forward read from them.

use jiff::{SignedDuration, Timestamp};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use crate::exceptions::value_err;
use crate::listed_vol::PyOptionChain;
use crate::records::PyRecords;
use crate::vocab::Named;

crate::vocab::simple_vocabulary! {
    /// What makes one option quote count more than another in a fit: nothing
    /// (`Equal`), a tighter bid-ask `Spread`, or more `Volume`.
    PyQuoteWeighting, helixrs::QuoteWeighting, "QuoteWeighting", "helixio.vols",
    "a quote weighting";
    Equal,
    Spread,
    Volume,
}

/// A forward price read from calls and puts at the same strikes.
#[pyclass(name = "ImpliedForward", module = "helixio.vols", frozen)]
pub struct PyImpliedForward(helixrs::ImpliedForward);

#[pymethods]
impl PyImpliedForward {
    fn __repr__(&self) -> String {
        let f = &self.0;
        format!(
            "ImpliedForward(forward={}, low={}, high={}, strikes={})",
            f.forward, f.low, f.high, f.strikes
        )
    }

    /// The forward price.
    #[getter]
    fn forward(&self) -> f64 {
        self.0.forward
    }

    /// The least forward among the strikes read.
    #[getter]
    fn low(&self) -> f64 {
        self.0.low
    }

    /// The greatest forward among the strikes read.
    #[getter]
    fn high(&self) -> f64 {
        self.0.high
    }

    /// How many strikes were read.
    #[getter]
    fn strikes(&self) -> usize {
        self.0.strikes
    }
}

/// A chain ready for `calibrate_listed_vols`, from `prepare_option_chain`.
#[pyclass(name = "PreparedOptionChain", module = "helixio.vols", frozen)]
pub struct PyPreparedOptionChain(helixrs::PreparedOptionChain);

#[pymethods]
impl PyPreparedOptionChain {
    fn __repr__(&self) -> String {
        format!(
            "PreparedOptionChain({}, forward={}, {} quotes, {} rejected)",
            self.0.chain.expiry,
            self.0.chain.forward,
            self.0.chain.quotes.len(),
            self.0.rejected.len()
        )
    }

    /// The quotes kept, as premiums with weights.
    #[getter]
    fn chain(&self) -> PyOptionChain {
        PyOptionChain(self.0.chain.clone())
    }

    /// How the forward was inferred, or `None` where it was given.
    #[getter]
    fn implied_forward(&self) -> Option<PyImpliedForward> {
        self.0.implied_forward.map(PyImpliedForward)
    }

    /// One row per quote set aside, and the reason. `value` is the price read,
    /// or `nan` before there was one.
    fn rejected_records(&self) -> PyRecords {
        PyRecords::new(self.0.rejected_records())
    }
}

/// The forward price that calls and puts at the same strikes imply.
///
/// `strikes`, `calls` and `puts` are columns of one length, with premiums per
/// unit of the underlying, and `discount` is the factor to the payment. It reads
/// up to `max_strikes` strikes, those nearest the money, and answers their
/// median.
#[pyfunction]
#[pyo3(signature = (strikes, calls, puts, *, discount = 1.0, max_strikes = 7))]
pub(crate) fn implied_forward(
    strikes: Vec<f64>,
    calls: Vec<f64>,
    puts: Vec<f64>,
    discount: f64,
    max_strikes: usize,
) -> PyResult<PyImpliedForward> {
    for (name, length) in [("calls", calls.len()), ("puts", puts.len())] {
        same_length(name, length, strikes.len())?;
    }
    let pairs: Vec<_> = strikes
        .into_iter()
        .zip(calls)
        .zip(puts)
        .map(|((strike, call), put)| (strike, call, put))
        .collect();
    helixrs::implied_forward(&pairs, discount, max_strikes)
        .map(PyImpliedForward)
        .map_err(value_err)
}

fn same_length(name: &str, length: usize, strikes: usize) -> PyResult<()> {
    if length == strikes {
        Ok(())
    } else {
        Err(PyValueError::new_err(format!(
            "{name} has {length} values for {strikes} strikes"
        )))
    }
}

/// One expiry's chain for `calibrate_listed_vols`, from the quotes a venue
/// published at `time`.
///
/// The quotes are columns, one value per option, so the columns of a DataFrame
/// go in as they are. `strikes` and `kinds` (`call` or `put`) are required, with
/// `bids` and `asks`, or `lasts`, or all three, in premium per unit of the
/// underlying. A missing number is `None` or `nan`. `times` says when each price
/// was last updated. Every time needs a time zone.
///
/// The price is the middle of the bid and ask, and the last traded price where
/// the venue states neither or `prefer_last` is set. `max_age`,
/// `max_relative_spread` (a fraction of the mid) and `min_volume` set quotes
/// aside. Where the venue quotes calls and puts, those in the money are set aside
/// too. `weighting` says what makes a quote count more.
///
/// With no `forward`, calls and puts at the same strikes imply it, from the
/// `forward_strikes` strikes nearest the money. `discount` is the factor from
/// `time` to the payment. The early-exercise premium of an American option is not
/// removed.
#[pyfunction]
#[pyo3(signature = (expiry, time, *, strikes, kinds, bids = None, asks = None, lasts = None,
    volumes = None, times = None, forward = None, discount = 1.0,
    weighting = Named(helixrs::QuoteWeighting::Spread), prefer_last = false, max_age = None,
    max_relative_spread = None, min_volume = None, forward_strikes = 7))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_option_chain(
    expiry: Timestamp,
    time: Timestamp,
    strikes: Vec<f64>,
    kinds: Vec<Named<helixrs::OptionKind>>,
    bids: Option<Vec<Option<f64>>>,
    asks: Option<Vec<Option<f64>>>,
    lasts: Option<Vec<Option<f64>>>,
    volumes: Option<Vec<Option<f64>>>,
    times: Option<Vec<Option<Timestamp>>>,
    forward: Option<f64>,
    discount: f64,
    weighting: Named<helixrs::QuoteWeighting>,
    prefer_last: bool,
    max_age: Option<SignedDuration>,
    max_relative_spread: Option<f64>,
    min_volume: Option<f64>,
    forward_strikes: usize,
) -> PyResult<PyPreparedOptionChain> {
    same_length("kinds", kinds.len(), strikes.len())?;
    for (name, column) in [
        ("bids", &bids),
        ("asks", &asks),
        ("lasts", &lasts),
        ("volumes", &volumes),
    ] {
        if let Some(column) = column {
            same_length(name, column.len(), strikes.len())?;
        }
    }
    if let Some(times) = &times {
        same_length("times", times.len(), strikes.len())?;
    }
    let number = |column: &Option<Vec<Option<f64>>>, i: usize| column.as_ref().and_then(|c| c[i]);
    let quotes: Vec<_> = strikes
        .iter()
        .zip(&kinds)
        .enumerate()
        .map(|(i, (&strike, kind))| helixrs::MarketOptionQuote {
            strike,
            kind: kind.value(),
            bid: number(&bids, i),
            ask: number(&asks, i),
            last: number(&lasts, i),
            volume: number(&volumes, i),
            time: times.as_ref().and_then(|t| t[i]),
        })
        .collect();
    let rules = helixrs::QuoteRules {
        prefer_last,
        weighting: weighting.value(),
        max_age,
        max_relative_spread,
        min_volume,
        forward_strikes,
    };
    helixrs::prepare_option_chain(expiry, time, forward, discount, &quotes, &rules)
        .map(PyPreparedOptionChain)
        .map_err(value_err)
}
