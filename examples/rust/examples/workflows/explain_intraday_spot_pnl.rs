//! Explaining the P&L of a spot holding that moves between accounts, in three
//! steps — the Rust twin of
//! `examples/python/workflows/explain_intraday_spot_pnl.py`, step for step.
//!
//! What it is: one account buys ETH, sells part of it and sends part to
//! another account. The total is the closing value less the opening value plus
//! net cash, and a transfer counts at the price it moved at, so it adds nothing
//! when it happens.
//!
//! Convention: sizes are signed, positive for bought or received. A fee taken
//! in ETH reduces the holding and is charged at the fill's price. Fees are
//! negative in the report.
//!
//! What it shows:
//!   1. a purchase with its fee in ETH, a sale and a transfer;
//!   2. each account's P&L, the transferred part never realised;
//!   3. the same total as one account that never made the transfer.
//!
//! Limitations: holdings only: a borrowed asset is refused. The caller supplies
//! marks.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-explain_intraday_spot_pnl

use helixrs::{
    MarkPrice, PositionActivity, PositionFill, PositionTransfer, Result, SpotPair,
    explain_intraday_pnl,
};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<()> {
    // --- 1. Two accounts ---------------------------------------------------------
    let eth = SpotPair::new("ETH", "USDC")?;
    let start: Timestamp = "2026-12-23T09:00:00Z".parse().expect("a real time");
    let after = |hours| start + SignedDuration::from_hours(hours);
    let end = after(8);
    let account = |label: &str, closing_quantity, fills, transfers| PositionActivity {
        label: label.into(),
        contract: eth.clone().into(),
        opening_quantity: 0.0,
        closing_quantity,
        opening_mark: None,
        closing_mark: Some(MarkPrice {
            time: end,
            price: 2_200.0,
        }),
        opening_average_entry: None,
        fills,
        transfers,
        funding: vec![],
        fees: vec![],
    };
    let fill = |hours, quantity, price, fee, base_fee| PositionFill {
        time: after(hours),
        quantity,
        price,
        fee,
        base_fee,
        reference_price: None,
        sequence: 0,
    };
    let sent = |quantity, average_entry| PositionTransfer {
        time: after(4),
        quantity,
        price: 2_150.0,
        average_entry,
        sequence: 0,
    };
    let trades = vec![
        fill(1, 2.0, 2_000.0, 0.0, 0.002),
        fill(2, -0.5, 2_100.0, 1.05, 0.0),
    ];
    let trading = account("trading", 0.498, trades.clone(), vec![sent(-1.0, None)]);
    let custody = account("custody", 1.0, vec![], vec![sent(1.0, Some(2_000.0))]);

    // --- 2. The explain ----------------------------------------------------------
    let fresh = SignedDuration::from_mins(1);
    let report = explain_intraday_pnl(&[trading, custody], start, end, fresh)?;
    println!(
        "{} accounts, total {:.2} {}",
        report.records().len(),
        report.total(),
        report.settlement.as_deref().unwrap_or("-")
    );
    for row in &report.positions {
        println!(
            "{}: total {:.2} = realised {:.2} + unrealised change {:.2} + transferred {:.2} + fees {:.2}",
            row.label,
            row.total,
            row.realised.unwrap_or(f64::NAN),
            row.unrealised_change.unwrap_or(f64::NAN),
            row.unrealised_transferred.unwrap_or(f64::NAN),
            row.fees
        );
    }

    // --- 3. Without the transfer -------------------------------------------------
    let whole = account("one account", 1.498, trades, vec![]);
    let one = explain_intraday_pnl(&[whole], start, end, fresh)?;
    println!("in one account: {:.2}", one.total());
    assert!((one.total() - report.total()).abs() < 1e-6);
    Ok(())
}
