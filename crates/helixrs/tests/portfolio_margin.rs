//! Portfolio margin. The reference profile is a venue's published parameters,
//! and its worked example is the independent reference for the numbers. Other
//! expected figures are worked by hand or follow from an identity.
//!
//! Source: Derive, "Portfolio Margin" and "Portfolio Margin Parameters",
//! <https://docs.derive.xyz/portfolio-margin> and
//! <https://docs.derive.xyz/portfolio-margin-parameters>, read 2026-12-28.

use helixrs::{
    AccountMarginRules, CloseoutAssumption, ForwardRules, LinearPerpetual, LinearPerpetualTerms,
    ListedOption, ListedOptionTerms, LossSource, MarginAccount, MarginBucket, MarginCollateral,
    MarginOption, MarginPerpetual, MarginRate, MarginScenario, MarginVolShock, OptionDiscountRules,
    OptionKind, PortfolioMargin, PortfolioMarginError, SkewRules, UnderlyingMarginRules,
    UnderlyingStress, VolShockRules, closeout_cost, portfolio_margin, stress_margin_account,
};
use jiff::{SignedDuration, Timestamp};

fn now() -> Timestamp {
    "2026-12-28T08:00:00Z".parse().unwrap()
}

fn close(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} is not {b}");
}

fn both(initial: f64, maintenance: f64) -> MarginRate {
    MarginRate {
        initial,
        maintenance,
    }
}

