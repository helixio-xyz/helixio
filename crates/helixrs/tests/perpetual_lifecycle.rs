//! Perpetual trades from booking through close: definitions in force, prices
//! kept apart, funding views, attribution and a subaccount's statement.
//! Expected figures are worked by hand in the comments or follow from an
//! identity. Trades and statements are synthetic.

use helixrs::{
    AttributionError, DefinitionError, FundingPolicy, FundingRate, FundingSource, LedgerBalance,
    LedgerError, LedgerEvent, LedgerEventKind, LinearPerpetual, LinearPerpetualTerms, MarkPrice,
    PerpetualDefinition, PerpetualDefinitionTerms, PerpetualDefinitions, PerpetualLedger,
    PerpetualPrices, PerpetualValuationError, PositionActivity, PositionFill, PositionTransfer,
    StatementPosition, SubaccountStatement, TermEvidence, TradeAttribution, attribute_perpetual,
    explain_intraday_pnl, reconcile_subaccount, value_perpetual,
};
use jiff::{SignedDuration, Timestamp};

const DAY: SignedDuration = SignedDuration::from_hours(24);

fn at(hour: i64) -> Timestamp {
    "2026-12-23T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_hours(hour)
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

fn contract(underlying: &str) -> LinearPerpetual {
    LinearPerpetual::new(LinearPerpetualTerms {
        underlying: underlying.into(),
        quote: "USDC".into(),
        settlement: "USDC".into(),
        multiplier: 1.0,
        quantity_increment: None,
    })
    .unwrap()
}

fn flat(underlying: &str) -> PerpetualLedger {
    PerpetualLedger::new(contract(underlying), at(0), LedgerBalance::default()).unwrap()
}

fn event(id: &str, hour: i64, settles: Option<f64>, kind: LedgerEventKind) -> LedgerEvent {
    LedgerEvent {
        id: id.into(),
        time: at(hour),
        sequence: 0,
        settlement_price: settles,
        kind,
    }
}

fn trade(quantity: f64, price: f64, fee: f64) -> LedgerEventKind {
    LedgerEventKind::Trade {
        quantity,
        price,
        fee,
    }
}

fn exit(price: f64, fee: f64) -> LedgerEventKind {
    LedgerEventKind::Close { price, fee }
}

/// Longs pay 0.001% an hour for four hours, and are then paid 0.002%.
fn rates(price: f64) -> [FundingRate; 2] {
    [(0, 0.000_01), (4, -0.000_02)].map(|(hour, hourly_rate)| FundingRate {
        time: at(hour),
        hourly_rate,
        price,
    })
}

fn source(rates: &[FundingRate]) -> FundingSource<'_> {
    FundingSource::Rates {
        rates,
        max_age: DAY,
    }
}

fn long_life() -> Vec<LedgerEvent> {
    vec![
        event("open", 0, None, trade(2.0, 60_000.0, 12.0)),
        event("settle", 2, Some(60_500.0), LedgerEventKind::Settlement),
        event("reduce", 6, None, trade(-0.5, 61_000.0, 3.0)),
        event("exit", 8, Some(60_800.0), exit(60_800.0, 9.0)),
    ]
}

fn short_life() -> Vec<LedgerEvent> {
    vec![
        event("open", 0, None, trade(-10.0, 3_000.0, 3.0)),
        event("settle", 2, Some(2_950.0), LedgerEventKind::Settlement),
        event("reduce", 6, None, trade(4.0, 2_900.0, 1.0)),
        event("exit", 8, Some(2_980.0), exit(2_980.0, 2.0)),
    ]
}

fn long_and_short(end: i64) -> [PerpetualLedger; 2] {
    let run = |name, events: Vec<LedgerEvent>, price| {
        let inside: Vec<_> = events.into_iter().filter(|e| e.time < at(end)).collect();
        flat(name)
            .replay(&inside, Some(source(&rates(price))), at(end))
            .unwrap()
    };
    [
        run("BTC", long_life(), 60_000.0),
        run("ETH", short_life(), 3_000.0),
    ]
}

