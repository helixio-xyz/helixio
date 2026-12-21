//! CMS coupons: a coupon that pays a swap rate — the Rust twin of
//! `examples/python/cashflows/cms_coupons.py`, step for step on the same verbs.
//!
//! What it is: a constant-maturity-swap (CMS) coupon pays the par rate of a swap
//! of a fixed tenor, say ten years, observed at the coupon's fixing and paid at
//! the end of a short accrual period. Insurers and pension funds use CMS legs to
//! receive the long end of the curve without holding long swaps; a CMS spread
//! coupon pays the difference of two swap rates, a bet on the curve's slope.
//!
//! Convention: the EUR swap index here is the EURIBOR 3M swap of the sheet:
//! annual 30/360 fixed against quarterly EURIBOR 3M. A CMS coupon fixes two
//! TARGET days before it starts accruing and pays once. Because a swap rate is
//! the natural forward only under the annuity of that swap, paying it once on
//! another date shifts its expectation: the convexity adjustment, here read off
//! the swaption smile under the linear terminal swap rate (TSR) model, whose
//! one parameter is a mean reversion.
//!
//! What it shows:
//!   1. one market from the EUR close and a swaption vol grid;
//!   2. the CMS rate exceeds the forward swap rate: the adjustment is positive;
//!   3. a CMS call less a CMS put is the CMS rate less the strike;
//!   4. a CMS spread coupon with no option pays the difference of two CMS
//!      rates, whatever the correlation;
//!   5. as a coupon in a leg it fixes two days early, pays the rate above, and
//!      is worth its amount discounted;
//!   6. more vol, more convexity.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
//! market in `src/lib.rs`. The swaption vol grid and the coupon terms below are
//! made up for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example cashflows-cms_coupons

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyCoupon, CmsCoupon, CmsRate, CollateralSpec, Currency, Direction, Leg, MarketContext,
    OptionKind, RateVolSurface, SwapIndex, VolConvention, YieldCurve, cms_option, cms_rate,
    cms_spread_coupon_rate,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: normal swaption vols by
// expiry (rows, years) and underlying swap tenor (columns, years).
const EXPIRIES: [f64; 4] = [0.5, 1.0, 2.0, 5.0];
const TENORS: [f64; 3] = [2.0, 10.0, 30.0];
const VOLS: [[f64; 3]; 4] = [
    [0.0072, 0.0069, 0.0064],
    [0.0075, 0.0071, 0.0066],
    [0.0078, 0.0073, 0.0068],
    [0.0080, 0.0075, 0.0070],
];
// Made-up coupon terms: 9 million on the 10Y EUR swap rate, accruing from
// Monday 8 November 2027 to Tuesday 8 February 2028; it fixes Thursday 4
// November. The TSR mean reversion is 1.5%.
const INDEX: &str = "EUR-EURIBOR-3M-IRS";
const NOTIONAL: f64 = 9_000_000.0;
const ACCRUAL_START: Date = date(2027, 11, 8);
const FIXING: Date = date(2027, 11, 4);
const PAYMENT: Date = date(2028, 2, 8);
const REVERSION: f64 = 0.015;
const STRIKE: f64 = 0.0290;

// --- 1. Mark the market with its swaption vols ---------------------------------
// Curves from the sheet; the swaption smile, which no recipe builds from swap
// quotes, joined under the currency it prices. A CMS rate needs both: the
// curves give the forward swap rate and its annuity, the smile prices the
// swaptions whose strip replicates the convexity.
fn marked(scale: f64) -> Result<MarketContext> {
    let rows: Vec<Vec<f64>> = VOLS
        .iter()
        .map(|row| row.iter().map(|v| v * scale).collect())
        .collect();
    let surface = RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &rows,
        VolConvention::Normal,
    )?;
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_swaption_vols(Currency::EUR, surface))
}

/// The `tenor` swap rate on the EUR swap index, fixing and paying on the
/// coupon's dates: the forward and the convexity-adjusted rate.
fn rate(market: &MarketContext, tenor: &str) -> Result<CmsRate<f64>> {
    let index = SwapIndex::new(INDEX, tenor.parse()?)?;
    let projection = index.projection();
    Ok(market.priced(&index.risk_factors(&projection), |view| {
        cms_rate(&index, FIXING, PAYMENT, REVERSION, view)
    })?)
}

/// The leg's present value on `market`, discounted on EUR collateral.
fn npv(leg: &Leg, market: &MarketContext) -> Result<f64> {
    Ok(leg.npv_on(market, &Currency::EUR.into())?)
}

// --- 2. The CMS rate and its convexity adjustment ------------------------------
// The forward swap rate is what a swap starting on the fixing date is struck
// at today. A CMS coupon pays that rate once, three months later, not as a
// stream of annuity payments, so a receiver is long convexity: when rates
// rise the coupon pays more and is discounted less steeply than the swap
// itself would be. The adjusted rate is above the forward.
fn adjustment(market: &MarketContext) -> Result<(f64, f64)> {
    let ten = rate(market, "10Y")?;
    let (forward, cms) = (ten.forward, ten.rate);
    println!("10Y forward swap rate  {:.6}%", forward * 100.0);
    println!(
        "10Y CMS rate           {:.6}%  (adjustment {:.2}bp)",
        cms * 100.0,
        (cms - forward) * 1e4
    );
    assert!(cms > forward, "the convexity adjustment is positive");
    Ok((forward, cms))
}

