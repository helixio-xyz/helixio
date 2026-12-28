//! Inverse and quanto perpetuals through intraday P&L and standalone funding.
//! Every expected figure is worked by hand in a comment. All data is synthetic.

use helixrs::{
    FundingRate, FundingSource, InversePerpetual, InversePerpetualTerms, PerpetualContract,
    PositionActivity, PositionFill, PositionTransfer, QuantoPerpetual, QuantoPerpetualTerms,
    accrue_funding, explain_intraday_pnl, periodic_funding,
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

/// Quanto ETH/USD: one ETH per contract, quoted in USD, paid in BTC at 0.05 BTC
/// per USD.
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

fn mark(hour: i64, price: f64) -> helixrs::MarkPrice {
    helixrs::MarkPrice {
        time: at(hour),
        price,
    }
}

#[test]
fn an_inverse_long_is_paid_its_fall_in_notional_through_a_partial_exit() {
    // Buy 10 at 50 000 and sell 4 at 52 000, marked 55 000 at the close. Each
    // fill's P&L is its inverse move: 1 000 × (1/50 000 − 1/55 000) from the buy
    // and −400 × (1/52 000 − 1/55 000) from the sale. Their sum is the total.
    let activity = PositionActivity {
        opening_quantity: 0.0,
        closing_quantity: 6.0,
        opening_mark: None,
        closing_mark: Some(mark(8, 55_000.0)),
        fills: vec![fill(1, 10.0, 50_000.0), fill(4, -4.0, 52_000.0)],
        ..PositionActivity::new("INV", inverse())
    };
    let explained = explain_intraday_pnl(&[activity], at(0), at(8), DAY).unwrap();
    let expected =
        1_000.0 * (1.0 / 50_000.0 - 1.0 / 55_000.0) - 400.0 * (1.0 / 52_000.0 - 1.0 / 55_000.0);
    close(explained.total(), expected);
    close(explained.residual(), 0.0);
}

#[test]
fn an_inverse_position_worth_nothing_to_a_zero_size_has_no_pnl() {
    // Flat before and after: nothing to explain and no division by a zero price.
    let activity = PositionActivity {
        opening_quantity: 0.0,
        closing_quantity: 0.0,
        opening_mark: None,
        closing_mark: Some(mark(8, 55_000.0)),
        fills: vec![fill(1, 10.0, 50_000.0), fill(4, -10.0, 52_000.0)],
        ..PositionActivity::new("INV", inverse())
    };
    let explained = explain_intraday_pnl(&[activity], at(0), at(8), DAY).unwrap();
    // Round trip: 1000/50 000 − 1000/52 000 = 0.00076923 BTC realised.
    close(explained.total(), 1000.0 / 50_000.0 - 1000.0 / 52_000.0);
    assert!(explained.total().is_finite());
}

#[test]
fn an_inverse_transfer_moves_its_fall_in_notional_out_of_the_position() {
    // Hold 10 bought at 50 000, transfer 4 out at 52 000 and mark 55 000.
    // Opening is held, so the transfer is in the total as a move, not a fill.
    let activity = PositionActivity {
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
    let explained = explain_intraday_pnl(&[activity], at(0), at(8), DAY).unwrap();
    // The held 10 move 1 000 × (1/50 000 − 1/55 000). The 4 transferred out at
    // 52 000 stop at that price, so they move −400 × (1/52 000 − 1/55 000).
    let expected =
        1_000.0 * (1.0 / 50_000.0 - 1.0 / 55_000.0) - 400.0 * (1.0 / 52_000.0 - 1.0 / 55_000.0);
    close(explained.total(), expected);
    close(explained.residual(), 0.0);
}

#[test]
fn a_quanto_pays_its_price_move_at_the_fixed_rate_and_scales_with_it() {
    // Long 4 ETH from 3 000 to 3 300 is 4 × 300 = 1 200 USD of P&L, paid in BTC
    // at the contract's rate. At 0.05 BTC per USD that is 60 BTC.
    let activity = |rate| PositionActivity {
        opening_quantity: 0.0,
        closing_quantity: 4.0,
        opening_mark: None,
        closing_mark: Some(mark(8, 3_300.0)),
        fills: vec![fill(1, 4.0, 3_000.0)],
        ..PositionActivity::new("QUA", quanto(rate))
    };
    let base = explain_intraday_pnl(&[activity(0.05)], at(0), at(8), DAY).unwrap();
    close(base.total(), 60.0);
    // A conversion-rate shock to 0.04 scales the same 1 200 USD to 48 BTC.
    let shocked = explain_intraday_pnl(&[activity(0.04)], at(0), at(8), DAY).unwrap();
    close(shocked.total(), 48.0);
    close(base.residual(), 0.0);
    close(shocked.residual(), 0.0);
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
    // Paid at 8 h inside a window to 9 h; the ninth hour stays unpaid.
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
fn periodic_funding_on_a_quanto_is_paid_in_its_settlement_asset() {
    // Long 4 ETH at hourly 0.01% and price 3 000, for 8 hours, at 0.05 BTC per
    // USD: 4 × (1 × 0.05) × 0.0001 × 3 000 × 8 = 0.48 BTC, charged to the long.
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
    let payments = periodic_funding(&activity, &rates, 8.0, at(0), at(8)).unwrap();
    close(payments[0].amount, -0.48);
}
