//! Delta-hedged option packages replayed through expiry. Expected figures come
//! from Black-76 written out here and from books kept by hand in the tests,
//! never from the code under test.

#![allow(clippy::too_many_lines, clippy::needless_range_loop)] // a day is one index into every list

use helixrs::{
    DeltaHedgeError, DeltaHedgeReport, FundingPayment, FundingRate, FundingSource, LedgerEvent,
    LedgerEventKind, LegExecution, LegObservation, LinearPerpetual, LinearPerpetualTerms,
    ListedOption, ListedOptionTerms, MarkPrice, OptionKind, OptionMarket, OptionPackage,
    PackageLeg, PackageObservation, PerpetualHedge, SpotPair, replay_delta_hedge,
};
use jiff::{SignedDuration, Timestamp};

const DAY: SignedDuration = SignedDuration::from_hours(24);
/// Amounts here are below 1e5, so round-off in sums of them is below 1e-10. The
/// series for the normal distribution is good to about 1e-15 a unit.
const TOLERANCE: f64 = 1e-8;

fn at(day: usize) -> Timestamp {
    "2026-03-02T08:00:00Z".parse::<Timestamp>().unwrap() + DAY * i32::try_from(day).unwrap()
}

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() < TOLERANCE, "{what}: {a} is not {b}");
}

fn density(x: f64) -> f64 {
    (-0.5 * x * x).exp() / std::f64::consts::TAU.sqrt()
}

/// The normal distribution, by its series about zero.
fn normal(x: f64) -> f64 {
    let (mut term, mut sum, mut k) = (x, x, 1.0);
    while term.abs() > 1e-18 {
        k += 2.0;
        term *= x * x / k;
        sum += term;
    }
    0.5 + density(x) * sum
}

/// Black-76 per unit, undiscounted, with its textbook Greeks.
struct Black {
    price: f64,
    delta: f64,
    gamma: f64,
    vega: f64,
    volga: f64,
}

fn black(kind: OptionKind, strike: f64, forward: f64, vol: f64, years: f64) -> Black {
    let sign = if kind == OptionKind::Call { 1.0 } else { -1.0 };
    if years == 0.0 {
        return Black {
            price: (sign * (forward - strike)).max(0.0),
            delta: 0.0,
            gamma: 0.0,
            vega: 0.0,
            volga: 0.0,
        };
    }
    let deviation = vol * years.sqrt();
    let d1 = (forward / strike).ln() / deviation + 0.5 * deviation;
    let d2 = d1 - deviation;
    let vega = forward * density(d1) * years.sqrt();
    Black {
        price: sign * (forward * normal(sign * d1) - strike * normal(sign * d2)),
        delta: sign * normal(sign * d1),
        gamma: density(d1) / (forward * deviation),
        vega,
        volga: vega * d1 * d2 / vol,
    }
}

fn option(underlying: &str, kind: OptionKind, strike: f64, day: usize) -> ListedOption {
    ListedOption::new(ListedOptionTerms {
        underlying: underlying.into(),
        quote: "USDC".into(),
        strike,
        expiry: at(day),
        kind,
        multiplier: 1.0,
    })
    .unwrap()
}

fn perpetual(underlying: &str) -> LinearPerpetual {
    LinearPerpetual::new(LinearPerpetualTerms {
        underlying: underlying.into(),
        quote: "USDC".into(),
        settlement: "USDC".into(),
        multiplier: 0.1,
        quantity_increment: Some(0.01),
    })
    .unwrap()
}

fn event(id: String, day: usize, kind: LedgerEventKind) -> LedgerEvent {
    LedgerEvent {
        id,
        time: at(day),
        sequence: 0,
        settlement_price: None,
        kind,
    }
}

fn entry(price: f64, fee: f64) -> LegExecution {
    LegExecution {
        entry_price: price,
        entry_fee: fee,
        ..LegExecution::default()
    }
}

/// One underlying's path, a day apart: perpetual marks, forwards and vols.
struct Path {
    marks: Vec<f64>,
    forwards: Vec<f64>,
    vols: Vec<f64>,
}

const RATE: f64 = 0.05;
const DISCOUNT_RATE: f64 = 0.04;

fn years(days: usize) -> f64 {
    f64::from(u32::try_from(days).unwrap()) / 365.0
}

fn discount(days: usize) -> f64 {
    (-DISCOUNT_RATE * years(days)).exp()
}

