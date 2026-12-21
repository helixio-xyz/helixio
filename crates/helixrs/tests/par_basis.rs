//! The par basis, verified against revaluation.
//!
//! A par ladder claims that moving calibration instrument `j`'s quote by one unit moves the book
//! by `ladder[j]`. The check is to move the quote, re-calibrate, re-pin,
//! revalue, and compare — the same standard `calibration_jacobian.rs` holds the
//! Jacobian to, one level up.

use crate::common::{d, eur, valuation};
use std::sync::Arc;

use helixrs::{
    Aggregation, AnyTemplate, Basis, Book, CalibrationInstrument, Curve, CurveId, Label, Measure,
    Period, PeriodUnit, RiskAxis, RiskFrame, Scale, Trade, calibrate_on, spot_effective_date,
    swap_builder_on_index,
};

use helixrs::market::store::PinnedCurve;

use helixrs::statics::templates::registry;

use helixrs::{CollateralSpec, MarketContext};

const NOTIONAL: f64 = 10_000_000.0;
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const TENORS: [i32; 4] = [1, 2, 5, 10];
const IDX: &str = "EUR-ESTR";

fn ladder(quotes: &[f64; 4]) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) =
        match registry::lookup("EUR-ESTR-OIS").expect("a registered template") {
            AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
            _ => panic!("an OIS template"),
        };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    TENORS
        .iter()
        .zip(quotes.iter())
        .map(|(years, quote)| {
            let termination =
                calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
            let swap = swap_builder_on_index(spot, termination, IDX)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            let pillar = swap.final_payment_date().expect("a dated swap");
            CalibrationInstrument::par(pillar, swap, *quote)
        })
        .collect()
}

/// The self-discounting market a ladder builds, with the curve pinned under
/// both roles and sharing one ladder.
fn market_from(quotes: &[f64; 4]) -> MarketContext {
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &ladder(quotes),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let curve = Arc::new(Curve::Piecewise(solved.curve.clone()));
    let provenance = Arc::new(
        solved
            .provenance
            .ladder()
            .expect("a recording scheme reports one")
            .clone(),
    );
    MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency(eur()),
            PinnedCurve::from(Arc::clone(&curve))
                .with_provenance(Arc::clone(&provenance))
                .expect("a matching ladder"),
        )
        .with_projection(
            IDX,
            PinnedCurve::from(curve)
                .with_provenance(provenance)
                .expect("a matching ladder"),
        )
}

/// A seven-year receiver, off the ladder's own pillars.
fn book() -> Book {
    let swap = swap_builder_on_index(d(2026, 1, 6), d(2033, 1, 6), IDX)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.0250)
        .build()
        .expect("well specified");
    Book::new().with(Trade::new("t1", swap, 1.0))
}

fn moved(quotes: &[f64; 4], j: usize, bump: f64) -> [f64; 4] {
    let mut out = *quotes;
    out[j] += bump;
    out
}

/// Every calibration instrument of the par ladder is the book's P&L per unit move in that calibration instrument's
/// quote — checked by moving it and revaluing.
#[test]
fn the_par_ladder_is_what_moving_each_quote_does_to_the_book() {
    let book = book();
    let market = market_from(&ESTR);
    let rows = book
        .report_on(&market, &[Measure::par_ladder(RiskAxis::Rate)])
        .expect("a calibrated market has a par basis");
    assert_eq!(
        rows.len(),
        TENORS.len(),
        "one row per calibration instrument of the ladder"
    );

    let h = 1e-4;
    let value = |quotes: &[f64; 4]| {
        let m = market_from(quotes);
        book.risk_on(&m).expect("prices").0
    };
    for (j, row) in rows.iter().enumerate() {
        let difference = (value(&moved(&ESTR, j, h)) - value(&moved(&ESTR, j, -h))) / (2.0 * h);
        let scale = row.value.abs().max(difference.abs()).max(1.0);
        assert!(
            (row.value - difference).abs() <= 1e-4 * scale,
            "calibration instrument {j} ({}) reports {}, revaluation says {difference}",
            row.label,
            row.value
        );
    }
}

/// The par ladder sums to what a parallel move of **every quote** does.
///
/// Not to the zero total, which is the trap this test exists to mark. The two
/// bases are one gradient in two coordinate systems, so summing a ladder means
/// "shift every coordinate by one", and those are different shifts: a parallel
/// move of par rates is not a parallel move of zero rates. On this fixture they
/// differ by about 0.9%, which is small enough to look like an error tolerance
/// and is not one.
///
/// What is true of each basis is that its own sum is its own parallel shift.
#[test]
fn the_par_ladder_sums_to_a_parallel_move_of_every_quote() {
    let book = book();
    let market = market_from(&ESTR);
    let par: f64 = book
        .report_on(&market, &[Measure::par_ladder(RiskAxis::Rate)])
        .expect("a calibrated market has a par basis")
        .iter()
        .map(|r| r.value)
        .sum();

    let h = 1e-4;
    let shifted = |by: f64| {
        let quotes: [f64; 4] = std::array::from_fn(|i| ESTR[i] + by);
        book.risk_on(&market_from(&quotes)).expect("prices").0
    };
    let difference = (shifted(h) - shifted(-h)) / (2.0 * h);
    assert!(
        (par - difference).abs() <= 1e-4 * difference.abs().max(1.0),
        "par ladder sums to {par}, a parallel quote move says {difference}"
    );

    // And the zero total is a *different* number, because it is a different
    // shift. Asserting the gap rather than ignoring it keeps the distinction
    // from being quietly re-conflated later.
    let zero = book
        .report_on(&market, &[Measure::delta(RiskAxis::Rate)])
        .expect("a zero basis needs no ladder")[0]
        .value;
    assert!(
        (par - zero).abs() > 1e-3 * zero.abs(),
        "par and zero parallel shifts should differ; got {par} and {zero}"
    );
}

