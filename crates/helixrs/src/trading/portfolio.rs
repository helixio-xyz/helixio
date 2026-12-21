//! Several books read as one: a [`Portfolio`] holds books on one shared market
//! and one reporting currency, slices and groups them by the metadata each
//! book carries, and consolidates them into a single [`Book`].
//!
//! A portfolio adds no pricing path. Every figure comes from a book verb, or
//! from the pure P&L attribution run over markets fetched once for the whole
//! portfolio, so that every group is read on the same pair of markets.

use jiff::civil::Date;

use super::{Book, BookMeta, BookPnlError, Dimension, Request, Row, in_one_pass, report_records};
use crate::analytics::pnl::{self, ExplainReport};
use crate::market::frame::{Column, Records, Scales};
use crate::market::risk::{RiskAxis, RiskError};
use crate::market::source::SnapshotError;
use crate::market::store::MarketContext;
use crate::statics::money::Currency;

/// Books held together on one market and in one reporting currency.
///
/// The portfolio owns both. A market, a reporting currency or scales a member
/// book carries itself are not read: a member is its trades and its metadata.
/// Every book the portfolio hands back, for a group or for the whole, is on
/// the portfolio's market, in its reporting currency and at the default
/// scales.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Portfolio {
    /// The member books, in the order given, each with its own market dropped.
    books: Vec<Book>,
    /// The currency every figure is reported in. `None` is the trades' own
    /// single currency, as for a book.
    reporting: Option<Currency>,
    /// The market every figure is read on. Not part of equality, as a
    /// book's is not.
    market: Option<MarketContext>,
}

/// The member books and the reporting currency; the market a portfolio
/// carries is not what the portfolio is.
impl PartialEq for Portfolio {
    fn eq(&self, other: &Self) -> bool {
        self.books == other.books && self.reporting == other.reporting
    }
}

/// A portfolio's P&L explain: the whole's, and each group's legs.
#[derive(Clone, Debug)]
pub struct PortfolioExplain {
    total: ExplainReport,
    legs: Records,
}

impl PortfolioExplain {
    /// The portfolio's own explain: its starting value, ending value, cash
    /// and legs, as [`Book::explain_pnl`] gives them for the consolidated
    /// book.
    #[must_use]
    pub fn total(&self) -> &ExplainReport {
        &self.total
    }

    /// The groups' legs as one table: a text column per grouping dimension,
    /// named for it, then `axis` and `value` as
    /// [`ExplainReport::records`] names them. Each group lists the legs the
    /// portfolio's explain lists, in that order, a leg the group does not
    /// have at zero. With no grouping the table is the portfolio's own legs,
    /// with no leading column.
    #[must_use]
    pub fn records(&self) -> &Records {
        &self.legs
    }
}

impl Portfolio {
    /// An empty portfolio.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A portfolio of `books`, in that order. Each book's own market is
    /// dropped; attach the portfolio's with
    /// [`attach_market`](Self::attach_market).
    #[must_use]
    pub fn of(books: Vec<Book>) -> Self {
        Self {
            books: books.into_iter().map(member).collect(),
            ..Self::default()
        }
    }

    /// The member books, in portfolio order. Each carries no market.
    #[must_use]
    pub fn books(&self) -> &[Book] {
        &self.books
    }