/// The option as marked on `day`: the closed form plus a basis that goes to zero
/// at expiry.
fn observed(option: &ListedOption, path: &Path, day: usize, expiry: usize) -> LegObservation {
    let terms = option.terms();
    let left = expiry - day;
    let model = black(
        terms.kind,
        terms.strike,
        path.forwards[day],
        path.vols[day],
        years(left),
    );
    let time = at(day);
    LegObservation {
        mark: MarkPrice {
            time,
            price: discount(left) * model.price + if left == 0 { 0.0 } else { 1.5 },
        },
        market: Some(OptionMarket {
            time,
            forward: path.forwards[day],
            vol: path.vols[day],
            discount: discount(left),
        }),
    }
}

/// Trades that bring the hedge to each target, a day apart from day 0, 0.5 above
/// the mark for a buy and below for a sale, for a fee of 1. Then one close.
fn trades(targets: &[f64], path: &Path) -> Vec<LedgerEvent> {
    let mut held = 0.0;
    let mut events = Vec::new();
    for (day, &target) in targets.iter().enumerate() {
        let quantity: f64 = target - held;
        let kind = LedgerEventKind::Trade {
            quantity,
            price: path.marks[day] + 0.5 * quantity.signum(),
            fee: 1.0,
        };
        events.push(event(format!("t{day}"), day, kind));
        held = target;
    }
    let day = targets.len();
    let exit = LedgerEventKind::Close {
        price: path.marks[day] - 0.5 * held.signum(),
        fee: 1.0,
    };
    events.push(event("exit".into(), day, exit));
    events
}

/// The hedge a book kept by hand gives, in contracts of 0.1.
fn hand_hedge(targets: &[f64], marks: &[f64], funding_rate: f64) -> (f64, f64, f64) {
    let (mut moves, mut funding, mut cost, mut held) = (0.0, 0.0, 0.0, 0.0f64);
    for (day, &target) in targets.iter().enumerate() {
        cost += 0.5 * 0.1 * (target - held).abs() + 1.0;
        held = target;
        moves += 0.1 * held * (marks[day + 1] - marks[day]);
        // An hourly rate on a fixed price of 2000, for 24 hours.
        funding -= 0.1 * held * funding_rate * 24.0 * 2_000.0;
    }
    (moves, funding, cost + 0.5 * 0.1 * held.abs() + 1.0)
}

fn eth() -> Path {
    Path {
        marks: vec![2_000.0, 2_060.0, 1_985.0, 2_110.0, 2_150.0],
        forwards: vec![2_001.0, 2_061.5, 1_985.5, 2_110.2, 2_150.0],
        vols: vec![0.60, 0.63, 0.66, 0.58, 0.55],
    }
}

const FUNDING_RATE: f64 = 0.000_01;

fn funding_rates() -> [FundingRate; 1] {
    [FundingRate {
        time: at(0),
        hourly_rate: FUNDING_RATE,
        price: 2_000.0,
    }]
}

fn source(rates: &[FundingRate]) -> FundingSource<'_> {
    FundingSource::Rates {
        rates,
        max_age: SignedDuration::from_hours(24 * 30),
    }
}

struct Straddle {
    package: OptionPackage,
    executions: Vec<LegExecution>,
    contract: LinearPerpetual,
    events: Vec<LedgerEvent>,
    observations: Vec<PackageObservation>,
    end: Timestamp,
}

/// Ten straddles bought and hedged daily for four days.
const TARGETS: [f64; 4] = [-3.0, -25.0, 6.0, -60.0];

impl Straddle {
    fn new() -> Self {
        let path = eth();
        let (call, put) = (
            option("ETH", OptionKind::Call, 2_000.0, 4),
            option("ETH", OptionKind::Put, 2_000.0, 4),
        );
        let observations = (0..=4)
            .map(|day| PackageObservation {
                time: at(day),
                legs: vec![
                    Some(observed(&call, &path, day, 4)),
                    Some(observed(&put, &path, day, 4)),
                ],
                hedge_marks: vec![Some(MarkPrice {
                    time: at(day),
                    price: path.marks[day],
                })],
                financing_rate: RATE,
            })
            .collect();
        Self {
            package: OptionPackage::straddle(call, put, 10.0).unwrap(),
            executions: vec![entry(55.0, 3.0), entry(54.0, 3.0)],
            contract: perpetual("ETH"),
            events: trades(&TARGETS, &path),
            observations,
            end: at(5),
        }
    }

