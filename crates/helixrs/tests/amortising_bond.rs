//! A fixed-rate bond with a notional profile.
//!
//! A 5% semi-annual 30/360 bond from 2026-01-01 to 2028-01-01, face one
//! million, paying a quarter of its face down at each coupon: profile
//! `[1, 0.75, 0.5, 0.25]`. Every number the bond reports is per 100 of the
//! **original** face; the market's per-current-face quote is one division away.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::instruments::bonds::curve_npv;
use helixrs::{
    Callability, CallableBond, CollateralSpec, Curve, DayCountFraction, FixedRateBond, FlatHazard,
    Frequency, MarketContext, PiecewiseDiscount, Priceable, PricingRiskFactors, YieldBasis,
    dirty_price, risky_value, yield_from_dirty_price,
};
use helixrs::{YieldCurve, hull_white_mean_reversion_label, hull_white_sigma_label};
use jiff::civil::Date;

const FACE: f64 = 1_000_000.0;
const PROFILE: [f64; 4] = [1.0, 0.75, 0.5, 0.25];

fn bullet() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        d(2026, 1, 1),
        d(2028, 1, 1),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        FACE,
    )
    .expect("well formed")
}
fn amortiser() -> FixedRateBond {
    bullet()
        .with_amortisation(PROFILE.to_vec())
        .expect("a valid profile")
}
fn basis() -> YieldBasis {
    YieldBasis::compounded(Frequency::SemiAnnual)
}
fn discount() -> PiecewiseDiscount {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 1), d(2029, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(d(2026, 1, 1), date);
            (date, (-0.04 * t).exp())
        })
        .collect();
    PiecewiseDiscount::from_discount_factors(d(2026, 1, 1), &pillars).expect("curve")
}

#[test]
fn a_bullet_is_a_profile_of_ones() {
    let plain = bullet();
    let ones = bullet().with_amortisation(vec![1.0; 4]).expect("ones");
    assert!(!plain.is_amortising() && !ones.is_amortising());
    for settlement in [d(2026, 1, 1), d(2026, 9, 15), d(2027, 7, 1)] {
        assert_eq!(
            plain.timed_flows_per_100(settlement, None),
            ones.timed_flows_per_100(settlement, None)
        );
        assert_eq!(
            plain.dated_flows_per_100(settlement),
            ones.dated_flows_per_100(settlement)
        );
        assert_eq!(plain.accrued(settlement), ones.accrued(settlement));
        assert_eq!(
            dirty_price(&plain, 0.045, settlement, basis()),
            dirty_price(&ones, 0.045, settlement, basis())
        );
    }
    assert_eq!(plain.outstanding_fraction(d(2027, 4, 1)), 1.0);
    assert_eq!(plain.current_face(d(2027, 4, 1)), FACE);
}

#[test]
fn a_malformed_profile_is_refused() {
    for (profile, needle) in [
        (vec![1.0, 0.5], "per coupon period"),
        (vec![0.9, 0.75, 0.5, 0.25], "starts at the whole face"),
        (vec![1.0, 1.1, 0.5, 0.25], "does not rise"),
        (vec![1.0, 0.75, 0.0, 0.0], "positive"),
    ] {
        let err = bullet()
            .with_amortisation(profile.clone())
            .expect_err("refuses");
        assert!(err.to_string().contains(needle), "{profile:?}: {err}");
    }
}

#[test]
fn principal_is_paid_down_the_schedule() {
    let bond = amortiser();
    let flows = bond.dated_flows_per_100(d(2026, 1, 1));
    // Each period accrues exactly a half year under 30/360: the coupon is 2.5
    // on the fraction alive, and 25 of principal is repaid at every boundary.
    let expected = [
        (d(2026, 7, 1), 2.5 * 1.0 + 25.0),
        (d(2027, 1, 1), 2.5 * 0.75 + 25.0),
        (d(2027, 7, 1), 2.5 * 0.5 + 25.0),
        (d(2028, 1, 1), 2.5 * 0.25 + 25.0),
    ];
    assert_eq!(flows.len(), 4);
    for ((date, amount), (e_date, e_amount)) in flows.iter().zip(expected) {
        assert_eq!(*date, e_date);
        assert!(
            (amount - e_amount).abs() < 1e-12,
            "{date}: {amount} vs {e_amount}"
        );
    }
    let principal: f64 =
        flows.iter().map(|(_, a)| a).sum::<f64>() - PROFILE.iter().map(|o| 2.5 * o).sum::<f64>();
    assert!((principal - 100.0).abs() < 1e-12);
}

