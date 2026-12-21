//! Caps and floors on SOFR and EURIBOR at the 2 November 2026 close, in six
//! steps — the Rust twin of `examples/python/rates/cap_floor.py`, step for step
//! on the same verbs.
//!
//! What it is: a cap is a strip of call options on a floating rate, one per
//! coupon period (each a "caplet"): a borrower paying floating buys one so that
//! no period costs more than the strike. A floor is the strip of puts (each a
//! "floorlet"): an investor receiving floating buys one so that no period pays
//! less. Each caplet pays N x tau x max(rate - K, 0) at its period end.
//!
//! Convention: USD caps today are written on compounded SOFR: each quarter
//! compounds the daily prints, so a caplet is only known when its period ends
//! (an option on a backward-looking rate). A term index such as EURIBOR 3M
//! fixes two TARGET days before the period starts, so its caplet is known in
//! advance. Cap vols are quoted as normal (basis-point) vols by option expiry
//! and priced with the Bachelier formula on each caplet's forward.
//!
//! What it shows:
//!  1. a USD market marked from the close, carrying a normal cap vol surface;
//!  2. a five-year cap and floor on compounded SOFR, both worth something;
//!  3. cap less floor is the swap on the same quarters: linear in the strike,
//!     and the strike where cap = floor is that swap's par rate;
//!  4. a higher strike lowers the cap and raises the floor;
//!  5. more vol raises cap and floor by the same amount, leaving parity alone;
//!  6. a EURIBOR 3M cap and floor, on the term index's own quarters.
//!
//! Market: `USD_SOFR_CLOSE` and `EUR_CLOSE` (made-up par closes) from the
//! shared market in `src/lib.rs`. The cap vol grids below are made-up data for
//! illustration, not a market record; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example rates-cap_floor

use helixio_examples::{EUR_CLOSE, MARKET_DATE, Sheet, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyIndex, AnyInstrument, CapFloorKind, Currency, InterestRateCapFloor, MarketContext, Period,
    RateVolSurface, VolConvention, index,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: normal cap vols by
// option expiry (years) on a quarterly index, one row per expiry.
const CAP_EXPIRIES: [f64; 5] = [0.5, 1.0, 2.0, 5.0, 10.0];
const USD_CAP_VOLS: [f64; 5] = [0.0098, 0.0104, 0.0109, 0.0112, 0.0106];
const EUR_CAP_VOLS: [f64; 5] = [0.0071, 0.0078, 0.0084, 0.0088, 0.0085];

const NOTIONAL: f64 = 50e6;
const STRIKE: f64 = 0.0375;

/// Spot to five years.
fn start_end() -> (Date, Date) {
    (date(2026, 11, 4), date(2031, 11, 4))
}

/// A normal cap vol surface on the quarterly index tenor (0.25 years), `bump`
/// added to every vol.
fn surface(vols: &[f64], bump: f64) -> Result<RateVolSurface> {
    let rows: Vec<Vec<f64>> = vols.iter().map(|v| vec![v + bump]).collect();
    Ok(RateVolSurface::new(
        CAP_EXPIRIES.to_vec(),
        vec![0.25],
        &rows,
        VolConvention::Normal,
    )?)
}

/// A market marked from `sheet` in `currency`, carrying `vols` as its cap surface.
fn marked(currency: &str, sheet: Sheet, vols: RateVolSurface) -> Result<MarketContext> {
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(currency.parse::<Currency>()?, &quote_sheet(&[sheet])?)?
        .with_cap_vols(currency.parse()?, vols))
}

/// A five-year strip on compounded SOFR, one option per quarter.
fn sofr_strip(strike: f64, kind: CapFloorKind) -> Result<AnyInstrument> {
    let Some(AnyIndex::Overnight(sofr)) = index("USD-SOFR") else {
        unreachable!("SOFR is an overnight index")
    };
    let (start, end) = start_end();
    let strip = InterestRateCapFloor::on_overnight(
        &sofr,
        start,
        end,
        "3M".parse::<Period>()?,
        NOTIONAL,
        strike,
        kind,
    )?;
    Ok(AnyInstrument::from(strip))
}

/// Cap less floor at `strike` on `market`.
fn gap(strike: f64, market: &MarketContext) -> Result<f64> {
    Ok(sofr_strip(strike, CapFloorKind::Cap)?.npv(market)?
        - sofr_strip(strike, CapFloorKind::Floor)?.npv(market)?)
}

// --- 1. Mark the market and pin the cap vols ----------------------------------
// The USD recipe builds the SOFR curve, which both projects each quarter's
// compounded rate and discounts the payoff. The cap surface is pinned under
// the currency; a cap or floor on any USD index reads it at each caplet's
// expiry. Swaption vols would sit beside it under the same currency: the two
// are different markets and a desk marks them separately.
fn mark_the_market() -> Result<MarketContext> {
    let market = marked("USD", USD_SOFR_CLOSE, surface(&USD_CAP_VOLS, 0.0)?)?;
    let pinned = market
        .cap_vols(Currency::USD)
        .expect("a pinned cap surface");
    println!(
        "2Y caplet vol: {:.1}bp",
        pinned.view::<f64>().vol(2.0, 0.25) * 1e4
    );
    Ok(market)
}

// --- 2. A five-year cap and floor on SOFR ---------------------------------------
// Struck at 3.75%, around where the curve's quarterly forwards sit, so both
// carry intrinsic value in some quarters and time value in all. An option
// can only add to its holder's position, so both are worth more than nothing.
fn cap_and_floor(market: &MarketContext) -> Result<(f64, f64)> {
    let cap = sofr_strip(STRIKE, CapFloorKind::Cap)?.npv(market)?;
    let floor = sofr_strip(STRIKE, CapFloorKind::Floor)?.npv(market)?;
    println!("cap {:.2}%   {cap:.2}", STRIKE * 100.0);
    println!("floor {:.2}% {floor:.2}", STRIKE * 100.0);
    assert!(cap > 0.0 && floor > 0.0);
    Ok((cap, floor))
}

