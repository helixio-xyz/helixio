//! Single-stock options on a fictional share, at the 2 November 2026 close —
//! the Rust twin of `examples/python/equity/equity_option.py`, step for step on
//! the same verbs.
//!
//! What it is: the right to buy (call) or sell (put) shares at the strike,
//! European (at expiry) or American (any day to expiry); a barrier option
//! switches on or off if the share trades through a level first.
//!
//! Convention: the quantity is the number of shares, negative for a short.
//! The vol surface is lognormal Black vols over listed expiry x strike, read
//! sticky-strike. The European premium is Black-Scholes on the forward
//! S / P(T), discounted on the dollar curve; the American one Barone-Adesi-
//! Whaley on the same spot and forward.
//!
//! What it shows: 1. a market with the share's spot and vols; 2. the surface
//! at and between nodes; 3. put-call parity; 4. the premium by hand; 5.
//! American exercise; 6. knock-in + knock-out = vanilla, a crossed barrier
//! refused; 7. short = −long; 8. delta and vega against bumps; 9. an unknown
//! name refused.
//!
//! Limitations: the vanilla options are priced on the dividend-free forward.
//! A European barrier can carry a continuous dividend yield and a dated cash
//! distribution. Barrier options are European only.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. NWND (Northwind, fictional), its spot and vol grid are
//! made-up data for illustration, not a market record; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example equity-equity_option

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{EQUITY_DELTA, EQUITY_VEGA, NPV};
use helixrs::{
    AnyInstrument, BarrierKind, Book, Currency, EquityOption, FutureOptionVolSurface,
    MarketContext, OptionKind, VolConvention, black76, report_records,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: NWND's spot, and its
// lognormal vol grid at three listed expiries (the third Fridays of February,
// May and November 2027) by strike. Vols fall with strike: the equity skew,
// downside protection is dearer.
const SPOT: f64 = 84.50;
const EXPIRIES: [Date; 3] = [date(2027, 2, 19), date(2027, 5, 21), date(2027, 11, 19)];
const STRIKES: [f64; 4] = [70.0, 80.0, 90.0, 100.0];
const VOLS: [[f64; 4]; 3] = [
    [0.340, 0.300, 0.270, 0.255],
    [0.325, 0.290, 0.265, 0.250],
    [0.310, 0.280, 0.260, 0.248],
];
// Made-up trade terms: options on 500 shares struck at 85, expiring Friday
// 21 May 2027.
const STRIKE: f64 = 85.0;
const SHARES: f64 = 500.0;

fn expiry() -> Date {
    EXPIRIES[1]
}

/// The USD close with NWND's spot and vol grid (shifted by `vol_shift`) pinned beside it.
fn marked(usd: Currency, spot: f64, vol_shift: f64) -> Result<MarketContext> {
    let grid: Vec<Vec<f64>> = VOLS
        .iter()
        .map(|row| row.iter().map(|v| v + vol_shift).collect())
        .collect();
    let surface = FutureOptionVolSurface::new(
        MARKET_DATE,
        EXPIRIES.to_vec(),
        STRIKES.to_vec(),
        &grid,
        VolConvention::Lognormal,
    )?;
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_equity_spot("NWND", spot)?
        .with_equity_vols("NWND", surface))
}

/// An NWND `kind` on `quantity` shares at the strike and expiry above.
fn option(usd: Currency, kind: OptionKind, quantity: f64) -> Result<EquityOption> {
    Ok(EquityOption::new(
        "NWND",
        usd,
        kind,
        STRIKE,
        expiry(),
        quantity,
    )?)
}

fn priced(option: EquityOption, market: &MarketContext) -> Result<f64> {
    Ok(AnyInstrument::from(option).npv(market)?)
}

// --- 1. Mark the market --------------------------------------------------------
// An equity option reads three things: the share's spot, its vol surface, and
// the curve of the currency it pays in (here USD, discounting on SOFR). Spot
// and vols are pinned under the share's name.
fn mark_the_market(usd: Currency) -> Result<MarketContext> {
    let market = marked(usd, SPOT, 0.0)?;
    println!(
        "NWND spot {:?}; holds {:?}",
        market.equity_spot("NWND"),
        market.contents()
    );
    assert_eq!(market.equity_spot("NWND"), Some(SPOT));
    Ok(market)
}

