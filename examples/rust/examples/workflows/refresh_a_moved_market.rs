//! Refresh a moved market: ask the source again for what was fetched, in seven
//! steps — the Rust twin of
//! `examples/python/workflows/refresh_a_moved_market.py`, step for step on the
//! same verbs.
//!
//! What it is: a market fetched from a data source is a copy of the source's
//! marks at the moment of the fetch. When the source's marks move, the market
//! does not: it has to be refreshed. A refresh asks the source again for
//! exactly what the market fetched at its date, in one call, and solves the
//! curves again from the new answer. A market can be refreshed directly, or
//! through the book or the portfolio that carries it.
//!
//! Convention: the source holds the USD SOFR ladder: a one-day deposit, a Fed
//! meeting date, three SOFR futures and five OIS swaps. Rates are decimals, so
//! one basis point is 0.0001. A future is quoted as 100 minus its rate, so a
//! rate one basis point higher is a price 0.01 lower. The book is a 5Y
//! receiver and a 3Y payer; the receiver is the larger, so the book loses when
//! rates rise.
//!
//! What it shows:
//!   1. a fetch copies the source's marks: four quote strips and six prints;
//!   2. the source moves and the market is refreshed: one more call, the same
//!      demand, and the same market as marking the moved sheet by hand;
//!   3. the market that was refreshed is itself unchanged;
//!   4. an input pinned after the fetch is not asked again and not replaced;
//!   5. a source that stops answering one strip: the refresh is refused and
//!      names the gap;
//!   6. a book refreshes the market it carries, and keeps it on a refusal;
//!   7. a portfolio refreshes one market for all its books, in one call.
//!
//! Limitations: the source here has no `refresh` of its own, so a refresh
//! reaches it through `fetch`, the default body of `MarketDataSource::refresh`.
//! Only the market's own date is refreshed.
//!
//! Market: `USD_SOFR_LADDER` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The moves of one and two basis points, the desk's own swap
//! marks in step 4 and the trade terms are made-up data for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example workflows-refresh_a_moved_market

use helixrs::Currency;
use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::{Arc, Mutex};

use helixio_examples::{MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS, fixings};
use helixrs::{
    AnyInstrument, Book, CollateralSpec, DataSource, Demand, Gap, Locator, MarketContext,
    MarketData, MarketDataSource, Portfolio, QuoteSheet, Side, SnapshotError, SourceError,
    StripQuotes, Termination, template,
};

/// Made-up data for illustration, not a market record: the move of the
/// source's marks, one basis point, and the amount by which the swap rates a
/// desk pins over the source's in step 4 stand above the ladder's, half a
/// basis point.
const MOVE: f64 = 0.0001;
const DESK_SWAPS_ABOVE: f64 = 0.00005;

