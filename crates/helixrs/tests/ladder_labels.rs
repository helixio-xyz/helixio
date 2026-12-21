//! A par-ladder row reads by the tenor it was quoted at, and the report table
//! carries the curve and pillar date beside it as columns — so two currencies'
//! ladders in one book tell apart by curve, a four-column positional reading
//! is unchanged, and a report row says exactly what the frame row says.

use std::collections::BTreeSet;
use std::sync::Arc;

use helixrs::market::store::PinnedCurve;
use helixrs::statics::templates::registry;
use helixrs::trading::presets::{DV01, DV01_BUCKETED, NPV, PAR_LADDER};
use helixrs::{
    Aggregation, Basis, Book, CollateralSpec, Column, CurrencyPair, Curve, FxRates, MarketContext,
    Period, RiskAxis, RiskFrame, Scale, Trade, calibrate_on, par_calibration_instruments,
    report_records, swap_builder_on_tenor,
};
use jiff::civil::Date;

fn date(y: i32, m: u32, d: u32) -> Date {
    helixrs::dates::from_ymd(y, m, d).expect("a real date")
}

const VALUATION: (i32, u32, u32) = (2026, 10, 1);
const TENORS: [&str; 4] = ["1Y", "2Y", "5Y", "10Y"];

/// A curve calibrated from par swaps on `template`, carrying its ladder.
fn ladder(template: &str, rates: [f64; 4]) -> PinnedCurve {
    let valuation = date(VALUATION.0, VALUATION.1, VALUATION.2);
    let tenors: Vec<Period> = TENORS
        .iter()
        .map(|t| t.parse().expect("a period"))
        .collect();
    let calibration_instruments =
        par_calibration_instruments(template, valuation, &tenors, &rates, 1.0)
            .expect("calibration_instruments");
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    PinnedCurve::from(Arc::new(Curve::Piecewise(solved.curve.clone())))
        .with_provenance(Arc::new(
            solved.provenance.ladder().expect("a ladder").clone(),
        ))
        .expect("a matching ladder")
}

/// USD SOFR and EUR ESTR curves, each from its own four-calibration instrument ladder.
fn market() -> MarketContext {
    let valuation = date(VALUATION.0, VALUATION.1, VALUATION.2);
    let usd = ladder("USD-SOFR-OIS", [0.0400, 0.0410, 0.0430, 0.0440]);
    let eur = ladder("EUR-ESTR-OIS", [0.0205, 0.0218, 0.0238, 0.0252]);
    MarketContext::new(valuation)
        .with_discount(
            CollateralSpec::Currency("USD".parse().unwrap()),
            usd.clone(),
        )
        .with_projection("USD-SOFR", usd)
        .with_discount(
            CollateralSpec::Currency("EUR".parse().unwrap()),
            eur.clone(),
        )
        .with_projection("EUR-ESTR", eur)
        .with_fx_rates(
            FxRates::from_quotes(&[(
                CurrencyPair::new("EUR".parse().unwrap(), "USD".parse().unwrap()),
                1.165,
            )])
            .expect("well formed"),
        )
}

/// A 5Y receiver in each currency, booked by template, reporting in USD.
fn book() -> Book {
    let valuation = date(VALUATION.0, VALUATION.1, VALUATION.2);
    let swap = |code: &str, index: &str, rate: f64| {
        let template = registry::lookup(code).expect("a registered template");
        swap_builder_on_tenor(valuation, "5Y".parse().unwrap(), &template, index)
            .expect("a swap")
            .with_notional(10_000_000.0)
            .with_fixed_rate(rate)
            .build()
            .expect("a complete swap")
    };
    Book::new()
        .with(Trade::new(
            "USD-5Y",
            swap("USD-SOFR-OIS", "USD-SOFR", 0.047),
            1.0,
        ))
        .with(Trade::new(
            "EUR-5Y",
            swap("EUR-ESTR-OIS", "EUR-ESTR", 0.024),
            1.0,
        ))
        .reporting_in("USD".parse().unwrap())
}

fn text(table: &helixrs::Records, name: &str) -> Vec<String> {
    match &table.iter().find(|(n, _)| *n == name).expect("a column").1 {
        Column::Text(v) => v.clone(),
        other => panic!("{name} is not a text column: {other:?}"),
    }
}

fn dates(table: &helixrs::Records, name: &str) -> Vec<Option<Date>> {
    match &table.iter().find(|(n, _)| *n == name).expect("a column").1 {
        Column::Date(v) => v.clone(),
        other => panic!("{name} is not a date column: {other:?}"),
    }
}