    /// How many books the portfolio holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.books.len()
    }

    /// Whether the portfolio holds no book.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.books.is_empty()
    }

    /// This portfolio reporting in `currency`: every figure it or a book it
    /// hands back gives is converted into it through the market's FX spots.
    /// Required where the trades are in more than one currency.
    #[must_use]
    pub fn reporting_in(mut self, currency: Currency) -> Self {
        self.reporting = Some(currency);
        self
    }

    /// The currency this portfolio reports in, where one was stated.
    #[must_use]
    pub fn reporting(&self) -> Option<Currency> {
        self.reporting
    }

    /// This portfolio carrying `market`: the one market every figure is read
    /// on. Attaching does no IO.
    #[must_use]
    pub fn attach_market(mut self, market: MarketContext) -> Self {
        self.market = Some(market);
        self
    }

    /// The market this portfolio carries, if any.
    #[must_use]
    pub fn market_context(&self) -> Option<&MarketContext> {
        self.market.as_ref()
    }

    /// Fetches what the whole portfolio needs at `as_of` from its market's
    /// data source and keeps it, as
    /// [`Book::fetch_market_data`] does for the consolidated book: one fetch,
    /// and none where the market already holds everything. On a refusal the
    /// portfolio's market is left as it was.
    ///
    /// # Errors
    /// [`SnapshotError`], as the book's fetch.
    pub fn fetch_market_data(&mut self, as_of: Date) -> Result<(), SnapshotError> {
        let mut whole = self.consolidated();
        whole.fetch_market_data(as_of)?;
        self.market = whole.market;
        Ok(())
    }

    /// Asks the market's data source again for every input the portfolio's
    /// market fetched at `as_of`, and keeps the result, as
    /// [`Book::refresh_market_data`] does for one book. On a refusal the
    /// portfolio's market is left as it was.
    ///
    /// # Errors
    /// [`SnapshotError`], as the book's refresh.
    pub fn refresh_market_data(&mut self, as_of: Date) -> Result<(), SnapshotError> {
        let mut whole = self.consolidated();
        whole.refresh_market_data(as_of)?;
        self.market = whole.market;
        Ok(())
    }

    /// The portfolio of those member books that hold every value stated, in
    /// their original order, on the same market and reporting currency.
    /// Empty text selects the books where that dimension is unset. Values are
    /// compared exactly. A selection no book meets is an empty portfolio.
    #[must_use]
    pub fn matching(&self, fields: &[(Dimension, &str)]) -> Portfolio {
        Portfolio {
            books: self
                .books
                .iter()
                .filter(|book| {
                    fields
                        .iter()
                        .all(|(dimension, value)| book.label(*dimension).unwrap_or("") == *value)
                })
                .cloned()
                .collect(),
            reporting: self.reporting,
            market: self.market.clone(),
        }
    }

    /// One book per distinct combination of `dimensions`' values, each with
    /// its key, in the order each combination first appears among the member
    /// books. A key holds one text per dimension, empty where a book leaves
    /// it unset. Each book holds its members' trades in portfolio order, is
    /// on the portfolio's market and reporting currency, and carries the
    /// metadata its members share. With no dimension there is one group, the
    /// [`consolidated`](Self::consolidated) book, under an empty key.
    #[must_use]
    pub fn by(&self, dimensions: &[Dimension]) -> Vec<(Vec<String>, Book)> {
        self.groups(dimensions)
            .into_iter()
            .map(|(key, members)| (key, self.merged(&members, self.market.clone())))
            .collect()
    }

    /// One book holding every member's trades, member by member in portfolio
    /// order, on the portfolio's market and reporting currency, with the
    /// metadata every member shares. Instruments are shared, not copied.
    #[must_use]
    pub fn consolidated(&self) -> Book {
        self.merged(&self.books.iter().collect::<Vec<_>>(), self.market.clone())
    }

    /// `measures` at `as_of` by group: the rows [`Book::report`] gives each
    /// group's book, under one leading text column per dimension, the groups
    /// in [`by`](Self::by)'s order. With no dimension the table is the
    /// consolidated book's report, with no leading column. Each group is one
    /// risk pass over its own trades. `as_of` unstated is the market's date.
    ///
    /// # Errors
    /// As [`Book::report`]: a bumped measure is refused before anything is
    /// valued, and a group that fails to value fails the report, the
    /// earliest in group order.
    ///
    /// # Panics
    /// If another recording is already open on this thread.
    pub fn report<R: Into<Request> + Copy>(
        &self,
        measures: &[R],
        as_of: impl Into<Option<Date>>,
        by: &[Dimension],
    ) -> Result<Records, RiskError> {
        let requests: Vec<Request> = measures.iter().map(|m| (*m).into()).collect();
        in_one_pass(&requests)?;
        let whole = self.consolidated();
        let market = whole.market_at(whole.date_or_market(as_of.into())?)?;
        let mut keys: Vec<Vec<String>> = vec![Vec::new(); by.len()];
        let mut rows: Vec<Row> = Vec::new();
        for (key, members) in self.groups(by) {
            let own = self.merged(&members, None).report_on(&market, measures)?;
            for (column, value) in keys.iter_mut().zip(key) {
                column.extend(std::iter::repeat_n(value, own.len()));
            }
            rows.extend(own);
        }
        Ok(under(by, keys, &report_records(&rows)))
    }

    /// The step-revaluation explain of the portfolio from `start` to
    /// `end`, and each group's legs, on the terms of
    /// [`Book::explain_pnl`].
    ///
    /// The consolidated book fetches, once for each date it needs, so both
    /// markets hold every input any group reads. The whole and every group
    /// are then attributed between those same markets with the same axis
    /// order, each group across days with its own cash. A group's legs
    /// therefore sum to the portfolio's, up to the order of summation.
    ///
    /// On success the portfolio keeps the ending market; on any failure it
    /// keeps the one it had.
    ///
    /// # Errors
    /// [`BookPnlError`].
    pub fn explain_pnl(
        &mut self,
        start: Date,
        end: Date,
        order: &[RiskAxis],
        by: &[Dimension],
    ) -> Result<PortfolioExplain, BookPnlError> {
        let mut whole = self.consolidated();
        let groups: Vec<(Vec<String>, Book)> = self
            .groups(by)
            .into_iter()
            .map(|(key, members)| (key, self.merged(&members, None)))
            .collect();
        let grouped = !by.is_empty();
        let (total, parts) = if start == end {
            whole.refetched(start, end, |book, before, after| {
                let total = pnl::explain_pnl(book, before, after, order)?;
                let mut parts = Vec::new();
                if grouped {
                    for (_, group) in &groups {
                        parts.push(pnl::explain_pnl(group, before, after, order)?);
                    }
                }
                Ok((total, parts))
            })?
        } else {
            whole.rolled_across_days(start, end, |book, before, rolled, after| {
                let total = book.explained_across_days(before, rolled, after, order)?;
                let mut parts = Vec::new();
                if grouped {
                    for (_, group) in &groups {
                        parts.push(group.explained_across_days(before, rolled, after, order)?);
                    }
                }
                Ok((total, parts))
            })?
        };
        self.market = whole.market;
        let legs = if grouped {
            group_legs(by, &total, groups.iter().map(|(key, _)| key).zip(&parts))
        } else {
            total.records()
        };
        Ok(PortfolioExplain { total, legs })
    }

    /// The member books of each distinct key of `dimensions`, in the order
    /// the keys first appear. With no dimension, every book under one empty
    /// key, so the whole is one group even where there is no book.
    fn groups(&self, dimensions: &[Dimension]) -> Vec<(Vec<String>, Vec<&Book>)> {
        if dimensions.is_empty() {
            return vec![(Vec::new(), self.books.iter().collect())];
        }
        let mut groups: Vec<(Vec<String>, Vec<&Book>)> = Vec::new();
        for book in &self.books {
            let key: Vec<String> = dimensions
                .iter()
                .map(|dimension| book.label(*dimension).unwrap_or("").to_owned())
                .collect();
            match groups.iter_mut().find(|(held, _)| *held == key) {
                Some((_, members)) => members.push(book),
                None => groups.push((key, vec![book])),
            }
        }
        groups
    }

    /// One book of `members`' trades in order, in the portfolio's reporting
    /// currency and at the default scales, carrying `market` and the
    /// metadata the members share.
    fn merged(&self, members: &[&Book], market: Option<MarketContext>) -> Book {
        Book {
            trades: members
                .iter()
                .flat_map(|book| book.trades.iter().cloned())
                .collect(),
            reporting: self.reporting,
            scales: Scales::default(),
            meta: BookMeta::common(members.iter().copied()),
            market,
            ..Book::default()
        }
    }
}

