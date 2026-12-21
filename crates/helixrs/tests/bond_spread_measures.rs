//! Z-spread, G-spread and I-spread: what each is measured against.
//!
//! These are the three spreads a cash-bond desk quotes daily, beside the
//! callable OAS and the par asset-swap spread. These tests pin what the three
//! mean, and in particular the one property that gives a z-spread a referent
//! at all: that solving it and pinning it are exact inverses.
//!
//! # Oracle
//!
//! The spreads are held to identities and round trips; nothing here is held
//! to a stored figure.

use crate::common::d;
use std::sync::Arc;

use helixrs::FlatSpread;
use helixrs::statics::securities::PriceBasis;
use helixrs::{
    CollateralSpec, DayCountFraction, FixedRateBond, Frequency, RiskFactors, SpreadSolveError,
    YieldBasis, curve_yield_at, g_spread, i_spread, spread_over_curve, z_spread_on_curve,
};
use jiff::civil::Date;

use helixrs::{Curve, MarketContext, PiecewiseDiscount, YieldCurve};

fn valuation() -> Date {
    d(2026, 1, 15)
}

fn usd() -> helixrs::statics::money::Currency {
    "USD".parse().expect("a currency")
}

/// An upward-sloping curve, as discount-factor pillars.
fn base_curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (d(2027, 1, 15), 0.030),
        (d(2029, 1, 15), 0.038),
        (d(2031, 1, 15), 0.042),
        (d(2036, 1, 15), 0.045),
    ]
    .into_iter()
    .map(|(date, z)| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
        (date, (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("well formed"),
    )
}

fn bond() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        valuation(),
        d(2031, 1, 15),
        0.05,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

// --- the property that gives a z-spread a referent ----------------------------

/// **The load-bearing test.** Solve a z-spread from a quote, pin it as the
/// bond's security spread, and reprice: the quote must come back.
///
/// This holds only because the solve measures `τ` with the same function
/// `FlatSpread` applies. Change either side and this breaks, which is the
/// point of asserting it.
#[test]
fn solving_a_z_spread_and_pinning_it_are_inverses() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    let quote = 96.75;

    let s = z_spread_on_curve(&b, &curve, quote, PriceBasis::Dirty, valuation()).expect("brackets");

    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(base_curve()))
        .with_security_spread(
            "TEST-2031",
            Arc::new(Curve::FlatSpread(
                FlatSpread::new(valuation(), s).expect("well formed"),
            )),
        );
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let cash = CollateralSpec::Currency(usd());
    let resolved = view
        .resolve(&RiskFactors::discounted_by(&cash).spread_by("TEST-2031"))
        .expect("resolves");

    let repriced: f64 = b
        .dated_flows_per_100(valuation())
        .into_iter()
        .map(|(date, amount)| amount * resolved.disc.discount(date).expect("in range"))
        .sum();

    assert!(
        (repriced - quote).abs() < 1e-9,
        "z-spread {s} pinned and repriced gives {repriced}, not the quote {quote}"
    );
}

/// A zero spread means the curve already prices the bond: the z-spread of the
/// curve's own price is zero.
#[test]
fn the_curves_own_price_has_no_spread() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    let on_curve: f64 = b
        .dated_flows_per_100(valuation())
        .into_iter()
        .map(|(date, amount)| amount * curve.discount(date).expect("in range"))
        .sum();
    let s =
        z_spread_on_curve(&b, &curve, on_curve, PriceBasis::Dirty, valuation()).expect("brackets");
    assert!(s.abs() < 1e-10, "expected a zero spread, got {s}");
}

/// Cheap to the curve means a positive spread, rich means negative. A measure
/// whose sign disagreed with the market's would be worse than useless.
#[test]
fn a_cheaper_bond_carries_a_wider_spread() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    let cheap =
        z_spread_on_curve(&b, &curve, 92.0, PriceBasis::Dirty, valuation()).expect("brackets");
    let rich =
        z_spread_on_curve(&b, &curve, 108.0, PriceBasis::Dirty, valuation()).expect("brackets");
    assert!(cheap > 0.0, "a cheap bond should trade wide: {cheap}");
    assert!(rich < 0.0, "a rich bond should trade tight: {rich}");
    assert!(cheap > rich);
}

/// The clean-price entry point is the dirty one with accrued added, and
/// nothing else.
#[test]
fn the_clean_entry_point_only_adds_accrued() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    let settle = d(2028, 4, 20);
    let clean = 97.25;
    let from_clean =
        z_spread_on_curve(&b, &curve, clean, PriceBasis::Clean, settle).expect("brackets");
    let from_dirty = z_spread_on_curve(
        &b,
        &curve,
        clean + b.accrued(settle),
        PriceBasis::Dirty,
        settle,
    )
    .expect("brackets");
    assert_eq!(from_clean, from_dirty);
}

/// An unreachable price is a typed error naming the bracket, not a panic and
/// not a NaN.
#[test]
fn an_unreachable_price_is_a_typed_error() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    match z_spread_on_curve(&b, &curve, 1.0e12, PriceBasis::Dirty, valuation()) {
        Err(SpreadSolveError::Unbracketed { lo, hi }) => {
            assert!(lo < hi, "the error should name the searched bracket");
        }
        other => panic!("expected an unbracketed error, got {other:?}"),
    }
}