type Rows = Vec<(&'static str, &'static str, f64)>;
type Trades = [(&'static str, AnyInstrument); 2];

/// The ladder with every rate `by` higher; a futures price falls by 100 times
/// that.
fn moved(by: f64) -> Rows {
    let quote = |t: &str, q: f64| {
        if t.ends_with("FUT") {
            q - 100.0 * by
        } else {
            q + by
        }
    };
    USD_SOFR_LADDER
        .iter()
        .map(|&(t, l, q)| (t, l, quote(t, q)))
        .collect()
}

/// What a `MovingSheet` holds now and what it was last asked.
#[derive(Default)]
struct Marks {
    by: f64,
    dropped: Option<&'static str>,
    calls: usize,
    asked: (usize, usize),
}

/// The desk's sheet held in memory, with marks that can move: it answers each
/// strip asked for that it still holds, and the SOFR prints. The market holds
/// its source behind an `Arc`, so the marks move behind a lock.
#[derive(Default)]
struct MovingSheet(Mutex<Marks>);

impl MovingSheet {
    fn set(&self, change: impl FnOnce(&mut Marks)) {
        change(&mut self.0.lock().expect("no panic holds the lock"));
    }
    fn calls(&self) -> usize {
        self.0.lock().expect("no panic holds the lock").calls
    }
    fn asked(&self) -> (usize, usize) {
        self.0.lock().expect("no panic holds the lock").asked
    }
    fn market(self: &Arc<Self>) -> MarketContext {
        let source: Arc<dyn MarketDataSource> = self.clone();
        MarketContext::new(MARKET_DATE).with_data_source(Some(DataSource::new(source)))
    }
}

impl MarketDataSource for MovingSheet {
    fn fetch(&self, demand: &Demand, as_of: Date) -> std::result::Result<MarketData, SourceError> {
        let unreadable = |message: String| SourceError::Source {
            source: "moving sheet".to_owned(),
            message,
        };
        let mut marks = self.0.lock().expect("no panic holds the lock");
        marks.calls += 1;
        marks.asked = (demand.strips.len(), demand.fixings.len());
        let sheet = moved(marks.by);
        let mut strips = Vec::new();
        for asked in &demand.strips {
            if marks.dropped == Some(asked.template.as_str()) {
                continue;
            }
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
            strips.push(StripQuotes {
                template: asked.template.clone(),
                observed: as_of,
                entries,
                convexity: Vec::new(),
            });
        }
        let fixings = USD_SOFR_PRINTS
            .iter()
            .map(|(series, day, value)| ((*series).to_owned(), *day, *value))
            .collect();
        Ok(MarketData {
            strips,
            fixings,
            ..MarketData::default()
        })
    }
}

fn usd() -> CollateralSpec {
    CollateralSpec::from(Currency::USD)
}

/// The market marked by hand from `sheet` and the prints: no source.
fn marked(sheet: Rows) -> Result<MarketContext> {
    Ok(MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(usd(), &QuoteSheet::from_rows(sheet)?)?)
}

fn value(trades: &Trades, market: &MarketContext) -> Result<f64> {
    let mut total = 0.0;
    for (_, trade) in trades {
        total += trade.npv(market)?;
    }
    Ok(total)
}

fn book_of(trades: &Trades) -> Book {
    trades.iter().fold(Book::new(), |book, (name, trade)| {
        book.add(*name, trade.clone(), 1.0)
    })
}

// --- 1. Fetch a market from a source -------------------------------------------
// The market works out what the book reads from outside (the quote strips the
// USD recipe names and the prints the receiver has accrued), asks the source
// once, and solves the curve from the answer. What it holds is a copy: the
// same market as one marked by hand from the same sheet.
fn fetch(trades: &Trades, desk: &Arc<MovingSheet>) -> Result<(MarketContext, f64)> {
    let market = desk.market().fetch(&book_of(trades))?;
    let before = value(trades, &market)?;
    let (strips, prints) = desk.asked();
    println!(
        "call {}: asked {strips} strips and {prints} prints; book {before:.2}",
        desk.calls()
    );
    assert_eq!((desk.calls(), desk.asked()), (1, (4, 6)));
    assert_eq!(
        before,
        value(trades, &marked(USD_SOFR_LADDER.to_vec())?)?,
        "a fetched market is the market its marks make"
    );
    Ok((market, before))
}

// --- 2. The source moves, the market is refreshed ---------------------------------
// Every rate on the source rises one basis point. The market still holds the
// old marks until it is refreshed. The refresh asks the same four strips and
// six prints again, in one call, and solves again: the result is the market
// the moved sheet makes, to the last bit. The book is a net receiver of the
// fixed rate, so it loses when rates rise.
fn refresh(
    trades: &Trades,
    desk: &Arc<MovingSheet>,
    market: &MarketContext,
    before: f64,
) -> Result<(MarketContext, f64)> {
    desk.set(|marks| marks.by = MOVE);
    let refreshed = market.refresh()?;
    let after = value(trades, &refreshed)?;
    let (strips, prints) = desk.asked();
    println!(
        "call {}: asked {strips} strips and {prints} prints; book {after:.2}",
        desk.calls()
    );
    println!("refresh moved the book by {:.2}", after - before);
    assert_eq!((desk.calls(), desk.asked()), (2, (4, 6)));
    assert_eq!(
        after,
        value(trades, &marked(moved(MOVE))?)?,
        "a refreshed market is the market the new marks make"
    );
    assert!(after < before && refreshed.dates() == [MARKET_DATE]);
    let report = &refreshed.last_fetch().rows;
    assert!(report.iter().all(|(_, _, status, _)| *status == "answered"));
    Ok((refreshed, after))
}

// --- 3. The market that was refreshed is unchanged -------------------------------
// A refresh hands back a new market. The one it was called on still holds the
// marks it fetched, so a desk can value on both and see what the move did.
fn receiver_unchanged(
    trades: &Trades,
    market: &MarketContext,
    refreshed: &MarketContext,
    before: f64,
) -> Result<()> {
    let still = value(trades, market)?;
    println!("the market refreshed still values the book at {still:.2}");
    assert!(still == before && market != refreshed);
    Ok(())
}

// --- 4. A pinned input is the desk's own -----------------------------------------
// After the fetch the desk marks the USD curve itself: the source's deposit,
// meeting and futures quotes, with its own swap rates. That curve is now the
// desk's, so a refresh neither asks the source for the USD strips nor replaces
// the curve, however far the source has moved. The prints are still as
// fetched and are asked again. Pin the prints as well and nothing fetched is
// left: the refresh calls no source and hands the market back as it is.
fn pinned_input(
    trades: &Trades,
    desk: &Arc<MovingSheet>,
    market: &MarketContext,
    before: f64,
) -> Result<()> {
    let desk_sheet: Rows = USD_SOFR_LADDER
        .iter()
        .map(|&(t, l, q)| {
            let above = if t == "USD-SOFR-OIS" {
                DESK_SWAPS_ABOVE
            } else {
                0.0
            };
            (t, l, q + above)
        })
        .collect();
    let pinned = market
        .clone()
        .with_recipe_quotes(usd(), &QuoteSheet::from_rows(desk_sheet)?)?;
    let kept = pinned.refresh()?;
    let (strips, prints) = desk.asked();
    println!(
        "call {}: asked {strips} strips and {prints} prints; book {:.2}",
        desk.calls(),
        value(trades, &kept)?
    );
    assert_eq!((desk.calls(), desk.asked()), (3, (0, 6)));
    assert!(value(trades, &kept)? == value(trades, &pinned)? && value(trades, &pinned)? != before);
    let all_pinned = pinned.with_fixings(fixings(&[USD_SOFR_PRINTS])?);
    assert!(all_pinned.refresh()? == all_pinned && desk.calls() == 3);
    println!(
        "with the prints pinned too, the source has still had {} calls",
        desk.calls()
    );
    Ok(())
}

// --- 5. The source stops answering one strip ---------------------------------------
// A refresh needs the whole answer. Here the source no longer holds the swap
// strip: the refresh is refused with an error that lists every input left
// unanswered, and no market is handed back. The market it was called on is
// the one to keep using.
fn refused(
    trades: &Trades,
    desk: &Arc<MovingSheet>,
    market: &MarketContext,
    before: f64,
) -> Result<()> {
    desk.set(|marks| marks.dropped = Some("USD-SOFR-OIS"));
    let refused = market
        .refresh()
        .expect_err("a strip the source no longer answers must be refused");
    println!("refused: {refused}");
    let SnapshotError::Gaps(gaps) = &refused else {
        return Err(refused.into());
    };
    assert!(matches!(gaps.as_slice(), [Gap::Strip(key)] if key.to_string() == "USD USD-SOFR-OIS"));
    assert_eq!(value(trades, market)?, before);
    desk.set(|marks| marks.dropped = None);
    Ok(())
}

// --- 6. A book refreshes the market it carries --------------------------------------
// A book is handed its market once and values by date. Attaching a market
// with a source fetches what the book needs; `refresh_market_data` then asks
// the source again and the book keeps the refreshed market, so its value
// moves to the value on the new marks. On a refusal the book keeps the market
// it had.
fn book_refresh(trades: &Trades, before: f64, after: f64) -> Result<()> {
    let close = MARKET_DATE;
    let book_desk = Arc::new(MovingSheet::default());
    // Attaching does no IO in Rust: the fetch Python's attach makes is explicit.
    let mut book = book_of(trades).attach_market(book_desk.market());
    book.fetch_market_data(close)?;
    let fetched = book.npv(close)?;
    book_desk.set(|marks| marks.by = MOVE);
    let stale = book.npv(close)?;
    book.refresh_market_data(close)?;
    let fresh = book.npv(close)?;
    let rows = &book.last_fetch().rows;
    let answered = rows.iter().filter(|(_, _, s, _)| *s == "answered").count();
    println!(
        "book: fetched {fetched:.2}, refreshed {fresh:.2}; {answered} inputs answered in {} calls",
        book_desk.calls()
    );
    assert_eq!(stale, fetched, "the source moving does not move the book");
    assert!((fetched - before).abs() < 1e-6 && (fresh - after).abs() < 1e-6);
    assert_eq!(book_desk.calls(), 2);
    book_desk.set(|marks| marks.dropped = Some("USD-SOFR-3M-FUT"));
    let refused = book
        .refresh_market_data(close)
        .expect_err("a strip the source no longer answers must be refused");
    println!("book refresh refused: {refused}");
    assert_eq!(book.npv(close)?, fresh);
    Ok(())
}

// --- 7. A portfolio refreshes one market for all its books ----------------------------
// A portfolio holds several books on one market. Its fetch is one call for
// everything its books read, and so is its refresh. Here the source moves two
// basis points: twice the move, so about twice the loss.
fn portfolio_refresh(trades: &Trades, before: f64, after: f64) -> Result<()> {
    let close = MARKET_DATE;
    let fund_desk = Arc::new(MovingSheet::default());
    let books = trades
        .iter()
        .map(|(name, trade)| Book::new().add(*name, trade.clone(), 1.0))
        .collect();
    let mut fund = Portfolio::of(books).attach_market(fund_desk.market());
    fund.fetch_market_data(close)?;
    let start = fund.consolidated().npv(close)?;
    fund_desk.set(|marks| marks.by = 2.0 * MOVE);
    fund.refresh_market_data(close)?;
    let end = fund.consolidated().npv(close)?;
    println!(
        "portfolio of {} books: fetched {start:.2}, refreshed {end:.2}, in {} calls",
        fund.len(),
        fund_desk.calls()
    );
    assert!(fund_desk.calls() == 2 && (start - before).abs() < 1e-6);
    assert!((end - value(trades, &marked(moved(2.0 * MOVE))?)?).abs() < 1e-6);
    assert!(
        ((end - start) / (after - before) - 2.0).abs() < 0.01,
        "twice the move, about twice the loss"
    );
    Ok(())
}

fn main() -> Result<()> {
    let sofr = template("USD-SOFR-OIS")?;
    // Traded Wednesday 21 October, so by the close it has accrued six SOFR prints.
    let receiver = sofr
        .swap(date(2026, 10, 21))?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(45e6)
        .with_fixed_rate(0.0368)
        .build()?;
    let payer = sofr
        .swap(MARKET_DATE)?
        .with_maturity("3Y".parse::<Termination>()?)?
        .with_notional(30e6)
        .with_side(Side::Payer)
        .with_fixed_rate(0.0371)
        .build()?;
    let trades = [("SOFR-5Y-RCV", receiver), ("SOFR-3Y-PAY", payer)];
    let desk = Arc::new(MovingSheet::default());
    let (market, before) = fetch(&trades, &desk)?;
    let (refreshed, after) = refresh(&trades, &desk, &market, before)?;
    receiver_unchanged(&trades, &market, &refreshed, before)?;
    pinned_input(&trades, &desk, &market, before)?;
    refused(&trades, &desk, &market, before)?;
    book_refresh(&trades, before, after)?;
    portfolio_refresh(&trades, before, after)
}