#[test]
fn a_long_and_a_short_match_a_cash_ledger_kept_by_hand() {
    let [long, short] = long_and_short(12);
    // Trading, funding, fee and cash after each event.
    let by_hand = [
        // The long is charged 60 000 × 0.001% = 0.6 a unit an hour, then paid 1.2.
        [
            (0.0, 0.0, 12.0, -12.0),
            // 2 × 500; 2 units × 2 h × 0.6.
            (1_000.0, -2.4, 0.0, 985.6),
            // 0.5 × (61 000 − 60 500).
            (250.0, 0.0, 3.0, 1_232.6),
            // 1.5 × 300; −2 × 2 × 0.6 + 2 × 2 × 1.2 + 1.5 × 2 × 1.2.
            (450.0, 6.0, 9.0, 1_679.6),
        ],
        // The short is paid 0.03 a unit an hour, then charged 0.06.
        [
            (0.0, 0.0, 3.0, -3.0),
            // 10 × 50; 10 × 2 × 0.03.
            (500.0, 0.6, 0.0, 497.6),
            // 4 × (2 950 − 2 900).
            (200.0, 0.0, 1.0, 696.6),
            // −6 × 30; 10 × 2 × 0.03 − 10 × 2 × 0.06 − 6 × 2 × 0.06.
            (-180.0, -1.32, 2.0, 513.28),
        ],
    ];
    for (ledger, rows) in [&long, &short].into_iter().zip(by_hand) {
        assert_eq!(ledger.entries().len(), rows.len());
        for (entry, (trading, funding, fee, cash)) in ledger.entries().iter().zip(rows) {
            close(entry.trading, trading);
            close(entry.funding, funding);
            close(entry.fee, fee);
            close(entry.cash, cash);
        }
        assert_eq!(ledger.balance().quantity, 0.0);
        assert_eq!(ledger.balance().pending_funding, 0.0);
    }
    // 0.5 × 1 000 + 1.5 × 800, and 4 × 100 + 6 × 20.
    close(long.balance().realised, 1_700.0);
    close(short.balance().realised, 520.0);
}

#[test]
fn funding_changes_sign_and_stops_at_the_close() {
    // Pending after four hours and after six, from two hours on.
    for (hour, long, short) in [(4, -2.4, 0.6), (6, 2.4, -0.6)] {
        let ledgers = long_and_short(hour);
        close(ledgers[0].balance().pending_funding, long);
        close(ledgers[1].balance().pending_funding, short);
    }
    for (closed, later) in long_and_short(9).iter().zip(long_and_short(48)) {
        assert_eq!(closed.balance(), later.balance());
        // A projection of nothing held is nothing.
        let rates = rates(1.0);
        let projected = closed
            .project_funding(source(&rates), &[at(10)], at(20))
            .unwrap();
        assert_eq!((projected.paid(), projected.closing_accrued), (0.0, 0.0));
        assert!(projected.segments.is_empty());
        // Nor may a stated amount be paid.
        let late = event("late", 10, None, LedgerEventKind::Funding { amount: 1.0 });
        assert_eq!(
            closed.replay(&[late], None, at(11)),
            Err(LedgerError::FundingWhenFlat { id: "late".into() })
        );
    }
}

#[test]
fn processing_a_settlement_again_changes_no_balance() {
    let rates = rates(60_000.0);
    let [once, _] = long_and_short(5);
    let settlement = long_life().remove(1);
    let again = once
        .replay(
            &[settlement.clone(), settlement],
            Some(source(&rates)),
            at(6),
        )
        .unwrap();
    let alone = once.replay(&[], Some(source(&rates)), at(6)).unwrap();
    assert_eq!(again, alone);
}

#[test]
fn cumulative_pending_settled_and_projected_funding_stay_apart() {
    let [long, _] = long_and_short(6);
    let history = long.funding_history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].time, at(2));
    close(history[0].amount, -2.4);
    close(long.balance().pending_funding, 2.4);
    close(long.cumulative_funding(), 0.0);
    // Two units, paid 1.2 an hour each: 4.8 at eight hours and 2.4 after.
    let rates = rates(60_000.0);
    let before = long.clone();
    let projected = long
        .project_funding(source(&rates), &[at(8)], at(9))
        .unwrap();
    close(projected.paid(), 4.8);
    close(projected.closing_accrued, 2.4);
    assert_eq!(projected.opening_accrued, 0.0);
    assert_eq!(long, before);
}

