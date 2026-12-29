//! Inverse and quanto perpetuals through intraday P&L, a perpetual ledger and
//! standalone funding. Every expected figure is worked by hand in a comment,
//! and the ledger is replayed on the same events. All data is synthetic.

use helixrs::{
    FundingRate, FundingSource, InversePerpetual, InversePerpetualTerms, LedgerBalance,
    LedgerEvent, LedgerEventKind, MarkPrice, PerpetualContract, PerpetualLedger, PositionActivity,
    PositionFill, PositionTransfer, QuantoPerpetual, QuantoPerpetualTerms, accrue_funding,
    explain_intraday_pnl, periodic_funding,
};
use jiff::{SignedDuration, Timestamp};

const DAY: SignedDuration = SignedDuration::from_hours(24);

fn at(hour: i64) -> Timestamp {
    "2026-12-23T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_hours(hour)
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "{a} is not {b}");
}

/// Inverse BTC/USD: 100 USD of notional per contract, paid in BTC.
fn inverse() -> PerpetualContract {
    InversePerpetual::new(InversePerpetualTerms {
        underlying: "BTC".into(),
        quote: "USD".into(),
        multiplier: 100.0,
        quantity_increment: None,
    })
    .unwrap()
    .into()
}

/// Quanto ETH/USD: one ETH per contract, quoted in USD, paid in BTC at
/// `conversion_rate` BTC per USD, which the contract fixes.
fn quanto(conversion_rate: f64) -> PerpetualContract {
    QuantoPerpetual::new(QuantoPerpetualTerms {
        underlying: "ETH".into(),
        quote: "USD".into(),
        settlement: "BTC".into(),
        multiplier: 1.0,
        conversion_rate,
        quantity_increment: None,
    })
    .unwrap()
    .into()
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

fn mark(hour: i64, price: f64) -> MarkPrice {
    MarkPrice {
        time: at(hour),
        price,
    }
}

/// The ledger holding the same fills, replayed to `end` with no funding.
fn ledger_of(contract: &PerpetualContract, fills: &[PositionFill], end: i64) -> PerpetualLedger {
    let events: Vec<LedgerEvent> = fills
        .iter()
        .enumerate()
        .map(|(i, f)| LedgerEvent {
            id: format!("fill-{i}"),
            time: f.time,
            sequence: 0,
            settlement_price: None,
            kind: LedgerEventKind::Trade {
                quantity: f.quantity,
                price: f.price,
                fee: 0.0,
            },
        })
        .collect();
    PerpetualLedger::new(contract.clone(), at(0), LedgerBalance::default())
        .unwrap()
        .replay(&events, None, at(end))
        .unwrap()
}

/// A position from `opening` through `fills` to `closing`, marked at `closing_price`.
fn activity(
    contract: PerpetualContract,
    opening: f64,
    fills: Vec<PositionFill>,
    closing_price: f64,
) -> PositionActivity {
    let closing = opening + fills.iter().map(|f| f.quantity).sum::<f64>();
    PositionActivity {
        opening_quantity: opening,
        closing_quantity: closing,
        opening_mark: (opening != 0.0).then(|| mark(0, 50_000.0)),
        closing_mark: Some(mark(8, closing_price)),
        fills,
        ..PositionActivity::new("POS", contract)
    }
}

#[test]
fn an_inverse_long_through_a_partial_exit_matches_the_ledger() {
    // Buy 10 at 50 000 and sell 4 at 52 000, marked 55 000 at the close. Each
    // fill's P&L is its inverse move: 1 000 × (1/50 000 − 1/55 000) from the buy
    // and −400 × (1/52 000 − 1/55 000) from the sale.
    let fills = vec![fill(1, 10.0, 50_000.0), fill(4, -4.0, 52_000.0)];
    let position = activity(inverse(), 0.0, fills.clone(), 55_000.0);
    let explained = explain_intraday_pnl(&[position], at(0), at(8), DAY).unwrap();
    let expected =
        1_000.0 * (1.0 / 50_000.0 - 1.0 / 55_000.0) - 400.0 * (1.0 / 52_000.0 - 1.0 / 55_000.0);
    close(explained.total(), expected);
    close(explained.residual(), 0.0);

    // The ledger realises the sale and holds the rest at its average entry.
    let ledger = ledger_of(&inverse(), &fills, 8);
    let by_ledger = ledger.balance().realised + ledger.unrealised(55_000.0);
    close(by_ledger, explained.total());
}

#[test]
fn an_inverse_short_through_a_partial_exit_matches_the_ledger() {
    // Sell 10 at 50 000 and buy back 4 at 48 000, marked 45 000 at the close.
    // The short gains as the price falls: 1 000 × (1/45 000 − 1/50 000) from
    // the sale, and −400 × (1/45 000 − 1/48 000) from the buy-back: 1/450 − 1/1800
    // = 1/600 BTC.
    let fills = vec![fill(1, -10.0, 50_000.0), fill(4, 4.0, 48_000.0)];
    let position = activity(inverse(), 0.0, fills.clone(), 45_000.0);
    let explained = explain_intraday_pnl(&[position], at(0), at(8), DAY).unwrap();
    close(explained.total(), 1.0 / 600.0);
    close(explained.residual(), 0.0);

    let ledger = ledger_of(&inverse(), &fills, 8);
    close(
        ledger.balance().realised + ledger.unrealised(45_000.0),
        explained.total(),
    );
}

#[test]
fn a_round_trip_at_the_same_size_realises_its_inverse_move() {
    // A round trip at the same size, flat at the end: the realised inverse move
    // is 1 000 × (1/50 000 − 1/52 000). Nothing is valued at the zero price of
    // a flat position, which would be 0/0.
    let fills = vec![fill(1, 10.0, 50_000.0), fill(4, -10.0, 52_000.0)];
    let position = PositionActivity {
        closing_mark: None,
        ..activity(inverse(), 0.0, fills, 52_000.0)
    };
    let explained = explain_intraday_pnl(&[position], at(0), at(8), DAY).unwrap();
    close(
        explained.total(),
        1_000.0 * (1.0 / 50_000.0 - 1.0 / 52_000.0),
    );
    assert!(explained.total().is_finite());
}

#[test]
fn an_inverse_transfer_moves_its_fall_in_notional_out_of_the_position() {
    // The held 10 move 1 000 × (1/50 000 − 1/55 000). The 4 transferred out at
    // 52 000 stop at that price, so they move −400 × (1/52 000 − 1/55 000).
    let position = PositionActivity {
        opening_quantity: 10.0,
        closing_quantity: 6.0,
        opening_mark: Some(mark(0, 50_000.0)),
        closing_mark: Some(mark(8, 55_000.0)),
        opening_average_entry: Some(50_000.0),
        transfers: vec![PositionTransfer {
            time: at(4),
            quantity: -4.0,
            price: 52_000.0,
            average_entry: None,
            sequence: 0,
        }],
        ..PositionActivity::new("INV", inverse())
    };
    let explained = explain_intraday_pnl(&[position], at(0), at(8), DAY).unwrap();
    let expected =
        1_000.0 * (1.0 / 50_000.0 - 1.0 / 55_000.0) - 400.0 * (1.0 / 52_000.0 - 1.0 / 55_000.0);
    close(explained.total(), expected);
    close(explained.residual(), 0.0);
}

#[test]
fn an_inverse_conversion_shock_moves_the_open_position_with_the_contract_price() {
    // The contract's price is the BTC/USD rate, so an open position's P&L in
    // BTC moves with the rate, not only its USD value. The short still holds 6
    // contracts. Marked at 45 000 its P&L is 1/600 BTC, worth 75 USD. Marked at
    // 40 000 it is 1 000 × (1/40 000 − 1/50 000) − 400 × (1/40 000 − 1/48 000)
    // = 1/300 BTC, worth 133.33 USD. The short's gain rises as the price falls.
    let fills = vec![fill(1, -10.0, 50_000.0), fill(4, 4.0, 48_000.0)];

    let at_45 = activity(inverse(), 0.0, fills.clone(), 45_000.0);
    let explained_45 = explain_intraday_pnl(&[at_45], at(0), at(8), DAY).unwrap();
    close(explained_45.total(), 1.0 / 600.0);
    close(explained_45.total() * 45_000.0, 75.0);
    let ledger_45 = ledger_of(&inverse(), &fills, 8);
    close(
        ledger_45.balance().realised + ledger_45.unrealised(45_000.0),
        explained_45.total(),
    );

    let at_40 = activity(inverse(), 0.0, fills.clone(), 40_000.0);
    let explained_40 = explain_intraday_pnl(&[at_40], at(0), at(8), DAY).unwrap();
    close(explained_40.total(), 1.0 / 300.0);
    close(explained_40.total() * 40_000.0, 400.0 / 3.0);
    close(explained_40.residual(), 0.0);
    let ledger_40 = ledger_of(&inverse(), &fills, 8);
    close(
        ledger_40.balance().realised + ledger_40.unrealised(40_000.0),
        explained_40.total(),
    );
}

#[test]
fn a_quanto_long_through_a_partial_exit_matches_the_ledger() {
    // Buy 4 ETH at 3 000 and sell 1 at 3 200, marked 3 300 at the close, at
    // 0.05 BTC per USD. The buy earns 4 × 300 × 0.05 = 60 BTC and the sale
    // gives back 1 × 100 × 0.05 = 5 BTC: 55 BTC in all.
    let fills = vec![fill(1, 4.0, 3_000.0), fill(4, -1.0, 3_200.0)];
    let position = activity(quanto(0.05), 0.0, fills.clone(), 3_300.0);
    let explained = explain_intraday_pnl(&[position], at(0), at(8), DAY).unwrap();
    close(explained.total(), 55.0);
    close(explained.residual(), 0.0);

    // The ledger realises 1 × 200 × 0.05 = 10 BTC on the sale and holds 3 at
    // 3 000: 3 × 300 × 0.05 = 45 BTC unrealised.
    let ledger = ledger_of(&quanto(0.05), &fills, 8);
    close(
        ledger.balance().realised + ledger.unrealised(3_300.0),
        explained.total(),
    );
}

#[test]
fn a_quanto_short_loses_its_price_move_at_the_fixed_rate() {
    // Sell 4 ETH at 3 000 and mark 3 300: −4 × 300 × 0.05 = −60 BTC.
    let fills = vec![fill(1, -4.0, 3_000.0)];
    let position = activity(quanto(0.05), 0.0, fills.clone(), 3_300.0);
    let explained = explain_intraday_pnl(&[position], at(0), at(8), DAY).unwrap();
    close(explained.total(), -60.0);

    let ledger = ledger_of(&quanto(0.05), &fills, 8);
    close(ledger.unrealised(3_300.0), -60.0);
}

#[test]
fn a_quanto_conversion_shock_moves_the_usd_value_and_not_the_btc_pnl() {
    // The quanto's rate is fixed by the contract, so its 60 BTC of P&L does not
    // change with the market BTC/USD rate S. Only its USD value does: 60 × S,
    // which is 3 600 000 USD at 60 000 and 3 000 000 USD at 50 000.
    let fills = vec![fill(1, 4.0, 3_000.0)];
    let position = activity(quanto(0.05), 0.0, fills, 3_300.0);
    let explained = explain_intraday_pnl(&[position], at(0), at(8), DAY).unwrap();
    let btc = explained.total();
    close(btc, 60.0);
    close(btc * 60_000.0, 3_600_000.0);
    close(btc * 50_000.0, 3_000_000.0);
}

#[test]
fn periodic_funding_on_an_inverse_long_is_charged_on_the_reciprocal_price() {
    // Long 10 at hourly 0.01% and price 50 000, paid once after 8 hours:
    // 10 × 100 × 0.0001 × (1/50 000) × 8 = 0.000016 BTC, charged to the long.
    let activity = PositionActivity {
        opening_quantity: 10.0,
        closing_quantity: 10.0,
        ..PositionActivity::new("INV", inverse())
    };
    let rates = [FundingRate {
        time: at(0),
        hourly_rate: 0.0001,
        price: 50_000.0,
    }];
    let payments = periodic_funding(&activity, &rates, 8.0, at(0), at(8)).unwrap();
    assert_eq!(payments.len(), 1);
    close(payments[0].amount, -0.000_016);
}

#[test]
fn accrued_funding_on_an_inverse_long_agrees_with_periodic_funding() {
    // The same 8 hours and rate, accrued continuously, pays the same 0.000016 BTC.
    // The ninth hour is accrued but not paid.
    let activity = PositionActivity {
        opening_quantity: 10.0,
        closing_quantity: 10.0,
        ..PositionActivity::new("INV", inverse())
    };
    let rates = [FundingRate {
        time: at(0),
        hourly_rate: 0.0001,
        price: 50_000.0,
    }];
    let accrual = accrue_funding(
        &activity,
        FundingSource::Rates {
            rates: &rates,
            max_age: DAY,
        },
        &[at(8)],
        0.0,
        at(0),
        at(9),
    )
    .unwrap();
    close(accrual.paid(), -0.000_016);
}

#[test]
fn accrued_funding_on_a_quanto_is_paid_in_its_settlement_asset() {
    // Long 4 ETH at hourly 0.01% and price 3 000, paid after 8 hours, at 0.05
    // BTC per USD: 4 × (1 × 0.05) × 0.0001 × 3 000 × 8 = 0.48 BTC, charged to
    // the long. The ninth hour is accrued but not paid.
    let activity = PositionActivity {
        opening_quantity: 4.0,
        closing_quantity: 4.0,
        ..PositionActivity::new("QUA", quanto(0.05))
    };
    let rates = [FundingRate {
        time: at(0),
        hourly_rate: 0.0001,
        price: 3_000.0,
    }];
    let accrual = accrue_funding(
        &activity,
        FundingSource::Rates {
            rates: &rates,
            max_age: DAY,
        },
        &[at(8)],
        0.0,
        at(0),
        at(9),
    )
    .unwrap();
    close(accrual.paid(), -0.48);
}

#[test]
fn periodic_funding_on_a_quanto_short_is_paid_to_the_short() {
    // Short 4 ETH at the same rate and price: the short is paid 0.48 BTC.
    let activity = PositionActivity {
        opening_quantity: -4.0,
        closing_quantity: -4.0,
        ..PositionActivity::new("QUA", quanto(0.05))
    };
    let rates = [FundingRate {
        time: at(0),
        hourly_rate: 0.0001,
        price: 3_000.0,
    }];
    let payments = periodic_funding(&activity, &rates, 8.0, at(0), at(8)).unwrap();
    close(payments[0].amount, 0.48);
}

/// The ledger holding `quantity` opened at hour 0 at `price`, settled at hour 8
/// at the same price, and replayed to hour 9 with funding accrued from `rates`.
fn funding_ledger(
    contract: &PerpetualContract,
    quantity: f64,
    price: f64,
    rates: &[FundingRate],
) -> PerpetualLedger {
    let events = vec![
        LedgerEvent {
            id: "open".into(),
            time: at(0),
            sequence: 0,
            settlement_price: None,
            kind: LedgerEventKind::Trade {
                quantity,
                price,
                fee: 0.0,
            },
        },
        LedgerEvent {
            id: "settle".into(),
            time: at(8),
            sequence: 0,
            settlement_price: Some(price),
            kind: LedgerEventKind::Settlement,
        },
    ];
    PerpetualLedger::new(contract.clone(), at(0), LedgerBalance::default())
        .unwrap()
        .replay(
            &events,
            Some(FundingSource::Rates {
                rates,
                max_age: DAY,
            }),
            at(9),
        )
        .unwrap()
}

#[test]
fn funding_on_inverse_and_quanto_perpetuals_agrees_with_the_ledger_long_and_short() {
    // Eight hours at hourly 0.01%, settled after hour 8, and the ninth hour
    // accrued but not paid. The long pays and the short is paid.
    // Inverse 10 contracts at 50 000: 10 × 100 × 0.0001 × (1/50 000) = 0.000002 BTC
    // per hour, so 0.000016 BTC over eight hours.
    // Quanto 4 ETH at 3 000 and 0.05 BTC per USD: 4 × 0.05 × 0.0001 × 3 000 =
    // 0.06 BTC per hour, so 0.48 BTC over eight hours.
    let cases = [
        (inverse(), 10.0, 50_000.0, -0.000_016, -0.000_002),
        (inverse(), -10.0, 50_000.0, 0.000_016, 0.000_002),
        (quanto(0.05), 4.0, 3_000.0, -0.48, -0.06),
        (quanto(0.05), -4.0, 3_000.0, 0.48, 0.06),
    ];
    for (contract, quantity, price, settled, pending) in cases {
        let rates = [FundingRate {
            time: at(0),
            hourly_rate: 0.0001,
            price,
        }];
        let activity = PositionActivity {
            opening_quantity: quantity,
            closing_quantity: quantity,
            ..PositionActivity::new("FUN", contract.clone())
        };

        let periodic: f64 = periodic_funding(&activity, &rates, 8.0, at(0), at(8))
            .unwrap()
            .iter()
            .map(|p| p.amount)
            .sum();
        close(periodic, settled);

        let accrual = accrue_funding(
            &activity,
            FundingSource::Rates {
                rates: &rates,
                max_age: DAY,
            },
            &[at(8)],
            0.0,
            at(0),
            at(9),
        )
        .unwrap();
        close(accrual.paid(), settled);

        let ledger = funding_ledger(&contract, quantity, price, &rates);
        close(ledger.balance().funding_settled, settled);
        close(ledger.balance().pending_funding, pending);
        close(ledger.balance().funding_settled, periodic);
    }
}
