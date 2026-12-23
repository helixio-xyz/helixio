//! P&L between two UTC times. Expected figures are worked by hand in the
//! comments or follow from an identity, never from the code under test.

use helixrs::{
    FundingPayment, IntradayPnl, IntradayPnlError, LinearPerpetual, LinearPerpetualTerms,
    MarkFault, MarkPrice, PerpetualActivity, PerpetualError, PerpetualFill, explain_intraday_pnl,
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

fn fill(minute: i64, quantity: f64, price: f64, fee: f64, fair: Option<f64>) -> PerpetualFill {
    PerpetualFill {
        time: at(minute),
        quantity,
        price,
        fee,
        reference_price: fair,
    }
}

fn paid(minute: i64, amount: f64) -> FundingPayment {
    FundingPayment {
        time: at(minute),
        amount,
    }
}

fn flat(label: &str) -> PerpetualActivity {
    PerpetualActivity {
        label: label.into(),
        contract: LinearPerpetual::new(terms("BTC", 1.0)).unwrap(),
        opening_quantity: 0.0,
        closing_quantity: 0.0,
        opening_mark: None,
        closing_mark: None,
        opening_average_entry: None,
        fills: vec![],
        funding: vec![],
    }
}

/// Long 2 from 90, marked 100; sells 0.5 at 104 when fair is 103; marked 110.
fn partial_close() -> PerpetualActivity {
    PerpetualActivity {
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

fn explain(positions: &[PerpetualActivity]) -> Result<IntradayPnl, IntradayPnlError> {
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
    let position = PerpetualActivity {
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
    let first = PerpetualActivity {
        closing_quantity: 2.0,
        closing_mark: Some(mark(20, 105.0)),
        fills: vec![],
        funding: vec![],
        ..partial_close()
    };
    let second = PerpetualActivity {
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

    let early = PerpetualActivity {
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
    let position = PerpetualActivity {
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
    let renamed = explain(&[PerpetualActivity {
        label: "other venue".into(),
        contract: LinearPerpetual::new(terms("AAPL", 1.0)).unwrap(),
        ..partial_close()
    }])
    .unwrap();
    let mut row = renamed.positions[0].clone();
    row.label = "BTC".into();
    assert_eq!(row, base.positions[0]);

    let scaled = explain(&[PerpetualActivity {
        contract: LinearPerpetual::new(terms("BTC", 10.0)).unwrap(),
        ..partial_close()
    }])
    .unwrap();
    // The price lines scale; funding and fees are cash already.
    close(scaled.total(), 170.0 - 1.0);
}

#[test]
fn every_unusable_mark_is_named() {
    let positions = [
        PerpetualActivity {
            opening_mark: None,
            closing_mark: Some(mark(50, 110.0)),
            ..partial_close()
        },
        PerpetualActivity {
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
    let limit = PerpetualActivity {
        closing_mark: Some(mark(55, 110.0)),
        ..partial_close()
    };
    assert!(explain(&[limit]).is_ok());
}

#[test]
fn an_unknown_entry_leaves_the_total() {
    let report = explain(&[PerpetualActivity {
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
    let refused = |p: PerpetualActivity| explain(&[p]).unwrap_err();
    assert!(matches!(
        refused(PerpetualActivity {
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
    let other = PerpetualActivity {
        contract: LinearPerpetual::new(eur).unwrap(),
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
