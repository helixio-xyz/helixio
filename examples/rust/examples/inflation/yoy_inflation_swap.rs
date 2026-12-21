//! A US CPI year-on-year inflation swap — the Rust twin of
//! `examples/python/inflation/yoy_inflation_swap.py`, step for step on the same
//! verbs.
//!
//! What it is: a strip of annual inflation payments: each year one side pays
//! that year's CPI growth, I(end) / I(start) - 1, and the other a fixed rate.
//! Where a zero-coupon swap settles all of the life's inflation at maturity, a
//! year-on-year (YoY) swap settles it as it happens, which is why pension
//! schemes with annually indexed liabilities trade it.
//!
//! Convention: US CPI-U, observed three months back, the reference level for a
//! day interpolated between the monthly prints around it, so a date on the
//! first of a month reads that earlier month's print exactly. Periods run
//! annually from the start date, unadjusted; each pays on its own end date. The
//! fixed coupon is K x tau on ACT/365F, and the indexed coupon is the year's
//! growth on the same fraction. Everything is discounted on SOFR.
//!
//! What it shows:
//!   1. one USD market: the SOFR close, the CPI history, and a CPI curve;
//!   2. the par rate, and a swap struck at it worth nothing;
//!   3. year by year, the growth against the fixed coupon, discounted and added
//!      up, is the swap's value; the first year fixes off a published print;
//!   4. the par rate is an average of the years' forward growths;
//!   5. over one year a YoY swap is a zero-coupon swap;
//!   6. payer and receiver mirror each other.
//!
//! Limitations: a YoY swap does not yet write cashflow records
//! (`cashflow_records` refuses it), so step 3 builds its rows by hand from the
//! curve.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic)
//! from the shared market in `src/lib.rs`.
//! The forward CPI levels and the trade terms below are made up for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example inflation-yoy_inflation_swap

use helixio_examples::{MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AccrualCompounding, AnyInstrument, Currency, DayCountFraction, FixingKey, FixingStore,
    Inflation, InflationCurve, MarketContext, PiecewiseInflation, YieldCurve, YoyInflationSwap,
    ZeroCouponInflationSwap, lagged_observation,
};
use jiff::civil::{Date, date};

const INDEX: &str = "US-CPI-U";
const LAG_MONTHS: u32 = 3;
// Made-up data for illustration, not a market record: CPI-U levels the curve
// passes through after the last print, on 1 September each year, inflation
// running a little under 3% and easing.
const FORWARD_LEVELS: [(Date, f64); 6] = [
    (date(2027, 9, 1), 346.55),
    (date(2028, 9, 1), 355.60),
    (date(2029, 9, 1), 364.35),
    (date(2030, 9, 1), 373.10),
    (date(2031, 9, 1), 381.95),
    (date(2036, 9, 1), 428.10),
];
// Made-up trade terms: 40 million for five years from Tuesday 1 December 2026;
// each period end observes a 1 September.
const NOTIONAL: f64 = 40_000_000.0;
const START: Date = date(2026, 12, 1);
const MATURITY: Date = date(2031, 12, 1);

fn year_on_year(rate: f64, maturity: Date, receiver: bool) -> AnyInstrument {
    let mut swap = YoyInflationSwap::new(
        Currency::USD,
        INDEX,
        START,
        maturity,
        NOTIONAL,
        rate,
        LAG_MONTHS,
    )
    .accruing(DayCountFraction::Act365Fixed);
    if receiver {
        swap = swap.with_receives(helixrs::InflationReceives::Fixed);
    }
    AnyInstrument::from(swap)
}

