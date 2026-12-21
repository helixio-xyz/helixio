//! The reset step of a P&L attribution: a print the ending market holds and
//! the starting market does not is lifted out of the layout guard as newly
//! published, `reset_pnl` reads it per print — forecast, print, move, risk,
//! P&L — and the ladder walks it first as `ExplainLeg::Resets`.
//!
//! The fixture is a synthetic seasoned SOFR receiver: traded Thursday
//! 24 September 2026, effective Monday 28 September, marked at the 1 October
//! close with three prints accrued. Each row is one day's accrual on 50mm.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::indices::registry;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Curve, CurveId, DayCountFraction, ExplainLeg, FixingStore,
    MarketContext, MarketInputId, PiecewiseDiscount, PnlError, RiskAxis, Scenario, Trade,
    default_order, explain_pnl, market_diff, predicted_pnl, reconcile, reset_pnl,
    swap_builder_on_index,
};
use jiff::civil::Date;

const VAL: (i32, u32, u32) = (2026, 10, 1);

fn valuation() -> Date {
    d(VAL.0, VAL.1, VAL.2)
}

const PRINTS: [(u32, f64); 3] = [(28, 0.0375), (29, 0.0370), (30, 0.0375)];

fn prints(upto: usize) -> FixingStore {
    let obs: Vec<(&str, Date, f64)> = PRINTS[..upto]
        .iter()
        .map(|(day, rate)| ("USD-SOFR", d(2026, 9, *day), *rate))
        .collect();
    FixingStore::from_observations(&obs).expect("well formed")
}

/// A flat continuously-compounded curve referenced at `valuation`.
fn flat(valuation: Date, zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [1, 5, 10, 30]
        .into_iter()
        .map(|years| {
            let date = valuation + jiff::Span::new().years(years);
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation, &pillars).expect("a flat curve"),
    ))
}

fn usd_market(asof: Date, zero: f64, fixings: FixingStore) -> MarketContext {
    let curve = flat(asof, zero);
    MarketContext::new(asof)
        .with_discount(
            CollateralSpec::Currency("USD".parse().unwrap()),
            curve.clone(),
        )
        .with_projection("USD-SOFR", curve)
        .with_fixings(fixings)
}

fn market(fixings: FixingStore) -> MarketContext {
    usd_market(valuation(), 0.039, fixings)
}

fn seasoned() -> AnyInstrument {
    swap_builder_on_index(d(2026, 9, 28), d(2031, 9, 28), "USD-SOFR")
        .expect("a registered index")
        .with_notional(50_000_000.0)
        .with_fixed_rate(0.0466)
        .build()
        .expect("a complete swap")
}

fn book() -> Book {
    Book::new().with(Trade::new("SOFR-5Y-RCV", seasoned(), 1.0))
}

fn value(book: &Book, market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    book.npv_with(&market.view(&lifted).expect("layout"))
        .expect("prices")
}

fn fixing(day: u32) -> MarketInputId {
    MarketInputId::Fixing {
        index: "USD-SOFR".into(),
        date: d(2026, 9, day),
    }
}

// --- the guard's one relaxation -----------------------------------------------

#[test]
fn a_newly_published_print_is_lifted_out_and_the_rest_compared() {
    let before = market(prints(2));
    let after = market(prints(3));
    let diff = market_diff(&before, &after).expect("one new print is not a layout difference");
    assert_eq!(diff.published.len(), 1);
    assert_eq!(diff.published[0].index, "USD-SOFR");
    assert_eq!(diff.published[0].date, d(2026, 9, 30));
    assert_eq!(diff.published[0].rate, 0.0375);
    // The moves cover every input both hold — the two earlier prints among
    // them — and nothing moved.
    assert!(diff.moves.iter().any(|m| m.input == fixing(28)));
    assert!(diff.moves.iter().any(|m| m.input == fixing(29)));
    assert!(diff.moves.iter().all(|m| m.input != fixing(30)));
    assert!(diff.is_still());
}

#[test]
fn a_print_does_not_unpublish() {
    let before = market(prints(3));
    let after = market(prints(2));
    match market_diff(&before, &after) {
        Err(PnlError::LayoutMismatch(m)) => {
            assert_eq!(m.before, Some(fixing(30)), "the span named is the print's");
        }
        other => panic!("expected LayoutMismatch, got {other:?}"),
    }
}

#[test]
fn any_other_difference_is_still_refused() {
    let before = market(prints(2));
    let after = market(prints(3)).with_projection("USD-SOFR-1M", flat(valuation(), 0.04));
    assert!(matches!(
        market_diff(&before, &after),
        Err(PnlError::LayoutMismatch(_))
    ));
}

#[test]
fn markets_on_different_days_get_no_relaxation() {
    let before = usd_market(d(2026, 9, 30), 0.039, prints(2));
    let after = usd_market(valuation(), 0.039, prints(3));
    // The pillars differ by date, so the guard refuses; the newly published
    // print is not lifted out on the way.
    assert!(matches!(
        market_diff(&before, &after),
        Err(PnlError::LayoutMismatch(_))
    ));
    let err = reset_pnl(&book(), &before, &after).expect_err("different days");
    assert!(
        matches!(err, PnlError::ValuationDateMismatch { .. }),
        "{err}"
    );
    assert!(err.to_string().contains("2026-09-30") && err.to_string().contains("2026-10-01"));
}

