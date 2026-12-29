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
//!   4. a stale mark refused with a reason;
//!   5. an inverse and a quanto perpetual, each in its own settlement asset.
//!
//! Limitations: steps 1 to 4 use linear perpetuals; step 5 explains an inverse
//! and a quanto one on their own, since their settlement assets differ. The
//! caller supplies marks and funding cash: nothing here calculates a funding
//! rate.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-explain_intraday_perpetual_pnl

use helixrs::{
    FundingPayment, InversePerpetual, InversePerpetualTerms, LinearPerpetual, LinearPerpetualTerms,
    MarkPrice, PositionActivity, PositionFill, QuantoPerpetual, QuantoPerpetualTerms, Result,
    explain_intraday_pnl,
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
            funding: vec![FundingPayment {
                time: after(7),
                amount: -15.0,
            }],
            ..PositionActivity::new("BTC", btc)
        },
        PositionActivity {
            fills: vec![
                fill(1, 100.0, 250.0, 5.0, 250.05),
                fill(5, -100.0, 252.0, 5.0, 251.98),
            ],
            ..PositionActivity::new("AAPL", aapl)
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

    inverse_and_quanto(start, end, fresh, after)?;
    Ok(())
}

/// Step 5: an inverse and a quanto perpetual, each explained in its own asset.
fn inverse_and_quanto(
    start: Timestamp,
    end: Timestamp,
    fresh: SignedDuration,
    after: impl Fn(i64) -> Timestamp,
) -> Result<()> {
    // --- 5. Inverse and quanto ---------------------------------------------------
    // Explained one at a time, as each settles in its own asset. An inverse short
    // of 10 sold at 50 000 and 4 bought back at 48 000, marked 45 000, makes
    // 1/450 - 1/1800 = 1/600 BTC. A quanto long of 4 ETH bought at 3 000 and 1 sold
    // at 3 200, marked 3 300, makes 4 x 300 x 0.05 - 1 x 100 x 0.05 = 55 BTC.
    let inverse = InversePerpetual::new(InversePerpetualTerms {
        underlying: "BTC".into(),
        quote: "USD".into(),
        multiplier: 100.0,
        quantity_increment: None,
    })?;
    let quanto = QuantoPerpetual::new(QuantoPerpetualTerms {
        underlying: "ETH".into(),
        quote: "USD".into(),
        settlement: "BTC".into(),
        multiplier: 1.0,
        conversion_rate: 0.05,
        quantity_increment: None,
    })?;
    let execution = |hours, quantity, price| PositionFill {
        time: after(hours),
        quantity,
        price,
        fee: 0.0,
        base_fee: 0.0,
        reference_price: None,
        sequence: 0,
    };
    let inverse_short = PositionActivity {
        closing_quantity: -6.0,
        closing_mark: Some(MarkPrice {
            time: end,
            price: 45_000.0,
        }),
        fills: vec![execution(1, -10.0, 50_000.0), execution(4, 4.0, 48_000.0)],
        ..PositionActivity::new("BTC-INV", inverse)
    };
    let quanto_long = PositionActivity {
        closing_quantity: 3.0,
        closing_mark: Some(MarkPrice {
            time: end,
            price: 3_300.0,
        }),
        fills: vec![execution(1, 4.0, 3_000.0), execution(4, -1.0, 3_200.0)],
        ..PositionActivity::new("ETH-QUA", quanto)
    };
    for (label, position) in [("BTC-INV", inverse_short), ("ETH-QUA", quanto_long)] {
        let one = explain_intraday_pnl(&[position], start, end, fresh)?;
        println!(
            "{label}: total {:.6} {}",
            one.total(),
            one.settlement.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}
