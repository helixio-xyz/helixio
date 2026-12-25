//! Funding rates, accruals and payments. Expected figures are worked by hand in
//! the comments or follow from an identity, never from the code under test.

use helixrs::{
    FundingAccrual, FundingError, FundingIndex, FundingPolicy, FundingRate, FundingSource,
    IntradayPnlError, LinearPerpetual, LinearPerpetualTerms, PositionActivity, PositionFill,
    SpotPair, accrue_funding, explain_intraday_pnl, funding_premium, periodic_funding,
};
use jiff::{SignedDuration, Timestamp};

fn at(minute: i64) -> Timestamp {
    "2026-12-23T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_mins(minute)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-12, "{a} is not {b}");
}

const DAY: SignedDuration = SignedDuration::from_hours(24);

fn policy() -> FundingPolicy {
    FundingPolicy {
        convergence_hours: 8.0,
        interest_rate: 0.000_01,
        interest_bound: 0.000_05,
        min_rate: Some(-0.002),
        max_rate: Some(0.001),
    }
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

fn holding(opening: f64, trades: &[(i64, f64)]) -> PositionActivity {
    PositionActivity {
        opening_quantity: opening,
        closing_quantity: opening + trades.iter().map(|t| t.1).sum::<f64>(),
        fills: trades
            .iter()
            .map(|&(minute, quantity)| PositionFill {
                time: at(minute),
                quantity,
                price: 100.0,
                fee: 0.0,
                base_fee: 0.0,
                reference_price: None,
                sequence: 0,
            })
            .collect(),
        ..PositionActivity::new("SYN", contract(1.0))
    }
}

fn rate(minute: i64, hourly_rate: f64, price: f64) -> FundingRate {
    FundingRate {
        time: at(minute),
        hourly_rate,
        price,
    }
}

fn accrue(
    activity: &PositionActivity,
    rates: &[FundingRate],
    settlements: &[i64],
    opening: f64,
    window: (i64, i64),
) -> Result<FundingAccrual, FundingError> {
    let settlements: Vec<_> = settlements.iter().map(|&m| at(m)).collect();
    let source = FundingSource::Rates {
        rates,
        max_age: DAY,
    };
    accrue_funding(
        activity,
        source,
        &settlements,
        opening,
        at(window.0),
        at(window.1),
    )
}

#[test]
fn the_premium_is_measured_from_the_impact_prices() {
    close(funding_premium(101.0, 102.0, 100.0).unwrap(), 0.01);
    close(funding_premium(97.0, 98.0, 100.0).unwrap(), -0.02);
    // The price is between the two, so there is no premium.
    assert_eq!(funding_premium(99.0, 101.0, 100.0), Ok(0.0));
    assert!(matches!(
        funding_premium(101.0, 99.0, 100.0),
        Err(FundingError::CrossedImpact { .. })
    ));
    assert!(funding_premium(99.0, 101.0, 0.0).is_err());
}

#[test]
fn the_rate_adds_a_bounded_interest_part_and_is_capped() {
    for (premium, hourly) in [
        (0.0, 0.000_01),     // flat: the interest alone
        (0.000_4, 0.000_01), // 0.00005 − 0.00004: within the bound, so interest
        (0.004, 0.000_45),   // 0.0005 − 0.00005: the bound holds
        (-0.004, -0.000_45), // −0.0005 + 0.00005
        (0.08, 0.001),       // 0.00995 capped above
        (-0.08, -0.002),     // −0.00995 capped below, at its own cap
    ] {
        close(policy().hourly_rate(premium).unwrap(), hourly);
    }
}

#[test]
fn a_rule_stated_for_eight_hours_gives_the_same_hourly_rate() {
    // premium + clamp(0.01% − premium, ±0.05%) for eight hours, paid an eighth
    // at a time.
    let hourly = FundingPolicy {
        convergence_hours: 8.0,
        interest_rate: 0.000_1 / 8.0,
        interest_bound: 0.000_5 / 8.0,
        min_rate: None,
        max_rate: None,
    };
    for premium in [-0.003, -0.000_4, 0.0, 0.000_1, 0.000_7, 0.01] {
        let eight: f64 = premium + (0.000_1_f64 - premium).clamp(-0.000_5, 0.000_5);
        close(hourly.hourly_rate(premium).unwrap(), eight / 8.0);
    }
}

#[test]
fn a_policy_refuses_what_it_cannot_apply() {
    for refused in [
        FundingPolicy {
            convergence_hours: 0.0,
            ..policy()
        },
        FundingPolicy {
            interest_bound: -0.1,
            ..policy()
        },
        FundingPolicy {
            max_rate: Some(f64::NAN),
            ..policy()
        },
        FundingPolicy {
            min_rate: Some(0.01),
            ..policy()
        },
    ] {
        assert!(refused.hourly_rate(0.0).is_err());
    }
    assert!(policy().hourly_rate(f64::INFINITY).is_err());
}

#[test]
fn half_an_hour_accrues_half_the_hourly_amount_with_its_sign() {
    for (quantity, hourly, amount) in [
        (3.0, 0.001, -0.15), // −3 × 100 × 0.001 × 0.5: a long pays
        (-3.0, 0.001, 0.15),
        (3.0, -0.001, 0.15),
        (3.0, 0.0, 0.0),
    ] {
        let rates = [rate(-10, hourly, 100.0)];
        let report = accrue(&holding(quantity, &[]), &rates, &[], 0.0, (0, 30)).unwrap();
        close(report.closing_accrued, amount);
        assert!(report.payments.is_empty());
        assert!(!report.closing_accrued.is_sign_negative() || amount < 0.0);
    }
    let scaled = PositionActivity {
        contract: contract(10.0).into(),
        ..holding(3.0, &[])
    };
    let report = accrue(&scaled, &[rate(0, 0.001, 100.0)], &[], 0.0, (0, 30)).unwrap();
    close(report.closing_accrued, -1.5);
}

#[test]
fn an_accrual_splits_where_the_size_rate_or_price_changes() {
    let activity = holding(2.0, &[(30, -3.0), (90, 1.0)]);
    let rates = [
        rate(60, -0.002, 100.0),
        rate(0, 0.001, 100.0),
        rate(75, -0.002, 200.0),
    ];
    let report = accrue(&activity, &rates, &[60], 0.5, (0, 120)).unwrap();
    let amounts: Vec<_> = report.segments.iter().map(|s| s.amount).collect();
    let expected = [
        -0.1,  // 2 × 0.1 × ½ paid
        0.05,  // short 1 receives 0.1 × ½
        -0.05, // short 1 pays 0.2 × ¼
        -0.1,  // short 1 pays 0.4 × ¼; flat from 90
    ];
    assert_eq!(amounts.len(), expected.len());
    for (amount, expected) in amounts.iter().zip(expected) {
        close(*amount, expected);
    }
    // Paid at 60: the opening 0.5 less 0.1 plus 0.05.
    assert_eq!(report.payments.len(), 1);
    close(report.payments[0].amount, 0.45);
    close(report.closing_accrued, -0.15);
    close(
        report.opening_accrued + amounts.iter().sum::<f64>(),
        report.paid() + report.closing_accrued,
    );
}

#[test]
fn consecutive_windows_pay_each_amount_once() {
    let rates = [rate(0, 0.001, 100.0), rate(45, 0.003, 110.0)];
    let trades = [(20, 1.0), (60, -2.0)];
    let whole = accrue(&holding(2.0, &trades), &rates, &[60, 100], 0.0, (0, 120)).unwrap();
    // The cut falls on a settlement and a fill, which belong to the second.
    let first = accrue(&holding(2.0, &trades[..1]), &rates, &[], 0.0, (0, 60)).unwrap();
    assert!(first.payments.is_empty());
    let second = accrue(
        &holding(3.0, &trades[1..]),
        &rates,
        &[60, 100],
        first.closing_accrued,
        (60, 120),
    )
    .unwrap();
    assert_eq!(second.payments.len(), 2);
    for (a, b) in whole.payments.iter().zip(&second.payments) {
        assert_eq!(a.time, b.time);
        close(a.amount, b.amount);
    }
    close(whole.closing_accrued, second.closing_accrued);
}

#[test]
fn an_index_gives_what_its_rates_give() {
    let activity = holding(2.0, &[(30, -3.0)]);
    let rates = [rate(0, 0.001, 100.0), rate(60, -0.002, 100.0)];
    let by_rate = accrue(&activity, &rates, &[90], 0.0, (0, 120)).unwrap();
    // 0.1 an hour, then −0.2 an hour, on a total that starts anywhere.
    let levels = [(0, 7.0), (30, 7.05), (60, 7.1), (90, 7.0), (120, 6.9)].map(|(minute, value)| {
        FundingIndex {
            time: at(minute),
            value,
        }
    });
    let index = |levels: &[FundingIndex], activity: &PositionActivity| {
        accrue_funding(
            activity,
            FundingSource::Index(levels),
            &[at(90)],
            0.0,
            at(0),
            at(120),
        )
    };
    let by_index = index(&levels, &activity).unwrap();
    close(by_index.payments[0].amount, by_rate.payments[0].amount);
    close(by_index.closing_accrued, by_rate.closing_accrued);
    // A level where nothing changes is not needed; one at the fill is.
    let without = |minute: i64| -> Vec<_> {
        levels
            .iter()
            .filter(|l| l.time != at(minute))
            .copied()
            .collect()
    };
    assert!(index(&without(60), &activity).is_ok());
    assert_eq!(
        index(&without(30), &activity),
        Err(FundingError::NoIndex { at: at(30) })
    );
    assert!(index(&[], &holding(0.0, &[])).is_ok());
}

#[test]
fn a_periodic_payment_reads_the_size_at_its_time() {
    // Flat until 59 minutes, sold again at the payment's own time.
    let activity = holding(0.0, &[(59, 2.0), (60, -2.0)]);
    let rates = [rate(60, 0.001, 100.0), rate(120, 0.001, 100.0)];
    let paid = periodic_funding(&activity, &rates, 1.0, at(0), at(180)).unwrap();
    assert_eq!(paid.len(), 1);
    assert_eq!(paid[0].time, at(60));
    close(paid[0].amount, -0.2); // the whole hour, on 2 held for a minute
    let eight = periodic_funding(&activity, &rates, 8.0, at(0), at(180)).unwrap();
    close(eight[0].amount, -1.6);
    assert!(periodic_funding(&activity, &rates, 0.0, at(0), at(180)).is_err());
    // A rate at the end belongs to the next window.
    assert!(matches!(
        periodic_funding(&activity, &rates, 1.0, at(0), at(120)),
        Err(FundingError::OutsideWindow { .. })
    ));
}

#[test]
fn a_size_held_without_a_usable_rate_is_refused() {
    let long = holding(1.0, &[]);
    assert_eq!(
        accrue(&long, &[rate(10, 0.001, 100.0)], &[], 0.0, (0, 60)),
        Err(FundingError::NoRate { at: at(0) })
    );
    // Flat until the rate starts, and again once sizes that do not add up
    // exactly in binary have gone.
    let late = holding(0.0, &[(10, 0.1), (20, 0.2), (30, -0.3)]);
    let old = [rate(10, 0.001, 100.0)];
    let source = |max_age| FundingSource::Rates {
        rates: &old,
        max_age,
    };
    let run = |minutes| {
        let source = source(SignedDuration::from_mins(minutes));
        accrue_funding(&late, source, &[], 0.0, at(0), at(600))
    };
    assert_eq!(run(20).unwrap().segments.len(), 2);
    assert_eq!(
        run(19),
        Err(FundingError::StaleRate {
            observed: at(10),
            at: at(30)
        })
    );
    assert!(matches!(run(-1), Err(FundingError::NegativeRateAge { .. })));
}

#[test]
fn inputs_that_do_not_agree_are_refused() {
    let long = holding(1.0, &[]);
    let one = rate(0, 0.001, 100.0);
    let duplicate = accrue(&long, &[one, one], &[], 0.0, (0, 60));
    assert!(matches!(duplicate, Err(FundingError::DuplicateTime { .. })));
    let twice = accrue(&long, &[one], &[30, 30], 0.0, (0, 60));
    assert!(matches!(twice, Err(FundingError::DuplicateTime { .. })));
    let outside = accrue(&long, &[one], &[60], 0.0, (0, 60));
    assert_eq!(outside, Err(FundingError::OutsideWindow { time: at(60) }));
    assert!(accrue(&long, &[rate(0, 0.001, 0.0)], &[], 0.0, (0, 60)).is_err());
    assert!(accrue(&long, &[one], &[], f64::NAN, (0, 60)).is_err());
    let unreconciled = PositionActivity {
        closing_quantity: 2.0,
        ..long.clone()
    };
    for (activity, window) in [(&unreconciled, (0, 60)), (&long, (60, 60))] {
        assert!(matches!(
            accrue(activity, &[one], &[], 0.0, window),
            Err(FundingError::Activity(_))
        ));
    }
    let spot = PositionActivity::new("SYN", SpotPair::new("SYN", "USD").unwrap());
    assert!(matches!(
        accrue(&spot, &[one], &[], 0.0, (0, 60)),
        Err(FundingError::Activity(
            IntradayPnlError::NotForContract { .. }
        ))
    ));
}

#[test]
fn the_payments_are_the_funding_line_of_the_pnl() {
    let mut activity = holding(0.0, &[(0, 2.0), (90, -2.0)]);
    let report = accrue(
        &activity,
        &[rate(0, 0.001, 100.0)],
        &[60, 90],
        0.0,
        (0, 120),
    )
    .unwrap();
    activity.funding.clone_from(&report.payments);
    let pnl = explain_intraday_pnl(&[activity], at(0), at(120), DAY).unwrap();
    close(pnl.positions[0].funding, -0.3); // −2 × 0.1 × 1½
    close(pnl.total(), -0.3);
    close(report.closing_accrued, 0.0);
}