// --- the reset report ---------------------------------------------------------

#[test]
fn the_rows_reconcile_to_the_step_and_to_risk_times_move() {
    let book = book();
    let before = market(FixingStore::new());
    let after = market(prints(3));
    let report = reset_pnl(&book, &before, &after).expect("reports");
    assert_eq!(report.rows.len(), 3);
    let dates: Vec<Date> = report.rows.iter().map(|r| r.date).collect();
    assert_eq!(dates, vec![d(2026, 9, 28), d(2026, 9, 29), d(2026, 9, 30)]);
    assert!(report.rows.iter().all(|r| r.index == "USD-SOFR"));

    // The starting market does not value — the trade has accrued prints it
    // lacks — so the step starts from the prints standing at their forecasts.
    assert!(matches!(
        helixrs::npv(&before, std::slice::from_ref(&seasoned())),
        Err(e) if e.missing_input().is_some()
    ));
    assert_eq!(report.after, value(&book, &after));
    assert_eq!(report.total, report.after - report.before);
    let magnitude = report.before.abs().max(1.0);
    assert!(
        (report.explained() - report.total).abs() <= 8.0 * f64::EPSILON * magnitude,
        "rows {} vs step {}",
        report.explained(),
        report.total
    );

    // Each row is one day's accrual on 50mm: the prints replaced a forecast
    // near 3.90%, so the moves are small and the first order is nearly all of
    // it. The remainder is the compounding cross-term between prints.
    let (_, risk) = book.risk_on(&after).expect("risks");
    for row in &report.rows {
        assert_eq!(
            row.print,
            PRINTS[usize::try_from(row.date.day() - 28).unwrap()].1
        );
        assert_eq!(row.move_bp, (row.print - row.forecast) * 1e4);
        assert_eq!(
            row.risk_bp,
            risk.get(&fixing(row.date.day().unsigned_abs().into()))
                .expect("a fixing row")
                * 1e-4
        );
        assert!(
            row.risk_bp.abs() > 10.0,
            "{row:?}: one day on 50mm is ~14/bp"
        );
        let first_order = row.move_bp * row.risk_bp;
        let cross_term = (row.pnl - first_order).abs();
        assert!(
            cross_term <= 1e-3 * row.pnl.abs().max(1.0),
            "{row:?}: move × risk {first_order} vs pnl {}",
            row.pnl
        );
    }
}

#[test]
fn the_forecast_is_the_indexs_own() {
    let before = market(FixingStore::new());
    let after = market(prints(3));
    let report = reset_pnl(&book(), &before, &after).expect("reports");
    let sofr = registry::lookup("USD-SOFR").expect("registered");
    let (curve, _) = before
        .curve(&CurveId::Projection("USD-SOFR".to_owned()))
        .expect("pinned");
    let view = curve.view::<f64>();
    // Every print is dated before the curve's reference, which the curve
    // cannot reach: the forecast is the front of the curve, flat backward.
    assert!(matches!(
        sofr.forecast(&view as &dyn helixrs::YieldCurve<f64>, d(2026, 9, 28)),
        Err(helixrs::CurveError::BeforeReference { .. })
    ));
    let front = sofr
        .forecast(&view as &dyn helixrs::YieldCurve<f64>, valuation())
        .expect("a forward at the reference");
    for row in &report.rows {
        assert_eq!(row.forecast, front, "{}", row.date);
    }
    // A flat 3.9% continuously compounded on ACT/365, read simple on SOFR's
    // ACT/360 over one day.
    assert!(
        (front - 0.039 * 360.0 / 365.0).abs() < 1e-5,
        "{front}: the flat curve on the index's own day count"
    );
}

#[test]
fn a_restated_print_is_a_row_with_the_old_value_as_its_forecast() {
    let book = book();
    let before = market(prints(3));
    let restated = FixingStore::from_observations(&[
        ("USD-SOFR", d(2026, 9, 28), 0.0375),
        ("USD-SOFR", d(2026, 9, 29), 0.0380),
        ("USD-SOFR", d(2026, 9, 30), 0.0375),
    ])
    .expect("well formed");
    let after = market(restated);
    let report = reset_pnl(&book, &before, &after).expect("reports");
    assert_eq!(report.rows.len(), 1);
    let row = &report.rows[0];
    assert_eq!(row.date, d(2026, 9, 29));
    assert_eq!(row.forecast, 0.0370);
    assert_eq!(row.print, 0.0380);
    assert_eq!(row.pnl, value(&book, &after) - value(&book, &before));
    assert_eq!(report.total, row.pnl);
}

#[test]
fn nothing_new_is_an_empty_report() {
    let m = market(prints(3));
    let report = reset_pnl(&book(), &m, &m).expect("reports");
    assert!(report.rows.is_empty());
    assert_eq!(report.total, 0.0);
}

// --- the ladder walks the resets first ----------------------------------------

