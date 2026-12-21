//! A CPI-linked bond at the 2 November 2026 close, on the published US CPI-U —
//! the Rust twin of `examples/python/bonds/inflation_linked_bond.py`, step for
//! step on the same verbs.
//!
//! What it is: a TIPS-style inflation-linked bond. A small real coupon is paid
//! on a principal scaled by how far consumer prices have risen since the bond
//! was issued. The holder is protected against inflation; the issuer borrows
//! at a real rate. A linker desk quotes it in real terms (a real price at a
//! real yield) and settles it in nominal dollars through the index ratio.
//!
//! Convention: the index ratio on a day is the reference CPI over the bond's
//! base CPI. The reference CPI reads the index three months back,
//! interpolated daily between the first of two consecutive months: a day in
//! November reads August and September. Each flow is the real amount times the
//! ratio on its payment date, discounted on the nominal (SOFR) curve; months
//! not yet published come from an inflation curve. The redemption is floored
//! at par: deflation cannot return less than the original face. The TIPS
//! street convention rounds the ratio to five decimals for settlement.
//!
//! What it shows:
//!   1. the base index and today's ratio, from published CPI alone;
//!   2. past the last print the inflation curve supplies the index;
//!   3. the value is the inflated real flows on the nominal curve;
//!   4. the real quote: real price and real yield, and back;
//!   5. the settlement invoice inflates the real quote by the street ratio;
//!   6. the deflation floor is worth the shortfall at maturity.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS closes) and `US_CPI_U`
//! (synthetic) from the shared market in
//! `src/lib.rs`. The bond and the CPI curve beyond September 2026 are made-up
//! data for illustration, not a market record: a fictional ten-year linker
//! issued 15 October 2025.
//!
//! Run:  cargo run -p helixio-examples --example bonds-inflation_linked_bond

use helixio_examples::{MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CollateralSpec, Currency, DayCountFraction, FixingKey, FixingStore, Frequency,
    Inflation, InflationCurve, InflationLinkedBond, LevelInterpolation, LinkerConvention,
    MarketContext, PiecewiseInflation, PriceBasis, PricingRiskFactors, YieldCurve, invoice,
    real_price_from_real_yield, real_yield_from_real_price, street_index_ratio,
};
use jiff::civil::{Date, date};

const INDEX: &str = "US-CPI-U";
// Made-up data for illustration, not a market record: a ten-year linker paying
// a 1.625% real coupon semiannually from 15 October 2025. Its base index is the
// reference CPI on its issue date: July and August 2025, 14 days of 31 in.
const ISSUE: Date = date(2025, 10, 15);
const MATURITY: Date = date(2035, 10, 15);
const REAL_COUPON: f64 = 0.01625;
// Made-up data for illustration, not a market record: two inflation curves
// from October 2026, the first unpublished month. One prices about 2.2% a year
// of inflation, the other a slow deflation below the base.
const RISING: &[(Date, f64)] = &[
    (date(2026, 10, 1), 337.6),
    (date(2031, 10, 1), 375.0),
    (date(2036, 10, 1), 417.0),
];
const FALLING: &[(Date, f64)] = &[(date(2026, 10, 1), 337.6), (date(2036, 10, 1), 300.0)];
const REAL_YIELD: f64 = 0.0165;

/// A published CPI-U level, by the first of its month.
fn cpi(month: Date) -> f64 {
    US_CPI_U
        .iter()
        .find(|(m, _)| *m == month)
        .expect("a published month")
        .1
}

fn base() -> f64 {
    let (july, august) = (cpi(date(2025, 7, 1)), cpi(date(2025, 8, 1)));
    july + (august - july) * 14.0 / 31.0
}

fn linker(floored: bool) -> Result<InflationLinkedBond> {
    Ok(InflationLinkedBond::new(
        Currency::new("USD")?,
        INDEX,
        base(),
        REAL_COUPON,
        3,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        ISSUE,
        MATURITY,
    )?
    .with_redemption_floor(floored))
}

fn inflation_curve(nodes: &[(Date, f64)]) -> Result<Inflation> {
    let nodes: Vec<(Date, f64)> = nodes.iter().map(|(d, level)| (*d, *level)).collect();
    Ok(Inflation::Piecewise(PiecewiseInflation::new(
        MARKET_DATE,
        &nodes,
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
    )?))
}

