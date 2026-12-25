//! A perpetual's balances replayed from its events. Expected figures are worked
//! by hand in the comments or follow from an identity, never from the code
//! under test.

use helixrs::{
    FundingError, FundingIndex, FundingPayment, FundingRate, FundingSource, LedgerBalance,
    LedgerError, LedgerEvent, LedgerEventKind, LinearPerpetual, LinearPerpetualTerms,
    PerpetualLedger, PositionActivity, PositionFill, explain_intraday_pnl,
};
use jiff::{SignedDuration, Timestamp};

const DAY: SignedDuration = SignedDuration::from_hours(24);

fn at(minute: i64) -> Timestamp {
    "2026-12-23T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_mins(minute)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

fn contract(multiplier: f64) -> LinearPerpetual {
    LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "SYN".into(),
        quote: "USD".into(),
        settlement: "USD".into(),
        multiplier,
        quantity_increment: None,
    })
    .unwrap()
}

fn flat() -> PerpetualLedger {
    PerpetualLedger::new(contract(1.0), at(0), LedgerBalance::default()).unwrap()
}

fn holding(quantity: f64, entry: f64, settled: f64) -> PerpetualLedger {
    let opening = LedgerBalance {
        quantity,
        average_entry: Some(entry),
        settlement_price: Some(settled),
        ..LedgerBalance::default()
    };
    PerpetualLedger::new(contract(1.0), at(0), opening).unwrap()
}