#[test]
fn par_at_the_coupon_yield_is_par_of_the_outstanding() {
    let bond = amortiser();
    // On the second coupon date the second repayment has happened: half the
    // face is alive, and at the coupon yield what is left prices at par.
    let settlement = d(2027, 1, 1);
    assert_eq!(bond.outstanding_fraction(settlement), 0.5);
    let dirty = dirty_price(&bond, 0.05, settlement, basis());
    assert!((dirty - 50.0).abs() < 1e-9, "{dirty}");
    let y = yield_from_dirty_price(&bond, dirty, settlement, basis()).expect("solves");
    assert!((y - 0.05).abs() < 1e-12, "{y}");
    // At issue, the whole face is alive and the bond is at par.
    let at_issue = dirty_price(&bond, 0.05, d(2026, 1, 1), basis());
    assert!((at_issue - 100.0).abs() < 1e-9, "{at_issue}");
}

#[test]
fn accrued_and_current_face_mid_life() {
    let bond = amortiser();
    // Inside the third period, 90 days of 360 elapsed: a quarter of a year at
    // 5% on the half of the face alive.
    let settlement = d(2027, 4, 1);
    assert!((bond.accrued(settlement) - 100.0 * 0.05 * 0.25 * 0.5).abs() < 1e-12);
    assert_eq!(bond.outstanding_fraction(settlement), 0.5);
    assert_eq!(bond.current_face(settlement), FACE * 0.5);
    assert_eq!(bond.outstanding_fraction(d(2025, 6, 1)), 1.0);
    assert_eq!(bond.outstanding_fraction(d(2028, 1, 1)), 0.0);
}

#[test]
fn the_recovery_leg_shrinks_with_the_profile() {
    let disc = discount();
    let hazard =
        FlatHazard::new(d(2026, 1, 1), 0.05, DayCountFraction::Act365Fixed).expect("curve");
    let value = |bond: &FixedRateBond, face_at: &dyn Fn(Date) -> f64| -> f64 {
        let flows: Vec<(Date, f64)> = bond
            .dated_flows_per_100(d(2026, 1, 1))
            .into_iter()
            .map(|(date, amount)| (date, amount * bond.face / 100.0))
            .collect();
        risky_value(
            &flows,
            face_at,
            bond.maturity(),
            &disc.view::<f64>(),
            &hazard.view::<f64>(),
            0.4,
            d(2026, 1, 1),
        )
        .expect("values")
    };
    let bond = amortiser();
    let on_outstanding = value(&bond, &|date| bond.current_face(date));
    let on_original = value(&bond, &|_| bond.face);
    assert!(
        on_outstanding < on_original,
        "recovery on the outstanding face pays less: {on_outstanding} vs {on_original}"
    );
    let plain = bullet();
    assert_eq!(
        value(&plain, &|date| plain.current_face(date)),
        value(&plain, &|_| plain.face)
    );
}

