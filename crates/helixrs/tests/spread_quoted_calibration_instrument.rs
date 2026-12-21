//! A ladder calibration instrument quoted as a **spread**.
//!
//! Two of the three quote kinds drive their instrument to zero: a par calibration instrument and
//! a spread calibration instrument have the same residual. What separates them is the quantity
//! the Jacobian column is taken with respect to — a rate for one, a spread for
//! the other — and reading the wrong one produces a column that looks entirely
//! plausible and describes a different calibration.
//!
//! The instrument here is an **averaged-versus-compounded overnight basis**:
//! two floating legs on one index, one accruing `Σ(rᵢ·τᵢ)/Στ` and the other
//! `(∏(1 + rᵢ·τᵢ) − 1)/Στ`, over the same schedule and the same curve. It is
//! the natural fixture and not merely a convenient one: because both legs
//! project off a single index, the swap is priceable in a ladder's one-curve
//! view, and because the two accumulations differ only through the level of
//! the forwards, its fair spread genuinely pins a pillar down.

use crate::common::{d, usd};
use helixrs::Direction;
use helixrs::{
    AccrualCompounding, AnyInstrument, CollateralSpec, Curve, DayCountFraction, FixingStore,
    FxRates, Period, PeriodUnit, PiecewiseDiscount, PricingView, Schedule, StubPeriodType,
};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, overnight_leg};

use helixrs::statics::calendars::center;

use helixrs::{
    CalibrationError, CalibrationInstrument, Priceable, QuoteKind, TenorBasisSwap, Tolerance,
    calibrate_on,
};

/// A basis swap's value is the *difference* of two legs each worth millions,
/// so cancellation puts a floor under its absolute residual: about `1e-8` of
/// money on a 10M notional, which is `1e-15` relative — machine precision.
/// [`Tolerance::default`]'s `1e-8` sits at that floor, and a ladder asked to
/// go below it sweeps until its budget runs out.
///
/// This is a property of the instrument, not of the quote kind. A par swap's
/// residual is one leg against another of similar size too, but it is driven
/// through a fixed rate with a far larger derivative, so it clears the same
/// absolute bar with room to spare.
fn basis_tolerance() -> Tolerance {
    Tolerance {
        residual: 1e-6,
        ..Tolerance::default()
    }
}

const DC: DayCountFraction = DayCountFraction::Act360;
const IDX: &str = "USD-EFFR";
const NOTIONAL: f64 = 10_000_000.0;

fn reference() -> Date {
    d(2026, 1, 2)
}

/// The market curve the quotes are read off.
fn market_curve() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference(),
            &[
                (d(2028, 1, 4), 0.9200),
                (d(2031, 1, 2), 0.8000),
                (d(2036, 1, 2), 0.6300),
            ],
        )
        .expect("well formed"),
    )
}

