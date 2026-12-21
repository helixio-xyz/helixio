//! The credit-tagged bond and the floating-rate note, verified against fixed
//! figures recorded at full precision.
//!
//! # The reference fixtures
//!
//! **Risky bond**: valuation
//! 2026-01-01, a 5% annual 30/360 bond 2026→2031 on 1,000,000 face, USD
//! discount from zero rates 3.0% (2031-01-01) and 3.2% (2037-01-01), the
//! issuer's survival `e^{−h·i}` on annual pillars, recovery 40%. Read at
//! full precision: default-free **1,089,314.782021523**, risky at h = 2%
//! **1,029,833.7590603186**; hazard ladder 1 / 100 / 200 / 500 / 1000 bp:
//! 1,089,003.0297973268 / 1,058,864.8792582694 / 1,029,833.7590603186 /
//! 950,593.3196249453 / 841,195.175787262; recovery ladder 0 / 20 / 40 / 60 /
//! 90 %: 994,441.9904952052 / 1,012,137.8747777621 / 1,029,833.7590603186 /
//! 1,047,529.6433428755 / 1,074,073.4697667107; spread ladder 0 / 50 / 200
//! bp: 1,029,833.7590603186 / 1,007,074.1320083189 / 941,966.14996551.
//!
//! **FRN**: EUR-EURIBOR-3M at 25 bp, issued 2026-01-15 for five years on
//! 1,000,000 face, flat 3% discount and projection, resets of 3.0% on
//! 2026-01-13 and 2026-04-13. Each coupon projects over the index's own
//! window (ISDA 2006 §7.1: the rate for the Designated Maturity). Recorded
//! on indexed coupons: **1,011,806.618256146**
//! at issue, **1,011,889.7838616665** on 2026-01-16, **1,011,352.3629173491**
//! on 2026-04-16, and at zero margin, every reset projected,
//! **1,000,001.1261799451**.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::credit::cid;
use crate::common::pricing::{every_mode, npv, try_npv};
use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::{AnyCoupon, AnyInstrument, Book, CurveId, Direction, MarketInputId, Trade};
use helixrs::{DayCountFraction, FixingStore, Frequency, Schedule, Survival};
use jiff::civil::Date;

use helixrs::cashflows::legs::{LegTerms, PaymentRule, ibor_leg_on_index};

use helixrs::Leg;

use helixrs::FlatSpread;

use helixrs::curves::survival::PiecewiseSurvival;

use helixrs::statics::indices::registry as index_registry;
use helixrs::{AnyIndex, IborIndex};

use helixrs::qad::{Adjoint, Tape};
use helixrs::{
    Callability, CallableBond, CollateralSpec, Curve, FixedRateBond, FloatingRateNote,
    MarketContext, PiecewiseDiscount, PricingError, PricingRiskFactors, YieldCurve,
};

/// A curve from continuously-compounded zero rates at dated pillars.
fn from_zeros(valuation: Date, pillars: &[(Date, f64)]) -> Curve {
    let dfs: Vec<(Date, f64)> = pillars
        .iter()
        .map(|(date, z)| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, *date);
            (*date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation, &dfs).expect("curve"))
}

// --- the risky bond ------------------------------------------------------------------

const ENTITY: &str = "ACME";
const ISIN: &str = "CORP1";
const FACE: f64 = 1_000_000.0;

fn risky_valuation() -> Date {
    d(2026, 1, 1)
}

fn usd_curve() -> Curve {
    from_zeros(
        risky_valuation(),
        &[(d(2031, 1, 1), 0.030), (d(2037, 1, 1), 0.032)],
    )
}

fn survival(hazard: f64) -> Survival {
    let pillars: Vec<(Date, f64)> = (1..=12)
        .map(|i| (d(2026 + i, 1, 1), (-hazard * f64::from(i)).exp()))
        .collect();
    Survival::Piecewise(
        PiecewiseSurvival::new(risky_valuation(), &pillars, DayCountFraction::Act365Fixed)
            .expect("survival"),
    )
}

fn corporate() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        risky_valuation(),
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        FACE,
    )
    .expect("well formed")
}

fn tagged() -> CallableBond {
    CallableBond::new(corporate(), Vec::new()).issued_by(cid(ENTITY))
}

fn risky_market(hazard: f64, recovery: Option<f64>, spread: Option<f64>) -> MarketContext {
    let mut m = MarketContext::new(risky_valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(usd_curve()))
        .with_credit_curve(cid(ENTITY), Arc::new(survival(hazard)), recovery);
    if let Some(s) = spread {
        m = m.with_security_spread(
            ISIN,
            Arc::new(Curve::FlatSpread(
                FlatSpread::new(risky_valuation(), s).expect("well formed"),
            )),
        );
    }
    m
}

