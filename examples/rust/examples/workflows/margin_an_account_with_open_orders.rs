//! Standard margin of an account with mixed collateral and open orders, in four
//! steps.
//!
//! The Rust twin of
//! `examples/python/workflows/margin_an_account_with_open_orders.py`: the
//! account's manager, every contribution to its margin, what open orders reserve
//! and what is left, and the charges that move initial margin only.
//!
//! The rules are Derive's published BTC parameters and the ETH borrowing rates of
//! its worked example, as read on 2026-12-28 at
//! <https://docs.derive.xyz/standard-margin>, and may have changed.
//!
//! Run:  cargo run -p helixio-examples --example workflows-margin_an_account_with_open_orders

use helixrs::{
    AccountMarginRules, CollateralBalance, CollateralRule, LinearPerpetual, LinearPerpetualTerms,
    ListedOption, ListedOptionTerms, MarginManager, MarginOption, MarginPerpetual, MarginRate,
    OpenOrder, OptionKind, OrderedPosition, Result, RiskUniverse, ShortOptionRules,
    StandardMarginAccount, StandardMarginRules, StandardMarket, StandardMarketRules,
    resolve_margin_manager, standard_margin,
};
use jiff::{SignedDuration, Timestamp};

fn rate(initial: f64, maintenance: f64) -> MarginRate {
    MarginRate {
        initial,
        maintenance,
    }
}

fn rules() -> StandardMarginRules {
    StandardMarginRules {
        markets: vec![StandardMarketRules {
            underlying: "BTC".into(),
            perpetual_rate: Some(rate(0.066, 0.05)),
            short_options: Some(ShortOptionRules {
                call_spot: rate(0.15, 0.09),
                call_floor: 0.13,
                put_spot: rate(0.15, 0.09),
                put_strike: rate(0.13, 0.09),
                uncovered_call: rate(1.2, 1.1),
            }),
        }],
        collateral: vec![
            CollateralRule {
                asset: "cbBTC".into(),
                haircut: rate(0.3025, 0.25),
                borrow_haircut: None,
            },
            CollateralRule {
                asset: "ETH".into(),
                haircut: rate(0.25, 0.2),
                borrow_haircut: Some(rate(0.3, 0.24)),
            },
        ],
        contingency: AccountMarginRules {
            confidence_threshold: 0.55,
            confidence_scale: 1.0,
            peg_threshold: 0.99,
            peg_factor: 2.0,
        },
    }
}

fn option(
    now: Timestamp,
    label: &str,
    kind: OptionKind,
    strike: f64,
    vol: f64,
    quantity: f64,
) -> Result<MarginOption> {
    Ok(MarginOption {
        label: label.into(),
        contract: ListedOption::new(ListedOptionTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            strike,
            expiry: now + SignedDuration::from_hours(24 * 30),
            kind,
            multiplier: 1.0,
        })?,
        quantity,
        forward: 50_200.0,
        vol,
        discount: 0.996,
        confidence: 1.0,
    })
}

fn perpetual(label: &str, quantity: f64, unsettled: f64) -> Result<MarginPerpetual> {
    Ok(MarginPerpetual {
        label: label.into(),
        contract: LinearPerpetual::new(LinearPerpetualTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            settlement: "USDC".into(),
            multiplier: 1.0,
            quantity_increment: None,
        })?,
        quantity,
        price: 50_000.0,
        unsettled,
    })
}

