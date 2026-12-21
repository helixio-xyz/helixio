//! A EUR/USD cross-currency basis swap at the 2 November 2026 close, in six
//! steps — the Rust twin of `examples/python/rates/cross_currency_swap.py`,
//! step for step on the same verbs.
//!
//! What it is: a cross-currency basis swap exchanges floating rates in two
//! currencies on notionals swapped at the start and back at the end, here
//! €STR plus a spread against SOFR flat. It is how banks fund in one currency
//! from the other, and the spread (the cross-currency basis) is the price of
//! dollars: negative when they are scarce. Under a USD CSA the euro cashflows
//! are discounted on a euro curve that this basis calibrates.
//!
//! Convention: EUR €STR against USD SOFR (the `EUR-USD-ESTR-SOFR-BASIS`
//! template). Both legs pay quarterly, Act/360, compounding their overnight
//! rates; the EUR leg is quoted (it carries the spread) and its notional is
//! fixed; the USD leg is mark-to-market: at each period start its notional
//! resets to the EUR notional at the forward FX rate, and the change is paid.
//! The notionals are exchanged at the start at the agreed FX rate. The swap
//! values in its quoted leg's currency, EUR. Python's `pays_quoted_leg=True`
//! is Rust's `reversed()`.
//!
//! What it shows:
//!   1. one market from two closes, the spot, and the basis that solves the
//!      EUR curve under USD collateral;
//!   2. the par spread reprices the 5Y basis quote, and the swap struck at it
//!      is worth nothing;
//!   3. the two sides of one trade sum to zero, both valued in EUR;
//!   4. the value leg by leg, in each leg's currency, in EUR and in USD;
//!   5. mark-to-market resets move only the USD leg;
//!   6. by hand: each leg's coupons discounted on its own curve.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE`, `FX_SPOTS` (made-up closes) and the
//! `USD_SOFR_PRINTS` and `EUR_ESTR_PRINTS` (synthetic) from the shared
//! market in `src/lib.rs`, plus EUR/USD basis quotes held in this file.
//!
//! Run:  cargo run -p helixio-examples --example rates-cross_currency_swap

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::BTreeSet;

use helixio_examples::{
    EUR_CLOSE, EUR_ESTR_PRINTS, FX_SPOTS, MARKET_DATE, Sheet, USD_SOFR_CLOSE, USD_SOFR_PRINTS,
    fixings, fx_rates, quote_sheet,
};
use helixrs::statics::templates::xccy::XccySwapTemplate;
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, CrossCurrencySwap, Currency, CurrencyPair,
    Direction, Leg, MarketContext, Records, template,
};

// Made-up data for illustration, not a market record: EUR/USD cross-currency
// basis, the spread on €STR against SOFR flat, by tenor. Negative: euro
// holders pay up to borrow dollars.
const BASIS: Sheet = &[
    ("EUR-USD-ESTR-SOFR-BASIS", "1Y", -0.0009),
    ("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0011),
    ("EUR-USD-ESTR-SOFR-BASIS", "3Y", -0.0012),
    ("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0014),
    ("EUR-USD-ESTR-SOFR-BASIS", "7Y", -0.0015),
    ("EUR-USD-ESTR-SOFR-BASIS", "10Y", -0.0015),
];

/// Five years from spot on 40 million euros, exchanged at the close's spot.
const START: Date = date(2026, 11, 4);
const END: Date = date(2031, 11, 4);
const NOTIONAL: f64 = 40e6;

fn spot() -> f64 {
    FX_SPOTS
        .iter()
        .find(|(b, q, _)| (*b, *q) == ("EUR", "USD"))
        .map(|(_, _, r)| *r)
        .expect("EUR/USD")
}

/// The swap at `spread`, receiving the quoted leg unless `pays_quoted_leg`.
fn cross_currency_swap(
    eurusd: &XccySwapTemplate,
    spread: f64,
    pays_quoted_leg: bool,
) -> Result<AnyInstrument> {
    let swap = CrossCurrencySwap::from_template(eurusd, START, END, NOTIONAL, spot(), spread)?;
    Ok(AnyInstrument::from(if pays_quoted_leg {
        swap.reversed()
    } else {
        swap
    }))
}

fn text<'r>(rows: &'r Records, name: &str) -> &'r [String] {
    rows[name].text().expect("a text column")
}