#[test]
fn the_risky_fixture_reproduces() {
    let m = risky_market(0.02, Some(0.40), None);
    let default_free = npv(&CallableBond::new(corporate(), Vec::new()), &m);
    assert!(
        (default_free - 1_089_314.782_021_523).abs() < 1e-6,
        "default-free {default_free}"
    );
    let risky = npv(&tagged(), &m);
    assert!(
        (risky - 1_029_833.759_060_318_6).abs() < 1e-6,
        "risky {risky}"
    );

    for (hazard, reference) in [
        (0.0001, 1_089_003.029_797_326_8),
        (0.01, 1_058_864.879_258_269_4),
        (0.02, 1_029_833.759_060_318_6),
        (0.05, 950_593.319_624_945_3),
        (0.10, 841_195.175_787_262),
    ] {
        let value = npv(&tagged(), &risky_market(hazard, Some(0.40), None));
        assert!(
            (value - reference).abs() < 1e-6,
            "hazard {hazard}: {value} vs {reference}"
        );
    }
    let mut last = f64::MIN;
    for (recovery, reference) in [
        (0.0, 994_441.990_495_205_2),
        (0.2, 1_012_137.874_777_762_1),
        (0.4, 1_029_833.759_060_318_6),
        (0.6, 1_047_529.643_342_875_5),
        (0.9, 1_074_073.469_766_710_7),
    ] {
        let value = npv(&tagged(), &risky_market(0.02, Some(recovery), None));
        assert!(
            (value - reference).abs() < 1e-6,
            "recovery {recovery}: {value} vs {reference}"
        );
        assert!(value > last, "recovery ladder is strictly increasing");
        last = value;
    }
    // Still below the default-free value at 90%: recovery repays the face,
    // not the coupons, and repays it early.
    assert!(last < default_free);

    for (spread, reference) in [
        (0.0, 1_029_833.759_060_318_6),
        (0.005, 1_007_074.132_008_318_9),
        (0.02, 941_966.149_965_51),
    ] {
        let value = npv(
            &tagged().spread_by(ISIN),
            &risky_market(0.02, Some(0.40), Some(spread)),
        );
        assert!(
            (value - reference).abs() < 1e-6,
            "spread {spread}: {value} vs {reference}"
        );
    }
}

#[test]
fn a_tagged_callable_needs_its_lattice_parameters() {
    // A live call requires a Hull-White lattice with credit.
    let m = risky_market(0.02, Some(0.40), None);
    let callable = CallableBond::new(corporate(), vec![Callability::call(d(2029, 1, 1), 100.0)])
        .issued_by(cid(ENTITY));
    let err = try_npv(&callable, &m).expect_err("no Hull-White parameters");
    assert!(err.to_string().to_lowercase().contains("hull"), "{err}");
    // An empty schedule is the bullet, and prices risky as usual.
    let bullet = CallableBond::new(corporate(), Vec::new()).issued_by(cid(ENTITY));
    assert_eq!(npv(&bullet, &m), npv(&tagged(), &m));
}

#[test]
fn a_tagged_bond_needs_a_market_recovery() {
    let m = risky_market(0.02, None, None);
    let err = try_npv(&tagged(), &m).expect_err("no recovery");
    assert!(
        matches!(err, PricingError::UnsupportedForProduct { entry_point, .. } if entry_point.contains("recovery")),
        "{err}"
    );
}

// --- the floating-rate note ---------------------------------------------------------

const FRN_FACE: f64 = 1_000_000.0;
const MARGIN: f64 = 0.0025;
const INDEX: &str = "EUR-EURIBOR-3M";

fn euribor() -> IborIndex {
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(INDEX) else {
        panic!("a registered term index")
    };
    index
}

fn note(margin: f64) -> FloatingRateNote {
    FloatingRateNote::new(&euribor(), d(2026, 1, 15), d(2031, 1, 15), margin, FRN_FACE)
        .expect("a well-formed note")
}

fn frn_market(valuation: Date, with_fixings: bool) -> MarketContext {
    let curve = from_zeros(valuation, &[(d(2032, 1, 1), 0.030)]);
    let mut m = MarketContext::new(valuation)
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(curve.clone()))
        .with_projection(INDEX, Arc::new(curve));
    if with_fixings {
        let observations: Vec<(&str, Date, f64)> = [d(2026, 1, 13), d(2026, 4, 13)]
            .into_iter()
            .filter(|reset| *reset < valuation)
            .map(|reset| (INDEX, reset, 0.030))
            .collect();
        if !observations.is_empty() {
            m = m.with_fixings(FixingStore::from_observations(&observations).expect("well formed"));
        }
    }
    m
}

#[test]
fn the_note_fixture_reproduces() {
    let n = note(MARGIN);
    let expected = [
        (2026, 1, 15),
        (2026, 4, 15),
        (2026, 7, 15),
        (2026, 10, 15),
        (2027, 1, 15),
        (2027, 4, 15),
        (2027, 7, 15),
        (2027, 10, 15),
        (2028, 1, 17),
        (2028, 4, 18),
        (2028, 7, 17),
        (2028, 10, 16),
        (2029, 1, 15),
        (2029, 4, 16),
        (2029, 7, 16),
        (2029, 10, 15),
        (2030, 1, 15),
        (2030, 4, 15),
        (2030, 7, 15),
        (2030, 10, 15),
        (2031, 1, 15),
    ];
    let schedule = n.schedule();
    assert_eq!(schedule.len(), 21);
    for (date, (y, mo, day)) in schedule.iter().zip(expected) {
        assert_eq!(*date, d(y, mo, day));
    }
    for (valuation, reference) in [
        (d(2026, 1, 15), 1_011_806.618_256_146),
        (d(2026, 1, 16), 1_011_889.783_861_666_5),
        (d(2026, 4, 16), 1_011_352.362_917_349_1),
    ] {
        let value = npv(&n, &frn_market(valuation, true));
        assert!(
            (value - reference).abs() < 5e-5,
            "{valuation}: {value} vs {reference}"
        );
    }
}

