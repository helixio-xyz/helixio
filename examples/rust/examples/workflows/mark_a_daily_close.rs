//! Mark a daily close: value a book, keep what failed, roll to the next day —
//! the Rust twin of `examples/python/workflows/mark_a_daily_close.py`, step for
//! step on the same verbs.
//!
//! What it is: the end-of-day job every desk runs: mark the market from the
//! closing quotes and the prints held, value every trade in the book, and
//! report the ones that could not be valued together with what they were
//! missing, rather than stopping at the first. The next morning a new print
//! arrives and a new close is marked beside the old one; once a date is no
//! longer needed it is dropped.
//!
//! Convention: USD SOFR and EUR €STR overnight swaps, EUR EURIBOR 3M swaps, and
//! a GBP SONIA swap, each on its template's conventions. Overnight prints are
//! published the next business morning, so the 2 November close holds prints to
//! 30 October and the 2 November SOFR print arrives on 3 November. A market
//! keeps one snapshot of curves per date it was marked on, and one history of
//! prints, each stamped with the day it became known.
//!
//! What it shows:
//!   1. one market at the 2 November close: USD and EUR curves and the prints;
//!   2. a book of five trades from five templates;
//!   3. each trade valued on its own; what cannot be valued becomes a row
//!      naming the missing input, and the rest add up to the book's value;
//!   4. the next morning's print: only it is new, known from 3 November;
//!   5. the 3 November close beside the 2 November one, each date pricing on
//!      its own curves;
//!   6. dropping the old date leaves the new one exactly as it was.
//!
//! Market: `USD_SOFR_CLOSE` and `EUR_CLOSE` (made-up par closes),
//! `USD_SOFR_PRINTS` and `EUR_ESTR_PRINTS` (synthetic)
//! from the shared market in `src/lib.rs`. The 3 November quotes, the 2
//! November SOFR print and the trade terms below are made up for illustration,
//! not a market record.
//!
//! Run:  cargo run -p helixio-examples --example workflows-mark_a_daily_close

use helixio_examples::{
    EUR_CLOSE, EUR_ESTR_PRINTS, FX_SPOTS, MARKET_DATE, Prints, USD_SOFR_CLOSE, USD_SOFR_PRINTS,
    fixings, fx_rates, quote_sheet,
};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Book, Currency, MarketContext, QuoteSheet, Side, Termination, template,
};
use jiff::civil::{Date, date};

const NEXT_DAY: Date = date(2026, 11, 3);
// Made-up data for illustration, not a market record: the 2 November SOFR
// print, published on the 3rd, and a 3 November close 1.5bp higher.
const SOFR_2_NOV: Prints = &[("USD-SOFR", MARKET_DATE, 0.0396)];

fn usd_next_close() -> Result<QuoteSheet> {
    let shifted = USD_SOFR_CLOSE
        .iter()
        .map(|&(template, tenor, quote)| (template, tenor, quote + 0.00015));
    Ok(QuoteSheet::from_rows(shifted)?)
}

fn swap(
    code: &str,
    traded: Date,
    tenor: &str,
    notional: f64,
    rate: f64,
    side: Side,
) -> Result<AnyInstrument> {
    Ok(template(code)?
        .swap(traded)?
        .with_maturity(tenor.parse::<Termination>()?)?
        .with_notional(notional)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()?)
}

// --- 1. Mark the 2 November close --------------------------------------------------
// Two recipes, one per currency, and the overnight prints held at the close.
// The market knows the date it was marked on; everything it prices is as of
// that date.
fn mark_the_close() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS, EUR_ESTR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    println!(
        "marked {:?}, as of {}",
        market.dates(),
        market.as_of().expect("the market is dated")
    );
    Ok(market)
}

// --- 2. The book ---------------------------------------------------------------
// Five trades, each drafted from its template and given its terms. Two of
// them will not value on this market: a EURIBOR swap that fixed in
// September needs a EURIBOR print the desk has not loaded, and a SONIA swap
// needs a GBP curve the close did not mark.
fn the_book() -> Result<Vec<(&'static str, AnyInstrument)>> {
    let close = MARKET_DATE;
    let trades = vec![
        (
            "SOFR-5Y-RCV",
            swap(
                "USD-SOFR-OIS",
                date(2026, 10, 21),
                "5Y",
                30e6,
                0.0371,
                Side::Receiver,
            )?,
        ),
        (
            "ESTR-3Y-PAY",
            swap("EUR-ESTR-OIS", close, "3Y", 20e6, 0.0240, Side::Payer)?,
        ),
        (
            "EURIBOR-7Y-RCV",
            swap(
                "EUR-EURIBOR-3M-IRS",
                close,
                "7Y",
                10e6,
                0.0270,
                Side::Receiver,
            )?,
        ),
        (
            "EURIBOR-4Y-OLD",
            swap(
                "EUR-EURIBOR-3M-IRS",
                date(2026, 9, 15),
                "4Y",
                10e6,
                0.0260,
                Side::Receiver,
            )?,
        ),
        (
            "SONIA-2Y-RCV",
            swap("GBP-SONIA-OIS", close, "2Y", 10e6, 0.0340, Side::Receiver)?,
        ),
    ];
    for (trade_id, _) in &trades {
        println!("  booked {trade_id}");
    }
    Ok(trades)
}

