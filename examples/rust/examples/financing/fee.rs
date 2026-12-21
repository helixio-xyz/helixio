//! A standalone fee: one known amount on one date, in six steps — the Rust
//! twin of `examples/python/financing/fee.py`, step for step on the same verbs.
//!
//! What it is: a fee is a single known payment (an arrangement fee, an upfront
//! on an off-market swap, a break cost, a premium) booked as a trade of its
//! own beside what it pays for. Its sign says which side the holder is on:
//! negative paid, positive received.
//!
//! Convention: discounted from its payment date on the curve of its
//! currency's collateral, here EUR cash on the €STR OIS curve. It accrues
//! nothing and fixes on nothing; once its date has passed it is worth nothing.
//! Its only market risk is the discount factor to its date.
//!
//! What it shows: 1. the EUR curve; 2. paid and received are mirrors; 3. by
//! hand, the amount times the discount factor, and its one row; 4. a fee
//! already paid is worth nothing; 5. an upfront that settles an off-market
//! swap to zero; 6. a fee's rate risk.
//!
//! Market: `EUR_CLOSE` and `EUR_ESTR_PRINTS` from the shared market in
//! `src/lib.rs`. The fee amounts and dates and the swap's terms are made-up
//! data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example financing-fee

use helixio_examples::{EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE, fixings, quote_sheet};
use helixrs::Result;
use helixrs::{AnyInstrument, Book, Currency, Fee, MarketContext, Scenario, Termination, template};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. An arrangement fee of
// 180,000 EUR due on 15 January; one settled in September; a seven-year €STR
// swap on 40 million struck at 2.75%, off the market.
const AMOUNT: f64 = 180_000.0;
const PAYMENT: Date = date(2027, 1, 15);
const SETTLED: Date = date(2026, 9, 15);
const SWAP_NOTIONAL: f64 = 40_000_000.0;
const SWAP_RATE: f64 = 0.0275;

fn fee(eur: Currency, payment: Date, amount: f64) -> AnyInstrument {
    AnyInstrument::from(Fee::new(eur, payment, amount))
}

// --- 1. Mark the EUR curve -------------------------------------------------------
// A EUR fee discounts on €STR OIS, the curve for EUR cash collateralised in EUR.
fn mark_the_curve(eur: Currency) -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[EUR_ESTR_PRINTS])?)
        .with_recipe_quotes(eur, &quote_sheet(&[EUR_CLOSE])?)?;
    println!("market: {:?}", &market.contents()[..3]);
    Ok(market)
}

// --- 2. Paid and received ------------------------------------------------------------
// The same fee from the payer's side and from the receiver's: equal and
// opposite, each worth a little less than its face because it is paid later.
fn paid_and_received(eur: Currency, market: &MarketContext) -> Result<()> {
    let paid = fee(eur, PAYMENT, -AMOUNT).npv(market)?;
    let received = fee(eur, PAYMENT, AMOUNT).npv(market)?;
    println!("paid {paid:.2}  received {received:.2}");
    assert_eq!(paid, -received);
    assert!(0.0 < received && received < AMOUNT);
    Ok(())
}

// --- 3. By hand ---------------------------------------------------------------------
// The fee's value is its amount times the €STR discount factor to its date,
// and its cashflow table is one row whose present value is that value.
fn by_hand(eur: Currency, market: &MarketContext) -> Result<f64> {
    let paid = fee(eur, PAYMENT, -AMOUNT);
    let df = market.discount_factor(eur, eur, PAYMENT)?;
    let table = paid.cashflow_records(market)?;
    println!("{table}");
    let (kinds, pvs) = (
        table["kind"].text().expect("text"),
        table["pv"].numbers().expect("numbers"),
    );
    println!("discount factor {df:.10}; by hand {:.2}", -AMOUNT * df);
    assert!((paid.npv(market)? - (-AMOUNT * df)).abs() < 1e-9);
    assert!(kinds.len() == 1 && kinds[0] == "Fee" && pvs[0] == paid.npv(market)?);
    Ok(df)
}

// --- 4. A fee already paid ------------------------------------------------------------
// A fee paid in September has left the book's future: it is worth nothing and
// its table is empty.
fn already_paid(eur: Currency, market: &MarketContext) -> Result<()> {
    let settled = fee(eur, SETTLED, -AMOUNT);
    let rows = settled.cashflow_records(market)?.len();
    println!("settled {:.2}, rows {rows}", settled.npv(market)?);
    assert_eq!(settled.npv(market)?, 0.0);
    assert_eq!(rows, 0);
    Ok(())
}

// --- 5. An upfront that settles an off-market swap --------------------------------------
// A client wants to receive 2.75% fixed for seven years, above the market's
// par rate, so the swap is worth something to it on day one. The dealer
// charges that value as an upfront fee paid on the swap's start date: the
// amount is the swap's value grown to that date. Swap and fee together are
// worth nothing, as a fairly struck trade is.
fn upfront(eur: Currency, market: &MarketContext) -> Result<()> {
    let swap = template("EUR-ESTR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("7Y".parse::<Termination>()?)?
        .with_notional(SWAP_NOTIONAL)
        .with_fixed_rate(SWAP_RATE)
        .build()?;
    let start = swap.contract_dates()[0].1;
    let value = swap.npv(market)?;
    let amount = -value / market.discount_factor(eur, eur, start)?;
    let upfront = AnyInstrument::from(Fee::new(eur, start, amount));
    let package = Book::new()
        .add("ESTR-7Y", swap, 1.0)
        .add("UPFRONT", upfront.clone(), 1.0)
        .attach_market(market.clone());
    let together = package.npv(MARKET_DATE)?;
    println!(
        "swap {value:.2}  upfront {:.2}  together {together:.6}",
        upfront.npv(market)?
    );
    assert!(value > 0.0);
    assert!(together.abs() < 1e-6);
    Ok(())
}

// --- 6. A fee's rate risk -----------------------------------------------------------------
// A fee's value moves only through its discount factor. Moving the EUR zero
// curve up one basis point moves the value by about amount x discount factor
// x the time to payment (Act/365) x 0.0001; for a fee paid, rates up shrink
// the liability, so the move is a gain.
fn rate_risk(eur: Currency, market: &MarketContext, df: f64) -> Result<()> {
    let close = MARKET_DATE;
    let book = Book::new()
        .add("FEE", fee(eur, PAYMENT, -AMOUNT), 1.0)
        .attach_market(market.clone());
    let bumped = book
        .under(
            &Scenario::new("+1bp").shift("discount(EUR)".parse::<helixrs::Selector>()?, 0.0001),
            close,
        )?
        .npv(close)?
        - book.npv(close)?;
    let by_hand = AMOUNT * df * f64::from((PAYMENT - close).get_days()) / 365.0 * 0.0001;
    println!("+1bp on the EUR zero curve: {bumped:.6}, by hand {by_hand:.6}");
    assert!(bumped > 0.0);
    assert!((bumped - by_hand).abs() < 1e-3 * by_hand);
    Ok(())
}

fn main() -> Result<()> {
    let eur: Currency = Currency::EUR;
    let market = mark_the_curve(eur)?;
    paid_and_received(eur, &market)?;
    let df = by_hand(eur, &market)?;
    already_paid(eur, &market)?;
    upfront(eur, &market)?;
    rate_risk(eur, &market, df)
}
