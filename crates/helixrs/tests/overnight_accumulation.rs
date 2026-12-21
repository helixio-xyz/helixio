//! The two overnight accumulations, held apart.
//!
//! An overnight leg turns a strip of daily prints into one coupon rate, and
//! two conventions do it: SOFR and ESTR **compound** the prints,
//! `(∏(1 + rᵢ·τᵢ) − 1)/Στ`; Fed Funds and Prime **average** them,
//! `Σ(rᵢ·τᵢ)/Στ`. Everything else about the coupon is shared — the same strip,
//! the same calendar, the same fixings-first rule, the same gearing and spread
//! — so these tests exist to prove the one line that differs actually differs,
//! and by the amount arithmetic says it should.
//!
//! The last of them is the point: over a three-month strip at ordinary levels
//! the two agree to three decimal places. A test that only checked "the swap
//! prices" would pass with the accumulation wired to the wrong branch.

use crate::common::{d, usd};
use helixrs::cashflows::coupons::OvernightCouponError;
use helixrs::{AccrualCompounding, DayCountFraction, FixingStore};
use helixrs::{AnyCoupon, Observation, OvernightCoupon};
use jiff::civil::Date;

const DC: DayCountFraction = DayCountFraction::Act360;
const IDX: &str = "USD-SOFR";

/// A strip of `days` consecutive one-day observations from `start`.
///
/// Consecutive calendar days, not business days: this file is about the
/// arithmetic that combines a strip, not about the calendar that builds one.
fn strip(start: Date, days: i64) -> Vec<Observation> {
    (0..days)
        .map(|i| {
            let s = start + jiff::Span::new().days(i);
            let e = s + jiff::Span::new().days(1);
            Observation::plain(s, e, DC.year_fraction(s, e))
        })
        .collect()
}

/// One coupon over `observations`, accruing the way `accumulation` says.
fn coupon(
    start: Date,
    observations: Vec<Observation>,
    accumulation: AccrualCompounding,
) -> AnyCoupon {
    let end = observations.last().expect("a strip").end;
    AnyCoupon::Overnight(
        OvernightCoupon::new(helixrs::OvernightCouponTerms {
            accrual_start: start,
            accrual_end: end,
            payment_date: end,
            notional: 1_000_000.0,
            gearing: 1.0,
            spread: 0.0,
            day_count: DC,
            currency: usd(),
            index: IDX.into(),
            observations,
            accumulation,
        })
        .expect("an admitted accumulation"),
    )
}

/// Every day in `observations` printing `rate`, so both coupons read the same
/// realised strip and no curve is involved.
fn all_printed(observations: &[Observation], rate: f64) -> FixingStore {
    let obs: Vec<(&str, Date, f64)> = observations.iter().map(|o| (IDX, o.start, rate)).collect();
    FixingStore::from_observations(&obs).expect("one print per day")
}

/// Both accumulations over one strip of printed rates, valued after the strip.
fn both(observations: &[Observation], start: Date, rate: f64) -> (f64, f64) {
    let fixings = all_printed(observations, rate);
    let after = observations.last().expect("a strip").end + jiff::Span::new().days(1);
    let rate_of = |acc| {
        coupon(start, observations.to_vec(), acc)
            .rate(None, &fixings.view::<f64>(), after)
            .expect("every day printed, so no curve is needed")
    };
    (
        rate_of(AccrualCompounding::Compounded),
        rate_of(AccrualCompounding::Simple),
    )
}

/// With one observation there is nothing to compound, so the two
/// conventions are the same convention.
///
/// **Not bit for bit, and for a reason worth naming.** In exact arithmetic
/// `((1 + r·τ) − 1)/τ` and `r·τ/τ` are both `r`. In floating point the first
/// adds a number near `1.2e-4` to `1` and subtracts `1` again, which discards
/// the low bits of `r·τ`; dividing by `τ` then scales the loss back up to
/// about `3e-15`. That is the compounded path's own rounding, not a difference
/// between the conventions — the averaged path never forms the sum and so
/// never pays it.
///
/// The point of the test is the contrast with the 91-day case below: here the
/// two agree to fourteen digits, there they differ in the fourth.
#[test]
fn a_single_observation_accrues_identically_under_both() {
    let start = d(2026, 3, 2);
    let obs = strip(start, 1);
    let rate = 0.0431;
    let (compounded, averaged) = both(&obs, start, rate);

    assert!(
        (compounded - averaged).abs() < 1e-14,
        "one observation cannot compound, so the accumulations may differ only \
         by the compounded path's cancellation: {compounded} vs {averaged}"
    );
    // The averaged path forms `r·τ/τ` and so returns the print exactly.
    assert_eq!(averaged, rate);
}

