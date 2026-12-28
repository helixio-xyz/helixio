//! Options between two UTC times. Expected figures are worked by hand, or come
//! from closed-form Black-76 derivatives computed apart from this crate, in
//! Python with `math.erfc`.

use helixrs::{
    IntradayPnl, IntradayPnlError, LinearPerpetual, LinearPerpetualTerms, ListedOption,
    ListedOptionTerms, MarkFault, MarkPrice, OptionKind, OptionMarket, OptionSettlement,
    PositionActivity, PositionFill, PositionTransfer, explain_intraday_pnl,
};
use jiff::{SignedDuration, Timestamp};

const FRESH: SignedDuration = SignedDuration::from_mins(5);

/// Hours after the option's last midnight. It expires at 8.
fn at(hour: i64) -> Timestamp {
    "2026-12-25T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_hours(hour)
}

fn option(kind: OptionKind, multiplier: f64) -> ListedOption {
    ListedOption::new(ListedOptionTerms {
        underlying: "SYN".into(),
        quote: "USDC".into(),
        strike: 100.0,
        expiry: at(8),
        kind,
        multiplier,
    })
    .unwrap()
}

fn mark(hour: i64, price: f64) -> MarkPrice {
    MarkPrice {
        time: at(hour),
        price,
    }
}

fn market(hour: i64, forward: f64, vol: f64, discount: f64) -> OptionMarket {
    OptionMarket {
        time: at(hour),
        forward,
        vol,
        discount,
    }
}

fn fill(hour: i64, quantity: f64, price: f64) -> PositionFill {
    PositionFill {
        time: at(hour),
        quantity,
        price,
        fee: 0.0,
        base_fee: 0.0,
        reference_price: None,
        sequence: 0,
    }
}

fn settled(hour: i64, quantity: f64, price: f64) -> OptionSettlement {
    OptionSettlement {
        time: at(hour),
        quantity,
        price,
    }
}

fn flat() -> PositionActivity {
    PositionActivity::new("call", option(OptionKind::Call, 1.0))
}

/// Long 2 calls from 3, marked 4 at midnight, settled at 7 on expiry.
fn exercised() -> PositionActivity {
    PositionActivity {
        opening_quantity: 2.0,
        opening_mark: Some(mark(0, 4.0)),
        opening_average_entry: Some(3.0),
        settlement: Some(settled(8, -2.0, 7.0)),
        ..flat()
    }
}

fn explain(
    position: &PositionActivity,
    start: i64,
    end: i64,
) -> Result<IntradayPnl, IntradayPnlError> {
    explain_intraday_pnl(std::slice::from_ref(position), at(start), at(end), FRESH)
}