// --- 2. Read the surface -------------------------------------------------------
// At a grid node the surface returns the node. Between nodes it interpolates,
// so a read inside a grid cell sits between the cell's corner vols.
fn read_the_surface(market: &MarketContext) -> Result<f64> {
    let vols = market.equity_vols("NWND")?.view::<f64>();
    let node = vols.vol(expiry(), 90.0);
    let inside = vols.vol(date(2027, 8, 20), STRIKE);
    println!(
        "vol at May-27 / 90: {:.4}%; at Aug-27 / 85: {:.4}%",
        node * 100.0,
        inside * 100.0
    );
    assert!((node - VOLS[1][2]).abs() < f64::EPSILON);
    let corners = [VOLS[1][1], VOLS[1][2], VOLS[2][1], VOLS[2][2]];
    let (low, high) = corners
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    assert!(low < inside && inside < high);
    Ok(vols.vol(expiry(), STRIKE))
}

// --- 3. Call, put and parity ---------------------------------------------------
// Long a call and short a put at one strike is buying the shares forward at
// the strike: C - P = Q x (S - K x P(T)). With no dividends the forward is the
// spot carried at the dollar rate, S / P(T).
fn parity(market: &MarketContext, usd: Currency) -> Result<(f64, f64, f64)> {
    let call = priced(option(usd, OptionKind::Call, SHARES)?, market)?;
    let put = priced(option(usd, OptionKind::Put, SHARES)?, market)?;
    let df = market.discount_factor(usd, usd, expiry())?;
    let parity = SHARES * (SPOT - STRIKE * df);
    println!(
        "call {call:.2}  put {put:.2}  call - put {:.2}  Q(S - K P) {parity:.2}",
        call - put
    );
    assert!(((call - put) - parity).abs() < 1e-9);
    Ok((call, put, df))
}

// --- 4. The premium by hand ----------------------------------------------------
// Black-76 on the forward F = S / P(T), at the surface's vol for the option's
// expiry and strike, over ACT/365F years, times the shares and the discount
// factor.
fn by_hand(call: f64, df: f64, vol: f64) -> Result<()> {
    let forward = SPOT / df;
    let years = f64::from((expiry() - MARKET_DATE).get_days()) / 365.0;
    let by_hand = SHARES * df * black76(forward, STRIKE, vol, years, OptionKind::Call)?;
    println!("by hand {by_hand:.2} at vol {:.4}%", vol * 100.0);
    assert!((call - by_hand).abs() < 1e-9);
    Ok(())
}

// --- 5. American exercise ------------------------------------------------------
// The right to exercise early is worth something on a put: a holder deep in
// the money would rather have the strike now and earn interest on it. On a
// call on a share that pays no dividend it is worth nothing: exercising early
// only pays the strike sooner. Far enough in the money, the American put is
// worth exactly its intrinsic value: exercise today.
fn american(market: &MarketContext, usd: Currency, call: f64, put: f64) -> Result<()> {
    let american_put = priced(option(usd, OptionKind::Put, SHARES)?.american()?, market)?;
    let american_call = priced(option(usd, OptionKind::Call, SHARES)?.american()?, market)?;
    let deep = priced(
        EquityOption::new("NWND", usd, OptionKind::Put, 120.0, expiry(), SHARES)?.american()?,
        market,
    )?;
    println!(
        "American put {american_put:.2} (European {put:.2}); American call {american_call:.2}"
    );
    println!(
        "deep American put at 120: {deep:.2}, intrinsic {:.2}",
        SHARES * (120.0 - SPOT)
    );
    // Explicit finite differences leave the default American approximation intact.
    let instrument = AnyInstrument::from(option(usd, OptionKind::Put, SHARES)?.american()?);
    for row in instrument.grid_prices(market, &[64, 128, 256], &[], &[], None)? {
        println!("American grid {} price {:.4}", row.intervals, row.price);
        assert!(row.price > put);
    }
    assert!(american_put > put);
    assert!((american_call - call).abs() < f64::EPSILON * call);
    assert!((deep - SHARES * (120.0 - SPOT)).abs() < 1e-6);
    Ok(())
}