#[test]
fn borrowing_is_pnl_and_collateral_is_not() {
    let events = [
        event("open", 0, None, trade(1.0, 100.0, 0.5)),
        event("in", 0, None, LedgerEventKind::Collateral { amount: 40.0 }),
        event("cash", 1, None, LedgerEventKind::Cash { amount: 25.0 }),
        event("owed", 2, None, LedgerEventKind::Borrowing { amount: 0.75 }),
        event(
            "out",
            3,
            None,
            LedgerEventKind::Collateral { amount: -15.0 },
        ),
    ];
    let opened = flat("SYN");
    let ledger = opened.replay(&events, None, at(4)).unwrap();
    // 25 − 0.5 − 0.75.
    close(ledger.balance().cash, 23.75);
    let row = attribute_perpetual("T1", "SYN-PERP", &opened, &ledger, None, Some(103.0)).unwrap();
    close(row.trading(), 3.0);
    close(row.total(), 3.0 - 0.5 - 0.75);
    close(row.borrowing, 0.75);
    close(row.cash_moved, 25.0);
    close(row.collateral_moved, 25.0);
    // Equity moved by the P&L and the cash paid in, and not by collateral.
    close(ledger.equity(103.0), row.total() + row.cash_moved);
}

/// A window that opens and closes with a size held, trades, settles and sends
/// some away, against the total the intraday explain reaches from marks.
#[test]
fn attribution_agrees_with_the_intraday_pnl() {
    let opening = LedgerBalance {
        quantity: 10.0,
        average_entry: Some(100.0),
        settlement_price: Some(104.0),
        pending_funding: 0.4,
        cash: 7.0,
        ..LedgerBalance::default()
    };
    let opened = PerpetualLedger::new(contract("SYN"), at(0), opening).unwrap();
    let send = LedgerEventKind::Transfer {
        quantity: -4.0,
        price: 110.0,
        average_entry: None,
        received_settlement_price: None,
    };
    let events = [
        event("t", 1, None, trade(5.0, 106.0, 0.3)),
        event("x", 3, None, send),
        event("s", 5, Some(108.0), LedgerEventKind::Settlement),
        event("r", 6, None, trade(-3.0, 107.0, 0.2)),
    ];
    let rates = rates(100.0);
    let closed = opened.replay(&events, Some(source(&rates)), at(8)).unwrap();
    let row = attribute_perpetual("T1", "SYN", &opened, &closed, Some(105.0), Some(109.0)).unwrap();

    let fill = |hour, quantity, price, fee| PositionFill {
        time: at(hour),
        quantity,
        price,
        fee,
        base_fee: 0.0,
        reference_price: None,
        sequence: 0,
    };
    let mark = |hour, price| {
        Some(MarkPrice {
            time: at(hour),
            price,
        })
    };
    let activity = PositionActivity {
        opening_quantity: 10.0,
        closing_quantity: 8.0,
        opening_mark: mark(0, 105.0),
        closing_mark: mark(8, 109.0),
        fills: vec![fill(1, 5.0, 106.0, 0.3), fill(6, -3.0, 107.0, 0.2)],
        transfers: vec![PositionTransfer {
            time: at(3),
            quantity: -4.0,
            price: 110.0,
            average_entry: None,
            sequence: 0,
        }],
        ..PositionActivity::new("SYN", contract("SYN"))
    };
    let explained = explain_intraday_pnl(&[activity], at(0), at(8), DAY).unwrap();
    // 10 × 4 + 5 × 3 − 4 × (109 − 110) − 3 × 2.
    close(row.trading(), 53.0);
    close(row.trading() - row.fees, explained.total());
    // An hour on 10, two on 15, one on 11 at −0.001; two on 11, two on 8 at 0.002.
    close(row.funding(), -0.051 + 0.076);
    close(
        row.closing_cash,
        row.opening_cash + row.trading_settled + row.funding_settled - row.fees,
    );
}