fn faults(result: Result<IntradayPnl, IntradayPnlError>) -> Vec<MarkFault> {
    match result {
        Err(IntradayPnlError::Marks(problems)) => problems.into_iter().map(|p| p.fault).collect(),
        other => panic!("expected unusable marks, got {other:?}"),
    }
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

#[test]
fn a_settlement_pays_the_whole_holding_once() {
    let mut position = exercised();
    position.contract = option(OptionKind::Call, 10.0).into();
    let report = explain(&position, 0, 9).unwrap();
    let row = &report.positions[0];
    close(row.settlement_cash, 140.0); // 2 × 10 × 7
    close(row.total, 60.0); // 140 − 2 × 10 × 4
    close(row.opening_move, 60.0);
    close(row.residual, 0.0);
    close(row.realised.unwrap(), 80.0); // 2 × 10 × (7 − 3)
    close(row.unrealised_change.unwrap(), -20.0);
    assert_eq!(row.closing_average_entry, None);
}

#[test]
fn a_worthless_expiry_loses_what_the_mark_held() {
    // A writer keeps the premium: short 3 at 1.5, marked 0.5, settled at zero.
    let position = PositionActivity {
        opening_quantity: -3.0,
        opening_mark: Some(mark(0, 0.5)),
        opening_average_entry: Some(1.5),
        settlement: Some(settled(8, 3.0, 0.0)),
        ..flat()
    };
    let row = explain(&position, 0, 9).unwrap().positions.remove(0);
    close(row.total, 1.5);
    close(row.realised.unwrap(), 4.5);
    close(row.settlement_cash, 0.0);
    assert!(row.settlement_cash.is_sign_positive());
}

#[test]
fn an_option_keeps_its_value_until_it_expires_and_windows_add_up() {
    let whole = explain(&exercised(), 0, 9).unwrap().total();
    // Hour by hour. At 8 it is still held at its mark, and settles after.
    let marks = [4.0, 4.5, 3.0, 5.0, 6.0, 5.5, 6.5, 6.0, 6.8];
    let mut sum = 0.0;
    for (hour, pair) in (0..).zip(marks.windows(2)) {
        let position = PositionActivity {
            closing_quantity: 2.0,
            opening_mark: Some(mark(hour, pair[0])),
            closing_mark: Some(mark(hour + 1, pair[1])),
            settlement: None,
            ..exercised()
        };
        sum += explain(&position, hour, hour + 1).unwrap().total();
    }
    let last = PositionActivity {
        opening_mark: Some(mark(8, 6.8)),
        ..exercised()
    };
    let last = explain(&last, 8, 9).unwrap().total();
    close(last, 0.4); // 2 × (7 − 6.8)
    close(sum + last, whole);
}

#[test]
fn an_expired_option_without_a_settlement_has_no_value() {
    let held = PositionActivity {
        closing_quantity: 2.0,
        closing_mark: Some(mark(9, 7.0)),
        settlement: None,
        ..exercised()
    };
    assert_eq!(
        faults(explain(&held, 0, 9)),
        [MarkFault::Unsettled { expiry: at(8) }]
    );
    let late = PositionActivity {
        opening_mark: Some(mark(9, 7.0)),
        settlement: Some(settled(9, -2.0, 7.0)),
        ..exercised()
    };
    assert_eq!(
        faults(explain(&late, 9, 10)),
        [MarkFault::Unsettled { expiry: at(8) }]
    );
}

#[test]
fn a_round_trip_and_a_fill_at_expiry_show_their_pnl() {
    // Buys 1 at 2 and sells it at 5: no mark is needed.
    let traded = PositionActivity {
        fills: vec![fill(1, 1.0, 2.0), fill(3, -1.0, 5.0)],
        ..flat()
    };
    let row = explain(&traded, 0, 9).unwrap().positions.remove(0);
    close(row.total, 3.0);
    close(row.realised.unwrap(), 3.0);

    // Bought at the moment of expiry, then settled: the fill comes first.
    let last_moment = PositionActivity {
        fills: vec![PositionFill {
            sequence: 9,
            ..fill(8, 1.0, 6.0)
        }],
        settlement: Some(settled(8, -3.0, 7.0)),
        ..exercised()
    };
    let row = explain(&last_moment, 0, 9).unwrap().positions.remove(0);
    close(row.total, 7.0); // 2 × 3 + 1
    close(row.realised.unwrap(), 9.0); // 2 × 4 + 1
}

#[test]
fn an_opening_move_splits_as_the_closed_forms_do() {
    // 3 calls 32 hours from expiry, over one hour, with every input moving.
    let position = PositionActivity {
        opening_quantity: 3.0,
        closing_quantity: 3.0,
        opening_mark: Some(mark(-24, 2.1)),
        closing_mark: Some(mark(-23, 3.4)),
        opening_market: Some(market(-24, 101.0, 0.6, 0.999)),
        closing_market: Some(market(-23, 103.0, 0.65, 0.9992)),
        ..flat()
    };
    let report = explain(&position, -24, -23).unwrap();
    let row = &report.positions[0];
    let split = row.option_move.unwrap();
    close(split.theta, -0.066_039_631_803);
    close(split.delta, 3.686_639_735_087);
    close(split.gamma, 0.625_533_467_911);
    close(split.vega, 0.349_647_501_707);
    close(split.volga, 0.001_092_056_818);
    close(split.cross, -0.045_624_900_464);
    close(split.discounting, 0.001_204_953_326);
    close(split.higher_order, -0.073_717_757_670);
    close(split.model_move, 4.478_735_424_913);
    close(split.opening_model_price, 2.006_247_287_478);
    close(split.closing_model_price, 3.499_159_095_783);
    // The total is from marks; the model only explains it.
    close(row.total, 3.9);
    close(split.model_move + split.basis_move, row.opening_move);
    assert_eq!(report.option_records().len(), 1);
}

#[test]
fn a_move_into_expiry_ends_at_intrinsic_value() {
    // 2 written puts over their last 8 hours. The last volatility is not read.
    let position = PositionActivity {
        contract: option(OptionKind::Put, 1.0).into(),
        opening_quantity: -2.0,
        opening_mark: Some(mark(0, 2.3)),
        settlement: Some(settled(9, 2.0, 5.0)),
        opening_market: Some(market(0, 98.0, 0.8, 1.0)),
        closing_market: Some(market(8, 95.0, 0.5, 1.0)),
        ..flat()
    };
    let row = explain(&position, 0, 10).unwrap().positions.remove(0);
    let split = row.option_move.unwrap();
    close(split.theta, 0.540_075_988_975);
    close(split.delta, -4.769_441_954_616);
    close(split.gamma, -1.079_595_236_367);
    close(split.vega, 0.0);
    close(split.volga, 0.0);
    close(split.cross, -0.722_790_661_277);
    close(split.higher_order, 0.571_827_852_260);
    close(split.closing_model_price, 5.0);
    close(split.basis_move, 2.0 * (2.3 - 2.270_037_994_487));
    close(row.total, -5.4); // −2 × (5 − 2.3)
}

#[test]
fn a_move_that_starts_at_expiry_is_all_delta() {
    let position = PositionActivity {
        opening_mark: Some(mark(8, 6.0)),
        opening_market: Some(market(8, 106.0, 0.5, 1.0)),
        closing_market: Some(market(8, 107.0, 0.5, 1.0)),
        ..exercised()
    };
    let split = explain(&position, 8, 9).unwrap().positions[0]
        .option_move
        .unwrap();
    close(split.delta, 2.0);
    close(split.model_move, 2.0);
    for part in [split.theta, split.gamma, split.vega, split.cross] {
        close(part, 0.0);
    }
}

#[test]
fn a_position_sold_inside_the_window_is_explained_to_the_sale() {
    let position = |market_hour| PositionActivity {
        settlement: None,
        fills: vec![fill(3, -2.0, 6.0)],
        opening_market: Some(market(0, 104.0, 0.5, 1.0)),
        closing_market: Some(market(market_hour, 106.0, 0.5, 1.0)),
        ..exercised()
    };
    let row = explain(&position(3), 0, 9).unwrap().positions.remove(0);
    let split = row.option_move.unwrap();
    let expected = option(OptionKind::Call, 1.0)
        .model_price(&market(3, 106.0, 0.5, 1.0), at(3))
        .unwrap();
    close(split.closing_model_price, expected);
    close(split.model_move + split.basis_move, 4.0);
    assert_eq!(
        faults(explain(&position(4), 0, 9)),
        [MarkFault::MarketAfterValuation { observed: at(4) }]
    );
}

#[test]
fn an_unusable_market_is_named_and_an_absent_pair_is_not() {
    let with = |opening_market, closing_market| PositionActivity {
        opening_market,
        closing_market,
        ..exercised()
    };
    let absent = explain(&with(None, None), 0, 9).unwrap();
    assert_eq!(absent.positions[0].option_move, None);
    assert_eq!(absent.option_records().len(), 0);
    let good = Some(market(0, 104.0, 0.5, 1.0));
    assert_eq!(
        faults(explain(&with(good, None), 0, 9)),
        [MarkFault::MarketMissing]
    );
    assert_eq!(
        faults(explain(&with(good, Some(market(7, 107.0, 0.5, 1.0))), 0, 9)),
        [MarkFault::MarketStale {
            age: SignedDuration::from_hours(1)
        }]
    );
    assert!(matches!(
        explain(&with(good, Some(market(8, -1.0, 0.5, 1.0))), 0, 9),
        Err(IntradayPnlError::Market { .. })
    ));
}

#[test]
fn events_on_the_wrong_side_of_expiry_are_refused() {
    let wrong = |position: PositionActivity| {
        assert!(matches!(
            explain(&position, 0, 10),
            Err(IntradayPnlError::WrongSideOfExpiry { .. })
        ));
    };
    wrong(PositionActivity {
        settlement: Some(settled(7, -2.0, 7.0)),
        ..exercised()
    });
    wrong(PositionActivity {
        fills: vec![fill(9, 1.0, 7.0)],
        settlement: Some(settled(9, -3.0, 7.0)),
        ..exercised()
    });
    wrong(PositionActivity {
        transfers: vec![PositionTransfer {
            time: at(9),
            quantity: -1.0,
            price: 7.0,
            average_entry: None,
            sequence: 0,
        }],
        settlement: Some(settled(9, -1.0, 7.0)),
        ..exercised()
    });
}

#[test]
fn a_settlement_must_close_the_whole_holding_of_an_option() {
    assert!(matches!(
        explain(
            &PositionActivity {
                closing_quantity: 1.0,
                closing_mark: Some(mark(8, 7.0)),
                settlement: Some(settled(8, -1.0, 7.0)),
                ..exercised()
            },
            0,
            9
        ),
        Err(IntradayPnlError::Unreconciled { .. })
    ));
    let perpetual = LinearPerpetual::new(LinearPerpetualTerms {
        underlying: "SYN".into(),
        quote: "USDC".into(),
        settlement: "USDC".into(),
        multiplier: 1.0,
        quantity_increment: None,
    })
    .unwrap();
    for refused in [
        PositionActivity {
            settlement: Some(settled(8, 0.0, 7.0)),
            ..PositionActivity::new("perpetual", perpetual.clone())
        },
        PositionActivity {
            opening_market: Some(market(0, 100.0, 0.5, 1.0)),
            ..PositionActivity::new("perpetual", perpetual)
        },
    ] {
        assert!(matches!(
            explain(&refused, 0, 9),
            Err(IntradayPnlError::NotForContract { .. })
        ));
    }
}

#[test]
fn an_option_refuses_terms_and_times_it_cannot_price() {
    let terms = option(OptionKind::Call, 1.0).terms().clone();
    for bad in [
        ListedOptionTerms {
            strike: 0.0,
            ..terms.clone()
        },
        ListedOptionTerms {
            multiplier: f64::NAN,
            ..terms.clone()
        },
        ListedOptionTerms {
            quote: " ".into(),
            ..terms
        },
    ] {
        assert!(ListedOption::new(bad).is_err());
    }
    let call = option(OptionKind::Call, 1.0);
    let quoted = market(8, 104.0, 0.5, 0.5);
    close(call.model_price(&quoted, at(8)).unwrap(), 2.0); // 0.5 × 4
    assert!(call.model_price(&quoted, at(9)).is_err());
    close(call.expiry_years(at(-16)), 1.0 / 365.0);
}

#[test]
fn a_fixing_at_expiry_is_visible_before_the_fill_and_settlement() {
    let fixing = |hour, revision, value| helixrs::IntradayFixing {
        series: "SYN call settlement".into(),
        source: "oracle".into(),
        effective_at: at(8),
        published_at: at(hour),
        revision,
        value,
        confidence: None,
    };
    let history = helixrs::IntradayFixings::new(vec![fixing(8, 0, 7.), fixing(9, 1, 8.)]).unwrap();
    for (cutoff, expected) in [(8, 7.), (9, 10.), (8, 7.)] {
        let price = history
            .at(at(8), at(cutoff), None, false)
            .unwrap()
            .unwrap()
            .value;
        let position = PositionActivity {
            fills: vec![fill(8, 1., 6.)],
            settlement: Some(settled(8, -3., price)),
            ..exercised()
        };
        // Two marked at four and one bought at six, then all three settle.
        close(
            explain(&position, 0, 9).unwrap().positions[0].total,
            expected,
        );
    }
}