/// The bucketed reading partitions the total, and every dated contribution
/// falls in exactly one bucket.
#[test]
fn buckets_partition_the_total() {
    let book = book();
    let market = market_from(&ESTR);
    for basis in [Basis::Zero, Basis::Par] {
        let (_, risk) = book.risk_on(&market).expect("prices");
        let frame = RiskFrame::new(&risk, 0.0, &market);
        let total = frame
            .read(RiskAxis::Rate, basis, Aggregation::Total, Scale::Unit)
            .expect("a reading")[0]
            .1;
        let buckets = frame
            .read(RiskAxis::Rate, basis, Aggregation::Bucketed, Scale::Unit)
            .expect("a reading");
        let summed: f64 = buckets.iter().map(|(_, v)| v).sum();
        assert!(
            (summed - total).abs() <= 1e-6 * total.abs().max(1.0),
            "{basis}: buckets sum to {summed}, total is {total}"
        );
        assert!(
            buckets.iter().all(|(l, _)| matches!(l, Label::Bucket(_))),
            "{basis}: every bucketed row carries a bucket label"
        );
    }
}

/// Caller edges bucket the same total, labelled by the edge each runs to, and
/// the fixed ladder's own edges read as its buckets do.
#[test]
fn caller_edges_partition_the_total() {
    let book = book();
    let market = market_from(&ESTR);
    let (_, risk) = book.risk_on(&market).expect("prices");
    let frame = RiskFrame::new(&risk, 0.0, &market);
    let y = |n| Period::new(n, PeriodUnit::Year);
    for basis in [Basis::Zero, Basis::Par] {
        let total = frame
            .read(RiskAxis::Rate, basis, Aggregation::Total, Scale::Bp)
            .expect("a reading")[0]
            .1;
        let rows = frame
            .read_buckets(
                RiskAxis::Rate,
                basis,
                &[Period::new(18, PeriodUnit::Month), y(3)],
                Scale::Bp,
            )
            .expect("a reading");
        let summed: f64 = rows.iter().map(|(_, v)| v).sum();
        assert!(
            (summed - total).abs() <= 1e-9 * total.abs().max(1.0),
            "{basis}: {summed} vs {total}"
        );
        let fixed = frame
            .read(RiskAxis::Rate, basis, Aggregation::Bucketed, Scale::Bp)
            .expect("a reading");
        let same = frame
            .read_buckets(
                RiskAxis::Rate,
                basis,
                &[y(1), y(2), y(5), y(10), y(30)],
                Scale::Bp,
            )
            .expect("a reading");
        let as_text = |rows: &[(Label, f64)]| {
            rows.iter()
                .map(|(l, v)| (l.to_string().to_lowercase(), *v))
                .collect::<Vec<_>>()
        };
        assert_eq!(as_text(&fixed), as_text(&same), "{basis}");
    }
    for edges in [
        vec![],
        vec![y(2), y(2)],
        vec![Period::new(1, PeriodUnit::Term)],
    ] {
        assert!(
            frame
                .read_buckets(RiskAxis::Rate, Basis::Zero, &edges, Scale::Unit)
                .is_err()
        );
    }
}

/// Two roles' pillars merge into one set of par columns rather than two.
///
/// The self-discounting curve is pinned as both the discount and the projection
/// curve, so the risk vector carries entries under *both* identities. They flip
/// through the ladder they share and land on the same columns, so the ladder
/// comes back with one row per calibration instrument. Keyed by role instead, the same book would
/// report twice as many rows, each carrying half the exposure.
#[test]
fn two_roles_merge_into_one_set_of_par_columns() {
    let book = book();
    let market = market_from(&ESTR);
    let (_, risk) = book.risk_on(&market).expect("prices");

    // Both roles genuinely contribute: this is what makes the merge non-trivial.
    let roles: std::collections::BTreeSet<&CurveId> =
        risk.entries().iter().filter_map(|e| e.id.curve()).collect();
    assert!(
        roles.iter().any(|c| matches!(c, CurveId::Discount(_)))
            && roles.iter().any(|c| matches!(c, CurveId::Projection(_))),
        "the fixture must exercise both roles, found {roles:?}"
    );

    let rows = book
        .report_on(&market, &[Measure::par_ladder(RiskAxis::Rate)])
        .expect("a calibrated market has a par basis");
    assert_eq!(
        rows.len(),
        TENORS.len(),
        "two roles produced {} columns for a {}-calibration instrument ladder",
        rows.len(),
        TENORS.len()
    );
}

