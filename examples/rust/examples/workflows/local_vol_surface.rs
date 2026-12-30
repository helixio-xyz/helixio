//! Dupire local volatility read off a crypto volatility surface, in four steps
//! — the Rust twin of `examples/python/workflows/local_vol_surface.py`, step for
//! step.
//!
//! What it is: a desk has a BTC volatility surface for three expiries. It reads
//! the local volatility a Dupire model would need at strikes around the money,
//! checks where that reading fails, and then shows the failures on a surface
//! that falls in time.
//!
//! Convention: expiries are UTC times and a year is 365 days. Local volatility
//! is a decimal per year, read at a strike and expiry from the surface's forward.
//!
//! What it shows:
//!   1. the surface, one smile per expiry;
//!   2. local and implied volatility at three strikes between the expiries;
//!   3. a log-moneyness grid on which the desk surface admits local volatility;
//!   4. a surface whose total variance falls with time, and where it is refused.
//!
//! Limitations: local volatility is read from the surface's own total variance
//! by one-sided differences. It is not a repricer: calibration options are not
//! repriced under the local volatility here.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-local_vol_surface

use helixrs::{
    DeltaConvention, ListedVolSlice, ListedVolSurface, OptionQuoteConvention, SviParameters,
    local_vol, local_vol_regions,
};
use jiff::{SignedDuration, Timestamp};

const YEAR_HOURS: f64 = 365.0 * 24.0;

/// A smile whose total variance at the money is vol² over the time left.
fn smile(vol: f64, hours: f64) -> SviParameters {
    let w = vol * vol * hours / YEAR_HOURS;
    let s = w.sqrt();
    let (b, rho, m, sigma) = (0.35 * s, -0.3, 0.2 * s, s);
    let a = w - b * s * (-rho * 0.2 + 1.04_f64.sqrt());
    SviParameters::new(a, b, rho, m, sigma).unwrap()
}

/// One listed surface from `(hours, vol, forward, discount)` terms.
fn surface(now: Timestamp, terms: &[(f64, f64, f64, f64)]) -> ListedVolSurface {
    let slices = terms
        .iter()
        .map(|&(hours, vol, forward, discount)| ListedVolSlice {
            expiry: now + SignedDuration::from_secs_f64(hours * 3600.0),
            time: now,
            forward,
            discount,
            quote_convention: OptionQuoteConvention::Vol,
            svi: smile(vol, hours),
        })
        .collect();
    ListedVolSurface::new("BTC", "USDC", DeltaConvention::Fwd, slices).unwrap()
}

fn main() {
    // --- 1. The surface ----------------------------------------------------------
    let now: Timestamp = "2026-12-28T08:00:00Z".parse().unwrap();
    let desk = surface(
        now,
        &[
            (24.0, 0.50, 100_000.0, 0.9999),
            (168.0, 0.55, 100_200.0, 0.999),
            (720.0, 0.60, 101_000.0, 0.996),
        ],
    );
    println!("{} expiries, observed at 08:00 UTC", desk.slices().len());

    // --- 2. Local and implied volatility ----------------------------------------
    // Between the listed expiries, so the reading does not sit on a kink.
    for hours in [12.0, 96.0, 400.0] {
        let expiry = now + SignedDuration::from_secs_f64(hours * 3600.0);
        for strike in [95_000.0, 100_000.0, 105_000.0] {
            let local = local_vol(&desk, expiry, strike).unwrap();
            let implied = desk.vol(strike, expiry).unwrap();
            println!("{hours:>3.0}h strike {strike:.0}: local {local:.4}, implied {implied:.4}");
        }
    }

    // --- 3. Where local volatility is read ---------------------------------------
    let grid: Vec<f64> = (-20..=20).map(|i| 0.05 * f64::from(i)).collect();
    let regions = local_vol_regions(&desk, &grid).unwrap();
    println!("desk regions on the grid: {}", regions.len());

    // --- 4. A surface that falls in time -----------------------------------------
    let falling = surface(
        now,
        &[(168.0, 0.90, 100_000.0, 1.0), (336.0, 0.50, 100_000.0, 1.0)],
    );
    let found = local_vol_regions(&falling, &grid).unwrap();
    let mut issues: Vec<String> = found.iter().map(|r| r.issue.to_string()).collect();
    issues.sort();
    issues.dedup();
    let largest = found.iter().map(|r| r.amount).fold(f64::INFINITY, f64::min);
    println!(
        "falling regions on the grid: {}, all {}",
        found.len(),
        issues.join(", ")
    );
    println!("  largest fall {largest:.4} per year in total variance");
    let refused = local_vol(
        &falling,
        now + SignedDuration::from_secs_f64(250.0 * 3600.0),
        100_000.0,
    );
    match refused {
        Err(error) => println!("250h at 100,000 refused: {error}"),
        Ok(v) => println!("250h at 100,000: {v}"),
    }
}
