//! Exporting the data of volatility and probability charts, in five steps — the
//! Rust twin of `examples/python/workflows/export_vol_chart_data.py`, step for step.
//!
//! What it is: a desk has fitted a share's volatility surface and draws it with
//! its own tools. It takes one table per chart: smiles, a surface, a term
//! structure, a fan of prices and a probability curve.
//!
//! Convention: expiries are UTC times and a year is 365 days. Volatilities are
//! lognormal decimals. Probabilities are those option prices imply, under the
//! forward measure. They carry a risk premium and are not a forecast.
//!
//! What it shows:
//!   1. a surface of three expiries;
//!   2. smiles, each over its own strikes, and a grid of shared strikes;
//!   3. volatility at the forward, by expiry;
//!   4. the median price and the middle 80% at monthly dates, listed or not;
//!   5. the density and the probability below each price.
//!
//! Limitations: Helixio draws no charts. Each table is a `Records`, read column
//! by column.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-export_vol_chart_data

use helixrs::market::frame::{Column, Records};
use helixrs::{
    DeltaConvention, ListedVolSlice, ListedVolSurface, OptionQuoteConvention, SviParameters,
};
use jiff::{SignedDuration, Timestamp};

fn show(name: &str, table: &Records, picked: &[usize]) {
    let columns: Vec<_> = table.columns().collect();
    println!("{name}: {} rows of {}", table.len(), columns.join(", "));
    for &i in picked {
        let expiry = table.column("expiry").and_then(Column::text);
        let cells: Vec<_> = columns
            .iter()
            .filter_map(|name| {
                let value = table.column(name)?.numbers()?[i];
                Some(format!("{name} {value:.4}"))
            })
            .collect();
        let expiry = expiry.map_or(String::new(), |times| format!("{}: ", times[i]));
        println!("  {expiry}{}", cells.join(", "));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- 1. The surface ----------------------------------------------------------
    let now: Timestamp = "2026-12-28T21:00:00Z".parse()?;
    let after = |days: i64| now + SignedDuration::from_hours(24 * days);
    // Days to expiry, forward, and the SVI parameters a fit returns.
    let slices = [
        (30, 251.0, [0.0015, 0.045, -0.45, 0.010, 0.080]),
        (90, 253.0, [0.0050, 0.080, -0.50, 0.020, 0.140]),
        (180, 256.0, [0.0110, 0.110, -0.55, 0.030, 0.200]),
    ]
    .map(|(days, forward, [a, b, rho, m, sigma])| ListedVolSlice {
        expiry: after(days),
        time: now,
        forward,
        discount: 1.0,
        quote_convention: OptionQuoteConvention::Vol,
        svi: SviParameters {
            a,
            b,
            rho,
            m,
            sigma,
        },
    });
    let count = slices.len();
    let surface = ListedVolSurface::new("SYN", "USD", DeltaConvention::Fwd, slices.to_vec())?;
    println!(
        "{count} expiries, {} arbitrage conditions failed",
        surface.arbitrage_records().len()
    );

    // --- 2. Smiles and a surface -------------------------------------------------
    // Plot vol against strike or log_moneyness, one line per expiry.
    let listed: Vec<_> = surface.slices().iter().map(|s| s.expiry).collect();
    show(
        "smiles",
        &surface.vol_records(None, &listed)?,
        &[0, 50, 100],
    );
    // The same strikes at every date make a grid for a heat map or a 3D surface.
    let strikes: Vec<f64> = (0..11).map(|i| 200.0 + 10.0 * f64::from(i)).collect();
    let months: Vec<_> = (1..7).map(|i| after(30 * i)).collect();
    let grid = surface.vol_records(Some(&strikes), &months)?;
    show("surface", &grid, &[0, 65]);

    // --- 3. The term structure ---------------------------------------------------
    show("term structure", &surface.term_structure(), &[0, 1, 2]);

    // --- 4. The fan --------------------------------------------------------------
    // One line per probability. Shade between the 10% and the 90% line.
    let fan = surface.quantile_records(&[0.1, 0.5, 0.9], &months)?;
    show("fan", &fan, &[0, 1, 2]);

    // --- 5. The probability curve ------------------------------------------------
    let price = surface.distribution(months[2])?;
    let prices = price.prices(101, 0.005)?;
    show("probabilities", &price.records(&prices), &[0, 50, 100]);
    assert!((price.probability_below(prices[0]) - 0.005).abs() < 1e-9);
    assert!((price.probability_above(prices[100]) - 0.005).abs() < 1e-9);
    Ok(())
}
