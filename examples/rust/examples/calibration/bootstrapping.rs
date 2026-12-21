//! Bootstrapping curves from par quotes and custom calibration instruments —
//! the Rust twin of `examples/python/calibration/bootstrapping.py`, step for
//! step on the same verbs.
//!
//! What it is: Each closing quote defines a swap at its quoted rate. Its final payment
//! date determines the curve pillar. Starting at the shortest maturity,
//! the solver adjusts each pillar until the swap has zero present value.
//! Here we repeat the recipe by hand, add custom instruments, then use
//! the fitted discount curve to calibrate a projection curve.
//!
//! Convention: USD SOFR OIS spot is two New York business days after the trade
//! date, annual fixed Act/360 against compounded SOFR; the curve that discounts
//! USD cash collateralised in USD is the same curve that projects SOFR. Pillars
//! are interpolated log-linearly in the discount factor, so the forward is flat
//! between two pillars. EUR: the €STR curve discounts, and EURIBOR 3M swaps are
//! solved for a projection curve on top of it.
//!
//! What it shows:
//! 1. one par calibration instrument per quote, noded at its final payment;
//! 2. the solve: one pillar per calibration instrument, the same curve the recipe builds;
//! 3. every quote reprices: a swap struck at its quote is worth nothing;
//! 4. a looser tolerance stops sooner and leaves the curve where it was;
//! 5. your own calibration instruments: a deposit, dated windows, a year-end turn, futures;
//! 6. a chained solve: EURIBOR 3M on top of a €STR curve solved first.
//!
//! Market: `USD_SOFR_CLOSE` and `EUR_CLOSE` (made-up par closes) from the shared
//! market in `src/lib.rs`. The short-end quotes in step 5 are made-up data for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example calibration-bootstrapping

use helixio_examples::{EUR_CLOSE, MARKET_DATE, Sheet, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    Calibrated, CalibrationInstrument, Currency, Curve, FutureContract, MarketContext, Period,
    Termination, Tolerance, YieldCurve, calibrate_on, calibrate_with_on,
    deposit_calibration_instrument, future_calibration_instrument, par_calibration_instruments,
    template, turn_calibration_instrument, window_calibration_instrument,
};
use jiff::civil::{Date, date};

/// The rows of `sheet` quoted on `code`, as `(tenor, quote)`.
fn quotes(sheet: Sheet, code: &str) -> Vec<(&'static str, f64)> {
    sheet
        .iter()
        .filter(|(t, _, _)| *t == code)
        .map(|(_, tenor, q)| (*tenor, *q))
        .collect()
}

