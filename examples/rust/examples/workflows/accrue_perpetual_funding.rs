//! Working out the funding of a perpetual future, in five steps.
//!
//! The Rust twin of `examples/python/workflows/accrue_perpetual_funding.py`:
//! an hourly rate from impact prices under the caller's rules, funding accrued
//! as the size and the rate change, the same position paid by the hour, and
//! the payments in the intraday P&L. Step 5 pays an inverse and a quanto
//! perpetual in their own conventions.
//!
//! Run:  cargo run -p helixio-examples --example workflows-accrue_perpetual_funding

use helixrs::{
    FundingPolicy, FundingRate, FundingSource, LinearPerpetual, LinearPerpetualTerms, MarkPrice,
    PositionActivity, PositionFill, Result, accrue_funding, explain_intraday_pnl, funding_premium,
    periodic_funding,
};
use helixrs::{InversePerpetual, InversePerpetualTerms, QuantoPerpetual, QuantoPerpetualTerms};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<()> {
    let start: Timestamp = "2026-12-23T09:00:00Z".parse().expect("a real time");
    let after = |minutes| start + SignedDuration::from_mins(minutes);
    let end = after(180);

    // --- 1. The rate -------------------------------------------------------------
    // A premium is paid away over 8 hours. Interest of 0.01% per 8 hours moves
    // the rate by at most 0.05% per 8 hours, and the hourly rate is capped at
    // 0.1%.
    let policy = FundingPolicy {
        convergence_hours: 8.0,
        interest_rate: 0.000_1 / 8.0,
        interest_bound: 0.000_5 / 8.0,
        min_rate: Some(-0.001),
        max_rate: Some(0.001),
    };
    let mut rates = Vec::new();
    for (minutes, impact_bid, impact_ask, price) in [
        (0, 5_010.0, 5_012.0, 5_000.0),
        (60, 4_999.0, 5_001.0, 5_000.0),
        (120, 4_890.0, 4_900.0, 5_000.0),
    ] {
        let premium = funding_premium(impact_bid, impact_ask, price)?;
        let hourly_rate = policy.hourly_rate(premium)?;
        rates.push(FundingRate {
            time: after(minutes),
            hourly_rate,
            price,
        });
        println!(
            "premium {:.2}%, hourly rate {:.5}%",
            premium * 100.0,
            hourly_rate * 100.0
        );
    }

    // --- 2. Accrued while held ---------------------------------------------------
    // Long 10, 4 of them sold after 90 minutes. Paid once, after two hours.
    let contract = LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "Share index".into(),
        quote: "USD".into(),
        settlement: "USD".into(),
        multiplier: 1.0,
        quantity_increment: None,
    })?;
    let activity = PositionActivity {
        opening_quantity: 10.0,
        closing_quantity: 6.0,
        fills: vec![PositionFill {
            time: after(90),
            quantity: -4.0,
            price: 5_000.0,
            fee: 0.0,
            base_fee: 0.0,
            reference_price: None,
            sequence: 0,
        }],
        ..PositionActivity::new("Share index", contract)
    };
    let source = FundingSource::Rates {
        rates: &rates,
        max_age: SignedDuration::from_hours(1),
    };
    let accrual = accrue_funding(&activity, source, &[after(120)], 0.0, start, end)?;
    println!(
        "{} stretches with one size and one rate",
        accrual.records().len()
    );
    for row in &accrual.segments {
        println!(
            "held {:.0} from {} to {}: {:.4}",
            row.quantity, row.start, row.end, row.amount
        );
    }
    println!(
        "paid {:.4}, still accrued {:.4} {}",
        accrual.paid(),
        accrual.closing_accrued,
        accrual.settlement
    );

    // --- 3. Paid on the size at each hour ----------------------------------------
    let hourly_payments = periodic_funding(&activity, &rates[1..], 1.0, start, end)?;
    let amounts: Vec<_> = hourly_payments
        .iter()
        .map(|p| format!("{:.4}", p.amount))
        .collect();
    println!("paid by the hour: {}", amounts.join(", "));

    // --- 4. In the P&L -----------------------------------------------------------
    let mark = |time| MarkPrice {
        time,
        price: 5_000.0,
    };
    let held = PositionActivity {
        opening_mark: Some(mark(start)),
        closing_mark: Some(mark(end)),
        funding: accrual.payments,
        ..activity
    };
    let report = explain_intraday_pnl(&[held], start, end, SignedDuration::from_mins(1))?;
    println!("funding in the P&L {:.4}", report.positions[0].funding);

    inverse_and_quanto(start, end)?;
    Ok(())
}

/// Step 5: an inverse and a quanto perpetual, funded in their own conventions.
fn inverse_and_quanto(start: Timestamp, end: Timestamp) -> Result<()> {
    // --- 5. Inverse and quanto ---------------------------------------------------
    // Over the same three hours at 0.01% an hour. An inverse long of 10 is charged
    // on the reciprocal price, in BTC: 10 x 100 x 0.0001 x (1/50 000) x 3 = 0.000006
    // BTC. A quanto short of 4 ETH is paid in BTC at 0.05 per USD: 4 x 0.05 x
    // 0.0001 x 3 000 x 3 = 0.18 BTC.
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
    let inverse_long = PositionActivity {
        opening_quantity: 10.0,
        closing_quantity: 10.0,
        ..PositionActivity::new("BTC-INV", inverse)
    };
    let quanto_short = PositionActivity {
        opening_quantity: -4.0,
        closing_quantity: -4.0,
        ..PositionActivity::new("ETH-QUA", quanto)
    };
    let inverse_paid = periodic_funding(
        &inverse_long,
        &[FundingRate {
            time: start,
            hourly_rate: 0.0001,
            price: 50_000.0,
        }],
        3.0,
        start,
        end,
    )?;
    let quanto_paid = periodic_funding(
        &quanto_short,
        &[FundingRate {
            time: start,
            hourly_rate: 0.0001,
            price: 3_000.0,
        }],
        3.0,
        start,
        end,
    )?;
    println!("inverse long paid {:.6} BTC", inverse_paid[0].amount);
    println!("quanto short paid {:.6} BTC", quanto_paid[0].amount);
    Ok(())
}