#[test]
fn a_floater_is_par_plus_its_margin() {
    let m = frn_market(d(2026, 1, 15), true);
    // The identity is on the all-projected leg plus its principal:
    // the same note with no reset realised yet, at zero margin, is par to
    // within the recorded accrual/compounding mismatch.
    let mut projected = note(0.0);
    projected.coupons = Leg::new(
        projected
            .coupons
            .coupons()
            .iter()
            .cloned()
            .map(|c| match c {
                AnyCoupon::Ibor(mut i) => {
                    i.fixing_date = None;
                    AnyCoupon::Ibor(i)
                }
                other => other,
            })
            .collect(),
        Direction::Receive,
    );
    let par = npv(&projected, &m);
    // The note projects over the index's window, and the windows do not tile
    // the accruals where a boundary rolled off a holiday: it misses par by
    // exactly the recorded amount.
    assert!((par - 1_000_001.126_179_945_1).abs() < 1e-6, "par {par}");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&projected.risk_factors().expect("declares"))
        .expect("resolves");
    // And the note's leg is a swap's floating leg on the same schedule: one
    // projection rule for every term coupon.
    let terms = LegTerms {
        notional: FRN_FACE,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    let schedule = Schedule {
        dates: projected.schedule(),
    };
    let windowed = Leg::new(
        ibor_leg_on_index(&schedule, &terms, &euribor(), 1.0, 0.0)
            .coupons()
            .iter()
            .cloned()
            .map(|c| match c {
                AnyCoupon::Ibor(mut i) => {
                    i.fixing_date = None;
                    AnyCoupon::Ibor(i)
                }
                other => other,
            })
            .collect(),
        Direction::Receive,
    );
    let windowed_value = windowed
        .npv(&resolved.disc, &resolved, &resolved.fixings)
        .expect("prices")
        + resolved.disc.discount(d(2031, 1, 15)).expect("in range") * FRN_FACE;
    assert!(
        (windowed_value - par).abs() < 1e-9,
        "the note {par} vs the swap leg {windowed_value}"
    );
    assert!(
        (windowed_value - 1_000_001.126_2).abs() < 5e-5,
        "windowed {windowed_value}"
    );
    // The booked note: its value is exactly affine in the margin, by the
    // leg's own annuity.
    let at_zero = npv(&note(0.0), &m);
    let with_margin = npv(&note(MARGIN), &m);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    // The view carries the declaration it was resolved for, so the instrument
    // that reported it outlives the view rather than being a temporary.
    let declaring = note(0.0);
    let resolved = view
        .resolve(&declaring.risk_factors().expect("declares"))
        .expect("resolves");
    let annuity = note(0.0).coupons.bpv(&resolved.disc).expect("prices") / 1e-4;
    assert!(
        (with_margin - at_zero - MARGIN * annuity).abs() < 1e-6,
        "over zero-margin {} vs margin annuity {}",
        with_margin - at_zero,
        MARGIN * annuity
    );
    // And the realised 3.0% reset sits below the projected forward, so the
    // booked zero-margin note is above the all-projected par.
    assert!(at_zero > par);
}

/// The face pays with the last coupon, on its adjusted payment date. A
/// maturity on a weekend is a coupon rolled to Monday, and the redemption
/// rolls with it rather than paying on the Saturday, a date off a calendar
/// nobody settles on. The amortising arm redeems with the last coupon, and
/// so does the bullet.
#[test]
fn the_bullet_redeems_with_its_last_coupon() {
    // 2028-01-15 is a Saturday: the last coupon rolls to Monday the 17th.
    let weekend = FloatingRateNote::new(&euribor(), d(2026, 1, 15), d(2028, 1, 15), 0.0, FRN_FACE)
        .expect("a well-formed note");
    let weekend = AnyInstrument::FloatingRateNote(Box::new(weekend));
    let legs = weekend.legs().expect("a note hands out its leg");
    let coupons = legs[0].coupons();
    let AnyCoupon::Redemption(redemption) = coupons.last().expect("a leg") else {
        panic!("the last coupon is the redemption");
    };
    let AnyCoupon::Ibor(last) = &coupons[coupons.len() - 2] else {
        panic!("the coupon before it is the last accrual");
    };
    assert_eq!(last.accrual_end, d(2028, 1, 17));
    assert_eq!(last.payment_date, d(2028, 1, 17));
    assert_eq!(
        redemption.payment_date, last.payment_date,
        "the face pays with the last coupon, not on the Saturday it matures"
    );
    // A maturity on a business day is unchanged: the note fixture's dates.
    let plain = AnyInstrument::FloatingRateNote(Box::new(note(0.0)));
    let plain = plain.legs().expect("a note hands out its leg");
    let AnyCoupon::Redemption(r) = plain[0].coupons().last().expect("a leg") else {
        panic!("the last coupon is the redemption");
    };
    assert_eq!(r.payment_date, d(2031, 1, 15));
}