    fn replay(&self) -> Result<DeltaHedgeReport, DeltaHedgeError> {
        let rates = funding_rates();
        let hedge = PerpetualHedge {
            contract: &self.contract,
            events: &self.events,
            funding: Some(source(&rates)),
            initial_margin_rate: 0.05,
            maintenance_margin_rate: 0.03,
        };
        replay_delta_hedge(
            &self.package,
            &self.executions,
            &[hedge],
            &self.observations,
            self.end,
            SignedDuration::ZERO,
        )
    }

    fn refusal(&self) -> String {
        self.replay().unwrap_err().to_string()
    }
}

#[test]
fn a_hedged_straddle_reconciles_through_expiry() {
    let case = Straddle::new();
    let report = case.replay().unwrap();
    let path = eth();

    // The legs: 10 × (payoff − price paid) − fee. The call ends 150 in the money.
    close(report.legs[0].pnl, 10.0 * (150.0 - 55.0) - 3.0, "call");
    close(report.legs[1].pnl, 10.0 * (0.0 - 54.0) - 3.0, "put");
    close(report.legs[0].entry_cash, -550.0, "call premium");
    close(report.legs[0].exit_cash, 1_500.0, "call settlement");
    // The hedge.
    let (moves, funding, cost) = hand_hedge(&TARGETS, &path.marks, FUNDING_RATE);
    let hedge = report.hedge("ETH").unwrap();
    close(hedge.pnl, moves + funding - cost, "hedge");

    // Interest on a cash book kept by hand. The ledger pays the P&L of a size
    // when it closes, at average cost; funding stays accrued, for no settlement
    // price is given.
    let mut cash = -10.0 * (55.0 + 54.0) - 6.0;
    let (mut held, mut average, mut interest) = (0.0f64, 0.0f64, 0.0);
    for day in 0..=4 {
        let target = TARGETS.get(day).copied().unwrap_or(0.0);
        let change = target - held;
        let price = path.marks[day] + 0.5 * change.signum();
        let closed = if held * change < 0.0 {
            change.abs().min(held.abs()) * held.signum()
        } else {
            0.0
        };
        cash += 0.1 * closed * (price - average) - 1.0;
        if held * target <= 0.0 {
            average = price;
        } else if target.abs() > held.abs() {
            average = (held * average + change * price) / target;
        }
        held = target;
        if day == 4 {
            cash += 1_500.0;
        }
        let earned = cash * RATE / 365.0;
        cash += earned;
        interest += earned;
    }
    close(report.interest, interest, "interest");

    // The package's P&L is its legs', its hedge's and the interest, and since
    // nothing is held at the end it is all cash.
    let total = report.total();
    let legs: f64 = report.legs.iter().map(|leg| leg.pnl).sum();
    close(total, legs + hedge.pnl + interest, "total");
    close(total, cash + funding, "all in cash but for accrued funding");
    close(
        hedge.ledger.balance().pending_funding,
        funding,
        "accrued funding",
    );
    assert!(report.legs.iter().all(|leg| leg.closing_value == 0.0));

    // The causes, from the closed form.
    let mut discounting = 0.0;
    for (day, period) in report.periods.iter().enumerate() {
        let mut expected = [0.0; 5];
        if day < 4 {
            let (start, end) = (years(4 - day), years(3 - day));
            let df = discount(4 - day);
            let forward_move = path.forwards[day + 1] - path.forwards[day];
            // The volatility at expiry is not read.
            let vol_move = if day == 3 {
                0.0
            } else {
                path.vols[day + 1] - path.vols[day]
            };
            for kind in [OptionKind::Call, OptionKind::Put] {
                let greeks = |t| black(kind, 2_000.0, path.forwards[day], path.vols[day], t);
                let open = greeks(start);
                expected[0] += 10.0 * df * open.delta * forward_move;
                expected[1] += 10.0 * df * 0.5 * open.gamma * forward_move.powi(2);
                expected[2] += 10.0 * df * (greeks(end).price - open.price);
                expected[3] +=
                    10.0 * df * (open.vega * vol_move + 0.5 * open.volga * vol_move.powi(2));
                discounting += 10.0 * (discount(3 - day) - df) * open.price;
            }
            let held = 0.1 * TARGETS[day];
            expected[0] += held * (path.marks[day + 1] - path.marks[day]);
            expected[4] -= held * FUNDING_RATE * 24.0 * 2_000.0;
        }
        let a = period.attribution;
        close(a.delta, expected[0], "delta");
        close(a.gamma, expected[1], "gamma");
        close(a.theta, expected[2], "theta");
        close(a.volatility, expected[3], "volatility");
        close(a.funding, expected[4], "funding");
        close(a.total(), period.pnl, "the period's causes");
    }
    let whole = report.attribution();
    close(whole.financing, interest + discounting, "financing");
    // The options cost their price less the first mark, and fees.
    let marks: f64 = case.observations[0]
        .legs
        .iter()
        .map(|leg| leg.unwrap().mark.price)
        .sum();
    close(
        whole.execution,
        10.0 * (marks - 109.0) - 6.0 - cost,
        "execution",
    );
    close(whole.total(), total, "the causes and the total");
    // What is left is there to be seen.
    assert!(whole.residual.abs() > 1.0, "{}", whole.residual);
}

