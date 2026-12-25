//! P&L between two UTC times. Expected figures are worked by hand in the
//! comments or follow from an identity, never from the code under test.

use helixrs::{
    FeePayment, FundingPayment, IntradayPnl, IntradayPnlError, LinearPerpetual,
    LinearPerpetualTerms, MarkFault, MarkPrice, PerpetualError, PositionActivity, PositionFill,
    PositionTransfer, SpotPair, explain_intraday_pnl,
};
use jiff::{SignedDuration, Timestamp};

fn at(minute: i64) -> Timestamp {
    "2026-12-23T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_mins(minute)
}

fn terms(underlying: &str, multiplier: f64) -> LinearPerpetualTerms {
    LinearPerpetualTerms {
        underlying: underlying.into(),
        quote: "USDC".into(),
        settlement: "USDC".into(),
        multiplier,
        quantity_increment: None,
    }
}

fn mark(minute: i64, price: f64) -> MarkPrice {
    MarkPrice {
        time: at(minute),
        price,
    }
}

fn fill(minute: i64, quantity: f64, price: f64, fee: f64, fair: Option<f64>) -> PositionFill {
    PositionFill {
        time: at(minute),
        quantity,
        price,
        fee,
        base_fee: 0.0,
        reference_price: fair,
        sequence: 0,
    }
}

fn paid(minute: i64, amount: f64) -> FundingPayment {
    FundingPayment {
        time: at(minute),
        amount,
    }
}

fn flat(label: &str) -> PositionActivity {
    PositionActivity::new(label, LinearPerpetual::new(terms("BTC", 1.0)).unwrap())
}

/// Long 2 from 90, marked 100; sells 0.5 at 104 when fair is 103; marked 110.
fn partial_close() -> PositionActivity {
    PositionActivity {
        opening_quantity: 2.0,
        closing_quantity: 1.5,
        opening_mark: Some(mark(0, 100.0)),
        closing_mark: Some(mark(60, 110.0)),
        opening_average_entry: Some(90.0),
        fills: vec![fill(20, -0.5, 104.0, 0.25, Some(103.0))],
        funding: vec![paid(30, -0.75)],
        ..flat("BTC")
    }
}

const FRESH: SignedDuration = SignedDuration::from_mins(5);

