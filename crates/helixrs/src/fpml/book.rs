//! A [`Book`] built from FpML documents.
//!
//! Every trade of every document is read; each component of a read trade is
//! booked under the trade's identifier, or under `label#position` where the
//! trade states none. A trade the reader refuses, a document that cannot be
//! read at all, and a trade whose identifier the book already holds are each
//! reported, not booked, so one bad trade costs the book nothing else.

use std::collections::HashMap;
use std::fmt;

use super::{FpmlError, ReadOptions, read_all};
use crate::statics::money::Currency;
use crate::trading::{Book, Trade};

/// A trade, or a document, that was not booked, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    /// The label of the document it came from.
    pub source: String,
    /// Its one-based position in the document; `None` where the document
    /// itself could not be read.
    pub position: Option<usize>,
    /// Its identifier, where one was read.
    pub trade: Option<String>,
    /// Why it was not booked.
    pub error: FpmlError,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.source)?;
        if let Some(position) = self.position {
            write!(f, "#{position}")?;
        }
        if let Some(trade) = &self.trade {
            write!(f, " ({trade})")?;
        }
        write!(f, ": {}", self.error)
    }
}

impl std::error::Error for Refusal {
    /// Why the trade was refused.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// A book read from FpML, with what was not booked.
#[derive(Clone, Debug)]
pub struct FpmlBook {
    /// The trades that read.
    pub book: Book,
    /// The trades and documents that did not, in reading order.
    pub refusals: Vec<Refusal>,
}

impl Book {
    /// The book of every trade `documents` hold, each document a
    /// `(label, text)` pair, read under `options` and reporting in
    /// `reporting` where given; refusals are reported beside it.
    #[must_use]
    pub fn from_fpml(
        documents: &[(&str, &str)],
        options: &ReadOptions<'_>,
        reporting: Option<Currency>,
    ) -> FpmlBook {
        let mut trades: Vec<Trade> = Vec::new();
        let mut refusals = Vec::new();
        // Each booked component's identifier, and the document it came from.
        let mut booked: HashMap<String, String> = HashMap::new();
        for (label, text) in documents {
            let read = match read_all(text, options) {
                Ok(read) => read,
                Err(error) => {
                    refusals.push(Refusal {
                        source: (*label).to_string(),
                        position: None,
                        trade: None,
                        error,
                    });
                    continue;
                }
            };
            for (n, result) in read.into_iter().enumerate() {
                let position = n + 1;
                let trade = match result {
                    Ok(trade) => trade,
                    Err(error) => {
                        refusals.push(Refusal {
                            source: (*label).to_string(),
                            position: Some(position),
                            trade: None,
                            error,
                        });
                        continue;
                    }
                };
                let id = trade
                    .id
                    .clone()
                    .unwrap_or_else(|| format!("{label}#{position}"));
                let components = trade.trades_as(&id);
                if let Some(clash) = components.iter().find(|c| booked.contains_key(&c.id)) {
                    refusals.push(Refusal {
                        source: (*label).to_string(),
                        position: Some(position),
                        trade: Some(id.clone()),
                        error: FpmlError::Unsupported {
                            element: format!(
                                "trade {} already booked from {}",
                                clash.id, booked[&clash.id]
                            ),
                            stream: None,
                        },
                    });
                    continue;
                }
                for c in components {
                    booked.insert(c.id.clone(), (*label).to_string());
                    trades.push(c);
                }
            }
        }
        let mut book = Book::of(trades);
        if let Some(currency) = reporting {
            book = book.reporting_in(currency);
        }
        FpmlBook { book, refusals }
    }

    /// [`from_fpml`](Self::from_fpml), failing at the first refusal and
    /// booking nothing.
    ///
    /// # Errors
    /// The first [`Refusal`], in reading order.
    #[allow(clippy::result_large_err)]
    pub fn from_fpml_strict(
        documents: &[(&str, &str)],
        options: &ReadOptions<'_>,
        reporting: Option<Currency>,
    ) -> Result<Book, Refusal> {
        let read = Self::from_fpml(documents, options, reporting);
        match read.refusals.into_iter().next() {
            Some(first) => Err(first),
            None => Ok(read.book),
        }
    }
}
