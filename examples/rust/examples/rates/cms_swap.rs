//! A EUR CMS swap at the 2 November 2026 close, in six steps — the Rust twin of
//! `examples/python/rates/cms_swap.py`, step for step on the same verbs.
//!
//! What it is: a constant-maturity swap (CMS) pays, each period, the swap rate
//! of a fixed tenor as it fixes then: here the 10-year EUR swap rate, reset
//! quarterly for five years, against a fixed leg. It lets an investor or an
//! insurer take a view on (or hedge) the level of long rates while holding a
//! short trade, and it is the building block of steepeners and CMS-linked
//! notes.
//!
//! Convention: the 10Y CMS index is the EUR-EURIBOR-3M-IRS swap rate (annual
//! 30/360 fixed against EURIBOR 3M), fixing two TARGET days before each CMS
//! period starts and paid at its end, accruing on Act/360. A coupon pays the
//! swap rate at fixing, but on its own payment date rather than across the
//! swap's annuity, so its expected value is the forward swap rate plus a
//! convexity adjustment. The adjustment is computed with the linear terminal
//! swap rate model off the swaption vol for the CMS tenor, at a chosen mean
//! reversion.
//!
//! What it shows:
//!  1. a EUR market marked from the close, carrying a normal swaption grid;
//!  2. a CMS rate: the forward swap rate plus a positive convexity adjustment,
//!     larger for a later fixing;
//!  3. the adjustment is vol: with (almost) no vol the CMS rate is the forward;
//!  4. receive the 10Y CMS quarterly against 2.75% fixed, and the par spread
//!     that makes it worth nothing;
//!  5. the spread is linear in value, and the convexity is worth money;
//!  6. a cap on the CMS coupons gives value away.
//!
//! Market: `EUR_CLOSE` (made-up €STR OIS and EURIBOR 3M swap closes) from the
//! shared market in `src/lib.rs`. The swaption vol grid below is made-up data
//! for illustration, not a market record; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example rates-cms_swap

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::{
    AnyInstrument, Calendar, CmsRate, CmsSwap, Collar, Currency, Direction, Leg, MarketContext,
    RatePayoff, RateVolSurface, Schedule, SwapIndex, Termination, VolConvention, calendar,
    cms_rate, template,
};

// Made-up data for illustration, not a market record: EUR normal swaption
// vols, one row per option expiry (years), one column per swap tenor (years).
const EXPIRIES: [f64; 5] = [0.25, 1.0, 2.0, 5.0, 10.0];
const TENORS: [f64; 4] = [1.0, 5.0, 10.0, 30.0];
const VOLS: [[f64; 4]; 5] = [
    [0.0078, 0.0081, 0.0079, 0.0072],
    [0.0082, 0.0084, 0.0081, 0.0074],
    [0.0084, 0.0085, 0.0082, 0.0075],
    [0.0083, 0.0083, 0.0080, 0.0073],
    [0.0079, 0.0079, 0.0076, 0.0070],
];
const INDEX: &str = "EUR-EURIBOR-3M-IRS";
const CMS_TENOR: &str = "10Y";
/// The linear TSR model's, for the convexity adjustment.
const MEAN_REVERSION: f64 = 0.01;
const NOTIONAL: f64 = 20e6;
const FIXED: f64 = 0.0275;

/// The grid with every vol replaced by `cell(vol)`.
fn grid(cell: impl Fn(f64) -> f64) -> Result<RateVolSurface> {
    let rows: Vec<Vec<f64>> = VOLS
        .iter()
        .map(|row| row.iter().map(|&v| cell(v)).collect())
        .collect();
    Ok(RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &rows,
        VolConvention::Normal,
    )?)
}

fn swap_index() -> Result<SwapIndex> {
    Ok(SwapIndex::new(INDEX, CMS_TENOR.parse()?)?)
}

/// The CMS rate fixing on `fixing` and paid on `payment`, read off `market`.
fn rate_on(market: &MarketContext, fixing: Date, payment: Date) -> Result<CmsRate<f64>> {
    let index = swap_index()?;
    let projection = index.projection();
    Ok(market.priced(&index.risk_factors(&projection), |resolved| {
        cms_rate(&index, fixing, payment, MEAN_REVERSION, resolved)
    })?)
}

