//! Report a book's risk: value, DV01, par DV01 and the par ladder in one call —
//! the Rust twin of `examples/python/workflows/report_a_books_risk.py`, step for
//! step on the same verbs.
//!
//! What it is: the risk report a rates desk reads every evening: what the book
//! is worth, how much it makes or loses for a basis point, and where on the
//! curve that basis point bites. The par ladder answers the last question in the
//! units a trader hedges in: one row per quote the curve was marked from, each
//! the P&L for that quote alone moving up a basis point.
//!
//! Convention: USD SOFR OIS, one curve that both discounts and projects, marked
//! from par swap quotes. DV01 is the P&L for the curve's zero rates moving up
//! 1bp; par DV01 is the P&L for every par quote moving up 1bp and the curve
//! being rebuilt; the par ladder is par DV01 split by quote. A receiver of fixed
//! loses when rates rise, so its risk is negative.
//!
//! What it shows:
//!   1. one market from the SOFR close and its prints;
//!   2. a book of three swaps, with the market attached;
//!   3. the measures this book can answer on this market;
//!   4. one report: value, DV01, par DV01 and the par ladder;
//!   5. the ladder has one row per quote and sums to par DV01, and each trade's
//!      risk sits on its own tenor;
//!   6. risk is additive: the book's par DV01 is the sum of its trades';
//!   7. risk against a bump: moving every quote up 1bp and rebuilding makes par
//!      DV01, up to convexity.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS`
//! (synthetic) from the shared market in `src/lib.rs`. The
//! trade terms below are made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-report_a_books_risk

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{DV01, NPV, PAR_DV01, PAR_LADDER};
use helixrs::{
    AnyInstrument, Book, Currency, MarketContext, Scenario, Side, Termination, report_records,
    template,
};
use jiff::civil::date;

/// One report row: measure, label, value.
type Row = (String, String, f64);

fn tenors() -> Vec<&'static str> {
    USD_SOFR_CLOSE.iter().map(|(_, tenor, _)| *tenor).collect()
}

// --- 1. Mark the market --------------------------------------------------------
// The ladder's rows are the quotes the curve is built from, so the sheet sets
// the buckets the desk sees: twelve tenors from one month to thirty years.
fn mark_the_market() -> Result<MarketContext> {
    Ok(MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?)
}

// --- 2. The book ---------------------------------------------------------------
// Made-up terms: receive 3.75% for five years on 25 million, traded last
// week; pay 3.70% for two years on 40 million; receive 3.95% for ten years on
// 15 million. A book carries its market once attached, so every later call
// needs only the date.
fn the_book() -> Result<Vec<(&'static str, AnyInstrument)>> {
    let sofr = template("USD-SOFR-OIS")?;
    let swap = |traded, tenor: &str, notional, rate, side| -> Result<AnyInstrument> {
        Ok(sofr
            .swap(traded)?
            .with_maturity(tenor.parse::<Termination>()?)?
            .with_notional(notional)
            .with_fixed_rate(rate)
            .with_side(side)
            .build()?)
    };
    let close = MARKET_DATE;
    Ok(vec![
        (
            "RCV-5Y",
            swap(date(2026, 10, 27), "5Y", 25e6, 0.0375, Side::Receiver)?,
        ),
        ("PAY-2Y", swap(close, "2Y", 40e6, 0.0370, Side::Payer)?),
        ("RCV-10Y", swap(close, "10Y", 15e6, 0.0395, Side::Receiver)?),
    ])
}

// --- 3. What the book can answer ----------------------------------------------
// The measures come from what the trades declare: swaps answer the rates
// measures, and would answer vol measures only if they held options.
fn what_it_answers(book: &Book) -> Result<()> {
    let names: Vec<&str> = book
        .available_measures(MARKET_DATE)?
        .iter()
        .map(|preset| preset.name())
        .collect();
    println!("measures  {}", names.join(", "));
    assert!(
        ["NPV", "DV01", "PAR_DV01", "PAR_LADDER"]
            .iter()
            .all(|n| names.contains(n))
    );
    Ok(())
}

// --- 4. One report -------------------------------------------------------------
// One call, one pass over the book: a row per measure, and a row per bucket
// for the ladder, each labelled with the quote it moved.
fn report(of: &Book) -> Result<Vec<Row>> {
    let rows = report_records(&of.report(&[NPV, DV01, PAR_DV01, PAR_LADDER], MARKET_DATE)?);
    let (measures, labels, values) = (
        rows["measure"].text().expect("text"),
        rows["label"].text().expect("text"),
        rows["value"].numbers().expect("numbers"),
    );
    Ok((0..rows.len())
        .map(|i| (measures[i].clone(), labels[i].clone(), values[i]))
        .collect())
}

