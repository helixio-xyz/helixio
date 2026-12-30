//! The margin of a subaccount under the manager in force, and why two margins
//! differ. Every account, price and rule is made up, and expected figures are
//! worked by hand from the rules. Options have no volatility, so each is worth
//! its payoff.

use helixrs::{
    AccountMargin, AccountMarginRules, AccountStress, CloseoutAssumption, CloseoutOutcome,
    CloseoutTerms, CollateralBalance, CollateralRule, ForwardRules, LinearPerpetual,
    LinearPerpetualTerms, ListedOption, ListedOptionTerms, ManagerAssignment, MarginComparison,
    MarginManager, MarginMethod, MarginOption, MarginPerpetual, MarginRate, MarginRulebook,
    MarginScenario, MarginShock, MarginSnapshot, MarginVolShock, OpenOrder, OptionDiscountRules,
    OptionKind, OrderedPosition, PartialClose, PortfolioCollateralRule, PortfolioManagerRules,
    PortfolioMarginError, PortfolioMarketRules, RiskUniverse, ShockRange, ShockRanges, ShockScope,
    ShortOptionRules, SkewRules, SnapshotFigure, StandardMarginRules, StandardMarket,
    StandardMarketRules, Subaccount, UnderlyingMarginRules, VolShockRules, account_margin,
    compare_margins, compare_to_snapshot, resolve_subaccount_manager,
};
use jiff::{SignedDuration, Timestamp};

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

/// Rules and assignments start here.
fn start() -> Timestamp {
    at("2026-12-01T00:00:00Z")
}

fn now() -> Timestamp {
    at("2026-12-30T08:00:00Z")
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9, "{a} is not {b}");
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
        confidence_scale: 1.0,
        peg_threshold: 0.99,
        peg_factor: 2.0,
    }
}

fn token_rule(initial: f64, maintenance: f64) -> CollateralRule {
    CollateralRule {
        asset: "wSYN".into(),
        haircut: rate(initial, maintenance),
        borrow_haircut: Some(rate(0.2, 0.1)),
    }
}

/// A perpetual is charged 5% of spot, a short option 10% and the token 25%.
fn standard_rules(perpetual: MarginRate) -> StandardMarginRules {
    StandardMarginRules {
        markets: vec![StandardMarketRules {
            underlying: "SYN".into(),
            perpetual_rate: Some(perpetual),
            short_options: Some(ShortOptionRules {
                call_spot: rate(0.2, 0.1),
                call_floor: 0.1,
                put_spot: rate(0.2, 0.1),
                put_strike: rate(0.2, 0.1),
                uncovered_call: rate(2.0, 1.0),
            }),
        }],
        collateral: vec![token_rule(0.5, 0.25)],
        contingency: contingency(),
    }
}