fn numbers<'r>(rows: &'r Records, name: &str) -> &'r [f64] {
    rows[name].numbers().expect("a number column")
}

// --- 1. Mark the two-currency market ------------------------------------------
// Each currency's own close builds its curves. The spot links them. The basis
// quotes then solve the one curve no single-currency sheet can: euros
// discounted under a USD CSA ("EUR-CSA-USD"), the rate euro cashflows earn
// when the collateral posted against them is dollars.
fn mark_the_market() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS, EUR_ESTR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?)
        .with_recipe_quotes(
            "USD-CSA-EUR".parse::<CollateralSpec>()?,
            &quote_sheet(&[BASIS])?,
        )?;
    let curves: Vec<_> = market
        .contents()
        .into_iter()
        .filter(|(r, _)| *r != "fixing")
        .collect();
    println!("market: {curves:?}");
    assert!(
        curves
            .iter()
            .any(|(r, k)| *r == "discount" && k == "EUR-CSA-USD")
    );
    Ok(market)
}

// --- 2. The par spread --------------------------------------------------------
// Drafted at zero spread, the swap's par spread is the margin on €STR that
// makes it worth nothing. The 5Y quote on the sheet is exactly this swap, so
// the curve gives it back. Struck there, the swap is worth nothing.
fn par_spread(eurusd: &XccySwapTemplate, market: &MarketContext) -> Result<AnyInstrument> {
    let flat = cross_currency_swap(eurusd, 0.0, false)?;
    let spread = flat.par_spread(market)?;
    let at_par = cross_currency_swap(eurusd, spread, false)?;
    println!(
        "at zero spread {:.2} EUR; par spread {:.3}bp; at par {:.6}",
        flat.npv(market)?,
        spread * 1e4,
        at_par.npv(market)?
    );
    let quote = BASIS
        .iter()
        .find(|(_, l, _)| *l == "5Y")
        .map(|(_, _, q)| *q)
        .expect("5Y");
    assert!((spread - quote).abs() < 1e-10);
    assert!(at_par.npv(market)?.abs() < 1e-6 * NOTIONAL);
    Ok(flat)
}

// --- 3. Both sides of one trade -----------------------------------------------
// By default the holder receives the quoted (EUR) leg. Paying it is the
// counterparty's side of the same swap. Both value in the quoted leg's
// currency, so the two numbers sum to zero with no conversion.
fn both_sides(
    eurusd: &XccySwapTemplate,
    flat: &AnyInstrument,
    market: &MarketContext,
) -> Result<()> {
    let other = cross_currency_swap(eurusd, 0.0, true)?;
    let (mine, theirs) = (flat.npv(market)?, other.npv(market)?);
    println!("receive EUR leg {mine:.2}; pay it {theirs:.2}");
    assert_eq!(flat.currency(), other.currency());
    assert!((mine + theirs).abs() < 1e-10 * NOTIONAL);
    Ok(())
}

// --- 4. Value by leg ----------------------------------------------------------
// One row per leg: its value in its own currency, in the swap's (EUR), and in
// a P&L currency (USD here). Conversion is at today's rate: the spot carried
// back from its spot date through each currency's discount curve under the
// swap's USD collateral. Each column sums to the swap's value in that
// currency.
fn by_leg(flat: &AnyInstrument, market: &MarketContext) -> Result<Records> {
    let usd = Currency::USD;
    let rows = flat.leg_npvs(market, Some(usd))?;
    let (side, ccy) = (text(&rows, "side"), text(&rows, "ccy"));
    let (local, npv, pnl) = (
        numbers(&rows, "npv_local"),
        numbers(&rows, "npv"),
        numbers(&rows, "npv_pnl"),
    );
    for i in 0..rows.len() {
        println!(
            "{:<8} {}  local {:>14.2}  EUR {:>14.2}  USD {:>14.2}",
            side[i], ccy[i], local[i], npv[i], pnl[i]
        );
    }
    let today = market.fx_rate_today(CurrencyPair::new(Currency::EUR, usd), usd, usd)?;
    println!("EUR/USD today {today:.6} against spot {}", spot());
    let value = flat.npv(market)?;
    assert!(side == ["pay", "receive"] && ccy == ["USD", "EUR"]);
    assert_eq!(
        text(&rows, "npv_ccy"),
        ["EUR", "EUR"],
        "values in the quoted leg's currency"
    );
    assert!((npv.iter().sum::<f64>() - value).abs() < 1e-6);
    assert!((pnl.iter().sum::<f64>() - value * today).abs() < 1e-6);
    assert!((npv[0] * today - local[0]).abs() < 1e-6);
    Ok(rows)
}