fn attributed(end: i64) -> Vec<TradeAttribution> {
    long_and_short(end)
        .iter()
        .zip([("BTC", 61_000.0), ("ETH", 2_900.0)])
        .map(|(ledger, (name, mark))| {
            let instrument = format!("{name}-PERP");
            attribute_perpetual(name, &instrument, &flat(name), ledger, None, Some(mark)).unwrap()
        })
        .collect()
}

#[test]
fn a_statement_is_compared_by_subaccount_and_the_trades_are_kept() {
    let trades = attributed(7);
    let statement = SubaccountStatement {
        positions: vec![
            StatementPosition {
                instrument: "BTC-PERP".into(),
                quantity: 1.5,
            },
            StatementPosition {
                instrument: "SOL-PERP".into(),
                quantity: 3.0,
            },
        ],
        // 1 250 + 700 trading, −1.8 funding, 19 fees.
        trading_settled: Some(1_950.0),
        funding_settled: Some(-2.0),
        fees: Some(19.0),
        closing_cash: Some(1_929.0),
        ..SubaccountStatement::new("7", "USDC", at(0), at(7))
    };
    let report = reconcile_subaccount(&trades, &statement).unwrap();
    let found: Vec<_> = report
        .differences(1e-9)
        .into_iter()
        .map(|l| (l.item, l.instrument.as_deref(), l.difference().unwrap()))
        .collect();
    let expected = [
        // The venue shows no ETH, and a SOL position no trade made.
        ("quantity", Some("ETH-PERP"), 6.0),
        ("quantity", Some("SOL-PERP"), 3.0),
        ("funding_settled", None, -0.2),
        ("closing_cash", None, -0.2),
    ];
    assert_eq!(found.len(), expected.len(), "{found:?}");
    for (row, want) in found.iter().zip(expected) {
        assert_eq!((row.0, row.1), (want.0, want.1));
        close(row.2, want.2);
    }
    assert_eq!(report.trades, trades);
    let cash: f64 = report.trades.iter().map(|t| t.closing_cash).sum();
    let line = report.lines.iter().find(|l| l.item == "closing_cash");
    close(line.unwrap().trades, cash);
    // What the statement leaves out is shown and is no difference.
    let silent = report.lines.iter().find(|l| l.item == "borrowing").unwrap();
    assert_eq!((silent.statement, silent.difference()), (None, None));
}

#[test]
fn reconciling_refuses_what_does_not_add_up() {
    let trades = attributed(7);
    let statement =
        |settlement: &str, end| SubaccountStatement::new("7", settlement, at(0), at(end));
    let refused = |trades: &[TradeAttribution], s| reconcile_subaccount(trades, &s).unwrap_err();
    let twice = [trades[0].clone(), trades[0].clone()];
    assert!(matches!(
        refused(&twice, statement("USDC", 7)),
        AttributionError::Duplicate { .. }
    ));
    assert!(matches!(
        refused(&trades, statement("USD", 7)),
        AttributionError::MixedSettlement { .. }
    ));
    assert!(matches!(
        refused(&trades, statement("USDC", 8)),
        AttributionError::OtherWindow { .. }
    ));
    let [long, short] = long_and_short(7);
    let opened = flat("BTC");
    let attribute = |from, to, mark| attribute_perpetual("T", "I", from, to, None, mark);
    assert!(matches!(
        attribute(&opened, &short, Some(1.0)),
        Err(AttributionError::NotOneLife { .. })
    ));
    assert!(matches!(
        attribute(&opened, &long, None),
        Err(AttributionError::NoMark { .. })
    ));
}

