//! Time the curve solve and the risk ladder on fixed synthetic workloads.
//!
//! Usage: `curve_risk_benchmark <workload> [calls]`, or `--list`.
//!
//! One process runs one workload. It prints the best and the median
//! microseconds of a call, then a digest of every output bit, so two builds
//! can be compared for speed and for identical results at once. With `calls`
//! it makes exactly that many untimed calls, which is what an instruction
//! counter needs: `tools/benchmark/compare.py` subtracts a run of none from a
//! run of several, leaving the calls without their set-up.

use std::hint::black_box;
use std::time::{Duration, Instant};

use helixrs::trading::presets::{DV01, NPV, PAR_LADDER};
use helixrs::{
    Book, Calibrated, CalibrationInstrument, CalibrationOptions, Curve, Interpolation,
    MarketContext, Period, Records, Termination, calibrate_on, calibrate_with_on,
    par_calibration_instruments, report_records, template,
};
use jiff::civil::{Date, date};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;
type Work = Box<dyn Fn() -> Outcome<Vec<f64>>>;

const AS_OF: Date = date(2026, 11, 2);
const TRADES: u32 = 1_000;
const WORKLOADS: [&str; 8] = [
    "solve-12",
    "solve-40",
    "solve-projection",
    "solve-spline",
    "ladder-12",
    "ladder-40",
    "by-trade",
    "npv",
];

const SOFR: [(&str, f64); 12] = [
    ("1M", 0.03948),
    ("3M", 0.03921),
    ("6M", 0.03874),
    ("1Y", 0.03812),
    ("2Y", 0.03745),
    ("3Y", 0.03731),
    ("5Y", 0.03768),
    ("7Y", 0.03842),
    ("10Y", 0.03951),
    ("15Y", 0.04083),
    ("20Y", 0.04137),
    ("30Y", 0.04052),
];
const ESTR: [(&str, f64); 5] = [
    ("1Y", 0.02412),
    ("2Y", 0.02385),
    ("5Y", 0.02476),
    ("10Y", 0.02688),
    ("30Y", 0.02776),
];
const EURIBOR: [(&str, f64); 5] = [
    ("1Y", 0.02561),
    ("2Y", 0.02538),
    ("5Y", 0.02634),
    ("10Y", 0.02851),
    ("30Y", 0.02931),
];

fn instruments(code: &str, quotes: &[(&str, f64)]) -> Outcome<Vec<CalibrationInstrument>> {
    let tenors = quotes
        .iter()
        .map(|(tenor, _)| tenor.parse::<Period>())
        .collect::<Result<Vec<_>, _>>()?;
    let rates: Vec<f64> = quotes.iter().map(|(_, quote)| *quote).collect();
    Ok(par_calibration_instruments(
        code, AS_OF, &tenors, &rates, 1.0,
    )?)
}

/// The SOFR ladder: the twelve quotes above, or forty yearly ones on a
/// smooth rising curve.
fn sofr(pillars: u32) -> Outcome<Vec<CalibrationInstrument>> {
    if pillars == 12 {
        return instruments("USD-SOFR-OIS", &SOFR);
    }
    let rows: Vec<(String, f64)> = (1..=pillars)
        .map(|y| {
            let rate = 0.037 + 0.004 * (1.0 - (-f64::from(y) / 8.0).exp());
            (format!("{y}Y"), rate)
        })
        .collect();
    let rows: Vec<(&str, f64)> = rows.iter().map(|(t, q)| (t.as_str(), *q)).collect();
    instruments("USD-SOFR-OIS", &rows)
}

/// Swaps of 1 to 30 years, 1 to 50 million, a third of them held short.
fn book(pillars: u32) -> Outcome<(Book, MarketContext)> {
    let market = MarketContext::new(AS_OF).with_curve_helpers(&sofr(pillars)?)?;
    let sofr = template("USD-SOFR-OIS")?;
    let mut book = Book::new();
    for n in 0..TRADES {
        let swap = sofr
            .swap(AS_OF)?
            .with_maturity(format!("{}Y", 1 + n * 7 % 30).parse::<Termination>()?)?
            .with_notional(1e6 * f64::from(1 + n % 50))
            .with_fixed_rate(0.036 + 1e-5 * f64::from(n * 13 % 600))
            .build()?;
        let quantity = if n % 3 == 0 { -1.0 } else { 1.0 };
        book = book.add(format!("SWAP-{n}"), swap, quantity);
    }
    Ok((book.attach_market(market.clone()), market))
}

