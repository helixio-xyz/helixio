//! A 10k DV01 USD SOFR 5Y5Y receiver, and its carry and roll for the next
//! three months, on the 2 November 2026 close, in four steps — the Rust twin
//! of `examples/python/rates/swap_carry_roll.py`, step for step on the same
//! verbs.
//!
//! What it is: the desk request "price 10k usd sofr 5y5y, calculate roll and
//! carry for the next 3mths". "10k" is the risk, not the notional: 10,000
//! dollars per basis point of DV01. The 5Y5Y is a five-year SOFR swap starting
//! five years after spot, struck at par and received.
//!
//! Convention: USD SOFR OIS, as in `rates-forward_starting_swap`. Carry and
//! roll are read on two markets three months on: forwards realised and a
//! static curve. Carry is the first less today, roll the second less the
//! first, and cash is what is paid in between.
//!
//! What it shows:
//! 1. one ladder of quotes marks the curve, and the sheet stays on the market;
//! 2. the 5Y5Y is struck at par and sized to 10k of DV01 by the book;
//! 3. carry and roll to 3M, in dollars and in basis points of that DV01;
//! 4. a flat curve rolls nothing, so the roll is the curve's slope.
//!
//! Market: `USD_SOFR_LADDER` (made-up closes) from the shared market in
//! `src/lib.rs`. The flat sheet in step 4 is made up for the comparison.
//!
//! Run:  cargo run -p helixio-examples --example rates-swap_carry_roll

use helixio_examples::{MARKET_DATE, USD_SOFR_LADDER, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::DV01;
use helixrs::{
    AnyInstrument, Book, CarryRollLeg, Currency, Horizon, MarketContext, QuoteSheet, Side,
    Termination, template,
};
use jiff::civil::date;

const TARGET_DV01: f64 = 10_000.0;

fn receive_5y5y(market: &MarketContext) -> Result<AnyInstrument> {
    Ok(template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("5Y5Y".parse::<Termination>()?)?
        .with_side(Side::Receiver)
        .at_par(market)?)
}

// --- 1. Mark the curve from the ladder -----------------------------------------
// The ladder marks the USD curve as in `rates-forward_starting_swap`. The sheet
// is kept on the market as its quotes, which is what lets a carry and roll
// rebuild it at the horizon with no data source.
fn mark_the_curve() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_LADDER])?)?;
    let mut contents = market.contents();
    contents.sort();
    assert_eq!(
        contents,
        [
            ("discount", "USD".to_owned()),
            ("projection", "USD-SOFR".to_owned())
        ]
    );
    Ok(market)
}

// --- 2. Strike the 5Y5Y at par and size it to 10k of DV01 -----------------------
// A 5Y5Y struck at par is worth nothing today. The book solves its quantity so
// the position's DV01 is 10,000 per basis point; a receiver's DV01 is negative.
fn size(market: &MarketContext) -> Result<Book> {
    let fwd = receive_5y5y(market)?;
    let par = fwd.par_rate(market)?;
    let book =
        Book::new()
            .attach_market(market.clone())
            .add_by_dv01("REC-5Y5Y", fwd, TARGET_DV01)?;
    let dv01: f64 = book
        .report(&[DV01], MARKET_DATE)?
        .iter()
        .map(|r| r.value)
        .sum();
    println!("5Y5Y par {:.5}%, DV01 {dv01:.2} per bp", par * 100.0);
    assert!((dv01.abs() - TARGET_DV01).abs() < 0.01, "sized to 10k");
    assert!(dv01 < 0.0, "a receiver gains when rates fall");
    Ok(book)
}

// --- 3. Carry and roll to three months --------------------------------------------
// Each leg is in dollars and in basis points of the DV01. The swap starts five
// years out, so nothing is paid in three months and, with forwards realised,
// its par rate does not move: carry is nil. What it earns is the roll down the
// curve: in three months it is a 4Y9M-into-5Y swap, read off the same quotes.
fn carry_and_roll(book: &Book) -> Result<()> {
    let report = book.carry_roll("3M".parse::<Horizon>()?, 0.0015)?;
    println!("{}", report.records());
    // `legs()` in Python is this table.
    assert_eq!(report.horizon, date(2027, 2, 2));
    assert_eq!(
        report.amount(CarryRollLeg::Cash),
        0.0,
        "a forward starter pays nothing in the window"
    );
    assert!(
        report.bp(CarryRollLeg::Carry).expect("a DV01").abs() < 0.01,
        "forwards realised move no par rate"
    );
    let sum = report.amount(CarryRollLeg::Cash)
        + report.amount(CarryRollLeg::Carry)
        + report.amount(CarryRollLeg::Roll);
    assert!((report.amount(CarryRollLeg::Total) - sum).abs() < 1e-6);
    println!(
        "roll {:.0} USD = {:+.2}bp over 3M",
        report.amount(CarryRollLeg::Roll),
        report.bp(CarryRollLeg::Roll).expect("a DV01")
    );
    Ok(())
}

// --- 4. A flat curve rolls nothing -------------------------------------------------
// On a flat curve the 4Y9M-into-5Y and the 5Y5Y have one par rate, so the same
// position rolls nothing. The roll in step 3 is the slope of the curve between
// five and ten years.
fn flat_curve() -> Result<()> {
    let sheet = QuoteSheet::from_rows(
        ["1Y", "2Y", "5Y", "10Y", "30Y"]
            .into_iter()
            .map(|t| ("USD-SOFR-OIS", t, 0.038)),
    )?;
    let flat = MarketContext::new(MARKET_DATE).with_recipe_quotes(Currency::USD, &sheet)?;
    let on_flat = receive_5y5y(&flat)?;
    let report = Book::new()
        .attach_market(flat)
        .add_by_dv01("REC-5Y5Y", on_flat, TARGET_DV01)?
        .carry_roll("3M".parse::<Horizon>()?, 0.0015)?;
    let roll = report.bp(CarryRollLeg::Roll).expect("a DV01");
    println!("on a flat curve: roll {roll:+.4}bp");
    assert!(roll.abs() < 0.01, "a flat curve rolls nothing");
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_curve()?;
    let book = size(&market)?;
    carry_and_roll(&book)?;
    flat_curve()
}