#[test]
fn each_kind_of_price_gives_its_own_figure() {
    let [long, _] = long_and_short(7);
    let prices = PerpetualPrices {
        index: Some(60_900.0),
        spot: Some(60_800.0),
        last: Some(61_050.0),
        mid: Some(61_010.0),
        impact_bid: Some(60_952.0),
        impact_ask: Some(61_060.0),
        mark: Some(61_000.0),
        settlement: Some(60_990.0),
        theoretical: Some(60_930.0),
        ..PerpetualPrices::new(at(7))
    };
    let value =
        |prices: &PerpetualPrices| value_perpetual(&long, prices, 8.0, SignedDuration::ZERO);
    let v = value(&prices).unwrap();
    // 1.5 held from 60 000, settled to 60 500; pending 2.4 + 1.5 × 1.2.
    close(v.notional, 91_500.0);
    close(v.unrealised, 1_500.0);
    close(v.unsettled, 750.0);
    close(v.equity, 1_232.6 + 4.2 + 750.0);
    close(v.mark_basis.unwrap(), 100.0);
    close(v.fair_basis.unwrap(), 30.0);
    close(v.premium.unwrap(), 0.0025);
    close(v.settlement_amount.unwrap(), 1.5 * 490.0 + 4.2);
    // −1.5 × 60 900 × 0.0001 × 8.
    close(v.funding_sensitivity.unwrap(), -73.08);
    assert_eq!(v.records().len(), 9);

    // The sensitivity is what a replay under a rate one basis point higher
    // loses. Funding is linear in the rate, so the difference is exact.
    let projected = |hourly_rate| {
        let rate = [FundingRate {
            time: at(7),
            hourly_rate,
            price: 60_900.0,
        }];
        let accrual = long.project_funding(source(&rate), &[], at(15)).unwrap();
        accrual.closing_accrued
    };
    let bumped = (projected(0.0002) - projected(0.0)) / 2.0;
    close(v.funding_sensitivity.unwrap(), bumped);

    // Nothing stands in for a price that is missing.
    let without = |change: fn(&mut PerpetualPrices)| {
        let mut p = prices;
        change(&mut p);
        value(&p)
    };
    let no_index = without(|p| p.index = None).unwrap();
    assert_eq!((no_index.mark_basis, no_index.fair_basis), (None, None));
    assert_eq!(no_index.funding_sensitivity, None);
    assert_eq!(without(|p| p.spot = None).unwrap().premium, None);
    assert_eq!(without(|p| p.theoretical = None).unwrap().fair_basis, None);
    assert_eq!(
        without(|p| p.mark = None),
        Err(PerpetualValuationError::NoMark)
    );
    assert!(matches!(
        without(|p| p.time = at(6)),
        Err(PerpetualValuationError::Stale { .. })
    ));
    assert!(matches!(
        without(|p| p.time = at(8)),
        Err(PerpetualValuationError::AfterLedger { .. })
    ));
}

/// The bound on the interest part is the clamp a venue calls dampening, written
/// out here from its published formula.
#[test]
fn the_interest_bound_is_the_dampening_clamp() {
    let policy = FundingPolicy {
        convergence_hours: 8.0,
        interest_rate: 0.000_012_5,
        interest_bound: 0.000_062_5,
        min_rate: None,
        max_rate: None,
    };
    for premium in [-0.01, -0.0005, -0.0003, 0.0, 0.0003, 0.0007, 0.01_f64] {
        let part = premium / 8.0;
        let published = part + (0.000_012_5 - part).clamp(-0.000_062_5, 0.000_062_5);
        assert!((policy.hourly_rate(premium).unwrap() - published).abs() < 1e-18);
    }
    // Within the bound the rate is the interest part alone.
    assert!((policy.hourly_rate(0.0003).unwrap() - 0.000_012_5).abs() < 1e-18);
}

fn terms(hour: i64) -> PerpetualDefinitionTerms {
    PerpetualDefinitionTerms {
        settlement: Some("USDC".into()),
        multiplier: Some(1.0),
        quantity_increment: Some(0.001),
        funding_interval_hours: Some(0.0),
        convergence_hours: Some(8.0),
        interest_rate: Some(0.000_012_5),
        interest_bound: Some(0.000_062_5),
        min_rate: Some(-0.001),
        max_rate: Some(0.001),
        ..PerpetualDefinitionTerms::new("Venue", "1", "SYN-PERP", at(hour), "SYN", "USDC")
    }
}

