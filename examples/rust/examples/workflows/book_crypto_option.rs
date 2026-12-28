//! Book and settle a synthetic European call.
//! The Rust twin of `examples/python/workflows/book_crypto_option.py`.
//! Run: cargo run -p helixio-examples --example workflows-book_crypto_option

use helixrs::{CryptoOption, CryptoOptionLedger, ListedOption, ListedOptionTerms, OptionKind};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- 1. Contract ---
    let expiry: Timestamp = "2026-12-25T08:00:00Z".parse()?;
    let cutoff = expiry - SignedDuration::from_mins(5);
    let listed = ListedOption::new(ListedOptionTerms {
        underlying: "BTC".into(),
        quote: "USDC".into(),
        strike: 60_000.,
        expiry,
        kind: OptionKind::Call,
        multiplier: 0.25,
    })?;
    let contract = CryptoOption::new(
        listed,
        cutoff,
        "Composite BTC/USD".into(),
        "USDC".into(),
        "USDC",
    )?;
    let mut ledger = CryptoOptionLedger::new(contract);

    // --- 2. Premium and fee ---
    ledger.fill("buy", cutoff, 2., 400., 3.)?;
    println!("Booking cash {:.2} USDC", ledger.cash("USDC"));

    // --- 3. Expiry and replay ---
    for _ in 0..2 {
        ledger.settle("expiry", expiry, -2., Some(61_000.))?;
    }
    println!(
        "Cash entries {}  P&L {:.2} USDC  Open {:.2}",
        ledger.records().len(),
        ledger.cash("USDC"),
        ledger.quantity()
    );
    Ok(())
}