/// The par calibration instruments of `code`'s ladder on the close, from `(tenor, quote)` rows.
fn ladder(code: &str, rows: &[(&str, f64)]) -> Result<Vec<CalibrationInstrument>> {
    let tenors = rows
        .iter()
        .map(|(t, _)| t.parse::<Period>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let rates: Vec<f64> = rows.iter().map(|(_, q)| *q).collect();
    Ok(par_calibration_instruments(
        code,
        MARKET_DATE,
        &tenors,
        &rates,
        1.0,
    )?)
}

/// A calibration instrument on one line: its pillar, the instrument it is quoted on, its quote.
fn show(calibration_instrument: &CalibrationInstrument) -> String {
    format!(
        "{}  {}  quote {}",
        calibration_instrument.pillar,
        calibration_instrument.instrument.product_name(),
        calibration_instrument.quote
    )
}

fn solve(
    calibration_instruments: &[CalibrationInstrument],
    tolerance: Tolerance,
) -> Result<Calibrated> {
    let close = MARKET_DATE;
    Ok(calibrate_on(
        &helixrs::MarketContext::new(close),
        calibration_instruments,
        &helixrs::CalibrationOptions {
            tolerance,
            ..Default::default()
        },
    )?)
}

/// The discount factor `market` holds under `id`, read on `day`.
fn factor(market: &MarketContext, id: &str, day: Date) -> Result<f64> {
    let (curve, _) = market
        .curve(&id.parse()?)
        .expect("the market holds the curve");
    Ok(curve.view::<f64>().discount(day)?)
}

fn ten_years() -> Date {
    date(2036, 11, 3)
}

// --- 1. One calibration instrument per quote -----------------------------------------------------
// A par calibration instrument is the template's swap from spot to the quoted tenor, struck at the
// quote. Its pillar is the swap's final payment date: that is the last discount
// factor the swap reads, so it is the one the calibration instrument can pin. Twelve quotes, twelve
// calibration instruments, pillars from one month out to thirty years.
fn one_calibration_instrument_per_quote() -> Result<Vec<CalibrationInstrument>> {
    let calibration_instruments = ladder("USD-SOFR-OIS", &quotes(USD_SOFR_CLOSE, "USD-SOFR-OIS"))?;
    println!(
        "first calibration instrument: {}",
        show(&calibration_instruments[0])
    );
    println!(
        "last calibration instrument:  {}",
        show(&calibration_instruments[calibration_instruments.len() - 1])
    );
    assert_eq!(
        calibration_instruments.len(),
        USD_SOFR_CLOSE.len(),
        "one calibration instrument per quote"
    );
    Ok(calibration_instruments)
}

// --- 2. The solve ---------------------------------------------------------------
// The bootstrap is sequential: the 1M calibration instrument only reads discount factors up to its
// own pillar, so it fixes the first pillar alone; the 3M calibration instrument then reads the
// first pillar (already solved) and its own, and so on out the curve. A calibration instrument
// whose payments run past its pillar (a payment lag) would need a correction
// sweep; the result says how many it took. Filed as both the USD discount curve
// and the SOFR projection, it is the very curve the recipe builds from the sheet.
fn the_solve(calibration_instruments: &[CalibrationInstrument]) -> Result<MarketContext> {
    let solved = solve(calibration_instruments, Tolerance::default())?;
    let curve = solved.curve_value();
    println!(
        "solved: {} pillars after {} sweeps",
        curve.parameter_count(),
        solved.sweeps
    );
    assert_eq!(
        curve.parameter_count(),
        calibration_instruments.len(),
        "one pillar per calibration instrument"
    );
    let market = MarketContext::new(MARKET_DATE)
        .with_discount(Currency::USD, curve.clone())
        .with_projection("USD-SOFR", curve);
    let recipe = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let by_hand = factor(&market, "discount(USD)", ten_years())?;
    let by_recipe = factor(&recipe, "discount(USD)", ten_years())?;
    println!("10Y discount factor: by hand {by_hand:.12}, by recipe {by_recipe:.12}");
    assert_eq!(by_hand, by_recipe, "the recipe is this bootstrap");
    Ok(market)
}

// --- 3. Every quote reprices ------------------------------------------------------
// The definition of a par curve: a swap struck at its quoted rate is worth
// nothing, and its par rate is its quote. Build each swap afresh from the
// template, independent of the calibration instrument objects, and price it on the solved market.
fn every_quote_reprices(market: &MarketContext) -> Result<()> {
    let sofr = template("USD-SOFR-OIS")?;
    let mut worst: f64 = 0.0;
    for (tenor, quote) in quotes(USD_SOFR_CLOSE, "USD-SOFR-OIS") {
        let swap = sofr
            .swap(MARKET_DATE)?
            .with_maturity(tenor.parse::<Termination>()?)?
            .with_notional(1e6)
            .with_fixed_rate(quote)
            .build()?;
        worst = worst.max(swap.npv(market)?.abs());
        assert!(
            (swap.par_rate(market)? - quote).abs() < 1e-12,
            "{tenor} reprices to its quote"
        );
    }
    println!("largest value of a swap struck at its quote, per 1mm: {worst:.2e}");
    assert!(worst < 1e-6);
    Ok(())
}

// --- 4. Tolerance -----------------------------------------------------------------
// The solver stops a pillar once its calibration instrument's residual (value per unit notional)
// is inside the tolerance, 1e-12 by default. A looser residual stops each pillar
// a Newton step sooner, but Newton converges quadratically: the step before the
// last is already far inside a desk's needs, so the curve barely moves. Loosen it
// for speed in a scenario loop; keep the default for the close.
fn tolerance(
    calibration_instruments: &[CalibrationInstrument],
    market: &MarketContext,
) -> Result<()> {
    let loose = solve(
        calibration_instruments,
        Tolerance {
            residual: 1e-6,
            ..Tolerance::default()
        },
    )?;
    println!(
        "loose: {} pillars after {} sweeps",
        loose.curve_value().parameter_count(),
        loose.sweeps
    );
    let moved = (loose.curve_value().view::<f64>().discount(ten_years())?
        - factor(market, "discount(USD)", ten_years())?)
    .abs();
    println!("10Y discount factor moved by the loose tolerance: {moved:.2e}");
    assert!(moved < 1e-9);
    Ok(())
}

// --- 5. Your own calibration instruments ------------------------------------------------------------
// A recipe binds a sheet to the calibration instruments it knows. When a desk quotes something no
// recipe lists, it builds the calibration instruments itself, each on the template that dates its
// instrument: a one-week deposit, a swap from spot to the 10 December policy
// date, a swap over the December window that stops where the year-end turn
// starts, the turn itself (overnight funding is dear over 31 December, as banks
// dress their balance sheets), two SOFR futures (quoted as 100 minus the rate)
// and three swaps. Made-up quotes for illustration, not a market record.
fn your_own_calibration_instruments() -> Result<()> {
    let close = MARKET_DATE;
    let (depo, ois, meeting, future) = (
        template("USD-SOFR-DEPO")?,
        template("USD-SOFR-OIS")?,
        template("USD-SOFR-MeetingOIS")?,
        template("USD-SOFR-3M-FUT")?,
    );
    let mut own = vec![
        deposit_calibration_instrument("USD-SOFR-DEPO", &depo, close, "1W".parse()?, 0.03955, 1.0)?,
        window_calibration_instrument(
            "USD-SOFR-OIS",
            &ois,
            date(2026, 11, 4),
            date(2026, 12, 10),
            0.03930,
            1.0,
        )?,
        window_calibration_instrument(
            "USD-SOFR-OIS",
            &ois,
            date(2026, 12, 10),
            date(2026, 12, 31),
            0.03790,
            1.0,
        )?,
        turn_calibration_instrument(
            "USD-SOFR-MeetingOIS",
            &meeting,
            date(2026, 12, 31),
            date(2027, 1, 4),
            0.04650,
            1.0,
        )?,
        future_calibration_instrument(
            "USD-SOFR-3M-FUT",
            &future,
            FutureContract::parse("MAR27")?,
            96.240,
            0.0,
            1.0,
        )?,
        future_calibration_instrument(
            "USD-SOFR-3M-FUT",
            &future,
            FutureContract::parse("JUN27")?,
            96.330,
            0.0,
            1.0,
        )?,
    ];
    own.extend(ladder(
        "USD-SOFR-OIS",
        &[("2Y", 0.03740), ("5Y", 0.03770), ("10Y", 0.03950)],
    )?);
    for calibration_instrument in &own {
        println!("  {}", show(calibration_instrument));
    }
    // Every calibration instrument is on SOFR, so they solve one curve that discounts USD and projects
    // SOFR, filed under both roles.
    let hand_built = MarketContext::new(close).with_curve_helpers(&own)?;
    println!("market holds: {:?}", hand_built.contents());
    let (turn_curve, _) = hand_built
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    assert_eq!(
        turn_curve.parameter_count(),
        own.len(),
        "one pillar per calibration instrument"
    );
    // Across the turn the forward steps up and comes back down after it. A forward
    // reads continuously compounded on Act/365 while the turn is quoted simple on
    // Act/360, so it reads a little above 4.65%.
    let view = turn_curve.view::<f64>();
    let before = view.forward_rate(date(2026, 12, 24), date(2026, 12, 31))?;
    let across = view.forward_rate(date(2026, 12, 31), date(2027, 1, 4))?;
    let after = view.forward_rate(date(2027, 1, 4), date(2027, 1, 11))?;
    println!("forward before the turn {before:.6}, across it {across:.6}, after it {after:.6}");
    assert!(
        across > before && across > after,
        "the turn reads above both neighbours"
    );
    let five = ois
        .swap(close)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(1e6)
        .with_fixed_rate(0.03770)
        .build()?;
    assert!(
        five.npv(&hand_built)?.abs() < 1e-6,
        "the 5Y swap calibration instrument reprices"
    );
    Ok(())
}

// --- 6. A chained solve ------------------------------------------------------------
// A EURIBOR 3M swap projects EURIBOR but discounts on €STR, the rate euro cash
// collateral earns. So the €STR curve is solved first, and the EURIBOR curve is
// solved with it held as its discount curve: the second solve reads the first,
// never the reverse. The recipe does this chain for EUR; by hand it is the same.
fn a_chained_solve() -> Result<()> {
    let close = MARKET_DATE;
    let estr = Curve::Piecewise(
        solve(
            &ladder("EUR-ESTR-OIS", &quotes(EUR_CLOSE, "EUR-ESTR-OIS"))?,
            Tolerance::default(),
        )?
        .curve,
    );
    let euribor_quotes = quotes(EUR_CLOSE, "EUR-EURIBOR-3M-IRS");
    let euribor = calibrate_with_on(
        &helixrs::MarketContext::new(close),
        &ladder("EUR-EURIBOR-3M-IRS", &euribor_quotes)?,
        &estr,
        &helixrs::CalibrationOptions::default(),
    )?;
    let eur = MarketContext::new(close)
        .with_discount(Currency::EUR, estr.clone())
        .with_projection("EUR-ESTR", estr)
        .with_projection("EUR-EURIBOR-3M", euribor.curve_value());
    let eur_recipe =
        MarketContext::new(close).with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let chained = factor(&eur, "projection(EUR-EURIBOR-3M)", ten_years())?;
    let recipe_chained = factor(&eur_recipe, "projection(EUR-EURIBOR-3M)", ten_years())?;
    println!(
        "EURIBOR 3M 10Y projection factor: chained {chained:.12}, recipe {recipe_chained:.12}"
    );
    assert!((chained - recipe_chained).abs() < 1e-12);
    // The EURIBOR curve sits above €STR (EURIBOR carries bank credit, €STR does not),
    // so its projection factor is the smaller of the two.
    assert!(chained < factor(&eur, "discount(EUR)", ten_years())?);
    let irs = template("EUR-EURIBOR-3M-IRS")?;
    for (tenor, quote) in euribor_quotes {
        let swap = irs
            .swap(close)?
            .with_maturity(tenor.parse::<Termination>()?)?
            .with_notional(1e6)
            .with_fixed_rate(quote)
            .build()?;
        assert!(
            swap.npv(&eur)?.abs() < 1e-6,
            "EURIBOR {tenor} reprices on the chained curves"
        );
    }
    println!("every EURIBOR 3M quote reprices on the chained curves");
    Ok(())
}

fn main() -> Result<()> {
    let calibration_instruments = one_calibration_instrument_per_quote()?;
    let market = the_solve(&calibration_instruments)?;
    every_quote_reprices(&market)?;
    tolerance(&calibration_instruments, &market)?;
    your_own_calibration_instruments()?;
    a_chained_solve()
}
