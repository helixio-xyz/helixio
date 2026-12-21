//! A structured note: a leg of composed coupons and the face it redeems.
//!
//! A note on the coupon strip a floating-rate
//! note holds is that note, plain and capped; the note's declaration is read
//! off its coupons; a leg that is not a note's is refused. The issuer's marks:
//! a security spread moves the discounting and not the coupons, the z-spread
//! inverts its own pin, credit weights by survival with recovery of face, and
//! both differentiate to second order.

use crate::common::credit::cid;
use crate::common::{d, valuation};
use std::sync::Arc;

use helixrs::cashflows::legs::{LegTerms, PaymentRule};
use helixrs::market::cms::SwapIndex;
use helixrs::statics::indices::registry as index_registry;
use jiff::civil::Date;

use helixrs::{
    AnyCoupon, AnyIndex, AnyInstrument, Collar, CollateralSpec, Column, Curve, DayCountFraction,
    Direction, FlatHazard, FlatSpread, FloatingRateNote, Leg, MarketContext, PiecewiseDiscount,
    Priceable, PricingRiskFactors, RateVolSurface, Schedule, StructuredNote, StructuredNoteError,
    Survival, VolConvention, YieldCurve, instrument_cashflow_records, note_z_spread_with,
};

const IDX: &str = "EUR-EURIBOR-3M";
const FACE: f64 = 1_000_000.0;

fn eur() -> CollateralSpec {
    CollateralSpec::Currency("EUR".parse().expect("a currency"))
}
fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2032, 1, 6)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    ))
}
fn market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(eur(), curve(0.024))
        .with_projection(IDX, curve(0.028))
        .with_cap_vols(
            "EUR".parse().expect("a currency"),
            RateVolSurface::new(
                vec![0.25, 5.0],
                vec![0.25, 1.0],
                &[vec![0.0080; 2], vec![0.0080; 2]],
                VolConvention::Normal,
            )
            .expect("a flat surface"),
        )
}
fn frn() -> FloatingRateNote {
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(IDX) else {
        panic!("a registered term index")
    };
    FloatingRateNote::new(&index, d(2026, 1, 6), d(2031, 1, 6), 0.0025, FACE)
        .expect("a well-formed note")
}
/// The note's own coupons, without the redemption the note appends.
fn strip(note: &FloatingRateNote) -> Leg {
    let coupons = note
        .coupons
        .coupons()
        .iter()
        .filter(|c| !matches!(c, AnyCoupon::Redemption(_)))
        .cloned()
        .collect();
    Leg::new(coupons, Direction::Receive)
}
fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("a value")
}

#[test]
fn a_note_on_a_floaters_strip_is_the_floater() {
    let m = market();
    let frn = frn();
    let note = StructuredNote::new(&strip(&frn), FACE, eur()).expect("a note");
    assert_eq!(note.maturity, frn.maturity);
    let (a, b) = (npv(&note, &m), npv(&frn, &m));
    assert!((a - b).abs() < 1e-10 * FACE, "{a} against {b}");
    // Capped: the note's coupons carry the collar, the floater a caplet strip.
    let capped_frn = frn.clone().with_cap(0.031);
    let collar = Collar::new(Some(0.031), None).expect("a cap");
    let capped =
        StructuredNote::new(&strip(&frn).with_collar(collar), FACE, eur()).expect("a note");
    let (a, b) = (npv(&capped, &m), npv(&capped_frn, &m));
    assert!((a - b).abs() < 1e-8 * FACE, "{a} against {b}");
    assert!(a < npv(&note, &m));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&note.risk_factors().expect("declares"))
        .expect("resolves");
    let price = note.dirty_price_with(&resolved).expect("a price");
    assert!((price - npv(&note, &m) / FACE * 100.0).abs() < 1e-12);
}

#[test]
fn a_leg_that_is_not_a_notes_is_refused() {
    let leg = strip(&frn());
    assert_eq!(
        StructuredNote::new(&leg, 0.0, eur()),
        Err(StructuredNoteError::NonPositiveFace(0.0))
    );
    assert_eq!(
        StructuredNote::new(&leg.flipped(), FACE, eur()),
        Err(StructuredNoteError::PaidLeg)
    );
    assert_eq!(
        StructuredNote::new(&Leg::new(Vec::new(), Direction::Receive), FACE, eur()),
        Err(StructuredNoteError::EmptyLeg)
    );
}

