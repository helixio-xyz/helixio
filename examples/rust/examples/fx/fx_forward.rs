//! An outright EUR/USD forward at the 2 November 2026 close, in seven steps —
//! the Rust twin of `examples/python/fx/fx_forward.py`, step for step on the
//! same verbs.
//!
//! What it is: an FX forward is one exchange of two currencies on an agreed
//! future date (the value date) at a rate agreed today (the contract rate, or
//! outright). Nothing changes hands until the value date.
//!
//! Convention: EUR/USD is quoted as dollars per one euro, EUR the base and USD
//! the quote currency. Spot settles T+2 on the joint TARGET and New York
//! calendars, so the quoted spot is the price of euros delivered on the spot
//! date, not today. A forward is quoted as spot plus forward points (pips,
//! 1e-4), and the points follow from covered interest parity. Each leg
//! discounts on its own currency's overnight curve, and the trade values in
//! the quote currency.
//!
//! What it shows: 1. one statement to a market; 2. spot settles on its spot
//! date, today's rate is the spot carried back; 3. the outright by covered
//! interest parity; 4. an off-market forward, at-forward zero, seller =
//! −buyer; 5. FX delta, DV01 and a spot move, exact because a forward is
//! linear; 6. a GBP/EUR cross triangulated through USD; 7. a settled forward
//! is worth nothing.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE`, `GBP_CLOSE` (made-up par closes) and
//! `FX_SPOTS` (made-up spots) from the shared market in `src/lib.rs`. The
//! trade terms are made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example fx-fx_forward

use helixio_examples::{
    EUR_CLOSE, FX_SPOTS, GBP_CLOSE, MARKET_DATE, USD_SOFR_CLOSE, fx_rates, quote_sheet,
};
use helixrs::Result;
use helixrs::trading::presets::{DV01, FX_DELTA, NPV};
use helixrs::{
    AnyInstrument, Book, Currency, CurrencyPair, FxForward, MarketContext, Scenario, report_records,
};
use jiff::civil::{Date, date};

// Made-up trade terms for illustration: buy 25 million euros for value on
// Tuesday 4 May 2027 (six months after spot) at 1.1580 dollars per euro.
const NOTIONAL: f64 = 25_000_000.0;
const VALUE_DATE: Date = date(2027, 5, 4);
const CONTRACT_RATE: f64 = 1.1580;

/// The three currencies the example trades.
struct Ccys {
    usd: Currency,
    eur: Currency,
    gbp: Currency,
}

fn spot() -> f64 {
    FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .map(|(_, _, rate)| *rate)
        .expect("EUR/USD is on the sheet")
}

fn forward_contract(
    base: Currency,
    quote: Currency,
    amount: f64,
    rate: f64,
    on: Date,
) -> AnyInstrument {
    AnyInstrument::FxForward(FxForward::new(base, quote, amount, rate, on))
}

