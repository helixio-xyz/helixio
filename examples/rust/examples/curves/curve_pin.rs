//! Pin a curve node past the last quote, where no swap reaches, in six steps —
//! the Rust twin of `examples/python/curves/curve_pin.py`, step for step on the
//! same verbs.
//!
//! What it is: a USD SOFR curve solved from the closing swaps stops at the
//! 30-year quote; past it the curve only extrapolates. A desk pricing a 40- or
//! 50-year liability (a pension, an insurance book) needs a view out there, so
//! it states one: a priced calibration instrument on the curve's own reading at a date, solved
//! with the swaps. This example pins the 50-year zero rate and shows what
//! changes and what does not.
//!
//! Convention: USD SOFR OIS par swaps, one calibration instrument per quote, solved log-linear in
//! the discount factor. A `CurvePin` is an instrument whose "price" is the
//! curve's own reading at its date (a zero rate, continuously compounded on
//! ACT/365F, or a discount factor), so a calibration instrument on it holds the curve at that
//! reading as a swap calibration instrument holds it at par.
//!
//! What it shows:
//!  1. one par calibration instrument per quote on the sheet;
//!  2. unpinned, the curve past its last quote holds its last forward;
//!  3. a pin is one more calibration instrument, solved with the swaps;
//!  4. the pinned curve reads the pin and still reprices every swap, unchanged inside the quotes;
//!  5. a pin on the discount factor at the same level is the same curve;
//!  6. a swap reaching past the quotes is valued on the pin's view of the long end.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The 50-year view is made up here.
//!
//! Python's `calibration.curve(...)` is Rust's `calibrate`, and its `.curve()`
//! is `curve_value()`; a calibration instrument's `pillar()` and `instrument()` are its fields.
//!
//! Run:  cargo run -p helixio-examples --example curves-curve_pin

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CalibrationInstrument, Currency, Curve, CurvePin, CurveReading, MarketContext,
    Period, Termination, YieldCurve, calibrate_on, par_calibration_instruments, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: the desk's view of the
// 50-year zero rate, below the 30-year swap, as long-dated demand from pension
// funds holds the very long end down.
const FAR: Date = date(2076, 11, 2);
const VIEW: f64 = 0.0372;
const FORTY: Date = date(2066, 11, 2);

/// A market that discounts USD and projects SOFR on one solved curve.
fn market_on(curve: &Curve) -> MarketContext {
    MarketContext::new(MARKET_DATE)
        .with_discount(Currency::USD, curve.clone())
        .with_projection("USD-SOFR", curve.clone())
}

/// The curve the calibration instruments solve to, log-linear in the discount factor.
fn solve(calibration_instruments: &[CalibrationInstrument]) -> Result<Curve> {
    let solved = calibrate_on(
        &helixrs::MarketContext::new(MARKET_DATE),
        calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )?;
    Ok(solved.curve_value())
}

/// A priced calibration instrument holding the curve's `reading` at the far date at `quote`.
fn pin_calibration_instrument(reading: CurveReading, quote: f64) -> CalibrationInstrument {
    let pin = AnyInstrument::CurvePin(CurvePin::new(Currency::USD, FAR, reading));
    CalibrationInstrument::priced(FAR, pin, quote, 1.0)
}

// --- 1. One calibration instrument per quote ---------------------------------------------------------
// A calibration instrument pairs a pillar date with an instrument and the quote it must reprice
// to. For par swaps the pillar is the swap's maturity and the quote its par
// rate: the solve finds the factor at each pillar that makes that swap worth
// nothing. Twelve quotes, twelve calibration instruments, twelve pillars.
fn calibration_instruments() -> Result<Vec<CalibrationInstrument>> {
    let tenors = USD_SOFR_CLOSE
        .iter()
        .map(|(_, tenor, _)| tenor.parse::<Period>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let rates: Vec<f64> = USD_SOFR_CLOSE.iter().map(|(_, _, rate)| *rate).collect();
    let calibration_instruments =
        par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, &tenors, &rates, 1.0)?;
    println!(
        "{} calibration instruments, last pillar {}",
        calibration_instruments.len(),
        calibration_instruments[calibration_instruments.len() - 1].pillar
    );
    assert_eq!(calibration_instruments.len(), USD_SOFR_CLOSE.len());
    Ok(calibration_instruments)
}

// --- 2. Unpinned: the last forward, held -----------------------------------------
// Solved from the swaps alone, the curve past its last pillar holds its last
// segment's forward. That is an extrapolation rule, not a market view: whatever
// the 20-30 year forward happens to be is assumed to run for ever.
fn unpinned(calibration_instruments: &[CalibrationInstrument]) -> Result<Curve> {
    let curve = solve(calibration_instruments)?;
    let view = curve.view::<f64>();
    let (previous, last, far) = (
        calibration_instruments[calibration_instruments.len() - 2].pillar,
        calibration_instruments[calibration_instruments.len() - 1].pillar,
        FAR,
    );
    let tail = view.forward_rate(previous, last)?;
    let beyond = view.forward_rate(last, far)?;
    println!(
        "unpinned: 20Y-30Y forward {:.6}%, 30Y-50Y forward {:.6}%, 50Y zero {:.6}%",
        tail * 100.0,
        beyond * 100.0,
        view.zero_rate(far)? * 100.0
    );
    assert!((tail - beyond).abs() < 1e-12);
    Ok(curve)
}

