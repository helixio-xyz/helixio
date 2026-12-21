//! Cashflow records and the pricing seam: the rows behind a value, and the
//! prints behind the rows — the Rust twin of
//! `examples/python/cashflows/cashflow_records_and_pricing_seam.py`, step for
//! step on the same verbs.
//!
//! What it is: every instrument reports its cash flows as one table: one row
//! per coupon, the same named columns for every product. The table is not a
//! report run beside the valuation; it is the valuation, row by row. Behind
//! each floating row sits the seam between what the market has printed and
//! what it projects: which overnight prints a valuation reads depends on the
//! valuation date alone, and which version of a print it reads depends on how
//! the market learnt it.
//!
//! Convention: USD SOFR OIS: spot two New York business days after trade,
//! annual payments on both legs, fixed Act/360, floating compounding each day's
//! SOFR print over its period, payment two business days after each period
//! ends. A SOFR print is published the next business morning, so at a close the
//! market holds every print except that day's own, which is projected.
//!
//! What it shows:
//!   1. one market from the close and the prints held at it;
//!   2. the table's columns, and one row per cash flow;
//!   3. each row's present value is its amount discounted, signed by its side,
//!      and the rows add up to the trade's value;
//!   4. a basis point by flow on the fixed leg adds up to the swap restruck a
//!      basis point higher;
//!   5. a reset on the valuation date is projected; a day later it is a print
//!      the valuation needs;
//!   6. a market fetched through its own demand prices the trade as the same
//!      quotes marked by hand do;
//!   7. a corrected print pinned by hand is read over the fetched one, and a
//!      higher print costs a trade that pays SOFR.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_LADDER` (made-up closes) and
//! `USD_SOFR_PRINTS` (synthetic) from the shared market in
//! `src/lib.rs`. The trade terms and the corrected print below are made up for
//! illustration.
//!
//! Run:  cargo run -p helixio-examples --example cashflows-cashflow_records_and_pricing_seam

use helixio_examples::{
    MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_LADDER, USD_SOFR_PRINTS, fixings, quote_sheet,
};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Currency, Locator, MarketContext, MarketData, StripQuotes,
    Termination, template,
};
use jiff::civil::{Date, date};

// Made-up trade terms for illustration: traded Tuesday 20 October 2026, so it
// accrues from Thursday 22 October; three years, 25 million, receiving 3.80%.
const TRADED: Date = date(2026, 10, 20);
const NOTIONAL: f64 = 25_000_000.0;
const FIXED_RATE: f64 = 0.0380;

fn swap_at(fixed_rate: f64) -> Result<AnyInstrument> {
    Ok(template("USD-SOFR-OIS")?
        .swap(TRADED)?
        .with_maturity("3Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(fixed_rate)
        .build()?)
}

// --- 1. Mark the market --------------------------------------------------------
// The prints the desk holds at the close, and the SOFR curve the recipe builds
// from the par quotes. The swap has accrued since 22 October, so without the
// prints it could not be valued at all.
fn mark_the_market(swap: &AnyInstrument) -> Result<(MarketContext, f64)> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let npv = swap.npv(&market)?;
    println!("npv {npv:.2}");
    Ok((market, npv))
}