// --- 1. Mark the market --------------------------------------------------------
// An FX forward reads three things: the spot, and one discount curve per
// currency. Each recipe turns its overnight-swap sheet into the curve that
// discounts cash collateralised in that currency (SOFR for USD, €STR for EUR,
// SONIA for GBP). The spots go in as quoted, units of quote per one base.
fn mark_the_market(c: &Ccys) -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(c.usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(c.eur, &quote_sheet(&[EUR_CLOSE])?)?
        .with_recipe_quotes(c.gbp, &quote_sheet(&[GBP_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?);
    let held: Vec<String> = market
        .contents()
        .into_iter()
        .filter(|(role, _)| *role == "discount" || *role == "fx")
        .map(|(_, key)| key)
        .collect();
    println!("market holds: {held:?}");
    Ok(market)
}

// --- 2. Spot settles on the spot date ------------------------------------------
// The 1.1437 on the screen buys euros delivered on the spot date, two TARGET and
// New York business days after Monday 2 November: Wednesday 4 November. The
// rate for an exchange today (the "today rate" a valuation starts from) is
// that spot carried back two days through both curves: S_0 = S_spot x
// P_USD(spot) / P_EUR(spot). With dollar rates above euro rates, today's rate is
// about a pip below the spot.
fn spot_settlement(market: &MarketContext, c: &Ccys) -> Result<f64> {
    let pair = CurrencyPair::new(c.eur, c.usd);
    let settles = market.fx_settlement(pair).expect("a dated spot quote");
    let today = market.fx_rate_today(pair, c.eur, c.usd)?;
    let p_usd_spot = market.discount_factor(c.usd, c.usd, settles)?;
    let p_eur_spot = market.discount_factor(c.eur, c.eur, settles)?;
    println!("spot {} settles {settles}; today's rate {today:.8}", spot());
    assert_eq!(settles, date(2026, 11, 4), "T+2 on TARGET and New York");
    assert!((today - spot() * p_usd_spot / p_eur_spot).abs() < 1e-12);
    Ok(today)
}

// --- 3. The outright by covered interest parity --------------------------------
// A dealer can deliver euros on the value date two ways: buy them forward, or
// buy them today, deposit them in euros and fund the dollars in dollars. Both
// must cost the same, so F = S_0 x P_EUR(T) / P_USD(T). The forward points are
// F - S_spot in pips. Dollars yield more than euros here, so euros trade at a
// forward premium (positive points): the euro holder is paid for the carry
// they give up.
fn outright(market: &MarketContext, c: &Ccys, today: f64) -> Result<f64> {
    let p_usd = market.discount_factor(c.usd, c.usd, VALUE_DATE)?;
    let p_eur = market.discount_factor(c.eur, c.eur, VALUE_DATE)?;
    let forward = today * p_eur / p_usd;
    let points = (forward - spot()) * 1e4;
    println!(
        "6M outright {forward:.6} = spot {} + {points:.2} points",
        spot()
    );
    assert_eq!(
        forward > spot(),
        p_eur > p_usd,
        "the lower-yielding currency trades at a premium"
    );
    Ok(forward)
}

// --- 4. Value an off-market forward --------------------------------------------
// Long 25 million euros at 1.1580: on the value date the desk receives the
// euros and pays 1.1580 dollars each. Marked against the market forward, it is
// worth (F - K) x N dollars on the value date, discounted on the dollar curve.
// The contract rate is above the forward, so the buyer is under water. Struck at
// the forward the trade is worth nothing (that is what "the forward" means),
// and the counterparty, short the same euros, holds the value with the sign
// turned.
fn off_market(market: &MarketContext, c: &Ccys, forward: f64) -> Result<AnyInstrument> {
    let value_date = VALUE_DATE;
    let bought = forward_contract(c.eur, c.usd, NOTIONAL, CONTRACT_RATE, value_date);
    let sold = forward_contract(c.eur, c.usd, -NOTIONAL, CONTRACT_RATE, value_date);
    let at_forward = forward_contract(c.eur, c.usd, NOTIONAL, forward, value_date);
    let npv = bought.npv(market)?;
    let p_usd = market.discount_factor(c.usd, c.usd, value_date)?;
    let by_parity = (forward - CONTRACT_RATE) * NOTIONAL * p_usd;
    println!("long EUR 25m at {CONTRACT_RATE}: {npv:.2} USD (by parity {by_parity:.2})");
    assert!((npv - by_parity).abs() < 1e-6 * NOTIONAL);
    assert!(
        at_forward.npv(market)?.abs() < 1e-6 * NOTIONAL,
        "struck at the forward, worth nothing"
    );
    assert!(
        (sold.npv(market)? + npv).abs() < 1e-9 * NOTIONAL,
        "the seller holds minus the buyer"
    );
    Ok(bought)
}

// --- 5. FX delta and a spot move -----------------------------------------------
// FX delta is the dollar P&L per unit move in EUR/USD: for a forward, the euro
// notional discounted from the value date back to spot on the euro curve,
// expressed in dollars. DV01 is what one basis point on the curves makes. A
// forward is linear in the spot, so a 1% move in EUR/USD makes exactly
// delta x spot x 1%: there is no gamma to explain.
fn fx_delta_and_spot_move(market: &MarketContext, bought: AnyInstrument) -> Result<()> {
    let as_of = MARKET_DATE;
    let book = Book::new()
        .add("EURUSD-6M-FWD", bought, 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[NPV, FX_DELTA, DV01], as_of)?);
    println!("{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let delta = (0..report.len())
        .find(|&i| measures[i] == "FX_DELTA")
        .map(|i| values[i])
        .expect("an FX_DELTA row");
    let up = book.under(
        &Scenario::new("EUR/USD +1%").shift("fx(EUR/USD)".parse::<helixrs::Selector>()?, 0.01),
        as_of,
    )?;
    let pnl = up.npv(as_of)? - book.npv(as_of)?;
    println!(
        "EUR/USD +1%: P&L {pnl:.2} against delta x spot x 1% = {:.2}",
        delta * spot() * 0.01
    );
    assert!(
        0.0 < delta && delta < NOTIONAL,
        "long euros: positive delta, less than the undiscounted notional"
    );
    assert!(
        (pnl - delta * spot() * 0.01).abs() <= 1e-6 * pnl.abs(),
        "linear in the spot"
    );
    Ok(())
}

// --- 6. A cross through USD ----------------------------------------------------
// GBP/EUR is quoted on no screen in this market; dealers make it out of the
// two dollar pairs, GBP/USD divided by EUR/USD. The market triangulates it the
// same way, so a sterling-euro forward values with no rate of its own: its
// outright is the GBP/USD forward over the EUR/USD forward, and it values in
// its quote currency, euros, on the euro curve.
fn cross_through_usd(market: &MarketContext, c: &Ccys, forward: f64) -> Result<()> {
    let value_date = VALUE_DATE;
    let cross = forward_contract(c.gbp, c.eur, 10_000_000.0, 1.1420, value_date);
    let p_gbp = market.discount_factor(c.gbp, c.gbp, value_date)?;
    let p_usd = market.discount_factor(c.usd, c.usd, value_date)?;
    let p_eur = market.discount_factor(c.eur, c.eur, value_date)?;
    let gbpusd =
        market.fx_rate_today(CurrencyPair::new(c.gbp, c.usd), c.gbp, c.usd)? * p_gbp / p_usd;
    let cross_forward = gbpusd / forward;
    let cross_npv = cross.npv(market)?;
    println!("GBP/EUR 6M outright {cross_forward:.6}; long GBP 10m at 1.1420: {cross_npv:.2} EUR");
    assert!(
        (cross_npv - (cross_forward - 1.1420) * 10_000_000.0 * p_eur).abs() < 1e-6 * 10_000_000.0
    );
    Ok(())
}

// --- 7. A forward that has settled ---------------------------------------------
// A forward struck in August for value on Friday 30 October exchanged its
// currencies last week. What it made or lost is cash now, not a mark, so the
// trade itself is worth nothing at this close.
fn settled(market: &MarketContext, c: &Ccys) -> Result<()> {
    let settled = forward_contract(c.eur, c.usd, NOTIONAL, 1.1690, date(2026, 10, 30));
    println!("settled 30 October: {:.2}", settled.npv(market)?);
    assert_eq!(settled.npv(market)?, 0.0);
    Ok(())
}

fn main() -> Result<()> {
    let c = Ccys {
        usd: Currency::USD,
        eur: Currency::EUR,
        gbp: Currency::GBP,
    };
    let market = mark_the_market(&c)?;
    let today = spot_settlement(&market, &c)?;
    let forward = outright(&market, &c, today)?;
    let bought = off_market(&market, &c, forward)?;
    fx_delta_and_spot_move(&market, bought)?;
    cross_through_usd(&market, &c, forward)?;
    settled(&market, &c)
}