#[test]
fn what_became_known_is_walked_first() {
    let book = book();
    let before = market(prints(2));
    let after = market(prints(3))
        .under(&Scenario::parallel("UP_10BP", 0.001))
        .expect("applies");
    let report = explain_pnl(&book, &before, &after, &default_order()).expect("explains");
    assert_eq!(report.legs[0].0, ExplainLeg::Resets);
    // `before` lacks the 30 September print, which the trade has accrued, so
    // the ladder's start is the value with that print at its forecast.
    assert!(helixrs::npv(&before, std::slice::from_ref(&seasoned())).is_err());
    assert_eq!(report.legs[1].0, ExplainLeg::Axis(default_order()[0]));
    assert_eq!(report.legs.len(), default_order().len() + 2);
    assert_eq!(report.after, value(&book, &after));

    let resets = reset_pnl(&book, &before, &market(prints(3))).expect("reports");
    assert_eq!(
        report.legs[0].1, resets.total,
        "the leg is the report's total"
    );
    let rate = report
        .legs
        .iter()
        .find(|(l, _)| *l == ExplainLeg::Axis(RiskAxis::Rate))
        .map(|(_, v)| *v)
        .expect("a rate leg");
    assert!(rate.abs() > 1_000.0, "{rate}: 10bp on a 5Y 50mm receiver");
    let magnitude = report.before.abs().max(report.after.abs()).max(1.0);
    assert!((report.explained() - report.actual()).abs() <= 8.0 * f64::EPSILON * magnitude);
    for (leg, v) in &report.legs {
        if !matches!(leg, ExplainLeg::Resets | ExplainLeg::Axis(RiskAxis::Rate)) {
            assert_eq!(*v, 0.0, "{leg:?}");
        }
    }
}

#[test]
fn no_new_print_no_resets_leg() {
    let before = market(prints(3));
    let after = before
        .under(&Scenario::parallel("UP_10BP", 0.001))
        .expect("applies");
    let report = explain_pnl(&book(), &before, &after, &default_order()).expect("explains");
    assert!(report.legs.iter().all(|(l, _)| *l != ExplainLeg::Resets));
    let legs: Vec<ExplainLeg> = report.legs.iter().map(|(l, _)| *l).collect();
    let mut expected: Vec<ExplainLeg> = default_order().into_iter().map(ExplainLeg::Axis).collect();
    expected.push(ExplainLeg::Unexplained);
    assert_eq!(legs, expected);
}

#[test]
fn the_prediction_reports_the_reset_step_beside_its_first_order() {
    let book = book();
    let before = market(prints(2));
    let after = market(prints(3));
    let predicted = predicted_pnl(&book, &before, &after).expect("predicts");
    let step = value(&book, &after) - predicted.before;
    assert_eq!(predicted.resets, step);
    let resets = reset_pnl(&book, &before, &after).expect("reports");
    assert_eq!(predicted.before, resets.before);
    assert!(
        predicted.rows.iter().all(|(_, v)| *v == 0.0),
        "nothing else moved"
    );
    assert_eq!(predicted.actual(), step);
    let closing =
        predicted.resets + predicted.first_order() + predicted.quadratic + predicted.residual;
    let magnitude = predicted.before.abs().max(1.0);
    assert!((closing - predicted.actual()).abs() <= 8.0 * f64::EPSILON * magnitude);

    let ladder = explain_pnl(&book, &before, &after, &default_order()).expect("explains");
    let rec = reconcile(&predicted, &ladder);
    assert_eq!(rec.rows.len(), ladder.legs.len());
    let resets = rec
        .rows
        .iter()
        .find(|r| r.leg == ExplainLeg::Resets)
        .expect("a resets row");
    assert_eq!(resets.predicted, step);
    assert_eq!(resets.explained, step);
    assert_eq!(resets.difference, 0.0);
    // The reset leg moves no group: nothing of second order is its.
    assert_eq!(resets.own_gamma, 0.0);
    assert_eq!(resets.cross_gamma, 0.0);
    assert_eq!(resets.residual, 0.0);
}

#[test]
fn the_report_tables_itself() {
    let book = book();
    let (before, after) = (market(prints(2)), market(prints(3)));
    let report = helixrs::reset_pnl(&book, &before, &after).expect("reports");
    let table = report.records();
    assert_eq!(
        table.columns().collect::<Vec<_>>(),
        [
            "index", "date", "forecast", "print", "move_bp", "risk_bp", "pnl"
        ]
    );
    assert_eq!(table.len(), 1);
    assert_eq!(table["index"].text().unwrap()[0], "USD-SOFR");
    assert_eq!(table["date"].dates().unwrap()[0], Some(d(2026, 9, 30)));
    assert_eq!(table["pnl"].numbers().unwrap()[0], report.rows[0].pnl);
    let legs = explain_pnl(&book, &before, &after, &default_order())
        .expect("explains")
        .records();
    assert_eq!(legs.columns().collect::<Vec<_>>(), ["axis", "value"]);
    assert_eq!(legs["axis"].text().unwrap()[0], "resets");
    assert_eq!(legs["value"].numbers().unwrap()[0], report.total);
}