#[test]
fn a_withheld_reset_fails_loud() {
    let err = try_npv(&note(MARGIN), &frn_market(d(2026, 1, 16), false)).expect_err("no fixing");
    match err {
        PricingError::MarketData(inner) => {
            let text = inner.to_string();
            assert!(
                text.contains(INDEX) && text.contains("2026-01-13"),
                "{text}"
            );
        }
        other => panic!("wrong error: {other}"),
    }
}

#[test]
fn the_note_carries_projection_risk() {
    let m = frn_market(d(2026, 1, 15), true);
    let book = Book::new()
        .with(Trade::new(
            "FRN-001",
            AnyInstrument::FloatingRateNote(Box::new(note(MARGIN))),
            1.0,
        ))
        .reporting_in(eur());
    let (value, risk) = book.risk_on(&m).expect("values and risks");
    assert!((value - npv(&note(MARGIN), &m)).abs() < 1e-6);
    let projection_rows = risk
        .entries()
        .iter()
        .filter(|e| {
            matches!(
                &e.id,
                MarketInputId::CurveNode {
                    curve: CurveId::Projection(_),
                    ..
                }
            ) && e.value != 0.0
        })
        .count();
    assert!(projection_rows > 0);
}

#[test]
fn both_value_identically_in_every_mode() {
    let (a, b, c) = every_mode(&tagged(), &risky_market(0.02, Some(0.40), None));
    assert_eq!(a, b);
    assert_eq!(a, c);
    let (a, b, c) = every_mode(&note(MARGIN), &frn_market(d(2026, 4, 16), true));
    assert_eq!(a, b);
    assert_eq!(a, c);
}

// --- the note's quoted measures -----------------------------------------------
//
// A note is quoted as well as priced. The discount
// margin is the number an FRN trades on; the simple margin is its closed-form
// shortcut; the spread duration is the note's dominant risk.

/// A note quoted at par carries close to its own margin. The two are not equal
/// — a discount margin discounts continuously and the quoted margin accrues on
/// the index basis — but a measure that landed far from it would not be a
/// discount margin.
#[test]
fn a_par_note_quotes_near_its_own_margin() {
    let valuation = d(2026, 1, 15);
    let n = note(MARGIN);
    let market = frn_market(valuation, true);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");

    let dm = n.discount_margin_with(&resolved, 100.0).expect("brackets");
    assert!(
        (dm - MARGIN).abs() < 0.0015,
        "a par note's discount margin {dm} should sit near its quoted margin {MARGIN}"
    );
}

/// The solved margin reprices the quote: apply it to the discounting and the
/// clean price comes back. Without this the number is just a root of something.
#[test]
fn the_discount_margin_reprices_the_quote() {
    let valuation = d(2026, 1, 15);
    let n = note(MARGIN);
    let market = frn_market(valuation, true);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");

    let quote = 99.20;
    let dm = n.discount_margin_with(&resolved, quote).expect("brackets");

    // Reprice by hand at the solved margin, exactly as the solve defines it.
    let reference = valuation;
    let mut pv = 0.0;
    for (date, amount) in n.projected_flows_per_100(&resolved).expect("projects") {
        let tau = helixrs::curves::discount::year_fraction(reference, date).expect("in range");
        let df: f64 = resolved.disc.discount(date).expect("in range");
        pv += amount * df * (-dm * tau).exp();
    }
    let clean = pv - n.accrued_per_100(&resolved).expect("accrues");
    assert!(
        (clean - quote).abs() < 1e-8,
        "margin {dm} reprices to {clean}, not the quote {quote}"
    );
}

/// Cheap trades wide, rich trades tight.
#[test]
fn the_discount_margin_follows_the_price() {
    let valuation = d(2026, 1, 15);
    let n = note(MARGIN);
    let market = frn_market(valuation, true);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");

    let cheap = n.discount_margin_with(&resolved, 96.0).expect("brackets");
    let rich = n.discount_margin_with(&resolved, 103.0).expect("brackets");
    assert!(cheap > rich, "cheap {cheap} should be wide of rich {rich}");
}

/// The solve records nothing: a margin is read off a price, not differentiated.
#[test]
fn the_discount_margin_solves_passively() {
    let valuation = d(2026, 1, 15);
    let n = note(MARGIN);
    let market = frn_market(valuation, true);

    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let lifted = market.lift::<Adjoint<f64>>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");

    let before = tape.statement_count();
    let dm = n.discount_margin_with(&resolved, 99.20).expect("brackets");
    let after = tape.statement_count();
    assert_eq!(
        before,
        after,
        "the discount-margin solve recorded {} statements",
        after - before
    );
    assert!(dm.is_finite());
}