/// A par basis over a hand-pinned curve refuses by name rather than reporting a
/// ladder that describes only part of the book.
#[test]
fn a_par_basis_without_a_ladder_fails_loud() {
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &ladder(&ESTR),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let bare = Arc::new(Curve::Piecewise(solved.curve));
    let market = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&bare))
        .with_projection(IDX, bare);
    let err = book()
        .report_on(&market, &[Measure::par_ladder(RiskAxis::Rate)])
        .expect_err("a hand-pinned curve has no ladder");
    match err {
        helixrs::RiskError::NoLadder { curve } => {
            assert!(matches!(
                curve,
                CurveId::Discount(_) | CurveId::Projection(_)
            ));
        }
        other => panic!("wrong error: {other}"),
    }
}

/// Several readings of one pass, and the spelling that names each of them.
#[test]
fn many_readings_share_one_pass_and_each_has_one_spelling() {
    let market = market_from(&ESTR);
    let measures = [
        Measure::Npv,
        Measure::delta(RiskAxis::Rate),
        "delta:rate:zero:by_curve".parse().expect("a measure"),
        "delta:rate:par:bucketed".parse().expect("a measure"),
        Measure::par_ladder(RiskAxis::Rate),
    ];
    let rows = book().report_on(&market, &measures).expect("one pass");
    // Every measure produced at least one row, and the NPV exactly one.
    for m in &measures {
        assert!(rows.iter().any(|r| r.measure == *m), "{m} produced no rows");
    }
    assert_eq!(rows.iter().filter(|r| r.measure == Measure::Npv).count(), 1);

    // The bare form, with no basis named, parses to the plain rate delta.
    assert_eq!(
        "delta:rate".parse::<Measure>().expect("a measure"),
        Measure::delta(RiskAxis::Rate)
    );
    for m in &measures {
        assert_eq!(
            m.to_string().parse::<Measure>().expect("round trips"),
            *m,
            "{m} does not round trip"
        );
    }
    assert!("delta:rate:sideways".parse::<Measure>().is_err());
    assert!("delta:rate:par:weekly".parse::<Measure>().is_err());
    // The prefix folds case as every segment does.
    for (upper, lower) in [
        ("DELTA:rate:par", "delta:rate:par"),
        ("Delta:RATE", "delta:rate"),
    ] {
        assert_eq!(
            upper.parse::<Measure>().expect("a measure"),
            lower.parse::<Measure>().expect("a measure"),
            "{upper}"
        );
    }
}

/// A measure read per basis point is the natural reading × 1e-4, row for
/// row, and its spelling carries the unit last so a row states its unit.
#[test]
fn a_basis_point_unit_scales_every_row_and_spells_itself_last() {
    let market = market_from(&ESTR);
    let natural = Measure::par_ladder(RiskAxis::Rate);
    let per_bp = natural.per_basis_point();
    assert_eq!(per_bp.to_string(), "delta:rate:par:ladder:bp");
    assert_eq!(
        "delta:rate:par:ladder:bp".parse::<Measure>().unwrap(),
        per_bp
    );
    let rows = book()
        .report_on(&market, &[natural, per_bp])
        .expect("one pass");
    let (nat, bp): (Vec<_>, Vec<_>) = rows.iter().partition(|r| r.measure == natural);
    assert_eq!(nat.len(), bp.len());
    assert!(!nat.is_empty());
    for (n, b) in nat.iter().zip(&bp) {
        assert_eq!(n.label, b.label);
        assert!((n.value * 1e-4 - b.value).abs() <= 1e-12 * n.value.abs().max(1.0));
    }

    // The unit after an omitted basis and aggregation, and nowhere else.
    let bare = "delta:rate:bp".parse::<Measure>().expect("a measure");
    assert_eq!(bare, Measure::delta(RiskAxis::Rate).per_basis_point());
    assert_eq!(bare.to_string(), "delta:rate:bp");
    assert!("delta:bp:rate".parse::<Measure>().is_err());
    assert!("delta:rate:bp:par".parse::<Measure>().is_err());
    let err = "delta:rate:par:ladder:pip".parse::<Measure>().unwrap_err();
    assert!(err.to_string().contains("[:<scale>]"), "{err}");
    assert!(err.to_string().contains("a scale in unit"), "{err}");

    // NPV takes no unit; the spelling without one is what it always was.
    assert_eq!(Measure::Npv.per_basis_point(), Measure::Npv);
    for spelling in [
        "delta:rate",
        "delta:rate:par",
        "delta:rate:par:ladder",
        "delta:rate:zero:by_curve",
    ] {
        let m: Measure = spelling.parse().expect("a measure");
        assert_eq!(m.to_string(), spelling);
    }
}