fn event(id: &str, minute: i64, settles: Option<f64>, kind: LedgerEventKind) -> LedgerEvent {
    LedgerEvent {
        id: id.into(),
        time: at(minute),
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

/// 0.1 per unit per hour, paid by a long position.
fn rates() -> [FundingRate; 1] {
    [FundingRate {
        time: at(0),
        hourly_rate: 0.001,
        price: 100.0,
    }]
}

fn accruing(rates: &[FundingRate]) -> FundingSource<'_> {
    FundingSource::Rates {
        rates,
        max_age: DAY,
    }
}

/// Long 10, settled, reversed to short 5, partly closed and then closed.
fn life() -> Vec<LedgerEvent> {
    vec![
        event("open", 0, None, trade(10.0, 100.0, 1.0)),
        event("settle", 60, Some(104.0), LedgerEventKind::Settlement),
        event("reverse", 120, Some(105.0), trade(-15.0, 106.0, 2.0)),
        event("reduce", 180, None, trade(2.0, 103.0, 0.0)),
        event(
            "exit",
            240,
            Some(105.0),
            LedgerEventKind::Close {
                price: 107.0,
                fee: 0.5,
            },
        ),
    ]
}

#[test]
fn a_reversal_a_partial_close_and_an_exit_reconcile() {
    let ledger = flat()
        .replay(&life(), Some(accruing(&rates())), at(600))
        .unwrap();
    // Per event: trading, funding, cash, size, average entry, settlement price.
    let expected = [
        // Only the fee is paid.
        (0.0, 0.0, -1.0, 10.0, Some(100.0), Some(100.0)),
        // 10 × (104 − 100), and an hour of funding on 10. The entry stays.
        (40.0, -1.0, 38.0, 10.0, Some(100.0), Some(104.0)),
        // 10 × (105 − 104) settled, then 10 × (106 − 105) closed.
        (20.0, -1.0, 55.0, -5.0, Some(106.0), Some(106.0)),
        // −2 × (103 − 106). Funding of 0.5 stays accrued.
        (6.0, 0.0, 61.0, -3.0, Some(106.0), Some(106.0)),
        // −3 × (105 − 106), then −3 × (107 − 105). Funding 0.5 + 0.3.
        (-3.0, 0.8, 58.3, 0.0, None, None),
    ];
    assert_eq!(ledger.entries().len(), expected.len());
    for (entry, row) in ledger.entries().iter().zip(expected) {
        close(entry.trading, row.0);
        close(entry.funding, row.1);
        close(entry.cash, row.2);
        close(entry.quantity, row.3);
        assert_eq!(
            (entry.average_entry, entry.settlement_price),
            (row.4, row.5)
        );
    }
    let balance = ledger.balance();
    close(balance.realised, 63.0);
    close(balance.trading_settled, 63.0);
    close(balance.funding_settled, -1.2);
    close(balance.fees, 3.5);
    // Six flat hours at the end accrue nothing.
    assert_eq!(balance.pending_funding, 0.0);
    assert_eq!(ledger.equity(1.0), balance.cash);
}

#[test]
fn the_intraday_pnl_of_the_same_events_agrees() {
    let ledger = flat()
        .replay(&life(), Some(accruing(&rates())), at(600))
        .unwrap();
    let fill = |minute, quantity, price, fee| PositionFill {
        time: at(minute),
        quantity,
        price,
        fee,
        base_fee: 0.0,
        reference_price: None,
        sequence: 0,
    };
    let activity = PositionActivity {
        fills: vec![
            fill(0, 10.0, 100.0, 1.0),
            fill(120, -15.0, 106.0, 2.0),
            fill(180, 2.0, 103.0, 0.0),
            fill(240, 3.0, 107.0, 0.5),
        ],
        funding: ledger
            .entries()
            .iter()
            .map(|e| FundingPayment {
                time: e.event.time,
                amount: e.funding,
            })
            .collect(),
        ..PositionActivity::new("SYN", contract(1.0))
    };
    let report = explain_intraday_pnl(&[activity], at(0), at(600), DAY).unwrap();
    close(ledger.balance().cash, report.total());
    close(
        ledger.balance().realised,
        report.positions[0].realised.unwrap(),
    );
}

#[test]
fn duplicates_change_nothing_in_one_replay_or_a_later_one() {
    let rates = rates();
    let once = flat()
        .replay(&life(), Some(accruing(&rates)), at(600))
        .unwrap();
    let twice = [life(), life()].concat();
    assert_eq!(
        flat()
            .replay(&twice, Some(accruing(&rates)), at(600))
            .unwrap(),
        once
    );
    let again = once
        .replay(&life(), Some(accruing(&rates)), at(700))
        .unwrap();
    assert_eq!(again.balance(), once.balance());
    assert_eq!(again.entries(), once.entries());

    let mut changed = life();
    changed[0].kind = trade(11.0, 100.0, 1.0);
    let conflict = Err(LedgerError::ConflictingEvent { id: "open".into() });
    assert_eq!(once.replay(&changed, None, at(700)), conflict);
}

#[test]
fn replaying_in_parts_gives_the_whole() {
    let rates = rates();
    let events = life();
    let whole = flat()
        .replay(&events, Some(accruing(&rates)), at(600))
        .unwrap();
    // One boundary is an event's own time, which belongs to the later part.
    let mut parts = flat();
    for (from, to) in [(0, 90), (90, 120), (120, 210), (210, 600)] {
        let inside: Vec<_> = events
            .iter()
            .filter(|e| (at(from)..at(to)).contains(&e.time))
            .cloned()
            .collect();
        parts = parts
            .replay(&inside, Some(accruing(&rates)), at(to))
            .unwrap();
    }
    close(parts.balance().cash, whole.balance().cash);
    close(
        parts.balance().funding_settled,
        whole.balance().funding_settled,
    );
    assert_eq!(parts.entries().len(), whole.entries().len());
}

#[test]
fn a_settlement_moves_equity_into_cash_and_creates_none() {
    let rates = rates();
    let held = holding(-4.0, 100.0, 100.0);
    let without = held.replay(&[], Some(accruing(&rates)), at(120)).unwrap();
    // Short 4 for two hours receives 0.8.
    close(without.balance().pending_funding, 0.8);
    close(without.equity(97.0), 12.8);
    let settle = event("s", 60, Some(98.0), LedgerEventKind::Settlement);
    let with = held
        .replay(&[settle], Some(accruing(&rates)), at(120))
        .unwrap();
    close(with.balance().cash, 8.4);
    close(with.unsettled(97.0), 4.0);
    close(with.unrealised(97.0), 12.0);
    close(with.equity(97.0), without.equity(97.0));
}

#[test]
fn a_withdrawal_settles_first_and_is_not_pnl() {
    let withdrawal = event(
        "w",
        60,
        Some(103.0),
        LedgerEventKind::Cash { amount: -25.0 },
    );
    let ledger = holding(10.0, 100.0, 101.0)
        .replay(&[withdrawal], Some(accruing(&rates())), at(61))
        .unwrap();
    // 10 × (103 − 101) − 1 of funding − 25.
    let balance = ledger.balance();
    close(balance.cash, -6.0);
    close(balance.trading_settled, 20.0);
    close(balance.cash_moved, -25.0);
    assert_eq!(balance.realised, 0.0);
    assert_eq!(balance.average_entry, Some(100.0));
}

#[test]
fn an_increase_averages_both_prices() {
    let ledger = holding(10.0, 100.0, 104.0)
        .replay(&[event("t", 1, None, trade(30.0, 108.0, 0.0))], None, at(2))
        .unwrap();
    // (10 × 100 + 30 × 108) / 40 and (10 × 104 + 30 × 108) / 40.
    close(ledger.balance().average_entry.unwrap(), 106.0);
    close(ledger.balance().settlement_price.unwrap(), 107.0);
    assert_eq!(ledger.balance().cash, 0.0);
}

#[test]
fn a_liquidation_reduces_and_charges_but_never_reverses() {
    let liquidation = |quantity| {
        let kind = LedgerEventKind::Liquidation {
            quantity,
            price: 90.0,
            fee: 3.0,
        };
        holding(10.0, 100.0, 100.0).replay(&[event("l", 1, None, kind)], None, at(2))
    };
    let ledger = liquidation(-6.0).unwrap();
    close(ledger.balance().cash, -63.0);
    close(ledger.balance().quantity, 4.0);
    assert_eq!(liquidation(-10.0).unwrap().balance().quantity, 0.0);
    for quantity in [-10.5, 1.0] {
        let refused = LedgerError::NothingToReduce {
            id: "l".into(),
            held: 10.0,
        };
        assert_eq!(liquidation(quantity), Err(refused));
    }
}

#[test]
fn a_transfer_carries_its_unsettled_pnl_to_the_other_account() {
    let sender = holding(10.0, 100.0, 104.0);
    let send = LedgerEventKind::Transfer {
        quantity: -4.0,
        price: 110.0,
        average_entry: None,
        received_settlement_price: None,
    };
    let receive = LedgerEventKind::Transfer {
        quantity: 4.0,
        price: 110.0,
        average_entry: Some(100.0),
        received_settlement_price: Some(104.0),
    };
    let sent = sender
        .replay(&[event("x", 1, None, send)], None, at(2))
        .unwrap();
    let received = flat()
        .replay(&[event("x", 1, None, receive)], None, at(2))
        .unwrap();
    // 4 × (110 − 104) leaves unsettled; no cash is paid and nothing realised.
    close(sent.balance().unsettled_transferred, 24.0);
    close(received.balance().unsettled_transferred, -24.0);
    for ledger in [&sent, &received] {
        assert_eq!(
            (ledger.balance().cash, ledger.balance().realised),
            (0.0, 0.0)
        );
        assert_eq!(ledger.balance().average_entry, Some(100.0));
        assert_eq!(ledger.balance().settlement_price, Some(104.0));
    }
    close(
        sent.equity(120.0) + received.equity(120.0),
        sender.equity(120.0),
    );
}

#[test]
fn stated_funding_and_fees_are_paid_and_never_beside_accrued_funding() {
    let events = [
        event("f", 1, None, LedgerEventKind::Funding { amount: 2.5 }),
        event("c", 2, None, LedgerEventKind::Fee { amount: 0.5 }),
    ];
    let held = holding(1.0, 100.0, 100.0);
    let ledger = held.replay(&events, None, at(3)).unwrap();
    close(ledger.balance().cash, 2.0);
    close(ledger.balance().funding_settled, 2.5);
    close(ledger.balance().fees, 0.5);
    assert_eq!(
        held.replay(&events, Some(accruing(&rates())), at(3)),
        Err(LedgerError::FundingTwice { id: "f".into() })
    );
}

#[test]
fn an_index_is_read_where_the_size_changes_and_only_there() {
    let level = |minute, value| FundingIndex {
        time: at(minute),
        value,
    };
    let events = [
        event("cash", 5, None, LedgerEventKind::Cash { amount: 1.0 }),
        event("t", 10, None, trade(-3.0, 100.0, 0.0)),
    ];
    let held = holding(2.0, 100.0, 100.0);
    let levels = [level(0, 5.0), level(10, 5.5), level(20, 5.25)];
    let ledger = held
        .replay(&events, Some(FundingSource::Index(&levels)), at(20))
        .unwrap();
    // −2 × 0.5, then +1 × −0.25.
    close(ledger.balance().pending_funding, -1.25);
    let gap = held.replay(
        &events,
        Some(FundingSource::Index(&[levels[0], levels[2]])),
        at(20),
    );
    let missing = FundingError::NoIndex { at: at(10) };
    assert_eq!(gap, Err(LedgerError::Funding(missing)));
}

#[test]
fn a_rate_change_between_events_is_read() {
    let mut two = rates().to_vec();
    two.push(FundingRate {
        time: at(30),
        hourly_rate: -0.002,
        price: 50.0,
    });
    let ledger = holding(1.0, 100.0, 100.0)
        .replay(&[], Some(accruing(&two)), at(60))
        .unwrap();
    // Half an hour at 0.1 and half at −0.1.
    close(ledger.balance().pending_funding, 0.0);
    let early = holding(1.0, 100.0, 100.0).replay(&[], Some(accruing(&two[1..])), at(60));
    let missing = FundingError::NoRate { at: at(0) };
    assert_eq!(early, Err(LedgerError::Funding(missing)));
}

#[test]
fn sequence_orders_events_at_one_time() {
    let mut first = event("a", 1, None, trade(-10.0, 110.0, 0.0));
    let mut second = event("b", 1, None, trade(10.0, 100.0, 0.0));
    (first.sequence, second.sequence) = (2, 1);
    let ledger = flat().replay(&[first, second], None, at(2)).unwrap();
    let ids: Vec<_> = ledger.entries().iter().map(|e| &e.event.id).collect();
    assert_eq!(ids, ["b", "a"]);
    close(ledger.balance().realised, 100.0);
}

#[test]
fn decimal_sizes_close_flat() {
    let events = [
        event("a", 1, None, trade(0.1, 100.0, 0.0)),
        event("b", 2, None, trade(0.2, 100.0, 0.0)),
        event("c", 3, None, trade(-0.3, 100.0, 0.0)),
    ];
    let ledger = flat().replay(&events, None, at(4)).unwrap();
    assert_eq!(ledger.balance().quantity, 0.0);
    assert_eq!(ledger.balance().average_entry, None);
}

/// Equity must equal what the trades cost and the size is worth, however often
/// the position settles.
#[test]
fn settlements_never_change_what_random_trades_earn() {
    let mut state = 7_u64;
    let mut draw = |n: u32| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        f64::from(u32::try_from(state >> 33).unwrap() % n)
    };
    for _ in 0..200 {
        let (mut events, mut cost, mut size) = (Vec::new(), 0.0, 0.0);
        for minute in 0..30 {
            let mut unit = |low: f64, span: u32| low + draw(span);
            let price = unit(80.0, 40);
            let quantity = unit(-7.0, 7) + if unit(0.0, 2) > 0.0 { 8.0 } else { 0.0 };
            let settles = (unit(0.0, 2) > 0.0).then_some(price + 1.5);
            cost += 3.0 * quantity * price + 0.25;
            size += quantity;
            if quantity == 0.0 {
                cost -= 0.25;
                continue;
            }
            let kind = trade(quantity, price, 0.25);
            events.push(event(&minute.to_string(), minute, settles, kind));
        }
        let ledger = PerpetualLedger::new(contract(3.0), at(0), LedgerBalance::default())
            .unwrap()
            .replay(&events, None, at(40))
            .unwrap();
        close(ledger.balance().quantity, size);
        close(ledger.equity(101.0), 3.0 * size * 101.0 - cost);
        close(
            ledger.balance().realised + ledger.unrealised(101.0),
            ledger.balance().trading_settled + ledger.unsettled(101.0),
        );
    }
}

