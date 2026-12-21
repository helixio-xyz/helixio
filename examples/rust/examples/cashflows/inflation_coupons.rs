//! Inflation coupons: year-on-year, CPI-indexed, and an indexed redemption —
//! the Rust twin of `examples/python/cashflows/inflation_coupons.py`, step for
//! step on the same verbs.
//!
//! What it is: the three ways a cash flow is linked to a price index. A
//! year-on-year (YoY) coupon pays the index's growth over its period, the
//! floating leg of a YoY inflation swap. A CPI coupon pays a fixed real rate on
//! a notional indexed from a base level, the coupon of an inflation-linked
//! bond. A CPI redemption pays the notional's indexed growth at maturity, the
//! principal uplift of the same bond.
//!
//! Convention: euro-area HICP excluding tobacco (HICPxT), the index EUR linkers
//! and inflation swaps reference. An index level is published weeks after the
//! month it measures, so every coupon observes the index three months before
//! its dates: a period ending 1 October reads July's level. A level already
//! published is read from the prints; a level still to come is read off an
//! index curve. The amounts accrue 30/360 and are discounted on €STR.
//!
//! What it shows:
//!   1. one market: the EUR close, an HICPxT curve and the published prints;
//!   2. the observation lag: which month each date reads;
//!   3. a seasoned YoY coupon reads its base from the published print;
//!   4. a forward YoY coupon reads both levels off the curve, and is worth its
//!      amount discounted;
//!   5. a CPI coupon pays the real rate on the indexed notional;
//!   6. a CPI redemption pays the notional's indexed growth.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and `EUR_HICPXT`
//! (synthetic) from the shared market in `src/lib.rs`. The
//! forward index levels and the coupon terms below are made up for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example cashflows-inflation_coupons

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::HashMap;

use helixio_examples::{EUR_CLOSE, EUR_HICPXT, MARKET_DATE, quote_sheet};
use helixrs::{
    AnyCoupon, CpiCoupon, CpiRedemption, Currency, DayCountFraction, Direction, FixingKey,
    FixingStore, Inflation, InflationCurve, Leg, MarketContext, PiecewiseInflation, YieldCurve,
    YoyInflationCoupon, lagged_observation,
};

const INDEX: &str = "EUR-HICPXT";
const LAG_MONTHS: u32 = 3;
const NOTIONAL: f64 = 10_000_000.0;
// Made-up data for illustration, not a market record: HICPxT levels the index
// curve passes through after the last print, about 2% a year, on each 1 July.
const FORWARD_LEVELS: [(Date, f64); 5] = [
    (date(2027, 7, 1), 106.10),
    (date(2028, 7, 1), 108.20),
    (date(2029, 7, 1), 110.35),
    (date(2031, 7, 1), 114.80),
    (date(2032, 7, 1), 117.10),
];
// Made-up terms of a linker issued on 1 December 2026: a 0.75% real coupon,
// its base the September 2026 level, maturing on 1 December 2031.
const REAL_COUPON: f64 = 0.0075;
const ISSUE: Date = date(2026, 12, 1);
const MATURITY: Date = date(2031, 12, 1);

/// One coupon's single cashflow row, read by column, and what it is worth.
struct Row {
    rate: f64,
    amount: f64,
    year_fraction: f64,
    npv: f64,
}

/// The leg's present value on `market`, discounted on EUR collateral.
fn npv(leg: &Leg, market: &MarketContext) -> Result<f64> {
    Ok(leg.npv_on(market, &Currency::EUR.into())?)
}

fn row(coupon: AnyCoupon, market: &MarketContext) -> Result<Row> {
    let leg = Leg::new(vec![coupon], Direction::Receive);
    let table = leg.cashflow_records(market, &Currency::EUR.into())?;
    let first = |name: &str| table[name].numbers().expect("numbers")[0];
    Ok(Row {
        rate: first("rate"),
        amount: first("amount"),
        year_fraction: first("year_fraction"),
        npv: npv(&leg, market)?,
    })
}