#[test]
fn the_hedge_is_closed_once_however_often_its_events_are_given() {
    let mut case = Straddle::new();
    let once = case.replay().unwrap();
    let closes = |report: &DeltaHedgeReport| {
        let entries = report.hedges[0].ledger.entries().iter();
        entries
            .filter(|e| matches!(e.event.kind, LedgerEventKind::Close { .. }))
            .count()
    };
    assert_eq!(closes(&once), 1);
    assert_eq!(once.hedges[0].closed_at, Some(at(4)));
    assert_eq!(once.hedges[0].ledger.balance().quantity, 0.0);

    // Delivered twice in one replay.
    let mut twice = case.events.clone();
    twice.extend(case.events.clone());
    let events = std::mem::replace(&mut case.events, twice);
    assert_eq!(case.replay().unwrap(), once);
    // Delivered again to the ledger the replay left.
    let ledger = &once.hedges[0].ledger;
    let again = ledger.replay(&events, None, at(6)).unwrap();
    assert_eq!(again.balance(), ledger.balance());
    assert_eq!(again.entries(), ledger.entries());

    // A second close under another name is refused, and so is none.
    case.events = events.clone();
    let kind = LedgerEventKind::Close {
        price: 2_150.0,
        fee: 0.0,
    };
    case.events.push(event("exit again".into(), 4, kind));
    assert!(
        case.refusal()
            .contains("exit again does not reduce the size held")
    );
    case.events = events[..4].to_vec();
    let refusal = case.refusal();
    assert!(
        refusal.contains("-60 is still held after the last expiry"),
        "{refusal}"
    );
}

#[test]
fn each_rebalance_shows_its_margin_and_the_delta_it_leaves() {
    let report = Straddle::new().replay().unwrap();
    let path = eth();
    assert_eq!(report.rebalances.len(), 5);
    let mut held = 0.0f64;
    for (day, row) in report.rebalances.iter().enumerate() {
        let target = TARGETS.get(day).copied().unwrap_or(0.0);
        let notional = |size: f64| size.abs() * 0.1 * path.marks[day];
        assert_eq!((row.quantity_before, row.quantity_after), (held, target));
        close(
            row.initial_margin_before,
            0.05 * notional(held),
            "initial before",
        );
        close(
            row.initial_margin_after,
            0.05 * notional(target),
            "initial after",
        );
        close(
            row.maintenance_margin_before,
            0.03 * notional(held),
            "maintenance before",
        );
        close(
            row.maintenance_margin_after,
            0.03 * notional(target),
            "maintenance after",
        );
        let delta: f64 = if day == 4 {
            0.0 // The options have settled.
        } else {
            [OptionKind::Call, OptionKind::Put]
                .map(|kind| {
                    black(
                        kind,
                        2_000.0,
                        path.forwards[day],
                        path.vols[day],
                        years(4 - day),
                    )
                    .delta
                })
                .iter()
                .sum::<f64>()
                * 10.0
                * discount(4 - day)
        };
        close(row.package_delta, delta, "package delta");
        close(row.net_delta, delta + 0.1 * target, "net delta");
        held = target;
    }
    assert_eq!(report.rebalances[4].initial_margin_after, 0.0);
    let records = report.rebalance_records();
    assert_eq!(records.len(), 5);
}

fn hedge<'a>(contract: &'a LinearPerpetual, events: &'a [LedgerEvent]) -> PerpetualHedge<'a> {
    PerpetualHedge {
        contract,
        events,
        funding: None,
        initial_margin_rate: 0.1,
        maintenance_margin_rate: 0.05,
    }
}

