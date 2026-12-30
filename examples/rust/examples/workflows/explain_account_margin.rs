//! Margin a hedged and an unhedged account under the manager in force, and
//! explain the difference, in six steps.
//!
//! The Rust twin of `examples/python/workflows/explain_account_margin.py`: the
//! manager in force, a perpetual with and without a put under both methods, each
//! against a dated snapshot, the fall that breaches each, stressed effects, and
//! closing part of a breached account. Prices, rules and snapshots are made up.
//!
//! Run:  cargo run -p helixio-examples --example workflows-explain_account_margin

use helixrs::{
    AccountMargin, AccountMarginRules, AccountStress, CloseoutAssumption, CloseoutTerms,
    CollateralBalance, CollateralRule, ForwardRules, LinearPerpetual, LinearPerpetualTerms,
    ListedOption, ListedOptionTerms, ManagerAssignment, MarginManager, MarginOption,
    MarginPerpetual, MarginRate, MarginRulebook, MarginScenario, MarginShock, MarginSnapshot,
    OptionDiscountRules, OptionKind, PartialClose, PortfolioCollateralRule, PortfolioManagerRules,
    PortfolioMarketRules, Result, RiskUniverse, ShockRange, ShockRanges, ShockScope,
    ShortOptionRules, SkewRules, SnapshotFigure, StandardMarginRules, StandardMarket,
    StandardMarketRules, Subaccount, UnderlyingMarginRules, VolShockRules, account_margin,
    compare_margins, compare_to_snapshot, resolve_subaccount_manager,
};
use jiff::{SignedDuration, Timestamp};

fn at(text: &str) -> Timestamp {
    text.parse().expect("a real time")
}

fn rate(initial: f64, maintenance: f64) -> MarginRate {
    MarginRate {
        initial,
        maintenance,
    }
}

fn contingency() -> AccountMarginRules {
    AccountMarginRules {
        confidence_threshold: 0.5,
        confidence_scale: 0.4,
        peg_threshold: 0.98,
        peg_factor: 2.0,
    }
}

fn token_rule(initial: f64, maintenance: f64) -> CollateralRule {
    CollateralRule {
        asset: "BTC token".into(),
        haircut: rate(initial, maintenance),
        borrow_haircut: None,
    }
}

fn standard_rules() -> StandardMarginRules {
    StandardMarginRules {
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
        collateral: vec![token_rule(0.3, 0.2)],
        contingency: contingency(),
    }
}

