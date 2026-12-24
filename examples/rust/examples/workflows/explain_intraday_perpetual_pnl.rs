//! Explaining the P&L of perpetual futures between two UTC times, in four
//! steps — the Rust twin of
//! `examples/python/workflows/explain_intraday_perpetual_pnl.py`, step for step.
//!
//! What it is: a book of linear perpetuals that trades during the window. The
//! total is the closing value less the opening value plus net cash, and the
//! lines say where it came from: the opening position's move, each fill's edge
//! and move since, funding and fees.
//!
//! Convention: sizes are signed, positive for long. Fees are given as amounts
//! paid and reported as P&L, so a fee is negative in the report. Funding is
//! positive when received. An event at the start is in the window; one at the
//! end is not.
//!
//! What it shows:
//!   1. contracts on a coin and on a share, from terms alone;
//!   2. the window: marks, fills and funding;
//!   3. the explain by position and by fill;
//!   4. a stale mark refused with a reason.
//!
//! Limitations: linear perpetuals only. The caller supplies marks and funding
//! cash: nothing here calculates a funding rate.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-explain_intraday_perpetual_pnl

use helixrs::{
    FundingPayment, LinearPerpetual, LinearPerpetualTerms, MarkPrice, PositionActivity,
    PositionFill, Result, explain_intraday_pnl,
};
use jiff::{SignedDuration, Timestamp};

fn contract(underlying: &str, quantity_increment: f64) -> Result<LinearPerpetual> {
    Ok(LinearPerpetual::new(LinearPerpetualTerms {
        underlying: underlying.into(),
        quote: "USDC".into(),
        settlement: "USDC".into(),
        multiplier: 1.0,
        quantity_increment: Some(quantity_increment),
    })?)
}

fn main() -> Result<()> {
    // --- 1. Contracts ------------------------------------------------------------
    let btc = contract("BTC", 0.001)?;
    let aapl = contract("AAPL", 0.01)?;

    // --- 2. The window -----------------------------------------------------------
    // Long 2 BTC, half a coin sold on the way; AAPL bought and sold inside the
    // window, so it needs no mark at either end.
    let start: Timestamp = "2026-12-23T09:00:00Z".parse().expect("a real time");
    let after = |hours| start + SignedDuration::from_hours(hours);
    let end = after(8);
    let fill = |hours, quantity, price, fee, reference| PositionFill {
        time: after(hours),
        quantity,
        price,
        fee,
        base_fee: 0.0,
        reference_price: Some(reference),
        sequence: 0,
    };
    let positions = [
        PositionActivity {
            label: "BTC".into(),
            contract: btc.into(),
            opening_quantity: 2.0,
            closing_quantity: 1.5,
            opening_mark: Some(MarkPrice {
                time: start,
                price: 100_000.0,
            }),
            closing_mark: Some(MarkPrice {
                time: end,
                price: 101_000.0,
            }),
            opening_average_entry: Some(98_000.0),
            fills: vec![fill(3, -0.5, 100_620.0, 20.0, 100_600.0)],
            transfers: vec![],
            funding: vec![FundingPayment {
                time: after(7),
                amount: -15.0,
            }],
            fees: vec![],
        },
        PositionActivity {
            label: "AAPL".into(),
            contract: aapl.into(),
            opening_quantity: 0.0,
            closing_quantity: 0.0,
            opening_mark: None,
            closing_mark: None,
            opening_average_entry: None,
            fills: vec![
                fill(1, 100.0, 250.0, 5.0, 250.05),
                fill(5, -100.0, 252.0, 5.0, 251.98),
            ],
            transfers: vec![],
            funding: vec![],
            fees: vec![],
        },
    ];

    // --- 3. The explain ----------------------------------------------------------
    let fresh = SignedDuration::from_mins(1);
    let report = explain_intraday_pnl(&positions, start, end, fresh)?;
    println!(
        "total {:.2} {}, residual {:.2}",
        report.total(),
        report.settlement.as_deref().unwrap_or("-"),
        report.residual().abs()
    );
    println!(
        "{} positions, {} fills",
        report.records().len(),
        report.fill_records().len()
    );
    for row in &report.positions {
        println!(
            "{}: total {:.2} = opening {:.2} + edge {:.2} + move since {:.2} + funding {:.2} + fees {:.2}",
            row.label,
            row.total,
            row.opening_move,
            row.fill_edge.unwrap_or(f64::NAN),
            row.fill_move.unwrap_or(f64::NAN),
            row.funding,
            row.fees
        );
        println!(
            "{}: realised {:.2}, unrealised change {:.2}",
            row.label,
            row.realised.unwrap_or(f64::NAN),
            row.unrealised_change.unwrap_or(f64::NAN)
        );
    }
    assert!((report.total() - 1_965.0).abs() < 1e-6);

    // --- 4. A stale mark ---------------------------------------------------------
    if let Err(refusal) = explain_intraday_pnl(&positions, start, after(9), fresh) {
        println!("refused: {refusal}");
    }
    Ok(())
}
