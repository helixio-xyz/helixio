//! A credit event re-versions an index and settles its loss.
//!
//! The defaulted name leaves, the factor falls by
//! its weight and the version rises; the position settles the protection on
//! the weight, `notional·w·(1 − R)`, and the premium accrued on it over the
//! running period, each signed to the holder (the 1/125, 40% worked figure).
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::templates::credit::cdx_na_ig;
use helixrs::{
    CollateralSpec, CreditError, CreditEvent, Curve, DayCountFraction, FlatHazard,
    IndexCreditDefaultSwap, MarketContext, PiecewiseDiscount, Priceable, PricingRiskFactors,
    Survival,
};
use jiff::civil::Date;

fn trade() -> Date {
    d(2026, 5, 21)
}
const NOTIONAL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";

fn index(buys: bool) -> IndexCreditDefaultSwap {
    IndexCreditDefaultSwap::standard(&cdx_na_ig(), trade(), 46, 5, NOTIONAL, buys)
}
fn event(date: Date) -> CreditEvent {
    CreditEvent {
        entity: "ACME".to_owned(),
        weight: 1.0 / 125.0,
        auction_recovery: 0.40,
        event_date: date,
    }
}
fn market() -> MarketContext {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    MarketContext::new(trade())
        .with_discount(
            CollateralSpec::Currency("USD".parse().expect("a currency")),
            Arc::new(Curve::Piecewise(
                PiecewiseDiscount::from_discount_factors(trade(), &pillars).expect("a curve"),
            )),
        )
        .with_credit_curve(INDEX_ID.parse().unwrap(), Arc::new(flat()), Some(0.40))
        // The re-versioned contract reads the next version's curve: pinned
        // equal to v1 here, so the event's only effect on value is the factor.
        .with_credit_curve(
            "CDX.NA.IG.46v2".parse().unwrap(),
            Arc::new(flat()),
            Some(0.40),
        )
}
fn flat() -> Survival {
    Survival::FlatHazard(
        FlatHazard::new(trade(), 0.012, DayCountFraction::Act365Fixed).expect("a curve"),
    )
}
fn npv(i: &IndexCreditDefaultSwap) -> f64 {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&i.risk_factors().expect("declares"))
        .expect("resolves");
    i.npv(&resolved).expect("a value")
}

#[test]
fn one_name_of_125_at_forty_percent() {
    let (after, settled) = index(true)
        .after_credit_event(&event(d(2026, 7, 10)))
        .expect("an event");
    assert!((after.index_factor - 0.992).abs() < 1e-15);
    assert_eq!(after.index().expect("an index").version, 2);
    assert!(
        (settled.protection - 48_000.0).abs() < 1e-9,
        "{}",
        settled.protection
    );
    // The running period started on 22 June (the 20th was a Saturday): 18
    // days of 100bp on 80,000.
    let accrued = 80_000.0 * 0.01 * 18.0 / 360.0;
    assert!(
        (settled.accrued + accrued).abs() < 1e-9,
        "{}",
        settled.accrued
    );
    // A protection seller settles the other way round.
    let (_, sold) = index(false)
        .after_credit_event(&event(d(2026, 7, 10)))
        .expect("an event");
    assert!((sold.protection + 48_000.0).abs() < 1e-9 && (sold.accrued - accrued).abs() < 1e-9);
    // The re-versioned index is the same trade on the smaller factor.
    assert!((npv(&after) - npv(&index(true)) * 0.992).abs() < 1e-8);
}

#[test]
fn an_event_on_a_coupon_date_owes_no_accrual_and_a_schedule_applies_in_order() {
    let (_, on_coupon) = index(true)
        .after_credit_event(&event(d(2026, 6, 22)))
        .expect("an event");
    assert!(on_coupon.accrued.abs() < 1e-9, "{}", on_coupon.accrued);
    let (after, settled) = index(true)
        .after_credit_events(&[event(d(2026, 7, 10)), event(d(2026, 11, 2))])
        .expect("two events");
    assert!((after.index_factor - 0.984).abs() < 1e-15);
    assert_eq!(
        (after.index().expect("an index").version, settled.len()),
        (3, 2)
    );
}

#[test]
fn an_event_the_index_cannot_carry_is_refused() {
    let i = index(true);
    let heavy = CreditEvent {
        weight: 1.5,
        ..event(d(2026, 7, 10))
    };
    assert!(matches!(
        i.after_credit_event(&heavy),
        Err(CreditError::EventWeight { .. })
    ));
    let unrecovered = CreditEvent {
        auction_recovery: 1.2,
        ..event(d(2026, 7, 10))
    };
    assert_eq!(
        i.after_credit_event(&unrecovered),
        Err(CreditError::AuctionRecovery(1.2))
    );
    assert_eq!(
        i.after_credit_event(&event(d(2040, 1, 1))),
        Err(CreditError::EventOutsideProtection(d(2040, 1, 1)))
    );
}