/// `book` as a portfolio holds it: its trades and metadata, with the market
/// it carried, its last fetch and any fetch in flight dropped.
fn member(book: Book) -> Book {
    Book {
        trades: book.trades,
        repo_valuation: book.repo_valuation,
        trs_funding_valuation: book.trs_funding_valuation,
        reporting: book.reporting,
        scales: book.scales,
        meta: book.meta,
        ..Book::default()
    }
}

/// `table` under one leading text column per dimension, named for it.
fn under(by: &[Dimension], keys: Vec<Vec<String>>, table: &Records) -> Records {
    let mut columns: Vec<(&'static str, Column)> = by
        .iter()
        .zip(keys)
        .map(|(dimension, values)| (dimension.code(), Column::Text(values)))
        .collect();
    columns.extend(table.iter().cloned());
    Records::new(columns)
}

/// Each group's legs under its key: the legs `total` lists, in that order,
/// with the group's value for each, then any leg only the group has.
fn group_legs<'g>(
    by: &[Dimension],
    total: &ExplainReport,
    groups: impl Iterator<Item = (&'g Vec<String>, &'g ExplainReport)>,
) -> Records {
    let mut keys: Vec<Vec<String>> = vec![Vec::new(); by.len()];
    let mut axes = Vec::new();
    let mut values = Vec::new();
    for (key, part) in groups {
        let listed = total
            .legs
            .iter()
            .map(|(leg, _)| {
                let own = part.legs.iter().find(|(held, _)| held == leg);
                (leg, own.map_or(0.0, |(_, value)| *value))
            })
            .chain(
                part.legs
                    .iter()
                    .filter(|(leg, _)| !total.legs.iter().any(|(held, _)| held == leg))
                    .map(|(leg, value)| (leg, *value)),
            );
        for (leg, value) in listed {
            for (column, text) in keys.iter_mut().zip(key) {
                column.push(text.clone());
            }
            axes.push(leg.to_string());
            values.push(value);
        }
    }
    under(
        by,
        keys,
        &Records::new(vec![
            ("axis", Column::Text(axes)),
            ("value", Column::Number(values)),
        ]),
    )
}
