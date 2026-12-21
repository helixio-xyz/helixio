//! Slice a portfolio by desk: books with metadata, risk and P&L by group — the
//! Rust twin of `examples/python/workflows/slice_a_portfolio_by_desk.py`, step
//! for step on the same verbs.
//!
//! What it is: a rates business runs several books. Each belongs to a desk, is
//! traded from a location and is accounted for in some way, and the risk
//! manager wants the same numbers cut each of those ways, and once more for the
//! whole. A book carries that description as six optional text fields; a
//! portfolio holds the books on one shared market, slices and groups them by
//! those fields, and consolidates them into one book.
//!
//! Convention: USD SOFR OIS swaps, each on the template's conventions. DV01 is
//! the P&L for the curve's zero rates moving up 1bp, so a receiver of fixed has
//! a negative DV01. The fields are free text: `desk`, `trading_location` and
//! `accounting_treatment` here hold whatever the business calls them, and none
//! changes a number. `accounting_treatment` is a label to slice by; the library
//! computes no P&L differently for it.
//!
//! What it shows:
//!   1. three books, each described by its name, desk, location and treatment;
//!   2. a portfolio of the three on one market, fetched once for all of them;
//!   3. DV01 by desk and by trading location, each summing to the same total;
//!   4. a slice of the portfolio, and a group handed back as an ordinary book;
//!   5. the consolidated book: one netted risk pass over every trade;
//!   6. the next close, and the P&L between the two explained by desk, the
//!      desks' legs summing to the portfolio's.
//!
//! Market: `USD_SOFR_LADDER` (made-up closes for every segment the USD recipe
//! builds from) and `USD_SOFR_PRINTS` (synthetic) from the
//! shared market in `src/lib.rs`, served by a data source held in memory. The
//! 3 November close, 1.5bp higher, and the trade terms below are made up for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example workflows-slice_a_portfolio_by_desk

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use helixio_examples::{MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS};
use helixrs::trading::presets::{DV01, NPV, PAR_LADDER};
use helixrs::{
    AnyInstrument, Book, Currency, DataSource, Demand, Dimension, Locator, MarketContext,
    MarketData, MarketDataSource, Portfolio, Records, Side, SourceError, StripQuotes, Termination,
    default_order, report_records, template,
};

const NEXT_DAY: Date = date(2026, 11, 3);
/// The next close, 1.5bp higher: made up for illustration.
const MOVE: f64 = 0.00015;

/// A quote 1.5bp higher: a future is quoted as a price, so it falls.
fn next_close(template: &str, quote: f64) -> f64 {
    if template.ends_with("-FUT") {
        quote - 100.0 * MOVE
    } else {
        quote + MOVE
    }
}

/// One quote on a sheet: its template, its tenor or contract, and its level.
type Quote = (&'static str, &'static str, f64);

/// The desk's closes held in memory, one sheet per date: a data source is
/// anything that answers a demand at a date.
struct Closes {
    sheets: Vec<(Date, Vec<Quote>)>,
    calls: AtomicUsize,
}

impl Closes {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl MarketDataSource for Closes {
    fn fetch(&self, demand: &Demand, as_of: Date) -> std::result::Result<MarketData, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let unreadable = |message: String| SourceError::Source {
            source: "closes".to_owned(),
            message,
        };
        let (_, sheet) = self
            .sheets
            .iter()
            .find(|(day, _)| *day == as_of)
            .ok_or_else(|| unreadable(format!("no close for {as_of}")))?;
        let mut strips = Vec::new();
        for asked in &demand.strips {
            let entries = sheet
                .iter()
                .filter(|(t, _, _)| *t == asked.template)
                .map(|(_, locator, q)| {
                    Ok((
                        Locator::parse(locator).map_err(|e| unreadable(e.to_string()))?,
                        *q,
                    ))
                })
                .collect::<std::result::Result<Vec<_>, SourceError>>()?;
            if !entries.is_empty() {
                strips.push(StripQuotes {
                    template: asked.template.clone(),
                    observed: as_of,
                    entries,
                    convexity: Vec::new(),
                });
            }
        }
        let fixings = USD_SOFR_PRINTS
            .iter()
            .map(|(series, day, rate)| ((*series).to_owned(), *day, *rate))
            .collect();
        Ok(MarketData {
            strips,
            fixings,
            ..MarketData::default()
        })
    }
}

fn closes() -> Arc<Closes> {
    Arc::new(Closes {
        sheets: vec![
            (MARKET_DATE, USD_SOFR_LADDER.to_vec()),
            (
                NEXT_DAY,
                USD_SOFR_LADDER
                    .iter()
                    .map(|(t, k, q)| (*t, *k, next_close(t, *q)))
                    .collect(),
            ),
        ],
        calls: AtomicUsize::new(0),
    })
}

/// The text of `column`, row by row.
fn text<'r>(table: &'r Records, column: &str) -> &'r [String] {
    table[column].text().expect("a text column")
}