/// A sinking-fund callable prices on the lattice, its call price per 100 of
/// the face alive on the call date. No outside figure pins this, so three identities hold
/// it instead: a call no path reaches is the amortiser's curve value, a call
/// every path takes is the flows to the call date plus the price on the face
/// alive, and a profile of ones is the bullet.
#[test]
fn an_amortiser_is_callable_on_its_outstanding_face() {
    let valuation = d(2026, 1, 1);
    let market = MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(Curve::Piecewise(discount())),
        )
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.01);
    let price = |callable: &CallableBond| -> f64 {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&callable.risk_factors().expect("declares"))
            .expect("resolves");
        callable.npv(&resolved).expect("an amortiser is callable")
    };
    let call_date = d(2027, 1, 1);
    let curve = discount();
    let curve = curve.view::<f64>();
    let direct = curve_npv::<f64, _>(&amortiser(), &curve, valuation).expect("values");

    // Out of reach: the value is the amortiser's own.
    let never = CallableBond::new(amortiser(), vec![Callability::call(call_date, 1.0e6)]);
    let never = price(&never);
    assert!((never - direct).abs() < 1e-6, "{never} vs {direct}");

    // Certain: every flow to the call date, its paydown included, and 50 per
    // 100 of the half still alive after it.
    let alive = amortiser().outstanding_fraction(call_date);
    assert_eq!(alive, 0.5);
    let to_call: f64 = amortiser()
        .dated_flows_per_100(valuation)
        .into_iter()
        .filter(|(date, _)| *date <= call_date)
        .map(|(date, amount)| amount * FACE / 100.0 * curve.discount(date).expect("df"))
        .sum();
    let redeemed = 50.0 * alive * FACE / 100.0 * curve.discount(call_date).expect("df");
    let always = CallableBond::new(amortiser(), vec![Callability::call(call_date, 50.0)]);
    let always = price(&always);
    let want = to_call + redeemed;
    assert!((always - want).abs() < 1e-6, "{always} vs {want}");

    // A profile of ones is the bullet, bit for bit.
    let calls = vec![Callability::call(call_date, 100.0)];
    let ones = bullet().with_amortisation(vec![1.0; 4]).expect("ones");
    assert_eq!(
        price(&CallableBond::new(ones, calls.clone())),
        price(&CallableBond::new(bullet(), calls))
    );
}

/// The products whose arithmetic still assumes a bullet refuse an amortiser
/// by name: a futures deliverable, which the exchanges' rules make a bullet.
#[test]
fn the_other_bullet_products_still_refuse() {
    use helixrs::{BondFuture, BondFutureError, Deliverable};

    let market = MarketContext::new(d(2026, 1, 1)).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(Curve::Piecewise(discount())),
    );
    let future = BondFuture::new(d(2026, 6, 30), vec![("SINKER".to_owned(), 0.9)]).expect("built");
    let deliverable = Deliverable {
        key: "SINKER".to_owned(),
        bond: amortiser(),
        conversion_factor: 0.9,
        repo_group: None,
    };
    let err = future
        .analyze_resolved(&market, &[deliverable], 100.0)
        .expect_err("refuses");
    assert!(
        matches!(err, BondFutureError::AmortisingDeliverable { .. }),
        "{err}"
    );
}

/// The market quotes an amortiser per 100 of the face alive at settlement.
/// The converters are the one step between the reported price and the screen:
/// they invert, a bullet's is the identity, and at par of the outstanding the
/// screen says 100.
#[test]
fn the_market_quotes_per_current_face() {
    use helixrs::{dirty_price, yield_from_dirty_price};

    let bond = amortiser();
    let second_coupon = d(2027, 1, 1);
    let reported = dirty_price(&bond, 0.05, second_coupon, basis());
    let quoted = bond
        .per_current_face(reported, second_coupon)
        .expect("half the face is alive");
    assert!((quoted - 100.0).abs() < 1e-9, "screen price {quoted}");
    assert!((bond.per_original_face(quoted, second_coupon) - reported).abs() < 1e-12);
    // The yield is the same whichever basis the price is stated on, once
    // the quote is restated for the pricing body.
    let y = yield_from_dirty_price(
        &bond,
        bond.per_original_face(quoted, second_coupon),
        second_coupon,
        basis(),
    )
    .expect("solves");
    assert!((y - 0.05).abs() < 1e-12);
    // Mid-period the converters still invert, and do not round-trip through
    // a coupon boundary's accident.
    let mid = d(2027, 4, 1);
    for price in [95.0, 100.0, 105.0] {
        let back = bond.per_original_face(bond.per_current_face(price, mid).expect("alive"), mid);
        assert!((back - price).abs() < 1e-12);
    }
    // A bullet's screen price is its reported price.
    let bullet = bullet();
    let price = dirty_price(&bullet, 0.05, mid, basis());
    assert_eq!(bullet.per_current_face(price, mid), Some(price));
    assert_eq!(bullet.per_original_face(price, mid), price);
    // At maturity nothing is alive to quote against.
    assert_eq!(bond.per_current_face(1.0, bond.maturity()), None);
    assert_eq!(bond.per_original_face(1.0, bond.maturity()), 0.0);
}