// --- 2. One table, one row per cash flow ---------------------------------------
// Every product writes the same columns, so a downstream system reads a swap,
// a bond and a cap through one schema. Here a fixed row carries its coupon
// rate, a floating row the rate compounded from prints and projections.
fn one_table(swap: &AnyInstrument, market: &MarketContext) -> Result<helixrs::Records> {
    let table = swap.cashflow_records(market)?;
    println!("{}", table.columns().collect::<Vec<_>>().join(", "));
    let (kinds, sides, pays) = (
        table["kind"].text().expect("text"),
        table["direction"].text().expect("text"),
        table["payment_date"].dates().expect("dates"),
    );
    let (rates, amounts, pvs) = (
        table["rate"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    for i in 0..table.len() {
        println!(
            "  {:<9} {:<8} {}  {:.6}%  {:14.2}  {:14.2}",
            kinds[i],
            sides[i],
            pays[i].expect("a payment date"),
            rates[i] * 100.0,
            amounts[i],
            pvs[i]
        );
    }
    let coupons: usize = swap
        .legs()
        .expect("a swap's legs")
        .iter()
        .map(|leg| leg.coupons().len())
        .sum();
    assert_eq!(table.len(), coupons, "one row per coupon");
    Ok(table)
}

// --- 3. The rows are the valuation ---------------------------------------------
// A row's present value is its amount times the discount factor to its
// payment date, positive on the side received and negative on the side paid.
// Summed, the rows are the trade's value: there is no second calculation for
// the table to disagree with.
fn rows_are_the_value(table: &helixrs::Records, npv: f64) {
    let sides = table["direction"].text().expect("text");
    let amounts = table["amount"].numbers().expect("numbers");
    let factors = table["discount_factor"].numbers().expect("numbers");
    let pvs = table["pv"].numbers().expect("numbers");
    for i in 0..table.len() {
        let sign = if sides[i] == "receive" { 1.0 } else { -1.0 };
        assert!((pvs[i] - sign * amounts[i] * factors[i]).abs() < 1e-6);
    }
    let total: f64 = pvs.iter().sum();
    println!("sum of pv {total:.2}  npv {npv:.2}");
    assert!((total - npv).abs() < 1e-6);
    // A trade settled in its own currency leaves the settlement columns empty.
    assert!(
        table["settlement_currency"]
            .text()
            .expect("text")
            .iter()
            .all(String::is_empty)
    );
    assert!(
        table["fx_fixing_date"]
            .dates()
            .expect("dates")
            .iter()
            .all(Option::is_none)
    );
}

// --- 4. A basis point by flow ---------------------------------------------------
// One basis point on each fixed row is notional x accrual x discount factor x
// 1e-4. The fixed leg is linear in its rate, so the flows add up to exactly
// what restriking the swap a basis point higher is worth.
fn bp_by_flow(swap: &AnyInstrument, market: &MarketContext, npv: f64) -> Result<()> {
    let usd = CollateralSpec::from(Currency::USD);
    let bps = swap.legs().expect("a swap's legs")[0].bps_by_flow(market, &usd)?;
    let one_bp = swap_at(FIXED_RATE + 0.0001)?.npv(market)? - npv;
    let shown: Vec<String> = bps.iter().map(|b| format!("{b:.2}")).collect();
    let total: f64 = bps.iter().sum();
    println!(
        "bps by flow {}  sum {total:.2}  restruck {one_bp:.2}",
        shown.join("  ")
    );
    assert!((total - one_bp).abs() < 1e-6);
    Ok(())
}

// --- 5. Which prints the valuation reads ----------------------------------------
// At the 2 November close the 2 November reset is projected: its print comes
// out tomorrow morning. Valued on 3 November the same day is a print the
// valuation demands, and nothing else changes.
fn which_prints(swap: &AnyInstrument) {
    let close = MARKET_DATE;
    let on_close = swap.fixings_needed(close);
    let next_day = swap.fixings_needed(date(2026, 11, 3));
    println!(
        "needs on {close}: {} .. {} ({} prints)",
        on_close[0].1,
        on_close[on_close.len() - 1].1,
        on_close.len()
    );
    println!(
        "needs on 2026-11-03: also {}",
        next_day[next_day.len() - 1].1
    );
    assert!(on_close.iter().all(|(_, day)| *day != close));
    let mut expected = on_close.clone();
    expected.push(("USD-SOFR".to_owned(), close));
    assert_eq!(next_day, expected);
}

// --- 6. Fetch what the book demands -----------------------------------------------
// A market can say what a book needs before anything is loaded: the quote
// strips its curves are built from and the prints its trades have accrued.
// The USD recipe asks for every segment it builds from (deposit, policy
// meeting, futures, swaps), so the feed answers from the full ladder close,
// and the fetched market prices the swap as the same ladder marked by hand
// does.
fn fetch(swap: &AnyInstrument) -> Result<MarketContext> {
    let close = MARKET_DATE;
    let book = Book::new().add("SOFR-3Y-RCV", swap.clone(), 1.0);
    let offline = MarketContext::new(close);
    let demand = offline.demand(&book)?;
    let asked: Vec<&str> = demand
        .strips
        .iter()
        .map(|strip| strip.template.as_str())
        .collect();
    println!("the book asks for strips {asked:?}");
    let mut strips = Vec::new();
    for template in &asked {
        let entries = USD_SOFR_LADDER
            .iter()
            .filter(|(t, _, _)| t == template)
            .map(|(_, locator, quote)| Ok((Locator::parse(locator)?, *quote)))
            .collect::<Result<Vec<_>>>()?;
        strips.push(StripQuotes {
            template: (*template).to_owned(),
            observed: close,
            entries,
            convexity: Vec::new(),
        });
    }
    let answer = MarketData {
        strips,
        fixings: USD_SOFR_PRINTS
            .iter()
            .map(|(index, day, rate)| ((*index).to_owned(), *day, *rate))
            .collect(),
        fx: Vec::new(),
        ..MarketData::default()
    };
    let fetched = offline.with_market_data(&demand, &answer)?;
    let by_hand = MarketContext::new(close)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_LADDER])?)?;
    let (on_fetched, on_by_hand) = (swap.npv(&fetched)?, swap.npv(&by_hand)?);
    println!("npv fetched {on_fetched:.2}  marked by hand from the ladder {on_by_hand:.2}");
    assert!(USD_SOFR_LADDER.iter().all(|(t, _, _)| asked.contains(t)));
    assert!((on_fetched - on_by_hand).abs() < 1e-6);
    Ok(fetched)
}

// --- 7. A correction pinned by hand -------------------------------------------
// The New York Fed revises a print now and then. A correction pinned by hand
// is read over the fetched version, and the history keeps both, so the desk
// can show which version each valuation used. The swap pays SOFR, so a higher
// print for 27 October costs it.
fn correction(swap: &AnyInstrument, fetched: &MarketContext) -> Result<()> {
    const CORRECTED: &[(&str, Date, f64)] = &[("USD-SOFR", date(2026, 10, 27), 0.0405)];
    let (_, day, print) = CORRECTED[0];
    let corrected = fetched.clone().with_fixings(fixings(&[CORRECTED])?);
    for (_, version_day, _, pinned, value) in corrected.fixing_history().versions() {
        if version_day == day {
            let source = if pinned { "pinned" } else { "fetched" };
            println!("  {version_day}  {source:<7}  {:.4}%", value * 100.0);
        }
    }
    assert_eq!(corrected.fixing("USD-SOFR", day)?, print);
    let on_correction = swap.npv(&corrected)?;
    println!("npv on the correction {on_correction:.2}");
    assert!(on_correction < swap.npv(fetched)?);
    Ok(())
}

fn main() -> Result<()> {
    let swap = swap_at(FIXED_RATE)?;
    let (market, npv) = mark_the_market(&swap)?;
    let table = one_table(&swap, &market)?;
    rows_are_the_value(&table, npv);
    bp_by_flow(&swap, &market, npv)?;
    which_prints(&swap);
    let fetched = fetch(&swap)?;
    correction(&swap, &fetched)
}
