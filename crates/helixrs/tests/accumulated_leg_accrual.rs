//! An accumulated fixed leg measuring its accrual period by period.

use crate::common::{d, eur};
use helixrs::cashflows::legs::{accumulated_fixed_leg, accumulated_fixed_leg_by_period};
use helixrs::statics::daycounts::DayCountFraction;
use helixrs::{AccrualCompounding, Direction, Period};

fn accrual(leg: &helixrs::cashflows::legs::Leg) -> f64 {
    leg.coupons()[0].year_fraction()
}

#[test]
fn one_per_period_counts_the_periods_and_compounds_them() {
    let one: Period = "1Y".parse().expect("a period");
    let whole = accumulated_fixed_leg(
        eur(),
        d(2027, 3, 15),
        d(2034, 3, 15),
        2.5e6,
        0.035,
        DayCountFraction::OnePerPeriod,
        AccrualCompounding::Compounded,
        Direction::Pay,
    );
    let by_year = accumulated_fixed_leg_by_period(
        eur(),
        d(2027, 3, 15),
        d(2034, 3, 15),
        one,
        2.5e6,
        0.035,
        DayCountFraction::OnePerPeriod,
        AccrualCompounding::Compounded,
        Direction::Pay,
    )
    .expect("seven years");
    assert_eq!(accrual(&whole), 1.0);
    assert_eq!(accrual(&by_year), 7.0);
    let paid = by_year.accrued_amount().expect("a contract rate");
    assert!(
        (paid - 2.5e6 * (1.035f64.powi(7) - 1.0)).abs() < 1e-6,
        "{paid}"
    );
    // A day count that already sums is unchanged by the election.
    let thirty = accumulated_fixed_leg_by_period(
        eur(),
        d(2027, 3, 15),
        d(2034, 3, 15),
        one,
        2.5e6,
        0.035,
        DayCountFraction::Thirty360,
        AccrualCompounding::Compounded,
        Direction::Pay,
    )
    .expect("seven years");
    assert_eq!(accrual(&thirty), 7.0);
    assert!(
        accumulated_fixed_leg_by_period(
            eur(),
            d(2034, 3, 15),
            d(2027, 3, 15),
            one,
            2.5e6,
            0.035,
            DayCountFraction::OnePerPeriod,
            AccrualCompounding::Compounded,
            Direction::Pay,
        )
        .is_err()
    );
}