// --- the issuer's marks ---------------------------------------------------------

const KEY: &str = "NOTE-SPREAD";
const ISSUER: &str = "ACME";

fn flat_spread(s: f64) -> Arc<Curve> {
    Arc::new(Curve::FlatSpread(
        FlatSpread::new(valuation(), s).expect("a spread"),
    ))
}
fn hazard(h: f64) -> Arc<Survival> {
    Arc::new(Survival::FlatHazard(
        FlatHazard::new(valuation(), h, DayCountFraction::Act365Fixed).expect("a curve"),
    ))
}
/// The note market with swaption vols for CMS coupons, a spread under
/// [`KEY`] and the issuer's credit.
fn marked_market(spread: f64, h: f64, recovery: Option<f64>) -> MarketContext {
    let eur_ccy = "EUR".parse().expect("a currency");
    market()
        .with_projection("EUR-EURIBOR-6M", curve(0.029))
        .with_swaption_vols(
            eur_ccy,
            RateVolSurface::new(
                vec![0.25, 1.0, 10.0],
                vec![1.0, 10.0],
                &[vec![0.0080; 2], vec![0.0080; 2], vec![0.0080; 2]],
                VolConvention::Normal,
            )
            .expect("a flat surface"),
        )
        .with_security_spread(KEY, flat_spread(spread))
        .with_credit_curve(cid(ISSUER), hazard(h), recovery)
}
/// A CMS 10Y − 2Y steepener paying twice the spread floored at 20bp, five
/// annual coupons on the face.
fn steepener() -> StructuredNote {
    let index = |tenor: &str| {
        SwapIndex::new("EUR-EURIBOR-6M-IRS", tenor.parse().expect("a tenor")).expect("an index")
    };
    let schedule = Schedule {
        dates: (0..6).map(|y| d(2026 + y, 3, 16)).collect(),
    };
    let leg = helixrs::cms_spread_leg(
        &schedule,
        &LegTerms {
            notional: FACE,
            day_count: DayCountFraction::Act360,
            currency: "EUR".parse().expect("a currency"),
            direction: Direction::Receive,
            payment: PaymentRule::none(),
        },
        &index("10Y"),
        &index("2Y"),
        0.6,
        2.0,
        0.0,
        0.01,
    )
    .with_collar(Collar::new(None, Some(0.002)).expect("a floor"));
    StructuredNote::new(&leg, FACE, eur()).expect("a note")
}
fn records(note: &StructuredNote, m: &MarketContext) -> Result<helixrs::Records, String> {
    let instrument = AnyInstrument::StructuredNote(Box::new(note.clone()));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).map_err(|e| e.to_string())?;
    let resolved = view
        .resolve(&instrument.risk_factors().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    instrument_cashflow_records(&instrument, &resolved).map_err(|e| e.to_string())
}
fn column<'a>(records: &'a helixrs::Records, name: &str) -> &'a [f64] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Number(v))) => v,
        _ => panic!("{name} is not a number column"),
    }
}