#[test]
fn two_underlyings_replay_with_a_hedge_each() {
    // Dispersion: two ETH straddles bought against one SOL call sold, which
    // expires a day earlier, and only ETH's hedge trades daily.
    let eth_path = eth();
    let sol_path = Path {
        marks: vec![1_000.0, 1_010.0, 990.0, 1_050.0, 1_060.0],
        forwards: vec![1_000.0, 1_010.0, 990.0, 1_050.0, 1_060.0],
        vols: vec![0.8, 0.8, 0.9, 0.85, 0.85],
    };
    let (call, put) = (
        option("ETH", OptionKind::Call, 2_000.0, 4),
        option("ETH", OptionKind::Put, 2_000.0, 4),
    );
    let sol = option("SOL", OptionKind::Call, 1_000.0, 3);
    let package = OptionPackage::new(vec![
        PackageLeg::new(call.clone(), 2.0),
        PackageLeg::new(put.clone(), 2.0),
        PackageLeg::new(sol.clone(), -4.0),
    ])
    .unwrap();
    let mark = |path: &Path, day: usize| {
        Some(MarkPrice {
            time: at(day),
            price: path.marks[day],
        })
    };
    let observations: Vec<_> = (0..=4)
        .map(|day| PackageObservation {
            time: at(day),
            legs: vec![
                Some(observed(&call, &eth_path, day, 4)),
                Some(observed(&put, &eth_path, day, 4)),
                (day <= 3).then(|| observed(&sol, &sol_path, day, 3)),
            ],
            // Given SOL first, to show that order is the caller's.
            hedge_marks: vec![
                mark(&sol_path, day).filter(|_| day <= 3),
                mark(&eth_path, day),
            ],
            financing_rate: 0.0,
        })
        .collect();
    let executions = [entry(55.0, 0.0), entry(54.0, 0.0), entry(30.0, 0.0)];
    let (eth_targets, sol_targets) = ([-1.0, -5.0, 2.0, -12.0], [20.0, 25.0, 15.0]);
    let (eth_contract, sol_contract) = (perpetual("ETH"), perpetual("SOL"));
    let (eth_events, sol_events) = (
        trades(&eth_targets, &eth_path),
        trades(&sol_targets, &sol_path),
    );
    let hedges = [
        hedge(&sol_contract, &sol_events),
        hedge(&eth_contract, &eth_events),
    ];
    let replay = |hedges: &[PerpetualHedge<'_>], observations: &[PackageObservation]| {
        replay_delta_hedge(&package, &executions, hedges, observations, at(5), DAY)
    };
    let report = replay(&hedges, &observations).unwrap();

    let of = |name: &str| -> f64 {
        let periods = report.periods.iter().filter(|p| p.underlying == name);
        periods
            .map(|p| {
                close(p.attribution.total(), p.pnl, "causes");
                p.pnl
            })
            .sum()
    };
    let (moves, _, cost) = hand_hedge(&eth_targets, &eth_path.marks, 0.0);
    let expected_eth = 2.0 * (150.0 - 55.0 - 54.0) + moves - cost;
    let (moves, _, cost) = hand_hedge(&sol_targets, &sol_path.marks, 0.0);
    // Sold at 30 and settled at 50.
    let expected_sol = 4.0 * (30.0 - 50.0) + moves - cost;
    close(of("ETH"), expected_eth, "ETH");
    close(of("SOL"), expected_sol, "SOL");
    close(report.total(), expected_eth + expected_sol, "both");
    assert_eq!(report.hedge("SOL").unwrap().closed_at, Some(at(3)));
    assert_eq!(report.hedge("ETH").unwrap().closed_at, Some(at(4)));
    assert_eq!(report.hedges[0].underlying, "SOL");

    // Without SOL's hedge, ETH's figures do not move and SOL's leg is open.
    let eth_only: Vec<_> = observations
        .iter()
        .map(|seen| PackageObservation {
            hedge_marks: seen.hedge_marks[1..].to_vec(),
            ..seen.clone()
        })
        .collect();
    let open = replay(&hedges[1..], &eth_only).unwrap();
    close(open.total(), expected_eth - 80.0, "SOL unhedged");

    // Two hedges on one underlying, or one on nothing held, are refused.
    let twice = [hedges[1], hedges[1]];
    let refusal = replay(&twice, &observations).unwrap_err().to_string();
    assert!(
        refusal.contains("a hedge on ETH must be the only one"),
        "{refusal}"
    );
}

