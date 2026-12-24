//! Explaining the P&L of an option through its last day, in three steps — the
//! Rust twin of `examples/python/workflows/explain_intraday_option_pnl.py`,
//! step for step.
//!
//! What it is: a desk holds 10 calls that expire at 08:00 UTC, and carries them
//! through two windows. In the first they are still held; in the second they
//! settle in cash. The total is the closing value less the opening value plus
//! net cash.
//!
//! Convention: the option expires at an instant and keeps its value until then.
//! The total comes from venue marks. A European Black-76 model explains the
//! move of the opening size, and the change in mark less model is shown beside
//! it.
//!
//! What it shows:
//!   1. an option with an exact expiry, and its model value beside the mark;
//!   2. the hours before expiry, split by theta, delta, gamma, vega and the
//!      rest;
//!   3. the settlement, paid once, and a refusal without it.
//!
//! Limitations: cash-settled options that settle whole at expiry: early
//! exercise and delivery are not covered. The caller supplies marks, forwards,
//! volatilities and the settlement.
//!
//! Market: made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-explain_intraday_option_pnl

use helixrs::{
    ListedOption, ListedOptionTerms, MarkPrice, OptionKind, OptionMarket, OptionSettlement,
    PositionActivity, Result, explain_intraday_pnl,
};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<()> {
    // --- 1. The option -----------------------------------------------------------
    let expiry: Timestamp = "2026-12-25T08:00:00Z".parse().expect("a real time");
    let call = ListedOption::new(ListedOptionTerms {
        underlying: "BTC".into(),
        quote: "USDC".into(),
        strike: 100_000.0,
        expiry,
        kind: OptionKind::Call,
        multiplier: 1.0,
    })?;
    let start = expiry - SignedDuration::from_hours(8);
    let middle = expiry - SignedDuration::from_hours(2);
    let end = expiry + SignedDuration::from_hours(1);
    let fresh = SignedDuration::from_mins(1);
    let market = |time, forward, vol| OptionMarket {
        time,
        forward,
        vol,
        discount: 1.0,
    };
    let mark = |time, price| Some(MarkPrice { time, price });

    let at_start = market(start, 100_500.0, 0.50);
    let at_middle = market(middle, 101_200.0, 0.55);
    let at_expiry = market(expiry, 101_500.0, 0.55);
    println!(
        "model {:.2} against a mark of 920.00, {:.0} hours left",
        call.model_price(&at_start, start)?,
        call.expiry_years(start) * 365.0 * 24.0
    );

    // --- 2. Before expiry --------------------------------------------------------
    let held = PositionActivity {
        opening_quantity: 10.0,
        closing_quantity: 10.0,
        opening_mark: mark(start, 920.0),
        closing_mark: mark(middle, 1_270.0),
        opening_average_entry: Some(800.0),
        opening_market: Some(at_start),
        closing_market: Some(at_middle),
        ..PositionActivity::new("BTC call", call.clone())
    };
    let before = explain_intraday_pnl(&[held], start, middle, fresh)?;
    let why = before.positions[0]
        .option_move
        .expect("both markets were given");
    println!(
        "to 06:00: {} option explained, total {:.2} {}",
        before.option_records().len(),
        before.total(),
        before.settlement.as_deref().unwrap_or("-")
    );
    let parts = [
        ("theta", why.theta),
        ("delta", why.delta),
        ("gamma", why.gamma),
        ("vega", why.vega),
        ("volga", why.volga),
        ("cross", why.cross),
        ("discounting", why.discounting),
        ("higher_order", why.higher_order),
        ("basis_move", why.basis_move),
    ];
    for (part, amount) in parts {
        println!("  {part} {amount:.2}");
    }
    let explained: f64 = parts.iter().map(|(_, amount)| amount).sum();
    assert!((explained - before.positions[0].opening_move).abs() < 1e-6);

    // --- 3. Through expiry -------------------------------------------------------
    let last = PositionActivity {
        opening_quantity: 10.0,
        opening_mark: mark(middle, 1_270.0),
        opening_average_entry: Some(800.0),
        opening_market: Some(at_middle),
        closing_market: Some(at_expiry),
        ..PositionActivity::new("BTC call", call)
    };
    let settled = PositionActivity {
        settlement: Some(OptionSettlement {
            time: expiry,
            quantity: -10.0,
            price: 1_500.0,
        }),
        ..last.clone()
    };
    let after = explain_intraday_pnl(&[settled], middle, end, fresh)?;
    let row = &after.positions[0];
    println!(
        "through expiry: {} position, total {:.2}, cash {:.2}, realised {:.2}",
        after.records().len(),
        row.total,
        row.settlement_cash,
        row.realised.unwrap_or(f64::NAN)
    );
    let unsettled = PositionActivity {
        closing_quantity: 10.0,
        ..last
    };
    let refusal = explain_intraday_pnl(&[unsettled], middle, end, fresh)
        .expect_err("an expired option without a settlement has no value");
    println!("refused: {refusal}");
    Ok(())
}