/// At a constant rate the averaged coupon *is* that rate, and the
/// compounded one exceeds it by exactly the strip's compounding.
///
/// The expected gap is computed here from the observation year fractions
/// directly, so it does not borrow either coupon's arithmetic to check the
/// other's.
#[test]
fn at_a_constant_rate_the_gap_is_exactly_the_compounding() {
    let start = d(2026, 3, 2);
    let obs = strip(start, 91);
    let rate = 0.0431;
    let (compounded, averaged) = both(&obs, start, rate);

    let total_tau: f64 = obs.iter().map(|o| o.tau).sum();
    // Independently: the growth of one unit through the strip.
    let growth = obs.iter().fold(1.0_f64, |g, o| g * (1.0 + rate * o.tau));
    let expected_compounded = (growth - 1.0) / total_tau;

    // A constant rate averages to itself, whatever the day counts are.
    assert!(
        (averaged - rate).abs() < 1e-15,
        "averaged {averaged} should be the constant rate {rate}"
    );
    assert!(
        (compounded - expected_compounded).abs() < 1e-15,
        "compounded {compounded} should be {expected_compounded}"
    );
    assert!(
        compounded > averaged,
        "compounding a positive rate must exceed averaging it"
    );
}

/// Continuous accrual is refused, by name.
///
/// `AccrualCompounding` carries three compoundings and an overnight leg admits
/// two. The third is turned away at construction rather than quietly computed.
#[test]
fn continuous_accrual_is_refused() {
    let start = d(2026, 3, 2);
    let obs = strip(start, 5);
    let end = obs.last().expect("a strip").end;

    let refused = OvernightCoupon::new(helixrs::OvernightCouponTerms {
        accrual_start: start,
        accrual_end: end,
        payment_date: end,
        notional: 1_000_000.0,
        gearing: 1.0,
        spread: 0.0,
        day_count: DC,
        currency: usd(),
        index: IDX.into(),
        observations: obs,
        accumulation: AccrualCompounding::Continuous,
    });

    assert_eq!(refused, Err(OvernightCouponError::ContinuousAccumulation));
    assert!(
        OvernightCouponError::ContinuousAccumulation
            .to_string()
            .contains("continuously"),
        "the refusal should say what was refused"
    );
}

/// The constructor derives what is derivable, so no caller can set `Στ`, the
/// accrual fraction or the payment ordinal inconsistently with the strip.
#[test]
fn the_constructor_derives_the_dependent_fields() {
    let start = d(2026, 3, 2);
    let obs = strip(start, 30);
    let end = obs.last().expect("a strip").end;
    let built = OvernightCoupon::new(helixrs::OvernightCouponTerms {
        accrual_start: start,
        accrual_end: end,
        payment_date: end,
        notional: 1_000_000.0,
        gearing: 1.0,
        spread: 0.0,
        day_count: DC,
        currency: usd(),
        index: IDX.into(),
        observations: obs.clone(),
        accumulation: AccrualCompounding::Compounded,
    })
    .expect("an admitted accumulation");

    assert_eq!(built.total_tau, obs.iter().map(|o| o.tau).sum::<f64>());
    assert_eq!(built.accrual, DC.year_fraction(start, end));
    assert_eq!(built.payment_ordinal, helixrs::dates::ordinal(end));
}

// --- the walk's guard ----------------------------------------------------------
//
// A day after `as_of` is projected without asking the fixings store, because
// `FixingsView::observe` can only answer `None` for it. These pin the rates the
// walk produced when every day went through `observe`, to the bit, over each
// placement of the strip against `as_of`.