/// What the CMS swap is built from: its quarterly schedule and the fixed leg
/// it pays.
struct Terms {
    schedule: Schedule,
    fixed_paid: Leg,
}

impl Terms {
    fn cms(&self, spread: f64, cap: Option<f64>) -> Result<AnyInstrument> {
        let swap = CmsSwap::new(helixrs::CmsSwapTerms {
            index: swap_index()?,
            schedule: &self.schedule,
            day_count: "ACT/360".parse()?,
            notional: NOTIONAL,
            gearing: 1.0,
            spread,
            mean_reversion: MEAN_REVERSION,
            direction: Direction::Receive,
            other: self.fixed_paid.clone(),
        })?;
        let swap = match cap {
            Some(cap) => swap.with_payoff(RatePayoff::Collar(Collar::new(Some(cap), None)?))?,
            None => swap,
        };
        Ok(AnyInstrument::from(swap))
    }
}

// --- 1. Mark the market and pin the swaption vols ------------------------------
// The EUR recipe builds €STR discounting and the EURIBOR 3M projection, which
// together give every forward 10Y swap rate. The swaption grid gives how much
// each of those rates may move by its fixing: the input to the convexity
// adjustment. A second market with (almost) no vol isolates that adjustment.
fn mark_the_market() -> Result<(MarketContext, MarketContext)> {
    let eur = Currency::EUR;
    let curves =
        MarketContext::new(MARKET_DATE).with_recipe_quotes(eur, &quote_sheet(&[EUR_CLOSE])?)?;
    let market = curves.clone().with_swaption_vols(eur, grid(|v| v)?);
    let still = curves.with_swaption_vols(eur, grid(|_| 1e-6)?);
    let vols = market
        .swaption_vols(eur)
        .expect("a pinned swaption surface");
    println!(
        "2Y x 10Y swaption vol {:.1}bp",
        vols.view::<f64>().vol(2.0, 10.0) * 1e4
    );
    Ok((market, still))
}

// --- 2. A CMS rate ---------------------------------------------------------------
// A coupon fixing in two years and paid a quarter later. Its forward is the
// par rate of the 10Y swap starting then; the CMS rate is above it, because a
// swap rate paid once, on a fixed date, is a convex payoff in the rate when
// measured against the swap's own annuity. The later the fixing, the more the
// rate can move before it, and the larger the adjustment.
fn a_cms_rate(market: &MarketContext) -> Result<CmsRate<f64>> {
    let near = rate_on(market, date(2028, 11, 2), date(2029, 2, 6))?;
    let far = rate_on(market, date(2031, 11, 3), date(2032, 2, 4))?;
    for (label, got) in [("2Y fixing", &near), ("5Y fixing", &far)] {
        println!(
            "{label}: forward {:.5}%  CMS {:.5}%  adjustment {:.2}bp",
            got.forward * 100.0,
            got.rate * 100.0,
            1e4 * (got.rate - got.forward)
        );
    }
    assert!(
        near.rate > near.forward && far.rate > far.forward,
        "the adjustment is positive"
    );
    assert!(
        far.rate - far.forward > near.rate - near.forward,
        "and grows with time to fixing"
    );
    Ok(near)
}

// --- 3. The adjustment is vol ----------------------------------------------------
// The linear TSR adjustment is proportional to the swap rate's variance up to
// fixing. With the vol taken (almost) to nothing the CMS rate is the forward.
fn adjustment_is_vol(still: &MarketContext, near: &CmsRate<f64>) -> Result<()> {
    let got = rate_on(still, date(2028, 11, 2), date(2029, 2, 6))?;
    println!(
        "no vol: forward {:.5}%  CMS {:.5}%",
        got.forward * 100.0,
        got.rate * 100.0
    );
    assert!(
        (got.forward - near.forward).abs() < 1e-12,
        "the vol does not move the forward"
    );
    assert!(
        (got.rate - got.forward).abs() < 1e-8,
        "no vol, no adjustment"
    );
    Ok(())
}