/// The nominal SOFR market, the published CPI prints, and a CPI curve after them.
fn market_on(cpi: Inflation) -> Result<MarketContext> {
    let usd = CollateralSpec::from(Currency::USD);
    let prints: Vec<_> = US_CPI_U
        .iter()
        .map(|(month, level)| (FixingKey::from(INDEX), *month, *level))
        .collect();
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_inflation_curve(INDEX, cpi)
        .with_fixings(FixingStore::from_observations_checked(&prints)?))
}

/// The pricing index ratio at `at`, read through the market the bond resolves.
fn index_ratio(bond: &InflationLinkedBond, market: &MarketContext, at: Date) -> Result<f64> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&bond.risk_factors()?)?;
    Ok(bond.index_ratio(&resolved, at)?)
}

fn npv(bond: &InflationLinkedBond, market: &MarketContext) -> Result<f64> {
    Ok(AnyInstrument::from(bond.clone()).npv(market)?)
}

// --- 1. The base index and today's ratio -------------------------------------
// On its issue date the bond's ratio is one by construction: the base is that
// day's reference CPI. Today, 2 November, reads August and September 2026, one
// day of thirty into the month, and both are published: the inflation the
// holder has already earned is a fact, not a forecast.
fn todays_ratio(bond: &InflationLinkedBond, market: &MarketContext) -> Result<f64> {
    let ratio = index_ratio(bond, market, MARKET_DATE)?;
    let (aug, sep) = (cpi(date(2026, 8, 1)), cpi(date(2026, 9, 1)));
    let november = f64::from((date(2026, 12, 1) - date(2026, 11, 1)).get_days());
    let reference = aug + (sep - aug) * f64::from(MARKET_DATE.day() - 1) / november;
    println!("base index           {:.5}", base());
    println!("reference CPI today  {reference:.5}");
    println!("index ratio today    {ratio:.6}");
    assert!(
        (index_ratio(bond, market, ISSUE)? - 1.0).abs() < 1e-15,
        "one at issue"
    );
    assert!((ratio - reference / base()).abs() < 1e-15);
    assert!(ratio > 1.0, "prices have risen since issue");
    Ok(ratio)
}

// --- 2. Past the last print the curve supplies the index ----------------------
// The April 2027 coupon reads January and February 2027, which nobody has
// published yet, so the inflation curve supplies them. It is the same daily
// interpolation, on forecast levels instead of prints.
fn forecast_ratio(
    bond: &InflationLinkedBond,
    market: &MarketContext,
    cpi: &Inflation,
    ratio: f64,
) -> Result<()> {
    let april = date(2027, 4, 15);
    let curve = cpi.view::<f64>();
    let (jan, feb) = (
        curve.index_level(date(2027, 1, 1))?,
        curve.index_level(date(2027, 2, 1))?,
    );
    let forecast = index_ratio(bond, market, april)?;
    println!("index ratio {april}  {forecast:.6} (curve: Jan {jan:.3}, Feb {feb:.3})");
    assert!((forecast - (jan + (feb - jan) * 14.0 / 30.0) / base()).abs() < 1e-14);
    assert!(forecast > ratio, "a rising curve inflates later flows more");
    Ok(())
}

