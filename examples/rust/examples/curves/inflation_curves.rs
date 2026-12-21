//! An inflation curve: a price index's level by date, anchored on the last
//! published print, in six steps — the Rust twin of
//! `examples/python/curves/inflation_curves.py`, step for step on the same verbs.
//!
//! What it is: the curve an inflation desk forecasts a consumer-price index
//! with. Its first node is the last level the statistics office published; the
//! nodes after it are forecasts, grown from that anchor at the breakeven rates
//! the desk marks. A swap or a linker reads the index off it at lagged months,
//! and reads the base it grows from off the published history.
//!
//! Convention: a price index is published monthly, about mid-month, for the
//! month before: at the 2 November close the last US CPI-U print is
//! September's. Inflation trades observe the index three months back (the
//! lag), so a trade starting on 2 November grows from the August level. US
//! CPI-U trades interpolate daily inside the month, blending the lagged month
//! and the next by the day of the month, (d - 1) / days in month. Euro-area
//! HICP excluding tobacco is the euro market's index. Breakevens are
//! zero-coupon rates, compounded annually.
//!
//! What it shows:
//!  1. the published history is a fixing series, and its last print is the anchor;
//!  2. forecast nodes grow from the anchor at the breakevens and read back exactly;
//!  3. between nodes the level is linear, or linear in its logarithm;
//!  4. seasonality reshapes the months against the anchor's month, which reads unchanged;
//!  5. a swap's base index is a published print, interpolated inside the month;
//!  6. one market files a curve per index, US CPI-U and euro HICPxT side by side.
//!
//! Market: `US_CPI_U` and `EUR_HICPXT` (synthetic) and
//! `USD_SOFR_CLOSE` (made-up par closes) from the shared market in `src/lib.rs`.
//! The breakevens, seasonality factors and the swap's terms are made up here.
//!
//! Python's `curves.InflationCurve` is Rust's `PiecewiseInflation`, filed in a
//! market as `Inflation::Piecewise`; its reads come through the `InflationCurve`
//! trait on its view.
//!
//! Run:  cargo run -p helixio-examples --example curves-inflation_curves

