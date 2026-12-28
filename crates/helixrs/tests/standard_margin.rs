//! Standard margin. The independent reference is a venue's published worked
//! examples. Every other account is made up, and its expected figures are worked
//! by hand or by brute force.
//!
//! Source of the examples and rule values: Derive, "Standard Margin" and
//! "Standard Margin Parameters", <https://docs.derive.xyz/standard-margin> and
//! <https://docs.derive.xyz/standard-margin-parameters>, read 2026-12-28.

use helixrs::{
    AccountMarginRules, CollateralBalance, CollateralRule, LinearPerpetual, LinearPerpetualTerms,
    ListedOption, ListedOptionTerms, MarginManager, MarginOption, MarginPerpetual, MarginRate,
    OpenOrder, OptionKind, OrderedPosition, PortfolioMarginError, RiskUniverse, ShortOptionRules,
    StandardMargin, StandardMarginAccount, StandardMarginRules, StandardMarket,
    StandardMarketRules, resolve_margin_manager, standard_margin,
};
use jiff::{SignedDuration, Timestamp};

fn now() -> Timestamp {
    "2026-12-28T17:36:08Z".parse().unwrap()
}

fn january() -> Timestamp {
    "2027-01-29T08:00:00Z".parse().unwrap()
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

/// Two universes. In the first, manager 1 has standard rules and 5 does not.
fn universes() -> Vec<RiskUniverse> {
    let market = |underlying: &str| StandardMarketRules {
        underlying: underlying.into(),
        perpetual_rate: Some(both(0.066, 0.05)),
        short_options: Some(ShortOptionRules {
            call_spot: both(0.15, 0.09),
            call_floor: 0.13,
            put_spot: both(0.15, 0.09),
            put_strike: both(0.13, 0.09),
            uncovered_call: both(1.2, 1.1),
        }),
    };
    let collateral =
        |asset: &str, haircut: MarginRate, borrow_haircut: Option<MarginRate>| CollateralRule {
            asset: asset.into(),
            haircut,
            borrow_haircut,
        };
    let contingency = AccountMarginRules {
        confidence_threshold: 0.55,
        confidence_scale: 1.0,
        peg_threshold: 0.99,
        peg_factor: 2.0,
    };
    let prime = StandardMarginRules {
        markets: vec![market("BTC"), market("ETH")],
        collateral: vec![
            collateral("cbBTC", both(0.3025, 0.25), None),
            collateral("ETH", both(0.25, 0.2), Some(both(0.30, 0.24))),
            collateral("wstETH", both(0.28, 0.2), None),
            collateral("USDT", both(0.04058, 0.02), None),
        ],
        contingency,
    };
    let other = StandardMarginRules {
        markets: vec![StandardMarketRules {
            underlying: "LINK".into(),
            perpetual_rate: Some(both(0.1, 0.067)),
            short_options: None,
        }],
        collateral: vec![collateral("SOL", both(0.3955, 0.35), None)],
        contingency,
    };
    let manager = |id: &str, rules| MarginManager {
        id: id.into(),
        rules,
    };
    vec![
        RiskUniverse {
            name: "PRIME".into(),
            settlement: "USDC".into(),
            managers: vec![manager("1", Some(prime)), manager("5", None)],
        },
        RiskUniverse {
            name: "ALT".into(),
            settlement: "USDC".into(),
            managers: vec![manager("3", Some(other))],
        },
    ]
}

struct Quote {
    forward: f64,
    vol: f64,
    discount: f64,
}

fn option(
    (underlying, kind, strike, expiry): (&str, OptionKind, f64, Timestamp),
    quantity: f64,
    quote: &Quote,
) -> MarginOption {
    MarginOption {
        label: format!("{underlying} {strike} {kind:?}"),
        contract: ListedOption::new(ListedOptionTerms {
            underlying: underlying.into(),
            quote: "USDC".into(),
            strike,
            expiry,
            kind,
            multiplier: 1.0,
        })
        .unwrap(),
        quantity,
        forward: quote.forward,
        vol: quote.vol,
        discount: quote.discount,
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

fn balance(asset: &str, quantity: f64, price: f64) -> CollateralBalance {
    CollateralBalance {
        asset: asset.into(),
        quantity,
        price,
        confidence: 1.0,
    }
}

fn market(
    underlying: &str,
    spot: f64,
    options: Vec<MarginOption>,
    perpetuals: Vec<MarginPerpetual>,
) -> StandardMarket {
    StandardMarket {
        underlying: underlying.into(),
        spot,
        spot_confidence: 1.0,
        perpetual_confidence: 1.0,
        options,
        perpetuals,
        orders: vec![],
    }
}

fn account(cash: f64, markets: Vec<StandardMarket>) -> StandardMarginAccount {
    StandardMarginAccount {
        manager: "1".into(),
        cash,
        cash_price: 1.0,
        collateral: vec![],
        markets,
    }
}

fn margin(account: &StandardMarginAccount) -> StandardMargin {
    standard_margin(account, &universes(), now()).unwrap()
}

fn item(margin: &StandardMargin, item: &str) -> (f64, f64) {
    let rows = margin.contributions.iter().filter(|c| c.item == item);
    rows.fold((0.0, 0.0), |sum, c| {
        (sum.0 + c.initial, sum.1 + c.maintenance)
    })
}

/// An option worth `forward` less strike, or the reverse, for the examples that
/// state a mark and no volatility.
fn intrinsic(forward: f64) -> Quote {
    Quote {
        forward,
        vol: 0.0,
        discount: 1.0,
    }
}

#[test]
fn the_published_short_options_are_reproduced() {
    // Three 1,800 calls sold at a mark of 120, with spot at 1,900.
    let call = ("ETH", OptionKind::Call, 1_800.0, january());
    let calls = option(call, -3.0, &intrinsic(1_920.0));
    let report = margin(&account(
        2_000.0,
        vec![market("ETH", 1_900.0, vec![calls], vec![])],
    ));
    close(report.initial_margin, 785.0, 1e-9);
    close(report.maintenance_margin, 1_127.0, 1e-9);

    // Two 2,400 puts sold at a mark of 430, with spot at 2,000.
    let put = ("ETH", OptionKind::Put, 2_400.0, january());
    let puts = option(put, -2.0, &intrinsic(1_970.0));
    let report = margin(&account(
        2_500.0,
        vec![market("ETH", 2_000.0, vec![puts], vec![])],
    ));
    close(report.initial_margin, 1_016.0, 1e-9);
    close(report.maintenance_margin, 1_280.0, 1e-9);
}

/// The published account of several assets: a call spread, a coin held, another
/// borrowed and a perpetual.
fn several_assets() -> StandardMarginAccount {
    let expiry = now() + SignedDuration::from_hours(24 * 14);
    let quote = Quote {
        forward: 2_105.0,
        vol: 0.925,
        discount: 1.0,
    };
    let spread = vec![
        option(("ETH", OptionKind::Call, 1_700.0, expiry), -8.0, &quote),
        option(("ETH", OptionKind::Call, 1_900.0, expiry), 8.0, &quote),
    ];
    let mut account = account(
        25_000.0,
        vec![
            market("ETH", 2_100.0, spread, vec![]),
            market(
                "BTC",
                100_000.0,
                vec![],
                vec![perpetual("BTC", 0.3, 100_000.0)],
            ),
        ],
    );
    account.collateral = vec![
        balance("cbBTC", 0.5, 100_000.0),
        balance("ETH", -5.0, 2_100.0),
    ];
    account
}

#[test]
fn the_published_account_of_several_assets_is_reproduced() {
    let report = margin(&several_assets());
    assert_eq!((&*report.universe, &*report.settlement), ("PRIME", "USDC"));
    close(report.initial_margin, 42_645.0, 1e-9);
    close(report.maintenance_margin, 46_380.0, 1e-9);
    close(item(&report, "collateral").0, 34_875.0 - 13_650.0, 1e-9);
    close(item(&report, "collateral").1, 37_500.0 - 13_020.0, 1e-9);
    close(item(&report, "perpetual").0, -1_980.0, 1e-9);
    close(item(&report, "perpetual").1, -1_500.0, 1e-9);
    // The spread can lose 1,600 and no more, whatever its legs are charged.
    let options = ["short_option_value", "short_option", "expiry_offset"];
    close(
        options.iter().map(|i| item(&report, i).0).sum(),
        -1_600.0,
        1e-9,
    );
    close(
        options.iter().map(|i| item(&report, i).1).sum(),
        -1_600.0,
        1e-9,
    );
}

#[test]
fn feed_and_peg_charges_are_separate_and_initial_only() {
    let before = margin(&several_assets());
    assert_eq!(item(&before, "low_confidence"), (0.0, 0.0));
    let mut doubtful = several_assets();
    doubtful.markets[1].perpetual_confidence = 0.5;
    doubtful.cash_price = 0.7;
    let report = margin(&doubtful);
    close(report.initial_margin, 501.0, 1e-9);
    close(report.maintenance_margin, 46_380.0, 1e-9);
    assert_eq!(item(&report, "low_confidence").1, 0.0);
    close(item(&report, "low_confidence").0, -15_000.0, 1e-9);
    close(item(&report, "depeg").0, -9_744.0 - 17_400.0, 1e-9);
    // A row for each market says where the charge comes from.
    let charged: Vec<_> = report
        .contributions
        .iter()
        .filter(|c| c.item == "low_confidence")
        .map(|c| (c.underlying.as_deref(), &*c.position))
        .collect();
    assert_eq!(charged, [(Some("BTC"), "BTC")]);
}

#[test]
fn each_feed_is_charged_for_what_reads_it() {
    let base = margin(&several_assets()).initial_margin;
    let charge = |change: fn(&mut StandardMarginAccount)| {
        let mut account = several_assets();
        change(&mut account);
        margin(&account).initial_margin - base
    };
    // At the threshold there is a charge, and just above it none.
    close(
        charge(|a| a.markets[1].perpetual_confidence = 0.55),
        -0.45 * 30_000.0,
        1e-9,
    );
    close(
        charge(|a| a.markets[1].perpetual_confidence = 0.551),
        0.0,
        1e-9,
    );
    close(
        charge(|a| a.markets[1].spot_confidence = 0.4),
        -0.6 * 30_000.0,
        1e-9,
    );
    // The options sold are charged, and those bought are not. A perpetual feed
    // is not read for either.
    close(
        charge(|a| a.markets[0].options[0].confidence = 0.2),
        -0.8 * 16_800.0,
        1e-9,
    );
    close(
        charge(|a| a.markets[0].options[1].confidence = 0.2),
        0.0,
        1e-9,
    );
    close(
        charge(|a| a.markets[0].perpetual_confidence = 0.2),
        0.0,
        1e-9,
    );
    // Collateral is charged on its whole value, borrowed or held.
    close(
        charge(|a| a.collateral[0].confidence = 0.5),
        -25_000.0,
        1e-9,
    );
    close(charge(|a| a.collateral[1].confidence = 0.5), -5_250.0, 1e-9);
}

/// An option of the made-up account. With no volatility its mark is its forward
/// less its strike, or the reverse, times the discount factor.
fn made_up_option(underlying: &str, kind: OptionKind, strike: f64, quantity: f64) -> MarginOption {
    let february = "2027-02-26T08:00:00Z".parse().unwrap();
    let (expiry, forward) = match (underlying, strike > 55_000.0) {
        ("ETH", _) => (january(), 1_610.0),
        (_, false) => (january(), 51_000.0),
        (_, true) => (february, 51_500.0),
    };
    let quote = Quote {
        forward,
        vol: 0.0,
        discount: 0.99,
    };
    option((underlying, kind, strike, expiry), quantity, &quote)
}

fn option_order(option: MarginOption, price: f64) -> OpenOrder {
    OpenOrder {
        position: OrderedPosition::Option(option),
        price,
    }
}

fn perpetual_order(quantity: f64, price: f64) -> OpenOrder {
    OpenOrder {
        position: OrderedPosition::Perpetual(perpetual("BTC", quantity, 50_100.0)),
        price,
    }
}

/// A made-up account of mixed collateral, perpetuals and options, with four
/// open orders.
fn mixed_account() -> StandardMarginAccount {
    use OptionKind::{Call, Put};
    let mut bitcoin = market(
        "BTC",
        50_000.0,
        vec![
            made_up_option("BTC", Call, 50_000.0, -2.0),
            made_up_option("BTC", Call, 55_000.0, 2.0),
            made_up_option("BTC", Put, 45_000.0, -1.0),
            made_up_option("BTC", Call, 60_000.0, -0.5),
        ],
        vec![perpetual("BTC", 0.4, 50_100.0)],
    );
    bitcoin.orders = vec![
        perpetual_order(0.3, 49_800.0),
        perpetual_order(-1.0, 50_400.0),
        option_order(made_up_option("BTC", Call, 52_000.0, -1.0), 500.0),
        option_order(made_up_option("BTC", Call, 50_000.0, 1.0), 1_200.0),
    ];
    let ether = market(
        "ETH",
        1_600.0,
        vec![made_up_option("ETH", Put, 1_400.0, -10.0)],
        vec![perpetual("ETH", -5.0, 1_601.0)],
    );
    let mut account = account(30_000.0, vec![bitcoin, ether]);
    account.collateral = vec![
        balance("cbBTC", 0.5, 50_000.0),
        balance("wstETH", 4.0, 2_000.0),
        balance("USDT", 3_000.0, 1.0),
        balance("ETH", -2.0, 1_600.0),
    ];
    account
}

/// The same account once the orders whose bit is set in `fills` have filled.
fn filled(account: &StandardMarginAccount, fills: usize) -> StandardMarginAccount {
    let mut account = account.clone();
    for market in &mut account.markets {
        for (i, order) in std::mem::take(&mut market.orders).into_iter().enumerate() {
            if fills >> i & 1 == 0 {
                continue;
            }
            match order.position {
                OrderedPosition::Option(o) => {
                    account.cash -= o.quantity * order.price;
                    market.options.push(o);
                }
                OrderedPosition::Perpetual(mut p) => {
                    p.unsettled = p.quantity * (p.price - order.price);
                    market.perpetuals.push(p);
                }
            }
        }
    }
    account
}

/// Initial and maintenance margin of the made-up account with some of its orders
/// filled, worked by hand from the published formulas. Bit `i` is order `i`.
fn by_hand(fills: usize) -> (f64, f64) {
    let filled = |order: usize| f64::from(u8::from(fills >> order & 1 == 1));
    // Bitcoin's perpetual at 50,000 of spot, and ether's five at 1,600.
    let size = (0.4 + 0.3 * filled(0) - filled(1)).abs();
    let perpetuals = (size * 3_300.0 + 528.0, size * 2_500.0 + 400.0);
    // A fill below or above the mark of 50,100 is a gain at once. Options are
    // paid for in cash.
    let cash = 30_000.0 + 0.3 * 300.0 * filled(0) + 300.0 * filled(1) + 500.0 * filled(2)
        - 1_200.0 * filled(3);
    // cbBTC, wstETH and USDT held, and ETH borrowed.
    let collateral = (
        17_437.5 + 5_760.0 + 2_878.26 - 4_160.0,
        18_750.0 + 6_400.0 + 2_940.0 - 3_968.0,
    );
    // One short option each: the charge, and the mark where it is not zero.
    let call_50 = (7_500.0 + 990.0, 4_500.0 + 990.0);
    let call_52 = (6_500.0, 4_500.0); // 7,500 less 2,000 is below the floor.
    let call_60 = (6_500.0, 4_500.0);
    let put_45 = (5_850.0, 4_050.0); // The strike sets both.
    let ether_put = (182.0, 126.0);
    let sold = 2.0 - filled(3);
    let options = |read: fn((f64, f64)) -> f64| {
        sold * read(call_50)
            + filled(2) * read(call_52)
            + 0.5 * read(call_60)
            + read(put_45)
            + 10.0 * read(ether_put)
    };
    (
        cash + collateral.0 - perpetuals.0 - options(|o| o.0),
        cash + collateral.1 - perpetuals.1 - options(|o| o.1),
    )
}

#[test]
fn a_mixed_account_is_margined_with_every_combination_of_fills() {
    close(by_hand(0).0, 22_167.76, 1e-9);
    close(by_hand(0).1, 34_182.0, 1e-9);
    for fills in 0..16 {
        let report = margin(&filled(&mixed_account(), fills));
        close(report.initial_margin, by_hand(fills).0, 1e-9);
        close(report.maintenance_margin, by_hand(fills).1, 1e-9);
    }
}

#[test]
fn the_order_reserve_is_the_worst_combination() {
    let report = margin(&mixed_account());
    // The positions are margined as if there were no orders.
    close(report.initial_margin, by_hand(0).0, 1e-9);
    close(report.maintenance_margin, by_hand(0).1, 1e-9);
    let worst = (0..16).map(|f| by_hand(f).0).fold(f64::INFINITY, f64::min);
    close(report.available_funds(), worst, 1e-9);
    // The bid for perpetuals takes 990 less 90, and the call sold 6,500 less 500.
    close(report.open_orders_margin, -6_900.0, 1e-9);
    let fills: Vec<_> = report.orders.iter().map(|o| o.fills).collect();
    assert_eq!(fills, [true, false, true, false]);
}

/// Calls sold at 50,000 against calls bought at 52,000, and what else is given.
fn call_spread(sold: f64, bought: f64, vol: f64, others: &[(f64, f64)]) -> StandardMarket {
    let legs = [(50_000.0, -sold), (52_000.0, bought)];
    let legs = legs.iter().chain(others);
    let legs = legs.map(|&(strike, quantity)| january_call(strike, quantity, vol));
    market("BTC", 50_000.0, legs.collect(), vec![])
}

fn january_call(strike: f64, quantity: f64, vol: f64) -> MarginOption {
    let quote = Quote {
        forward: 50_200.0,
        vol,
        discount: 1.0,
    };
    let call = ("BTC", OptionKind::Call, strike, january());
    option(call, quantity, &quote)
}

#[test]
fn an_expiry_is_margined_on_its_payoff_where_that_is_lower() {
    let spread = margin(&account(0.0, vec![call_spread(1.0, 1.0, 0.6, &[])]));
    close(spread.initial_margin, -2_000.0, 1e-9);
    close(spread.maintenance_margin, -2_000.0, 1e-9);
    // Ten sold and nine bought lose 20,000 at 52,000, and the one uncovered is
    // charged 1.2 or 1.1 of the forward.
    let uncovered = margin(&account(0.0, vec![call_spread(10.0, 9.0, 0.6, &[])]));
    close(uncovered.initial_margin, -20_000.0 - 60_240.0, 1e-9);
    close(uncovered.maintenance_margin, -20_000.0 - 55_220.0, 1e-9);
    // At a mark of 200, ten charges of 4,700 are lower for maintenance.
    let cheap = margin(&account(0.0, vec![call_spread(10.0, 9.0, 0.0, &[])]));
    close(cheap.initial_margin, -10.0 * 7_700.0, 1e-9);
    close(cheap.maintenance_margin, -10.0 * 4_700.0, 1e-9);
}

/// The payoff of more calls sold than bought falls with every higher price, so
/// a strike that is not held must not be read.
#[test]
fn an_option_of_no_size_does_not_change_the_margin() {
    let bare = margin(&account(0.0, vec![call_spread(10.0, 9.0, 0.6, &[])]));
    let mut bid = call_spread(10.0, 9.0, 0.6, &[]);
    bid.orders = vec![option_order(january_call(60_000.0, 1.0, 0.6), 1_000.0)];
    let mut accounts = vec![bid];
    // The last three do not sum to exactly zero in binary.
    for netted in [&[1.0, -1.0][..], &[0.1, 0.2, -0.3]] {
        let lines: Vec<_> = netted.iter().map(|&q| (60_000.0, q)).collect();
        accounts.push(call_spread(10.0, 9.0, 0.6, &lines));
    }
    for market in accounts {
        let report = margin(&account(0.0, vec![market]));
        close(report.initial_margin, bare.initial_margin, 1e-9);
        close(report.maintenance_margin, bare.maintenance_margin, 1e-9);
        // The bid covers the call, so it is worst for it not to fill.
        close(report.available_funds(), bare.available_funds(), 1e-9);
    }
}

#[test]
fn contributions_sum_to_both_figures() {
    let report = margin(&mixed_account());
    let total = |read: fn(&helixrs::StandardContribution) -> f64| -> f64 {
        report.contributions.iter().map(read).sum()
    };
    close(total(|c| c.initial), report.initial_margin, 1e-9);
    close(total(|c| c.maintenance), report.maintenance_margin, 1e-9);
    assert_eq!(report.records().len(), report.contributions.len());
    // 0.4 of BTC perpetual and 5.5 of BTC options, and 15 of ETH.
    let notional = 50_000.0 * 5.9 + 1_600.0 * 15.0;
    close(report.gross_notional, notional, 1e-6);
    let leverage = report.leverage().unwrap();
    close(leverage, notional / report.mark_to_market, 1e-12);
    // Worth nothing or less, an account has no leverage to speak of.
    let mut owing = mixed_account();
    owing.cash = -200_000.0;
    assert_eq!(margin(&owing).leverage(), None);
}

/// The reserve against every combination margined from scratch.
fn check_against_brute_force(account: &StandardMarginAccount) {
    let report = margin(account);
    let without = margin(&filled(account, 0));
    close(report.initial_margin, without.initial_margin, 1e-6);
    close(report.maintenance_margin, without.maintenance_margin, 1e-6);
    let worst = (0..1 << report.orders.len())
        .map(|fills| margin(&filled(account, fills)).initial_margin)
        .fold(f64::INFINITY, f64::min);
    close(report.available_funds(), worst, 1e-6);
    let fills = report.orders.iter().enumerate();
    let fills = fills.map(|(i, o)| usize::from(o.fills) << i).sum();
    close(margin(&filled(account, fills)).initial_margin, worst, 1e-6);
}

/// Several expiries, both sides, and charges that depend on size switched on.
#[test]
fn the_reserve_matches_brute_force() {
    for (perpetual_held, cash_price, confidence) in [
        (0.4, 1.0, 1.0),
        (-0.4, 0.9, 0.5),
        (0.0, 0.95, 1.0),
        (2.0, 1.0, 0.3),
    ] {
        let mut account = mixed_account();
        account.cash_price = cash_price;
        let bitcoin = &mut account.markets[0];
        bitcoin.perpetuals[0].quantity = perpetual_held;
        bitcoin.spot_confidence = confidence;
        for (strike, quantity, price) in [
            (60_000.0, 1.0, 1_500.0),
            (60_000.0, -1.0, 900.0),
            (55_000.0, -3.0, 1_200.0),
        ] {
            let order = made_up_option("BTC", OptionKind::Call, strike, quantity);
            bitcoin.orders.push(option_order(order, price));
        }
        check_against_brute_force(&account);
    }
}

/// More calls sold than bought, with orders at and above the highest strike
/// held.
#[test]
fn the_reserve_of_uncovered_calls_matches_brute_force() {
    for (cash_price, confidence) in [(1.0, 1.0), (0.9, 0.5)] {
        let mut market = call_spread(10.0, 9.0, 0.6, &[]);
        market.spot_confidence = confidence;
        for (strike, quantity, price) in [
            (60_000.0, 1.0, 1_000.0),
            (65_000.0, -2.0, 400.0),
            (70_000.0, 3.0, 300.0),
            (52_000.0, -1.0, 2_500.0),
            (50_000.0, 2.0, 3_600.0),
        ] {
            let order = january_call(strike, quantity, 0.6);
            market.orders.push(option_order(order, price));
        }
        let mut account = account(100_000.0, vec![market]);
        account.cash_price = cash_price;
        check_against_brute_force(&account);
    }
}

#[test]
fn capacity_is_where_available_funds_run_out() {
    for held in [0.4, -0.4, -3.0] {
        let mut account = mixed_account();
        account.cash = 60_000.0;
        account.markets[0].perpetuals[0].quantity = held;
        let report = margin(&account);
        for (market, capacity) in report.capacities.iter().enumerate() {
            assert!(capacity.buy > 0.0 && capacity.sell > 0.0);
            for size in [capacity.buy, -capacity.sell] {
                let left = |size: f64| {
                    let mut traded = account.clone();
                    traded.markets[market].perpetuals[0].quantity += size;
                    margin(&traded).available_funds()
                };
                close(left(size), 0.0, 1e-6);
                assert!(left(size * 1.01) < 0.0 && left(size * 0.99) > 0.0);
            }
        }
    }
    // With nothing left there is no room, but closing may still be possible.
    let mut short = account(
        100.0,
        vec![market(
            "BTC",
            50_000.0,
            vec![],
            vec![perpetual("BTC", 1.0, 50_000.0)],
        )],
    );
    let report = margin(&short);
    close(report.available_funds(), 100.0 - 3_300.0, 1e-9);
    assert_eq!(report.capacities[0].buy, 0.0);
    close(report.capacities[0].sell, 1.0 + 100.0 / 3_300.0, 1e-12);
    short.cash = -100.0;
    let report = margin(&short);
    assert_eq!(
        (report.capacities[0].buy, report.capacities[0].sell),
        (0.0, 0.0)
    );
}

#[test]
fn the_manager_settles_what_counts() {
    let universes = universes();
    let (universe, manager) = resolve_margin_manager(&universes, "3").unwrap();
    assert_eq!((&*universe.name, &*manager.id), ("ALT", "3"));

    // An asset only another universe lists earns nothing, and says so.
    let mut held = account(1_000.0, vec![]);
    held.collateral = vec![balance("SOL", 10.0, 100.0)];
    let report = margin(&held);
    close(report.initial_margin, 1_000.0, 0.0);
    close(report.mark_to_market, 2_000.0, 0.0);
    assert_eq!(report.contributions[1].item, "ineligible_collateral");
    held.manager = "3".into();
    close(margin(&held).initial_margin, 1_604.5, 1e-9);

    let refused = |change: fn(&mut StandardMarginAccount)| {
        let mut account = mixed_account();
        change(&mut account);
        standard_margin(&account, &universes, now()).unwrap_err()
    };
    let not_listed = |name: &str, manager: &str| PortfolioMarginError::NotListed {
        name: name.into(),
        manager: manager.into(),
    };
    assert_eq!(
        refused(|a| a.manager = "5".into()),
        PortfolioMarginError::NotStandard {
            manager: "5".into()
        }
    );
    assert_eq!(
        refused(|a| a.manager = "9".into()),
        PortfolioMarginError::UnknownManager {
            manager: "9".into()
        }
    );
    assert_eq!(
        refused(|a| a.collateral[1].quantity = -1.0),
        not_listed("wstETH to borrow", "1")
    );
    assert_eq!(
        refused(|a| {
            a.manager = "3".into();
            a.collateral.clear();
        }),
        not_listed("BTC", "3")
    );
    // LINK has a perpetual there and no options.
    let quote = intrinsic(10.0);
    let link = option(("LINK", OptionKind::Call, 10.0, january()), 1.0, &quote);
    let mut linked = account(100.0, vec![market("LINK", 10.0, vec![link], vec![])]);
    linked.manager = "3".into();
    assert_eq!(
        standard_margin(&linked, &universes, now()).unwrap_err(),
        not_listed("LINK 10 Call", "3")
    );
    // One id in two universes settles nothing.
    let twice = [universes.clone(), universes.clone()].concat();
    assert!(resolve_margin_manager(&twice, "1").is_err());
}

#[test]
fn lines_that_disagree_or_make_no_sense_are_refused() {
    let refused = |change: fn(&mut StandardMarket)| {
        let mut account = mixed_account();
        change(&mut account.markets[0]);
        standard_margin(&account, &universes(), now())
            .unwrap_err()
            .to_string()
    };
    assert!(refused(|m| m.options[1].forward += 1.0).contains("another forward"));
    assert!(
        refused(|m| {
            let mut line = m.options[0].clone();
            line.vol += 0.01;
            m.options.push(line);
        })
        .contains("another volatility")
    );
    assert!(refused(|m| m.spot = 0.0).contains("spot is not valid"));
    assert!(refused(|m| m.underlying = "ETH".into()).contains("given twice"));
    assert!(refused(|m| m.orders[0].price = f64::NAN).contains("order price"));
    assert!(
        refused(|m| {
            let order = m.orders[2].clone();
            m.orders.extend(std::iter::repeat_n(order, 15));
        })
        .contains("more than 16 open orders")
    );
    let late = standard_margin(
        &mixed_account(),
        &universes(),
        january() + SignedDuration::from_secs(1),
    );
    assert!(matches!(late, Err(PortfolioMarginError::Expired { .. })));
}

#[test]
fn lines_of_one_contract_net_and_a_negative_rate_is_none() {
    let split = |quantities: &[f64], discount: f64| {
        let legs = quantities.iter().map(|&q| {
            let mut o = made_up_option("BTC", OptionKind::Put, 55_000.0, q);
            o.discount = discount;
            o
        });
        let legs = legs.collect();
        margin(&account(0.0, vec![market("BTC", 50_000.0, legs, vec![])])).initial_margin
    };
    close(split(&[-3.0, 2.0], 0.99), split(&[-1.0], 0.99), 1e-9);
    close(split(&[-3.0, 3.0], 0.99), 0.0, 1e-9);
    close(split(&[-1.0], 1.02), split(&[-1.0], 1.0), 0.0);
}
