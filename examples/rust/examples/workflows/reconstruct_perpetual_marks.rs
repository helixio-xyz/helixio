//! Impact prices from an order book, and a perpetual's mark rebuilt from its
//! observations, in six steps.
//!
//! The Rust twin of `examples/python/workflows/reconstruct_perpetual_marks.py`:
//! the impact bid and ask of a synthetic book over a set notional, the mark of a
//! perpetual rebuilt from perp and spot observations with both band edges and a
//! reference series, and the impact prices as the premium of a valuation.
//!
//! Derive's public pages, docs.derive.xyz/perpetuals, docs.derive.xyz/perp-funding
//! and docs.derive.xyz/supported-products, read on 30 December 2026, give the
//! 30-minute window, the 94% to 106% band and an impact notional of 4000, but do
//! not say which perp price the premium uses, whether the notional is quote or
//! contracts, or whether the clamp is against index or spot. The perp price stays
//! unresolved here. Everything else is made up.
//!
//! Run:  cargo run -p helixio-examples --example workflows-reconstruct_perpetual_marks

use helixrs::{
    BookLevel, ImpactNotional, LedgerBalance, LinearPerpetual, LinearPerpetualTerms,
    MarkObservation, MarkProfile, OrderBook, PerpetualLedger, PerpetualPrices, impact_prices,
    reconcile_marks, reconstruct_mark, value_perpetual,
};
use jiff::{SignedDuration, Timestamp};

fn origin() -> Timestamp {
    "2026-12-30T00:00:00Z".parse().expect("a real time")
}

fn at(minutes: i64) -> Timestamp {
    origin() + SignedDuration::from_mins(minutes)
}

#[allow(clippy::too_many_lines)] // the six steps are written out in order on purpose
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- 1. Impact prices ---------------------------------------------------------
    let book = OrderBook {
        time: origin(),
        bids: vec![
            BookLevel {
                price: 100.0,
                quantity: 2.0,
            },
            BookLevel {
                price: 99.0,
                quantity: 3.0,
            },
        ],
        asks: vec![
            BookLevel {
                price: 101.0,
                quantity: 1.0,
            },
            BookLevel {
                price: 102.0,
                quantity: 4.0,
            },
        ],
    };
    let by_contracts = impact_prices(&book, ImpactNotional::Contracts(3.0))?;
    println!(
        "3 contracts: impact bid {:.4}, impact ask {:.4}",
        by_contracts.impact_bid, by_contracts.impact_ask
    );
    let by_quote = impact_prices(
        &book,
        ImpactNotional::Quote {
            amount: 300.0,
            multiplier: 1.0,
        },
    )?;
    println!(
        "300 quote: impact bid {:.4}, impact ask {:.4}",
        by_quote.impact_bid, by_quote.impact_ask
    );
    match impact_prices(&book, ImpactNotional::Contracts(10.0)) {
        Ok(_) => println!("refused: none"),
        Err(refusal) => println!("refused: {refusal}"),
    }

    // --- 2. The mark profile ------------------------------------------------------
    let profile = MarkProfile {
        perp_price: "unresolved".into(),
        window: SignedDuration::from_mins(30),
        lower_ratio: 0.94,
        upper_ratio: 1.06,
        max_gap: None,
    };
    println!(
        "profile: 30 minute window, band 94% to 106% of spot, perp price {}",
        profile.perp_price
    );

    // --- 3. A mark over uneven intervals ------------------------------------------
    let obs = |minutes, perp, spot| MarkObservation {
        time: at(minutes),
        perp,
        spot,
    };
    let series = [
        obs(0, 101.0, 100.0),
        obs(10, 100.5, 100.0),
        obs(25, 103.0, 100.0),
        obs(60, 110.0, 100.0),
        obs(120, 90.0, 100.0),
    ];
    let clamp_name = |clamp: Option<helixrs::ClampBound>| match clamp {
        Some(helixrs::ClampBound::Lower) => "lower",
        Some(helixrs::ClampBound::Upper) => "upper",
        None => "None",
    };
    let mid = reconstruct_mark(&series, at(30), &profile)?;
    println!(
        "at 30 min: premium {:.4}, mark {:.4}, clamp {}",
        mid.premium,
        mid.mark,
        clamp_name(mid.clamp)
    );

    // --- 4. Both band edges -------------------------------------------------------
    let high = reconstruct_mark(&series, at(90), &profile)?;
    println!(
        "at 90 min: unclamped {:.4}, mark {:.4}, clamp {}",
        high.unclamped,
        high.mark,
        clamp_name(high.clamp)
    );
    let low = reconstruct_mark(&series, at(150), &profile)?;
    println!(
        "at 150 min: unclamped {:.4}, mark {:.4}, clamp {}",
        low.unclamped,
        low.mark,
        clamp_name(low.clamp)
    );

    // --- 5. Against a reference series --------------------------------------------
    let references = [(30, 101.0), (90, 100.0), (5, 100.0)];
    let pairs: Vec<(Timestamp, f64)> = references
        .iter()
        .map(|&(minute, mark)| (at(minute), mark))
        .collect();
    let rows = reconcile_marks(&series, &profile, &pairs)?;
    for ((minute, _), row) in references.iter().zip(&rows) {
        match (row.difference(), &row.reason) {
            (Some(difference), _) => println!("{minute} min: difference {difference:.4}"),
            (None, Some(reason)) => println!("{minute} min: no mark, {reason}"),
            (None, None) => println!("{minute} min: no mark"),
        }
    }

    // --- 6. The impact prices in a valuation --------------------------------------
    let contract = LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "BTC".into(),
        quote: "USDC".into(),
        settlement: "USDC".into(),
        multiplier: 1.0,
        quantity_increment: None,
    })?;
    let ledger = PerpetualLedger::new(contract, origin(), LedgerBalance::default())?;
    let reading = PerpetualPrices {
        index: Some(99.0),
        spot: Some(99.0),
        impact_bid: Some(by_contracts.impact_bid),
        impact_ask: Some(by_contracts.impact_ask),
        ..PerpetualPrices::new(origin())
    };
    let valued = value_perpetual(&ledger, &reading, 8.0, SignedDuration::ZERO)?;
    println!(
        "premium at spot 99: {:.6}",
        valued.premium.expect("the impact prices give a premium")
    );
    Ok(())
}