// --- 3. Cap less floor is a swap ---------------------------------------------------
// Long a caplet and short a floorlet at the same strike pays rate - K in every
// state: a receive-floating, pay-K swaplet. So cap - floor is linear in K,
// its slope the strip's annuity (N x sum tau x DF): equal steps in strike
// move it by equal amounts. The strike that zeros it is the par rate of the
// quarterly swap on those coupons: the at-the-money strike of the cap.
fn parity(market: &MarketContext) -> Result<()> {
    let (low, mid, high) = (
        gap(STRIKE - 0.0050, market)?,
        gap(STRIKE, market)?,
        gap(STRIKE + 0.0050, market)?,
    );
    let annuity = (low - high) / 0.0100;
    let atm = STRIKE + mid / annuity;
    println!("cap - floor at -50bp/0/+50bp: {low:.2} / {mid:.2} / {high:.2}");
    println!(
        "annuity per unit of rate {annuity:.2}; at-the-money strike {:.5}%",
        atm * 100.0
    );
    assert!(
        ((mid - low) - (high - mid)).abs() < 1e-6,
        "linear in the strike"
    );
    assert!(
        gap(atm, market)?.abs() < 1e-6,
        "cap = floor at the swap's par rate"
    );
    Ok(())
}

// --- 4. The strike ladder ----------------------------------------------------------
// Raising the strike takes payoff away from every caplet and gives it to every
// floorlet, so the cap's value falls and the floor's rises.
fn strike_ladder(market: &MarketContext) -> Result<()> {
    let strikes = [0.0300, 0.0350, 0.0400, 0.0450];
    let (mut caps, mut floors) = (Vec::new(), Vec::new());
    for k in strikes {
        caps.push(sofr_strip(k, CapFloorKind::Cap)?.npv(market)?);
        floors.push(sofr_strip(k, CapFloorKind::Floor)?.npv(market)?);
    }
    for ((k, c), f) in strikes.iter().zip(&caps).zip(&floors) {
        println!("  K {:.2}%  cap {c:>14.2}  floor {f:>14.2}", k * 100.0);
    }
    assert!(
        caps.windows(2).all(|w| w[0] > w[1]),
        "a higher strike lowers the cap"
    );
    assert!(
        floors.windows(2).all(|w| w[0] < w[1]),
        "a higher strike raises the floor"
    );
    Ok(())
}

// --- 5. Vega, and parity under it ------------------------------------------------
// One basis point more normal vol at every expiry makes every caplet and every
// floorlet worth more: vol is the only thing an option buyer is long. A
// caplet and floorlet at one strike have the same vega (their difference is a
// swaplet, which has none), so the cap and the floor gain the same amount and
// cap - floor does not move.
fn vega(market: &MarketContext, cap: f64, floor: f64) -> Result<()> {
    let bumped = market
        .clone()
        .with_cap_vols(Currency::USD, surface(&USD_CAP_VOLS, 0.0001)?);
    let cap_vega = sofr_strip(STRIKE, CapFloorKind::Cap)?.npv(&bumped)? - cap;
    let floor_vega = sofr_strip(STRIKE, CapFloorKind::Floor)?.npv(&bumped)? - floor;
    println!("+1bp vol: cap {cap_vega:.2}  floor {floor_vega:.2}");
    assert!(cap_vega > 0.0 && floor_vega > 0.0);
    assert!(
        (cap_vega - floor_vega).abs() < 1e-6,
        "same vega, so parity is vol-free"
    );
    Ok(())
}

// --- 6. A EURIBOR 3M cap and floor ----------------------------------------------
// A term index generates the strip on its own tenor, so no frequency is
// given: each quarter fixes two TARGET days before it starts and pays at its
// end. The first caplet fixes today and is projected off the curve until the
// fixing is published. The same parity holds on the EUR market and its own
// cap surface.
fn euribor_strip(eur: &MarketContext) -> Result<()> {
    let Some(AnyIndex::Ibor(euribor)) = index("EUR-EURIBOR-3M") else {
        unreachable!("EURIBOR 3M is a term index")
    };
    let value = |strike: f64, kind: CapFloorKind| -> Result<f64> {
        let strip = InterestRateCapFloor::new(
            &euribor,
            start_end().0,
            date(2029, 11, 5),
            NOTIONAL,
            strike,
            kind,
        )?;
        Ok(AnyInstrument::from(strip).npv(eur)?)
    };
    let gap = |strike: f64| -> Result<f64> {
        Ok(value(strike, CapFloorKind::Cap)? - value(strike, CapFloorKind::Floor)?)
    };
    let (e_cap, e_floor) = (
        value(0.0250, CapFloorKind::Cap)?,
        value(0.0250, CapFloorKind::Floor)?,
    );
    let (e_low, e_high) = (gap(0.0200)?, gap(0.0300)?);
    println!("EURIBOR 3M three-year at 2.50%: cap {e_cap:.2}  floor {e_floor:.2}");
    assert!(e_cap > 0.0 && e_floor > 0.0);
    let e_mid = e_cap - e_floor;
    assert!(
        ((e_mid - e_low) - (e_high - e_mid)).abs() < 1e-6,
        "linear in the strike"
    );
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let (cap, floor) = cap_and_floor(&market)?;
    parity(&market)?;
    strike_ladder(&market)?;
    vega(&market, cap, floor)?;
    euribor_strip(&marked("EUR", EUR_CLOSE, surface(&EUR_CAP_VOLS, 0.0)?)?)
}
