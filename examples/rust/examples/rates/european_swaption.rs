//! A 1Y5Y SOFR European swaption at the 2 November 2026 close, in six steps —
//! the Rust twin of `examples/python/rates/european_swaption.py`, step for step
//! on the same verbs.
//!
//! What it is: a European swaption is the right, on one expiry date, to enter a
//! swap at a fixed rate agreed today. A payer swaption is the right to pay
//! fixed (a call on the swap rate: worth most when rates rise); a receiver
//! swaption is the right to receive fixed (a put on the swap rate). A "1Y5Y"
//! expires in one year into a swap that then runs five years.
//!
//! Convention: USD swaptions are now written on SOFR OIS: at expiry the holder
//! enters the USD-SOFR-OIS swap (annual fixed on Act/360 against compounded
//! SOFR) starting two New York business days later. The market quotes normal
//! (basis-point) vols on an expiry x tenor grid and prices with Bachelier on
//! the forward swap rate, times the forward annuity. Settlement is physical
//! unless the trade says cash (par-yield annuity).
//!
//! What it shows:
//!  1. a USD market marked from the close, carrying a normal swaption grid;
//!  2. the forward swap rate, and at the money a payer and a receiver cost the
//!     same;
//!  3. put-call parity: payer - receiver is the forward swap, at any strike;
//!  4. a higher strike cheapens the payer; more vol raises both sides by the
//!     same amount;
//!  5. the implied vol of the option's own premium reprices it on a flat
//!     surface;
//!  6. the same option under Hull-White, and cash-settled.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The swaption vol grid and the Hull-White parameters below are
//! made-up data for illustration, not a market record; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example rates-european_swaption

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Currency, EuropeanSwaption, MarketContext, RateVolSurface, Side, SwaptionEngine,
    SwaptionSettlement, SwaptionUnderlying, Termination, VolConvention, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: normal swaption vols,
// one row per option expiry (years), one column per swap tenor (years).
const EXPIRIES: [f64; 4] = [0.5, 1.0, 2.0, 5.0];
const TENORS: [f64; 3] = [2.0, 5.0, 10.0];
const VOLS: [[f64; 3]; 4] = [
    [0.0102, 0.0098, 0.0093],
    [0.0106, 0.0101, 0.0095],
    [0.0108, 0.0103, 0.0097],
    [0.0104, 0.0100, 0.0094],
];
// Hull-White one-factor parameters: mean reversion and short-rate vol.
const HW_MEAN_REVERSION: f64 = 0.03;
const HW_SIGMA: f64 = 0.0095;

const NOTIONAL: f64 = 30e6;
/// One year from the close.
const EXPIRY: Date = date(2027, 11, 2);

/// The grid with every vol replaced by `cell(vol)`.
fn grid(cell: impl Fn(f64) -> f64) -> Result<RateVolSurface> {
    let rows: Vec<Vec<f64>> = VOLS
        .iter()
        .map(|row| row.iter().map(|&v| cell(v)).collect())
        .collect();
    Ok(RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &rows,
        VolConvention::Normal,
    )?)
}