// --- 3. CMS caplet and floorlet ------------------------------------------------
// A CMS call pays max(S - K, 0), a put max(K - S, 0), both on the paid-once
// swap rate S. Their difference is S - K whatever S turns out to be, so call
// less put is the CMS rate less the strike: put-call parity, which holds
// because both are replicated off the same smile.
fn options(market: &MarketContext, cms: f64) -> Result<()> {
    let ten = SwapIndex::new(INDEX, "10Y".parse()?)?;
    let projection = ten.projection();
    let option = |kind| {
        market.priced(&ten.risk_factors(&projection), |view| {
            cms_option(&ten, FIXING, PAYMENT, REVERSION, STRIKE, kind, view)
        })
    };
    let (call, put) = (option(OptionKind::Call)?, option(OptionKind::Put)?);
    println!(
        "call {:.6}%  put {:.6}%  call - put {:.6}%  CMS - K {:.6}%",
        call * 100.0,
        put * 100.0,
        (call - put) * 100.0,
        (cms - STRIKE) * 100.0
    );
    assert!(call > 0.0 && put > 0.0);
    assert!(((call - put) - (cms - STRIKE)).abs() < 1e-12);
    Ok(())
}

// --- 4. A CMS spread coupon -----------------------------------------------------
// A 10Y-less-2Y spread coupon is a steepener. With no cap or floor on it, its
// value is linear in the two rates, so the correlation between them does not
// enter: it pays the difference of the two adjusted rates. The correlation
// only matters once an option sits on the spread.
fn spread(market: &MarketContext, cms: f64) -> Result<()> {
    let cms_2y = rate(market, "2Y")?.rate;
    let (ten, two) = (
        SwapIndex::new(INDEX, "10Y".parse()?)?,
        SwapIndex::new(INDEX, "2Y".parse()?)?,
    );
    let projection = ten.projection();
    let mut spreads = Vec::new();
    for rho in [0.5, 0.9] {
        spreads.push(market.priced(&ten.risk_factors(&projection), |view| {
            cms_spread_coupon_rate(
                &ten, &two, FIXING, PAYMENT, REVERSION, rho, 1.0, 0.0, None, view,
            )
        })?);
    }
    println!(
        "2Y CMS rate {:.6}%; 10Y less 2Y {:.6}% at rho 0.5, {:.6}% at rho 0.9",
        cms_2y * 100.0,
        spreads[0] * 100.0,
        spreads[1] * 100.0
    );
    assert!(spreads.iter().all(|s| (s - (cms - cms_2y)).abs() < 1e-12));
    Ok(())
}

// --- 5. The coupon in a leg ----------------------------------------------------
// Built as a coupon on the same mean reversion, the CMS rate takes its fixing
// from the index: two TARGET business days before the accrual starts. Its
// cashflow row carries the fixing date, the adjusted rate from step 2 and the
// amount notional x rate x ACT/360 fraction; with one payment, the leg is
// worth that amount discounted on €STR.
fn in_a_leg(market: &MarketContext, cms: f64) -> Result<()> {
    let ten = SwapIndex::new(INDEX, "10Y".parse()?)?;
    let (start, payment) = (ACCRUAL_START, PAYMENT);
    let coupon = CmsCoupon::on_index(
        &ten,
        start,
        payment,
        payment,
        NOTIONAL,
        1.0,
        0.0,
        "ACT/360".parse()?,
        REVERSION,
    );
    let leg = Leg::new(vec![AnyCoupon::Cms(coupon)], Direction::Receive);
    let eur = CollateralSpec::from(Currency::EUR);
    let row = leg.cashflow_records(market, &eur)?;
    let fixes = row["fixing_date"].dates().expect("dates")[0].expect("a fixing date");
    let (rate, amount) = (
        row["rate"].numbers().expect("numbers")[0],
        row["amount"].numbers().expect("numbers")[0],
    );
    let npv = npv(&leg, market)?;
    println!(
        "fixes {fixes}  rate {:.6}%  amount {amount:.2}  npv {npv:.2}",
        rate * 100.0
    );
    assert_eq!(fixes, FIXING);
    assert!((rate - cms).abs() < 1e-12);
    let days = f64::from((payment - start).get_days());
    assert!((amount - NOTIONAL * cms * days / 360.0).abs() < 1e-6);
    let (discount, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    assert!((npv - amount * discount.view::<f64>().discount(payment)?).abs() < 1e-6);
    Ok(())
}

// --- 6. More vol, more convexity -----------------------------------------------
// The adjustment is the value of the convexity the receiver is long, so it
// grows with the smile's level. The forward swap rate is read off the curves
// alone and does not move.
fn more_vol(forward: f64, cms: f64) -> Result<()> {
    let up = rate(&marked(1.5)?, "10Y")?;
    println!(
        "vols x1.5: adjustment {:.2}bp against {:.2}bp",
        (up.rate - up.forward) * 1e4,
        (cms - forward) * 1e4
    );
    assert_eq!(up.forward, forward);
    assert!(up.rate - up.forward > cms - forward);
    Ok(())
}

fn main() -> Result<()> {
    let market = marked(1.0)?;
    let (forward, cms) = adjustment(&market)?;
    options(&market, cms)?;
    spread(&market, cms)?;
    in_a_leg(&market, cms)?;
    more_vol(forward, cms)
}