#[test]
fn two_currencies_ladders_tell_apart_by_curve() {
    let market = market();
    let rows = book().report_on(&market, &[PAR_LADDER]).expect("reports");
    let table = report_records(&rows);
    assert_eq!(
        table.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        ["measure", "label", "value", "scale", "curve", "date"]
    );
    let labels = text(&table, "label");
    let curves = text(&table, "curve");
    // Every row reads by its tenor; both ladders have a 5Y row.
    assert!(
        labels.iter().all(|l| TENORS.contains(&l.as_str())),
        "{labels:?}"
    );
    let five_year: BTreeSet<&str> = labels
        .iter()
        .zip(&curves)
        .filter(|(l, _)| *l == "5Y")
        .map(|(_, c)| c.as_str())
        .collect();
    assert_eq!(
        five_year,
        BTreeSet::from(["discount(USD)", "discount(EUR)"])
    );
    // No two rows of the one measure share a (label, curve) pair.
    let keys: BTreeSet<(&str, &str)> = labels
        .iter()
        .zip(&curves)
        .map(|(l, c)| (l.as_str(), c.as_str()))
        .collect();
    assert_eq!(keys.len(), labels.len(), "{labels:?} / {curves:?}");
    // Every row carries its pillar date.
    assert!(dates(&table, "date").iter().all(Option::is_some));
}

#[test]
fn a_report_row_says_what_the_frame_row_says() {
    let market = market();
    let book = book();
    let (npv, risk) = book.risk_on(&market).expect("risks");
    let framed = RiskFrame::new(&risk, npv, &market)
        .read(RiskAxis::Rate, Basis::Par, Aggregation::Ladder, Scale::Bp)
        .expect("a par reading");
    let rows = book.report_on(&market, &[PAR_LADDER]).expect("reports");
    assert_eq!(framed.len(), rows.len());
    let table = report_records(&rows);
    let (labels, curves, pillars) = (
        text(&table, "label"),
        text(&table, "curve"),
        dates(&table, "date"),
    );
    for (i, (label, value)) in framed.iter().enumerate() {
        assert_eq!(labels[i], label.to_string());
        assert_eq!(curves[i], label.curve().map_or_default(ToString::to_string));
        assert_eq!(pillars[i], label.date());
        assert_eq!(rows[i].value, *value);
    }
}

#[test]
fn a_total_and_a_bucket_carry_no_curve_or_date() {
    let market = market();
    let rows = book()
        .report_on(&market, &[NPV, DV01, DV01_BUCKETED])
        .expect("reports");
    let table = report_records(&rows);
    let measures = text(&table, "measure");
    let curves = text(&table, "curve");
    let pillars = dates(&table, "date");
    assert!(measures.iter().any(|m| m == "DV01_BUCKETED"));
    for (i, measure) in measures.iter().enumerate() {
        assert_eq!(curves[i], "", "{measure}");
        assert_eq!(pillars[i], None, "{measure}");
    }
    // The first four columns by position are what they always were.
    let by_position: Vec<&Column> = table.iter().map(|(_, c)| c).collect();
    let (Column::Text(m), Column::Text(l), Column::Number(v), Column::Text(s)) = (
        by_position[0],
        by_position[1],
        by_position[2],
        by_position[3],
    ) else {
        panic!("measure, label, value, scale")
    };
    assert_eq!(
        (m.len(), l.len(), v.len(), s.len()),
        (rows.len(), rows.len(), rows.len(), rows.len())
    );
    // A one-number measure has no row of its own; its label is its name.
    assert_eq!(l[0], "npv");
    assert_eq!(s[0], "unit");
}

/// The bucketed reading reports on the market's own input buckets: one row per
/// tenor the curves at risk were quoted at, each pillar's risk under the tenor
/// that solved it, a zero row where the book has none.
#[test]
fn buckets_are_the_tenors_the_market_was_quoted_at() {
    let market = market();
    let book = book();
    let (_, risk) = book.risk_on(&market).expect("prices");
    let frame = RiskFrame::new(&risk, 0.0, &market);
    for basis in [Basis::Zero, Basis::Par] {
        let buckets = frame
            .read(RiskAxis::Rate, basis, Aggregation::Bucketed, Scale::Bp)
            .expect("a reading");
        let labels: Vec<String> = buckets.iter().map(|(l, _)| l.to_string()).collect();
        assert_eq!(labels, TENORS, "{basis}: the sheet's tenors, in order");
        let total = frame
            .read(RiskAxis::Rate, basis, Aggregation::Total, Scale::Bp)
            .expect("a reading")[0]
            .1;
        let summed: f64 = buckets.iter().map(|(_, v)| v).sum();
        assert!(
            (summed - total).abs() <= 1e-9 * total.abs().max(1.0),
            "{basis}"
        );
        // Two five-year swaps: the risk sits in the 5Y bucket, not the next
        // one up, and nothing reaches the ten-year quote.
        let five = buckets[2].1.abs();
        assert!(
            five > 0.9 * total.abs(),
            "{basis}: 5Y holds {five} of {total}"
        );
        assert!(
            buckets[3].1.abs() < 1e-6 * total.abs(),
            "{basis}: 10Y is empty"
        );
    }
    // The report's rows are the frame's.
    let rows = book.report_on(&market, &[DV01_BUCKETED]).expect("reports");
    let table = report_records(&rows);
    assert_eq!(text(&table, "label"), TENORS);
}
