//! How far an account is from liquidation, and what closing part of it does, in
//! four steps.
//!
//! The Rust twin of
//! `examples/python/workflows/map_liquidation_and_close_part.py`: one threshold,
//! a surface where three factors matter, a breach followed by a recovery, and
//! closing part of a perpetual after a fall. Prices and rules are made up.
//!
//! Run:  cargo run -p helixio-examples --example workflows-map_liquidation_and_close_part

use helixrs::{
    AccountMarginRules, CloseoutAssumption, CloseoutTerms, CollateralBalance, CollateralRule,
    ForwardRules, LinearPerpetual, LinearPerpetualTerms, ListedOption, ListedOptionTerms,
    MarginAccount, MarginBucket, MarginManager, MarginOption, MarginPerpetual, MarginRate,
    MarginScenario, MarginShock, MarginedAccount, OptionDiscountRules, OptionKind, PartialClose,
    Result, RiskUniverse, ShockRange, ShockRanges, ShockScope, ShortOptionRules, SkewRules,
    StandardMarginAccount, StandardMarginRules, StandardMarket, StandardMarketRules,
    UnderlyingMarginRules, VolShockRules, liquidation_boundary, partial_closeout,
};
use jiff::{SignedDuration, Timestamp};

fn rate(initial: f64, maintenance: f64) -> MarginRate {
    MarginRate {
        initial,
        maintenance,
    }
}

fn contingency() -> AccountMarginRules {
    AccountMarginRules {
        confidence_threshold: 0.5,
        confidence_scale: 1.0,
        peg_threshold: 0.98,
        peg_factor: 2.0,
    }
}

fn universes() -> Vec<RiskUniverse> {
    let rules = StandardMarginRules {
        markets: vec![StandardMarketRules {
            underlying: "BTC".into(),
            perpetual_rate: Some(rate(0.08, 0.05)),
            short_options: Some(ShortOptionRules {
                call_spot: rate(0.2, 0.1),
                call_floor: 0.1,
                put_spot: rate(0.2, 0.1),
                put_strike: rate(0.1, 0.1),
                uncovered_call: rate(1.0, 1.0),
            }),
        }],
        collateral: vec![CollateralRule {
            asset: "BTC token".into(),
            haircut: rate(0.3, 0.2),
            borrow_haircut: None,
        }],
        contingency: contingency(),
    };
    vec![RiskUniverse {
        name: "Main".into(),
        settlement: "USDC".into(),
        managers: vec![MarginManager {
            id: "1".into(),
            rules: Some(rules),
        }],
    }]
}

fn portfolio_rules() -> UnderlyingMarginRules {
    UnderlyingMarginRules {
        scenarios: MarginScenario::grid(0.02, 2),
        vol_shock: VolShockRules {
            up: 0.2,
            down: 0.1,
            short_term_power: 0.3,
            long_term_power: 0.1,
            min_days: 1.0,
            min_vol_up: 0.0,
            min_vol_down: 0.0,
        },
        skew: SkewRules {
            linear_cap: 0.1,
            linear_cap_slope: 0.0,
            abs_cap: 0.1,
            abs_cap_slope: 0.0,
            min_width: 0.05,
            width_scale: 2.0,
            width_vol: 0.5,
            width_vol_slope: 0.0,
            dampening: 1.0,
        },
        forward: ForwardRules {
            up: 0.01,
            down: -0.01,
            add_factor: 1.0,
            mult_factor: 0.0,
        },
        discount: OptionDiscountRules {
            long_factor: 1.0,
            long_rate_factor: 0.0,
            long_rate: 0.0,
            short_factor: 1.0,
            short_rate_factor: 0.0,
            short_rate: 0.0,
        },
        loss_factor: rate(1.3, 1.0),
        perpetual_rate: rate(0.02, 0.01),
        short_option_rate: rate(0.01, 0.005),
    }
}

fn option(
    now: Timestamp,
    label: &str,
    strike: f64,
    days: i64,
    quantity: f64,
) -> Result<MarginOption> {
    Ok(MarginOption {
        label: label.into(),
        contract: ListedOption::new(ListedOptionTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            strike,
            expiry: now + SignedDuration::from_hours(24 * days),
            kind: OptionKind::Put,
            multiplier: 1.0,
        })?,
        quantity,
        forward: 80_000.0,
        vol: 0.5,
        discount: 1.0,
        confidence: 1.0,
    })
}

fn standard(
    cash: f64,
    collateral: Vec<CollateralBalance>,
    options: Vec<MarginOption>,
    perpetuals: Vec<MarginPerpetual>,
) -> MarginedAccount {
    MarginedAccount::Standard {
        account: StandardMarginAccount {
            manager: "1".into(),
            cash,
            cash_price: 1.0,
            collateral,
            markets: vec![StandardMarket {
                underlying: "BTC".into(),
                spot: 80_000.0,
                spot_confidence: 1.0,
                perpetual_confidence: 1.0,
                options,
                perpetuals,
                orders: vec![],
            }],
        },
        universes: universes(),
    }
}