/// The reference rules of BTC, or of ETH where `step` is 0.04. Volatility is
/// floored both ways, as the worked example has it. The parameter table floors
/// up shocks only.
fn rules(step: f64) -> UnderlyingMarginRules {
    let tail = if step == 0.04 {
        [
            0.14, 0.28, 0.1848, 0.0924, 0.0231, 0.010_267, 0.005_775, 0.003_696,
        ]
    } else {
        [
            0.122_624, 0.245, 0.161_741, 0.080_871, 0.020_218, 0.008_976, 0.005_044, 0.003_228,
        ]
    };
    let mut scenarios = MarginScenario::grid(step, 4);
    let spots = [-0.66, -0.33, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0];
    scenarios.extend(
        spots
            .into_iter()
            .zip(tail)
            .map(|(spot_shock, dampening)| MarginScenario {
                spot_shock,
                vol_shock: MarginVolShock::Up,
                dampening,
            }),
    );
    UnderlyingMarginRules {
        scenarios,
        vol_shock: VolShockRules {
            up: 0.40,
            down: 0.25,
            short_term_power: 0.3,
            long_term_power: 0.13,
            min_days: 1.0,
            min_vol_up: 0.5,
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
            up: step,
            down: -step,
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
        loss_factor: both(1.0, 0.8),
        perpetual_rate: both(0.015, 0.0075),
        short_option_rate: both(0.0025, 0.0015),
    }
}

fn account_rules() -> AccountMarginRules {
    AccountMarginRules {
        confidence_threshold: 0.55,
        confidence_scale: 0.4,
        peg_threshold: 0.99,
        peg_factor: 4.0,
    }
}

fn option(label: &str, kind: OptionKind, strike: f64, quantity: f64, days: i32) -> MarginOption {
    let years = f64::from(days) / 365.0;
    MarginOption {
        label: label.into(),
        contract: ListedOption::new(ListedOptionTerms {
            underlying: "BTC".into(),
            quote: "USDC".into(),
            strike,
            expiry: now() + SignedDuration::from_hours(24 * i64::from(days)),
            kind,
            multiplier: 1.0,
        })
        .unwrap(),
        quantity,
        forward: 100_500.0,
        vol: 0.55,
        discount: (-0.05 * years).exp(),
        confidence: 1.0,
    }
}

fn perpetual(underlying: &str, quantity: f64, price: f64) -> MarginPerpetual {
    MarginPerpetual {
        label: format!("{underlying} perpetual"),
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

fn cbbtc(quantity: f64) -> MarginCollateral {
    MarginCollateral {
        asset: "cbBTC".into(),
        quantity,
        price: 100_000.0,
        confidence: 1.0,
        haircut: both(0.14, 0.126),
    }
}

fn btc(options: Vec<MarginOption>, perpetuals: Vec<MarginPerpetual>) -> MarginBucket {
    MarginBucket {
        underlying: "BTC".into(),
        spot: 100_000.0,
        spot_confidence: 1.0,
        perpetual_confidence: 1.0,
        options,
        perpetuals,
        collateral: vec![],
        rules: rules(0.035),
    }
}

fn account(cash: f64, buckets: Vec<MarginBucket>) -> MarginAccount {
    MarginAccount {
        settlement: "USDC".into(),
        cash,
        cash_price: 1.0,
        buckets,
        collateral: vec![],
        rules: account_rules(),
    }
}

/// The published example: a call spread sold against a coin held.
fn example() -> MarginAccount {
    let mut bucket = btc(
        vec![
            option("short 100k", OptionKind::Call, 100_000.0, -0.1, 30),
            option("long 115k", OptionKind::Call, 115_000.0, 0.1, 30),
        ],
        vec![],
    );
    bucket.collateral = vec![cbbtc(0.1)];
    account(2_000.0, vec![bucket])
}

/// A sold straddle, with the perpetual that hedges its delta or without.
fn straddle(hedge: f64) -> MarginAccount {
    let put = option("short put", OptionKind::Put, 95_000.0, -1.0, 30);
    let perpetuals = if hedge == 0.0 {
        vec![]
    } else {
        vec![perpetual("BTC", hedge, 100_000.0)]
    };
    account(60_000.0, vec![btc(vec![put], perpetuals)])
}

type Feed = fn(&mut MarginAccount, f64);

fn margin(account: &MarginAccount) -> PortfolioMargin {
    portfolio_margin(account, now()).unwrap()
}

fn item(margin: &PortfolioMargin, item: &str) -> (f64, f64) {
    margin
        .contributions
        .iter()
        .filter(|c| c.item == item)
        .fold((0.0, 0.0), |sum, c| {
            (sum.0 + c.initial, sum.1 + c.maintenance)
        })
}

/// Published figures are to the cent, so half a cent is their rounding. Those
/// that sum rounded parts are given a cent.
#[test]
fn the_published_example_is_reproduced() {
    let report = margin(&example());
    close(report.mark_to_market, 11_531.14, 0.005_1);
    let bucket = &report.buckets[0];
    // Option and collateral P&L together, scenarios 1 to 23 in order.
    let published = [
        1_012.43, 745.01, 692.38, 676.78, 480.71, 460.41, 455.63, 217.92, 230.62, 236.91, -45.25,
        -1.93, 14.18, -310.84, -242.34, -219.04, -580.95, -495.18, -468.22, -857.53, -763.77,
        -736.87, -1_142.25,
    ];
    for (i, expected) in published.into_iter().enumerate() {
        close(bucket.scenarios[i].1, expected, 0.005_1);
    }
    // The tail nodes the example states, at -66% and -33%. The first is held to
    // its loss before dampening: the example rounds that factor to 0.12262,
    // where the parameter table has 0.122624.
    close(bucket.scenarios[23].1 / 0.122_624, -6_131.14, 0.005_1);
    close(bucket.scenarios[24].1, -698.87, 0.01);
    close(bucket.skew_loss, -22.89, 0.005_1);
    close(bucket.forward_loss, -77.71, 0.005_1);
    assert_eq!(bucket.source, LossSource::Scenario(22));
    close(bucket.worst_loss, -1_142.25, 0.005_1);
    let (initial, maintenance) = item(&report, "short_options");
    close(initial, -25.0, 1e-9);
    close(maintenance, -15.0, 1e-9);
    let (initial, maintenance) = item(&report, "collateral");
    close(initial, -1_400.0, 1e-9);
    close(maintenance, -1_260.0, 1e-9);
    close(report.maintenance_margin, 9_342.34, 0.01);
    close(report.initial_margin, 8_963.89, 0.01);
}

#[test]
fn the_grid_is_23_joint_shocks() {
    let grid = MarginScenario::grid(0.035, 4);
    assert_eq!(grid.len(), 23);
    close(grid[0].spot_shock, 0.14, 1e-15);
    close(grid[22].spot_shock, -0.14, 1e-15);
    for edge in [grid[0], grid[22]] {
        assert_eq!(edge.vol_shock, MarginVolShock::Up);
    }
    assert_eq!(grid[12].vol_shock, MarginVolShock::Down);
    close(grid[12].spot_shock, 0.0, 0.0);
}

#[test]
fn a_hedge_lowers_the_requirement() {
    let unhedged = margin(&straddle(0.0));
    // A short put is long the underlying, so the hedge is a short perpetual.
    let hedged = margin(&straddle(-0.35));
    // The hedge is worth nothing today, so the difference is all requirement.
    close(unhedged.mark_to_market, hedged.mark_to_market, 1e-9);
    assert!(hedged.maintenance_margin > unhedged.maintenance_margin + 2_000.0);
    assert!(hedged.initial_margin > unhedged.initial_margin + 2_000.0);

    let (alone, netted) = (&unhedged.buckets[0], &hedged.buckets[0]);
    assert!(alone.worst_loss < netted.worst_loss);
    close(alone.hedge_offset(), 0.0, 1e-9);
    close(alone.concentration(), 1.0, 1e-12);
    assert!(netted.hedge_offset() > 0.0);
    assert!(netted.concentration() < 1.0 && netted.concentration() > 0.5);
    // Alone, a short perpetual's worst is the grid's top: 0.35 × 100,000 × 14%.
    close(netted.positions[1].standalone_loss, -4_900.0, 1e-9);
    close(netted.positions[0].standalone_loss, alone.worst_loss, 1e-9);
    // The perpetual's own charge is the cost of the hedge.
    close(
        item(&hedged, "perpetuals").0,
        -0.35 * 100_000.0 * 0.015,
        1e-9,
    );
    let worst: f64 = netted.positions.iter().map(|p| p.worst_pnl).sum();
    close(worst, netted.worst_loss, 1e-9);

    // A perpetual the other way adds to the risk it was meant to offset.
    let doubled = margin(&straddle(0.35));
    assert!(doubled.maintenance_margin < unhedged.maintenance_margin);
}

#[test]
fn an_exact_offset_leaves_only_the_static_charge() {
    let mut bucket = btc(vec![], vec![perpetual("BTC", -0.5, 100_000.0)]);
    bucket.collateral = vec![cbbtc(0.5)];
    let report = margin(&account(0.0, vec![bucket]));
    close(report.buckets[0].worst_loss, 0.0, 1e-9);
    // Each side alone loses 0.5 × 100,000 × 14%.
    close(report.buckets[0].hedge_offset(), 14_000.0, 1e-9);
    close(report.buckets[0].concentration(), 0.5, 1e-12);
    // 50,000 less haircut 12.6% and perpetual charge 0.75%.
    close(
        report.maintenance_margin,
        50_000.0 * (1.0 - 0.126 - 0.0075),
        1e-9,
    );
}

#[test]
fn low_confidence_moves_initial_margin_only() {
    let base = straddle(-0.35);
    let before = margin(&base);
    // Each feed the options or perpetual read, lowered alone. The threshold is
    // strict, so 0.55 costs nothing. Charges are 0.4 × size × spot × (1 − 0.5).
    let (put, perpetual) = (0.4 * 100_000.0 * 0.5, 0.4 * 35_000.0 * 0.5);
    let feeds: [(Feed, f64); 3] = [
        (|a, c| a.buckets[0].options[0].confidence = c, put),
        (|a, c| a.buckets[0].spot_confidence = c, put + perpetual),
        (
            |a, c| a.buckets[0].perpetual_confidence = c,
            put + perpetual,
        ),
    ];
    for (set, charge) in feeds {
        for (confidence, expected) in [(0.55, 0.0), (0.5, charge)] {
            let mut lowered = base.clone();
            set(&mut lowered, confidence);
            let after = margin(&lowered);
            assert_eq!(
                after.maintenance_margin.to_bits(),
                before.maintenance_margin.to_bits()
            );
            assert_eq!(after.buckets, before.buckets);
            close(before.initial_margin - after.initial_margin, expected, 1e-9);
            assert_eq!(item(&after, "low_confidence").1, 0.0);
        }
    }
}

#[test]
fn low_confidence_counts_long_options_and_collateral() {
    let mut held = example();
    held.buckets[0].options[1].confidence = 0.25;
    close(
        item(&margin(&held), "low_confidence").0,
        -0.4 * 10_000.0 * 0.75,
        1e-9,
    );
    let mut held = example();
    held.buckets[0].collateral[0].confidence = 0.25;
    close(
        item(&margin(&held), "low_confidence").0,
        -0.4 * 10_000.0 * 0.75,
        1e-9,
    );
    let mut plain = account(0.0, vec![]);
    plain.collateral = vec![cbbtc(-0.1)];
    plain.collateral[0].confidence = 0.25;
    let report = margin(&plain);
    close(item(&report, "low_confidence").0, -3_000.0, 1e-9);
    // A borrowed asset: its value and its haircut are both required.
    close(report.maintenance_margin, -10_000.0 - 1_260.0, 1e-9);
}

#[test]
fn a_cash_asset_below_its_peg_moves_initial_margin_only() {
    let mut depegged = example();
    let before = margin(&depegged);
    depegged.cash_price = 0.94;
    let after = margin(&depegged);
    assert_eq!(
        after.maintenance_margin.to_bits(),
        before.maintenance_margin.to_bits()
    );
    // The loss factor rises by 4 × 0.05.
    close(
        after.initial_margin - before.initial_margin,
        0.2 * before.buckets[0].worst_loss,
        1e-9,
    );
}

#[test]
fn underlyings_do_not_offset() {
    let mut eth = btc(vec![], vec![perpetual("ETH", -10.0, 4_000.0)]);
    eth.underlying = "ETH".into();
    eth.spot = 4_000.0;
    eth.rules = rules(0.04);
    let btc = btc(vec![], vec![perpetual("BTC", 0.4, 100_000.0)]);
    let report = margin(&account(20_000.0, vec![btc, eth]));
    // Long BTC and short ETH, 40,000 each: 14% and 16% of it, both charged.
    close(report.buckets[0].worst_loss, -5_600.0, 1e-9);
    close(report.buckets[1].worst_loss, -6_400.0, 1e-9);
    close(
        report.maintenance_margin,
        20_000.0 - 0.8 * 12_000.0 - 80_000.0 * 0.0075,
        1e-9,
    );
    let initial: f64 = report.contributions.iter().map(|c| c.initial).sum();
    close(initial, report.initial_margin, 1e-9);
}

#[test]
fn a_shorter_expiry_takes_a_larger_volatility_shock() {
    // Volatility alone, so scenario 11 is the shocked vega of each expiry.
    for (days, power) in [(1, 0.3), (7, 0.3), (30, 0.3), (120, 0.13)] {
        let held = option("call", OptionKind::Call, 100_500.0, -1.0, days);
        let mut own = rules(0.035);
        own.discount = OptionDiscountRules {
            long_factor: 1.0,
            long_rate_factor: 0.0,
            long_rate: 0.0,
            short_factor: 1.0,
            short_rate_factor: 0.0,
            short_rate: 0.0,
        };
        let mut bucket = btc(vec![held], vec![]);
        bucket.rules = own;
        let pnl = margin(&account(0.0, vec![bucket])).buckets[0].scenarios[10].1;
        // At the money, Black-76 is D × F × (2N(σ√t / 2) − 1).
        let years = f64::from(days) / 365.0;
        let vol = 0.55 * (1.0 + 0.4 * (30.0 / f64::from(days)).powf(power));
        let price = |vol: f64| {
            let d = vol * years.sqrt() / 2.0;
            // erf(d / √2) by its series, which converges fast for small d.
            let x = d / std::f64::consts::SQRT_2;
            let mut term = x;
            let mut sum = x;
            for n in 1..30 {
                term *= -x * x / f64::from(n);
                sum += term / f64::from(2 * n + 1);
            }
            100_500.0 * (-0.05 * years).exp() * sum * 2.0 / std::f64::consts::PI.sqrt()
        };
        close(pnl, price(0.55) - price(vol), 1e-6);
    }
}

/// A long straddle at 40% volatility, below the 50% floor. A down shock takes
/// it to 30%, or up to 50% where down shocks are floored too. Expected values
/// are Black-76 at the money, worked outside the library.
#[test]
fn a_floor_on_up_shocks_only_leaves_the_down_shock_a_loss() {
    let straddle = |min_vol_down| {
        let legs = [("call", OptionKind::Call), ("put", OptionKind::Put)];
        let options = legs.map(|(label, kind)| MarginOption {
            vol: 0.4,
            ..option(label, kind, 100_500.0, 1.0, 30)
        });
        let mut bucket = btc(options.into(), vec![]);
        bucket.rules.vol_shock.min_vol_down = min_vol_down;
        margin(&account(0.0, vec![bucket])).buckets.remove(0)
    };
    let (up_only, floored) = (straddle(0.0), straddle(0.5));
    // Scenario 13: spot unchanged, volatility down.
    close(up_only.scenarios[12].1, -2_478.98, 0.005_1);
    close(floored.scenarios[12].1, 1_964.19, 0.005_1);
    assert_eq!(up_only.source, LossSource::Scenario(12));
    close(up_only.worst_loss, -2_478.98, 0.005_1);
    close(floored.worst_loss, -256.48, 0.005_1);
    // The floor on down shocks touches nothing else.
    for (a, b) in up_only.scenarios.iter().zip(&floored.scenarios) {
        if a.0.vol_shock != MarginVolShock::Down {
            assert_eq!(a, b);
        }
    }
}

#[test]
fn each_expiry_takes_its_own_worst_skew() {
    let near = option("near", OptionKind::Call, 120_000.0, -1.0, 30);
    let mut far = option("far", OptionKind::Call, 120_000.0, 1.0, 90);
    far.forward = 101_000.0;
    let skew = |options| margin(&account(0.0, vec![btc(options, vec![])])).buckets[0].skew_loss;
    let (one, two) = (skew(vec![near.clone()]), skew(vec![far.clone()]));
    assert!(one < 0.0 && two < 0.0);
    close(skew(vec![near, far]), one + two, 1e-9);
}

#[test]
fn a_strike_nets_calls_against_puts() {
    let charge = |options| {
        item(
            &margin(&account(0.0, vec![btc(options, vec![])])),
            "short_options",
        )
        .1
    };
    let call = option("call", OptionKind::Call, 100_000.0, -1.0, 30);
    let put = option("put", OptionKind::Put, 100_000.0, 0.4, 30);
    let other = option("other", OptionKind::Put, 90_000.0, 5.0, 30);
    close(charge(vec![call, put, other]), -0.6 * 150.0, 1e-9);
}

#[test]
fn an_option_at_expiry_is_worth_its_intrinsic_value() {
    let held = option("expiring", OptionKind::Call, 100_000.0, 1.0, 0);
    let report = margin(&account(0.0, vec![btc(vec![held], vec![])]));
    close(report.mark_to_market, 500.0, 1e-9);
    assert!(report.maintenance_margin.is_finite());
}

#[test]
fn a_joint_stress_breaks_the_hedge_the_margin_nets() {
    let mut bucket = btc(vec![], vec![perpetual("BTC", -0.5, 100_000.0)]);
    bucket.collateral = vec![cbbtc(0.5)];
    let mut held = account(1_000.0, vec![bucket]);
    held.collateral = vec![MarginCollateral {
        asset: "USDT".into(),
        quantity: 2_000.0,
        price: 1.0,
        confidence: 1.0,
        haircut: both(0.04, 0.02),
    }];
    let stress = |underlying: &str, spot_shock, collateral_basis| UnderlyingStress {
        underlying: underlying.into(),
        spot_shock,
        vol_shock: 0.0,
        perpetual_basis: 0.0,
        collateral_basis,
    };
    let before = margin(&held);
    let together = stress_margin_account(&held, &[stress("BTC", -0.4, 0.0)], now()).unwrap();
    close(together.total(), 0.0, 1e-9);
    let apart = [stress("BTC", -0.4, -0.05), stress("USDT", -0.1, 0.0)];
    let apart = stress_margin_account(&held, &apart, now()).unwrap();
    // The token loses a further 5% of its 30,000, and USDT 10% of 2,000.
    close(apart.total(), -1_500.0 - 200.0, 1e-9);
    close(apart.stressed_value(), 53_000.0 - 1_700.0, 1e-9);
    assert_eq!(apart.positions.len(), 3);
    assert_eq!(margin(&held), before);
}

#[test]
fn a_joint_stress_revalues_options_in_full() {
    let held = example();
    let moves = [UnderlyingStress {
        underlying: "BTC".into(),
        spot_shock: 0.0,
        vol_shock: -1.0,
        perpetual_basis: 0.0,
        collateral_basis: 0.0,
    }];
    // With no volatility left only the lower strike has value: 500 on 0.1.
    let report = stress_margin_account(&held, &moves, now()).unwrap();
    let discount = (-0.05_f64 * 30.0 / 365.0).exp();
    close(report.stressed_value(), 12_000.0 - 50.0 * discount, 1e-9);
}

#[test]
fn a_size_beyond_the_depth_costs_more_to_close() {
    let assume = |linear_depth, option_depth| {
        [CloseoutAssumption {
            underlying: "BTC".into(),
            price_spread: 0.001,
            vol_spread: 0.02,
            linear_depth,
            option_depth,
        }]
    };
    let held = straddle(-0.35);
    let cost = |depths: (f64, f64)| {
        let report = closeout_cost(&held, &assume(depths.0, depths.1), now()).unwrap();
        (report.positions[0].pnl, report.positions[1].pnl)
    };
    let (put, hedge) = cost((1.0, 1.0));
    assert!(put < 0.0);
    close(hedge, -35.0, 1e-9);
    let (thin_put, thin_hedge) = cost((0.175, 0.25));
    close(thin_hedge, 2.0 * hedge, 1e-9);
    close(thin_put, 4.0 * put, 1e-9);
}

#[test]
fn records_explain_the_margin() {
    let report = margin(&example());
    assert_eq!(report.records().len(), report.contributions.len());
    assert_eq!(report.scenario_records().len(), 31 + 2);
    assert_eq!(report.position_records().len(), 3);
    assert_eq!(report.bucket_records().len(), 1);
}

#[test]
fn refusals_name_the_reason() {
    let refuse = |change: fn(&mut MarginAccount)| {
        let mut held = example();
        change(&mut held);
        portfolio_margin(&held, now()).unwrap_err().to_string()
    };
    for (change, reason) in [
        (
            (|a| a.buckets[0].options[0].vol = f64::NAN) as fn(&mut MarginAccount),
            "vol is not valid, got NaN",
        ),
        (|a| a.buckets[0].spot_confidence = 1.1, "spot_confidence"),
        (
            |a| a.buckets[0].options[1].forward = 1.0,
            "another forward or discount",
        ),
        (|a| a.buckets[0].underlying = "ETH".into(), "is not on ETH"),
        (|a| a.settlement = "USD".into(), "is not quoted in USD"),
        (|a| a.buckets[0].rules.scenarios.clear(), "hold no scenario"),
        (
            |a| a.buckets.push(a.buckets[0].clone()),
            "BTC is given twice",
        ),
        (
            |a| a.buckets[0].rules.vol_shock.min_vol_down = -0.1,
            "min_vol_down",
        ),
        (
            |a| a.buckets[0].rules.scenarios[0].spot_shock = -1.0,
            "spot_shock",
        ),
    ] {
        let message = refuse(change);
        assert!(message.contains(reason), "{message}");
    }
    let late = now() + SignedDuration::from_hours(24 * 31);
    assert!(matches!(
        portfolio_margin(&example(), late),
        Err(PortfolioMarginError::Expired { .. })
    ));
    let unknown = [UnderlyingStress {
        underlying: "SOL".into(),
        spot_shock: 0.0,
        vol_shock: 0.0,
        perpetual_basis: 0.0,
        collateral_basis: 0.0,
    }];
    assert!(matches!(
        stress_margin_account(&example(), &unknown, now()),
        Err(PortfolioMarginError::UnknownUnderlying { .. })
    ));
}