#[test]
fn a_calendar_and_a_covered_call_settle_each_leg_at_its_own_time() {
    let path = eth();
    let (near, far) = (
        option("ETH", OptionKind::Call, 2_000.0, 2),
        option("ETH", OptionKind::Call, 2_000.0, 4),
    );
    let calendar = OptionPackage::calendar(near.clone(), far.clone(), 1.0).unwrap();
    let observations: Vec<_> = (0..=4)
        .map(|day| PackageObservation {
            time: at(day),
            legs: vec![
                (day <= 2).then(|| observed(&near, &path, day, 2)),
                Some(observed(&far, &path, day, 4)),
            ],
            hedge_marks: vec![],
            financing_rate: 0.0,
        })
        .collect();
    let executions = [entry(40.0, 0.0), entry(55.0, 0.0)];
    let report =
        replay_delta_hedge(&calendar, &executions, &[], &observations, at(5), DAY).unwrap();
    // The near call ends worthless at 1985.5, the far one 150 in the money.
    close(report.legs[0].pnl, 40.0, "near");
    close(report.legs[1].pnl, 150.0 - 55.0, "far");
    close(report.total(), 135.0, "calendar");
    // Stopped at an observation, what is held is worth its mark.
    let open =
        replay_delta_hedge(&calendar, &executions, &[], &observations[..2], at(1), DAY).unwrap();
    let marks = observations[1]
        .legs
        .iter()
        .map(|leg| leg.unwrap().mark.price);
    let marks: Vec<f64> = marks.collect();
    close(open.total(), 40.0 - marks[0] + marks[1] - 55.0, "open");

    // The same covered call on spot and on a perpetual, which also pays funding.
    let covered = |underlying: PackageLeg, funding: Vec<FundingPayment>| {
        let package = OptionPackage::covered_call(underlying.contract, far.clone(), 1.0).unwrap();
        let observations: Vec<_> = (0..=4)
            .map(|day| {
                let time = at(day);
                PackageObservation {
                    time,
                    legs: vec![
                        Some(LegObservation {
                            mark: MarkPrice {
                                time,
                                price: path.marks[day],
                            },
                            market: None,
                        }),
                        Some(observed(&far, &path, day, 4)),
                    ],
                    hedge_marks: vec![],
                    financing_rate: 0.0,
                }
            })
            .collect();
        let held = LegExecution {
            entry_price: 2_001.0,
            entry_fee: 2.0,
            exit_price: Some(2_149.0),
            exit_fee: 2.0,
            funding,
        };
        let executions = [held, entry(55.0, 0.0)];
        replay_delta_hedge(&package, &executions, &[], &observations, at(5), DAY).unwrap()
    };
    let spot = SpotPair::new("ETH", "USDC").unwrap();
    let on_spot = covered(PackageLeg::new(spot, 1.0), vec![]);
    // 148 on the underlying less fees of 4, and 55 − 150 on the call.
    close(on_spot.total(), 144.0 - 95.0, "on spot");
    close(on_spot.legs[0].entry_cash, -2_001.0, "spot is paid for");
    let paid = FundingPayment {
        time: at(1),
        amount: -1.25,
    };
    let on_perpetual = covered(PackageLeg::new(perpetual("ETH"), 1.0), vec![paid]);
    close(on_perpetual.total(), 144.0 - 95.0 - 1.25, "on a perpetual");
    close(on_perpetual.legs[0].entry_cash, 0.0, "a perpetual is not");
    close(on_perpetual.attribution().funding, -1.25, "funding");
    close(
        on_perpetual.attribution().delta,
        on_spot.attribution().delta,
        "delta",
    );
}