// --- 4. A CMS swap -----------------------------------------------------------------
// Receive the 10Y CMS rate quarterly for five years (Act/360, plus a spread),
// pay 2.75% fixed annually on 30/360. The fixed leg is the template swap's
// own, turned to pay; the CMS leg runs on a quarterly TARGET schedule over the
// same dates. The par spread is the margin on the CMS leg that makes the
// swap worth nothing: negative here, since the CMS rates sit above 2.75%.
fn a_cms_swap(market: &MarketContext) -> Result<(Terms, f64)> {
    let vanilla = template(INDEX)?
        .swap(MARKET_DATE)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_fixed_rate(FIXED)
        .build()?;
    let dates = vanilla.contract_dates();
    let target: Arc<dyn Calendar> = calendar("EUTA")?;
    let schedule = Schedule::builder(
        dates[0].1,
        dates[1].1,
        helixrs::Frequency::Quarterly,
        target.as_ref(),
    )
    .with_business_day_convention("ModFollowing".parse()?)
    .with_roll_convention("None".parse()?)
    .with_stub("ShortInitial".parse()?)
    .build()?;
    let coupons = vanilla.legs().expect("a swap has legs")[0]
        .coupons()
        .to_vec();
    let terms = Terms {
        schedule,
        fixed_paid: Leg::new(coupons, Direction::Pay),
    };
    let npv = terms.cms(0.0, None)?.npv(market)?;
    let par = terms.cms(0.0, None)?.par_spread(market)?;
    println!(
        "receive 10Y CMS vs pay {:.2}%: {npv:.2}; par spread {:.2}bp",
        FIXED * 100.0,
        1e4 * par
    );
    assert!(
        npv > 0.0,
        "10Y rates above 2.75%, so the CMS receiver is in the money"
    );
    assert!(
        terms.cms(par, None)?.npv(market)?.abs() < 1e-6,
        "at its par spread the swap is worth nothing"
    );
    Ok((terms, npv))
}

// --- 5. Spread and convexity -----------------------------------------------------
// A spread adds the same amount to every CMS coupon, so value moves linearly
// with it: equal steps, equal amounts (the CMS leg's annuity per unit of
// spread). The convexity adjustment is real money to the CMS receiver: on the
// market with no vol the same swap is worth less.
fn spread_and_convexity(
    terms: &Terms,
    market: &MarketContext,
    still: &MarketContext,
    npv: f64,
) -> Result<()> {
    let steps = [0.0, 0.0010, 0.0020]
        .iter()
        .map(|&s| Ok(terms.cms(s, None)?.npv(market)?))
        .collect::<Result<Vec<f64>>>()?;
    let flat = terms.cms(0.0, None)?.npv(still)?;
    println!(
        "+10bp spread adds {:.2}; the convexity is worth {:.2}",
        steps[1] - steps[0],
        npv - flat
    );
    assert!(
        ((steps[1] - steps[0]) - (steps[2] - steps[1])).abs() < 1e-6,
        "linear in the spread"
    );
    assert!(npv > flat, "the receiver owns the convexity");
    Ok(())
}

// --- 6. A cap on the CMS coupons ------------------------------------------------
// Capping every CMS coupon at 3.50% sells the receiver's upside: each coupon
// is the CMS rate less a caplet on it, so the capped swap is worth less. A cap
// no rate could reach gives nothing away.
fn capped(terms: &Terms, market: &MarketContext, npv: f64) -> Result<()> {
    let capped = terms.cms(0.0, Some(0.0350))?.npv(market)?;
    let unreachable = terms.cms(0.0, Some(0.2000))?.npv(market)?;
    println!("coupons capped at 3.50%: {capped:.2}; at 20%: {unreachable:.2}");
    assert!(capped < npv, "a cap gives value away");
    assert!(
        (unreachable - npv).abs() < 1e-2,
        "an unreachable cap is worth nothing"
    );
    Ok(())
}

fn main() -> Result<()> {
    let (market, still) = mark_the_market()?;
    let near = a_cms_rate(&market)?;
    adjustment_is_vol(&still, &near)?;
    let (terms, npv) = a_cms_swap(&market)?;
    spread_and_convexity(&terms, &market, &still, npv)?;
    capped(&terms, &market, npv)
}
