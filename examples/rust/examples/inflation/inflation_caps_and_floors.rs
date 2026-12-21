//! US CPI inflation caps and floors, zero-coupon and year-on-year — the Rust
//! twin of `examples/python/inflation/inflation_caps_and_floors.py`, step for
//! step on the same verbs.
//!
//! What it is: options on inflation. A zero-coupon cap pays at maturity if
//! cumulative CPI growth over the life beats a strike compounded over the same
//! life; a zero-coupon floor pays if it falls short, the deflation protection
//! embedded in every TIPS principal. A year-on-year cap is a strip of options,
//! one on each year's growth; the matching floor is what a pension fund with
//! indexation floored at zero buys to hedge it.
//!
//! Convention: US CPI-U observed three months back, as the swaps on the same
//! index. A zero-coupon option pays N x max(w (I(T) / I(T0) - (1 + K)^tau), 0)
//! with tau on ACT/365F; a year-on-year optionlet pays
//! N x tau x max(w (growth - K), 0) for its year. Both are valued under the normal (Bachelier) model:
//! the zero-coupon one off a CPI vol surface by maturity and strike, the
//! year-on-year ones off a YoY vol surface, each optionlet at its own expiry.
//! Everything is discounted on SOFR.
//!
//! What it shows:
//!   1. one USD market: SOFR close, CPI history, a CPI curve and two vol grids;
//!   2. zero-coupon parity: a cap less a floor is the zero-coupon swap at the
//!      strike;
//!   3. year-on-year parity: a cap strip less a floor strip is the YoY swap;
//!   4. a cap is worth less at a higher strike, a floor more;
//!   5. more vol makes both caps and floors dearer, and parity still holds.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic)
//! from the shared market in `src/lib.rs`.
//! The forward CPI levels, both vol grids and the trade terms below are made up
//! for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example inflation-inflation_caps_and_floors

use helixio_examples::{MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AccrualCompounding, AnyInstrument, CapFloorKind, CpiVolSurface, Currency, DayCountFraction,
    FixingKey, FixingStore, Inflation, MarketContext, PiecewiseInflation, VolConvention,
    YoyInflationCapFloor, YoyInflationSwap, YoyVolSurface, ZeroCouponInflationCapFloor,
    ZeroCouponInflationSwap,
};
use jiff::civil::{Date, date};

const INDEX: &str = "US-CPI-U";
const LAG_MONTHS: u32 = 3;
// Made-up data for illustration, not a market record: CPI-U levels after the
// last print, and normal vols by expiry (rows, years) and strike (columns).
const FORWARD_LEVELS: [(Date, f64); 5] = [
    (date(2027, 9, 1), 345.90),
    (date(2028, 9, 1), 354.40),
    (date(2030, 9, 1), 371.75),
    (date(2033, 9, 1), 398.60),
    (date(2036, 9, 1), 427.30),
];
const EXPIRIES: [f64; 5] = [1.0, 2.0, 5.0, 7.0, 10.0];
const STRIKES: [f64; 4] = [0.0, 0.02, 0.03, 0.04];
const CPI_VOLS: [[f64; 4]; 5] = [
    [0.0092, 0.0088, 0.0090, 0.0095],
    [0.0098, 0.0094, 0.0096, 0.0101],
    [0.0110, 0.0105, 0.0107, 0.0113],
    [0.0116, 0.0111, 0.0113, 0.0119],
    [0.0121, 0.0116, 0.0118, 0.0124],
];
const YOY_VOLS: [[f64; 4]; 5] = [
    [0.0078, 0.0071, 0.0073, 0.0079],
    [0.0082, 0.0075, 0.0077, 0.0083],
    [0.0088, 0.0081, 0.0083, 0.0089],
    [0.0090, 0.0083, 0.0085, 0.0091],
    [0.0092, 0.0085, 0.0087, 0.0093],
];
// Made-up trade terms: 30 million, seven years from 1 December 2026, struck at
// 2.75%.
const NOTIONAL: f64 = 30_000_000.0;
const START: Date = date(2026, 12, 1);
const MATURITY: Date = date(2033, 12, 1);
const STRIKE: f64 = 0.0275;

fn scaled(grid: &[[f64; 4]; 5], scale: f64) -> Vec<Vec<f64>> {
    grid.iter()
        .map(|row| row.iter().map(|v| v * scale).collect())
        .collect()
}

