//! A calibrated inflation curve carries the ladder that
//! produced it, pins under its index, and answers a par reading on the
//! inflation axis.
//!
//! The fixture is the inflation-swap one: valuation 2026-07-01, a 4%
//! discount, USCPI with its base observation printed at 250, and four
//! zero-coupon swaps quoted at the fixture rates.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::lagged_observation;
use helixrs::{
    Aggregation, AnyInstrument, Basis, Book, CalibratedInflation, CalibrationInstrument,
    CollateralSpec, Curve, CurveId, DayCountFraction, FixingStore, Inflation, LevelInterpolation,
    MarketContext, PiecewiseDiscount, PiecewiseInflation, RiskAxis, RiskFrame, Scale, Trade,
    ZeroCouponInflationSwap, calibrate_inflation_on,
};
use jiff::civil::Date;

const INDEX: &str = "USCPI";
const BASE: f64 = 250.0;
const LAG: u32 = 3;
const NOTIONAL: f64 = 10_000_000.0;
const MATURITIES: [(i32, u32, u32); 4] = [(2028, 7, 1), (2029, 7, 1), (2031, 7, 1), (2034, 7, 1)];
const QUOTES: [f64; 4] = [0.0210, 0.0225, 0.0240, 0.0250];

fn valuation() -> Date {
    d(2026, 7, 1)
}
fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = (1..=12)
        .map(|i| {
            let date = d(2026 + i, 7, 1);
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-0.04 * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("well ordered"),
    )
}
fn fixings() -> FixingStore {
    FixingStore::from_observations(&[(INDEX, lagged_observation(valuation(), LAG), BASE)])
        .expect("one observation")
}
fn zcis(maturity: Date, rate: f64) -> ZeroCouponInflationSwap {
    ZeroCouponInflationSwap::new(usd(), INDEX, valuation(), maturity, NOTIONAL, rate, LAG)
}
fn ladder(quotes: &[f64; 4]) -> Vec<CalibrationInstrument> {
    MATURITIES
        .iter()
        .zip(quotes)
        .map(|((y, m, day), q)| {
            let maturity = d(*y, *m, *day);
            CalibrationInstrument::par(
                lagged_observation(maturity, LAG),
                AnyInstrument::ZeroCouponInflationSwap(Box::new(zcis(maturity, *q))),
                *q,
            )
        })
        .collect()
}
fn solve(quotes: &[f64; 4]) -> CalibratedInflation {
    calibrate_inflation_on(
        &helixrs::MarketContext::new(valuation()).with_fixings(fixings().clone()),
        &ladder(quotes),
        &discount(),
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves")
}
fn market_with(curve: impl Into<helixrs::market::store::PinnedInflation>) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve(INDEX, curve)
        .with_fixings(fixings())
}
fn moved(quotes: &[f64; 4], j: usize, bump: f64) -> [f64; 4] {
    let mut out = *quotes;
    out[j] += bump;
    out
}
/// A five-year zero-coupon swap paying fixed at the fixture rate, one unit.
fn book() -> Book {
    Book::new().with(Trade::new(
        "zcis-5y",
        AnyInstrument::ZeroCouponInflationSwap(Box::new(zcis(d(2031, 7, 1), 0.0240))),
        1.0,
    ))
}

#[test]
#[allow(
    clippy::needless_range_loop,
    reason = "the calibration instrument index selects which quote moves and which column is read; an index is the honest spelling"
)]
fn every_jacobian_column_matches_a_re_calibration() {
    let base = solve(&QUOTES);
    let jacobian = base
        .provenance
        .ladder()
        .expect("level interpolation records exact adjoints")
        .jacobian();
    let n = base.curve.parameters().len();
    assert_eq!(jacobian.len(), n);
    let h = 1e-4;
    for j in 0..n {
        let up = solve(&moved(&QUOTES, j, h));
        let down = solve(&moved(&QUOTES, j, -h));
        for p in 0..n {
            let difference = (up.curve.parameters()[p] - down.curve.parameters()[p]) / (2.0 * h);
            let column = jacobian[p][j];
            let scale = column.abs().max(difference.abs()).max(1.0);
            assert!(
                (difference - column).abs() <= 2e-3 * scale,
                "calibration instrument {j}, pillar {p}: re-calibration {difference} vs Jacobian {column}"
            );
        }
    }
}

#[test]
fn a_par_reading_on_the_inflation_axis_is_the_quote_delta() {
    let market = market_with(solve(&QUOTES));
    assert!(
        market
            .provenance(&CurveId::Inflation(INDEX.to_owned()))
            .is_some(),
        "the calibrated curve pinned with its ladder"
    );
    let book = book();
    let (npv, risk) = book.risk_on(&market).expect("prices");
    let frame = RiskFrame::new(&risk, npv, &market);
    let total = frame
        .read(
            RiskAxis::Inflation,
            Basis::Par,
            Aggregation::Total,
            Scale::Unit,
        )
        .expect("a par reading")[0]
        .1;
    let h = 1e-4;
    let value = |bump: f64| {
        let shifted: [f64; 4] = std::array::from_fn(|i| QUOTES[i] + bump);
        book.risk_on(&market_with(solve(&shifted)))
            .expect("prices")
            .0
    };
    let difference = (value(h) - value(-h)) / (2.0 * h);
    let scale = total.abs().max(difference.abs()).max(1.0);
    assert!(
        (total - difference).abs() <= 1e-3 * scale,
        "par total {total} vs re-calibrated difference {difference}"
    );
    assert!(
        total.abs() > 1.0,
        "a five-year swap has inflation risk: {total}"
    );
}

