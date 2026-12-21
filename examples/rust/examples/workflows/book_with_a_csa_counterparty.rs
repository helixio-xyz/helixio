//! Book a USD swap facing a counterparty whose CSA posts EUR collateral — the
//! Rust twin of `examples/python/workflows/book_with_a_csa_counterparty.py`,
//! step for step on the same verbs.
//!
//! What it is: a collateralised trade is discounted at the rate its collateral
//! earns. When a counterparty's credit support annex (CSA) has it post EUR cash
//! against a USD trade, the USD cash flows are funded through EUR collateral, so
//! they discount on a USD curve built through the FX swap and cross-currency
//! basis markets: USD collateralised in EUR. The trade terms are the same as
//! against any other counterparty; who it faces changes its value.
//!
//! Convention: USD SOFR OIS terms. A counterparty master names each
//! counterparty's CSA by the overnight index of the collateral it posts (EUR
//! cash earns €STR). The USD-under-EUR curve is read off EUR under USD, the one
//! curve the EUR/USD collateral market is solved as, from EUR/USD FX swaps
//! quoted as outrights in USD per EUR and €STR/SOFR cross-currency basis swaps,
//! on top of the SOFR and €STR curves and the EUR/USD spot.
//!
//! What it shows:
//!   1. one market: the SOFR and EUR closes, the spot, and the cross sheet that
//!      builds the USD-under-EUR curve;
//!   2. the counterparty master on the market, and a counterparty looked up;
//!   3. the same draft booked under the default USD CSA and facing the
//!      counterparty: the second discounts on USD-CSA-EUR;
//!   4. the projection is the same, the discounting is not: the values differ,
//!      and each trade's rows add up to its own value;
//!   5. struck at par facing the counterparty, the trade is worth nothing, at a
//!      par rate a fraction of a basis point from the USD CSA's;
//!   6. payer and receiver mirror each other under the same CSA.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE` and `FX_SPOTS` (made-up closes) from
//! the shared market in `src/lib.rs`. The FX swap and basis quotes, the
//! counterparty master and the trade terms below are made up for illustration,
//! not a market record.
//!
//! Run:  cargo run -p helixio-examples --example workflows-book_with_a_csa_counterparty

use helixrs::Result;
use std::collections::HashMap;

use helixio_examples::{
    EUR_CLOSE, FX_SPOTS, MARKET_DATE, PARTIES, Sheet, USD_SOFR_CLOSE, fx_rates, quote_sheet,
};
use helixrs::{
    AnyInstrument, CollateralSpec, Counterparties, Counterparty, CsaSpec, Currency, MarketContext,
    Side, Termination, market_data_needs, template,
};

// Made-up data for illustration, not a market record: EUR/USD FX swaps as
// outrights in USD per EUR, and €STR/SOFR basis spreads on the EUR leg.
const CROSS: Sheet = &[
    ("EUR-USD-FXSWAP", "3M", 1.14800),
    ("EUR-USD-FXSWAP", "6M", 1.15195),
    ("EUR-USD-FXSWAP", "1Y", 1.15932),
    ("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0011),
    ("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0014),
    ("EUR-USD-ESTR-SOFR-BASIS", "10Y", -0.0013),
];
// Made-up counterparty master: Example Counterparty Bank, under the acronym
// EXCPTY, posts EUR cash.
const ACRONYM: &str = "EXCPTY";
// Made-up trade terms: receive 3.70% for four years on 35 million.
const NOTIONAL: f64 = 35_000_000.0;
const FIXED_RATE: f64 = 0.0370;

/// The trade's market-data needs, by role.
fn needs(trade: &AnyInstrument) -> Result<HashMap<String, String>> {
    Ok(market_data_needs(trade)?.needs().into_iter().collect())
}

fn rows_add_up(trade: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let total: f64 = trade.cashflow_records(market)?["pv"]
        .numbers()
        .expect("numbers")
        .iter()
        .sum();
    assert!((total - trade.npv(market)?).abs() < 1e-6);
    Ok(())
}

// --- 1. Mark the market --------------------------------------------------------
// The USD and EUR recipes build their own collateral curves first; the spot
// links the two currencies; the cross sheet then builds the curve USD cash
// flows discount on when the collateral is EUR. The order matters: the
// cross-currency curve is solved on the curves already marked.
fn mark_the_market() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?)
        .with_recipe_quotes(
            &"USD-CSA-EUR".parse::<CollateralSpec>()?,
            &quote_sheet(&[CROSS])?,
        )?;
    for (role, key) in market.contents() {
        println!("  {role:<11} {key}");
    }
    Ok(market)
}