// --- 5. Mark-to-market resets -------------------------------------------------
// A resetting swap keeps the FX exposure small: each quarter the USD notional
// is reset to 40 million euros at the forward rate, and the difference is
// paid then. Its USD notional moves period by period while the EUR one does
// not. Switching the resets off books the constant-notional swap: the EUR
// leg is untouched and only the USD leg's value changes.
fn resets(
    eurusd: &XccySwapTemplate,
    flat: &AnyInstrument,
    rows: &Records,
    market: &MarketContext,
) -> Result<(AnyInstrument, Records)> {
    let resetting = flat.cashflow_records(market)?;
    let (kinds, currencies, notionals) = (
        text(&resetting, "kind"),
        text(&resetting, "currency"),
        numbers(&resetting, "notional"),
    );
    let distinct = |ccy: &str| -> BTreeSet<u64> {
        (0..resetting.len())
            .filter(|&i| currencies[i] == ccy && kinds[i] == "Overnight")
            .map(|i| notionals[i].to_bits())
            .collect()
    };
    let usd_notionals: Vec<f64> = distinct("USD").into_iter().map(f64::from_bits).collect();
    let constant = AnyInstrument::from(CrossCurrencySwap::from_template(
        &eurusd.clone().with_resetting_leg(None),
        START,
        END,
        NOTIONAL,
        spot(),
        0.0,
    )?);
    let fixed_rows = constant.leg_npvs(market, None)?;
    let (npv, fixed_npv) = (numbers(rows, "npv"), numbers(&fixed_rows, "npv"));
    println!(
        "USD notionals {:.0} .. {:.0}; resets add {:.2} EUR",
        usd_notionals.iter().copied().fold(f64::INFINITY, f64::min),
        usd_notionals
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max),
        npv[0] - fixed_npv[0]
    );
    assert!(usd_notionals.len() > 1 && distinct("EUR").len() == 1);
    assert_eq!(fixed_npv[1], npv[1], "the EUR leg is the same");
    assert!((fixed_npv[0] - npv[0]).abs() > 1.0, "the USD leg moves");
    assert!((fixed_npv.iter().sum::<f64>() - constant.npv(market)?).abs() < 1e-6);
    Ok((constant, fixed_rows))
}

// --- 6. Each leg by hand ------------------------------------------------------
// A leg is its coupons and exchanges; valuing one is discounting each on the
// curve its currency is collateralised on. The EUR leg is received and
// discounted on euros under USD collateral; the USD leg is paid and
// discounted on dollars. Each agrees with its row in the leg table.
// (The constant-notional swap is used: a resetting leg's resets are not
// among its coupons.)
fn by_hand(constant: &AnyInstrument, fixed_rows: &Records, market: &MarketContext) -> Result<()> {
    let (ccys, local) = (text(fixed_rows, "ccy"), numbers(fixed_rows, "npv_local"));
    for leg in constant.legs().expect("a swap has legs") {
        let currency = leg
            .currency()
            .expect("a leg with coupons")
            .code()
            .to_owned();
        let (direction, curve) = if currency == "EUR" {
            (Direction::Receive, "EUR-CSA-USD")
        } else {
            (Direction::Pay, "USD")
        };
        let value = Leg::new(leg.coupons().to_vec(), direction).npv_on(market, &curve.parse()?)?;
        println!("{currency} leg on discount({curve}): {value:.2}");
        let row = ccys
            .iter()
            .position(|c| *c == currency)
            .expect("a row per leg");
        assert!((value - local[row]).abs() < 1e-6);
    }
    Ok(())
}

fn main() -> Result<()> {
    let AnyTemplate::Xccy(eurusd) = template("EUR-USD-ESTR-SOFR-BASIS")? else {
        unreachable!("a cross-currency template")
    };
    let market = mark_the_market()?;
    let flat = par_spread(&eurusd, &market)?;
    both_sides(&eurusd, &flat, &market)?;
    let rows = by_leg(&flat, &market)?;
    let (constant, fixed_rows) = resets(&eurusd, &flat, &rows, &market)?;
    by_hand(&constant, &fixed_rows, &market)
}