fn definition(terms: PerpetualDefinitionTerms) -> PerpetualDefinition {
    PerpetualDefinition::new(terms).unwrap()
}

#[test]
fn a_definition_is_read_as_it_was_and_never_from_another_time() {
    let later = PerpetualDefinitionTerms {
        multiplier: Some(10.0),
        effective_to: Some(at(20)),
        ..terms(10)
    };
    let book = PerpetualDefinitions::new([definition(later), definition(terms(0))]).unwrap();
    let multiplier = |hour| {
        book.in_force("Venue", "1", "SYN-PERP", at(hour))
            .map(|d| d.contract().unwrap().terms().multiplier)
    };
    assert_eq!(
        [0, 9, 10, 19].map(|hour| multiplier(hour).unwrap()),
        [1.0, 1.0, 10.0, 10.0]
    );
    // Before the first version, and after one that ended.
    for hour in [-1, 20, 500] {
        assert!(matches!(
            multiplier(hour),
            Err(DefinitionError::NotInForce { .. })
        ));
    }
    for (venue, universe, instrument) in [
        ("Other", "1", "SYN-PERP"),
        ("Venue", "2", "SYN-PERP"),
        ("Venue", "1", "OTHER-PERP"),
    ] {
        assert!(book.in_force(venue, universe, instrument, at(5)).is_err());
    }
    assert!(matches!(
        PerpetualDefinitions::new([definition(terms(0)), definition(terms(0))]),
        Err(DefinitionError::DuplicateVersion { .. })
    ));
}

#[test]
fn an_unresolved_or_missing_term_is_refused_with_its_evidence() {
    let reading = |value: &str, source: &str| TermEvidence {
        term: "convergence_hours".into(),
        value: value.into(),
        source: source.into(),
        read_at: at(0),
    };
    let unresolved = definition(PerpetualDefinitionTerms {
        convergence_hours: None,
        unresolved: vec!["convergence_hours".into()],
        evidence: vec![reading("16 hours", "page A"), reading("8", "page B")],
        ..terms(0)
    });
    // The rest can still be read.
    assert!(unresolved.contract().is_ok());
    let message = unresolved.funding_policy().unwrap_err().to_string();
    for words in [
        "convergence_hours is unresolved",
        "16 hours from page A",
        "8 from page B",
    ] {
        assert!(message.contains(words), "{message}");
    }
    let left_out = definition(PerpetualDefinitionTerms {
        max_rate: None,
        ..terms(0)
    });
    assert!(matches!(
        left_out.funding_policy(),
        Err(DefinitionError::NotStated {
            term: "max_rate",
            ..
        })
    ));
    assert!(matches!(
        left_out.index_source(),
        Err(DefinitionError::NotStated { .. })
    ));
    // A rule without a cap says so.
    let uncapped = definition(PerpetualDefinitionTerms {
        max_rate: Some(f64::INFINITY),
        ..terms(0)
    });
    assert_eq!(uncapped.funding_policy().unwrap().max_rate, None);
}

#[test]
fn a_definition_that_cannot_hold_is_refused() {
    let refused = |change: fn(&mut PerpetualDefinitionTerms)| {
        let mut t = terms(0);
        change(&mut t);
        PerpetualDefinition::new(t).unwrap_err().to_string()
    };
    for (message, words) in [
        (refused(|t| t.venue = " ".into()), "venue must not be blank"),
        (
            refused(|t| t.multiplier = Some(0.0)),
            "multiplier is not valid",
        ),
        (
            refused(|t| t.max_rate = Some(f64::NAN)),
            "max_rate is not valid",
        ),
        (
            refused(|t| t.effective_to = Some(t.effective_from)),
            "must end after it takes effect",
        ),
        (
            refused(|t| t.unresolved = vec!["max_rate".into()]),
            "given a value and listed as unresolved",
        ),
        (
            refused(|t| t.unresolved = vec!["tick".into()]),
            "tick is not a term",
        ),
    ] {
        assert!(message.contains(words), "{message}");
    }
}