/// A forward curve the projected days read, flat-ish and dated well before the
/// strip.
fn projection() -> helixrs::Curve {
    let base = d(2026, 1, 2);
    let pillars: Vec<(Date, f64)> = [(90_i32, 0.042_f64), (365, 0.044), (1825, 0.047)]
        .iter()
        .map(|&(days, z)| {
            let t = f64::from(days) / 365.0;
            (
                base + jiff::Span::new().days(i64::from(days)),
                (-z * t).exp(),
            )
        })
        .collect();
    helixrs::Curve::Piecewise(
        helixrs::PiecewiseDiscount::from_discount_factors(base, &pillars).expect("ordered"),
    )
}

/// Prints for every day of `observations` starting before `through`, and for
/// `through` itself when `today` is set, each a little apart so a day read
/// from the wrong place moves the bits.
fn prints_through(observations: &[Observation], through: Date, today: bool) -> FixingStore {
    let obs: Vec<(&str, Date, f64)> = observations
        .iter()
        .enumerate()
        .filter(|(_, o)| o.start < through || (today && o.start == through))
        .map(|(i, o)| {
            (
                IDX,
                o.start,
                0.0430 + 1e-5 * f64::from(u32::try_from(i).expect("a short strip")),
            )
        })
        .collect();
    FixingStore::from_observations(&obs).expect("one print per day")
}

/// Both accumulations' rates, as bits, for a strip of 30 days from 2 March
/// valued at `as_of` against `fixings`.
fn rate_bits(as_of: Date, fixings: &FixingStore) -> [u64; 2] {
    let start = d(2026, 3, 2);
    let obs = strip(start, 30);
    let storage = projection();
    let fwd = storage.view::<f64>();
    [AccrualCompounding::Compounded, AccrualCompounding::Simple].map(|acc| {
        coupon(start, obs.clone(), acc)
            .rate(Some(&fwd), &fixings.view::<f64>(), as_of)
            .expect("every past day printed")
            .to_bits()
    })
}

#[test]
fn the_walk_projects_a_future_day_exactly_as_observe_did() {
    let obs = strip(d(2026, 3, 2), 30);
    let today = d(2026, 3, 16);
    let cases = [
        (
            "wholly past",
            rate_bits(d(2026, 4, 15), &prints_through(&obs, d(2026, 4, 15), false)),
        ),
        (
            "straddling, today printed",
            rate_bits(today, &prints_through(&obs, today, true)),
        ),
        (
            "straddling, today unprinted",
            rate_bits(today, &prints_through(&obs, today, false)),
        ),
        (
            "wholly future",
            rate_bits(d(2026, 2, 2), &FixingStore::new()),
        ),
    ];
    // Pinned on `6881b11`, where every day went through `observe`.
    let pinned: [(&str, [u64; 2]); 4] = [
        ("wholly past", [0x3fa620f096039a80, 0x3fa61719f7f8ca82]),
        (
            "straddling, today printed",
            [0x3fa5ab080f4be500, 0x3fa5a1991b8a86f4],
        ),
        (
            "straddling, today unprinted",
            [0x3fa5a3859efa7f00, 0x3fa59a1d3201311c],
        ),
        ("wholly future", [0x3fa53efec32f0c00, 0x3fa535ecd4347100]),
    ];
    assert_eq!(
        cases, pinned,
        "(compounded, averaged) rate bits per placement"
    );
}

#[test]
fn a_missing_past_fixing_still_names_the_day() {
    let start = d(2026, 3, 2);
    let obs = strip(start, 30);
    let as_of = d(2026, 3, 16);
    let gap = d(2026, 3, 10);
    let rows: Vec<(&str, Date, f64)> = obs
        .iter()
        .filter(|o| o.start < as_of && o.start != gap)
        .map(|o| (IDX, o.start, 0.043))
        .collect();
    let fixings = FixingStore::from_observations(&rows).expect("one print per day");
    let storage = projection();
    let fwd = storage.view::<f64>();
    for acc in [AccrualCompounding::Compounded, AccrualCompounding::Simple] {
        let refused = coupon(start, obs.clone(), acc)
            .rate(Some(&fwd), &fixings.view::<f64>(), as_of)
            .expect_err("a past day is missing");
        assert!(
            refused.to_string().contains("2026-03-10"),
            "the error names the missing day: {refused}"
        );
    }
}