/// The spread marks the discounting and nothing else: each CMS coupon — whose
/// annuity reads the discount curve — fixes where the unmarked note's does,
/// and the value is those amounts discounted at `DF·e^{−s·τ}`.
#[test]
fn a_security_spread_moves_the_discounting_not_the_coupons() {
    let s = 0.015;
    let m = marked_market(s, 0.02, Some(0.4));
    let plain = steepener();
    let marked = plain.clone().spread_by(KEY);
    let (rows, marked_rows) = (
        records(&plain, &m).expect("a table"),
        records(&marked, &m).expect("a table"),
    );
    let amounts = column(&rows, "amount");
    assert_eq!(amounts, column(&marked_rows, "amount"));
    // The marked table sums to the marked value, as the plain one to its own.
    let marked_value = npv(&marked, &m);
    let pv: f64 = column(&marked_rows, "pv").iter().sum();
    assert!(
        (pv - marked_value).abs() < 1e-8,
        "{pv} against {marked_value}"
    );
    // And that value is the plain amounts on the spread discounting.
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&plain.risk_factors().expect("declares"))
        .expect("resolves");
    let payments: Vec<Option<Date>> = match rows.iter().find(|(n, _)| *n == "payment_date") {
        Some((_, Column::Date(v))) => v.clone(),
        _ => panic!("no payment dates"),
    };
    let expected: f64 = amounts
        .iter()
        .zip(&payments)
        .map(|(a, date)| {
            let date = date.expect("a payment date");
            let tau = helixrs::curves::discount::year_fraction(valuation(), date).expect("a time");
            a * resolved.disc.discount(date).expect("a factor") * (-s * tau).exp()
        })
        .sum();
    assert!(
        (marked_value - expected).abs() < 1e-8,
        "{marked_value} against {expected}"
    );
    assert!(marked_value < npv(&plain, &m));
}

/// On an IBOR strip the spread note is the spread-marked floating-rate note.
#[test]
fn a_spread_note_on_a_floaters_strip_is_the_spread_floater() {
    let m = market().with_security_spread(KEY, flat_spread(0.01));
    let frn = frn().spread_by(KEY);
    let note = StructuredNote::new(&strip(&frn), FACE, eur())
        .expect("a note")
        .spread_by(KEY);
    let (a, b) = (npv(&note, &m), npv(&frn, &m));
    assert!((a - b).abs() < 1e-10 * FACE, "{a} against {b}");
}

/// Solving the z-spread from a price and pinning it as the note's flat
/// security spread reprices the quote; the note's own price solves to zero.
#[test]
fn the_z_spread_inverts_its_pin() {
    let m = marked_market(0.0, 0.02, Some(0.4));
    let note = steepener();
    let z_at = |m: &MarketContext, note: &StructuredNote, price: f64| {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&note.risk_factors().expect("declares"))
            .expect("resolves");
        (
            note_z_spread_with(note, &resolved, price).expect("a spread"),
            note.dirty_price_with(&resolved).expect("a price"),
        )
    };
    let (zero, own) = z_at(&m, &note, 0.0_f64.max(npv(&note, &m) / FACE * 100.0));
    assert!(zero.abs() < 1e-10, "{zero}");
    assert!(own > 0.0);
    let quote = 88.0;
    let (z, _) = z_at(&m, &note, quote);
    assert!(z > 0.0);
    let pinned = marked_market(z, 0.02, Some(0.4));
    let marked = note.clone().spread_by(KEY);
    let (residual, price) = z_at(&pinned, &marked, quote);
    // To the solve's own tolerance: the bisection stops within 1e-12 of the
    // spread, and a 4.5-year note's price moves ~4.5 per unit of it.
    assert!((price - quote).abs() < 1e-8, "{price} against {quote}");
    assert!(residual.abs() < 1e-9, "{residual}");
}

/// Credit weights each flow by survival and pays recovery on the face: at a
/// zero hazard the tagged note is the untagged one, and on an IBOR strip it
/// sits beside the tagged floater. The floater walks its recovery on a 91-day
/// grid from the valuation date, four days before its issue; the note walks
/// its coupon periods from its first accrual start
/// — those four days of recovery (~1.3e-4 of face at a
/// 2% hazard and 40% recovery) are the difference.
#[test]
fn an_issuer_tagged_note_is_survival_weighted() {
    let note = steepener();
    let tagged = note.clone().issued_by(cid(ISSUER));
    let riskless = marked_market(0.0, 0.0, Some(0.4));
    let (a, b) = (npv(&tagged, &riskless), npv(&note, &riskless));
    assert!((a - b).abs() < 1e-9 * FACE, "{a} against {b}");
    let m = marked_market(0.0, 0.03, Some(0.4));
    let risky = npv(&tagged, &m);
    assert!(risky < npv(&note, &m));
    let richer = npv(&tagged, &marked_market(0.0, 0.03, Some(0.6)));
    assert!(richer > risky);

    let m = market().with_credit_curve(cid(ISSUER), hazard(0.02), Some(0.4));
    let frn = frn().issued_by(cid(ISSUER));
    let on_strip = StructuredNote::new(&strip(&frn), FACE, eur())
        .expect("a note")
        .issued_by(cid(ISSUER));
    let (a, b) = (npv(&on_strip, &m), npv(&frn, &m));
    assert!(b > a && b - a < 1.3e-4 * FACE, "{a} against {b}");
}

