//! A bond as a calibration instrument.
//!
//! A par instrument targets zero value. A bond targets its quoted price.
//! The calibration instrument type determines the solve target, the Jacobian calculation
//! and the repricing check.

use crate::common::{d, valuation};
use jiff::civil::Date;

use helixrs::{
    AnyInstrument, DayCountFraction, FixedRateBond, Frequency, dirty_price, spot_effective_date,
    swap_builder_on_index,
};

use helixrs::statics::securities::{BondMeasure, BondQuote, BondStatic, CouponType, QuoteUnits};

use helixrs::{
    BondCalibrationInstrumentError, CalibrationInstrument, QuoteKind, bond_calibration_instrument,
    calibrate_on,
};

fn stat(id: &str, coupon: f64, maturity: Date) -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: coupon,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Thirty360,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: valuation(),
        maturity,
    })
}

fn quote(value: f64, measure: BondMeasure, units: QuoteUnits) -> BondQuote {
    BondQuote::new(value, measure, units)
}

fn solve(calibration_instruments: &[CalibrationInstrument]) -> helixrs::Calibrated {
    calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the ladder solves")
}

/// The curve reprices the bond it was built from. Everything else here is
/// commentary on this.
#[test]
fn the_curve_reprices_the_bond_it_was_built_from() {
    let s = stat("BOND-5Y", 0.04, d(2031, 1, 2));
    let calibration_instrument = bond_calibration_instrument(
        &s,
        &quote(97.5, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");
    assert!(
        matches!(calibration_instrument.kind, QuoteKind::Priced { .. }),
        "a bond is a priced calibration instrument"
    );
    let target = calibration_instrument.target();

    let solved = solve(std::slice::from_ref(&calibration_instrument));
    let curve = solved.curve.view::<f64>();
    let AnyInstrument::Callable(ref bond) = *calibration_instrument.instrument else {
        panic!("a bullet")
    };
    let repriced: f64 =
        helixrs::instruments::bonds::curve_npv(&bond.bond, &curve, valuation()).expect("prices");
    assert!(
        (repriced - target).abs() < 1e-6,
        "the curve should reprice the bond to {target}, got {repriced}"
    );
    assert_eq!(solved.solves.len(), 1);
}

/// A yield-typed quote and the price it implies are the same calibration instrument — the
/// identity that says the conversion at construction is the only difference.
#[test]
fn a_yield_quote_and_the_price_it_implies_agree() {
    use helixrs::YieldBasis;

    let s = stat("BOND-7Y", 0.035, d(2033, 1, 2));
    let bond = FixedRateBond::from_static(&s).expect("materialises");
    let y = 0.042;
    let basis = YieldBasis::compounded(bond.frequency);
    let implied_dirty: f64 = dirty_price(&bond, y, valuation(), basis);

    let from_yield = bond_calibration_instrument(
        &s,
        &quote(y * 1e4, BondMeasure::Yield, QuoteUnits::BasisPoints),
        valuation(),
    )
    .expect("a calibration instrument");
    let from_price = bond_calibration_instrument(
        &s,
        &quote(
            implied_dirty,
            BondMeasure::DirtyPrice,
            QuoteUnits::PercentOfPar,
        ),
        valuation(),
    )
    .expect("a calibration instrument");

    assert!((from_yield.quote - from_price.quote).abs() < 1e-12);
    assert_eq!(from_yield.pillar, from_price.pillar);

    let a = solve(std::slice::from_ref(&from_yield));
    let b = solve(std::slice::from_ref(&from_price));
    for (p, q) in a.curve.parameters().iter().zip(b.curve.parameters()) {
        assert!((p - q).abs() < 1e-12, "{p} vs {q}");
    }
}

/// Clean and dirty quotes of the same bond differ by exactly the accrued.
#[test]
fn a_clean_quote_is_the_dirty_one_less_accrued() {
    let s = stat("BOND-3Y", 0.05, d(2029, 7, 2));
    let bond = FixedRateBond::from_static(&s).expect("materialises");
    let accrued = bond.accrued(valuation());

    let clean = bond_calibration_instrument(
        &s,
        &quote(98.0, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");
    let dirty = bond_calibration_instrument(
        &s,
        &quote(
            98.0 + accrued,
            BondMeasure::DirtyPrice,
            QuoteUnits::PercentOfPar,
        ),
        valuation(),
    )
    .expect("a calibration instrument");
    assert!((clean.quote - dirty.quote).abs() < 1e-12);
}

/// A spread quote is refused as circular: it presupposes the benchmark the
/// calibration instrument would calibrate.
#[test]
fn a_spread_quote_is_refused_as_circular() {
    let s = stat("BOND-5Y", 0.04, d(2031, 1, 2));
    match bond_calibration_instrument(
        &s,
        &quote(50.0, BondMeasure::Spread, QuoteUnits::BasisPoints),
        valuation(),
    ) {
        Err(BondCalibrationInstrumentError::CircularSpread) => {}
        other => panic!("expected a circularity refusal, got {other:?}"),
    }
}

/// An unsupported measure-and-units pair is refused by name.
#[test]
fn an_unsupported_measure_is_refused_by_name() {
    let s = stat("BOND-5Y", 0.04, d(2031, 1, 2));
    match bond_calibration_instrument(
        &s,
        &quote(97.5, BondMeasure::CleanPrice, QuoteUnits::Amount),
        valuation(),
    ) {
        Err(BondCalibrationInstrumentError::UnsupportedQuote { measure, units }) => {
            assert_eq!(measure, BondMeasure::CleanPrice);
            assert_eq!(units, QuoteUnits::Amount);
        }
        other => panic!("expected an unsupported-quote error, got {other:?}"),
    }
}

/// A priced calibration instrument's quote is the **single source** of its target, so moving the
/// quote moves what the curve solves to — and a misdeclaration is designed out
/// rather than detected.
///
/// This is what the quote-mismatch check cannot do for a priced calibration instrument, and
/// saying so is the point: there is no second number for the declaration to
/// disagree with.
#[test]
fn a_priced_calibration_instruments_target_follows_its_quote() {
    let s = stat("BOND-5Y", 0.04, d(2031, 1, 2));
    let base = bond_calibration_instrument(
        &s,
        &quote(97.5, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");

    let mut moved = base.clone();
    moved.quote += 5.0;
    assert!(
        (moved.target() - base.target() - 5.0 * 100.0 / 100.0).abs() < 1e-9,
        "the target should move with the quote"
    );

    // And the solved curve reprices at the new quote, not the old one.
    let solved = solve(std::slice::from_ref(&moved));
    let curve = solved.curve.view::<f64>();
    let AnyInstrument::Callable(ref bond) = *moved.instrument else {
        panic!("a bullet")
    };
    let repriced: f64 =
        helixrs::instruments::bonds::curve_npv(&bond.bond, &curve, valuation()).expect("prices");
    assert!((repriced - moved.target()).abs() < 1e-6);
    assert!(
        (repriced - base.target()).abs() > 1.0,
        "it did not follow the old quote"
    );
}

/// The money-to-quote scale is the **instrument's**, not the declared quote's.
///
/// A scale derived from the quote — a carried quote over a carried target —
/// cancels the declaration out of the Jacobian read, and the verification then
/// passes even for an incorrect quote.
#[test]
fn the_quote_scale_belongs_to_the_instrument() {
    let s = stat("BOND-5Y", 0.04, d(2031, 1, 2));
    let calibration_instrument = bond_calibration_instrument(
        &s,
        &quote(97.5, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");
    let QuoteKind::Priced {
        money_per_quote, ..
    } = calibration_instrument.kind
    else {
        panic!("a priced calibration instrument")
    };
    // face/100, and nothing to do with the 97.5 that was quoted.
    assert!(
        (money_per_quote - 1.0).abs() < 1e-12,
        "got {money_per_quote}"
    );

    let dearer = bond_calibration_instrument(
        &s,
        &quote(103.0, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");
    let QuoteKind::Priced {
        money_per_quote: other,
        ..
    } = dearer.kind
    else {
        panic!("a priced calibration instrument")
    };
    assert_eq!(
        money_per_quote, other,
        "the scale must not move with the quote"
    );
}

/// The bond calibration instrument carries a Jacobian column, and it is a **price** sensitivity —
/// asserted for what it is, not for a magnitude that could be either.
#[test]
fn the_bond_calibration_instrument_carries_a_price_sensitivity() {
    use helixrs::calibration::Provenance;

    let s = stat("BOND-5Y", 0.04, d(2031, 1, 2));
    let calibration_instrument = bond_calibration_instrument(
        &s,
        &quote(97.5, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");
    let solved = solve(std::slice::from_ref(&calibration_instrument));

    let Provenance::Ladder(ladder) = &solved.provenance else {
        panic!("a log-linear ladder reports a Jacobian")
    };
    assert_eq!(ladder.len(), 1);
    // The declared quote in the provenance is the price, not a rate: a yield
    // for this bond would be a few per cent, a price is near par.
    let entry = &ladder.entries()[0];
    assert!(
        entry.quote > 50.0,
        "the calibration instrument's quote should be a price, got {}",
        entry.quote
    );
}

/// A bond mixes with par calibration instruments in one ladder, and every calibration instrument reprices.
#[test]
fn a_bond_mixes_with_a_swap_calibration_instrument() {
    use helixrs::AnyTemplate;
    use helixrs::instruments::bonds::curve_npv;

    use helixrs::statics::templates::registry;
    use helixrs::{Period, PeriodUnit};

    let AnyTemplate::Ois(t) = registry::lookup("USD-EFFR-OIS").expect("a template") else {
        panic!("an OIS template")
    };
    let spot = spot_effective_date(
        &t.calendar,
        valuation(),
        t.spot_lag,
        t.business_day_convention,
    );
    let termination = t.calendar.advance(
        spot,
        Period::new(2, PeriodUnit::Year),
        t.business_day_convention,
        false,
    );
    let swap = swap_builder_on_index(spot, termination, "USD-EFFR")
        .expect("a registered index")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.031)
        .build()
        .expect("well specified");
    let swap_pillar = {
        use helixrs::AnyCoupon;
        let AnyInstrument::Ois(ref s) = swap else {
            panic!("an OIS")
        };
        s.fixed
            .coupons()
            .iter()
            .map(AnyCoupon::payment_date)
            .max()
            .expect("a coupon")
    };

    let s = stat("BOND-5Y", 0.04, d(2031, 1, 2));
    let bond = bond_calibration_instrument(
        &s,
        &quote(97.5, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");

    // Par calibration instrument first (2y), priced calibration instrument second (5y): pillars in order.
    let calibration_instruments = vec![
        CalibrationInstrument::par(swap_pillar, swap, 0.031),
        bond.clone(),
    ];
    let solved = solve(&calibration_instruments);
    assert_eq!(solved.solves.len(), 2);

    let curve = solved.curve.view::<f64>();
    let AnyInstrument::Callable(ref b) = *bond.instrument else {
        panic!("a bullet")
    };
    let repriced: f64 = curve_npv(&b.bond, &curve, valuation()).expect("prices");
    assert!(
        (repriced - bond.target()).abs() < 1e-6,
        "the bond should reprice at {} in a mixed ladder, got {repriced}",
        bond.target()
    );
}

/// **Two calibration instruments on one pillar date are not refused** — this crate has no
/// duplicate-pillar error.
///
/// Pinned as the behaviour it is rather than left to be discovered: the second
/// calibration instrument solves the same pillar the first did, so the ladder silently returns a
/// curve that reprices only the later one. A caller building a ladder is
/// responsible for distinct pillars.
#[test]
fn two_calibration_instruments_on_one_pillar_are_not_refused_here() {
    let s = stat("BOND-A", 0.04, d(2031, 1, 2));
    let other = stat("BOND-B", 0.06, d(2031, 1, 2));
    let a = bond_calibration_instrument(
        &s,
        &quote(97.5, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");
    let b = bond_calibration_instrument(
        &other,
        &quote(104.0, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("a calibration instrument");
    assert_eq!(a.pillar, b.pillar, "the fixture must collide");

    let outcome = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &[a, b.clone()],
        &helixrs::CalibrationOptions::default(),
    );
    // Either it solves (repricing the last calibration instrument on the shared pillar) or it
    // fails on the second calibration instrument's residual. What it does *not* do is name the
    // collision, and that is the fact this test records.
    match outcome {
        Ok(solved) => assert_eq!(solved.solves.len(), 2),
        Err(e) => {
            let message = e.to_string();
            assert!(
                !message.contains("duplicate"),
                "there is no duplicate-pillar refusal in this crate: {message}"
            );
        }
    }
}

// --- a quote for a later settlement ----------------------------------------------

/// Bonds quoted for **T+1** settlement bootstrap the curve they were priced
/// off, exactly.
///
/// A clean price at T+1 is worth `dirty × DF(T+1)` today, and `DF(T+1)` is on
/// the curve being solved, so no caller can convert it beforehand. The calibration instrument
/// records its settlement and the ladder compares the bond's value forwarded
/// there. Compared with today's value instead, every node on a
/// Treasury ladder sat about 5e-6 from the curve it was priced off.
///
/// One bond is seasoned so that a coupon falls **on** settlement: the buyer at
/// T+1 does not receive it, so it must leave the forwarded value rather than be
/// carried into it.
#[test]
fn a_ladder_quoted_for_a_later_settlement_recovers_its_curve() {
    use helixrs::YieldCurve;
    use helixrs::curves::discount::year_fraction;

    let settlement = d(2026, 1, 5); // T+1 from Friday 2 January
    let rate = 0.04;
    let df = |date: Date| (-rate * year_fraction(valuation(), date).expect("forward")).exp();

    let statics = [
        BondStatic::new(helixrs::BondStaticTerms {
            instrument_id: "SEASONED".into(),
            currency: helixrs::Currency::USD,
            coupon_rate: 0.05,
            coupon_type: CouponType::Fixed,
            day_count: DayCountFraction::Thirty360,
            payment_frequency: Frequency::SemiAnnual,
            face_amount: 100.0,
            issue: d(2025, 7, 5),
            maturity: d(2028, 1, 5),
        }),
        stat("BOND-5Y", 0.04, d(2031, 1, 2)),
        stat("BOND-10Y", 0.045, d(2036, 1, 2)),
    ];
    let quoted = |s: &BondStatic| -> f64 {
        let bond = FixedRateBond::from_static(s).expect("a bond");
        let forward: f64 = bond
            .dated_flows_per_100(settlement)
            .iter()
            .map(|(date, amount)| amount * df(*date))
            .sum::<f64>()
            / df(settlement);
        forward - bond.accrued(settlement)
    };
    let seasoned = FixedRateBond::from_static(&statics[0]).expect("a bond");
    assert!(
        seasoned
            .dated_flows_per_100(valuation())
            .iter()
            .any(|(date, _)| *date == settlement),
        "the fixture must pay a coupon on settlement"
    );

    let calibration_instruments: Vec<CalibrationInstrument> = statics
        .iter()
        .map(|s| {
            bond_calibration_instrument(
                s,
                &quote(quoted(s), BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
                settlement,
            )
            .expect("a calibration instrument")
        })
        .collect();
    let solved = solve(&calibration_instruments);
    let curve = solved.curve.view::<f64>();
    for calibration_instrument in &calibration_instruments {
        let got: f64 = curve
            .discount(calibration_instrument.pillar)
            .expect("prices");
        let want = df(calibration_instrument.pillar);
        assert!(
            (got.ln() - want.ln()).abs() < 1e-10,
            "{}: {got} vs {want}",
            calibration_instrument.pillar
        );
    }

    // The same prices compared with today's value — the calibration instrument as it was — land
    // elsewhere: this is the error the settlement exists to remove.
    let today: Vec<CalibrationInstrument> = calibration_instruments
        .iter()
        .map(|r| {
            CalibrationInstrument::priced(r.pillar, r.instrument.as_ref().clone(), r.quote, 1.0)
        })
        .collect();
    let stale = solve(&today);
    let off = today
        .iter()
        .map(|r| {
            let got: f64 = stale
                .curve
                .view::<f64>()
                .discount(r.pillar)
                .expect("prices");
            (got.ln() - df(r.pillar).ln()).abs()
        })
        .fold(0.0_f64, f64::max);
    assert!(
        off > 1e-6,
        "comparing with today's value should miss, by {off}"
    );
}

#[test]
fn quoted_price_scales_to_the_cash_target() {
    let mut terms = stat("SCALED", 0.04, d(2031, 1, 2));
    terms.face_amount = 1_000.0;
    let input = bond_calibration_instrument(
        &terms,
        &quote(98.0, BondMeasure::DirtyPrice, QuoteUnits::PercentOfPar),
        valuation(),
    )
    .expect("valid price");
    assert_eq!(input.target(), 980.0);
    let fitted = solve(&[input]);
    assert!(fitted.solves[0].residual.abs() < 1e-8);
}