// --- 1. Mark the market --------------------------------------------------------
// SOFR discounts; the CPI history goes in as prints; the CPI curve, which no
// recipe builds here, starts at the last print (September 2026) and runs
// through the forward levels. A YoY swap's first period starts on a month
// whose level is already published, so it fixes off history.
fn mark_the_market() -> Result<(MarketContext, Inflation)> {
    let close = MARKET_DATE;
    let (last_month, last_level) = US_CPI_U[US_CPI_U.len() - 1];
    let mut nodes = vec![(last_month, last_level)];
    nodes.extend(FORWARD_LEVELS.iter().map(|(month, level)| (*month, *level)));
    let cpi = Inflation::Piecewise(PiecewiseInflation::new(
        close,
        &nodes,
        "linear".parse()?,
        "ACT/365.FIXED".parse()?,
    )?);
    let prints: Vec<_> = US_CPI_U
        .iter()
        .map(|(month, level)| (FixingKey::Typed(INDEX.to_owned()), *month, *level))
        .collect();
    let market = MarketContext::new(close)
        .with_fixings(FixingStore::from_observations_checked(&prints)?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_inflation_curve(INDEX, cpi.clone());
    println!(
        "CPI curve from {} at {last_level} to {}",
        last_month,
        FORWARD_LEVELS[FORWARD_LEVELS.len() - 1].0
    );
    Ok((market, cpi))
}

// --- 2. The par rate -----------------------------------------------------------
// The par rate is the fixed coupon that makes the expected indexed payments
// and the fixed payments worth the same. Struck there, the swap is worth
// nothing; struck lower, the side paying fixed and receiving inflation is in
// the money.
fn par_rate(market: &MarketContext) -> Result<f64> {
    let maturity = MATURITY;
    let par = year_on_year(0.0, maturity, false).par_rate(market)?;
    println!("5Y YoY par {:.6}%", par * 100.0);
    assert!(year_on_year(par, maturity, false).npv(market)?.abs() < 1e-6);
    assert!(year_on_year(par - 0.001, maturity, false).npv(market)? > 0.0);
    Ok(par)
}

// --- 3. The swap by hand, year by year -------------------------------------------
// Each period pays N x (I(end) / I(start) - 1) x tau against N x K x tau, both
// on the period's end date, tau the period's ACT/365F fraction (366/365 for a
// year that holds 29 February). The first year starts on September 2026, a
// published print; the later years read the curve. Valuing each year's two
// amounts on the SOFR discount factor and adding them up is the swap's value.
// (A YoY swap does not yet write cashflow records, so the rows are built
// here.)
fn by_hand(market: &MarketContext, cpi: &Inflation) -> Result<(AnyInstrument, Vec<f64>)> {
    let (discount, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let (discount, levels) = (discount.view::<f64>(), cpi.view::<f64>());
    let (last_month, last_level) = US_CPI_U[US_CPI_U.len() - 1];
    let off_market = year_on_year(0.0250, MATURITY, false);
    let (mut growth, mut total) = (Vec::new(), 0.0);
    for k in 0..5 {
        let (begin, end) = (
            date(START.year() + k, 12, 1),
            date(START.year() + k + 1, 12, 1),
        );
        let first = lagged_observation(begin, LAG_MONTHS);
        let last = lagged_observation(end, LAG_MONTHS);
        let base = if first == last_month {
            last_level
        } else {
            levels.index_level(first)?
        };
        let g = levels.index_level(last)? / base - 1.0;
        let tau = f64::from((end - begin).get_days()) / 365.0;
        total += NOTIONAL * (g - 0.0250) * tau * discount.discount(end)?;
        println!(
            "  {begin} {end}  tau {tau:.6}  CPI growth {:.4}%  against 2.50%",
            g * 100.0
        );
        growth.push(g);
    }
    let npv = off_market.npv(market)?;
    println!("paying 2.50% fixed: by hand {total:.2}  npv {npv:.2}");
    assert!((total - npv).abs() < 1e-6);
    Ok((off_market, growth))
}

// --- 4. The par rate is an average ----------------------------------------------
// Setting the two legs equal, the par rate is the years' forward growths
// averaged with weights tau x discount factor. An average sits between its
// smallest and largest term.
fn an_average(growth: &[f64], par: f64) {
    let low = growth.iter().copied().fold(f64::MAX, f64::min);
    let high = growth.iter().copied().fold(f64::MIN, f64::max);
    println!(
        "forward YoY growth {:.4}% .. {:.4}%, par {:.4}%",
        low * 100.0,
        high * 100.0,
        par * 100.0
    );
    assert!(low < par && par < high);
}

// --- 5. One year: YoY is zero-coupon ---------------------------------------------
// Over a single year both swaps pay one amount of the same growth against one
// fixed amount, (1 + K)^1 - 1 = K x 1. They are the same trade.
fn one_year(market: &MarketContext) -> Result<()> {
    let one_year = date(2027, 12, 1);
    let yoy_1y = year_on_year(0.0280, one_year, false).npv(market)?;
    let zc = ZeroCouponInflationSwap::new(
        Currency::USD,
        INDEX,
        START,
        one_year,
        NOTIONAL,
        0.0280,
        LAG_MONTHS,
    )
    .accruing(
        DayCountFraction::Act365Fixed,
        AccrualCompounding::Compounded,
    );
    let zc_1y = AnyInstrument::from(zc).npv(market)?;
    println!("1Y YoY {yoy_1y:.2}  1Y zero-coupon {zc_1y:.2}");
    assert!((yoy_1y - zc_1y).abs() < 1e-6);
    Ok(())
}

// --- 6. Payer and receiver --------------------------------------------------------
// The receiver of fixed holds the other side of every row.
fn payer_and_receiver(off_market: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let npv = off_market.npv(market)?;
    assert_eq!(year_on_year(0.0250, MATURITY, true).npv(market)?, -npv);
    println!("paying 2.50% fixed {npv:.2}; receiving it {:.2}", -npv);
    Ok(())
}

fn main() -> Result<()> {
    let (market, cpi) = mark_the_market()?;
    let par = par_rate(&market)?;
    let (off_market, growth) = by_hand(&market, &cpi)?;
    an_average(&growth, par);
    one_year(&market)?;
    payer_and_receiver(&off_market, &market)
}