fn yoy(start: Date, end: Date) -> Result<AnyCoupon> {
    let thirty: DayCountFraction = "30/360".parse()?;
    Ok(AnyCoupon::YoyInflation(YoyInflationCoupon::new(
        start,
        end,
        end,
        NOTIONAL,
        Currency::EUR,
        INDEX.to_owned(),
        LAG_MONTHS,
        thirty,
    )))
}

// --- 1. Mark the market --------------------------------------------------------
// The EUR recipe builds the €STR discount curve. No recipe builds the index
// curve from swap quotes here, so it is joined with the market's own verb:
// it starts at the last published level (September 2026) and runs through the
// forward levels above. The prints go in as fixings, so an observation already
// published is read as it was published, never off the curve.
fn mark_the_market() -> Result<(MarketContext, Inflation)> {
    let close = MARKET_DATE;
    let (last_month, last_level) = EUR_HICPXT[EUR_HICPXT.len() - 1];
    let mut nodes = vec![(last_month, last_level)];
    nodes.extend(FORWARD_LEVELS.iter().map(|(month, level)| (*month, *level)));
    let hicp = Inflation::Piecewise(PiecewiseInflation::new(
        close,
        &nodes,
        "linear".parse()?,
        "ACT/365.FIXED".parse()?,
    )?);
    let prints: Vec<_> = EUR_HICPXT
        .iter()
        .map(|(month, level)| (FixingKey::Typed(INDEX.to_owned()), *month, *level))
        .collect();
    let market = MarketContext::new(close)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_inflation_curve(INDEX, hicp.clone())
        .with_fixings(FixingStore::from_observations_checked(&prints)?);
    println!(
        "HICPxT: last print {} at {last_level}; curve to {}",
        last_month.strftime("%B %Y"),
        FORWARD_LEVELS[FORWARD_LEVELS.len() - 1].0.strftime("%B %Y")
    );
    Ok((market, hicp))
}

// --- 2. The observation lag ---------------------------------------------------
// A date reads the index for the first of the month three months earlier.
// The lag exists because the index is published in the middle of the next
// month: three months back is always known by the time the coupon is paid.
fn observation_lag() {
    for when in [date(2026, 10, 1), date(2027, 10, 1), MATURITY] {
        println!("  {when} observes {}", lagged_observation(when, LAG_MONTHS));
    }
    assert_eq!(
        lagged_observation(date(2027, 10, 1), LAG_MONTHS),
        date(2027, 7, 1)
    );
}

// --- 3. A seasoned year-on-year coupon --------------------------------------------
// Accruing 1 October 2026 to 1 October 2027, it pays I(Jul 2027) / I(Jul 2026)
// - 1. July 2026 is already published, so the base is the print, not the
// curve; only the end level is still a forecast. A trade's base locks in as
// soon as its month is published.
fn seasoned_yoy(
    market: &MarketContext,
    hicp: &Inflation,
    published: &HashMap<Date, f64>,
) -> Result<()> {
    let seasoned = row(yoy(date(2026, 10, 1), date(2027, 10, 1))?, market)?;
    let by_hand =
        hicp.view::<f64>().index_level(date(2027, 7, 1))? / published[&date(2026, 7, 1)] - 1.0;
    println!(
        "seasoned YoY rate {:.6}%  by hand {:.6}%",
        seasoned.rate * 100.0,
        by_hand * 100.0
    );
    assert!((seasoned.rate - by_hand).abs() < 1e-12);
    assert!((seasoned.amount - NOTIONAL * seasoned.rate * seasoned.year_fraction).abs() < 1e-6);
    Ok(())
}