// --- 1. Mark the market --------------------------------------------------------
// SOFR discounts, the CPI prints fix what is already published, the CPI curve
// gives each forward index level, and the two vol grids say how uncertain
// those levels are: one for cumulative growth to a date, one for a single
// year's growth. Neither grid is built by a recipe, so both are joined with
// the market's own verbs, filed under the index.
fn marked(scale: f64) -> Result<MarketContext> {
    let close = MARKET_DATE;
    let (last_month, last_level) = US_CPI_U[US_CPI_U.len() - 1];
    let mut nodes = vec![(last_month, last_level)];
    nodes.extend(FORWARD_LEVELS.iter().map(|(month, level)| (*month, *level)));
    // The CPI curve: a piecewise `InflationCurve` of index levels.
    let cpi: Inflation = Inflation::Piecewise(PiecewiseInflation::new(
        close,
        &nodes,
        "linear".parse()?,
        "ACT/365.FIXED".parse()?,
    )?);
    let prints: Vec<_> = US_CPI_U
        .iter()
        .map(|(month, level)| (FixingKey::Typed(INDEX.to_owned()), *month, *level))
        .collect();
    let cpi_vols = CpiVolSurface::new(
        EXPIRIES.to_vec(),
        STRIKES.to_vec(),
        &scaled(&CPI_VOLS, scale),
        VolConvention::Normal,
    )?;
    let yoy_vols = YoyVolSurface::new(
        EXPIRIES.to_vec(),
        STRIKES.to_vec(),
        &scaled(&YOY_VOLS, scale),
        VolConvention::Normal,
    )?;
    Ok(MarketContext::new(close)
        .with_fixings(FixingStore::from_observations_checked(&prints)?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_inflation_curve(INDEX, cpi)
        .with_cpi_vols(INDEX, cpi_vols)
        .with_yoy_vols(INDEX, yoy_vols))
}

fn zc(kind: CapFloorKind, strike: f64, market: &MarketContext) -> Result<f64> {
    let option = ZeroCouponInflationCapFloor::new(helixrs::ZeroCouponInflationCapFloorTerms {
        currency: Currency::USD,
        index: INDEX.into(),
        base_date: START,
        maturity: MATURITY,
        notional: NOTIONAL,
        strike,
        kind,
        lag_months: LAG_MONTHS,
    })?;
    Ok(AnyInstrument::from(option).npv(market)?)
}

fn yoy(kind: CapFloorKind, strike: f64, market: &MarketContext) -> Result<f64> {
    let strip = YoyInflationCapFloor::new(helixrs::YoyInflationCapFloorTerms {
        currency: Currency::USD,
        index: INDEX.into(),
        base_date: START,
        maturity: MATURITY,
        notional: NOTIONAL,
        strike,
        kind,
        lag_months: LAG_MONTHS,
    })?;
    Ok(AnyInstrument::from(strip).npv(market)?)
}

// --- 2. Zero-coupon parity -------------------------------------------------------
// max(x, 0) - max(-x, 0) = x for any x, so a zero-coupon cap less a floor at
// the same strike pays N x (I(T) / I(T0) - (1 + K)^tau): exactly a zero-coupon
// swap paying K and receiving inflation. Vol drops out of the difference.
fn zero_coupon_parity(market: &MarketContext) -> Result<(f64, f64, f64)> {
    let (cap, floor) = (
        zc(CapFloorKind::Cap, STRIKE, market)?,
        zc(CapFloorKind::Floor, STRIKE, market)?,
    );
    let swap = ZeroCouponInflationSwap::new(
        Currency::USD,
        INDEX,
        START,
        MATURITY,
        NOTIONAL,
        STRIKE,
        LAG_MONTHS,
    )
    .accruing(
        DayCountFraction::Act365Fixed,
        AccrualCompounding::Compounded,
    );
    let swap = AnyInstrument::from(swap).npv(market)?;
    println!(
        "ZC cap {cap:.2}  floor {floor:.2}  cap - floor {:.2}  ZC swap {swap:.2}",
        cap - floor
    );
    assert!(cap > 0.0 && floor > 0.0);
    assert!(((cap - floor) - swap).abs() < 1e-6);
    Ok((cap, floor, swap))
}

// --- 3. Year-on-year parity -----------------------------------------------------
// The same identity, year by year: each caplet less its floorlet is that
// year's YoY swap payment, so the strips' difference is the YoY swap.
fn year_on_year_parity(market: &MarketContext) -> Result<(f64, f64, f64)> {
    let (ycap, yfloor) = (
        yoy(CapFloorKind::Cap, STRIKE, market)?,
        yoy(CapFloorKind::Floor, STRIKE, market)?,
    );
    let swap = YoyInflationSwap::new(
        Currency::USD,
        INDEX,
        START,
        MATURITY,
        NOTIONAL,
        STRIKE,
        LAG_MONTHS,
    )
    .accruing(DayCountFraction::Act365Fixed);
    let yswap = AnyInstrument::from(swap).npv(market)?;
    println!(
        "YoY cap {ycap:.2}  floor {yfloor:.2}  cap - floor {:.2}  YoY swap {yswap:.2}",
        ycap - yfloor
    );
    assert!(((ycap - yfloor) - yswap).abs() < 1e-6);
    Ok((ycap, yfloor, yswap))
}

// --- 4. Strikes ------------------------------------------------------------------
// Raising the strike takes payoff away from a cap and gives it to a floor.
// A zero floor on year-on-year growth, deflation protection, costs least of
// all the floors.
fn strikes(
    market: &MarketContext,
    (cap, floor): (f64, f64),
    (ycap, yfloor): (f64, f64),
) -> Result<()> {
    let higher = STRIKE + 0.01;
    println!(
        "strike {:.2}%: ZC cap {:.2}, YoY floor {:.2}",
        higher * 100.0,
        zc(CapFloorKind::Cap, higher, market)?,
        yoy(CapFloorKind::Floor, higher, market)?
    );
    assert!(
        zc(CapFloorKind::Cap, higher, market)? < cap
            && zc(CapFloorKind::Floor, higher, market)? > floor
    );
    assert!(
        yoy(CapFloorKind::Cap, higher, market)? < ycap
            && yoy(CapFloorKind::Floor, higher, market)? > yfloor
    );
    let zero_floor = yoy(CapFloorKind::Floor, 0.0, market)?;
    println!("YoY floor at 0%: {zero_floor:.2}");
    assert!(0.0 < zero_floor && zero_floor < yfloor);
    Ok(())
}

// --- 5. More vol ---------------------------------------------------------------
// An option's holder is long vol: scaling both grids up raises every cap and
// floor, while the swaps, which see no vol, stay put, so parity holds again.
fn more_vol(zero_coupon: (f64, f64, f64), year_on_year: (f64, f64, f64)) -> Result<()> {
    let ((cap, floor, swap), (ycap, yfloor, yswap)) = (zero_coupon, year_on_year);
    let stressed = marked(1.3)?;
    let (cap_up, floor_up) = (
        zc(CapFloorKind::Cap, STRIKE, &stressed)?,
        zc(CapFloorKind::Floor, STRIKE, &stressed)?,
    );
    let (ycap_up, yfloor_up) = (
        yoy(CapFloorKind::Cap, STRIKE, &stressed)?,
        yoy(CapFloorKind::Floor, STRIKE, &stressed)?,
    );
    println!(
        "vols x1.3: ZC cap {cap_up:.2} ({:+.2}), YoY floor {yfloor_up:.2} ({:+.2})",
        cap_up - cap,
        yfloor_up - yfloor
    );
    assert!(cap_up > cap && floor_up > floor && ycap_up > ycap && yfloor_up > yfloor);
    assert!(
        ((cap_up - floor_up) - swap).abs() < 1e-6 && ((ycap_up - yfloor_up) - yswap).abs() < 1e-6
    );
    Ok(())
}

fn main() -> Result<()> {
    let market = marked(1.0)?;
    let shown: Vec<_> = market
        .contents()
        .into_iter()
        .filter(|(role, _)| *role != "fixing")
        .collect();
    println!("{shown:?} + the CPI prints");
    let zero_coupon = zero_coupon_parity(&market)?;
    let year_on_year = year_on_year_parity(&market)?;
    strikes(
        &market,
        (zero_coupon.0, zero_coupon.1),
        (year_on_year.0, year_on_year.1),
    )?;
    more_vol(zero_coupon, year_on_year)
}
