//! A swap assembled from two compiled legs, verified.
//!
//! The gate is reproduction: a standard swap's own two legs, reassembled,
//! are the same instrument, exactly — value, par rate, par spread. Past that,
//! a leg nobody's template builds (an amortising notional, a stepped rate)
//! books and prices as the sum of its legs, and its par rate is the one level
//! rate that values it at zero, the rate an amortising swap is quoted at.
//! Every pair of legs that is not a swap is refused, naming why.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::cashflows::legs::NoCurve;
use helixrs::{
    AnyCoupon, AnyInstrument, CollateralSpec, Curve, Direction, Leg, MarketContext,
    PiecewiseDiscount, Priceable, PricingRiskFactors, SwapLegsError, swap_builder_on_index,
    swap_from_legs,
};
use jiff::civil::Date;

const NOTIONAL: f64 = 10_000_000.0;

fn asof() -> Date {
    d(2026, 1, 2)
}

/// A curve sloping from 4% to 3.5%, so the level rate is not a round number.
fn curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (30_i64, 0.040_f64),
        (365, 0.039),
        (1825, 0.036),
        (3650, 0.035),
    ]
    .iter()
    .map(|(days, z)| {
        let t = f64::from(i32::try_from(*days).expect("small")) / 365.0;
        (asof() + jiff::Span::new().days(*days), (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(asof(), &pillars).expect("ordered"))
}

fn market() -> MarketContext {
    let c = Arc::new(curve());
    MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(usd()), c.clone())
        .with_projection("USD-SOFR", c.clone())
        .with_projection("USD-SOFR-TERM-3M", c)
}

fn priced<T>(product: &AnyInstrument, f: impl Fn(&helixrs::PricingView<'_, f64>) -> T) -> T {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    f(&resolved)
}

fn npv(product: &AnyInstrument) -> f64 {
    priced(product, |v| Priceable::npv(product, v).expect("prices"))
}

fn swap(index: &str, rate: f64) -> AnyInstrument {
    swap_builder_on_index(d(2026, 2, 2), d(2031, 2, 3), index)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .build()
        .expect("well specified")
}

/// The swap as its legs can state it: the dates the caller typed are not in
/// the legs, so a swap assembled from legs states none.
fn unstated(product: &AnyInstrument) -> AnyInstrument {
    match product.clone() {
        AnyInstrument::Vanilla(mut s) => {
            s.stated_dates = None;
            AnyInstrument::Vanilla(s)
        }
        AnyInstrument::Ois(mut s) => {
            s.stated_dates = None;
            AnyInstrument::Ois(s)
        }
        other => other,
    }
}

fn legs_of(product: &AnyInstrument) -> (Leg, Leg) {
    let legs = product.legs().expect("a swap has legs");
    (legs[0].clone(), legs[1].clone())
}

fn collateral() -> CollateralSpec {
    CollateralSpec::Currency(usd())
}

/// Each coupon's notional scaled by `f(i)`, `i` counting from zero.
fn reshaped(leg: &Leg, f: impl Fn(usize) -> f64, rate: impl Fn(usize) -> Option<f64>) -> Leg {
    let coupons = leg
        .coupons()
        .iter()
        .enumerate()
        .map(|(i, c)| match c.clone() {
            AnyCoupon::Fixed(mut c) => {
                c.notional *= f(i);
                if let Some(r) = rate(i) {
                    c.fixed_rate = r;
                }
                AnyCoupon::Fixed(c)
            }
            AnyCoupon::Ibor(mut c) => {
                c.notional *= f(i);
                AnyCoupon::Ibor(c)
            }
            AnyCoupon::Overnight(mut c) => {
                c.notional *= f(i);
                AnyCoupon::Overnight(c)
            }
            other => other,
        })
        .collect();
    Leg::new(coupons, leg.direction())
}

// --- reproduction ---------------------------------------------------------------

#[test]
fn a_standard_swaps_own_legs_are_the_same_swap() {
    for index in ["USD-SOFR", "USD-SOFR-TERM-3M"] {
        let original = swap(index, 0.0375);
        let (fixed, floating) = legs_of(&original);
        let rebuilt = swap_from_legs(fixed, floating, collateral()).expect("a swap");
        assert_eq!(rebuilt, unstated(&original), "{index}: the same instrument");
        assert_eq!(npv(&rebuilt), npv(&original));
        assert_eq!(
            priced(&rebuilt, |v| Priceable::par_rate(&rebuilt, v).expect("par")),
            priced(&original, |v| Priceable::par_rate(&original, v)
                .expect("par"))
        );
        assert_eq!(
            priced(&rebuilt, |v| Priceable::par_spread(&rebuilt, v)
                .expect("spread")),
            priced(&original, |v| Priceable::par_spread(&original, v)
                .expect("spread"))
        );
    }
}

// --- a swap no template builds ------------------------------------------------

#[test]
fn an_amortising_swap_is_the_sum_of_its_legs() {
    let (fixed, floating) = legs_of(&swap("USD-SOFR-TERM-3M", 0.0375));
    // The fixed leg pays annually, the floating leg quarterly: amortise both
    // by year so the two notionals agree period by period.
    let n_fixed = f64::from(u32::try_from(fixed.coupons().len()).expect("small"));
    let by_year = |pay: Date| 1.0 - f64::from(pay.year() - 2026) / (n_fixed + 1.0);
    let fixed_dates: Vec<Date> = fixed
        .coupons()
        .iter()
        .map(AnyCoupon::payment_date)
        .collect();
    let float_dates: Vec<Date> = floating
        .coupons()
        .iter()
        .map(AnyCoupon::payment_date)
        .collect();
    let fixed = reshaped(
        &fixed,
        |i| by_year(fixed_dates[i] - jiff::Span::new().days(1)),
        |_| None,
    );
    let floating = reshaped(
        &floating,
        |i| by_year(float_dates[i] - jiff::Span::new().days(1)),
        |_| None,
    );
    let amortising = swap_from_legs(fixed.clone(), floating.clone(), collateral()).expect("a swap");

    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&amortising.risk_factors().expect("declares"))
        .expect("resolves");
    // The view answers each floating coupon's curve by the index it names.
    let legs = fixed
        .npv(&resolved.disc, &NoCurve, &resolved.fixings)
        .expect("prices")
        + floating
            .npv(&resolved.disc, &resolved, &resolved.fixings)
            .expect("prices");
    assert_eq!(
        Priceable::npv(&amortising, &resolved).expect("prices"),
        legs
    );

    // And it books: a book of one values it the same.
    let book = helixrs::Book::new().with(helixrs::Trade::new("AMORT-1", amortising.clone(), 1.0));
    let booked: f64 = book.npv_with(&view).expect("values");
    assert!((booked - legs).abs() < 1e-9 * legs.abs().max(1.0));
}

#[test]
fn a_stepped_swaps_par_rate_is_the_level_rate() {
    let (fixed, floating) = legs_of(&swap("USD-SOFR-TERM-3M", 0.0375));
    let stepped = reshaped(
        &fixed,
        |_| 1.0,
        |i| Some(0.03 + 0.0025 * f64::from(u32::try_from(i).expect("small"))),
    );
    let product = swap_from_legs(stepped, floating.clone(), collateral()).expect("a swap");
    let par = priced(&product, |v| Priceable::par_rate(&product, v).expect("par"));
    // A fixed leg at the par rate in every period values the swap at zero.
    let level = reshaped(&fixed, |_| 1.0, |_| Some(par));
    let at_par = swap_from_legs(level, floating, collateral()).expect("a swap");
    assert!(npv(&at_par).abs() < 1e-6, "{}", npv(&at_par));
}

// --- refusals -------------------------------------------------------------------

#[test]
fn legs_that_are_not_a_swap_are_refused() {
    let (fixed, floating) = legs_of(&swap("USD-SOFR-TERM-3M", 0.0375));

    let err = swap_from_legs(fixed.clone(), fixed.clone().flipped(), collateral());
    assert_eq!(err, Err(SwapLegsError::FixedOnFloatingLeg));

    let err = swap_from_legs(floating.clone().flipped(), floating.clone(), collateral());
    assert!(
        matches!(err, Err(SwapLegsError::FloatingOnFixedLeg { index }) if index == "USD-SOFR-TERM-3M")
    );

    let err = swap_from_legs(fixed.clone(), floating.clone().flipped(), collateral());
    assert!(matches!(err, Err(SwapLegsError::SameSide { .. })));

    let err = swap_from_legs(
        Leg::new(vec![], Direction::Pay),
        floating.clone(),
        collateral(),
    );
    assert_eq!(err, Err(SwapLegsError::EmptyLeg { leg: "fixed" }));

    // Two indices on one floating leg.
    let (_, sofr) = legs_of(&swap("USD-SOFR", 0.0375));
    let mut mixed: Vec<AnyCoupon> = floating.coupons().to_vec();
    mixed.push(sofr.coupons()[0].clone());
    let err = swap_from_legs(
        fixed.clone(),
        Leg::new(mixed, floating.direction()),
        collateral(),
    );
    assert!(matches!(
        err,
        Err(SwapLegsError::TwoIndices { first, second }) if first == "USD-SOFR-TERM-3M" && second == "USD-SOFR"
    ));

    // Two currencies.
    let eur: helixrs::Currency = "EUR".parse().expect("a currency");
    let euro_fixed: Vec<AnyCoupon> = fixed
        .coupons()
        .iter()
        .map(|c| match c.clone() {
            AnyCoupon::Fixed(mut c) => {
                c.currency = eur;
                AnyCoupon::Fixed(c)
            }
            other => other,
        })
        .collect();
    let err = swap_from_legs(
        Leg::new(euro_fixed, fixed.direction()),
        floating,
        collateral(),
    );
    assert!(matches!(
        err,
        Err(SwapLegsError::CurrencyMismatch { first, second }) if first == eur && second == usd()
    ));
}

#[test]
fn a_refusal_says_why() {
    let text = SwapLegsError::TwoIndices {
        first: "USD-SOFR-TERM-3M".into(),
        second: "USD-SOFR".into(),
    }
    .to_string();
    assert!(
        text.contains("USD-SOFR-TERM-3M") && text.contains("USD-SOFR"),
        "{text}"
    );
    assert!(
        SwapLegsError::SameSide {
            direction: Direction::Receive
        }
        .to_string()
        .contains("receive")
    );
}