// --- 4. A forward year-on-year coupon ---------------------------------------------
// Accruing 1 October 2027 to 1 October 2028, both levels are forecasts off the
// curve. One amount on one date, so its value is the amount discounted.
fn forward_yoy(market: &MarketContext, hicp: &Inflation) -> Result<()> {
    let forward = row(yoy(date(2027, 10, 1), date(2028, 10, 1))?, market)?;
    let curve = hicp.view::<f64>();
    let growth = curve.index_level(date(2028, 7, 1))? / curve.index_level(date(2027, 7, 1))? - 1.0;
    println!(
        "forward YoY rate {:.6}%  amount {:.2}  npv {:.2}",
        forward.rate * 100.0,
        forward.amount,
        forward.npv
    );
    assert!((forward.rate - growth).abs() < 1e-12);
    let (discount, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    let df = discount.view::<f64>().discount(date(2028, 10, 1))?;
    assert!((forward.npv - forward.amount * df).abs() < 1e-6);
    Ok(())
}

// --- 5. A CPI coupon -----------------------------------------------------------
// A linker's coupon is a real rate paid on an inflated notional: notional x
// real rate x accrual x I(observation) / I(base). The base is fixed at issue,
// here September 2026, the month 1 December 2026 observes. The coupon for 1
// December 2027 to 1 December 2028 observes September 2028.
fn cpi_coupon(market: &MarketContext, hicp: &Inflation, base: f64) -> Result<Row> {
    let thirty: DayCountFraction = "30/360".parse()?;
    let (start, end) = (date(2027, 12, 1), date(2028, 12, 1));
    let cpi = row(
        AnyCoupon::Cpi(CpiCoupon {
            accrual_start: start,
            accrual_end: end,
            payment_date: end,
            notional: NOTIONAL,
            fixed_rate: REAL_COUPON,
            day_count: thirty,
            accrual: thirty.year_fraction(start, end),
            payment_ordinal: helixrs::dates::ordinal(end),
            currency: Currency::EUR,
            index: INDEX.to_owned(),
            lag_months: LAG_MONTHS,
            base_index: base,
        }),
        market,
    )?;
    let level = hicp
        .view::<f64>()
        .index_level(lagged_observation(end, LAG_MONTHS))?;
    println!(
        "base {base}  level {level:.4}  CPI coupon {:.2}  npv {:.2}",
        cpi.amount, cpi.npv
    );
    assert!((cpi.amount - NOTIONAL * REAL_COUPON * 1.0 * level / base).abs() < 1e-6);
    assert!(
        cpi.amount > NOTIONAL * REAL_COUPON,
        "an indexed coupon beats its real rate while prices rise"
    );
    Ok(cpi)
}

// --- 6. A CPI redemption -------------------------------------------------------
// At maturity a linker repays the notional uplifted by the index. Paid as
// growth only, the flow is notional x (I(observation) / I(base) - 1): the part
// of the repayment that is inflation, which on a five-year linker dwarfs any
// single coupon.
fn cpi_redemption(market: &MarketContext, hicp: &Inflation, base: f64, cpi: &Row) -> Result<()> {
    let maturity = MATURITY;
    let uplift = row(
        AnyCoupon::CpiRedemption(CpiRedemption {
            payment_date: maturity,
            payment_ordinal: helixrs::dates::ordinal(maturity),
            notional: NOTIONAL,
            currency: Currency::EUR,
            index: INDEX.to_owned(),
            lag_months: LAG_MONTHS,
            base_index: base,
            observation: maturity,
            growth_only: true,
            base_date: None,
            payoff: None,
        }),
        market,
    )?;
    let final_level = hicp
        .view::<f64>()
        .index_level(lagged_observation(maturity, LAG_MONTHS))?;
    println!(
        "final level {final_level:.4}  redemption uplift {:.2}  npv {:.2}",
        uplift.amount, uplift.npv
    );
    assert!((uplift.amount - NOTIONAL * (final_level / base - 1.0)).abs() < 1e-6);
    let (discount, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    assert!((uplift.npv - uplift.amount * discount.view::<f64>().discount(maturity)?).abs() < 1e-6);
    assert!(uplift.amount > cpi.amount);
    Ok(())
}

fn main() -> Result<()> {
    let (market, hicp) = mark_the_market()?;
    observation_lag();
    let published: HashMap<Date, f64> = EUR_HICPXT.iter().map(|(m, level)| (*m, *level)).collect();
    seasoned_yoy(&market, &hicp, &published)?;
    forward_yoy(&market, &hicp)?;
    let base = published[&lagged_observation(ISSUE, LAG_MONTHS)];
    let cpi = cpi_coupon(&market, &hicp, base)?;
    cpi_redemption(&market, &hicp, base, &cpi)
}