fn portfolio_rules() -> UnderlyingMarginRules {
    UnderlyingMarginRules {
        scenarios: MarginScenario::grid(0.05, 3),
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

/// Manager 1 is standard and manager 2 margins by portfolio.
fn rulebook(effective: Timestamp) -> MarginRulebook {
    let manager = |id: &str, rules| MarginManager {
        id: id.into(),
        rules,
    };
    MarginRulebook {
        effective,
        universes: vec![RiskUniverse {
            name: "Main".into(),
            settlement: "USDC".into(),
            managers: vec![manager("1", Some(standard_rules())), manager("2", None)],
        }],
        portfolio: vec![PortfolioManagerRules {
            manager: "2".into(),
            markets: vec![PortfolioMarketRules {
                underlying: "BTC".into(),
                rules: portfolio_rules(),
            }],
            collateral: vec![PortfolioCollateralRule {
                rule: token_rule(0.1, 0.05),
                tracks: Some("BTC".into()),
            }],
            contingency: contingency(),
        }],
    }
}

fn assigned(subaccount: &str, manager: &str, effective: Timestamp) -> ManagerAssignment {
    ManagerAssignment {
        subaccount: subaccount.into(),
        manager: manager.into(),
        effective,
    }
}

fn long() -> Result<MarginPerpetual> {
    Ok(MarginPerpetual {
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
    })
}

fn put(now: Timestamp) -> Result<MarginOption> {
    Ok(MarginOption {
        label: "Put".into(),
        contract: ListedOption::new(ListedOptionTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            strike: 78_000.0,
            expiry: now + SignedDuration::from_hours(24 * 30),
            kind: OptionKind::Put,
            multiplier: 1.0,
        })?,
        quantity: 1.0,
        forward: 80_000.0,
        vol: 0.5,
        discount: 1.0,
        confidence: 1.0,
    })
}

fn account(id: &str, cash: f64, options: Vec<MarginOption>) -> Result<Subaccount> {
    Ok(Subaccount {
        id: id.into(),
        cash,
        cash_price: 1.0,
        collateral: vec![CollateralBalance {
            asset: "BTC token".into(),
            quantity: 0.05,
            price: 80_000.0,
            confidence: 1.0,
        }],
        markets: vec![StandardMarket {
            underlying: "BTC".into(),
            spot: 80_000.0,
            spot_confidence: 1.0,
            perpetual_confidence: 1.0,
            options,
            perpetuals: vec![long()?],
            orders: vec![],
        }],
    })
}

/// Hedged against unhedged under each manager. The margins come back in the
/// order printed.
fn compare_accounts(
    accounts: [&Subaccount; 2],
    first: Timestamp,
    now: Timestamp,
) -> Result<Vec<AccountMargin>> {
    let mut margins = Vec::new();
    for manager in ["1", "2"] {
        for held in accounts {
            let assignment = assigned(&held.id, manager, first);
            let margin = account_margin(held, &[assignment], &[rulebook(first)], now)?;
            println!(
                "{}, {}: value {:.2}, available {:.2}, maintenance {:.2}",
                held.id,
                margin.method().code(),
                margin.mark_to_market(),
                margin.available_funds(),
                margin.maintenance_margin()
            );
            margins.push(margin);
        }
        let last = margins.len() - 1;
        let comparison = compare_margins(&margins[last - 1], &margins[last])?;
        println!("{}", comparison.explanation());
        println!(
            "{} rows by position, {} by item",
            comparison.records().len(),
            comparison.item_records().len()
        );
        for row in comparison.by_item() {
            let change = row.change();
            if change.initial.abs().max(change.maintenance.abs()) < 0.005 {
                continue;
            }
            println!(
                "  {}: initial {:.2}, maintenance {:.2}",
                row.item, change.initial, change.maintenance
            );
        }
    }
    Ok(margins)
}

fn compare_snapshots(margins: &[AccountMargin], now: Timestamp) -> Result<()> {
    let stated = [
        ("perpetual", (10_600.0, 13_400.0), (-7_200.0, -4_800.0)),
        ("perpetual", (7_100.0, 9_900.0), (-7_200.0, -4_800.0)),
        ("worst_loss", (400.0, 5_200.0), (-16_500.0, -12_800.0)),
        ("worst_loss", (10_080.0, 12_580.0), (-7_000.0, -5_500.0)),
    ];
    for (margin, (item, total, figure)) in margins.iter().zip(stated) {
        let snapshot = MarginSnapshot {
            subaccount: margin.subaccount.id.clone(),
            as_of: now,
            settlement: "USDC".into(),
            initial_margin: total.0,
            maintenance_margin: total.1,
            figures: vec![SnapshotFigure {
                underlying: Some("BTC".into()),
                item: item.into(),
                position: None,
                initial: figure.0,
                maintenance: figure.1,
            }],
        };
        println!("{}", compare_to_snapshot(margin, &snapshot)?.explanation());
    }
    Ok(())
}

fn main() -> Result<()> {
    let now = at("2026-12-30T08:00:00Z");
    let first = at("2026-12-01T00:00:00Z");
    let change = at("2026-12-15T00:00:00Z");
    let unhedged = account("Unhedged", 15_000.0, vec![])?;
    let hedged = account("Hedged", 11_500.0, vec![put(now)?])?;
    let tracking = ShockScope {
        underlying: None,
        tracking: vec!["BTC token".into()],
    };

    // --- 1. The manager in force -------------------------------------------------
    let history = [
        assigned("Hedged", "1", first),
        assigned("Hedged", "2", change),
    ];
    for as_of in [change - SignedDuration::from_hours(24), change] {
        let in_force = resolve_subaccount_manager("Hedged", &history, &[rulebook(first)], as_of)?;
        println!(
            "{}: manager {} margins by {} rules",
            as_of.strftime("%Y-%m-%d"),
            in_force.manager,
            in_force.method().code()
        );
    }

    // --- 2. Hedged against unhedged ----------------------------------------------
    let margins = compare_accounts([&unhedged, &hedged], first, now)?;

    // --- 3. Against a dated snapshot ---------------------------------------------
    compare_snapshots(&margins, now)?;

    // --- 4. Where each breaches --------------------------------------------------
    let range = |low, high, steps| ShockRange { low, high, steps };
    let ranges = ShockRanges {
        spot: range(-0.4, 0.4, 16),
        vol: range(-0.1, 0.1, 1),
        collateral: range(-0.1, 0.1, 1),
    };
    for margin in &margins {
        let boundary = margin.liquidation_boundary(&tracking, &ranges)?;
        let found: Vec<String> = boundary.factors[0]
            .crossings
            .iter()
            .map(|c| {
                let crossing = if c.enters { "breach" } else { "recovery" };
                format!("{crossing} at spot {:.4}", c.shock)
            })
            .collect();
        let found = if found.is_empty() {
            "no breach within 40%".to_owned()
        } else {
            found.join(", ")
        };
        println!(
            "{}, {}: {found}",
            margin.subaccount.id,
            margin.method().code()
        );
    }

    // --- 5. Stressed effects -----------------------------------------------------
    let terms = |option_fee| CloseoutTerms {
        assumptions: vec![CloseoutAssumption {
            underlying: "BTC".into(),
            price_spread: 0.001,
            vol_spread: 0.02,
            linear_depth: 0.25,
            option_depth: 0.25,
        }],
        perpetual_fee: 0.0005,
        option_fee,
    };
    let stressed = margins[3].stress(&AccountStress {
        scope: tracking,
        shock: MarginShock {
            spot: -0.1,
            vol: -0.2,
            collateral: -0.1,
        },
        confidence: Some(0.4),
        closeout: Some(terms(0.0003)),
    })?;
    for e in &stressed.effects {
        println!(
            "{}: initial {:.2}, maintenance {:.2}",
            e.effect, e.initial, e.maintenance
        );
    }
    println!(
        "after all: initial {:.2}, maintenance {:.2}",
        stressed.initial_after(),
        stressed.maintenance_after()
    );

    // --- 6. Closing part of a breached account -----------------------------------
    let poorer = account("Unhedged", 7_000.0, vec![])?;
    let assignment = assigned("Unhedged", "2", first);
    let breached = account_margin(&poorer, &[assignment], &[rulebook(first)], now)?;
    let close = PartialClose {
        underlying: "BTC".into(),
        label: "Long".into(),
        fraction: 0.4,
    };
    let closeout = breached.partial_closeout(&[close], &terms(0.0))?;
    println!("{}", closeout.explanation());
    Ok(())
}