/// The inflation curve solved over a **solved** discount carries that
/// ladder's columns: the book's rate ladder reaches the discount quotes both
/// directly and through the inflation re-solve, and matches revaluation.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "two solves, a market and a revaluation loop, read as one story"
)]
fn a_rate_reading_reaches_the_discount_quotes_through_the_inflation_solve() {
    use helixrs::market::store::PinnedCurve;
    use helixrs::statics::templates::AnyTemplate;
    use helixrs::{Period, PeriodUnit, calibrate_on, spot_effective_date, swap_builder_on_index};
    const SOFR: [f64; 4] = [0.0400, 0.0390, 0.0385, 0.0395];
    let tenors = [1, 2, 5, 10];
    let sofr_ladder = |quotes: &[f64; 4]| -> Vec<CalibrationInstrument> {
        let AnyTemplate::Ois(t) =
            helixrs::statics::templates::registry::lookup("USD-SOFR-OIS").expect("registered")
        else {
            panic!("an OIS template")
        };
        let spot = spot_effective_date(
            &t.calendar,
            valuation(),
            t.spot_lag,
            t.business_day_convention,
        );
        tenors
            .iter()
            .zip(quotes)
            .map(|(y, q)| {
                let end = t.calendar.advance(
                    spot,
                    Period::new(*y, PeriodUnit::Year),
                    t.business_day_convention,
                    false,
                );
                let swap = swap_builder_on_index(spot, end, "USD-SOFR")
                    .expect("a registered index")
                    .with_notional(NOTIONAL)
                    .with_fixed_rate(*q)
                    .build()
                    .expect("well specified");
                CalibrationInstrument::par(swap.final_payment_date().expect("dated"), swap, *q)
            })
            .collect()
    };
    let market_of = |sofr_q: &[f64; 4], cpi_q: &[f64; 4]| {
        let sofr = calibrate_on(
            &helixrs::MarketContext::new(valuation()),
            &sofr_ladder(sofr_q),
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves");
        let curve = Arc::new(Curve::Piecewise(sofr.curve));
        let sofr_ladder_handle = Arc::new(sofr.provenance.ladder().expect("a ladder").clone());
        let inflation = calibrate_inflation_on(
            &helixrs::MarketContext::new(valuation()).with_fixings(fixings().clone()),
            &ladder(cpi_q),
            helixrs::Upstream {
                curve: &curve,
                ladder: Some(&sofr_ladder_handle),
            },
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves");
        MarketContext::new(valuation())
            .with_discount(
                CollateralSpec::Currency(usd()),
                PinnedCurve::from(Arc::clone(&curve))
                    .with_provenance(Arc::clone(&sofr_ladder_handle))
                    .expect("a matching ladder"),
            )
            .with_projection(
                "USD-SOFR",
                PinnedCurve::from(curve)
                    .with_provenance(sofr_ladder_handle)
                    .expect("a matching ladder"),
            )
            .with_inflation_curve(INDEX, inflation)
            .with_fixings(fixings())
    };
    let book = book();
    let market = market_of(&SOFR, &QUOTES);
    let rows = book
        .report_on(&market, &[helixrs::Measure::par_ladder(RiskAxis::Rate)])
        .expect("a par basis");
    assert_eq!(
        rows.len(),
        tenors.len(),
        "one row per SOFR calibration instrument: {rows:?}"
    );
    let h = 1e-4;
    for (j, years) in tenors.iter().enumerate() {
        // Columns come in calibration instrument order, so the j-th row is the j-th SOFR calibration instrument.
        let row = rows.get(j).expect("a SOFR row").value;
        let mut up = SOFR;
        up[j] += h;
        let mut down = SOFR;
        down[j] -= h;
        let difference = (book.risk_on(&market_of(&up, &QUOTES)).expect("prices").0
            - book.risk_on(&market_of(&down, &QUOTES)).expect("prices").0)
            / (2.0 * h);
        let scale = row.abs().max(difference.abs()).max(1.0);
        assert!(
            (row - difference).abs() <= 1e-3 * scale,
            "SOFR {years}Y: ladder {row}, revaluation {difference}"
        );
    }
    // The inflation reading is the inflation quotes alone.
    let cpi = book
        .report_on(
            &market,
            &[helixrs::Measure::par_ladder(RiskAxis::Inflation)],
        )
        .expect("a par basis");
    assert_eq!(cpi.len(), QUOTES.len(), "{cpi:?}");
}

#[test]
fn a_bare_curve_pins_with_no_ladder() {
    let nodes: Vec<(Date, f64)> = (0..14)
        .map(|i| (d(2026 + i, 1, 1), BASE * 1.02_f64.powf(f64::from(i) - 0.5)))
        .collect();
    let bare = Inflation::Piecewise(
        PiecewiseInflation::new(
            valuation(),
            &nodes,
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("curve"),
    );
    let market = market_with(Arc::new(bare));
    assert!(
        market
            .provenance(&CurveId::Inflation(INDEX.to_owned()))
            .is_none()
    );
    let book = book();
    let (npv, risk) = book.risk_on(&market).expect("prices");
    let frame = RiskFrame::new(&risk, npv, &market);
    let err = frame
        .read(
            RiskAxis::Inflation,
            Basis::Par,
            Aggregation::Total,
            Scale::Unit,
        )
        .expect_err("no ladder to flip through");
    assert!(err.to_string().to_lowercase().contains("ladder"), "{err}");
}
