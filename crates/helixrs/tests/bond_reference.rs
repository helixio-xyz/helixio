//! Synthetic bond cash flows and their yield sensitivities.
//! Compare the pricing engine's derivatives with explicit discounted sums.

use crate::common::d;

use helixrs::{
    DayCountFraction, FixedRateBond, Frequency, YieldBasis, clean_price, convexity, dirty_price,
    modified_duration, yield_from_dirty_price,
};

fn ccy(s: &str) -> helixrs::statics::money::Currency {
    s.parse().expect("a currency")
}

fn semiannual(currency: &str, maturity_year: i32) -> FixedRateBond {
    FixedRateBond::bullet(
        ccy(currency),
        d(2025, 1, 1),
        d(maturity_year, 1, 1),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
}

/// October 1 bisects July 1 to January 1. Each flow is discounted by
/// (1 + y/2)^(-n), with n starting at half a period. Differentiate
/// each term analytically before normalizing by the dirty price.
fn check_sensitivities(currency: &str, years: i32, rate: f64) {
    let bond = semiannual(currency, 2026 + years);
    let settle = d(2026, 10, 1);
    let comp = YieldBasis::compounded(Frequency::SemiAnnual);
    let factor = 1.0 + rate / 2.0;
    let mut price = 0.0;
    let mut duration = 0.0;
    let mut curvature = 0.0;
    let payments = 2 * years - 1;
    for i in 1..=payments {
        let periods = f64::from(i) - 0.5;
        let amount = if i == payments { 102.5 } else { 2.5 };
        let pv = amount / factor.powf(periods);
        price += pv;
        duration += pv * periods / (2.0 * factor);
        curvature += pv * periods * (periods + 1.0) / (4.0 * factor * factor);
    }
    assert!((dirty_price::<f64>(&bond, rate, settle, comp) - price).abs() < 1e-10);
    assert!((modified_duration(&bond, rate, settle, comp) - duration / price).abs() < 1e-10);
    assert!((convexity(&bond, rate, settle, comp) - curvature / price).abs() < 1e-10);
}

#[test]
fn australian_bond_sensitivities_match_discounted_cash_flows() {
    check_sensitivities("AUD", 3, 0.04);
}

#[test]
fn gilt_sensitivities_match_discounted_cash_flows() {
    check_sensitivities("GBP", 9, 0.06);
}

#[test]
fn the_yield_solve_inverts_the_pricing_body() {
    let bond = semiannual("GBP", 2035);
    let settle = d(2026, 10, 1);
    let comp = YieldBasis::compounded(Frequency::SemiAnnual);

    let quoted_yield = 0.06;
    let dirty: f64 = dirty_price(&bond, quoted_yield, settle, comp);
    let solved = yield_from_dirty_price(&bond, dirty, settle, comp).expect("within range");
    assert!(
        (solved - quoted_yield).abs() < 1e-10,
        "solved {solved:.10} vs quoted {quoted_yield:.10}"
    );

    let repriced: f64 = dirty_price(&bond, solved, settle, comp);
    assert!((repriced - dirty).abs() < 1e-9, "{repriced} vs {dirty}");
}

/// A bond priced at its own coupon yields its coupon: par is par.
#[test]
fn a_bond_priced_at_par_yields_its_coupon() {
    let bond = FixedRateBond::bullet(
        ccy("USD"),
        d(2020, 6, 15),
        d(2030, 6, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed");
    // On a coupon date there is no stub and no accrued, so the identity is exact.
    let settle = d(2024, 6, 15);
    let comp = YieldBasis::compounded(Frequency::SemiAnnual);
    let dirty: f64 = dirty_price(&bond, 0.05, settle, comp);
    assert!((dirty - 100.0).abs() < 1e-9, "par price {dirty}");
    let solved = yield_from_dirty_price(&bond, 100.0, settle, comp).expect("within range");
    assert!((solved - 0.05).abs() < 1e-9, "par yield {solved}");
}

// --- the payment date rolls, the accrual does not --------------------------------

/// A bond whose maturity is a Saturday pays on the Monday when given a payment
/// calendar — an unadjusted schedule with a rolled payment convention, which
/// is the street's bond. The accrual stays on the unadjusted
/// boundaries, so the coupon amount and the accrued do not move.
#[test]
fn a_weekend_payment_rolls_to_the_next_business_day() {
    let plain = FixedRateBond::bullet(
        ccy("USD"),
        d(2026, 1, 11),
        d(2031, 1, 11),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let calendar = helixrs::statics::calendars::lookup("USNY").expect("a registered calendar");
    let rolled = plain.clone().with_payment_calendar(
        calendar,
        helixrs::statics::conventions::BusinessDayConvention::Following,
    );

    // The maturity is a Saturday and the unadjusted bond pays on it.
    let settle = d(2026, 7, 13);
    let unadjusted = plain.dated_flows_per_100(settle);
    let paid = rolled.dated_flows_per_100(settle);
    assert_eq!(unadjusted.len(), paid.len());
    assert_eq!(unadjusted.last().expect("a flow").0, d(2031, 1, 11));
    assert_eq!(paid.last().expect("a flow").0, d(2031, 1, 13));
    // Every amount is untouched — a payment date says when, never how much.
    assert_eq!(
        unadjusted.iter().map(|f| f.1).collect::<Vec<f64>>(),
        paid.iter().map(|f| f.1).collect::<Vec<f64>>()
    );
    // And the accrual is untouched.
    assert_eq!(plain.accrued(settle), rolled.accrued(settle));

    // The rolled bond is worth less at one yield: the same cash, later.
    let basis = YieldBasis::compounded(Frequency::SemiAnnual);
    let (a, b): (f64, f64) = (
        dirty_price(&plain, 0.045, settle, basis),
        dirty_price(&rolled, 0.045, settle, basis),
    );
    assert!(b < a, "rolled {b} vs unadjusted {a}");
    // By roughly two days of discounting on the flows that moved, which is
    // pennies per 100 rather than a different bond.
    assert!((a - b) < 0.05, "{} per 100", a - b);
}

/// A coupon whose payment rolls back before its period ends is out of the
/// accrued once paid, as it is out of the dirty price: clean stays near par
/// across the payment, with no full coupon dropped on the payment day.
#[test]
fn a_coupon_paid_before_its_period_ends_leaves_the_accrued() {
    let bond = FixedRateBond::bullet(
        ccy("USD"),
        d(2025, 11, 30),
        d(2030, 5, 31),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
    .with_payment_calendar(
        helixrs::statics::calendars::lookup("USNY").expect("a registered calendar"),
        helixrs::statics::conventions::BusinessDayConvention::ModifiedFollowing,
    );
    // Sunday 31 May 2026 pays on Friday the 29th.
    assert_eq!(bond.payment_date(d(2026, 5, 31)), d(2026, 5, 29));
    let basis = YieldBasis::compounded(Frequency::SemiAnnual);
    let before = clean_price(&bond, 0.05, d(2026, 5, 28), basis);
    let paid = clean_price(&bond, 0.05, d(2026, 5, 29), basis);
    let after = clean_price(&bond, 0.05, d(2026, 6, 1), basis);
    assert!(
        bond.accrued(d(2026, 5, 29)) < 0.0,
        "the paid coupon is owed back"
    );
    assert!(
        (paid - before).abs() < 0.05 && (paid - after).abs() < 0.05,
        "clean {before} → {paid} → {after}"
    );
}

/// A bond with no payment rule, and the same bond given a calendar under the
/// convention that adjusts nothing, are the same bond — so the field is inert
/// until a convention asks it to move a date.
#[test]
fn a_payment_calendar_that_adjusts_nothing_moves_nothing() {
    let plain = FixedRateBond::bullet(
        ccy("USD"),
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    let calendar = helixrs::statics::calendars::lookup("USNY").expect("a registered calendar");
    let rolled = plain.clone().with_payment_calendar(
        calendar,
        helixrs::statics::conventions::BusinessDayConvention::Unadjusted,
    );
    let settle = d(2026, 4, 20);
    let basis = YieldBasis::compounded(Frequency::SemiAnnual);
    assert_eq!(
        plain.dated_flows_per_100(settle),
        rolled.dated_flows_per_100(settle)
    );
    assert_eq!(
        plain.timed_flows_per_100(settle, None),
        rolled.timed_flows_per_100(settle, None)
    );
    assert_eq!(
        dirty_price::<f64>(&plain, 0.045, settle, basis),
        dirty_price::<f64>(&rolled, 0.045, settle, basis)
    );
    assert_eq!(
        yield_from_dirty_price(&plain, 98.0, settle, basis).expect("solves"),
        yield_from_dirty_price(&rolled, 98.0, settle, basis).expect("solves")
    );
    assert_eq!(
        modified_duration(&plain, 0.045, settle, basis),
        modified_duration(&rolled, 0.045, settle, basis)
    );
}

/// Settlement between an unadjusted coupon end and its rolled payment: the
/// coupon is earned but not paid, so it is still a flow.
#[test]
fn a_coupon_earned_but_unpaid_is_still_a_flow() {
    let bond = FixedRateBond::bullet(
        ccy("USD"),
        d(2026, 1, 11),
        d(2031, 1, 11),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
    .with_payment_calendar(
        helixrs::statics::calendars::lookup("USNY").expect("a registered calendar"),
        helixrs::statics::conventions::BusinessDayConvention::Following,
    );
    // 2027-01-11 is a Monday, so take a period end that is a Saturday: the
    // 2026-07-11 coupon pays on Monday the 13th.
    assert_eq!(bond.payment_date(d(2026, 7, 11)), d(2026, 7, 13));
    let between = d(2026, 7, 12);
    let flows = bond.dated_flows_per_100(between);
    assert_eq!(
        flows.first().expect("a flow").0,
        d(2026, 7, 13),
        "the earned coupon is still ahead of us"
    );
    // The unadjusted bond has already dropped it.
    let plain = FixedRateBond::bullet(
        ccy("USD"),
        d(2026, 1, 11),
        d(2031, 1, 11),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed");
    assert!(plain.dated_flows_per_100(between).len() < flows.len());
}
