//! Liquidation boundaries and partial closeouts. Every account, price and rule
//! is made up. Expected figures are worked by hand from the margin rules, or by
//! margining an account whose prices were moved by hand.

use helixrs::{
    AccountMarginRules, BreachCrossing, CloseoutAssumption, CloseoutOutcome, CloseoutTerms,
    CollateralBalance, CollateralRule, ForwardRules, LinearPerpetual, LinearPerpetualTerms,
    LiquidationBoundary, ListedOption, ListedOptionTerms, MarginAccount, MarginBucket,
    MarginCollateral, MarginFactor, MarginManager, MarginOption, MarginPerpetual, MarginRate,
    MarginScenario, MarginShock, MarginVolShock, MarginedAccount, NoThreshold, OpenOrder,
    OptionDiscountRules, OptionKind, OrderedPosition, PartialClose, PartialCloseout,
    PortfolioMarginError, RiskUniverse, ShockRange, ShockRanges, ShockScope, ShortOptionRules,
    SkewRules, StandardMarginAccount, StandardMarginRules, StandardMarket, StandardMarketRules,
    UnderlyingMarginRules, VolShockRules, closeout_cost, liquidation_boundary, partial_closeout,
    portfolio_margin, standard_margin,
};
use jiff::{SignedDuration, Timestamp};

fn now() -> Timestamp {
    "2026-12-30T08:00:00Z".parse().unwrap()
}

fn close(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} is not {b}");
}