/// `value` where `column` reads `key`.
fn value_where(table: &Records, column: &str, key: &str) -> f64 {
    let at = text(table, column)
        .iter()
        .position(|cell| cell == key)
        .expect("a row under the key");
    table["value"].numbers().expect("numbers")[at]
}

/// The rows of `table` whose `column` reads `key`.
fn only(table: &Records, column: &str, key: &str) -> Records {
    let cells = text(table, column);
    table.rows_where(|row| cells[row] == key)
}

fn total(table: &Records) -> f64 {
    table["value"].numbers().expect("numbers").iter().sum()
}

// --- 1. Three described books ---------------------------------------------------
// A book says what it is as it is built: a name, and any of portfolio, desk,
// business, trading location and accounting treatment. Each is free text, read
// back with `label`, and unset unless stated. Nothing here needs a market.
fn swap(tenor: &str, notional: f64, rate: f64, side: Side) -> Result<AnyInstrument> {
    Ok(template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity(tenor.parse::<Termination>()?)?
        .with_notional(notional)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()?)
}

fn described(name: &str, desk: &str, location: &str, treatment: &str, book: Book) -> Book {
    book.labelled(Dimension::Name, name)
        .labelled(Dimension::Desk, desk)
        .labelled(Dimension::TradingLocation, location)
        .labelled(Dimension::AccountingTreatment, treatment)
}

fn three_books() -> Result<Vec<Book>> {
    let books = vec![
        described(
            "NY-SWAPS",
            "RATES",
            "NYC",
            "FVTPL",
            Book::new()
                .add("NY-5Y-RCV", swap("5Y", 30e6, 0.0371, Side::Receiver)?, 1.0)
                .add("NY-10Y-PAY", swap("10Y", 15e6, 0.0390, Side::Payer)?, 1.0),
        ),
        described(
            "LDN-SWAPS",
            "RATES",
            "LDN",
            "FVTPL",
            Book::new()
                .add("LDN-2Y-RCV", swap("2Y", 50e6, 0.0370, Side::Receiver)?, 1.0)
                .add("LDN-30Y-PAY", swap("30Y", 5e6, 0.0400, Side::Payer)?, 1.0),
        ),
        described(
            "TSY-HEDGES",
            "TREASURY",
            "LDN",
            "HEDGE",
            Book::new().add(
                "HEDGE-10Y-PAY",
                swap("10Y", 20e6, 0.0395, Side::Payer)?,
                1.0,
            ),
        ),
    ];
    for book in &books {
        println!(
            "  {:<11} desk {:<9} in {}, {} trades",
            book.label(Dimension::Name).unwrap_or(""),
            book.label(Dimension::Desk).unwrap_or(""),
            book.label(Dimension::TradingLocation).unwrap_or(""),
            book.len()
        );
    }
    assert!(
        books[0].label(Dimension::Business).is_none(),
        "a field never stated is unset"
    );
    Ok(books)
}

// --- 2. One portfolio on one market ---------------------------------------------
// The portfolio owns the market and the reporting currency; a market a book
// carries itself is not read. One fetch brings what all the books need for
// the market's date.
fn one_portfolio(books: Vec<Book>, source: &Arc<Closes>) -> Result<Portfolio> {
    let market =
        MarketContext::new(MARKET_DATE).with_data_source(Some(DataSource::new(source.clone())));
    let mut portfolio = Portfolio::of(books)
        .reporting_in(Currency::USD)
        .attach_market(market);
    portfolio.fetch_market_data(MARKET_DATE)?;
    println!(
        "{} books fetched in {} call",
        portfolio.len(),
        source.calls()
    );
    assert!(source.calls() == 1 && portfolio.len() == 3);
    Ok(portfolio)
}

// --- 3. Risk by desk and by trading location ------------------------------------
// One call per cut. Each group is a risk pass over its own trades, under a
// leading column named for the field. DV01 is first order, so however the
// books are cut the groups sum to the consolidated figure.
fn risk_by_group(portfolio: &Portfolio) -> Result<f64> {
    let close = MARKET_DATE;
    let by_desk = portfolio.report(&[NPV, DV01], close, &[Dimension::Desk])?;
    let by_location = portfolio.report(&[DV01], close, &[Dimension::TradingLocation])?;
    let whole = total(&portfolio.report(&[DV01], close, &[])?);
    let desks = only(&by_desk, "measure", "DV01");
    // Every row of each cut, as Python prints the two tables.
    for (table, column) in [(&by_desk, "desk"), (&by_location, "trading_location")] {
        let rows = text(table, column)
            .iter()
            .zip(text(table, "measure"))
            .zip(table["value"].numbers().expect("numbers"));
        for ((key, measure), value) in rows {
            println!("  {measure:<4} {column} {key:<9} {value:>12.2}");
        }
    }
    assert_eq!(text(&desks, "desk"), ["RATES", "TREASURY"]);
    assert_eq!(text(&by_location, "trading_location"), ["NYC", "LDN"]);
    assert!((total(&desks) - whole).abs() < 1e-6 && (total(&by_location) - whole).abs() < 1e-6);
    Ok(whole)
}