// --- 3. Value what can be valued, keep what cannot -------------------------------
// Each trade goes in its own book, so one missing input stops one trade, not
// the run. Only the error that names a missing input is caught: anything else
// means something is wrong beyond a gap in the data, and should still stop
// the job. The refusals are the morning's to-do list for market data.
fn value_and_collect(
    trades: &[(&'static str, AnyInstrument)],
    market: &MarketContext,
) -> Result<()> {
    let close = MARKET_DATE;
    let (mut valued, mut refused) = (Vec::new(), Vec::new());
    for (trade_id, instrument) in trades {
        let single = Book::new()
            .add(*trade_id, instrument.clone(), 1.0)
            .attach_market(market.clone());
        match single.npv(close) {
            Ok(value) => valued.push((*trade_id, value)),
            Err(error) => match error.missing_input() {
                Some((kind, key)) => refused.push((*trade_id, format!("{kind}({key})"))),
                None => return Err(error.into()),
            },
        }
    }
    for (trade_id, value) in &valued {
        println!("  valued  {trade_id:<15} {value:14.2}");
    }
    for (trade_id, missing) in &refused {
        println!("  refused {trade_id:<15} missing {missing}");
    }
    assert_eq!(
        refused.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        ["EURIBOR-4Y-OLD", "SONIA-2Y-RCV"]
    );
    assert!(
        refused[0].1.starts_with("fixing(EUR-EURIBOR-3M@2026-09")
            && refused[1].1 == "discount(GBP)"
    );
    // The valued trades in one book: it mixes USD and EUR, so it names the
    // currency it reports in, and the market carries the spot to convert at.
    let mut good = Book::new().reporting_in(Currency::USD);
    for (trade_id, instrument) in trades {
        if valued.iter().any(|(t, _)| t == trade_id) {
            good = good.add(*trade_id, instrument.clone(), 1.0);
        }
    }
    let good = good.attach_market(market.clone().with_fx_rates(fx_rates(FX_SPOTS)?));
    let eur_usd = FX_SPOTS
        .iter()
        .find(|(b, q, _)| (*b, *q) == ("EUR", "USD"))
        .expect("EUR/USD")
        .2;
    let in_usd: f64 = valued
        .iter()
        .map(|(t, v)| {
            v * if t.starts_with("ESTR") || t.starts_with("EURIBOR") {
                eur_usd
            } else {
                1.0
            }
        })
        .sum();
    let book_usd = good.npv(close)?;
    println!("  the valued book, in USD {book_usd:.2}; at the quoted spot by hand {in_usd:.2}");
    // The quoted spot settles two days out; today's rate differs from it by two
    // days of carry, so the two agree to a few parts in a hundred thousand.
    assert!((book_usd - in_usd).abs() < 1e-4 * in_usd.abs());
    Ok(())
}

// --- 4. The next morning's print --------------------------------------------------
// On 3 November the market moves on to the new date and the 2 November SOFR
// print is published. Loading the full set of prints again adds only the new
// one, known from the 3rd: the others are unchanged and keep the day they
// were first known, so a rerun of the 2 November close still sees exactly
// what it saw then.
fn next_morning(market: MarketContext) -> Result<MarketContext> {
    let market = market
        .on(NEXT_DAY)
        .with_fixings(fixings(&[USD_SOFR_PRINTS, SOFR_2_NOV])?);
    let sofr_rows: Vec<(Date, Date)> = market
        .fixing_history()
        .versions()
        .into_iter()
        .filter(|(index, ..)| *index == "USD-SOFR")
        .map(|(_, day, known, _, _)| (day, known))
        .collect();
    for (day, known) in &sofr_rows[sofr_rows.len() - 2..] {
        println!("  USD-SOFR {day} known from {known}");
    }
    assert_eq!(sofr_rows.len(), USD_SOFR_PRINTS.len() + 1);
    assert!(sofr_rows.iter().all(|(day, known)| *known
        == if *day == MARKET_DATE {
            NEXT_DAY
        } else {
            MARKET_DATE
        }));
    Ok(market)
}

// --- 5. Mark the 3 November close -------------------------------------------------
// Marking the new date's sheets keeps the 2 November snapshot beside them.
// Each date prices on its own curves: the receiver loses on the 3rd, where
// every SOFR quote is 1.5bp higher.
fn next_close(market: &MarketContext, receiver: &AnyInstrument) -> Result<(MarketContext, f64)> {
    let market = market
        .with_recipe_quotes(Currency::USD, &usd_next_close()?)?
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let first = receiver.npv(&market.clone().on(MARKET_DATE))?;
    let second = receiver.npv(&market)?;
    println!(
        "marked {:?}, as of {}",
        market.dates(),
        market.reference_date()
    );
    println!("SOFR-5Y-RCV on {MARKET_DATE} {first:.2}; on {NEXT_DAY} {second:.2}");
    assert_eq!(market.dates(), [MARKET_DATE, NEXT_DAY]);
    assert_eq!(market.reference_date(), NEXT_DAY);
    assert!(second < first);
    Ok((market, second))
}

// --- 6. Drop the old date ------------------------------------------------------
// A date no longer needed is dropped; the others are left exactly as they were.
fn drop_the_old_date(market: &MarketContext, receiver: &AnyInstrument, second: f64) -> Result<()> {
    let trimmed = market.clone().without(MARKET_DATE);
    println!(
        "after dropping {}: {:?}, receiver {:.2}",
        MARKET_DATE,
        trimmed.dates(),
        receiver.npv(&trimmed)?
    );
    assert_eq!(trimmed.dates(), [NEXT_DAY]);
    assert_eq!(receiver.npv(&trimmed)?, second);
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_close()?;
    let trades = the_book()?;
    value_and_collect(&trades, &market)?;
    let market = next_morning(market)?;
    let receiver = &trades[0].1;
    let (market, second) = next_close(&market, receiver)?;
    drop_the_old_date(&market, receiver, second)
}
