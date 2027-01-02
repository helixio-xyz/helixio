//! Fitting a volatility surface to a crypto option chain, in five steps — the
//! Rust twin of `examples/python/workflows/fit_listed_vols.py`, step for step.
//!
//! What it is: a desk has BTC option volatilities for three expiries, the first
//! a day away. It fits a surface, reads it by strike and by delta, moves spot,
//! and values an option an hour before it expires.
//!
//! Convention: expiries are UTC times and a year is 365 days. Quotes are
//! lognormal volatilities, deltas are forward deltas. Raw SVI fits each expiry
//! alone; SSVI fits them together under bounds that rule out arbitrage.
//!
//! What it shows:
//!   1. three chains, each with its own forward, discount factor and time;
//!   2. both fits side by side, with the errors and the quote set aside;
//!   3. volatility by strike and delta, listed or between expiries;
//!   4. a 5% rise in spot, with the smile held by strike and by delta;
//!   5. Greeks an hour before expiry under each.
//!
//! Limitations: cash-settled European options. The caller supplies forwards and
//! discount factors. An average-price settlement window is not modelled.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-fit_listed_vols

use helixrs::market::frame::{Column, Records};
use helixrs::{
    DeltaConvention, DeltaQuote, ListedOption, ListedOptionTerms, ListedVolSpec, OptionChain,
    OptionKind, OptionQuote, OptionQuoteConvention, SmileDynamics, calibrate_listed_vols,
};
use jiff::{SignedDuration, Timestamp};

/// Three expiries' quotes, strikes in thousands. The 90,000 put has no bid.
fn chains(now: Timestamp, [day, week, month]: [Timestamp; 3]) -> [OptionChain; 3] {
    let chain = |expiry, forward: f64, discount, strikes: &[f64], quoted: &[f64]| OptionChain {
        expiry,
        time: now,
        forward,
        discount,
        quote_convention: OptionQuoteConvention::Vol,
        quotes: strikes
            .iter()
            .zip(quoted)
            .map(|(thousands, &value)| {
                let strike = thousands * 1e3;
                let kind = if strike < forward {
                    OptionKind::Put
                } else {
                    OptionKind::Call
                };
                OptionQuote {
                    strike,
                    kind,
                    value,
                    weight: 1.0,
                }
            })
            .collect(),
    };
    [
        chain(
            day,
            100_000.0,
            0.9999,
            &[90.0, 94.0, 96.0, 98.0, 100.0, 102.0, 104.0, 106.0],
            &[0.0, 0.62, 0.565, 0.52, 0.495, 0.5, 0.525, 0.56],
        ),
        chain(
            week,
            100_050.0,
            0.9996,
            &[88.0, 92.0, 96.0, 100.0, 104.0, 108.0, 112.0],
            &[0.66, 0.6, 0.545, 0.505, 0.5, 0.52, 0.55],
        ),
        chain(
            month,
            100_500.0,
            0.9965,
            &[70.0, 80.0, 90.0, 100.0, 110.0, 120.0, 140.0],
            &[0.74, 0.66, 0.585, 0.535, 0.525, 0.54, 0.595],
        ),
    ]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- 1. The chains -----------------------------------------------------------
    let now: Timestamp = "2026-12-28T08:00:00Z".parse()?;
    let after = |days: i64| now + SignedDuration::from_hours(24 * days);
    let (day, week, month) = (after(1), after(4), after(32));
    let chains = chains(now, [day, week, month]);
    println!(
        "{} expiries, the first in {} hours",
        chains.len(),
        day.duration_since(now).as_hours()
    );

    // --- 2. The fits -------------------------------------------------------------
    let fit = calibrate_listed_vols(
        "BTC",
        "USDC",
        DeltaConvention::Fwd,
        &chains,
        &ListedVolSpec::default(),
    )?;
    let rows = fit.parameters();
    let text = |rows: &Records, name: &str| -> Vec<String> {
        let column = rows.column(name).and_then(Column::text);
        column.expect("a text column").to_vec()
    };
    let number = |rows: &Records, name: &str| -> Vec<f64> {
        let column = rows.column(name).and_then(Column::numbers);
        column.expect("a number column").to_vec()
    };
    let (models, expiries) = (text(&rows, "model"), text(&rows, "expiry"));
    for ((model, expiry), rms) in models.iter().zip(&expiries).zip(number(&rows, "rms_error")) {
        println!(
            "  {model} {expiry}: RMS error {:.2} vol points",
            rms * 100.0
        );
    }
    let rejected = fit.rejected_records();
    println!(
        "rejected {:.0} {}: {}",
        number(&rejected, "strike")[0],
        text(&rejected, "kind")[0],
        text(&rejected, "reason")[0]
    );
    println!("arbitrage found: {}", fit.arbitrage_records().len());

    // --- 3. Views ----------------------------------------------------------------
    let surface = &fit.svi;
    for (name, expiry) in [("1 day", day), ("2 days", after(2)), ("32 days", month)] {
        println!(
            "{name}: 95,000 strike {:.3}, ATM {:.3}, 25-delta risk reversal {:.3}, butterfly {:.3}",
            surface.vol(95_000.0, expiry)?,
            surface.vol_at(DeltaQuote::Atm, expiry)?,
            surface.risk_reversal(0.25, expiry)?,
            surface.butterfly(0.25, expiry)?
        );
    }

    // --- 4. A spot move ----------------------------------------------------------
    let both = [SmileDynamics::StickyStrike, SmileDynamics::StickyDelta];
    for dynamics in both {
        let moved = surface.with_spot_shock(0.05, dynamics)?;
        println!(
            "spot up 5%, {dynamics}: 100,000 strike {:.3}, 25P {:.3}",
            moved.vol(100_000.0, week)?,
            moved.vol_at(DeltaQuote::Put(0.25), week)?
        );
    }

    // --- 5. An hour before expiry ------------------------------------------------
    let call = ListedOption::new(ListedOptionTerms {
        underlying: "BTC".to_owned(),
        quote: "USDC".to_owned(),
        strike: 100_500.0,
        expiry: day,
        kind: OptionKind::Call,
        multiplier: 1.0,
    })?;
    let late = day - SignedDuration::from_hours(1);
    for dynamics in both {
        let g = surface.greeks(&call, late, dynamics)?;
        println!(
            "{dynamics}: price {:.1}, delta {:.4}, gamma {:.3} per 1,000, vega {:.2}",
            g.price,
            g.delta,
            g.gamma * 1e3,
            g.vega / 100.0
        );
    }
    let g = surface.greeks(&call, late, SmileDynamics::StickyDelta)?;
    println!("theta {:.1} an hour", g.theta / 24.0);
    let model = call.model_price(&surface.option_market(&call, late)?, late)?;
    assert!((model - g.price).abs() < 1e-9);
    Ok(())
}