/// Every pillar's log discount factor and every Jacobian entry.
fn solved(calibrated: &Calibrated) -> Vec<f64> {
    let mut out = calibrated.curve.parameters().to_vec();
    if let Some(ladder) = calibrated.provenance.ladder() {
        out.extend(ladder.jacobian().iter().flatten());
    }
    out
}

fn values(rows: &Records) -> Vec<f64> {
    rows["value"].numbers().map_or_default(<[f64]>::to_vec)
}

fn workload(name: &str) -> Outcome<Work> {
    let options = CalibrationOptions::default();
    Ok(match name {
        "solve-12" | "solve-40" | "solve-spline" => {
            let ladder = sofr(if name == "solve-40" { 40 } else { 12 })?;
            let options = CalibrationOptions {
                scheme: if name == "solve-spline" {
                    Interpolation::MonotoneConvex
                } else {
                    Interpolation::LogLinear
                },
                ..options
            };
            let market = MarketContext::new(AS_OF);
            Box::new(move || Ok(solved(&calibrate_on(&market, &ladder, &options)?)))
        }
        "solve-projection" => {
            let market = MarketContext::new(AS_OF);
            let estr = instruments("EUR-ESTR-OIS", &ESTR)?;
            let estr = Curve::Piecewise(calibrate_on(&market, &estr, &options)?.curve);
            let ladder = instruments("EUR-EURIBOR-3M-IRS", &EURIBOR)?;
            Box::new(move || {
                let projection = calibrate_with_on(&market, &ladder, &estr, &options)?;
                Ok(solved(&projection))
            })
        }
        "ladder-12" | "ladder-40" => {
            let (book, _) = book(if name == "ladder-40" { 40 } else { 12 })?;
            Box::new(move || Ok(values(&report_records(&book.report(&[PAR_LADDER], AS_OF)?))))
        }
        "by-trade" => {
            let (book, _) = book(12)?;
            Box::new(move || Ok(values(&book.report_by_trade(&[NPV, DV01], AS_OF)?)))
        }
        "npv" => {
            let (book, market) = book(12)?;
            Box::new(move || Ok(vec![book.npv_on(&market)?]))
        }
        _ => return Err(format!("no workload {name}; try --list").into()),
    })
}

/// FNV-1a over the bits, so one changed last digit changes the digest.
fn digest(values: &[f64]) -> u64 {
    values
        .iter()
        .flat_map(|v| v.to_bits().to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

fn main() -> Outcome<()> {
    let mut arguments = std::env::args().skip(1);
    let name = arguments.next().unwrap_or_else(|| "--list".into());
    if name == "--list" {
        println!("{}", WORKLOADS.join("\n"));
        return Ok(());
    }
    let run = workload(&name)?;
    if let Some(calls) = arguments.next() {
        for _ in 0..calls.parse::<u32>()? {
            black_box(run()?);
        }
        return Ok(());
    }

    // Once untimed for first-use set-up, then samples of several calls each,
    // long enough that the clock's resolution does not matter.
    let out = run()?;
    let start = Instant::now();
    black_box(run()?);
    let once = start.elapsed().max(Duration::from_nanos(100));
    let calls = u32::try_from(Duration::from_millis(10).as_nanos() / once.as_nanos())?.max(1);
    let mut samples = Vec::new();
    for _ in 0..25 {
        let start = Instant::now();
        for _ in 0..calls {
            black_box(run()?);
        }
        samples.push(start.elapsed().as_secs_f64() * 1e6 / f64::from(calls));
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{:.3} {:.3} {:016x} {}",
        samples[0],
        samples[samples.len() / 2],
        digest(&out),
        out.len()
    );
    Ok(())
}