/// One put sold and two bought further down, margined by portfolio.
fn backspread(now: Timestamp) -> Result<MarginedAccount> {
    Ok(MarginedAccount::Portfolio(MarginAccount {
        settlement: "USDC".into(),
        cash: 6_500.0,
        cash_price: 1.0,
        buckets: vec![MarginBucket {
            underlying: "BTC".into(),
            spot: 80_000.0,
            spot_confidence: 1.0,
            perpetual_confidence: 1.0,
            options: vec![
                option(now, "Sold", 80_000.0, 2, -1.0)?,
                option(now, "Bought", 72_000.0, 2, 2.0)?,
            ],
            perpetuals: vec![],
            collateral: vec![],
            rules: portfolio_rules(),
        }],
        collateral: vec![],
        rules: contingency(),
    }))
}

fn main() -> Result<()> {
    let now: Timestamp = "2026-12-30T08:00:00Z".parse().expect("a real time");
    let range = |low, high, steps| ShockRange { low, high, steps };
    let ranges = ShockRanges {
        spot: range(-0.4, 0.4, 16),
        vol: range(-0.5, 0.5, 2),
        collateral: range(-0.2, 0.0, 2),
    };
    let all = ShockScope::default();

    // --- 1. One threshold --------------------------------------------------------
    let long = MarginPerpetual {
        label: "Long".into(),
        contract: LinearPerpetual::new(LinearPerpetualTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            settlement: "USDC".into(),
            multiplier: 1.0,
            quantity_increment: None,
        })?,
        quantity: 1.0,
        price: 80_000.0,
        unsettled: 0.0,
    };
    let perpetual_only = standard(10_000.0, vec![], vec![], vec![long]);
    let boundary = liquidation_boundary(&perpetual_only, &all, &ranges, now)?;
    println!("maintenance margin {:.2}", boundary.maintenance_margin);
    println!("{}", boundary.explanation());

    // --- 2. Three factors --------------------------------------------------------
    let token = CollateralBalance {
        asset: "BTC token".into(),
        quantity: 0.25,
        price: 80_000.0,
        confidence: 1.0,
    };
    let put = option(now, "Short put", 75_000.0, 30, -1.0)?;
    let with_token = standard(0.0, vec![token], vec![put], vec![]);
    let tracking = ShockScope {
        underlying: None,
        tracking: vec!["BTC token".into()],
    };
    let boundary = liquidation_boundary(&with_token, &tracking, &ranges, now)?;
    println!("{}", boundary.explanation());
    println!("{} rows in the surface", boundary.surface_records().len());
    for point in &boundary.surface {
        let at = format!(
            "  vol {:.1}, collateral {:.1}: margin {:.2}",
            point.vol_shock, point.collateral_shock, point.maintenance_margin
        );
        if point.crossings.is_empty() {
            println!("{at}, no change of coverage");
        }
        for c in &point.crossings {
            let crossing = if c.enters { "breach" } else { "recovery" };
            println!("{at}, {crossing} at spot {:.4}", c.shock);
        }
    }

    // --- 3. A breach and a recovery ----------------------------------------------
    let backspread = backspread(now)?;
    let boundary = liquidation_boundary(&backspread, &all, &ranges, now)?;
    println!("{}", boundary.explanation());
    println!(
        "{} changes of coverage along one factor",
        boundary.records().len()
    );
    for factor in &boundary.factors {
        for c in &factor.crossings {
            let crossing = if c.enters { "breach" } else { "recovery" };
            println!("  {} {:.4}: {crossing}", factor.factor.code(), c.shock);
        }
    }

    // --- 4. Closing part of it ---------------------------------------------------
    let fall = MarginShock {
        spot: -0.09,
        ..MarginShock::default()
    };
    let fallen = perpetual_only.shocked(&all, &fall)?;
    let terms = CloseoutTerms {
        assumptions: vec![CloseoutAssumption {
            underlying: "BTC".into(),
            price_spread: 0.001,
            vol_spread: 0.02,
            linear_depth: 0.25,
            option_depth: 0.25,
        }],
        perpetual_fee: 0.0005,
        option_fee: 0.0,
    };
    for fraction in [0.1, 0.5] {
        let close = PartialClose {
            underlying: "BTC".into(),
            label: "Long".into(),
            fraction,
        };
        let closeout = partial_closeout(&fallen, &[close], &terms, now)?;
        let row = &closeout.closed[0];
        println!(
            "closing {:.2}: slippage {:.2}, fee {:.2}",
            row.quantity, row.slippage, row.fee
        );
        println!("  {}", closeout.explanation());
    }
    Ok(())
}