// --- 3. A pin is one more calibration instrument --------------------------------------------------
// The pin is a priced calibration instrument on the curve's own 50-year zero rate, quoted at the
// view. The solve treats it like any calibration instrument: one more pillar, at the pin's date,
// found so the pin "reprices". Solved together, the swaps and the pin share one
// Newton system, so the pin never fights a quote.
fn pinned(calibration_instruments: &[CalibrationInstrument]) -> Result<Curve> {
    let mut with_pin = calibration_instruments.to_vec();
    with_pin.push(pin_calibration_instrument(CurveReading::ZeroRate, VIEW));
    let curve = solve(&with_pin)?;
    println!(
        "pinned: {} pillars, 50Y zero {:.6}%",
        curve.parameter_count(),
        curve.view::<f64>().zero_rate(FAR)? * 100.0
    );
    assert_eq!(curve.parameter_count(), calibration_instruments.len() + 1);
    Ok(curve)
}

// --- 4. What the pin changes and what it does not ------------------------------
// The pinned curve reads the view at the pin, and every swap on the sheet still
// prices to nothing on it. Inside the last quote the curve is the same curve:
// log-linear segments are local, so a pillar past the last quote moves only the
// segment it closes.
fn what_changes(
    calibration_instruments: &[CalibrationInstrument],
    unpinned: &Curve,
    pinned: &Curve,
) -> Result<()> {
    let market = market_on(pinned);
    let mut worst: f64 = 0.0;
    for calibration_instrument in calibration_instruments {
        worst = worst.max(calibration_instrument.instrument.npv(&market)?.abs());
    }
    let ten = calibration_instruments[USD_SOFR_CLOSE
        .iter()
        .position(|(_, t, _)| *t == "10Y")
        .expect("10Y quoted")]
    .pillar;
    let (before, after) = (
        unpinned.view::<f64>().discount(ten)?,
        pinned.view::<f64>().discount(ten)?,
    );
    println!("largest swap value {worst:.2e}; 10Y factor unpinned {before:.12} pinned {after:.12}");
    assert!((pinned.view::<f64>().zero_rate(FAR)? - VIEW).abs() < 1e-12);
    assert!(worst < 1e-6);
    assert!((after - before).abs() < 1e-12);
    Ok(())
}

// --- 5. The same pin, read as a factor --------------------------------------------
// A pin may state the discount factor instead of the zero rate. Stated at the
// factor the zero-rate pin produced, it holds the curve at the same point, so
// the two solves are the same curve: a zero rate and a factor are two readings
// of one number.
fn as_a_factor(calibration_instruments: &[CalibrationInstrument], pinned: &Curve) -> Result<()> {
    let factor = pinned.view::<f64>().discount(FAR)?;
    let mut with_pin = calibration_instruments.to_vec();
    with_pin.push(pin_calibration_instrument(
        CurveReading::DiscountFactor,
        factor,
    ));
    let by_factor = solve(&with_pin)?;
    let forty = FORTY;
    let (a, b) = (
        by_factor.view::<f64>().zero_rate(forty)?,
        pinned.view::<f64>().zero_rate(forty)?,
    );
    println!(
        "pinned by factor {factor:.10}: 40Y zero {:.8}% vs {:.8}%",
        a * 100.0,
        b * 100.0
    );
    assert!((a - b).abs() < 1e-12);
    Ok(())
}

// --- 6. A swap past the quotes ----------------------------------------------------
// A 40-year swap has no quote; it is valued entirely on the long end the desk
// chose. Struck at par on the unpinned curve, it is not at par on the pinned
// one: where the pin lowers the forwards past 30 years the receiver of fixed
// gains, where it raises them the receiver loses. The sign of its value follows
// the sign of the forward move.
fn past_the_quotes(
    calibration_instruments: &[CalibrationInstrument],
    unpinned: &Curve,
    pinned: &Curve,
) -> Result<()> {
    let (on_unpinned, on_pinned) = (market_on(unpinned), market_on(pinned));
    let receiver = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("40Y".parse::<Termination>()?)?
        .with_notional(50e6)
        .at_par(&on_unpinned)?;
    let value = receiver.npv(&on_pinned)?;
    let (last, forty): (Date, Date) = (
        calibration_instruments[calibration_instruments.len() - 1].pillar,
        FORTY,
    );
    let moved = pinned.view::<f64>().forward_rate(last, forty)?
        - unpinned.view::<f64>().forward_rate(last, forty)?;
    println!(
        "40Y receiver struck unpinned: value on the pinned curve {value:.2}; 30Y-40Y forward moved {:+.2}bp",
        moved * 1e4
    );
    assert!(receiver.npv(&on_unpinned)?.abs() < 1e-6);
    assert_eq!(
        value > 0.0,
        moved < 0.0,
        "a receiver gains when the forwards it receives against fall"
    );
    Ok(())
}

fn main() -> Result<()> {
    let calibration_instruments = calibration_instruments()?;
    let unpinned = unpinned(&calibration_instruments)?;
    let pinned = pinned(&calibration_instruments)?;
    what_changes(&calibration_instruments, &unpinned, &pinned)?;
    as_a_factor(&calibration_instruments, &pinned)?;
    past_the_quotes(&calibration_instruments, &unpinned, &pinned)
}