/// The simple margin is the closed form and nothing else — no curve, no
/// projection, no solve.
#[test]
fn the_simple_margin_is_the_pull_to_par_plus_the_margin() {
    let valuation = d(2026, 1, 15);
    let n = note(MARGIN);
    let quote = 98.0;
    let got = n.simple_margin(quote, valuation);
    let years = DayCountFraction::Act360.year_fraction(valuation, d(2031, 1, 15));
    let expected = ((100.0 - quote) / years) / 100.0 + MARGIN;
    assert!((got - expected).abs() < 1e-12, "{got} vs {expected}");

    // A matured note has no life to pull over, so it quotes its own margin.
    assert_eq!(n.simple_margin(quote, d(2031, 6, 1)), MARGIN);
}

/// Spread duration is of order the note's remaining life, and dwarfs its rate
/// duration — the property that makes it the note's dominant risk.
#[test]
fn spread_duration_dominates_the_notes_rate_duration() {
    let valuation = d(2026, 1, 15);
    let n = note(MARGIN);
    let market = frn_market(valuation, true);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");

    let sd = n.spread_duration_with(&resolved).expect("prices");
    assert!(
        (3.5..5.0).contains(&sd),
        "a five-year note's spread duration should be of order its life: {sd}"
    );

    // The same t-weighted moment, computed directly from the projected flows.
    let mut pv_total = 0.0;
    let mut weighted = 0.0;
    for (date, amount) in n.projected_flows_per_100(&resolved).expect("projects") {
        let tau = helixrs::curves::discount::year_fraction(valuation, date).expect("in range");
        let df: f64 = resolved.disc.discount(date).expect("in range");
        pv_total += amount * df;
        weighted += tau * amount * df;
    }
    let direct = weighted / pv_total;
    assert!(
        (sd - direct).abs() < 1e-12,
        "seeded {sd} vs the direct PV-weighted mean time {direct}"
    );
}

// --- the leg a product hands out is the trade ---------------------------------

/// The face is a coupon of the leg, not a term the pricer adds beside it. A
/// `legs()` that omitted it would hand every reader — a cashflow table, a
/// composed leg, a reconciliation — a schedule that is not the note.
#[test]
fn the_notes_leg_carries_its_redemption() {
    let n = note(MARGIN);
    let coupons = n.coupons.coupons();

    // Twenty quarterly accrual periods over the five years, then the face.
    assert_eq!(coupons.len(), 21, "twenty coupons and one redemption");
    assert!(
        matches!(coupons.last(), Some(AnyCoupon::Redemption(_))),
        "the last coupon of the leg is the redemption"
    );
    let Some(AnyCoupon::Redemption(r)) = coupons.last() else {
        panic!("just asserted")
    };
    assert_eq!(r.payment_date, d(2031, 1, 15), "it pays at maturity");
    assert_eq!(r.amount, FRN_FACE, "of the face");

    // And exactly one of them: a second would double the note's value by a
    // discounted face, which is not a rounding difference.
    assert_eq!(
        coupons
            .iter()
            .filter(|c| matches!(c, AnyCoupon::Redemption(_)))
            .count(),
        1,
        "the face enters the leg once"
    );
}

/// The face enters the valuation exactly once. Reconstructed from the leg's
/// *coupon* rows plus one face term, so a pricer that still appended the face
/// beside the leg would show up as a whole discounted face too much.
#[test]
fn the_face_is_paid_once() {
    let n = note(MARGIN);
    let m = frn_market(d(2026, 1, 15), true);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");
    let as_of = resolved.as_of;

    let mut coupons_only = 0.0;
    for coupon in n.coupons.coupons() {
        if matches!(coupon, AnyCoupon::Redemption(_)) || coupon.payment_date() <= as_of {
            continue;
        }
        let flow = coupon
            .project::<f64>(Some(resolved.projection()), &resolved.fixings, as_of)
            .expect("projects");
        coupons_only += flow.amount
            * resolved
                .disc
                .discount(coupon.payment_date())
                .expect("in range");
    }
    let one_face = resolved.disc.discount(d(2031, 1, 15)).expect("in range") * FRN_FACE;

    let whole = npv(&n, &m);
    assert!(
        (whole - (coupons_only + one_face)).abs() < 1e-8,
        "the note is worth {whole}, its coupons plus one face {}",
        coupons_only + one_face
    );
    assert!(
        (whole - (coupons_only + 2.0 * one_face)).abs() > 1.0,
        "a doubled face would be a materially different number, so this check bites"
    );
}