use helixio_examples::{EUR_HICPXT, Levels, MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CollateralSpec, Currency, DayCountFraction, FixingKey, FixingStore, Inflation,
    InflationCurve, LevelInterpolation, MarketContext, PiecewiseInflation, ZeroCouponInflationSwap,
    lagged_observation,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: zero-coupon breakevens
// by whole years from the anchor month, for each index, and twelve monthly
// seasonality factors for US CPI-U, January first (prices rise faster in the
// first half of the year and soften towards the winter).
const US_BREAKEVENS: [(i32, f64); 3] = [(1, 0.0262), (5, 0.0246), (10, 0.0241)];
const EUR_BREAKEVENS: [(i32, f64); 3] = [(1, 0.0205), (5, 0.0198), (10, 0.0203)];
const SEASONALITY: [f64; 12] = [
    0.9985, 1.0012, 1.0031, 1.0036, 1.0021, 1.0008, 0.9998, 0.9994, 0.9991, 0.9986, 0.9969, 0.9969,
];
// Made-up data for illustration, not a market record: a five-year
// zero-coupon swap on US CPI-U struck at the close.
const SWAP_MATURITY: Date = date(2031, 11, 4);
const SWAP_RATE: f64 = 0.0247;
const SWAP_NOTIONAL: f64 = 20e6;

/// `month` moved by whole `years`.
fn anniversary(month: Date, years: i32) -> Date {
    month + jiff::Span::new().years(years)
}

/// The anchor (the last print) and one forecast node per breakeven.
fn nodes(history: Levels, breakevens: &[(i32, f64)]) -> Vec<(Date, f64)> {
    let (anchor, level) = history[history.len() - 1];
    let mut out = vec![(anchor, level)];
    out.extend(
        breakevens
            .iter()
            .map(|&(n, b)| (anniversary(anchor, n), level * (1.0 + b).powi(n))),
    );
    out
}

/// A curve through `nodes`, read between them under `interpolation`.
fn curve(nodes: &[(Date, f64)], interpolation: LevelInterpolation) -> Result<PiecewiseInflation> {
    Ok(PiecewiseInflation::new(
        MARKET_DATE,
        nodes,
        interpolation,
        DayCountFraction::Act365Fixed,
    )?)
}

/// The level on `curve` at `at`.
fn level(curve: &PiecewiseInflation, at: Date) -> Result<f64> {
    Ok(curve.view::<f64>().index_level(at)?)
}

/// The history as fixings of `index`.
fn prints(index: &str, history: Levels) -> Result<FixingStore> {
    let rows: Vec<_> = history
        .iter()
        .map(|(month, level)| (FixingKey::Typed(index.to_owned()), *month, *level))
        .collect();
    Ok(FixingStore::from_observations_checked(&rows)?)
}

// --- 1. The published history ---------------------------------------------------
// What the statistics office has published is not forecast: a trade observing
// a month already printed reads the print. The history goes into the market as
// fixings of the index, and its last entry is the anchor every forecast grows
// from. The year-on-year rate is the headline number the press reports.
fn history() -> Result<MarketContext> {
    let (anchor, anchor_level) = US_CPI_U[US_CPI_U.len() - 1];
    let year_ago = US_CPI_U
        .iter()
        .find(|(m, _)| *m == anniversary(anchor, -1))
        .map(|(_, l)| *l)
        .expect("a print a year back");
    println!(
        "US CPI-U: {} prints to {} at {anchor_level}; year on year {:.2}%",
        US_CPI_U.len(),
        anchor.strftime("%b %Y"),
        (anchor_level / year_ago - 1.0) * 100.0
    );
    let usd = CollateralSpec::from(Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(prints("US-CPI-U", US_CPI_U)?)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    assert!(
        anchor < MARKET_DATE,
        "the last print is for a month already past"
    );
    Ok(market)
}

// --- 2. Forecast nodes from breakevens ------------------------------------------
// A breakeven is the fixed rate a zero-coupon inflation swap trades at: the
// inflation the market prices, compounded annually. Growing the anchor at each
// breakeven gives the forecast level at that anniversary. The curve returns
// every node exactly, the anchor included, and the growth between the anchor
// and a node is its breakeven again.
fn forecast() -> Result<PiecewiseInflation> {
    let us_nodes = nodes(US_CPI_U, &US_BREAKEVENS);
    let linear = curve(&us_nodes, LevelInterpolation::Linear)?;
    let (anchor, anchor_level) = us_nodes[0];
    for (&(month, node), &(n, breakeven)) in us_nodes[1..].iter().zip(&US_BREAKEVENS) {
        let read = level(&linear, month)?;
        let grown = (read / anchor_level).powf(1.0 / f64::from(n)) - 1.0;
        println!(
            "  {}  level {read:.4}  growth from the anchor {:.4}%",
            month.strftime("%b %Y"),
            grown * 100.0
        );
        assert_eq!(read, node);
        assert!((grown - breakeven).abs() < 1e-12);
    }
    assert_eq!(level(&linear, anchor)?, anchor_level);
    Ok(linear)
}

// --- 3. Between nodes -------------------------------------------------------------
// Between nodes the curve reads linearly in the level by default; log-linear
// grows geometrically instead, a constant inflation rate within the segment.
// Both agree at the nodes. With the index rising, the straight line sits above
// the geometric path inside the segment (a chord above a convex curve).
fn between_nodes(linear: &PiecewiseInflation) -> Result<()> {
    let us_nodes = nodes(US_CPI_U, &US_BREAKEVENS);
    let geometric = curve(&us_nodes, LevelInterpolation::LogLinear)?;
    let feb = date(2029, 2, 1);
    let ((t1, l1), (t2, l2)) = (us_nodes[1], us_nodes[2]);
    let span = |a: Date, b: Date| f64::from((b - a).get_days());
    let weight = span(t1, feb) / span(t1, t2);
    println!(
        "Feb 2029: linear {:.6}  log-linear {:.6}",
        level(linear, feb)?,
        level(&geometric, feb)?
    );
    assert!((level(linear, feb)? - (l1 + weight * (l2 - l1))).abs() < 1e-10);
    assert!((level(&geometric, feb)? - l1 * (l2 / l1).powf(weight)).abs() < 1e-10);
    assert!(level(&geometric, feb)? < level(linear, feb)?);
    Ok(())
}

// --- 4. Seasonality ---------------------------------------------------------------
// An unadjusted CPI runs faster in spring than in winter, every year. Breakevens
// price annual growth, so the nodes are anniversaries of the anchor and carry
// no seasonal shape; the factors put it back between them. They read against
// the anchor's month (September), so every September reads unchanged and a
// February is scaled by February's factor over September's. Only the shape
// matters: scaling all twelve factors by one constant changes nothing.
fn seasonality(linear: &PiecewiseInflation) -> Result<()> {
    let seasonal = linear.clone().with_seasonality(SEASONALITY);
    let rescaled = linear
        .clone()
        .with_seasonality(SEASONALITY.map(|f| 2.0 * f));
    let anchor = US_CPI_U[US_CPI_U.len() - 1].0;
    let (feb, september) = (date(2029, 2, 1), anniversary(anchor, 3));
    println!(
        "seasonal: Feb 2029 {:.6} (flat {:.6}); {} {:.6} (flat {:.6})",
        level(&seasonal, feb)?,
        level(linear, feb)?,
        september.strftime("%b %Y"),
        level(&seasonal, september)?,
        level(linear, september)?
    );
    assert_eq!(level(&seasonal, september)?, level(linear, september)?);
    let ratio = SEASONALITY[usize::try_from(feb.month() - 1).expect("month index")]
        / SEASONALITY[usize::try_from(anchor.month() - 1).expect("month index")];
    assert!((level(&seasonal, feb)? - level(linear, feb)? * ratio).abs() < 1e-10);
    assert!((level(&rescaled, feb)? - level(&seasonal, feb)?).abs() < 1e-10);
    Ok(())
}

// --- 5. The base index is a published print ----------------------------------------
// A zero-coupon inflation swap pays notional x (I(end) / I(base) - 1) against
// notional x ((1 + K)^n - 1). Struck on 2 November with a three-month lag, its
// base observes August and September, both published: the daily-interpolated
// reference level is CPI(Aug) + (2 - 1) / 30 x (CPI(Sep) - CPI(Aug)). Typing
// that level in as the swap's agreed base changes nothing, because it is the
// base the swap reads. A higher agreed base means less indexed growth, so the
// side receiving inflation is worth less.
fn base_index(market: MarketContext, linear: &PiecewiseInflation) -> Result<MarketContext> {
    let today = MARKET_DATE;
    let market = market.with_inflation_curve("US-CPI-U", Inflation::Piecewise(linear.clone()));
    let print = |month: Date| {
        US_CPI_U
            .iter()
            .find(|(m, _)| *m == month)
            .map(|(_, l)| *l)
            .expect("published")
    };
    let (august, september) = (print(date(2026, 8, 1)), print(date(2026, 9, 1)));
    let reference = august + f64::from(today.day() - 1) / 30.0 * (september - august);
    let zc_swap = |base: Option<f64>| {
        let swap = ZeroCouponInflationSwap::new(
            Currency::USD,
            "US-CPI-U",
            today,
            SWAP_MATURITY,
            SWAP_NOTIONAL,
            SWAP_RATE,
            3,
        );
        let swap = match base {
            Some(level) => swap.with_base_index(level),
            None => swap,
        };
        AnyInstrument::from(swap)
    };
    let (observed, agreed, higher) = (
        zc_swap(None),
        zc_swap(Some(reference)),
        zc_swap(Some(reference + 1.0)),
    );
    println!(
        "lagged observation {}; reference base {reference:.6}",
        lagged_observation(today, 3)
    );
    println!(
        "5Y ZC receiving inflation: base observed {:.2}  agreed {:.2}  one point higher {:.2}",
        observed.npv(&market)?,
        agreed.npv(&market)?,
        higher.npv(&market)?
    );
    assert!((observed.npv(&market)? - agreed.npv(&market)?).abs() < 1e-6);
    assert!(higher.npv(&market)? < observed.npv(&market)?);
    Ok(market)
}

// --- 6. One curve per index -------------------------------------------------------
// A market holds one inflation curve per index, beside the fixings of each.
// Euro HICPxT is built by the same rules from its own history and breakevens;
// its last print is September too, and its growth from the anchor is its own
// breakeven. Each curve reads back from the market under its index.
fn per_index(market: MarketContext, linear: &PiecewiseInflation) -> Result<()> {
    let euro = curve(
        &nodes(EUR_HICPXT, &EUR_BREAKEVENS),
        LevelInterpolation::Linear,
    )?;
    let market = market
        .with_fixings(prints("EUR-HICPXT", EUR_HICPXT)?)
        .with_inflation_curve("EUR-HICPXT", Inflation::Piecewise(euro));
    for (role, key) in market.contents() {
        if role.starts_with("inflation") {
            println!("  {role:<11} {key}");
        }
    }
    let (anchor, anchor_level) = EUR_HICPXT[EUR_HICPXT.len() - 1];
    let five_years = anniversary(anchor, 5);
    let filed = market.inflation_curve("EUR-HICPXT").expect("filed");
    let eur_growth = (filed.view::<f64>().index_level(five_years)? / anchor_level).powf(0.2) - 1.0;
    println!(
        "HICPxT growth to {}: {:.4}%",
        five_years.strftime("%b %Y"),
        eur_growth * 100.0
    );
    assert!((eur_growth - EUR_BREAKEVENS[1].1).abs() < 1e-12);
    let feb = date(2029, 2, 1);
    let us = market.inflation_curve("US-CPI-U").expect("filed");
    assert_eq!(us.view::<f64>().index_level(feb)?, level(linear, feb)?);
    Ok(())
}

fn main() -> Result<()> {
    let market = history()?;
    let linear = forecast()?;
    between_nodes(&linear)?;
    seasonality(&linear)?;
    let market = base_index(market, &linear)?;
    per_index(market, &linear)
}