// --- 4. A slice, and a group as a book ------------------------------------------
// `matching` keeps the books that hold every value given, as a portfolio.
// `by` hands back one ordinary book per group, on the portfolio's market, so
// every book verb applies to it: here the par ladder of the London books.
fn a_slice_and_a_group(portfolio: &Portfolio) -> Result<()> {
    let london = portfolio.matching(&[(Dimension::TradingLocation, "LDN")]);
    let names: Vec<&str> = london
        .books()
        .iter()
        .filter_map(|book| book.label(Dimension::Name))
        .collect();
    println!("London books: {names:?}");
    assert_eq!(names, ["LDN-SWAPS", "TSY-HEDGES"]);
    let groups = portfolio.by(&[Dimension::Desk, Dimension::TradingLocation]);
    let keys: Vec<&[String]> = groups.iter().map(|(key, _)| key.as_slice()).collect();
    println!("groups: {keys:?}");
    assert_eq!(
        keys,
        [["RATES", "NYC"], ["RATES", "LDN"], ["TREASURY", "LDN"]]
    );
    let rates_london = &groups[1].1;
    let ladder = report_records(&rates_london.report(&[PAR_LADDER], MARKET_DATE)?);
    let (two, thirty) = (
        value_where(&ladder, "label", "2Y"),
        value_where(&ladder, "label", "30Y"),
    );
    println!("RATES in LDN, par ladder: 2Y {two:.2}, 30Y {thirty:.2}");
    assert!(two < 0.0 && 0.0 < thirty, "it receives 2Y and pays 30Y");
    assert_eq!(rates_london.label(Dimension::Desk), Some("RATES"));
    assert_eq!(rates_london.label(Dimension::Name), Some("LDN-SWAPS"));
    Ok(())
}

// --- 5. The consolidated book ---------------------------------------------------
// Every trade in one book, in portfolio order, sharing the instruments rather
// than copying them. Its risk is one pass over all of them, netted across
// books, and is what the ungrouped report returns. It carries only the fields
// every book shares: here none.
fn the_consolidated_book(portfolio: &Portfolio, whole: f64) -> Result<()> {
    let close = MARKET_DATE;
    let consolidated = portfolio.consolidated();
    println!(
        "consolidated: {} trades, value {:.2}, DV01 {whole:.2}",
        consolidated.len(),
        consolidated.npv(close)?
    );
    assert_eq!(consolidated.len(), 5);
    assert_eq!(consolidated.report(&[DV01], close)?[0].value, whole);
    assert!(consolidated.label(Dimension::Desk).is_none());
    assert!(consolidated.label(Dimension::AccountingTreatment).is_none());
    Ok(())
}

// --- 6. The next close, and P&L by desk -----------------------------------------
// The portfolio fetches the next close once for every book, then explains the
// whole and each desk between the same two markets. Each desk therefore lists
// the same legs, and each leg summed over the desks is the portfolio's. The
// quotes rose 1.5bp, so the payers gained and the receivers lost.
fn pnl_by_desk(portfolio: &mut Portfolio, source: &Arc<Closes>) -> Result<()> {
    let explained =
        portfolio.explain_pnl(MARKET_DATE, NEXT_DAY, &default_order(), &[Dimension::Desk])?;
    let whole = explained.total();
    let legs = explained.records();
    let portfolio_legs = whole.records();
    for axis in ["carry", "rate"] {
        let by_axis = only(legs, "axis", axis);
        for desk in text(&by_axis, "desk") {
            println!(
                "  {axis:<5} {desk:<9} {:>12.2}",
                value_where(&by_axis, "desk", desk)
            );
        }
        assert!((total(&by_axis) - value_where(&portfolio_legs, "axis", axis)).abs() < 1e-6);
    }
    println!(
        "portfolio P&L {:.2}, explained {:.2}, in {} calls",
        whole.actual(),
        whole.explained(),
        source.calls()
    );
    assert_eq!(
        source.calls(),
        2,
        "the next close is one fetch, whatever the grouping"
    );
    assert!((whole.explained() - whole.actual()).abs() < 1e-6);
    let rate = only(legs, "axis", "rate");
    assert!(
        value_where(&rate, "desk", "TREASURY") > 0.0,
        "the hedge pays fixed"
    );
    Ok(())
}

fn main() -> Result<()> {
    let source = closes();
    let mut portfolio = one_portfolio(three_books()?, &source)?;
    let whole = risk_by_group(&portfolio)?;
    a_slice_and_a_group(&portfolio)?;
    the_consolidated_book(&portfolio, whole)?;
    pnl_by_desk(&mut portfolio, &source)
}