#[test]
fn refusals_name_the_reason() {
    let one = |event: LedgerEvent| flat().replay(&[event], None, at(10)).unwrap_err();
    let buy = trade(1.0, 100.0, 0.0);
    let exit = LedgerEventKind::Close {
        price: 1.0,
        fee: 0.0,
    };
    let bare = LedgerEventKind::Transfer {
        quantity: 1.0,
        price: 100.0,
        average_entry: Some(100.0),
        received_settlement_price: None,
    };
    for (event, words) in [
        (event(" ", 1, None, buy), "blank id"),
        (event("e", 10, None, buy), "outside the replay"),
        (event("e", -1, None, buy), "outside the replay"),
        (event("e", 1, None, trade(0.0, 1.0, 0.0)), "the quantity"),
        (event("e", 1, None, trade(1.0, 0.0, 0.0)), "the price"),
        (event("e", 1, None, trade(1.0, 1.0, f64::NAN)), "the fee"),
        (event("e", 1, Some(-1.0), buy), "the settlement price"),
        (
            event("e", 1, None, LedgerEventKind::Settlement),
            "needs a settlement price",
        ),
        (event("e", 1, None, exit), "does not reduce"),
        (
            event("e", 1, None, bare),
            "needs the settlement price of the size received",
        ),
    ] {
        let message = one(event).to_string();
        assert!(message.contains(words), "{message}");
    }
    assert!(matches!(
        flat().replay(&[], None, at(0)),
        Err(LedgerError::EmptyWindow { .. })
    ));
    let unpriced = LedgerBalance {
        quantity: 1.0,
        average_entry: Some(100.0),
        ..LedgerBalance::default()
    };
    assert_eq!(
        PerpetualLedger::new(contract(1.0), at(0), unpriced),
        Err(LedgerError::Opening {
            input: "settlement price"
        })
    );
}