/// The solve is passive: it records nothing on an open tape.
///
/// A spread is a quoted quantity read off a price, not a differentiated one, so
/// sixty bisection steps must not leave sixty valuations behind for derivatives
/// nothing reads. Asserted through the seam entry point, which is where an
/// active view could leak in.
#[test]
fn the_seam_entry_point_solves_passively() {
    use helixrs::qad::{Adjoint, Tape};

    let b = bond();
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(base_curve()));

    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let lifted = market.lift::<Adjoint<f64>>();
    let view = market.view(&lifted).expect("its own layout");
    let cash = CollateralSpec::Currency(usd());
    let resolved = view
        .resolve(&RiskFactors::discounted_by(&cash))
        .expect("resolves");

    let before = tape.statement_count();
    let s = helixrs::z_spread_with(&b, &resolved, 96.75, PriceBasis::Dirty).expect("brackets");
    let after = tape.statement_count();

    assert_eq!(
        before,
        after,
        "the z-spread solve recorded {} statements",
        after - before
    );
    assert!(s.is_finite());
}

// --- G-spread and I-spread: one kernel, two references ------------------------

/// The two verbs differ by the curve, not the arithmetic. Passed the same
/// curve they must return the same number — if they ever diverge, one of them
/// has grown a second implementation.
#[test]
fn g_and_i_spread_differ_only_by_the_curve() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    let basis = YieldBasis::compounded(b.frequency);
    let g = g_spread(&b, &curve, 96.75, valuation(), basis).expect("solves");
    let i = i_spread(&b, &curve, 96.75, valuation(), basis).expect("solves");
    assert_eq!(g, i, "the same curve must give the same spread");
}

/// A flat curve whose zero rate at maturity equals the bond's own yield leaves
/// no spread. The measure's zero has to be somewhere defensible.
#[test]
fn a_reference_at_the_bonds_own_yield_gives_no_spread() {
    let b = bond();
    let basis = YieldBasis::compounded(b.frequency);
    let dirty = 96.75;

    // The bond's own yield, then a flat curve carrying exactly that rate.
    let y = helixrs::instruments::bonds::yield_from_dirty_price(&b, dirty, valuation(), basis)
        .expect("solves");
    let reference = flat_curve_at(y, basis);
    let flat = reference.view::<f64>();
    let s = spread_over_curve(&b, &flat, dirty, valuation(), basis).expect("solves");
    assert!(s.abs() < 1e-9, "expected no spread, got {s}");
}

/// Both sides are converted onto the bond's basis before subtracting. A curve
/// stores continuous discounting; comparing that with a periodic yield without
/// converting would report a spread that is mostly a units mismatch.
#[test]
fn the_reference_is_converted_onto_the_bonds_basis() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    let at = b.maturity();
    let continuous = curve_yield_at(&curve, at, YieldBasis::continuous()).expect("reads");
    let semi = curve_yield_at(&curve, at, YieldBasis::compounded_at(2.0)).expect("reads");
    let annual = curve_yield_at(&curve, at, YieldBasis::compounded_at(1.0)).expect("reads");

    // Periodic quotes of the same discounting exceed the continuous one, and
    // less frequent compounding exceeds more frequent.
    assert!(semi > continuous, "{semi} vs {continuous}");
    assert!(annual > semi, "{annual} vs {semi}");

    // And the conversion inverts the discounting it came from.
    let tau = DayCountFraction::Act365Fixed.year_fraction(valuation(), at);
    let df: f64 = curve.discount(at).expect("in range");
    assert!(((-continuous * tau).exp() - df).abs() < 1e-12);
}

/// A cheap bond trades wide of its reference, a rich one tight.
#[test]
fn the_spread_over_a_curve_follows_the_price() {
    let b = bond();
    let owned = base_curve();
    let curve = owned.view::<f64>();
    let basis = YieldBasis::compounded(b.frequency);
    let cheap = spread_over_curve(&b, &curve, 92.0, valuation(), basis).expect("solves");
    let rich = spread_over_curve(&b, &curve, 108.0, valuation(), basis).expect("solves");
    assert!(cheap > rich, "cheap {cheap} should be wide of rich {rich}");
}

/// A flat curve at a continuously-compounded `z` expressed on `basis`.
#[allow(
    clippy::match_same_arms,
    reason = "continuous needs no inversion because it is what the curve stores; \
              simple needs none for a different reason, and one arm each is what \
              says so"
)]
fn flat_curve_at(y: f64, basis: YieldBasis) -> Curve {
    // Invert the basis to the continuous rate the curve stores, so the curve's
    // zero rate read back on `basis` is exactly `y`.
    let z = match basis.compounding {
        helixrs::statics::conventions::Compounding::Continuous => y,
        helixrs::statics::conventions::Compounding::Simple => y,
        helixrs::statics::conventions::Compounding::Compounded => {
            basis.per_year * (1.0 + y / basis.per_year).ln()
        }
    };
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 15), d(2036, 1, 15)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("well formed"),
    )
}

/// The z-spread over a market reads exactly what the view-level form reads.
#[test]
fn the_bare_z_spread_reads_as_the_view_level_form() {
    let b = bond();
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(base_curve()));
    let bare = helixrs::z_spread(&b, &market, 96.75, PriceBasis::Dirty, None).expect("brackets");
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let cash = CollateralSpec::Currency(usd());
    let resolved = view
        .resolve(&RiskFactors::discounted_by(&cash))
        .expect("resolves");
    let typed = helixrs::z_spread_with(&b, &resolved, 96.75, PriceBasis::Dirty).expect("brackets");
    assert_eq!(bare, typed);
    // The clean entry point only adds accrued, on both forms.
    let clean = 96.75 - b.accrued(valuation());
    assert_eq!(
        helixrs::z_spread(&b, &market, clean, PriceBasis::Clean, None).expect("brackets"),
        bare
    );
}