// --- 6. Barriers ---------------------------------------------------------------
// A down-and-out call at 72 dies if NWND trades through 72 before expiry; the
// down-and-in at 72 only comes alive if it does. Between them they are the
// vanilla call, whatever the path. A down barrier above today's spot has
// already been crossed: the trade's state is not a valuation question, and it
// is refused.
fn barriers(market: &MarketContext, usd: Currency, call: f64) -> Result<()> {
    let barred = |kind: BarrierKind, level: f64| -> Result<f64> {
        priced(
            option(usd, OptionKind::Call, SHARES)?.with_barrier(kind, level, 0.0)?,
            market,
        )
    };
    let paying = AnyInstrument::from(
        option(usd, OptionKind::Call, SHARES)?
            .with_barrier(BarrierKind::DownOut, 72., 0.)?
            .with_barrier_carry(0.012, vec![(date(2027, 1, 21), 0.65)], 200)?,
    );
    let premium = paying.npv(market)?;
    let iv = paying.barrier_implied_vol(market, Some(premium), 0.09, 0.45, 1e-8, 100)?;
    assert!((paying.implied_vol(market, Some(premium))? - iv).abs() < 1e-7);
    println!("Barrier premium {premium:.4} implied volatility {iv:.6}");
    let knock_out = barred(BarrierKind::DownOut, 72.0)?;
    let knock_in = barred(BarrierKind::DownIn, 72.0)?;
    println!(
        "down-and-out {knock_out:.2} + down-and-in {knock_in:.2} = {:.2}",
        knock_out + knock_in
    );
    assert!(0.0 < knock_in && knock_in < knock_out && knock_out < call);
    assert!(((knock_out + knock_in) - call).abs() < 1e-9);
    let crossed = AnyInstrument::from(option(usd, OptionKind::Call, SHARES)?.with_barrier(
        BarrierKind::DownOut,
        90.0,
        0.0,
    )?);
    let refused = crossed
        .npv(market)
        .expect_err("a barrier the spot has crossed must be refused");
    println!("a down barrier above the spot: {refused}");
    Ok(())
}

// --- 7. The short --------------------------------------------------------------
// Writing the call is the long with the sign turned.
fn the_short(market: &MarketContext, usd: Currency, call: f64) -> Result<()> {
    let short = priced(option(usd, OptionKind::Call, -SHARES)?, market)?;
    println!("short call {short:.2}");
    assert!((short + call).abs() < f64::EPSILON * call);
    Ok(())
}

// --- 8. Delta and vega against bumps -------------------------------------------
// The report's delta is dollars per dollar of NWND (shares-equivalent), its
// vega dollars per vol point. A central bump of the spot, and of every vol on
// the grid by a tenth of a point, gives the same numbers to second order:
// sticky strike, so nothing else moves.
fn delta_and_vega(market: &MarketContext, usd: Currency) -> Result<()> {
    let as_of = MARKET_DATE;
    let instrument = AnyInstrument::from(option(usd, OptionKind::Call, SHARES)?);
    let book = Book::new()
        .add("NWND-C85", instrument, 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[NPV, EQUITY_DELTA, EQUITY_VEGA], as_of)?);
    println!("{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let row = |name: &str| {
        (0..report.len())
            .find(|&i| measures[i] == name)
            .map(|i| values[i])
            .expect("a report row")
    };
    let (delta, vega) = (row("EQUITY_DELTA"), row("EQUITY_VEGA"));
    let call_on = |spot: f64, shift: f64| -> Result<f64> {
        priced(
            option(usd, OptionKind::Call, SHARES)?,
            &marked(usd, spot, shift)?,
        )
    };
    let h = 0.01;
    let spot_bumped = (call_on(SPOT + h, 0.0)? - call_on(SPOT - h, 0.0)?) / (2.0 * h);
    let vol_bumped = (call_on(SPOT, 0.001)? - call_on(SPOT, -0.001)?) / 0.2;
    println!(
        "spot bump {spot_bumped:.4} against {delta:.4}; vol bump {vol_bumped:.4} against {vega:.4}"
    );
    assert!((spot_bumped - delta).abs() < 1e-4 * delta.abs());
    assert!((vol_bumped - vega).abs() < 1e-3 * vega.abs());
    Ok(())
}

// --- 9. A name the market does not hold ----------------------------------------
// An option on a share the market has no spot for cannot be valued, and says
// which input it lacks rather than pricing on a guess.
fn unknown_name(market: &MarketContext, usd: Currency) -> Result<()> {
    let other = EquityOption::new("OTHR", usd, OptionKind::Call, 50.0, expiry(), 1.0)?;
    let refused = AnyInstrument::from(other)
        .npv(market)
        .expect_err("an option on a name with no spot must be refused");
    println!("an unknown name: {refused}");
    assert!(market.equity_spot("OTHR").is_none());
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let market = mark_the_market(usd)?;
    let vol = read_the_surface(&market)?;
    let (call, put, df) = parity(&market, usd)?;
    by_hand(call, df, vol)?;
    american(&market, usd, call, put)?;
    barriers(&market, usd, call)?;
    the_short(&market, usd, call)?;
    delta_and_vega(&market, usd)?;
    unknown_name(&market, usd)
}
