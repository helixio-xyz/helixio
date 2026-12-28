//! Standard margin. The independent references are a venue's published worked
//! examples and what its own margin endpoint answered for a made-up account.
//! Other expected figures are worked by hand or by brute force.
//!
//! Source: Derive, "Standard Margin", <https://docs.derive.xyz/standard-margin>,
//! and the public endpoints `get_risk_universes`, `get_instrument`,
//! `get_currency`, `get_ticker` and `get_margin` of <https://api.derive.xyz/v3>,
//! all read 2026-12-28.

use helixrs::{
    AccountMarginRules, CollateralBalance, CollateralRule, LinearPerpetual, LinearPerpetualTerms,
    ListedOption, ListedOptionTerms, MarginManager, MarginOption, MarginPerpetual, MarginRate,
    OpenOrder, OptionKind, OrderedPosition, PortfolioMarginError, RiskUniverse, ShortOptionRules,
    StandardMargin, StandardMarginAccount, StandardMarginRules, StandardMarket,
    StandardMarketRules, resolve_margin_manager, standard_margin,
};
use jiff::{SignedDuration, Timestamp};

/// When the snapshot was taken.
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
/// `least` is the floor on a call and the charge on a put's strike: the venue
/// publishes 0.13, and its endpoint answers with 0.12.
fn universes(least: f64) -> Vec<RiskUniverse> {
    let market = |underlying: &str| StandardMarketRules {
        underlying: underlying.into(),
        perpetual_rate: Some(both(0.066, 0.05)),
        short_options: Some(ShortOptionRules {
            call_spot: both(0.15, 0.09),
            call_floor: least,
            put_spot: both(0.15, 0.09),
            put_strike: both(least, 0.09),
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
    // The worked example borrows ETH at 1.30 and 1.24. The endpoint charges
    // 1.40 and 1.35, which the published tables do not have.
    let borrowed = if least == 0.13 {
        both(0.30, 0.24)
    } else {
        both(0.40, 0.35)
    };
    let prime = StandardMarginRules {
        markets: vec![market("BTC"), market("ETH")],
        collateral: vec![
            collateral("cbBTC", both(0.3025, 0.25), Some(both(0.3025, 0.25))),
            collateral("ETH", both(0.25, 0.2), Some(borrowed)),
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

fn published(account: &StandardMarginAccount) -> StandardMargin {
    standard_margin(account, &universes(0.13), now()).unwrap()
}

fn live(account: &StandardMarginAccount) -> StandardMargin {
    standard_margin(account, &universes(0.12), now()).unwrap()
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
    let report = published(&account(
        2_000.0,
        vec![market("ETH", 1_900.0, vec![calls], vec![])],
    ));
    close(report.initial_margin, 785.0, 1e-9);
    close(report.maintenance_margin, 1_127.0, 1e-9);

    // Two 2,400 puts sold at a mark of 430, with spot at 2,000.
    let put = ("ETH", OptionKind::Put, 2_400.0, january());
    let puts = option(put, -2.0, &intrinsic(1_970.0));
    let report = published(&account(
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
    let report = published(&several_assets());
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
    let before = published(&several_assets());
    assert_eq!(item(&before, "low_confidence"), (0.0, 0.0));
    let mut doubtful = several_assets();
    doubtful.markets[1].perpetual_confidence = 0.5;
    doubtful.cash_price = 0.7;
    let report = published(&doubtful);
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
    let base = published(&several_assets()).initial_margin;
    let charge = |change: fn(&mut StandardMarginAccount)| {
        let mut account = several_assets();
        change(&mut account);
        published(&account).initial_margin - base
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

const PERPETUAL_MARK: f64 = 48_575.8;

/// The snapshot's quote for each option it uses.
fn snapshot_option(underlying: &str, kind: OptionKind, strike: f64, quantity: f64) -> MarginOption {
    let january_quote = |vol| Quote {
        forward: 48_737.293_6,
        vol,
        discount: 0.996_616_05,
    };
    let (expiry, quote) = match format!("{underlying} {strike}").as_str() {
        "ETH 1400" => (
            january(),
            Quote {
                forward: 1_546.513_8,
                vol: 0.6825,
                discount: 0.996_542_26,
            },
        ),
        "BTC 60000" => (
            "2027-02-26T08:00:00Z".parse().unwrap(),
            Quote {
                forward: 48_840.255_6,
                vol: 0.5591,
                discount: 0.993_481_09,
            },
        ),
        "BTC 45000" => (january(), january_quote(0.628_05)),
        "BTC 50000" => (january(), january_quote(0.584_37)),
        "BTC 52000" => (january(), january_quote(0.574_59)),
        "BTC 55000" => (january(), january_quote(0.567_56)),
        _ => unreachable!(),
    };
    option((underlying, kind, strike, expiry), quantity, &quote)
}

/// A made-up account and its open orders, on the snapshot's prices.
fn snapshot() -> StandardMarginAccount {
    use OptionKind::{Call, Put};
    let mut bitcoin = market(
        "BTC",
        48_573.318_424,
        vec![
            snapshot_option("BTC", Call, 50_000.0, -2.0),
            snapshot_option("BTC", Call, 55_000.0, 2.0),
            snapshot_option("BTC", Put, 45_000.0, -1.0),
            snapshot_option("BTC", Call, 60_000.0, -0.5),
        ],
        vec![perpetual("BTC", 0.4, PERPETUAL_MARK)],
    );
    let perpetual_order = |quantity, price| OpenOrder {
        position: OrderedPosition::Perpetual(perpetual("BTC", quantity, PERPETUAL_MARK)),
        price,
    };
    let option_order = |strike, quantity, price| OpenOrder {
        position: OrderedPosition::Option(snapshot_option("BTC", Call, strike, quantity)),
        price,
    };
    bitcoin.orders = vec![
        perpetual_order(0.3, 48_400.0),
        perpetual_order(-1.0, 48_900.0),
        option_order(52_000.0, -1.0, 1_950.0),
        option_order(50_000.0, 1.0, 2_600.0),
    ];
    let ether = market(
        "ETH",
        1_543.286_912,
        vec![snapshot_option("ETH", Put, 1_400.0, -10.0)],
        vec![perpetual("ETH", -5.0, 1_542.84)],
    );
    let mut account = account(30_000.0, vec![bitcoin, ether]);
    account.cash_price = 0.999_807;
    account.collateral = vec![
        balance("cbBTC", 0.5, 48_582.692_956),
        balance("wstETH", 4.0, 1_932.707_616),
        balance("USDT", 3_000.0, 0.999_172_246),
        balance("ETH", -2.0, 1_543.584_763),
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

/// Initial and maintenance margin the venue answered for the snapshot with each
/// combination of its orders filled. Bit `i` of the place is order `i`.
const ANSWERED: [(f64, f64); 16] = [
    (18_927.701_7, 26_945.860_9),
    (18_018.690_0, 26_270.001_1),
    (18_610.733_9, 26_784.327_7),
    (19_625.225_6, 27_565.667_5),
    (13_048.010_9, 22_523.369_7),
    (12_138.999_2, 21_847.509_9),
    (12_731.043_1, 22_361.836_5),
    (13_745.534_8, 23_143.176_3),
    (24_966.158_3, 31_496.600_1),
    (24_057.146_5, 30_820.740_3),
    (24_649.190_4, 31_335.066_9),
    (25_663.682_2, 32_116.406_7),
    (19_086.467_5, 27_074.108_9),
    (18_177.455_8, 26_398.249_1),
    (18_769.499_7, 26_912.575_7),
    (19_783.991_4, 27_693.915_5),
];

/// The spot and forwards are the endpoint's own, read back from its answers for
/// single positions. Volatilities are the ticker's, rounded and a moment older.
/// One 0.02 points out moves a call by about 1 USDC, so the totals are held to
/// 2.5.
#[test]
fn a_dated_snapshot_is_reproduced_with_every_combination_of_fills() {
    for (fills, (initial, maintenance)) in ANSWERED.into_iter().enumerate() {
        let report = live(&filled(&snapshot(), fills));
        close(report.initial_margin, initial, 2.5);
        close(report.maintenance_margin, maintenance, 2.5);
    }
}

#[test]
fn the_order_reserve_is_the_worst_combination_the_venue_answered() {
    let report = live(&snapshot());
    // The positions are margined as if there were no orders.
    close(report.initial_margin, ANSWERED[0].0, 2.5);
    close(report.maintenance_margin, ANSWERED[0].1, 2.5);
    let worst = ANSWERED.iter().map(|m| m.0).fold(f64::INFINITY, f64::min);
    close(report.open_orders_margin, worst - ANSWERED[0].0, 2.5);
    close(report.available_funds(), worst, 2.5);
    let fills: Vec<_> = report.orders.iter().map(|o| o.fills).collect();
    assert_eq!(fills, [true, false, true, false]);
}

/// What the endpoint answered a minute later for a spread, and for ten calls
/// sold against nine bought, where the one uncovered is charged on its forward.
#[test]
fn an_expiry_is_margined_on_its_payoff_where_that_is_lower() {
    let margin = |sold: f64, bought: f64| {
        let forward = |mut o: MarginOption| {
            o.forward = 48_739.0;
            o
        };
        let legs = vec![
            forward(snapshot_option("BTC", OptionKind::Call, 50_000.0, -sold)),
            forward(snapshot_option("BTC", OptionKind::Call, 52_000.0, bought)),
        ];
        live(&account(0.0, vec![market("BTC", 48_570.0, legs, vec![])]))
    };
    let spread = margin(1.0, 1.0);
    close(spread.initial_margin, -2_000.0, 1e-9);
    close(spread.maintenance_margin, -2_000.0, 1e-9);
    // The forward is quoted to a dollar and moved by four.
    close(margin(10.0, 9.0).initial_margin, -78_482.17, 5.0);
    // Maintenance is lower on the isolated charges.
    let isolated = margin(10.0, 0.0);
    close(
        margin(10.0, 9.0).maintenance_margin,
        isolated.maintenance_margin,
        1e-9,
    );
}

#[test]
fn contributions_sum_to_both_figures() {
    let report = live(&snapshot());
    let total = |read: fn(&helixrs::StandardContribution) -> f64| -> f64 {
        report.contributions.iter().map(read).sum()
    };
    close(total(|c| c.initial), report.initial_margin, 1e-9);
    close(total(|c| c.maintenance), report.maintenance_margin, 1e-9);
    assert_eq!(report.records().len(), report.contributions.len());
    // 0.9 of BTC perpetual and 5.5 of BTC options, and 15 of ETH.
    let notional = 48_573.318_424 * 5.9 + 1_543.286_912 * 15.0;
    close(report.gross_notional, notional, 1e-6);
    let leverage = report.leverage().unwrap();
    close(leverage, notional / report.mark_to_market, 1e-12);
    // Worth nothing or less, an account has no leverage to speak of.
    let mut owing = snapshot();
    owing.cash = -200_000.0;
    assert_eq!(live(&owing).leverage(), None);
}

/// The reserve against every combination margined from scratch, with several
/// expiries, both sides, and charges that depend on size switched on.
#[test]
fn the_reserve_matches_brute_force() {
    for (perpetual_held, cash_price, confidence) in [
        (0.4, 1.0, 1.0),
        (-0.4, 0.9, 0.5),
        (0.0, 0.95, 1.0),
        (2.0, 1.0, 0.3),
    ] {
        let mut account = snapshot();
        account.cash_price = cash_price;
        let bitcoin = &mut account.markets[0];
        bitcoin.perpetuals[0].quantity = perpetual_held;
        bitcoin.spot_confidence = confidence;
        for (strike, quantity, price) in [
            (60_000.0, 1.0, 1_500.0),
            (60_000.0, -1.0, 900.0),
            (55_000.0, -3.0, 1_200.0),
        ] {
            let order = snapshot_option("BTC", OptionKind::Call, strike, quantity);
            bitcoin.orders.push(OpenOrder {
                position: OrderedPosition::Option(order),
                price,
            });
        }
        let report = live(&account);
        let worst = (0..1 << 7)
            .map(|fills| live(&filled(&account, fills)).initial_margin)
            .fold(f64::INFINITY, f64::min);
        close(report.available_funds(), worst, 1e-6);
        let fills = report.orders.iter().enumerate();
        let fills = fills.map(|(i, o)| usize::from(o.fills) << i).sum();
        close(live(&filled(&account, fills)).initial_margin, worst, 1e-6);
    }
}

#[test]
fn capacity_is_where_available_funds_run_out() {
    for held in [0.4, -0.4, -3.0] {
        let mut account = snapshot();
        account.cash = 60_000.0;
        account.markets[0].perpetuals[0].quantity = held;
        let report = live(&account);
        for (market, capacity) in report.capacities.iter().enumerate() {
            assert!(capacity.buy > 0.0 && capacity.sell > 0.0);
            for size in [capacity.buy, -capacity.sell] {
                let left = |size: f64| {
                    let mut traded = account.clone();
                    traded.markets[market].perpetuals[0].quantity += size;
                    live(&traded).available_funds()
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
    let report = live(&short);
    close(report.available_funds(), 100.0 - 3_300.0, 1e-9);
    assert_eq!(report.capacities[0].buy, 0.0);
    close(report.capacities[0].sell, 1.0 + 100.0 / 3_300.0, 1e-12);
    short.cash = -100.0;
    let report = live(&short);
    assert_eq!(
        (report.capacities[0].buy, report.capacities[0].sell),
        (0.0, 0.0)
    );
}

#[test]
fn the_manager_settles_what_counts() {
    let universes = universes(0.12);
    let (universe, manager) = resolve_margin_manager(&universes, "3").unwrap();
    assert_eq!((&*universe.name, &*manager.id), ("ALT", "3"));

    // An asset only another universe lists earns nothing, and says so.
    let mut held = account(1_000.0, vec![]);
    held.collateral = vec![balance("SOL", 10.0, 100.0)];
    let report = live(&held);
    close(report.initial_margin, 1_000.0, 0.0);
    close(report.mark_to_market, 2_000.0, 0.0);
    assert_eq!(report.contributions[1].item, "ineligible_collateral");
    held.manager = "3".into();
    close(live(&held).initial_margin, 1_604.5, 1e-9);

    let refused = |change: fn(&mut StandardMarginAccount)| {
        let mut account = snapshot();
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
        let mut account = snapshot();
        change(&mut account.markets[0]);
        standard_margin(&account, &universes(0.12), now())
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
        &snapshot(),
        &universes(0.12),
        january() + SignedDuration::from_secs(1),
    );
    assert!(matches!(late, Err(PortfolioMarginError::Expired { .. })));
}

#[test]
fn lines_of_one_contract_net_and_a_negative_rate_is_none() {
    let split = |quantities: &[f64], discount: f64| {
        let legs = quantities.iter().map(|&q| {
            let mut o = snapshot_option("BTC", OptionKind::Put, 45_000.0, q);
            o.discount = discount;
            o
        });
        let legs = legs.collect();
        live(&account(0.0, vec![market("BTC", 48_570.0, legs, vec![])])).initial_margin
    };
    close(split(&[-3.0, 2.0], 0.99), split(&[-1.0], 0.99), 1e-9);
    close(split(&[-3.0, 3.0], 0.99), 0.0, 1e-9);
    close(split(&[-1.0], 1.02), split(&[-1.0], 1.0), 0.0);
}