/// The worst of a 10% move each way, at 1.5 times for initial margin, and 5% of
/// a perpetual.
fn market_rules() -> UnderlyingMarginRules {
    let scenario = |spot_shock| MarginScenario {
        spot_shock,
        vol_shock: MarginVolShock::Static,
        dampening: 1.0,
    };
    UnderlyingMarginRules {
        scenarios: vec![scenario(0.1), scenario(-0.1)],
        vol_shock: VolShockRules {
            up: 0.4,
            down: 0.2,
            short_term_power: 0.3,
            long_term_power: 0.1,
            min_days: 1.0,
            min_vol_up: 0.0,
            min_vol_down: 0.0,
        },
        skew: SkewRules {
            linear_cap: 0.0,
            linear_cap_slope: 0.0,
            abs_cap: 0.0,
            abs_cap_slope: 0.0,
            min_width: 0.01,
            width_scale: 1.0,
            width_vol: 0.5,
            width_vol_slope: 0.0,
            dampening: 0.0,
        },
        forward: ForwardRules {
            up: 0.0,
            down: 0.0,
            add_factor: 0.0,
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
        loss_factor: rate(1.5, 1.0),
        perpetual_rate: rate(0.1, 0.05),
        short_option_rate: rate(0.02, 0.01),
    }
}

fn portfolio_rules() -> PortfolioManagerRules {
    PortfolioManagerRules {
        manager: "P".into(),
        markets: vec![PortfolioMarketRules {
            underlying: "SYN".into(),
            rules: market_rules(),
        }],
        collateral: vec![PortfolioCollateralRule {
            rule: token_rule(0.1, 0.05),
            tracks: Some("SYN".into()),
        }],
        contingency: contingency(),
    }
}

/// Manager S margins by the standard rules and manager P by portfolio.
fn rulebook(effective: Timestamp, perpetual: MarginRate) -> MarginRulebook {
    let manager = |id: &str, rules| MarginManager {
        id: id.into(),
        rules,
    };
    MarginRulebook {
        effective,
        universes: vec![RiskUniverse {
            name: "made up".into(),
            settlement: "USDC".into(),
            managers: vec![
                manager("S", Some(standard_rules(perpetual))),
                manager("P", None),
            ],
        }],
        portfolio: vec![portfolio_rules()],
    }
}

fn rulebooks() -> Vec<MarginRulebook> {
    vec![rulebook(start(), rate(0.1, 0.05))]
}

fn assigned(subaccount: &str, manager: &str, effective: Timestamp) -> ManagerAssignment {
    ManagerAssignment {
        subaccount: subaccount.into(),
        manager: manager.into(),
        effective,
    }
}

fn perpetual(label: &str, quantity: f64) -> MarginPerpetual {
    MarginPerpetual {
        label: label.into(),
        contract: LinearPerpetual::new(LinearPerpetualTerms {
            underlying: "SYN".into(),
            quote: "USDC".into(),
            settlement: "USDC".into(),
            multiplier: 1.0,
            quantity_increment: None,
        })
        .unwrap(),
        quantity,
        price: 1_000.0,
        unsettled: 0.0,
    }
}

fn option(label: &str, kind: OptionKind, strike: f64, quantity: f64) -> MarginOption {
    MarginOption {
        label: label.into(),
        contract: ListedOption::new(ListedOptionTerms {
            underlying: "SYN".into(),
            quote: "USDC".into(),
            strike,
            expiry: now() + SignedDuration::from_hours(24 * 30),
            kind,
            multiplier: 1.0,
        })
        .unwrap(),
        quantity,
        forward: 1_000.0,
        vol: 0.0,
        discount: 1.0,
        confidence: 1.0,
    }
}

fn token(asset: &str, quantity: f64) -> CollateralBalance {
    CollateralBalance {
        asset: asset.into(),
        quantity,
        price: 1_000.0,
        confidence: 1.0,
    }
}

fn subaccount(id: &str, cash: f64, options: Vec<MarginOption>) -> Subaccount {
    Subaccount {
        id: id.into(),
        cash,
        cash_price: 1.0,
        collateral: vec![],
        markets: vec![StandardMarket {
            underlying: "SYN".into(),
            spot: 1_000.0,
            spot_confidence: 1.0,
            perpetual_confidence: 1.0,
            options,
            perpetuals: vec![perpetual("long", 1.0)],
            orders: vec![],
        }],
    }
}

/// One perpetual against 200 in cash.
fn unhedged() -> Subaccount {
    subaccount("unhedged", 200.0, vec![])
}

/// The same, with 100 of the cash spent on a put worth that at 1,100.
fn hedged() -> Subaccount {
    let put = option("put", OptionKind::Put, 1_100.0, 1.0);
    subaccount("hedged", 100.0, vec![put])
}

fn margin(held: &Subaccount, manager: &str) -> AccountMargin {
    try_margin(held, manager).unwrap()
}

fn try_margin(held: &Subaccount, manager: &str) -> Result<AccountMargin, PortfolioMarginError> {
    let assignments = [assigned(&held.id, manager, start())];
    account_margin(held, &assignments, &rulebooks(), now())
}

/// The change in initial and maintenance margin that an item makes.
fn item(comparison: &MarginComparison, item: &str) -> (f64, f64) {
    let rows = comparison.by_item();
    let found = rows.iter().find(|d| d.item == item);
    let change = found.map_or(rate(0.0, 0.0), helixrs::MarginDifference::change);
    (change.initial, change.maintenance)
}

fn close_pair(a: (f64, f64), b: (f64, f64)) {
    close(a.0, b.0);
    close(a.1, b.1);
}

/// The rows of a margin and of a comparison sum to the figures they explain.
fn adds_up(margin: &AccountMargin) {
    let sum = |keep: &dyn Fn(bool) -> bool, read: fn(&helixrs::AccountContribution) -> f64| {
        let rows = margin.contributions.iter().filter(|c| keep(c.is_value));
        rows.map(read).sum::<f64>()
    };
    close(sum(&|_| true, |c| c.initial), margin.initial_margin());
    close(
        sum(&|_| true, |c| c.maintenance),
        margin.maintenance_margin(),
    );
    close(sum(&|v| v, |c| c.initial), margin.mark_to_market());
    close(sum(&|v| v, |c| c.maintenance), margin.mark_to_market());
}

fn differences_add_up(comparison: &MarginComparison) {
    let rows = &comparison.differences;
    let change = comparison.change();
    close(
        rows.iter().map(|d| d.change().initial).sum(),
        change.initial,
    );
    close(
        rows.iter().map(|d| d.change().maintenance).sum(),
        change.maintenance,
    );
}

/// The move of spot at which maintenance margin is breached.
fn breach(margin: &AccountMargin) -> Option<f64> {
    let still = ShockRange {
        low: -0.1,
        high: 0.1,
        steps: 1,
    };
    let ranges = ShockRanges {
        spot: ShockRange {
            low: -0.5,
            high: 0.5,
            steps: 20,
        },
        vol: still,
        collateral: still,
    };
    let boundary = margin
        .liquidation_boundary(&ShockScope::default(), &ranges)
        .unwrap();
    let crossings = &boundary.factors[0].crossings;
    assert!(crossings.len() <= 1);
    crossings.first().map(|c| c.shock)
}

#[test]
fn a_hedge_costs_standard_margin_and_frees_portfolio_margin() {
    // Standard: 200 less 5% of 1,000, and the put earns nothing for its 100.
    // Portfolio: 200 less a 10% fall and the 5%, and the put offsets the fall.
    for (manager, held, initial, maintenance) in [
        ("S", unhedged(), 100.0, 150.0),
        ("S", hedged(), 0.0, 50.0),
        ("P", unhedged(), -50.0, 50.0),
        ("P", hedged(), 100.0, 150.0),
    ] {
        let margin = margin(&held, manager);
        close(margin.mark_to_market(), 200.0);
        close(margin.initial_margin(), initial);
        close(margin.maintenance_margin(), maintenance);
        close(margin.available_funds(), initial);
        assert!(!margin.breached());
        adds_up(&margin);
    }

    let standard = compare_margins(&margin(&unhedged(), "S"), &margin(&hedged(), "S")).unwrap();
    differences_add_up(&standard);
    close(standard.change().maintenance, -100.0);
    close_pair(item(&standard, "cash"), (-100.0, -100.0));
    close_pair(item(&standard, "option_value"), (100.0, 100.0));
    close_pair(
        item(&standard, "long_option_not_credited"),
        (-100.0, -100.0),
    );
    close_pair(item(&standard, "perpetual"), (0.0, 0.0));

    let portfolio = compare_margins(&margin(&unhedged(), "P"), &margin(&hedged(), "P")).unwrap();
    differences_add_up(&portfolio);
    close(portfolio.change().maintenance, 100.0);
    close_pair(item(&portfolio, "worst_loss"), (150.0, 100.0));
    close_pair(item(&portfolio, "perpetual"), (0.0, 0.0));
    assert!(
        portfolio.explanation().starts_with(
            "unhedged (portfolio) has maintenance margin 50.00 and is covered; hedged (portfolio) \
             has maintenance margin 150.00 and is covered. The difference is +100.00: "
        ),
        "{}",
        portfolio.explanation()
    );
}

#[test]
fn each_account_shows_where_it_breaches_maintenance() {
    // The margin is a line in spot until it reaches zero: 200 + 1000 s, less
    // 50 (1 + s) and, by portfolio, 100 (1 + s) more. The put is worth nothing to
    // standard margin, and keeps the value whole under portfolio margin.
    close(breach(&margin(&unhedged(), "S")).unwrap(), -150.0 / 950.0);
    close(breach(&margin(&hedged(), "S")).unwrap(), -50.0 / 950.0);
    close(breach(&margin(&unhedged(), "P")).unwrap(), -50.0 / 850.0);
    assert_eq!(breach(&margin(&hedged(), "P")), None);

    let mut poor = unhedged();
    poor.cash = 140.0;
    let poor = margin(&poor, "P");
    close(poor.maintenance_margin(), -10.0);
    assert!(poor.breached());
}

fn snapshot(held: &Subaccount, initial: f64, maintenance: f64) -> MarginSnapshot {
    MarginSnapshot {
        subaccount: held.id.clone(),
        as_of: now(),
        settlement: "USDC".into(),
        initial_margin: initial,
        maintenance_margin: maintenance,
        figures: vec![],
    }
}

fn figure(item: &str, position: Option<&str>, initial: f64, maintenance: f64) -> SnapshotFigure {
    SnapshotFigure {
        underlying: Some("SYN".into()),
        item: item.into(),
        position: position.map(Into::into),
        initial,
        maintenance,
    }
}

#[test]
fn a_dated_snapshot_is_explained_item_by_item() {
    // Snapshots off by a different perpetual charge or worst loss, and by one
    // more unit of initial margin that they do not itemise.
    for (manager, held, stated, name, itemised, model) in [
        (
            "S",
            unhedged(),
            (79.0, 140.0),
            "perpetual",
            (-120.0, -60.0),
            (-100.0, -50.0),
        ),
        (
            "S",
            hedged(),
            (-21.0, 40.0),
            "perpetual",
            (-120.0, -60.0),
            (-100.0, -50.0),
        ),
        (
            "P",
            unhedged(),
            (-56.0, 47.0),
            "worst_loss",
            (-155.0, -103.0),
            (-150.0, -100.0),
        ),
        (
            "P",
            hedged(),
            (94.0, 147.0),
            "worst_loss",
            (-5.0, -3.0),
            (0.0, 0.0),
        ),
    ] {
        let margin = margin(&held, manager);
        let mut stated = snapshot(&held, stated.0, stated.1);
        stated.figures = vec![figure(name, None, itemised.0, itemised.1)];
        let comparison = compare_to_snapshot(&margin, &stated).unwrap();
        differences_add_up(&comparison);
        let row = &comparison.differences[0];
        close_pair((row.other.initial, row.other.maintenance), model);
        close_pair(
            item(&comparison, name),
            (model.0 - itemised.0, model.1 - itemised.1),
        );
        close_pair(item(&comparison, "not_itemised"), (1.0, 0.0));
    }

    // With nothing itemised, one row holds it all.
    let held = unhedged();
    let comparison =
        compare_to_snapshot(&margin(&held, "S"), &snapshot(&held, 90.0, 145.0)).unwrap();
    assert_eq!(comparison.differences.len(), 1);
    close_pair(item(&comparison, "not_itemised"), (10.0, 5.0));

    // An item the model does not have is set against zero.
    let mut stated = snapshot(&held, 90.0, 145.0);
    stated.figures = vec![figure("concentration", None, -10.0, -5.0)];
    let comparison = compare_to_snapshot(&margin(&held, "S"), &stated).unwrap();
    close_pair(item(&comparison, "concentration"), (10.0, 5.0));
    close_pair(item(&comparison, "not_itemised"), (0.0, 0.0));
}

#[test]
fn a_snapshot_of_something_else_is_refused() {
    let held = unhedged();
    let margin = margin(&held, "S");
    let good = snapshot(&held, 90.0, 145.0);
    let refused = |change: &dyn Fn(&mut MarginSnapshot)| {
        let mut stated = good.clone();
        change(&mut stated);
        compare_to_snapshot(&margin, &stated).unwrap_err()
    };
    for (what, error) in [
        (
            "the subaccount",
            refused(&|s| s.subaccount = "hedged".into()),
        ),
        ("the time", refused(&|s| s.as_of = start())),
        ("the cash asset", refused(&|s| s.settlement = "USDT".into())),
    ] {
        assert!(
            matches!(error, PortfolioMarginError::NotComparable { what: w, .. } if w == what),
            "{error}"
        );
    }
    let overlapping = refused(&|s| {
        s.figures = vec![
            figure("option_value", Some("put"), 1.0, 1.0),
            figure("option_value", None, 1.0, 1.0),
        ];
    });
    assert!(matches!(
        overlapping,
        PortfolioMarginError::OverlappingFigures { .. }
    ));
    let infinite = refused(&|s| s.maintenance_margin = f64::NAN);
    assert!(matches!(
        infinite,
        PortfolioMarginError::InvalidNumber { .. }
    ));
}

#[test]
fn the_manager_and_rules_in_force_apply_from_their_time() {
    let change = at("2026-12-15T00:00:00Z");
    let books = [
        // Not in order, since the time decides.
        rulebook(change, rate(0.2, 0.1)),
        rulebook(start(), rate(0.1, 0.05)),
    ];
    let later = at("2026-12-20T00:00:00Z");
    let assignments = [
        assigned("unhedged", "P", later),
        assigned("unhedged", "S", start()),
        assigned("another", "P", start()),
    ];
    let before = change - SignedDuration::from_secs(1);
    let read = |as_of| account_margin(&unhedged(), &assignments, &books, as_of).unwrap();
    for (as_of, method, maintenance, rules) in [
        (start(), MarginMethod::Standard, 150.0, start()),
        (before, MarginMethod::Standard, 150.0, start()),
        (change, MarginMethod::Standard, 100.0, change),
        (later, MarginMethod::Portfolio, 50.0, change),
    ] {
        let margin = read(as_of);
        assert_eq!(margin.method(), method);
        assert_eq!(margin.manager.rules_effective, rules);
        close(margin.maintenance_margin(), maintenance);
    }
    assert_eq!(read(later).manager.assigned, later);

    // The same account at two times is explained too.
    let comparison = compare_margins(&read(before), &read(change)).unwrap();
    close_pair(item(&comparison, "perpetual"), (-100.0, -50.0));
    differences_add_up(&comparison);
}

#[test]
fn no_single_manager_in_force_is_refused() {
    let resolve = |assignments: &[ManagerAssignment], books: &[MarginRulebook], as_of| {
        resolve_subaccount_manager("a", assignments, books, as_of).unwrap_err()
    };
    let one = [assigned("a", "S", start())];
    let early = start() - SignedDuration::from_secs(1);
    let books = rulebooks();
    for error in [
        resolve(&one, &books, early),
        resolve(&[assigned("b", "S", start())], &books, now()),
        resolve(&one, &[], now()),
    ] {
        assert!(
            matches!(error, PortfolioMarginError::NotInForce { .. }),
            "{error}"
        );
    }
    let twice = [assigned("a", "S", start()), assigned("a", "P", start())];
    let both = [books[0].clone(), books[0].clone()];
    for error in [resolve(&twice, &books, now()), resolve(&one, &both, now())] {
        assert!(
            matches!(error, PortfolioMarginError::SameEffective { .. }),
            "{error}"
        );
    }
    let unknown = resolve(&[assigned("a", "Q", start())], &books, now());
    assert!(matches!(
        unknown,
        PortfolioMarginError::UnknownManager { .. }
    ));

    let mut neither = books.clone();
    neither[0].portfolio.clear();
    let mut two_methods = books.clone();
    two_methods[0].portfolio[0].manager = "S".into();
    let mut two_sets = books.clone();
    two_sets[0].portfolio.push(portfolio_rules());
    for (manager, books) in [("P", neither), ("S", two_methods), ("P", two_sets)] {
        let error = resolve(&[assigned("a", manager, start())], &books, now());
        assert!(
            matches!(error, PortfolioMarginError::ManagerRules { .. }),
            "{error}"
        );
    }
}

#[test]
fn every_charge_is_in_the_rows() {
    let mut held = unhedged();
    held.cash = 3_000.0;
    held.cash_price = 0.95;
    held.collateral = vec![token("wSYN", 1.0), token("other", 0.5)];
    held.collateral[0].confidence = 0.4;
    held.collateral[1].confidence = 0.1;
    let market = &mut held.markets[0];
    market.perpetuals[0].unsettled = -25.0;
    market.spot_confidence = 0.3;
    market.options = vec![
        option("call", OptionKind::Call, 900.0, -2.0),
        option("wing", OptionKind::Call, 950.0, 1.0),
        option("put", OptionKind::Put, 1_200.0, 0.5),
    ];
    for o in &mut market.options {
        // Standard margin takes this negative rate as zero.
        o.discount = 1.02;
        o.vol = 0.6;
    }
    let (standard, portfolio) = (margin(&held, "S"), margin(&held, "P"));
    for margin in [&standard, &portfolio] {
        adds_up(margin);
        for item in ["low_confidence", "depeg", "short_option", "perpetual"] {
            let found = margin.contributions.iter().any(|c| c.item == item);
            assert!(found, "{item} under {}", margin.method().code());
        }
        // An asset not listed is value and its whole haircut, and no charge.
        let other = margin
            .contributions
            .iter()
            .filter(|c| c.position == "other");
        let rows: Vec<_> = other.map(|c| (c.item, c.initial, c.maintenance)).collect();
        assert_eq!(
            rows,
            [
                ("collateral_value", 500.0, 500.0),
                ("collateral_haircut", -500.0, -500.0)
            ]
        );
    }
    differences_add_up(&compare_margins(&standard, &portfolio).unwrap());
}

#[test]
fn portfolio_collateral_is_margined_with_what_it_tracks() {
    // The token hedges a short perpetual: 1,000 less its 5% haircut and the 5%
    // on the perpetual, with no loss left either way.
    let mut held = unhedged();
    held.cash = 0.0;
    held.collateral = vec![token("wSYN", 1.0)];
    held.markets[0].perpetuals[0].quantity = -1.0;
    close(margin(&held, "P").maintenance_margin(), 900.0);

    // Borrowed, it is owed with 10% on top and loses 10% in a rise.
    held.cash = 2_000.0;
    held.collateral = vec![token("wSYN", -1.0)];
    held.markets[0].perpetuals.clear();
    close(margin(&held, "P").maintenance_margin(), 800.0);

    held.markets.clear();
    assert!(matches!(
        try_margin(&held, "P").unwrap_err(),
        PortfolioMarginError::NoMarket { .. }
    ));
    held.collateral = vec![token("other", -1.0)];
    assert!(matches!(
        try_margin(&held, "P").unwrap_err(),
        PortfolioMarginError::NotListed { .. }
    ));
}

#[test]
fn portfolio_margin_refuses_open_orders_and_unlisted_markets() {
    let mut ordered = unhedged();
    ordered.markets[0].orders = vec![OpenOrder {
        position: OrderedPosition::Perpetual(perpetual("order", 1.0)),
        price: 1_000.0,
    }];
    assert!(matches!(
        try_margin(&ordered, "P").unwrap_err(),
        PortfolioMarginError::OrdersNotReserved { .. }
    ));
    // Standard margin reserves 10% of it.
    let standard = margin(&ordered, "S");
    close(standard.initial_margin(), 100.0);
    close(standard.available_funds(), 0.0);

    let mut unlisted = unhedged();
    unlisted.markets[0].underlying = "ALT".into();
    assert!(matches!(
        try_margin(&unlisted, "P").unwrap_err(),
        PortfolioMarginError::NotListed { .. }
    ));
}

fn closeout_terms() -> CloseoutTerms {
    CloseoutTerms {
        assumptions: vec![CloseoutAssumption {
            underlying: "SYN".into(),
            price_spread: 0.001,
            vol_spread: 0.0,
            linear_depth: 0.25,
            option_depth: 0.25,
        }],
        perpetual_fee: 0.0005,
        option_fee: 0.0,
    }
}

#[test]
fn each_stress_is_shown_alone_and_together() {
    let mut held = unhedged();
    held.collateral = vec![token("wSYN", 1.0)];
    let margin = margin(&held, "S");
    close(margin.initial_margin(), 600.0);
    close(margin.maintenance_margin(), 900.0);
    let stress = AccountStress {
        scope: ShockScope {
            underlying: None,
            tracking: vec!["wSYN".into()],
        },
        shock: MarginShock {
            spot: -0.1,
            vol: 0.5,
            collateral: -0.2,
        },
        confidence: Some(0.4),
        closeout: Some(closeout_terms()),
    };
    let stressed = margin.stress(&stress).unwrap();
    // Spot: 100 lost on the perpetual, 10% of the token's credit, and 10% less
    // charged. Confidence: 60% of the token and of the perpetual. Liquidity: four
    // times the spread for four times the depth, and the fee.
    let expected = [
        ("spot", -140.0, -170.0),
        ("vol", 0.0, 0.0),
        ("collateral", -100.0, -150.0),
        ("oracle_confidence", -1_200.0, 0.0),
        ("liquidity", -4.5, -4.5),
        // All together: 100 cash, a token at 720 and a perpetual at 900.
        ("interaction", 238.45, 15.45),
    ];
    assert_eq!(stressed.effects.len(), expected.len());
    for (effect, (name, initial, maintenance)) in stressed.effects.iter().zip(expected) {
        assert_eq!(effect.effect, name);
        close(effect.initial, initial);
        close(effect.maintenance, maintenance);
    }
    close(stressed.initial_after(), -606.05);
    close(stressed.maintenance_after(), 590.95);

    let nothing = margin.stress(&AccountStress::default()).unwrap();
    close(nothing.maintenance_after(), 900.0);
    let refused = AccountStress {
        confidence: Some(1.5),
        ..AccountStress::default()
    };
    assert!(margin.stress(&refused).is_err());
}

#[test]
fn a_partial_closeout_restores_a_breached_account() {
    let mut held = unhedged();
    held.cash = 140.0;
    let breached = margin(&held, "P");
    let close_half = PartialClose {
        underlying: "SYN".into(),
        label: "long".into(),
        fraction: 0.5,
    };
    let closeout = breached
        .partial_closeout(&[close_half], &closeout_terms())
        .unwrap();
    // Half the 150 is released. Slippage is twice the spread on 500, and the fee
    // is 0.25.
    close(closeout.cost(), -1.25);
    close(closeout.margin_after, -10.0 + 75.0 - 1.25);
    assert_eq!(closeout.outcome(), CloseoutOutcome::Restored);
}