fn explain(positions: &[PositionActivity]) -> Result<IntradayPnl, IntradayPnlError> {
    explain_intraday_pnl(positions, at(0), at(60), FRESH)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

#[test]
fn a_partial_close_matches_the_hand_calculation() {
    let report = explain(&[partial_close()]).unwrap();
    let row = &report.positions[0];
    close(row.opening_move, 20.0); // 2 × (110 − 100)
    close(row.fill_edge.unwrap(), 0.5); // −0.5 × (103 − 104)
    close(row.fill_move.unwrap(), -3.5); // −0.5 × (110 − 103)
    close(row.fills, -3.0);
    close(row.funding, -0.75);
    close(row.fees, -0.25);
    close(row.total, 16.0); // 1.5 × 110 − 2 × 100 + 0.5 × 104 − 1
    close(row.residual, 0.0);
    close(row.realised.unwrap(), 7.0); // 0.5 × (104 − 90)
    close(row.unrealised_change.unwrap(), 10.0); // 1.5 × 20 − 2 × 10
    close(row.closing_average_entry.unwrap(), 90.0);
}

#[test]
fn both_splits_sum_to_the_total_through_a_reversal() {
    // Short 3, buys 5 in two fills through zero, then adds 1.
    let position = PositionActivity {
        opening_quantity: -3.0,
        closing_quantity: 3.0,
        opening_mark: Some(mark(0, 50.0)),
        closing_mark: Some(mark(59, 47.0)),
        opening_average_entry: Some(52.0),
        fills: vec![
            fill(40, 1.0, 46.0, 0.1, None),
            fill(10, 1.0, 49.0, 0.1, None),
            fill(20, 4.0, 48.0, -0.2, None),
        ],
        ..flat("ETH")
    };
    let report = explain(&[position]).unwrap();
    let row = &report.positions[0];
    // Time order: covers 1 at 49 (+3), covers 2 at 48 (+8), opens 2 at 48,
    // adds 1 at 46: entry (96 + 46) / 3.
    close(row.realised.unwrap(), 11.0);
    close(row.closing_average_entry.unwrap(), 142.0 / 3.0);
    // −3 × (50 − 52) = 6 at the start and 141 − 142 = −1 at the end.
    close(row.unrealised_change.unwrap(), -7.0);
    close(row.total, 4.0);
    close(
        row.realised.unwrap() + row.unrealised_change.unwrap() + row.funding + row.fees,
        row.total,
    );
    close(row.opening_move + row.fills + row.fees, row.total);
}

#[test]
fn consecutive_windows_sum_to_one() {
    let whole = explain(&[partial_close()]).unwrap();
    // The boundary falls on the fill: only the later window holds it.
    let first = PositionActivity {
        closing_quantity: 2.0,
        closing_mark: Some(mark(20, 105.0)),
        fills: vec![],
        funding: vec![],
        ..partial_close()
    };
    let second = PositionActivity {
        opening_mark: Some(mark(20, 105.0)),
        ..partial_close()
    };
    let a = explain_intraday_pnl(std::slice::from_ref(&first), at(0), at(20), FRESH).unwrap();
    let b = explain_intraday_pnl(&[second], at(20), at(60), FRESH).unwrap();
    close(a.total() + b.total(), whole.total());
    let sum = |read: fn(&helixrs::PositionPnl) -> f64| {
        read(&a.positions[0]) + read(&b.positions[0]) - read(&whole.positions[0])
    };
    close(sum(|p| p.realised.unwrap()), 0.0);
    close(sum(|p| p.unrealised_change.unwrap()), 0.0);

    let early = PositionActivity {
        closing_quantity: 1.5,
        fills: partial_close().fills,
        ..first
    };
    assert_eq!(
        explain_intraday_pnl(&[early], at(0), at(20), FRESH),
        Err(IntradayPnlError::OutsideWindow {
            label: "BTC".into(),
            time: at(20)
        })
    );
}

#[test]
fn a_round_trip_inside_the_window_needs_no_marks() {
    let position = PositionActivity {
        fills: vec![
            fill(5, 0.1, 100.0, 0.0, Some(101.0)),
            fill(6, 0.2, 100.0, 0.0, None),
            fill(9, -0.3, 110.0, 0.5, Some(110.0)),
        ],
        ..flat("BTC")
    };
    let report = explain(&[position]).unwrap();
    let row = &report.positions[0];
    close(row.total, 2.5); // 0.3 × 10 − 0.5
    close(row.realised.unwrap(), 3.0);
    assert_eq!(row.closing_average_entry, None);
    // One fill has no reference: its edge is unavailable, not zero.
    assert_eq!(row.fill_edge, None);
    close(report.fills[0].edge.unwrap(), 0.1);
    assert_eq!(report.fills[1].edge, None);
    close(report.fills[1].pnl, 2.0);
}

#[test]
fn the_multiplier_scales_and_the_label_does_not_matter() {
    let base = explain(&[partial_close()]).unwrap();
    let renamed = explain(&[PositionActivity {
        label: "other venue".into(),
        contract: LinearPerpetual::new(terms("AAPL", 1.0)).unwrap().into(),
        ..partial_close()
    }])
    .unwrap();
    let mut row = renamed.positions[0].clone();
    row.label = "BTC".into();
    assert_eq!(row, base.positions[0]);

    let scaled = explain(&[PositionActivity {
        contract: LinearPerpetual::new(terms("BTC", 10.0)).unwrap().into(),
        ..partial_close()
    }])
    .unwrap();
    // The price lines scale; funding and fees are cash already.
    close(scaled.total(), 170.0 - 1.0);
}

#[test]
fn every_unusable_mark_is_named() {
    let positions = [
        PositionActivity {
            opening_mark: None,
            closing_mark: Some(mark(50, 110.0)),
            ..partial_close()
        },
        PositionActivity {
            label: "late".into(),
            closing_mark: Some(mark(61, 110.0)),
            ..partial_close()
        },
    ];
    let Err(IntradayPnlError::Marks(problems)) = explain(&positions) else {
        panic!("the marks are unusable")
    };
    let faults: Vec<_> = problems
        .iter()
        .map(|p| (p.label.as_str(), p.fault))
        .collect();
    assert_eq!(
        faults,
        [
            ("BTC", MarkFault::Missing),
            (
                "BTC",
                MarkFault::Stale {
                    age: SignedDuration::from_mins(10)
                }
            ),
            ("late", MarkFault::AfterValuation { observed: at(61) }),
        ]
    );
    // A mark exactly as old as allowed is used.
    let limit = PositionActivity {
        closing_mark: Some(mark(55, 110.0)),
        ..partial_close()
    };
    assert!(explain(&[limit]).is_ok());
}

#[test]
fn an_unknown_entry_leaves_the_total() {
    let report = explain(&[PositionActivity {
        opening_average_entry: None,
        ..partial_close()
    }])
    .unwrap();
    close(report.total(), 16.0);
    assert_eq!(report.positions[0].realised, None);
    assert_eq!(report.positions[0].unrealised_change, None);
}

#[test]
fn inputs_that_do_not_agree_are_refused() {
    let refused = |p: PositionActivity| explain(&[p]).unwrap_err();
    assert!(matches!(
        refused(PositionActivity {
            closing_quantity: 2.0,
            ..partial_close()
        }),
        IntradayPnlError::Unreconciled { .. }
    ));
    let mut bad_price = partial_close();
    bad_price.fills[0].price = f64::NAN;
    assert!(matches!(
        refused(bad_price),
        IntradayPnlError::InvalidNumber { .. }
    ));
    assert!(matches!(
        explain(&[partial_close(), partial_close()]),
        Err(IntradayPnlError::DuplicateLabel { .. })
    ));
    let mut eur = terms("BTC", 1.0);
    eur.quote = "EURC".into();
    eur.settlement = "EURC".into();
    let other = PositionActivity {
        contract: LinearPerpetual::new(eur).unwrap().into(),
        ..flat("EUR")
    };
    assert!(matches!(
        explain(&[partial_close(), other]),
        Err(IntradayPnlError::MixedSettlement { .. })
    ));
    assert!(matches!(
        explain_intraday_pnl(&[], at(1), at(1), FRESH),
        Err(IntradayPnlError::EmptyWindow { .. })
    ));
}

#[test]
fn an_idle_position_reports_positive_zeros() {
    let report = explain(&[flat("idle")]).unwrap();
    let row = &report.positions[0];
    for value in [row.total, row.fills, row.funding, row.fees, row.residual] {
        assert_eq!(value.to_bits(), 0.0_f64.to_bits());
    }
}

#[test]
fn a_contract_refuses_terms_and_sizes_it_cannot_hold() {
    let quanto = LinearPerpetualTerms {
        settlement: "BTC".into(),
        ..terms("BTC", 1.0)
    };
    assert!(matches!(
        LinearPerpetual::new(quanto),
        Err(PerpetualError::SettlementNotQuote { .. })
    ));
    assert!(LinearPerpetual::new(terms(" ", 1.0)).is_err());
    assert!(LinearPerpetual::new(terms("BTC", 0.0)).is_err());

    let stepped = LinearPerpetual::new(LinearPerpetualTerms {
        quantity_increment: Some(0.001),
        ..terms("BTC", 1.0)
    })
    .unwrap();
    for size in [0.003, -0.1 - 0.2, 123_456.789, 0.0] {
        assert_eq!(stepped.check_quantity(size), Ok(()));
    }
    assert!(stepped.check_quantity(0.0015).is_err());
    assert!(stepped.check_quantity(f64::INFINITY).is_err());
}

#[test]
fn dated_definitions_of_any_underlying_give_the_contract_in_both_directions() {
    // A caller's own records: the underlying, the date a definition applies
    // from, units per contract and the size step. The first is redefined.
    let definitions = [
        ("BTC", "2026-01-01", 0.01, 1.0),
        ("BTC", "2026-07-01", 0.001, 10.0),
        ("AAPL", "2026-01-01", 1.0, 0.01),
    ];
    let contract = |underlying: &str, on: &str| {
        let &(_, _, multiplier, step) = definitions
            .iter()
            .rfind(|(name, from, ..)| *name == underlying && *from <= on)
            .unwrap();
        LinearPerpetual::new(LinearPerpetualTerms {
            quantity_increment: Some(step),
            ..terms(underlying, multiplier)
        })
        .unwrap()
    };
    for (underlying, on, size, off_step, start, end, long) in [
        ("BTC", "2026-06-30", 50.0, 0.5, 100.0, 110.0, 5.0), // 50 × 0.01 × 10
        ("BTC", "2026-07-01", 50.0, 5.0, 100.0, 110.0, 0.5), // 50 × 0.001 × 10
        ("AAPL", "2026-12-23", 2.5, 0.005, 200.0, 196.0, -10.0), // 2.5 × −4
    ] {
        let contract = contract(underlying, on);
        assert!(matches!(
            contract.check_quantity(off_step),
            Err(PerpetualError::OffIncrement { .. })
        ));
        for direction in [1.0, -1.0] {
            let quantity = direction * size;
            let report = explain(&[PositionActivity {
                contract: contract.clone().into(),
                opening_quantity: quantity,
                closing_quantity: quantity,
                opening_mark: Some(mark(0, start)),
                closing_mark: Some(mark(60, end)),
                ..flat(underlying)
            }])
            .unwrap();
            close(report.total(), direction * long);
        }
    }
}

fn moved(minute: i64, quantity: f64, price: f64, average_entry: Option<f64>) -> PositionTransfer {
    PositionTransfer {
        time: at(minute),
        quantity,
        price,
        average_entry,
        sequence: 0,
    }
}

fn spot(label: &str) -> PositionActivity {
    PositionActivity {
        contract: SpotPair::new("ETH", "USDC").unwrap().into(),
        ..flat(label)
    }
}

/// Buys 2 at 2000 with 0.002 taken as the fee, sells 0.5 at 2100 for a fee of
/// 1.05, sends 1 away at 2150 and holds 0.498 marked 2200.
fn sender() -> PositionActivity {
    let mut buy = fill(5, 2.0, 2000.0, 0.0, None);
    buy.base_fee = 0.002;
    PositionActivity {
        closing_quantity: 0.498,
        closing_mark: Some(mark(60, 2200.0)),
        fills: vec![buy, fill(10, -0.5, 2100.0, 1.05, None)],
        transfers: vec![moved(20, -1.0, 2150.0, None)],
        ..spot("a")
    }
}

#[test]
fn spot_reconciles_through_a_purchase_a_partial_sale_and_a_transfer() {
    let receiver = PositionActivity {
        closing_quantity: 1.0,
        closing_mark: Some(mark(60, 2200.0)),
        transfers: vec![moved(20, 1.0, 2150.0, Some(2000.0))],
        ..spot("b")
    };
    let report = explain(&[sender(), receiver]).unwrap();
    let [a, b] = &report.positions[..] else {
        panic!("two positions")
    };
    close(a.total, 294.55); // 0.498 × 2200 − 4000 + 1050 − 1.05 + 2150
    close(a.fees, -5.05); // 0.002 × 2000 + 1.05
    close(report.fills[0].fee, 4.0);
    close(a.transfers, -50.0); // −1 × (2200 − 2150)
    close(a.realised.unwrap(), 50.0); // the sale alone: 0.5 × 100
    close(a.unrealised_change.unwrap(), 99.6); // 0.498 × 200
    close(a.unrealised_transferred.unwrap(), 150.0); // 1 × (2150 − 2000)
    close(a.residual, 0.0);

    close(b.total, 50.0);
    close(b.realised.unwrap(), 0.0);
    close(b.unrealised_change.unwrap(), 200.0);
    close(b.unrealised_transferred.unwrap(), -150.0);
    close(b.closing_average_entry.unwrap(), 2000.0);

    for row in [a, b] {
        let lines = row.opening_move + row.fills + row.transfers + row.funding + row.fees;
        close(lines, row.total);
        let average = row.realised.unwrap()
            + row.unrealised_change.unwrap()
            + row.unrealised_transferred.unwrap();
        close(average + row.funding + row.fees, row.total);
    }

    // The same book held in one account, with no transfer.
    let whole = PositionActivity {
        closing_quantity: 1.498,
        transfers: vec![],
        ..sender()
    };
    close(explain(&[whole]).unwrap().total(), report.total());
}

#[test]
fn a_transfer_at_the_mark_of_the_moment_makes_no_pnl() {
    let sent = PositionActivity {
        opening_quantity: 3.0,
        opening_mark: Some(mark(0, 2000.0)),
        opening_average_entry: Some(1500.0),
        transfers: vec![moved(0, -3.0, 2000.0, None)],
        ..spot("a")
    };
    let row = explain(&[sent]).unwrap().positions.remove(0);
    close(row.total, 0.0);
    close(row.realised.unwrap(), 0.0);
    close(row.unrealised_change.unwrap(), -1500.0);
    close(row.unrealised_transferred.unwrap(), 1500.0);
}

#[test]
fn a_transfer_through_zero_needs_the_entry_that_comes_with_it() {
    // Short 1 perpetual from 100 receives 3 bought at 80, all at 90.
    let through = |average_entry| PositionActivity {
        opening_quantity: -1.0,
        closing_quantity: 2.0,
        opening_mark: Some(mark(0, 90.0)),
        closing_mark: Some(mark(60, 95.0)),
        opening_average_entry: Some(100.0),
        transfers: vec![moved(30, 3.0, 90.0, average_entry)],
        ..flat("BTC")
    };
    let row = explain(&[through(Some(80.0))]).unwrap().positions.remove(0);
    close(row.total, 10.0); // −1 × 5 + 3 × 5
    close(row.realised.unwrap(), 0.0);
    close(row.unrealised_change.unwrap(), 20.0); // 2 × 15 − 10
    close(row.unrealised_transferred.unwrap(), -10.0); // 10 out, 20 in
    close(row.closing_average_entry.unwrap(), 80.0);

    let unknown = explain(&[through(None)]).unwrap().positions.remove(0);
    close(unknown.total, 10.0);
    assert_eq!(unknown.realised, None);
    assert_eq!(unknown.unrealised_transferred, None);
}

#[test]
fn an_input_for_the_other_kind_of_contract_is_refused() {
    let refused = |p: PositionActivity| explain(&[p]).unwrap_err();
    assert!(matches!(
        refused(PositionActivity {
            funding: vec![paid(1, 1.0)],
            ..spot("ETH")
        }),
        IntradayPnlError::NotForContract { .. }
    ));
    let mut charged = partial_close();
    charged.fills[0].base_fee = 0.001;
    assert!(matches!(
        refused(charged),
        IntradayPnlError::NotForContract { .. }
    ));
    assert!(SpotPair::new("ETH", "ETH").is_err());
    assert!(SpotPair::new("", "USDC").is_err());
}

#[test]
fn a_fee_apart_from_any_fill_is_charged_once() {
    let penalty = |minute, amount| FeePayment {
        time: at(minute),
        amount,
    };
    let charged = PositionActivity {
        fees: vec![penalty(0, 3.0), penalty(40, -0.5)],
        ..partial_close()
    };
    let row = explain(&[charged]).unwrap().positions.remove(0);
    close(row.fees, -2.75); // the fill's 0.25, 3 paid and 0.5 returned
    close(row.total, 13.5);
    close(row.residual, 0.0);
    close(row.realised.unwrap(), 7.0);
    close(row.unrealised_change.unwrap(), 10.0);

    // On a position that never opened, of either kind.
    for idle in [flat("idle"), spot("idle")] {
        let fees = vec![penalty(1, 2.0)];
        close(
            explain(&[PositionActivity { fees, ..idle }])
                .unwrap()
                .total(),
            -2.0,
        );
    }
    let refused = |fee| {
        explain(&[PositionActivity {
            fees: vec![fee],
            ..flat("BTC")
        }])
    };
    assert!(matches!(
        refused(penalty(60, 1.0)),
        Err(IntradayPnlError::OutsideWindow { .. })
    ));
    assert!(matches!(
        refused(penalty(1, f64::NAN)),
        Err(IntradayPnlError::InvalidNumber { .. })
    ));
}

#[test]
fn strategies_that_net_within_one_spot_account_sum_to_it() {
    // One buys 2 at 2000; the other sells 0.5 of them at 2100; marked 2200.
    let strategy = |label: &str, held, trade| PositionActivity {
        closing_quantity: held,
        closing_mark: Some(mark(60, 2200.0)),
        fills: vec![trade],
        ..spot(label)
    };
    let buy = fill(5, 2.0, 2000.0, 1.0, None);
    let sell = fill(10, -0.5, 2100.0, 1.0, None);
    let report = explain(&[strategy("long", 2.0, buy), strategy("short", -0.5, sell)]).unwrap();
    let short = &report.positions[1];
    close(short.total, -51.0); // −0.5 × (2200 − 2100) − 1
    close(short.unrealised_change.unwrap(), -50.0);
    close(short.closing_average_entry.unwrap(), 2100.0);

    let account = PositionActivity {
        fills: vec![buy, sell],
        ..strategy("account", 1.5, buy)
    };
    close(explain(&[account]).unwrap().total(), report.total());
}

#[test]
fn the_sequence_orders_a_fill_and_a_transfer_at_one_time() {
    // Holds 1 from 2000. At one time buys 1 at 3000 and sends 1 at 3000.
    let ordered = |fill_at, transfer_at| {
        let mut bought = fill(10, 1.0, 3000.0, 0.0, None);
        bought.sequence = fill_at;
        let mut sent = moved(10, -1.0, 3000.0, None);
        sent.sequence = transfer_at;
        let position = PositionActivity {
            opening_quantity: 1.0,
            closing_quantity: 1.0,
            opening_mark: Some(mark(0, 2500.0)),
            closing_mark: Some(mark(60, 3100.0)),
            opening_average_entry: Some(2000.0),
            fills: vec![bought],
            transfers: vec![sent],
            ..flat("BTC")
        };
        let row = explain(&[position]).unwrap().positions.remove(0);
        close(row.total, 600.0);
        (
            row.unrealised_transferred.unwrap(),
            row.closing_average_entry.unwrap(),
        )
    };
    // Bought first, the size sent leaves at the average, 2500.
    assert_eq!(ordered(1, 2), (500.0, 2500.0));
    assert_eq!(ordered(0, 0), (500.0, 2500.0));
    // Sent first, it leaves at 2000 and the purchase opens again.
    assert_eq!(ordered(2, 1), (1000.0, 3000.0));
}