/// Both coupon readers pass the redemption through as a non-IBOR coupon.
#[test]
fn the_redemption_does_not_disturb_the_coupon_readers() {
    // A seasoned note, so there is a running period with real accrued on it.
    let n = note(MARGIN);
    let m = frn_market(d(2026, 2, 15), true);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&n.risk_factors().expect("declares"))
        .expect("resolves");

    let accrued = n.accrued_per_100::<f64>(&resolved).expect("accrues");
    assert!(
        accrued > 0.0,
        "the fixture must season a running period, got {accrued}"
    );

    // `with_gearing` rebuilds the leg from its coupons; the redemption must
    // survive that rebuild ungeared, since a redemption pays a stated amount.
    let geared = note(MARGIN).with_gearing(2.0);
    let coupons = geared.coupons.coupons();
    assert_eq!(coupons.len(), 21, "the rebuild kept every coupon");
    let Some(AnyCoupon::Redemption(r)) = coupons.last() else {
        panic!("the redemption survived the rebuild")
    };
    assert_eq!(r.amount, FRN_FACE, "and was not geared");
}

/// An amortising note carries its profile in the leg: each coupon on its
/// period's fraction, a redemption of every drop at the boundary, the last
/// fraction at maturity. A profile of ones is the bullet, bit for bit.
#[test]
fn an_amortising_note_pays_down_its_leg() {
    let m = frn_market(d(2026, 1, 15), true);
    let bullet = note(0.0025);
    let periods = bullet.schedule().len() - 1;
    let ones = bullet
        .clone()
        .with_amortisation(vec![1.0; periods])
        .expect("a profile of ones");
    assert!(!ones.is_amortising());
    assert_eq!(npv(&ones, &m), npv(&bullet, &m));
    assert_eq!(ones.coupons.coupons().len(), periods + 1);

    let mut profile = Vec::with_capacity(periods);
    let mut alive = 1.0;
    for _ in 0..periods {
        profile.push(alive);
        alive -= 0.04;
    }
    let amortiser = bullet
        .clone()
        .with_amortisation(profile.clone())
        .expect("a falling profile");
    assert!(amortiser.is_amortising());
    let coupons = amortiser.coupons.coupons();
    let notionals: Vec<f64> = coupons
        .iter()
        .filter_map(|c| match c {
            AnyCoupon::Ibor(i) => Some(i.notional),
            _ => None,
        })
        .collect();
    assert_eq!(notionals.len(), periods);
    for (notional, fraction) in notionals.iter().zip(&profile) {
        assert!((notional - FRN_FACE * fraction).abs() < 1e-6);
    }
    let principal: f64 = coupons
        .iter()
        .filter_map(|c| match c {
            AnyCoupon::Redemption(r) => Some(r.amount),
            _ => None,
        })
        .sum();
    assert!((principal - FRN_FACE).abs() < 1e-6, "principal {principal}");
    assert_eq!(
        coupons.len(),
        2 * periods,
        "one redemption per drop plus the last"
    );
    // Payment dates never run backwards through the rebuilt leg.
    let dates: Vec<Date> = coupons.iter().map(AnyCoupon::payment_date).collect();
    assert!(dates.windows(2).all(|w| w[0] <= w[1]));

    // Less face alive is less value, and the face alive steps down.
    let value = npv(&amortiser, &m);
    assert!(value > 0.0 && value < npv(&bullet, &m), "{value}");
    assert_eq!(amortiser.outstanding_fraction(d(2026, 1, 15)), 1.0);
    assert!((amortiser.current_face(d(2026, 6, 1)) - FRN_FACE * profile[1]).abs() < 1e-6);
    assert_eq!(amortiser.outstanding_fraction(d(2031, 1, 15)), 0.0);

    // The refusals are the fixed-rate bond's.
    assert!(
        bullet
            .clone()
            .with_amortisation(vec![1.0; periods - 1])
            .is_err()
    );
    let mut rising = vec![1.0; periods];
    rising[3] = 1.1;
    assert!(bullet.clone().with_amortisation(rising).is_err());
}

// --- the capped and floored note ---------------------------------------------------

fn cap_vols(level: f64) -> helixrs::RateVolSurface {
    helixrs::RateVolSurface::new(
        vec![1.0, 3.0],
        vec![0.25],
        &[vec![level], vec![level * 1.2]],
        helixrs::VolConvention::Normal,
    )
    .expect("well formed")
}