#[test]
fn an_option_settlement_fee_is_paid_at_expiry() {
    let path = eth();
    let (near, far) = (
        option("ETH", OptionKind::Call, 2_000.0, 2),
        option("ETH", OptionKind::Call, 2_000.0, 4),
    );
    let calendar = OptionPackage::calendar(near.clone(), far.clone(), 1.0).unwrap();
    let observations: Vec<_> = (0..=4)
        .map(|day| PackageObservation {
            time: at(day),
            legs: vec![
                (day <= 2).then(|| observed(&near, &path, day, 2)),
                Some(observed(&far, &path, day, 4)),
            ],
            hedge_marks: vec![],
            financing_rate: 0.0,
        })
        .collect();
    let run = |fee: f64| {
        let executions = [
            LegExecution {
                exit_fee: fee,
                ..entry(40.0, 0.0)
            },
            entry(55.0, 0.0),
        ];
        replay_delta_hedge(&calendar, &executions, &[], &observations, at(5), DAY).unwrap()
    };
    let (plain, charged) = (run(0.0), run(3.0));
    close(
        charged.legs[0].fees - plain.legs[0].fees,
        3.0,
        "the fee is booked",
    );
    close(
        charged.legs[0].pnl - plain.legs[0].pnl,
        -3.0,
        "the fee is paid",
    );
    close(
        charged.legs[1].pnl,
        plain.legs[1].pnl,
        "the other leg is not",
    );
    close(
        charged.attribution().execution - plain.attribution().execution,
        -3.0,
        "the fee is in the execution cause",
    );
}

#[test]
fn settling_the_hedge_or_moving_cash_changes_no_pnl() {
    let mut case = Straddle::new();
    for seen in &mut case.observations {
        seen.financing_rate = 0.0;
    }
    let plain = case.replay().unwrap();
    let settle = LedgerEvent {
        settlement_price: Some(2_020.0),
        time: at(1) + SignedDuration::from_hours(5),
        ..event("settle".into(), 1, LedgerEventKind::Settlement)
    };
    let deposit = LedgerEventKind::Cash { amount: 500.0 };
    case.events
        .extend([settle, event("deposit".into(), 0, deposit)]);
    let moved = case.replay().unwrap();
    for (a, b) in plain.periods.iter().zip(&moved.periods) {
        close(a.pnl, b.pnl, "period");
        close(a.attribution.residual, b.attribution.residual, "residual");
    }
    close(plain.hedges[0].pnl, moved.hedges[0].pnl, "hedge");
}

#[test]
fn inputs_that_cannot_be_replayed_are_refused() {
    type Change = fn(&mut Straddle);
    let cases: [(Change, &str); 17] = [
        (|c| c.observations.clear(), "must rise in time"),
        (|c| c.observations.swap(0, 1), "must rise in time"),
        (|c| c.end = at(3), "must rise in time"),
        (|c| c.observations.truncate(4), "is still held at"),
        (
            |c| drop(c.observations.remove(2)),
            "event t2 at 2026-03-04T08:00:00Z needs an observation",
        ),
        (
            |c| drop(c.executions.pop()),
            "executions needs 2 entries, got 1",
        ),
        (
            |c| c.executions[0].entry_price = -1.0,
            "entry_price is not valid",
        ),
        (
            |c| c.executions[0].exit_price = Some(1.0),
            "takes no exit_price",
        ),
        (
            |c| c.observations[1].legs[0] = None,
            "ETH call 2000 at 2026-03-03T08:00:00Z: no mark",
        ),
        (
            |c| c.observations[0].legs[0].as_mut().unwrap().market = None,
            "no option market",
        ),
        (
            |c| c.observations[1].hedge_marks[0] = None,
            "ETH hedge at 2026-03-03T08:00:00Z: no mark",
        ),
        (
            |c| c.observations[1].hedge_marks[0].as_mut().unwrap().time = at(0),
            "mark is stale",
        ),
        (
            |c| c.observations[0].financing_rate = f64::NAN,
            "financing rate is not valid",
        ),
        (|c| c.contract = perpetual("BTC"), "a hedge on BTC"),
        // A close before the last expiry, another trade at it, and a transfer.
        (|c| c.events[4].time = at(3), "event exit is refused"),
        (|c| c.events[3].time = at(4), "event t3 is refused"),
        (
            |c| {
                let kind = LedgerEventKind::Transfer {
                    quantity: 1.0,
                    price: 2_000.0,
                    average_entry: None,
                    received_settlement_price: None,
                };
                c.events.push(event("moved".into(), 1, kind));
            },
            "event moved is refused",
        ),
    ];
    for (change, expected) in cases {
        let mut case = Straddle::new();
        change(&mut case);
        let refusal = case.refusal();
        assert!(
            refusal.contains(expected),
            "{refusal:?} does not say {expected:?}"
        );
    }
    // An end at the last observation leaves the close outside the replay.
    let mut case = Straddle::new();
    case.end = at(4);
    assert!(
        case.refusal()
            .contains("event exit at 2026-03-06T08:00:00Z is outside")
    );
}