fn account(now: Timestamp, spot_confidence: f64, cash_price: f64) -> Result<StandardMarginAccount> {
    use OptionKind::{Call, Put};
    let perpetual_order = |label, quantity, price| -> Result<OpenOrder> {
        Ok(OpenOrder {
            position: OrderedPosition::Perpetual(perpetual(label, quantity, 0.0)?),
            price,
        })
    };
    let option_order = |position, price| OpenOrder {
        position: OrderedPosition::Option(position),
        price,
    };
    let market = StandardMarket {
        underlying: "BTC".into(),
        spot: 50_000.0,
        spot_confidence,
        perpetual_confidence: 1.0,
        options: vec![
            option(now, "Short call", Call, 52_000.0, 0.57, -1.0)?,
            option(now, "Long call", Call, 54_000.0, 0.56, 1.0)?,
        ],
        perpetuals: vec![perpetual("Perpetual", 0.3, 250.0)?],
        orders: vec![
            perpetual_order("Buy perpetual", 0.2, 49_800.0)?,
            perpetual_order("Sell perpetual", -0.5, 50_300.0)?,
            option_order(option(now, "Sell put", Put, 45_000.0, 0.62, -0.5)?, 1_500.0),
            option_order(
                option(now, "Buy call back", Call, 52_000.0, 0.57, 1.0)?,
                2_300.0,
            ),
        ],
    };
    let balance = |asset: &str, quantity, price| CollateralBalance {
        asset: asset.into(),
        quantity,
        price,
        confidence: 1.0,
    };
    Ok(StandardMarginAccount {
        manager: "1".into(),
        cash: 10_000.0,
        cash_price,
        collateral: vec![
            balance("cbBTC", 0.2, 50_000.0),
            balance("ETH", -1.0, 1_600.0),
            // The manager does not list it, so it earns nothing.
            balance("SOL", 5.0, 100.0),
        ],
        markets: vec![market],
    })
}

fn main() -> Result<()> {
    let now: Timestamp = "2026-12-28T08:00:00Z".parse().expect("a real time");

    // --- 1. The manager ----------------------------------------------------------
    // The second manager margins by portfolio, so it has no standard rules.
    let universes = [RiskUniverse {
        name: "Prime".into(),
        settlement: "USDC".into(),
        managers: vec![
            MarginManager {
                id: "1".into(),
                rules: Some(rules()),
            },
            MarginManager {
                id: "5".into(),
                rules: None,
            },
        ],
    }];
    let (universe, manager) = resolve_margin_manager(&universes, "1")?;
    println!(
        "manager {} is in {}, with {} as cash",
        manager.id, universe.name, universe.settlement
    );

    // --- 2. The account ----------------------------------------------------------
    let margin = standard_margin(&account(now, 1.0, 1.0)?, &universes, now)?;
    println!(
        "value {:.2}, {} contributions",
        margin.mark_to_market,
        margin.records().len()
    );
    for row in &margin.contributions {
        println!(
            "{}, {}: {:.2} initial, {:.2} maintenance",
            row.item, row.position, row.initial, row.maintenance
        );
    }
    println!(
        "initial margin {:.2}, maintenance margin {:.2}",
        margin.initial_margin, margin.maintenance_margin
    );

    // --- 3. Open orders and what is left -----------------------------------------
    println!(
        "open orders take {:.2}, which leaves {:.2}",
        margin.open_orders_margin,
        margin.available_funds()
    );
    println!(
        "{} orders, {} market with a perpetual",
        margin.order_records().len(),
        margin.capacity_records().len()
    );
    for order in &margin.orders {
        let counted = if order.fills {
            "counted"
        } else {
            "not counted"
        };
        println!("{} at {:.0}: {counted}", order.label, order.price);
    }
    if let Some(leverage) = margin.leverage() {
        println!("leverage {leverage:.4}");
    }
    let room = &margin.capacities[0];
    println!(
        "room to buy {:.4} or sell {:.4} of the perpetual",
        room.buy, room.sell
    );

    // --- 4. Charges on initial margin only ---------------------------------------
    for (name, spot_confidence, cash_price) in
        [("low confidence", 0.5, 1.0), ("cash at 0.97", 1.0, 0.97)]
    {
        let moved = standard_margin(&account(now, spot_confidence, cash_price)?, &universes, now)?;
        println!(
            "{name}: initial margin moves {:.2}, maintenance margin {:.2}",
            moved.initial_margin - margin.initial_margin,
            moved.maintenance_margin - margin.maintenance_margin
        );
    }
    Ok(())
}