// --- 3. The value: inflated real flows on the nominal curve -------------------
// Each real coupon (1.625% / 2 per 100) and the real redemption is scaled by
// the ratio on its payment date and discounted on SOFR. The cashflow table
// shows each inflated amount; the present values add up to the bond's value.
fn value(bond: &InflationLinkedBond, market: &MarketContext) -> Result<()> {
    let table = AnyInstrument::from(bond.clone()).cashflow_records(market)?;
    println!("{table}");
    let (kinds, paid, amounts, pvs) = (
        table["kind"].text().expect("a text column"),
        table["payment_date"].dates().expect("a date column"),
        table["amount"].numbers().expect("a number column"),
        table["pv"].numbers().expect("a number column"),
    );
    let value = npv(bond, market)?;
    let (discount, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let discount = discount.view::<f64>();
    let mut by_hand = 0.0;
    for k in 0..kinds.len() {
        let day = paid[k].expect("every flow pays");
        let real = if kinds[k] == "Redemption" {
            100.0
        } else {
            100.0 * REAL_COUPON / 2.0
        };
        assert!((amounts[k] - real * index_ratio(bond, market, day)?).abs() < 1e-10);
        by_hand += amounts[k] * discount.discount(day)?;
    }
    println!("value per 100        {value:.6}");
    assert!((pvs.iter().sum::<f64>() - value).abs() < 1e-10 && (by_hand - value).abs() < 1e-10);
    Ok(())
}

// --- 4. The real quote --------------------------------------------------------
// The market quotes a linker on its uninflated flows: a real clean price at a
// real yield, semiannually compounded on the street convention. The index never
// enters it, which is why real yields compare across linkers of any base. A
// higher real yield is a lower real price, and the yield comes back from the
// price.
fn real_quote(bond: &InflationLinkedBond, tips: LinkerConvention) -> Result<(f64, f64)> {
    let today = MARKET_DATE;
    let real_clean = real_price_from_real_yield(bond, tips, REAL_YIELD, today, PriceBasis::Clean)?;
    let real_dirty = real_price_from_real_yield(bond, tips, REAL_YIELD, today, PriceBasis::Dirty)?;
    let yield_back = real_yield_from_real_price(bond, tips, real_clean, today)?;
    println!(
        "real yield {:.4}%: clean {real_clean:.6}, dirty {real_dirty:.6}, back {:.10}%",
        REAL_YIELD * 100.0,
        yield_back * 100.0
    );
    assert!((yield_back - REAL_YIELD).abs() < 1e-12);
    assert!(real_dirty > real_clean, "three weeks of real accrued");
    assert!(
        real_price_from_real_yield(bond, tips, REAL_YIELD + 0.0010, today, PriceBasis::Clean)?
            < real_clean
    );
    assert_eq!(
        REAL_YIELD > REAL_COUPON,
        real_clean < 100.0,
        "above the coupon, below par"
    );
    Ok((real_clean, real_dirty))
}

// --- 5. The settlement invoice -------------------------------------------------
// A buyer pays the real quote inflated by the street index ratio: the TIPS
// convention rounds it to five decimals. The invoice clean and accrued are the
// real clean and real accrued, each times that ratio, and the cash is their sum.
fn settlement_invoice(
    bond: &InflationLinkedBond,
    market: &MarketContext,
    tips: LinkerConvention,
    (real_clean, real_dirty): (f64, f64),
    ratio: f64,
) -> Result<()> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&bond.risk_factors()?)?;
    let curve = resolved.inflation.as_ref().expect("the CPI curve");
    let today = MARKET_DATE;
    let bill = invoice(bond, tips, real_clean, today, &resolved.fixings, curve)?;
    println!(
        "street ratio {:.5}: clean {:.6} + accrued {:.6} = {:.6}",
        bill.index_ratio, bill.clean, bill.accrued, bill.dirty
    );
    assert_eq!(
        bill.index_ratio,
        street_index_ratio(bond, tips, today, &resolved.fixings, curve)?
    );
    assert!((bill.index_ratio - (ratio * 1e5).round() / 1e5).abs() < 1e-12);
    assert!((bill.clean - real_clean * bill.index_ratio).abs() < 1e-12);
    assert!((bill.accrued - (real_dirty - real_clean) * bill.index_ratio).abs() < 1e-12);
    assert!((bill.dirty - (bill.clean + bill.accrued)).abs() < 1e-12);
    Ok(())
}

// --- 6. The deflation floor ---------------------------------------------------
// If CPI ends below the base, the floored bond still repays 100; an unfloored
// one would repay 100 x ratio. Coupons are not floored. So the floor is worth
// exactly the shortfall at maturity, discounted, and nothing on a curve where
// prices keep rising.
fn deflation_floor(market: &MarketContext) -> Result<()> {
    let deflating = market_on(inflation_curve(FALLING)?)?;
    let final_ratio = index_ratio(&linker(true)?, &deflating, MATURITY)?;
    let (floored, unfloored) = (
        npv(&linker(true)?, &deflating)?,
        npv(&linker(false)?, &deflating)?,
    );
    println!("final ratio {final_ratio:.6}: floored {floored:.6}, unfloored {unfloored:.6}");
    assert!(final_ratio < 1.0);
    let (discount, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let shortfall = (100.0 - 100.0 * final_ratio) * discount.view::<f64>().discount(MATURITY)?;
    assert!(((floored - unfloored) - shortfall).abs() < 1e-10);
    assert_eq!(
        npv(&linker(true)?, market)?,
        npv(&linker(false)?, market)?,
        "out of the money on a rising curve"
    );
    Ok(())
}

fn main() -> Result<()> {
    let bond = linker(true)?;
    let cpi = inflation_curve(RISING)?;
    let market = market_on(cpi.clone())?;
    let tips: LinkerConvention = "tips".parse()?;
    let ratio = todays_ratio(&bond, &market)?;
    forecast_ratio(&bond, &market, &cpi, ratio)?;
    value(&bond, &market)?;
    let real = real_quote(&bond, tips)?;
    settlement_invoice(&bond, &market, tips, real, ratio)?;
    deflation_floor(&market)
}
