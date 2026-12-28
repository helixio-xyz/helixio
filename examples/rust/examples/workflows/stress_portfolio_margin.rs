//! Margining options, a perpetual and collateral together, in four steps.
//!
//! The Rust twin of `examples/python/workflows/stress_portfolio_margin.py`: a
//! short put with and without its hedge, what the hedge offsets, a feed losing
//! confidence, and two stresses of the caller's own beside the margin.
//!
//! The rules are Derive's published BTC parameters as read on 2026-12-28,
//! <https://docs.derive.xyz/portfolio-margin-parameters>, and may have changed.
//!
//! Run:  cargo run -p helixio-examples --example workflows-stress_portfolio_margin

use helixrs::{
    AccountMarginRules, CloseoutAssumption, ForwardRules, LinearPerpetual, LinearPerpetualTerms,
    ListedOption, ListedOptionTerms, LossSource, MarginAccount, MarginBucket, MarginCollateral,
    MarginOption, MarginPerpetual, MarginRate, MarginScenario, MarginVolShock, OptionDiscountRules,
    OptionKind, Result, SkewRules, UnderlyingMarginRules, UnderlyingStress, VolShockRules,
    closeout_cost, portfolio_margin, stress_margin_account,
};
use jiff::{SignedDuration, Timestamp};

fn rate(initial: f64, maintenance: f64) -> MarginRate {
    MarginRate {
        initial,
        maintenance,
    }
}

// --- The rules -------------------------------------------------------------------
fn rules() -> UnderlyingMarginRules {
    let mut scenarios = MarginScenario::grid(0.035, 4);
    for (spot_shock, dampening) in [
        (-0.66, 0.122_624),
        (-0.33, 0.245),
        (0.5, 0.161_741),
        (1.0, 0.080_871),
        (2.0, 0.020_218),
        (3.0, 0.008_976),
        (4.0, 0.005_044),
        (5.0, 0.003_228),
    ] {
        scenarios.push(MarginScenario {
            spot_shock,
            vol_shock: MarginVolShock::Up,
            dampening,
        });
    }
    UnderlyingMarginRules {
        scenarios,
        vol_shock: VolShockRules {
            up: 0.40,
            down: 0.25,
            short_term_power: 0.3,
            long_term_power: 0.13,
            min_days: 1.0,
            min_vol_up: 0.5,
            // The source's worked example floors down shocks too. Its parameter table
            // floors up shocks only, which is min_vol_down: 0.0.
            min_vol_down: 0.5,
        },
        skew: SkewRules {
            linear_cap: 0.25,
            linear_cap_slope: -0.1,
            abs_cap: 0.25,
            abs_cap_slope: -0.1,
            min_width: 0.01,
            width_scale: 4.0,
            width_vol: 0.6,
            width_vol_slope: 0.0,
            dampening: 1.0,
        },
        forward: ForwardRules {
            up: 0.035,
            down: -0.035,
            add_factor: 0.5,
            mult_factor: 2.0,
        },
        discount: OptionDiscountRules {
            long_factor: 0.98,
            long_rate_factor: 0.0,
            long_rate: 0.1,
            short_factor: 1.02,
            short_rate_factor: 0.0,
            short_rate: 0.1,
        },
        loss_factor: rate(1.0, 0.8),
        perpetual_rate: rate(0.015, 0.0075),
        short_option_rate: rate(0.0025, 0.0015),
    }
}

/// Short one put, a month from expiry.
fn short_put(now: Timestamp) -> Result<MarginOption> {
    Ok(MarginOption {
        label: "Short put".into(),
        contract: ListedOption::new(ListedOptionTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            strike: 95_000.0,
            expiry: now + SignedDuration::from_hours(24 * 30),
            kind: OptionKind::Put,
            multiplier: 1.0,
        })?,
        quantity: -1.0,
        forward: 100_500.0,
        vol: 0.55,
        discount: (-0.05_f64 * 30.0 / 365.0).exp(),
        confidence: 1.0,
    })
}

/// Half a coin of a BTC token.
fn token() -> MarginCollateral {
    MarginCollateral {
        asset: "BTC token".into(),
        quantity: 0.5,
        price: 100_000.0,
        confidence: 1.0,
        haircut: rate(0.14, 0.126),
    }
}