// --- 2. The counterparty master ---------------------------------------------------
// Who posts what lives in the counterparty master, not on the trade: put it on
// the market once, and every trade booked facing a counterparty reads its CSA
// from there. A counterparty the master does not hold is simply absent.
fn the_master(market: MarketContext) -> (MarketContext, Counterparty) {
    let market = market.with_counterparties(
        Counterparties::new().with(Counterparty::new(ACRONYM, CsaSpec::new("EUR-ESTR"))),
    );
    let counterparty = market.try_counterparty(ACRONYM).cloned();
    println!(
        "{ACRONYM} ({}) is in the master: {}",
        PARTIES[1],
        counterparty.is_some()
    );
    assert!(market.try_counterparty("NOBODY").is_none());
    (
        market,
        counterparty.expect("the counterparty is in the master"),
    )
}

// --- 3. One draft, two counterparties ----------------------------------------------
// The draft holds the economic terms. Built as it stands it takes the
// template's default, a USD CSA, discounting on SOFR; built facing the
// counterparty it discounts on the USD-under-EUR curve.
fn two_counterparties(counterparty: &Counterparty) -> Result<(AnyInstrument, AnyInstrument)> {
    let draft = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("4Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(FIXED_RATE);
    let usd_csa = draft.clone().build()?;
    let facing = draft.with_counterparty(counterparty).build()?;
    let (usd_needs, facing_needs) = (needs(&usd_csa)?, needs(&facing)?);
    println!(
        "USD CSA discounts on {}; facing {ACRONYM} on {}",
        usd_needs["discount"], facing_needs["discount"]
    );
    assert!(usd_needs["discount"] == "USD" && facing_needs["discount"] == "USD-CSA-EUR");
    assert_eq!(
        usd_needs["projection"], facing_needs["projection"],
        "SOFR is projected off the same curve"
    );
    Ok((usd_csa, facing))
}

// --- 4. What the CSA changes ---------------------------------------------------
// Same coupons, same projected SOFR, different discount factors: the two
// values differ by the funding the collateral implies. Each trade's rows
// still add up to its own value.
fn what_changes(
    usd_csa: &AnyInstrument,
    facing: &AnyInstrument,
    market: &MarketContext,
) -> Result<f64> {
    let (usd_value, facing_value) = (usd_csa.npv(market)?, facing.npv(market)?);
    println!("npv under a USD CSA {usd_value:.2}; facing {ACRONYM} {facing_value:.2}");
    assert!((usd_value - facing_value).abs() > 0.0);
    rows_add_up(usd_csa, market)?;
    rows_add_up(facing, market)?;
    Ok(facing_value)
}

// --- 5. Struck at par facing the counterparty ----------------------------------------
// The fair rate is struck on the curve the trade discounts on, so a trade
// struck at par facing the counterparty is worth nothing there. Its par rate
// sits a fraction of a basis point from the USD CSA's: the projection fixes
// the floating leg, and the discounting only reweights the periods.
fn at_par(
    counterparty: &Counterparty,
    usd_csa: &AnyInstrument,
    market: &MarketContext,
) -> Result<()> {
    let fair = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("4Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_counterparty(counterparty)
        .at_par(market)?;
    let (fair_rate, usd_rate) = (fair.par_rate(market)?, usd_csa.par_rate(market)?);
    println!(
        "par facing {ACRONYM} {:.6}%; par under a USD CSA {:.6}%",
        fair_rate * 100.0,
        usd_rate * 100.0
    );
    assert!(fair.npv(market)?.abs() < 1e-6);
    assert!(fair_rate != usd_rate && (fair_rate - usd_rate).abs() < 1e-4);
    Ok(())
}

// --- 6. Payer and receiver ---------------------------------------------------------
// The other side of the same trade, facing the same counterparty, is the
// same value with the sign turned.
fn payer_and_receiver(
    counterparty: &Counterparty,
    facing_value: f64,
    market: &MarketContext,
) -> Result<()> {
    let payer = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("4Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(FIXED_RATE)
        .with_side(Side::Payer)
        .with_counterparty(counterparty)
        .build()?;
    let payer_value = payer.npv(market)?;
    println!("receiver {facing_value:.2}; payer {payer_value:.2}");
    assert!((payer_value + facing_value).abs() < 1e-6);
    Ok(())
}

fn main() -> Result<()> {
    let (market, counterparty) = the_master(mark_the_market()?);
    let (usd_csa, facing) = two_counterparties(&counterparty)?;
    let facing_value = what_changes(&usd_csa, &facing, &market)?;
    at_par(&counterparty, &usd_csa, &market)?;
    payer_and_receiver(&counterparty, facing_value, &market)
}