/// A capped coupon pays `min(r, K) = r − max(r − K, 0)`: the capped note is
/// the plain note less a caplet strip on the same coupons, and a geared,
/// spread note prices its cap on the bare fixing at the effective strike.
#[test]
fn a_capped_note_is_the_note_less_its_strip_on_the_same_coupons() {
    use helixrs::{CapFloorKind, InterestRateCapFloor};
    let m = frn_market(d(2026, 1, 2), true).with_cap_vols(eur(), cap_vols(0.008));
    let plain = note(0.0);
    let capped = note(0.0).with_cap(0.03);
    let floored = note(0.0).with_floor(0.02);
    let by_hand = InterestRateCapFloor::on_coupons(
        plain.coupons.coupons().to_vec(),
        0.03,
        CapFloorKind::Cap,
        eur(),
        INDEX,
        plain.tenor_years,
        plain.collateral.clone(),
    )
    .expect("a strip on the note's coupons");
    let (v_plain, v_capped, v_strip) = (npv(&plain, &m), npv(&capped, &m), npv(&by_hand, &m));
    assert!(v_strip > 0.0);
    assert!(
        (v_capped - (v_plain - v_strip)).abs() < 1e-6,
        "capped {v_capped} vs plain {v_plain} − strip {v_strip}"
    );
    assert!(
        npv(&floored, &m) > v_plain,
        "a floor is worth something to the holder"
    );
    // The collar nets the two.
    let collared = note(0.0).with_cap(0.03).with_floor(0.02);
    assert!((npv(&collared, &m) - (v_capped + (npv(&floored, &m) - v_plain))).abs() < 1e-6);
    // Geared and spread: the cap on `g·F + s` at K is `g` caplets on `F` at
    // `(K − s)/g`, priced on the bare fixing.
    let geared = note(MARGIN).with_gearing(1.5).with_cap(0.045);
    let bare = InterestRateCapFloor::on_coupons(
        plain
            .coupons
            .coupons()
            .iter()
            .filter_map(|c| match c {
                AnyCoupon::Ibor(i) => {
                    let mut i = i.clone();
                    i.notional *= 1.5;
                    Some(AnyCoupon::Ibor(i))
                }
                _ => None,
            })
            .collect(),
        (0.045 - MARGIN) / 1.5,
        CapFloorKind::Cap,
        eur(),
        INDEX,
        plain.tenor_years,
        plain.collateral.clone(),
    )
    .expect("a strip");
    let v_geared_plain = npv(&note(MARGIN).with_gearing(1.5), &m);
    assert!(
        (npv(&geared, &m) - (v_geared_plain - npv(&bare, &m))).abs() < 1e-6,
        "the geared cap prices on the bare fixing at the effective strike"
    );
    // The declaration carries the surface only when the note does.
    assert_eq!(plain.risk_factors().expect("declares").cap_vol, None);
    assert_eq!(
        capped.risk_factors().expect("declares").cap_vol,
        Some(eur())
    );
}

#[test]
fn a_capped_note_survives_amortisation_and_refuses_where_it_must() {
    let m = frn_market(d(2026, 1, 2), true).with_cap_vols(eur(), cap_vols(0.008));
    let profile = vec![
        1.0, 1.0, 0.9, 0.9, 0.8, 0.8, 0.7, 0.7, 0.6, 0.6, 0.5, 0.5, 0.4, 0.4, 0.3, 0.3, 0.2, 0.2,
        0.1, 0.1,
    ];
    let capped_then_amortised = note(0.0)
        .with_cap(0.03)
        .with_amortisation(profile.clone())
        .expect("a falling profile");
    let amortised_then_capped = note(0.0)
        .with_amortisation(profile)
        .expect("a falling profile")
        .with_cap(0.03);
    assert_eq!(
        npv(&capped_then_amortised, &m),
        npv(&amortised_then_capped, &m)
    );
    // Without the surface the seam refuses, naming the currency.
    let err = try_npv(&note(0.0).with_cap(0.03), &frn_market(d(2026, 1, 2), true))
        .expect_err("no cap vols");
    assert_eq!(err, PricingError::MissingCapVols { currency: eur() });
    // A tagged note with a cap, and a note geared at zero, refuse by name.
    let tagged = note(0.0).issued_by(cid(ENTITY)).with_cap(0.03);
    let err = try_npv(&tagged, &m).expect_err("a cap on a tagged note");
    assert!(
        matches!(
            err,
            PricingError::UnsupportedForProduct {
                product: "FloatingRateNote",
                ..
            }
        ),
        "{err}"
    );
    let err = try_npv(&note(0.0).with_gearing(0.0).with_cap(0.03), &m).expect_err("no caplet form");
    assert!(
        matches!(
            err,
            PricingError::UnsupportedForProduct {
                product: "FloatingRateNote",
                ..
            }
        ),
        "{err}"
    );
}

/// The same note's leg projected over its accruals instead telescopes to par
/// exactly, not nearly — the identity the index-window reading gives up where
/// boundaries rolled off holidays.
#[test]
fn an_accrual_projected_floater_telescopes_to_par() {
    let m = frn_market(d(2026, 1, 15), true);
    let mut projected = note(0.0);
    projected.coupons = Leg::new(
        projected
            .coupons
            .coupons()
            .iter()
            .cloned()
            .map(|c| match c {
                AnyCoupon::Ibor(mut i) => {
                    i.fixing_date = None;
                    AnyCoupon::Ibor(i)
                }
                other => other,
            })
            .collect(),
        Direction::Receive,
    );
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&projected.risk_factors().expect("declares"))
        .expect("resolves");
    let accrual_projected = Leg::new(
        projected
            .coupons
            .coupons()
            .iter()
            .cloned()
            .map(|c| match c {
                AnyCoupon::Ibor(mut i) => {
                    i.fixing_window = None;
                    AnyCoupon::Ibor(i)
                }
                other => other,
            })
            .collect(),
        Direction::Receive,
    );
    let telescoped = accrual_projected
        .npv(&resolved.disc, &resolved, &resolved.fixings)
        .expect("prices");
    assert!(
        (telescoped - FRN_FACE).abs() < 1e-6,
        "accrual-projected {telescoped}"
    );
}