/// A perpetual sold against the put and the token.
fn hedge() -> Result<MarginPerpetual> {
    Ok(MarginPerpetual {
        label: "Hedge".into(),
        contract: LinearPerpetual::new(LinearPerpetualTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            settlement: "USDC".into(),
            multiplier: 1.0,
            quantity_increment: None,
        })?,
        quantity: -0.8,
        price: 100_000.0,
        unsettled: 0.0,
    })
}

fn main() -> Result<()> {
    let now: Timestamp = "2026-12-28T08:00:00Z".parse().expect("a real time");

    // --- 1. Hedged and unhedged --------------------------------------------------
    // Short one put, against 20,000 of cash and half a coin of a BTC token.
    let put = short_put(now)?;
    let hedge = hedge()?;
    let account = |perpetuals: Vec<MarginPerpetual>, spot_confidence| MarginAccount {
        settlement: "USDC".into(),
        cash: 20_000.0,
        cash_price: 1.0,
        buckets: vec![MarginBucket {
            underlying: "BTC".into(),
            spot: 100_000.0,
            spot_confidence,
            perpetual_confidence: 1.0,
            options: vec![put.clone()],
            perpetuals,
            collateral: vec![token()],
            rules: rules(),
        }],
        collateral: vec![],
        rules: AccountMarginRules {
            confidence_threshold: 0.55,
            confidence_scale: 0.4,
            peg_threshold: 0.99,
            peg_factor: 4.0,
        },
    };
    let held = account(vec![hedge.clone()], 1.0);
    for (name, held) in [("unhedged", &account(vec![], 1.0)), ("hedged", &held)] {
        let margin = portfolio_margin(held, now)?;
        let worst = &margin.buckets[0];
        let shock = match worst.source {
            LossSource::Scenario(i) => (i + 1).to_string(),
            LossSource::Skew => "skew".into(),
            LossSource::Forward => "forward".into(),
        };
        println!(
            "{name}: value {:.2}, worst loss {:.2} in shock {shock}",
            margin.mark_to_market, worst.worst_loss
        );
        println!(
            "  initial margin {:.2}, maintenance margin {:.2}",
            margin.initial_margin, margin.maintenance_margin
        );
    }

    // --- 2. What the hedge offsets -----------------------------------------------
    let margin = portfolio_margin(&held, now)?;
    let bucket = &margin.buckets[0];
    println!(
        "{} positions in {} bucket",
        margin.position_records().len(),
        margin.bucket_records().len()
    );
    for row in &bucket.positions {
        println!(
            "{}: alone {:.2}, in the worst shock {:.2}",
            row.label, row.standalone_loss, row.worst_pnl
        );
    }
    println!(
        "offset {:.2}, concentration {:.4}",
        bucket.hedge_offset(),
        bucket.concentration()
    );

    // --- 3. A feed loses confidence ----------------------------------------------
    let doubtful = portfolio_margin(&account(vec![hedge], 0.5), now)?;
    println!(
        "initial margin moves {:.2}",
        doubtful.initial_margin - margin.initial_margin
    );
    println!(
        "maintenance margin moves {:.2}",
        doubtful.maintenance_margin - margin.maintenance_margin
    );

    // --- 4. Beyond the margin rules ----------------------------------------------
    let parting = UnderlyingStress {
        underlying: "BTC".into(),
        spot_shock: -0.3,
        vol_shock: 0.5,
        perpetual_basis: 0.0,
        collateral_basis: -0.05,
    };
    let stress = stress_margin_account(&held, &[parting], now)?;
    println!(
        "joint stress {:.2}, value after it {:.2}",
        stress.total(),
        stress.stressed_value()
    );
    let assumed = CloseoutAssumption {
        underlying: "BTC".into(),
        price_spread: 0.0005,
        vol_spread: 0.02,
        linear_depth: 0.5,
        option_depth: 0.25,
    };
    println!(
        "cost of closing out {:.2}",
        closeout_cost(&held, &[assumed], now)?.total()
    );
    Ok(())
}