fn value_of(rows: &[Row], measure: &str) -> f64 {
    rows.iter()
        .find(|(m, _, _)| m == measure)
        .map(|(_, _, v)| *v)
        .expect("a row for the measure")
}

fn one_report(book: &Book) -> Result<Vec<Row>> {
    let rows = report(book)?;
    for (measure, label, value) in &rows {
        println!("  {measure:<10} {label:<4} {value:>14.2}");
    }
    assert_eq!(value_of(&rows, "NPV"), book.npv(MARKET_DATE)?);
    Ok(rows)
}

// --- 5. Reading the ladder ------------------------------------------------------
// One row per quote on the sheet, in sheet order, summing to par DV01. The
// two-year bucket is the payer's, so it gains when rates rise; the ten-year
// bucket is the ten-year receiver's, so it loses; nothing past ten years
// carries risk, because no trade reaches past it.
fn read_the_ladder(rows: &[Row]) {
    let ladder: Vec<(&str, f64)> = rows
        .iter()
        .filter(|(m, _, _)| m == "PAR_LADDER")
        .map(|(_, label, v)| (label.as_str(), *v))
        .collect();
    let bucket = |tenor: &str| {
        ladder
            .iter()
            .find(|(l, _)| *l == tenor)
            .map(|(_, v)| *v)
            .expect("a bucket")
    };
    let tenors = tenors();
    assert_eq!(ladder.iter().map(|(l, _)| *l).collect::<Vec<_>>(), tenors);
    let total: f64 = ladder.iter().map(|(_, v)| v).sum();
    assert!((total - value_of(rows, "PAR_DV01")).abs() < 1e-6);
    assert!(bucket("10Y") < 0.0 && 0.0 < bucket("2Y"));
    let ten = tenors
        .iter()
        .position(|t| *t == "10Y")
        .expect("a 10Y quote");
    assert!(tenors[ten + 1..].iter().all(|t| bucket(t) == 0.0));
    println!(
        "2Y bucket {:.2}  10Y bucket {:.2}  sum {total:.2}",
        bucket("2Y"),
        bucket("10Y")
    );
}

// --- 6. Risk adds up -------------------------------------------------------------
// A trade's risk does not depend on what else is in the book, so each
// measure of the book is the sum of the same measure on each trade alone.
fn risk_adds_up(
    trades: &[(&'static str, AnyInstrument)],
    market: &MarketContext,
    rows: &[Row],
) -> Result<()> {
    let mut by_trade = 0.0;
    for (trade_id, instrument) in trades {
        let alone = Book::new()
            .add(*trade_id, instrument.clone(), 1.0)
            .attach_market(market.clone());
        let value = value_of(&report(&alone)?, "PAR_DV01");
        println!("  {trade_id:<8} par DV01 {value:12.2}");
        by_trade += value;
    }
    assert!((by_trade - value_of(rows, "PAR_DV01")).abs() < 1e-6);
    Ok(())
}

// --- 7. Risk against a bump --------------------------------------------------------
// Move every par quote up 1bp and rebuild the curve: the book's P&L is its par
// DV01 to first order. What is left is convexity, tiny at one basis point.
fn against_a_bump(book: &Book, rows: &[Row]) -> Result<()> {
    let close = MARKET_DATE;
    let up = book.under(
        &Scenario::new("+1bp").shift(
            "rate_quotes(discount(USD))".parse::<helixrs::Selector>()?,
            0.0001,
        ),
        close,
    )?;
    let pnl = up.npv(close)? - book.npv(close)?;
    let par_dv01 = value_of(rows, "PAR_DV01");
    println!("+1bp on every quote: P&L {pnl:.2}  par DV01 {par_dv01:.2}");
    assert!((pnl - par_dv01).abs() < 0.01 * par_dv01.abs());
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let trades = the_book()?;
    let book = trades
        .iter()
        .fold(Book::new(), |book, (trade_id, instrument)| {
            book.add(*trade_id, instrument.clone(), 1.0)
        })
        .attach_market(market.clone());
    what_it_answers(&book)?;
    let rows = one_report(&book)?;
    read_the_ladder(&rows);
    risk_adds_up(&trades, &market, &rows)?;
    against_a_bump(&book, &rows)
}