/// The note's margins over an instrument read exactly what the note reads.
#[test]
fn the_bare_margin_verbs_read_as_the_notes_own() {
    let settlement = d(2026, 1, 15);
    let n = note(0.0050);
    let instrument = AnyInstrument::FloatingRateNote(Box::new(n.clone()));
    let m = frn_market(settlement, true);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&helixrs::PricingRiskFactors::risk_factors(&n).expect("declares"))
        .expect("resolves");
    assert_eq!(
        helixrs::frn_discount_margin(&instrument, &m, 99.2).expect("solves"),
        n.discount_margin_with(&resolved, 99.2).expect("solves")
    );
    assert_eq!(
        helixrs::frn_simple_margin(&instrument, 99.2, settlement).expect("a note"),
        n.simple_margin(99.2, settlement)
    );
    assert_eq!(
        helixrs::frn_spread_duration(&instrument, &m).expect("reads"),
        n.spread_duration_with(&resolved).expect("reads")
    );
    let refused = helixrs::pik_capitalisations(&instrument).expect_err("not a PIK bond");
    assert!(matches!(
        refused,
        helixrs::BondReadingError::Product(helixrs::NotTheProduct {
            entry_point: "capitalisations",
            product: "FloatingRateNote",
            ..
        })
    ));
}

/// A note on its own terms accrues under the stated day count over a grid
/// rolled under the stated convention; on the index's own terms it is the
/// plain note, coupon for coupon.
#[test]
fn a_note_on_its_own_terms_accrues_on_them() {
    use helixrs::BusinessDayConvention;
    let index = euribor();
    // 2028-01-15 is a Saturday: Following rolls it to Monday the 17th.
    let (issue, maturity) = (d(2026, 1, 15), d(2028, 1, 15));
    let own = FloatingRateNote::on_terms(
        &index,
        issue,
        maturity,
        0.0,
        FRN_FACE,
        DayCountFraction::Thirty360,
        index.fixing_calendar.as_ref(),
        BusinessDayConvention::Following,
    )
    .expect("a well-formed note");
    let ibor: Vec<&helixrs::cashflows::coupons::IborCoupon> = own
        .coupons
        .coupons()
        .iter()
        .filter_map(|c| match c {
            AnyCoupon::Ibor(i) => Some(i),
            _ => None,
        })
        .collect();
    assert_eq!(ibor.len(), 8);
    for c in &ibor {
        assert_eq!(c.day_count, DayCountFraction::Thirty360);
        assert_eq!(
            c.accrual,
            DayCountFraction::Thirty360.year_fraction(c.accrual_start, c.accrual_end)
        );
        assert_eq!(c.fixing_date, Some(index.fixing_date(c.accrual_start)));
    }
    assert_eq!(ibor.last().expect("coupons").accrual_end, d(2028, 1, 17));

    let same = FloatingRateNote::on_terms(
        &index,
        issue,
        maturity,
        0.0,
        FRN_FACE,
        index.day_count,
        index.fixing_calendar.as_ref(),
        index.business_day_convention,
    )
    .expect("a well-formed note");
    let plain =
        FloatingRateNote::new(&index, issue, maturity, 0.0, FRN_FACE).expect("a well-formed note");
    assert_eq!(same.coupons.coupons(), plain.coupons.coupons());
    assert_ne!(own.coupons.coupons(), plain.coupons.coupons());
}

/// A note's terms that cannot make a note are refused, not panicked on: dates
/// that give no schedule, and an index whose currency code is not one. Each
/// names what was given.
#[test]
fn a_floating_rate_note_refuses_bad_dates_and_a_bad_currency() {
    use helixrs::FloatingRateNoteError;
    use std::error::Error as _;

    for (issue, maturity) in [
        (d(2031, 1, 15), d(2026, 1, 15)),
        (d(2026, 1, 15), d(2026, 1, 15)),
    ] {
        let refused =
            FloatingRateNote::new(&euribor(), issue, maturity, 0.0, FRN_FACE).unwrap_err();
        assert!(
            matches!(&refused, FloatingRateNoteError::Schedule { issue: i, maturity: m, .. } if *i == issue && *m == maturity),
            "{refused}"
        );
        assert!(
            refused.to_string().contains(&maturity.to_string()),
            "{refused}"
        );
        assert!(
            refused.source().is_some(),
            "the schedule's refusal is the cause"
        );
    }

    let mut index = euribor();
    index.currency = "euro".to_owned();
    let refused =
        FloatingRateNote::new(&index, d(2026, 1, 15), d(2031, 1, 15), 0.0, FRN_FACE).unwrap_err();
    assert!(
        matches!(&refused, FloatingRateNoteError::Currency { code, .. } if code == "euro"),
        "{refused}"
    );
    assert!(refused.to_string().contains("\"euro\""), "{refused}");

    // The crate error takes it under `?`.
    let lifted: helixrs::Error = refused.into();
    assert!(matches!(lifted, helixrs::Error::Product(_)));
}
