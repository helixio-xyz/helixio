//! Perpetuals that pay in the coin or in a third asset, in three steps.
//!
//! The Rust twin of
//! `examples/python/workflows/settle_perpetuals_in_other_assets.py`: an inverse
//! position, a holding it hedges, and a quanto position.
//!
//! Run:  cargo run -p helixio-examples --example workflows-settle_perpetuals_in_other_assets

use helixrs::{
    FundingRate, FundingSource, InversePerpetual, InversePerpetualTerms, LedgerBalance,
    LedgerEvent, LedgerEventKind, PerpetualLedger, QuantoPerpetual, QuantoPerpetualTerms, Result,
    attribute_perpetual,
};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<()> {
    let start: Timestamp = "2026-12-23T00:00:00Z".parse().expect("a real time");
    let after = |hours| start + SignedDuration::from_hours(hours);
    let event = |id: &str, hours, settlement_price, kind| LedgerEvent {
        id: id.into(),
        time: after(hours),
        sequence: 0,
        settlement_price,
        kind,
    };
    let trade = |quantity, price| LedgerEventKind::Trade {
        quantity,
        price,
        fee: 0.0,
    };

    // --- 1. An inverse position --------------------------------------------------
    // 100 USD a contract. The rate is charged on the size over the index.
    let inverse = InversePerpetual::new(InversePerpetualTerms {
        underlying: "BTC".into(),
        quote: "USD".into(),
        multiplier: 100.0,
        quantity_increment: Some(1.0),
    })?;
    let rates = [FundingRate {
        time: start,
        hourly_rate: 0.0001,
        price: 50_000.0,
    }];
    let source = FundingSource::Rates {
        rates: &rates,
        max_age: SignedDuration::from_hours(24),
    };
    let flat = PerpetualLedger::new(inverse, start, LedgerBalance::default())?;
    let events = [
        event("i1", 0, None, trade(100.0, 40_000.0)),
        event("i2", 0, None, trade(300.0, 60_000.0)),
        event("i3", 6, None, trade(-200.0, 62_500.0)),
    ];
    let held = flat.replay(&events, Some(source), after(8))?;
    let balance = held.balance();
    println!(
        "average entry {:.2}",
        balance.average_entry.unwrap_or(f64::NAN)
    );
    println!(
        "cash {:.6} BTC, pending funding {:.6} BTC",
        balance.cash, balance.pending_funding
    );
    let exit = LedgerEventKind::Close {
        price: 50_000.0,
        fee: 0.0,
    };
    let last = [event("i4", 8, Some(50_000.0), exit)];
    let closed = held.replay(&last, Some(source), after(9))?;
    let row = attribute_perpetual("I", "BTC-INVERSE", &flat, &closed, None, None)?;
    println!(
        "closed: trading {:.6}, funding {:.6}, total {:.6} {}",
        row.trading(),
        row.funding(),
        row.total(),
        row.settlement
    );

    // --- 2. A holding hedged -----------------------------------------------------
    let sold = [event("h1", 0, None, trade(-500.0, 50_000.0))];
    let hedge = flat.replay(&sold, None, after(1))?;
    for price in [25_000.0, 50_000.0, 100_000.0] {
        println!(
            "1 BTC and the hedge at {price:.0}: {:.2} USD",
            (1.0 + hedge.unrealised(price)) * price
        );
    }

    // --- 3. A quanto position ----------------------------------------------------
    // Each dollar of move in ETH pays 0.000001 BTC a contract, whatever BTC is worth.
    let quanto = QuantoPerpetual::new(QuantoPerpetualTerms {
        underlying: "ETH".into(),
        quote: "USD".into(),
        settlement: "BTC".into(),
        multiplier: 1.0,
        conversion_rate: 0.000_001,
        quantity_increment: None,
    })?;
    let bought = [event("q1", 0, None, trade(1_000.0, 3_000.0))];
    let paid = PerpetualLedger::new(quanto, start, LedgerBalance::default())?.replay(
        &bought,
        None,
        after(1),
    )?;
    println!(
        "1000 contracts from 3000 to 3150: {:.6} BTC",
        paid.unrealised(3_150.0)
    );
    Ok(())
}