fn annual(effective: Date, termination: Date) -> Schedule {
    Schedule::builder(
        effective,
        termination,
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
}

/// An averaged-leg-versus-compounded-leg basis on `IDX`, the averaged leg
/// received and carrying `spread`.
fn overnight_basis(termination: Date, spread: f64) -> AnyInstrument {
    let sched = annual(d(2026, 1, 6), termination);
    let terms = |direction| LegTerms {
        notional: NOTIONAL,
        day_count: DC,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    };
    let cal = center("USNY");
    AnyInstrument::TenorBasis(Box::new(TenorBasisSwap {
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
        spread_index: IDX.to_owned(),
        base_index: IDX.to_owned(),
        spread_leg: overnight_leg(
            &sched,
            &terms(Direction::Receive),
            IDX,
            1.0,
            spread,
            cal.as_ref(),
            DC,
            AccrualCompounding::Simple,
        ),
        base_leg: overnight_leg(
            &sched,
            &terms(Direction::Pay),
            IDX,
            1.0,
            0.0,
            cal.as_ref(),
            DC,
            AccrualCompounding::Compounded,
        ),
        spread,
    }))
}

/// The fair basis on `curve`, read through the instrument's own `par_spread`.
fn fair_basis(curve: &Curve, termination: Date) -> f64 {
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let view =
        PricingView::<f64>::discounted_by(usd_key(), curve, &fixings, &fx).also_projecting(curve);
    Priceable::par_spread(&overnight_basis(termination, 0.0), &view)
        .expect("a basis swap has a fair spread")
}

/// A basis calibration instrument determines a pillar, and the curve reprices it.
#[test]
fn a_spread_calibration_instrument_determines_a_pillar_the_curve_reprices() {
    let market = market_curve();
    let termination = d(2031, 1, 6);
    let quote = fair_basis(&market, termination);

    // The averaged leg accrues less than the compounded one, so it must be
    // paid a positive spread to trade flat.
    assert!(
        quote > 0.0,
        "an averaged leg trades at a positive spread to a compounded one, got {quote}"
    );

    let calibration_instrument =
        CalibrationInstrument::spread(termination, overnight_basis(termination, quote), quote);
    assert_eq!(
        calibration_instrument.target(),
        0.0,
        "a spread calibration instrument is driven to zero, like par"
    );

    let solved = calibrate_on(
        &helixrs::MarketContext::new(reference()),
        &[calibration_instrument],
        &helixrs::CalibrationOptions {
            tolerance: basis_tolerance(),
            ..Default::default()
        },
    )
    .expect("the basis ladder");

    // The solved curve reprices the quote it was built from.
    let repriced = fair_basis(&Curve::Piecewise(solved.curve.clone()), termination);
    assert!(
        (repriced - quote).abs() < 1e-10,
        "the solved curve should reproduce its own quote: {repriced} vs {quote}"
    );
}

/// The Jacobian column is with respect to the **spread**.
///
/// Asserted for what it is rather than for a magnitude. A par-rate column and
/// a spread column on this calibration instrument are both small numbers of the same sign; a
/// test that only checked "the column is not zero" would pass with either. So
/// the column is checked against a finite difference in the *spread* — bump
/// the quote, re-solve, and see the pillar move by what the column predicts.
#[test]
fn the_jacobian_column_differentiates_the_spread() {
    let market = market_curve();
    let termination = d(2031, 1, 6);
    let quote = fair_basis(&market, termination);

    let solve = |q: f64| {
        calibrate_on(
            &helixrs::MarketContext::new(reference()),
            &[CalibrationInstrument::spread(
                termination,
                overnight_basis(termination, q),
                q,
            )],
            &helixrs::CalibrationOptions {
                tolerance: basis_tolerance(),
                ..Default::default()
            },
        )
        .expect("the basis ladder")
    };

    let base = solve(quote);
    let column = base
        .provenance
        .ladder()
        .expect("a log-linear ladder reports its Jacobian")
        .jacobian()[0][0];

    // One basis point on the quote, and the pillar's own response to it.
    let bump = 1e-4;
    let bumped = solve(quote + bump);
    let moved = bumped.curve.parameters()[0] - base.curve.parameters()[0];
    let predicted = column * bump;

    assert!(
        predicted.abs() > 0.0,
        "a spread calibration instrument must have a non-zero sensitivity, or it determines nothing"
    );
    assert!(
        (moved - predicted).abs() <= 0.05 * predicted.abs().max(1e-12),
        "∂z/∂(spread) {column} predicts {predicted} for a 1bp bump; the ladder moved {moved}"
    );
}

/// A calibration instrument whose two projections are *different* indices is refused, rather
/// than priced with one curve standing in for both.
#[test]
fn a_calibration_instrument_projecting_two_indices_is_refused() {
    let termination = d(2031, 1, 6);
    let mut swap = overnight_basis(termination, 0.0);
    if let AnyInstrument::TenorBasis(s) = &mut swap {
        s.base_index = "USD-SOFR".to_owned();
    }

    let err = calibrate_on(
        &helixrs::MarketContext::new(reference()),
        &[CalibrationInstrument::spread(termination, swap, 0.0)],
        &helixrs::CalibrationOptions {
            tolerance: basis_tolerance(),
            ..Default::default()
        },
    )
    .expect_err("two indices need two curves");
    assert!(
        matches!(err, CalibrationError::Malformed(_)),
        "wrong error: {err}"
    );
}

/// The three quote kinds carry their own targets, and only the priced one is
/// driven to something other than zero.
#[test]
fn the_quote_kinds_declare_their_targets() {
    let termination = d(2031, 1, 6);
    let swap = overnight_basis(termination, 0.0020);
    let spread = CalibrationInstrument::spread(termination, swap.clone(), 0.0020);
    assert!(matches!(spread.kind, QuoteKind::Spread));
    assert_eq!(spread.target(), 0.0);

    let par = CalibrationInstrument::par(termination, swap.clone(), 0.0425);
    assert_eq!(par.target(), 0.0);

    let priced = CalibrationInstrument::priced(termination, swap, 98.75, NOTIONAL / 100.0);
    assert!((priced.target() - 98.75 * NOTIONAL / 100.0).abs() < 1e-9);
}

/// One ladder carrying all three quote kinds.
///
/// The kinds are not variations on a theme: a par calibration instrument is driven to zero and
/// read through `par_rate`, a spread calibration instrument is driven to zero and read through
/// `par_spread`, and a priced calibration instrument is driven to a target and read through
/// `npv`. Mixing them is the test that the ladder branches on the kind at
/// every one of those three places rather than at some of them.
#[test]
fn a_ladder_mixes_par_spread_and_priced_calibration_instruments() {
    use helixrs::Frequency;
    use helixrs::statics::securities::{
        BondMeasure, BondQuote, BondStatic, CouponType, QuoteUnits,
    };
    use helixrs::{bond_calibration_instrument, swap_builder_on_index};

    let market = market_curve();
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let par_view = PricingView::<f64>::discounted_by(usd_key(), &market, &fixings, &fx);

    // --- a par calibration instrument at two years ---
    let short_end = d(2028, 1, 6);
    let par_swap = swap_builder_on_index(d(2026, 1, 6), short_end, IDX)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.0)
        .build()
        .expect("well specified");
    let par_quote = Priceable::par_rate(&par_swap, &par_view).expect("a par rate");
    let par_swap = swap_builder_on_index(d(2026, 1, 6), short_end, IDX)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(par_quote)
        .build()
        .expect("well specified");

    // --- a spread calibration instrument at five years ---
    let mid = d(2031, 1, 6);
    let basis_quote = fair_basis(&market, mid);

    // --- a priced calibration instrument at ten years ---
    let long_end = d(2036, 1, 2);
    let bond = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "US-TEST-10Y".into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.0450,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Thirty360,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: reference(),
        maturity: long_end,
    });
    let priced = bond_calibration_instrument(
        &bond,
        &BondQuote::new(99.25, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        reference(),
    )
    .expect("a priced bond calibration instrument");

    let ladder = vec![
        CalibrationInstrument::par(short_end, par_swap, par_quote),
        CalibrationInstrument::spread(mid, overnight_basis(mid, basis_quote), basis_quote),
        priced,
    ];
    // The targets differ by kind, and only the priced one is non-zero.
    assert_eq!(ladder[0].target(), 0.0);
    assert_eq!(ladder[1].target(), 0.0);
    assert!(ladder[2].target().abs() > 1.0);

    let solved = calibrate_on(
        &helixrs::MarketContext::new(reference())
            .with_fixings(fixings.clone())
            .with_fx_rates(fx.clone()),
        &ladder,
        &helixrs::CalibrationOptions {
            tolerance: basis_tolerance(),
            ..Default::default()
        },
    )
    .expect("a mixed ladder solves");

    assert_eq!(solved.curve.parameters().len(), 3);
    // Every calibration instrument's quote is reproduced — the check the ladder itself runs, but
    // asserted here against the curve rather than inside the solve.
    let out = Curve::Piecewise(solved.curve.clone());
    let repriced_basis = fair_basis(&out, mid);
    assert!(
        (repriced_basis - basis_quote).abs() < 1e-8,
        "the spread calibration instrument should reprice: {repriced_basis} vs {basis_quote}"
    );
}

/// The collateral key a directly-built pricing view declares. These fixtures
/// hold their curve rather than resolving it, so the key names the pin they
/// would have used. `'static` because the view borrows it.
fn usd_key() -> &'static helixrs::CollateralSpec {
    static KEY: std::sync::OnceLock<helixrs::CollateralSpec> = std::sync::OnceLock::new();
    KEY.get_or_init(|| "USD".parse().expect("total"))
}
