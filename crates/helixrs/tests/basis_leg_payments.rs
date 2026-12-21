//! A basis swap's two legs each roll their payments under their own terms.
//!
//! A tenor basis swap is the instrument whose two sides follow different
//! markets by construction, so `TenorBasisLeg` carries each side's own
//! payment convention, lag and calendar beside its other conventions. A leg
//! that names none pays on its unadjusted accrual ends.

use crate::common::d;
use helixrs::{AnyCoupon, AnyInstrument, AnyTemplate, BusinessDayConvention, TenorBasisSwap};
use jiff::civil::Date;

use helixrs::statics::templates::{TenorBasisLeg, registry};

const NOTIONAL: f64 = 1_000_000.0;
const SPREAD: f64 = 0.0012;

fn template() -> helixrs::statics::templates::TenorBasisTemplate {
    let AnyTemplate::TenorBasis(t) =
        registry::lookup("EUR-EURIBOR-6M-3M-BASIS").expect("registered")
    else {
        panic!("a basis template")
    };
    t
}

/// An unadjusted schedule, so a payment convention has a weekend boundary to
/// move — the pair the street books, and the only pair on which the terms are
/// observable at all.
fn unadjusted(leg: &TenorBasisLeg) -> TenorBasisLeg {
    let mut leg = leg.clone();
    leg.business_day_convention = BusinessDayConvention::Unadjusted;
    leg
}

fn swap(spread_leg: &TenorBasisLeg, base_leg: &TenorBasisLeg) -> AnyInstrument {
    AnyInstrument::TenorBasis(Box::new(
        TenorBasisSwap::from_legs(
            spread_leg,
            base_leg,
            d(2024, 6, 15),
            d(2027, 6, 15),
            NOTIONAL,
            SPREAD,
        )
        .expect("a basis swap"),
    ))
}

/// Every `(accrual_end, payment_date)` pair on one side, in order.
fn dates(instrument: &AnyInstrument, spread_side: bool) -> Vec<(Date, Date)> {
    let AnyInstrument::TenorBasis(s) = instrument else {
        panic!("a basis swap")
    };
    let leg = if spread_side {
        &s.spread_leg
    } else {
        &s.base_leg
    };
    leg.coupons()
        .iter()
        .map(|c| match c {
            AnyCoupon::Ibor(i) => (i.accrual_end, i.payment_date),
            other => panic!("a term-fixing coupon, not {other:?}"),
        })
        .collect()
}

/// **The property that matters**: the two legs disagree about when they pay.
#[test]
fn each_leg_rolls_its_payments_under_its_own_convention() {
    let t = template();
    let (spread, base) = (unadjusted(&t.spread), unadjusted(&t.base));

    let plain = swap(&spread, &base);
    // Opposite directions off the same weekend, so a build reaching only one
    // leg cannot produce both columns.
    let split = swap(
        &spread
            .clone()
            .with_payment_convention(BusinessDayConvention::Preceding),
        &base
            .clone()
            .with_payment_convention(BusinessDayConvention::Following),
    );

    for side in [true, false] {
        let before = dates(&plain, side);
        let after = dates(&split, side);
        assert_eq!(
            before.iter().map(|p| p.0).collect::<Vec<_>>(),
            after.iter().map(|p| p.0).collect::<Vec<_>>(),
            "a payment convention moved an accrual on side {side}"
        );
        assert!(
            before.iter().all(|(end, pays)| end == pays),
            "the leg was already rolled, so this proves nothing: {before:?}"
        );
        assert!(
            after.iter().any(|(end, pays)| end != pays),
            "side {side} has an accrual end to roll and did not move: {after:?}"
        );
    }

    // And the two sides moved the same boundary in opposite directions, which
    // is what a shared rule could never produce.
    let (spread_pays, base_pays) = (dates(&split, true), dates(&split, false));
    let moved_back = spread_pays.iter().any(|(end, pays)| pays < end);
    let moved_on = base_pays.iter().any(|(end, pays)| pays > end);
    assert!(
        moved_back && moved_on,
        "the spread leg should roll back and the base leg forward: {spread_pays:?} vs {base_pays:?}"
    );
}

/// A lag and a calendar are read too, not only the convention. They are one
/// field group; a test naming one leaves two carried and unread.
#[test]
fn a_legs_lag_and_calendar_are_read() {
    let t = template();
    let plain = swap(&t.spread, &t.base);
    let lagged = swap(&t.spread.clone().with_payment_lag(5), &t.base);
    assert_ne!(
        dates(&plain, true),
        dates(&lagged, true),
        "a spread-leg lag reached nothing"
    );
    assert_eq!(
        dates(&plain, false),
        dates(&lagged, false),
        "a spread-leg lag moved the base leg"
    );

    let on_usny = swap(
        &t.spread
            .clone()
            .with_payment_lag(3)
            .with_payment_calendar(helixrs::statics::calendars::center("USNY")),
        &t.base,
    );
    let on_gblo = swap(
        &t.spread
            .clone()
            .with_payment_lag(3)
            .with_payment_calendar(helixrs::statics::calendars::center("GBLO")),
        &t.base,
    );
    assert_ne!(
        dates(&on_usny, true),
        dates(&on_gblo, true),
        "the leg's payment calendar reached nothing"
    );
}

/// Absent means the unadjusted accrual end, which is where every registered
/// template pays.
#[test]
fn a_registered_template_is_unmoved() {
    let t = template();
    assert!(t.spread.payment_convention.is_none());
    assert!(t.base.payment_convention.is_none());
    let built = swap(&t.spread, &t.base);
    for side in [true, false] {
        assert!(
            dates(&built, side).iter().all(|(end, pays)| end == pays),
            "a registered basis template does not pay at its accrual ends"
        );
    }
}