/// The 1Y5Y SOFR swap the option delivers, at `rate`.
fn forward_swap(rate: f64, side: Side) -> Result<AnyInstrument> {
    Ok(template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("1Y5Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()?)
}

/// A European `kind` swaption into the 1Y5Y swap struck at `strike`.
fn swaption(
    strike: f64,
    kind: Side,
    engine: SwaptionEngine,
    settlement: SwaptionSettlement,
) -> Result<AnyInstrument> {
    let AnyInstrument::Ois(swap) = forward_swap(strike, kind)? else {
        unreachable!("a SOFR swap is an overnight indexed swap")
    };
    let option = EuropeanSwaption::new(SwaptionUnderlying::Ois(swap), EXPIRY, strike, kind)?
        .with_engine(engine)
        .with_settlement(settlement);
    Ok(AnyInstrument::from(option))
}

/// The physical swaption priced off the grid.
fn vanilla(strike: f64, kind: Side) -> Result<AnyInstrument> {
    swaption(
        strike,
        kind,
        SwaptionEngine::Surface,
        SwaptionSettlement::Physical,
    )
}

// --- 1. Mark the market and pin the swaption vols ------------------------------
// The SOFR curve both projects and discounts. The vol grid is pinned under the
// currency; a swaption reads it at its own expiry and its underlying's tenor.
// Normal vols are in rate units: 0.0101 is 101bp a year, the standard deviation
// of the swap rate's annual move. The Hull-White model sits beside it for the
// step that prices under a model rather than off the grid.
fn mark_the_market() -> Result<MarketContext> {
    let usd = Currency::USD;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_swaption_vols(usd, grid(|v| v)?)
        .with_hull_white(usd, HW_MEAN_REVERSION, HW_SIGMA);
    let vols = market
        .swaption_vols(usd)
        .expect("a pinned swaption surface");
    println!(
        "1Y x 5Y grid vol {:.1}bp",
        vols.view::<f64>().vol(1.0, 5.0) * 1e4
    );
    Ok(market)
}

// --- 2. The forward, and the at-the-money straddle ------------------------------
// The forward swap rate is the par rate of the swap the option delivers. Struck
// there, the payer and the receiver are the same distance from the money, and
// under the Bachelier formula (symmetric in the rate) they cost the same: the
// pair is the ATM straddle a desk quotes in premium.
fn at_the_money(market: &MarketContext) -> Result<(f64, f64, f64)> {
    let forward = forward_swap(0.0, Side::Payer)?.par_rate(market)?;
    let payer = vanilla(forward, Side::Payer)?.npv(market)?;
    let receiver = vanilla(forward, Side::Receiver)?.npv(market)?;
    let dates = forward_swap(forward, Side::Payer)?.contract_dates();
    println!(
        "forward {:.5}%; swap {} to {}",
        forward * 100.0,
        dates[0].1,
        dates[1].1
    );
    println!("ATM payer {payer:.2}   ATM receiver {receiver:.2}");
    assert!(
        forward_swap(forward, Side::Payer)?.npv(market)?.abs() < 1e-6,
        "the forward swap at par is worth nothing"
    );
    assert!((payer - receiver).abs() < 1e-6 && payer > 0.0);
    Ok((forward, payer, receiver))
}

// --- 3. Put-call parity -----------------------------------------------------------
// Long a payer and short a receiver at one strike exercises one way or the
// other in every state, so together they are the forward payer swap at that
// strike. That holds whatever the vol: it is a statement about payoffs.
fn parity(market: &MarketContext) -> Result<()> {
    for strike in [0.0325, 0.0425] {
        let gap = vanilla(strike, Side::Payer)?.npv(market)?
            - vanilla(strike, Side::Receiver)?.npv(market)?;
        let swap = forward_swap(strike, Side::Payer)?.npv(market)?;
        println!(
            "K {:.2}%: payer - receiver {gap:.2}   forward swap {swap:.2}",
            strike * 100.0
        );
        assert!((gap - swap).abs() < 1e-6, "payer - receiver = forward swap");
    }
    Ok(())
}

// --- 4. Strike and vol ------------------------------------------------------------
// A higher strike means paying more fixed on exercise: the payer cheapens and
// the receiver gains. One basis point more vol everywhere makes both rights
// worth more, by the same amount (the difference is a swap, which has no vega).
fn strike_and_vol(market: &MarketContext, forward: f64, payer: f64, receiver: f64) -> Result<()> {
    let ladder = [-0.0050, 0.0, 0.0050]
        .iter()
        .map(|s| Ok(vanilla(forward + s, Side::Payer)?.npv(market)?))
        .collect::<Result<Vec<f64>>>()?;
    let bumped = market
        .clone()
        .with_swaption_vols(Currency::USD, grid(|v| v + 0.0001)?);
    let payer_vega = vanilla(forward, Side::Payer)?.npv(&bumped)? - payer;
    let receiver_vega = vanilla(forward, Side::Receiver)?.npv(&bumped)? - receiver;
    println!("payer at ATM -50bp / ATM / +50bp: {ladder:.0?}");
    println!("+1bp vol: payer {payer_vega:.2}  receiver {receiver_vega:.2}");
    assert!(
        ladder[0] > ladder[1] && ladder[1] > ladder[2],
        "a higher strike cheapens the payer"
    );
    assert!(payer_vega > 0.0 && (payer_vega - receiver_vega).abs() < 1e-6);
    Ok(())
}

// --- 5. The implied vol of a premium ---------------------------------------------
// Brokers quote premium; desks think in vol. The implied vol is the one flat
// normal vol at which the formula gives back the premium. Pin a flat grid at
// that vol and the option reprices to the same premium: the round trip a
// desk uses to read any quoted premium as a vol.
fn implied(market: &MarketContext, forward: f64, payer: f64) -> Result<()> {
    let option = vanilla(forward, Side::Payer)?;
    let implied = option.implied_vol(market, Some(payer))?;
    let flat = market
        .clone()
        .with_swaption_vols(Currency::USD, grid(|_| implied)?);
    println!("implied normal vol {:.2}bp", implied * 1e4);
    assert!(
        (option.npv(&flat)? - payer).abs() < 1e-4,
        "the implied vol reprices"
    );
    Ok(())
}

// --- 6. Under Hull-White, and cash-settled --------------------------------------
// Hull-White prices the same contract from a short-rate model (exactly, by
// Jamshidian's decomposition) instead of off the quoted grid; the number moves
// with the model's parameters, but parity, a statement about payoffs, holds
// under the model too. A cash-settled swaption pays the swap's value at a
// par-yield annuity instead of delivering the swap: a different payoff, so a
// different (here close) price.
fn model_and_settlement(market: &MarketContext, forward: f64) -> Result<()> {
    let hw = |strike: f64, kind: Side| -> Result<f64> {
        Ok(swaption(
            strike,
            kind,
            SwaptionEngine::HullWhite,
            SwaptionSettlement::Physical,
        )?
        .npv(market)?)
    };
    let hw_gap = hw(0.0425, Side::Payer)? - hw(0.0425, Side::Receiver)?;
    let cash = swaption(
        forward,
        Side::Payer,
        SwaptionEngine::Surface,
        SwaptionSettlement::Cash,
    )?
    .npv(market)?;
    println!("Hull-White ATM payer {:.2}", hw(forward, Side::Payer)?);
    println!("cash-settled ATM payer {cash:.2}");
    assert!(
        (hw_gap - forward_swap(0.0425, Side::Payer)?.npv(market)?).abs() < 1e-6,
        "parity under the model"
    );
    assert!(cash > 0.0);
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let (forward, payer, receiver) = at_the_money(&market)?;
    parity(&market)?;
    strike_and_vol(&market, forward, payer, receiver)?;
    implied(&market, forward, payer)?;
    model_and_settlement(&market, forward)
}
