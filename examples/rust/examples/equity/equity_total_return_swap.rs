//! Equity total return swaps, on one name and on a basket, at the 2 November
//! 2026 close — the Rust twin of
//! `examples/python/equity/equity_total_return_swap.py`, step for step on the
//! same verbs.
//!
//! What it is: a swap passing the whole return of shares (price moves plus
//! dividends) against a funding leg, interest on what the shares cost. The
//! receiver is long the shares synthetically, financed by the dealer.
//!
//! Convention: the swap resets periodically, settling the period's price
//! return and dividends; the funding leg pays a fixed rate, or SOFR plus a
//! margin, Act/360 on the notional at the period's start price. Between resets
//! it is worth the period under way: shares at spot against the start price,
//! plus dividends gone ex (`DIV-<name>` fixings), less funding accrued.
//!
//! What it shows: 1. a market with the SOFR prints and two spots; 2. the
//! receiver on fixed funding by formula; 3. payer = −receiver; 4. a dividend in
//! the period counts, one before it does not; 5. delta one; 6. SOFR funding,
//! the margin linear; 7. a basket.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS`
//! (synthetic) from the shared market in `src/lib.rs`. NWND
//! and HLCN (fictional), their spots and dividends are made-up data for
//! illustration, not a market record; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example equity-equity_total_return_swap

use helixio_examples::{
    MARKET_DATE, Prints, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet,
};
use helixrs::Result;
use helixrs::{AnyInstrument, Currency, EquityTotalReturnSwap, MarketContext, TotalReturnSide};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: the two spots at the
// close, and NWND's dividends: 0.55 a share gone ex on 28 October (in the
// current period) and 0.50 on 7 August (before it).
const NWND_SPOT: f64 = 84.50;
const HLCN_SPOT: f64 = 212.00;
const DIV_IN_PERIOD: Prints = &[("DIV-NWND", date(2026, 10, 28), 0.55)];
const DIV_BEFORE: Prints = &[("DIV-NWND", date(2026, 8, 7), 0.50)];
// Made-up trade terms: 20,000 NWND from 81.20, quarterly resets from Monday
// 19 October 2026, funded at 4.10% fixed.
const QUANTITY: f64 = 20_000.0;
const INITIAL: f64 = 81.20;
const RESETS: [Date; 4] = [
    date(2026, 10, 19),
    date(2027, 1, 19),
    date(2027, 4, 19),
    date(2027, 7, 19),
];
const FUNDING: f64 = 0.0410;

fn resets() -> Vec<Date> {
    RESETS.to_vec()
}

/// Act/360, start of period to the close.
fn elapsed() -> f64 {
    f64::from((MARKET_DATE - RESETS[0]).get_days()) / 360.0
}

/// How the funding leg is paid.
enum Funding {
    /// A fixed rate: zero gearing on the index, the rate as margin.
    Fixed(f64),
    /// SOFR compounded, plus a margin.
    Sofr(f64),
}

/// The swap with its funding set and its side chosen.
fn funded(swap: EquityTotalReturnSwap, funding: &Funding, side: TotalReturnSide) -> AnyInstrument {
    let mut swap = swap.with_side(side);
    match *funding {
        Funding::Fixed(rate) => {
            swap.funding_margin = rate;
            swap.funding_gearing = 0.0;
        }
        Funding::Sofr(margin) => {
            swap.funding_index = Some("USD-SOFR".to_owned());
            swap.funding_margin = margin;
            swap.funding_gearing = 1.0;
        }
    }
    AnyInstrument::from(swap)
}

/// The total return on the NWND position.
fn swap(usd: Currency, funding: &Funding, side: TotalReturnSide) -> Result<AnyInstrument> {
    let terms = EquityTotalReturnSwap::new("NWND", usd, QUANTITY, INITIAL, resets())?;
    Ok(funded(terms, funding, side))
}

/// The Python package's `equity_basket_total_return_swap`: one swap on
/// several `(name, quantity, initial_price)` constituents.
fn equity_basket_total_return_swap(
    constituents: &[(&str, f64, f64)],
    usd: Currency,
    funding: &Funding,
) -> Result<AnyInstrument> {
    let owned = constituents
        .iter()
        .map(|&(n, q, p)| (n.to_owned(), q, p))
        .collect();
    Ok(funded(
        EquityTotalReturnSwap::basket(owned, usd, resets())?,
        funding,
        TotalReturnSide::Receiver,
    ))
}

/// The USD close and SOFR prints with the two spots (NWND at `nwnd`).
fn marked(usd: Currency, nwnd: f64) -> Result<MarketContext> {
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_equity_spot("NWND", nwnd)?
        .with_equity_spot("HLCN", HLCN_SPOT)?)
}

// --- 1. Mark the market --------------------------------------------------------
// The swap reads the share's spot and, for floating funding, the SOFR prints
// accrued so far in the period: what has accrued is known, so no forecast
// enters. Spots are pinned under the share's name.
fn mark_the_market(usd: Currency) -> Result<MarketContext> {
    let market = marked(usd, NWND_SPOT)?;
    println!("market holds: {:?}", market.contents());
    Ok(market)
}

