//! Replaying a perpetual position's events into its cash, in three steps.
//!
//! The Rust twin of `examples/python/workflows/replay_perpetual_ledger.py`: a
//! position settled, reversed, partly closed and closed, where its cash came
//! from, and the same events delivered again.
//!
//! Run:  cargo run -p helixio-examples --example workflows-replay_perpetual_ledger

use helixrs::{
    FundingRate, FundingSource, LedgerBalance, LedgerEvent, LedgerEventKind, LinearPerpetual,
    LinearPerpetualTerms, PerpetualLedger, Result,
};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<()> {
    let start: Timestamp = "2026-12-23T09:00:00Z".parse().expect("a real time");
    let after = |hours| start + SignedDuration::from_hours(hours);

    // --- 1. The events -----------------------------------------------------------
    // A long position pays 0.001% of the index an hour.
    let contract = LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "Share index".into(),
        quote: "USD".into(),
        settlement: "USD".into(),
        multiplier: 1.0,
        quantity_increment: None,
    })?;
    let rates = [FundingRate {
        time: start,
        hourly_rate: 0.000_01,
        price: 5_000.0,
    }];
    let event = |id: &str, hours, settlement_price, kind| LedgerEvent {
        id: id.into(),
        time: after(hours),
        sequence: 0,
        settlement_price,
        kind,
    };
    let trade = |quantity, price, fee| LedgerEventKind::Trade {
        quantity,
        price,
        fee,
    };
    let exit = LedgerEventKind::Close {
        price: 5_080.0,
        fee: 1.5,
    };
    let events = [
        event("t1", 0, None, trade(10.0, 5_000.0, 5.0)),
        event("s1", 8, Some(5_040.0), LedgerEventKind::Settlement),
        event("t2", 12, Some(5_050.0), trade(-15.0, 5_060.0, 7.0)),
        event("t3", 16, Some(5_035.0), trade(2.0, 5_030.0, 1.0)),
        event("t4", 20, Some(5_075.0), exit),
    ];
    let opening = LedgerBalance {
        cash: 10_000.0,
        ..LedgerBalance::default()
    };
    let opened = PerpetualLedger::new(contract, start, opening)?;
    let source = FundingSource::Rates {
        rates: &rates,
        max_age: SignedDuration::from_hours(24),
    };
    let ledger = opened.replay(&events, Some(source), after(24))?;
    for row in ledger.entries() {
        let prices = match (row.average_entry, row.settlement_price) {
            (Some(entry), Some(settled)) => format!("entry {entry:.2}, settled at {settled:.2}"),
            _ => "flat".to_owned(),
        };
        println!(
            "{} {}: trading {:.2}, funding {:.2}, held {:.0}, {prices}",
            row.event.id,
            row.event.kind.name(),
            row.trading,
            row.funding,
            row.quantity
        );
    }

    // --- 2. Where the cash came from ---------------------------------------------
    let balance = ledger.balance();
    println!(
        "cash {:.2} = 10000.00 + trading {:.2} + funding {:.2} - fees {:.2}",
        balance.cash, balance.trading_settled, balance.funding_settled, balance.fees
    );
    println!("accrued after the close {:.2}", balance.pending_funding);

    // --- 3. Delivered again ------------------------------------------------------
    let again = ledger.replay(&events, None, after(25))?;
    println!(
        "cash after a second delivery {:.2}, {} events applied",
        again.balance().cash,
        again.records().len()
    );
    Ok(())
}