/// A tagged note refuses a cashflow table and a market without recovery.
#[test]
fn a_tagged_note_refuses_what_it_cannot_carry() {
    let tagged = steepener().issued_by(cid(ISSUER));
    let m = marked_market(0.0, 0.02, Some(0.4));
    assert!(records(&tagged, &m).is_err());
    let no_recovery = marked_market(0.0, 0.02, None);
    let lifted = no_recovery.lift::<f64>();
    let view = no_recovery.view(&lifted).expect("layout");
    assert!(
        view.resolve(&tagged.risk_factors().expect("declares"))
            .and_then(|r| tagged.npv(&r))
            .is_err()
    );
}

/// First and second order: the marked, tagged note's `SecondOrderForward` in the spread,
/// the hazard and the recovery is the central differences'.
#[test]
fn the_issuer_marks_differentiate() {
    let note = steepener().spread_by(KEY).issued_by(cid(ISSUER));
    // A dated spread curve, so its pillars are lifted inputs.
    let base = marked_market(0.0, 0.02, Some(0.4)).with_security_spread(KEY, curve(0.012));
    let ids: Vec<String> = {
        let lifted = base.lift::<f64>();
        base.view(&lifted)
            .expect("layout")
            .input_ids()
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    let value = npv(&note, &base);
    for (label, h) in [
        ("security-spread", 1e-4),
        ("credit", 1e-4),
        ("recovery", 1e-3),
    ] {
        let index = ids
            .iter()
            .position(|id| id.contains(label))
            .unwrap_or_else(|| panic!("{label} in {ids:?}"));
        let forward_value: helixrs::qad::SecondOrderForward<f64> = {
            let lifted = base
                .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
                .expect("its own length");
            let view = base.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&note.risk_factors().expect("declares"))
                .expect("resolves");
            note.npv(&resolved).expect("a value")
        };
        assert!((forward_value.value() - value).abs() < 1e-9 * FACE);
        let at = |x: f64| -> f64 {
            let mut lifted = base.lift::<f64>();
            lifted.parameters_mut()[index] += x;
            let view = base.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&note.risk_factors().expect("declares"))
                .expect("resolves");
            note.npv(&resolved).expect("a value")
        };
        let (up, down) = (at(h), at(-h));
        let first = (up - down) / (2.0 * h);
        let second = (up - 2.0 * value + down) / (h * h);
        assert!(
            (forward_value.first_derivative() - first).abs() < 1e-6 * first.abs().max(1.0),
            "{label}: {} vs {first}",
            forward_value.first_derivative()
        );
        assert!(
            (forward_value.second_derivative() - second).abs() < 1e-3 * second.abs().max(1.0),
            "{label}: {} vs {second}",
            forward_value.second_derivative()
        );
        assert!(first.abs() > 0.0, "{label} moves the note");
    }
}

/// The note's price and z-spread over an instrument read exactly what the
/// note reads on a resolved view.
#[test]
fn the_bare_note_verbs_read_as_the_notes_own() {
    let note = StructuredNote::new(&strip(&frn()), FACE, eur()).expect("a note");
    let instrument = AnyInstrument::StructuredNote(Box::new(note.clone()));
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&PricingRiskFactors::risk_factors(&note).expect("declares"))
        .expect("resolves");
    let dirty = helixrs::note_dirty_price(&instrument, &m).expect("prices");
    assert_eq!(dirty, note.dirty_price_with(&resolved).expect("prices"));
    assert_eq!(
        helixrs::note_z_spread(&instrument, &m, dirty - 0.5).expect("solves"),
        helixrs::note_z_spread_with(&note, &resolved, dirty - 0.5).expect("solves")
    );
}