// --- 2. The receiver on fixed funding ------------------------------------------
// The period began on 19 October at 81.20 a share. Since then NWND has risen to
// 84.50, and the receiver has owed 4.10% Act/360 on 20,000 x 81.20 for the 14
// days accrued. The value is the gain less that funding, undiscounted: both
// are settled amounts accrued to date.
fn receiver_on_fixed(market: &MarketContext, usd: Currency) -> Result<f64> {
    let receiver = swap(usd, &Funding::Fixed(FUNDING), TotalReturnSide::Receiver)?.npv(market)?;
    let by_formula = QUANTITY * (NWND_SPOT - INITIAL) - QUANTITY * INITIAL * FUNDING * elapsed();
    println!("receiver {receiver:.2} USD (by formula {by_formula:.2})");
    assert!((receiver - by_formula).abs() < 1e-9);
    Ok(receiver)
}

// --- 3. The payer --------------------------------------------------------------
// The dealer's side: paying the total return, receiving the funding.
fn the_payer(market: &MarketContext, usd: Currency, receiver: f64) -> Result<()> {
    let payer = swap(usd, &Funding::Fixed(FUNDING), TotalReturnSide::Payer)?.npv(market)?;
    println!("payer {payer:.2} USD");
    assert!((payer + receiver).abs() < f64::EPSILON * receiver.abs());
    Ok(())
}

// --- 4. Dividends --------------------------------------------------------------
// A dividend gone ex in the period belongs to the total return: the receiver
// is owed 0.55 on each of its 20,000 shares. A dividend gone ex before the
// period began was settled at an earlier reset, so it adds nothing now.
fn dividends(market: &MarketContext, usd: Currency, receiver: f64) -> Result<()> {
    let fixed = swap(usd, &Funding::Fixed(FUNDING), TotalReturnSide::Receiver)?;
    let with_div = fixed.npv(
        &market
            .clone()
            .with_fixings(fixings(&[USD_SOFR_PRINTS, DIV_IN_PERIOD])?),
    )?;
    let before = fixed.npv(
        &market
            .clone()
            .with_fixings(fixings(&[USD_SOFR_PRINTS, DIV_BEFORE])?),
    )?;
    println!("with the 28 October dividend {with_div:.2}; with the 7 August one {before:.2}");
    assert!((with_div - (receiver + QUANTITY * DIV_IN_PERIOD[0].2)).abs() < 1e-9);
    assert!((before - receiver).abs() < f64::EPSILON * receiver.abs());
    Ok(())
}

// --- 5. Delta one --------------------------------------------------------------
// A total return swap is the shares, synthetically: a dollar on NWND is
// 20,000 dollars on the swap, exactly, with no convexity.
fn delta_one(usd: Currency, receiver: f64) -> Result<()> {
    let up = swap(usd, &Funding::Fixed(FUNDING), TotalReturnSide::Receiver)?
        .npv(&marked(usd, NWND_SPOT + 1.0)?)?;
    println!("NWND +1.00: {:.2} USD", up - receiver);
    assert!(((up - receiver) - QUANTITY).abs() < 1e-6);
    Ok(())
}

// --- 6. SOFR funding -----------------------------------------------------------
// Most TRS fund on an overnight index plus a margin: here SOFR + 60bp,
// compounded over the period from the published prints. Whatever SOFR did, a
// tenth of a point more margin costs 0.10% Act/360 on the notional for the
// days accrued. And with neither index nor margin (gearing nought), the swap
// is the price return alone.
fn sofr_funding(market: &MarketContext, usd: Currency) -> Result<()> {
    let sofr = swap(usd, &Funding::Sofr(0.0060), TotalReturnSide::Receiver)?.npv(market)?;
    let wider = swap(usd, &Funding::Sofr(0.0070), TotalReturnSide::Receiver)?.npv(market)?;
    let unfunded = swap(usd, &Funding::Fixed(0.0), TotalReturnSide::Receiver)?.npv(market)?;
    println!("SOFR + 60bp {sofr:.2}; + 70bp {wider:.2}; unfunded {unfunded:.2}");
    assert!(((sofr - wider) - QUANTITY * INITIAL * 0.0010 * elapsed()).abs() < 1e-6);
    assert!((unfunded - QUANTITY * (NWND_SPOT - INITIAL)).abs() < 1e-9);
    assert!(
        unfunded > sofr && sofr > wider,
        "funding is a cost to the receiver"
    );
    Ok(())
}

// --- 7. A basket ---------------------------------------------------------------
// One swap on 20,000 NWND from 81.20 and 4,000 HLCN from 218.40: each name
// returns on its own spot, and the funding accrues on the sum of quantity
// times start price, the cash the dealer laid out for the hedge.
fn a_basket(market: &MarketContext, usd: Currency) -> Result<()> {
    let basket = equity_basket_total_return_swap(
        &[("NWND", QUANTITY, INITIAL), ("HLCN", 4_000.0, 218.40)],
        usd,
        &Funding::Fixed(FUNDING),
    )?;
    let gains = QUANTITY * (NWND_SPOT - INITIAL) + 4_000.0 * (HLCN_SPOT - 218.40);
    let funding = (QUANTITY * INITIAL + 4_000.0 * 218.40) * FUNDING * elapsed();
    let value = basket.npv(market)?;
    println!("basket {value:.2} USD (by formula {:.2})", gains - funding);
    assert!((value - (gains - funding)).abs() < 1e-9);
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let market = mark_the_market(usd)?;
    let receiver = receiver_on_fixed(&market, usd)?;
    the_payer(&market, usd, receiver)?;
    dividends(&market, usd, receiver)?;
    delta_one(usd, receiver)?;
    sofr_funding(&market, usd)?;
    a_basket(&market, usd)
}