fn rate(maintenance: f64) -> MarginRate {
    MarginRate {
        initial: 2.0 * maintenance,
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

/// A perpetual is charged 5% of spot, a short option 10% and the token 25%.
fn universes() -> Vec<RiskUniverse> {
    let rules = StandardMarginRules {
        markets: ["SYN", "ALT"]
            .map(|underlying| StandardMarketRules {
                underlying: underlying.into(),
                perpetual_rate: Some(rate(0.05)),
                short_options: Some(ShortOptionRules {
                    call_spot: rate(0.1),
                    call_floor: 0.1,
                    put_spot: rate(0.1),
                    put_strike: rate(0.1),
                    uncovered_call: rate(1.0),
                }),
            })
            .into(),
        collateral: vec![CollateralRule {
            asset: "wSYN".into(),
            haircut: rate(0.25),
            borrow_haircut: None,
        }],
        contingency: contingency(),
    };
    vec![RiskUniverse {
        name: "made up".into(),
        settlement: "USDC".into(),
        managers: vec![MarginManager {
            id: "1".into(),
            rules: Some(rules),
        }],
    }]
}

fn perpetual(label: &str, underlying: &str, quantity: f64, price: f64) -> MarginPerpetual {
    MarginPerpetual {
        label: label.into(),
        contract: LinearPerpetual::new(LinearPerpetualTerms {
            underlying: underlying.into(),
            quote: "USDC".into(),
            settlement: "USDC".into(),
            multiplier: 1.0,
            quantity_increment: None,
        })
        .unwrap(),
        quantity,
        price,
        unsettled: 0.0,
    }
}

/// An option with the forward at 1,000 and no discount. Without volatility it is
/// worth its payoff, so an account of them can be worked by hand.
fn option(label: &str, kind: OptionKind, strike: f64, quantity: f64, vol: f64) -> MarginOption {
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
        vol,
        discount: 1.0,
        confidence: 1.0,
    }
}

fn market(options: Vec<MarginOption>, perpetuals: Vec<MarginPerpetual>) -> StandardMarket {
    StandardMarket {
        underlying: "SYN".into(),
        spot: 1_000.0,
        spot_confidence: 1.0,
        perpetual_confidence: 1.0,
        options,
        perpetuals,
        orders: vec![],
    }
}

fn standard(cash: f64, tokens: f64, markets: Vec<StandardMarket>) -> MarginedAccount {
    let collateral = if tokens == 0.0 {
        vec![]
    } else {
        vec![CollateralBalance {
            asset: "wSYN".into(),
            quantity: tokens,
            price: 1_000.0,
            confidence: 1.0,
        }]
    };
    MarginedAccount::Standard {
        account: StandardMarginAccount {
            manager: "1".into(),
            cash,
            cash_price: 1.0,
            collateral,
            markets,
        },
        universes: universes(),
    }
}

/// Rules under which maintenance margin is value less 5% of a perpetual's size,
/// and less the worst of the shocks given.
fn bucket_rules(scenarios: Vec<MarginScenario>) -> UnderlyingMarginRules {
    UnderlyingMarginRules {
        scenarios,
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
        loss_factor: rate(1.0),
        perpetual_rate: rate(0.05),
        short_option_rate: rate(0.0),
    }
}

fn unmoved() -> Vec<MarginScenario> {
    vec![MarginScenario {
        spot_shock: 0.0,
        vol_shock: MarginVolShock::Static,
        dampening: 1.0,
    }]
}

fn portfolio(
    cash: f64,
    options: Vec<MarginOption>,
    perpetuals: Vec<MarginPerpetual>,
    scenarios: Vec<MarginScenario>,
) -> MarginAccount {
    MarginAccount {
        settlement: "USDC".into(),
        cash,
        cash_price: 1.0,
        buckets: vec![MarginBucket {
            underlying: "SYN".into(),
            spot: 1_000.0,
            spot_confidence: 1.0,
            perpetual_confidence: 1.0,
            options,
            perpetuals,
            collateral: vec![],
            rules: bucket_rules(scenarios),
        }],
        collateral: vec![],
        rules: contingency(),
    }
}

fn range(low: f64, high: f64, steps: u32) -> ShockRange {
    ShockRange { low, high, steps }
}

fn ranges() -> ShockRanges {
    ShockRanges {
        spot: range(-0.5, 0.5, 10),
        vol: range(-0.5, 1.0, 3),
        collateral: range(-0.6, 0.0, 6),
    }
}

fn tracking() -> ShockScope {
    ShockScope {
        underlying: None,
        tracking: vec!["wSYN".into()],
    }
}

fn boundary(account: &MarginedAccount) -> LiquidationBoundary {
    liquidation_boundary(account, &ShockScope::default(), &ranges(), now()).unwrap()
}

fn maintenance(account: &MarginedAccount) -> f64 {
    match account {
        MarginedAccount::Standard { account, universes } => {
            standard_margin(account, universes, now())
                .unwrap()
                .maintenance_margin
        }
        MarginedAccount::Portfolio(account) => {
            portfolio_margin(account, now()).unwrap().maintenance_margin
        }
    }
}

fn at(account: &MarginedAccount, spot: f64, vol: f64, collateral: f64) -> f64 {
    let shock = MarginShock {
        spot,
        vol,
        collateral,
    };
    maintenance(&account.shocked(&ShockScope::default(), &shock).unwrap())
}

fn crossing(found: BreachCrossing, shock: f64, enters: bool) {
    close(found.shock, shock, 1e-10);
    assert_eq!(found.enters, enters);
}

#[test]
fn a_long_perpetual_has_one_threshold_under_either_margin() {
    // 100 of cash and one unit at 1,000: 100 + 1000 s - 50 (1 + s) is zero at
    // s = -50 / 950.
    let long = || vec![perpetual("long", "SYN", 1.0, 1_000.0)];
    let expected = -50.0 / 950.0;
    for account in [
        standard(100.0, 0.0, vec![market(vec![], long())]),
        MarginedAccount::Portfolio(portfolio(100.0, vec![], long(), unmoved())),
    ] {
        let found = boundary(&account);
        close(found.maintenance_margin, 50.0, 1e-9);
        assert_eq!(found.reasons, []);
        let (factor, shock) = found.threshold().unwrap();
        assert_eq!(factor, MarginFactor::Spot);
        close(shock, expected, 1e-10);
        // Just inside and just outside, with prices moved by hand.
        for (shock, covered) in [(expected + 1e-6, true), (expected - 1e-6, false)] {
            let price = 1_000.0 * (1.0 + shock);
            let mut held = long();
            held[0].price = price;
            held[0].unsettled = price - 1_000.0;
            let mut by_hand = portfolio(100.0, vec![], held, unmoved());
            by_hand.buckets[0].spot = price;
            let margin = maintenance(&MarginedAccount::Portfolio(by_hand));
            assert_eq!(margin >= 0.0, covered);
            close(at(&account, shock, 0.0, 0.0), margin, 1e-9);
        }
        assert!(at(&account, shock, 0.0, 0.0) >= 0.0);
        assert!(at(&account, shock - 1e-9, 0.0, 0.0) < 0.0);
        assert!(found.explanation().contains("-5.2632%"));
    }
}

#[test]
fn a_short_straddle_has_a_breach_each_way() {
    // Without volatility each leg is worth its payoff. With 300 of cash, up:
    // 300 - 1000 s - 100 (1 + s) - 100, since a put is charged the lower of 10%
    // of spot and strike. Down by u: 300 - 1000 u - 200 (1 - u).
    let legs = vec![
        option("call", OptionKind::Call, 1_000.0, -1.0, 0.0),
        option("put", OptionKind::Put, 1_000.0, -1.0, 0.0),
    ];
    let found = boundary(&standard(300.0, 0.0, vec![market(legs, vec![])]));
    let spot = &found.factors[0];
    assert_eq!(spot.crossings.len(), 2);
    crossing(spot.crossings[0], -100.0 / 800.0, true);
    crossing(spot.crossings[1], 100.0 / 1_100.0, true);
    assert!(!spot.monotone);
    assert_eq!(found.threshold(), None);
    assert_eq!(found.reasons, [NoThreshold::SeveralCrossings]);
    assert!(found.explanation().contains("more than once along spot"));
}

/// One put sold at 1,000 and two bought at 900, worth their payoff.
fn backspread(cash: f64) -> MarginedAccount {
    let legs = vec![
        option("sold", OptionKind::Put, 1_000.0, -1.0, 0.0),
        option("bought", OptionKind::Put, 900.0, 2.0, 0.0),
    ];
    MarginedAccount::Portfolio(portfolio(cash, legs, vec![], unmoved()))
}

#[test]
fn coverage_can_come_back_beyond_a_breach() {
    // With 50 of cash the sold put breaches at 950. Below 900 the two bought
    // gain twice as fast, and value is back to zero at 850.
    let account = backspread(50.0);
    for steps in [1, 2, 10, 37] {
        let ranges = ShockRanges {
            spot: range(-0.5, 0.5, steps),
            ..ranges()
        };
        let found = liquidation_boundary(&account, &ShockScope::default(), &ranges, now()).unwrap();
        let crossings = &found.factors[0].crossings;
        assert_eq!(crossings.len(), 2, "{steps} steps");
        crossing(crossings[0], -0.15, false);
        crossing(crossings[1], -0.05, true);
        assert_eq!(found.reasons, [NoThreshold::SeveralCrossings]);
    }
    assert!(at(&account, -0.05 + 1e-6, 0.0, 0.0) > 0.0);
    assert!(at(&account, -0.05 - 1e-6, 0.0, 0.0) < 0.0);
    assert!(at(&account, -0.15 + 1e-6, 0.0, 0.0) < 0.0);
    assert!(at(&account, -0.15 - 1e-6, 0.0, 0.0) > 0.0);
}

#[test]
fn a_narrow_breach_at_a_strike_is_found() {
    // Bought and sold puts with the lowest value, -100 + 99, only at 900.
    let mut account = backspread(99.0);
    let found = boundary(&account);
    crossing(found.factors[0].crossings[0], -0.101, false);
    crossing(found.factors[0].crossings[1], -0.099, true);
    // One more unit of cash and it only touches zero, which is covered.
    if let MarginedAccount::Portfolio(account) = &mut account {
        account.cash = 100.0;
    }
    let found = boundary(&account);
    assert!(found.factors[0].crossings.is_empty());
    assert_eq!(found.reasons, [NoThreshold::NoBreach]);
}

#[test]
fn collateral_that_falls_breaches_a_loan() {
    // 500 borrowed on one token at 1,000 with a 25% haircut: 750 (1 + c) = 500.
    let account = standard(-500.0, 1.0, vec![]);
    let found = boundary(&account);
    let (factor, shock) = found.threshold().unwrap();
    assert_eq!(factor, MarginFactor::Collateral);
    close(shock, -1.0 / 3.0, 1e-10);
    assert!(at(&account, 0.0, 0.0, -1.0 / 3.0 + 1e-6) > 0.0);
    assert!(at(&account, 0.0, 0.0, -1.0 / 3.0 - 1e-6) < 0.0);
}

#[test]
fn collateral_that_tracks_spot_gives_a_surface() {
    // Spot and collateral multiply: 750 (1 + s)(1 + c) = 500.
    let account = standard(-500.0, 1.0, vec![market(vec![], vec![])]);
    let found = liquidation_boundary(&account, &tracking(), &ranges(), now()).unwrap();
    assert_eq!(found.threshold(), None);
    assert_eq!(found.reasons, [NoThreshold::SeveralFactors]);
    assert!(found.explanation().contains("(spot, collateral)"));
    // Volatility from -50% in three steps of 50%, which hold zero, and seven
    // moves of collateral.
    assert_eq!(found.surface.len(), 4 * 7);
    for point in &found.surface {
        let c = point.collateral_shock;
        close(point.maintenance_margin, 750.0 * (1.0 + c) - 500.0, 1e-9);
        let expected = 500.0 / 750.0 / (1.0 + c) - 1.0;
        if (-0.5..=0.5).contains(&expected) {
            assert_eq!(point.crossings.len(), 1);
            // The covered side is above it, away from zero when it is positive.
            crossing(point.crossings[0], expected, expected < 0.0);
        } else {
            assert!(point.crossings.is_empty());
        }
    }
    // Not tracking, the same account moves with collateral alone.
    assert!(boundary(&account).threshold().is_some());
}

#[test]
fn an_option_with_volatility_gives_a_surface_that_reprices() {
    let mut scenarios = MarginScenario::grid(0.05, 3);
    scenarios.push(MarginScenario {
        spot_shock: -0.5,
        vol_shock: MarginVolShock::Up,
        dampening: 0.3,
    });
    let base = portfolio(
        260.0,
        vec![option("put", OptionKind::Put, 950.0, -1.0, 0.6)],
        vec![perpetual("hedge", "SYN", -0.3, 1_000.0)],
        scenarios,
    );
    let found = boundary(&MarginedAccount::Portfolio(base.clone()));
    assert!(found.reasons.contains(&NoThreshold::SeveralFactors));
    // Every crossing, checked on an account whose inputs are moved by hand.
    let by_hand = |spot: f64, vol: f64| {
        let mut moved = base.clone();
        let bucket = &mut moved.buckets[0];
        bucket.spot = 1_000.0 * (1.0 + spot);
        bucket.options[0].forward = 1_000.0 * (1.0 + spot);
        bucket.options[0].vol = 0.6 * (1.0 + vol);
        bucket.perpetuals[0].price = 1_000.0 * (1.0 + spot);
        bucket.perpetuals[0].unsettled = -0.3 * 1_000.0 * spot;
        portfolio_margin(&moved, now()).unwrap().maintenance_margin
    };
    let mut checked = 0;
    for point in &found.surface {
        close(
            point.maintenance_margin,
            by_hand(0.0, point.vol_shock),
            1e-9,
        );
        for c in &point.crossings {
            let away = 1e-7 * c.shock.signum() * if c.enters { 1.0 } else { -1.0 };
            assert!(by_hand(c.shock - away, point.vol_shock) > 0.0);
            assert!(by_hand(c.shock + away, point.vol_shock) < 0.0);
            checked += 1;
        }
    }
    assert!(checked > 0);
}

#[test]
fn a_breached_account_reports_where_it_recovers() {
    let account = standard(
        40.0,
        0.0,
        vec![market(vec![], vec![perpetual("long", "SYN", 1.0, 1_000.0)])],
    );
    let found = boundary(&account);
    assert_eq!(found.reasons, [NoThreshold::AlreadyBreached]);
    assert_eq!(found.threshold(), None);
    crossing(found.factors[0].crossings[0], 10.0 / 950.0, false);
}

#[test]
fn only_what_is_in_scope_moves() {
    let mut alt = market(vec![], vec![perpetual("alt", "ALT", 1.0, 1_000.0)]);
    alt.underlying = "ALT".into();
    let syn = market(vec![], vec![perpetual("syn", "SYN", 1.0, 1_000.0)]);
    let account = standard(200.0, 0.0, vec![syn, alt]);
    let threshold = |underlying: Option<&str>| {
        let scope = ShockScope {
            underlying: underlying.map(str::to_owned),
            tracking: vec![],
        };
        liquidation_boundary(&account, &scope, &ranges(), now())
            .unwrap()
            .threshold()
            .unwrap()
            .1
    };
    close(threshold(None), -100.0 / 1_900.0, 1e-10);
    close(threshold(Some("ALT")), -100.0 / 950.0, 1e-10);
}

#[test]
fn open_orders_do_not_move_the_boundary() {
    let mut held = market(vec![], vec![perpetual("long", "SYN", 1.0, 1_000.0)]);
    let clear = boundary(&standard(100.0, 0.0, vec![held.clone()]));
    // More orders on one expiry than standard margin can reserve for.
    held.orders = (0..20)
        .map(|_| OpenOrder {
            position: OrderedPosition::Option(option(
                "order",
                OptionKind::Call,
                1_100.0,
                -1.0,
                0.5,
            )),
            price: 10.0,
        })
        .collect();
    assert_eq!(boundary(&standard(100.0, 0.0, vec![held.clone()])), clear);
    // A move carries the orders too, so an ordinary account still margins.
    held.orders.truncate(1);
    held.options = vec![option("held", OptionKind::Call, 1_100.0, 1.0, 0.5)];
    assert!(at(&standard(100.0, 0.0, vec![held]), 0.01, 0.1, 0.0).is_finite());
}

fn terms(price_spread: f64) -> CloseoutTerms {
    CloseoutTerms {
        assumptions: vec![CloseoutAssumption {
            underlying: "SYN".into(),
            price_spread,
            vol_spread: 0.05,
            linear_depth: 0.25,
            option_depth: 0.25,
        }],
        perpetual_fee: 0.001,
        option_fee: 0.002,
    }
}

fn part(label: &str, fraction: f64) -> PartialClose {
    PartialClose {
        underlying: "SYN".into(),
        label: label.into(),
        fraction,
    }
}

/// One unit long from 1,000, after a fall of 6%: 100 - 60 - 47 is a shortfall
/// of 7.
fn fallen() -> MarginedAccount {
    let long = vec![perpetual("long", "SYN", 1.0, 1_000.0)];
    let shock = MarginShock {
        spot: -0.06,
        ..MarginShock::default()
    };
    standard(100.0, 0.0, vec![market(vec![], long)])
        .shocked(&ShockScope::default(), &shock)
        .unwrap()
}

fn closed(fraction: f64, price_spread: f64) -> PartialCloseout {
    let parts = [part("long", fraction)];
    partial_closeout(&fallen(), &parts, &terms(price_spread), now()).unwrap()
}

#[test]
fn a_large_enough_close_restores_coverage() {
    // Half of it is 0.5 units at 940, twice the depth, so the 0.1% spread
    // doubles: 0.94. The fee is 0.47 and 23.5 of requirement goes.
    let report = closed(0.5, 0.001);
    close(report.margin_before, -7.0, 1e-9);
    close(report.closed[0].proceeds, -30.0, 1e-9);
    close(report.closed[0].slippage, -0.94, 1e-9);
    close(report.closed[0].fee, -0.47, 1e-9);
    close(report.requirement_released(), 23.5, 1e-9);
    close(report.margin_after, -7.0 + 23.5 - 0.94 - 0.47, 1e-9);
    close(report.value_after, 40.0 - 1.41, 1e-9);
    assert_eq!(report.outcome(), CloseoutOutcome::Restored);
    assert!(report.explanation().starts_with("coverage is restored"));
    // What is left margins to the same figure on its own.
    close(maintenance(&report.residual), report.margin_after, 1e-9);
}

#[test]
fn a_small_or_costly_close_does_not() {
    // A tenth is within the depth: 4.7 released, 0.094 of slippage and fee each.
    let small = closed(0.1, 0.001);
    close(small.margin_after, -7.0 + 4.7 - 0.188, 1e-9);
    assert_eq!(small.outcome(), CloseoutOutcome::StillBreached);
    assert!(small.explanation().contains("not restored"));
    // At a 5% spread, doubled for size, half costs 47 and releases 23.5.
    let costly = closed(0.5, 0.05);
    close(costly.margin_after, -7.0 + 23.5 - 47.0 - 0.47, 1e-9);
    assert_eq!(costly.outcome(), CloseoutOutcome::Worsened);
}

#[test]
fn closing_all_leaves_the_cash() {
    let report = closed(1.0, 0.001);
    let MarginedAccount::Standard { account, .. } = &report.residual else {
        panic!("the residual is margined as the account was")
    };
    assert!(account.markets[0].perpetuals.is_empty());
    // Four times the depth: 3.76 of slippage and 0.94 of fee.
    close(account.cash, 40.0 - 3.76 - 0.94, 1e-9);
    close(report.margin_after, account.cash, 1e-9);
}

#[test]
fn an_option_closes_at_its_value_less_the_cost_of_closing_out() {
    let base = portfolio(
        180.0,
        vec![option("put", OptionKind::Put, 1_000.0, -1.0, 0.6)],
        vec![perpetual("hedge", "SYN", -0.5, 1_000.0)],
        MarginScenario::grid(0.05, 3),
    );
    let account = MarginedAccount::Portfolio(base.clone());
    let report = partial_closeout(&account, &[part("put", 0.4)], &terms(0.001), now()).unwrap();
    let mut slice = base.clone();
    slice.buckets[0].options[0].quantity = -0.4;
    slice.buckets[0].perpetuals.clear();
    let slippage = closeout_cost(&slice, &terms(0.001).assumptions, now()).unwrap();
    close(report.closed[0].slippage, slippage.total(), 1e-9);
    close(report.closed[0].fee, -0.4 * 1_000.0 * 0.002, 1e-9);
    // An at-the-money put on a forward, from the normal distribution.
    let years = 30.0_f64 / 365.0;
    let d = 0.5 * 0.6 * years.sqrt();
    let density = |x: f64| (-0.5 * x * x).exp() / std::f64::consts::TAU.sqrt();
    let steps = 2_000;
    let h = 2.0 * d / f64::from(steps);
    let area: f64 = (0..steps)
        .map(|i| density(-d + h * (f64::from(i) + 0.5)) * h)
        .sum();
    close(report.closed[0].proceeds, -0.4 * 1_000.0 * area, 1e-4);
    close(
        report.value_after - report.value_before,
        report.cost(),
        1e-9,
    );
    // Margined by hand: the residual option and the cash that is left.
    let mut left = base;
    left.buckets[0].options[0].quantity = -0.6;
    left.cash += report.closed[0].proceeds + report.cost();
    close(
        maintenance(&MarginedAccount::Portfolio(left)),
        report.margin_after,
        1e-9,
    );
}

#[test]
fn closing_a_hedge_can_deepen_a_breach() {
    let account = MarginedAccount::Portfolio(portfolio(
        150.0,
        vec![option("put", OptionKind::Put, 1_000.0, -1.0, 0.6)],
        vec![perpetual("hedge", "SYN", -0.5, 1_000.0)],
        MarginScenario::grid(0.05, 3),
    ));
    let report = partial_closeout(&account, &[part("hedge", 1.0)], &terms(0.0), now()).unwrap();
    assert!(report.requirement_released() < 0.0);
    assert!(report.margin_after < report.margin_before);
    assert!(report.explanation().contains("closing adds"));
}

#[test]
fn a_negative_rate_does_not_change_the_value_closed() {
    let mut sold = option("call", OptionKind::Call, 900.0, -1.0, 0.0);
    sold.discount = 1.01;
    let account = standard(500.0, 0.0, vec![market(vec![sold], vec![])]);
    let report = partial_closeout(&account, &[part("call", 0.5)], &terms(0.0), now()).unwrap();
    close(report.closed[0].proceeds, -50.0, 1e-9);
    close(
        report.value_after - report.value_before,
        report.cost(),
        1e-9,
    );
    assert_eq!(report.outcome(), CloseoutOutcome::StillCovered);
}

#[test]
fn refusals_name_the_cause() {
    let account = fallen();
    let closing = |closes: &[PartialClose], terms: &CloseoutTerms| {
        partial_closeout(&account, closes, terms, now()).unwrap_err()
    };
    let good = terms(0.001);
    assert!(matches!(
        closing(&[part("short", 0.5)], &good),
        PortfolioMarginError::UnknownPosition { .. }
    ));
    assert!(matches!(
        closing(&[part("long", 0.5), part("long", 0.5)], &good),
        PortfolioMarginError::DuplicateUnderlying { .. }
    ));
    for fraction in [0.0, 1.1, f64::NAN] {
        assert!(matches!(
            closing(&[part("long", fraction)], &good),
            PortfolioMarginError::InvalidNumber {
                input: "fraction",
                ..
            }
        ));
    }
    let mut none = good.clone();
    none.assumptions.clear();
    assert!(matches!(
        closing(&[part("long", 0.5)], &none),
        PortfolioMarginError::NoCloseoutAssumption { .. }
    ));
    let mut twice = market(
        vec![],
        vec![
            perpetual("same", "SYN", 1.0, 1_000.0),
            perpetual("same", "SYN", 1.0, 1_000.0),
        ],
    );
    twice.orders.clear();
    let twice = standard(500.0, 0.0, vec![twice]);
    assert!(partial_closeout(&twice, &[part("same", 0.5)], &good, now()).is_err());

    let search = |spot: ShockRange, scope: &ShockScope| {
        let ranges = ShockRanges { spot, ..ranges() };
        liquidation_boundary(&account, scope, &ranges, now())
    };
    let all = ShockScope::default();
    for bad in [
        range(-1.0, 0.5, 5),
        range(0.1, 0.5, 5),
        range(-0.5, -0.1, 5),
        range(0.0, 0.0, 5),
        range(-0.5, 0.5, 0),
        range(-0.5, 0.5, 201),
    ] {
        assert!(matches!(
            search(bad, &all),
            Err(PortfolioMarginError::InvalidNumber { .. })
        ));
    }
    let elsewhere = ShockScope {
        underlying: Some("ALT".into()),
        tracking: vec![],
    };
    assert!(matches!(
        search(range(-0.5, 0.5, 5), &elsewhere),
        Err(PortfolioMarginError::UnknownUnderlying { .. })
    ));
    assert!(search(range(-0.5, 0.5, 5), &tracking()).is_err());
}

#[test]
fn collateral_in_a_bucket_moves_with_it() {
    // 750 of credit on a token: 1000 (1 + s)(1 + c) less a quarter, less 500.
    let mut account = portfolio(-500.0, vec![], vec![], unmoved());
    account.buckets[0].collateral = vec![MarginCollateral {
        asset: "wSYN".into(),
        quantity: 1.0,
        price: 1_000.0,
        confidence: 1.0,
        haircut: rate(0.25),
    }];
    let found = boundary(&MarginedAccount::Portfolio(account));
    assert_eq!(found.reasons, [NoThreshold::SeveralFactors]);
    crossing(found.factors[0].crossings[0], -1.0 / 3.0, true);
    crossing(found.factors[2].crossings[0], -1.0 / 3.0, true);
}
