//! A corporate bond quote at the 2 November 2026 close, read as cash, yield
//! and spreads — the Rust twin of `examples/python/bonds/spread_measures.py`,
//! step for step on the same verbs.
//!
//! What it is: a credit trader's screen for one fixed-coupon corporate bond.
//! Turn the clean quote into the cash that changes hands, into a yield and
//! back, size its rate risk, then say how much the bond pays over the
//! risk-free curves. The spreads are how credit is compared across issuers: a
//! z-spread over the swap curve, and yield spreads over a government curve
//! (G-spread) and over swaps (I-spread).
//!
//! Convention: a USD corporate pays semiannually on 30/360 and is quoted clean
//! per 100; the buyer also pays the coupon accrued since the last payment
//! date. The street yield compounds semiannually. The z-spread is one
//! continuously compounded spread added to every zero rate of the curve so
//! that the discounted flows equal the dirty price. G- and I-spreads are
//! differences of yields at the bond's maturity, read on the street
//! convention. Settlement is taken on the close itself, so the bond and the
//! curves share one date.
//!
//! What it shows:
//!   1. the swap curve from the close, and a government curve from zero rates;
//!   2. a clean quote to cash, and a yield to price and back;
//!   3. DV01 from the yield, against a one-basis-point bump;
//!   4. the z-spread, the same from the clean or the dirty price;
//!   5. pinning the z-spread as a security spread gives the quote back;
//!   6. G- and I-spread, which differ by exactly the swap spread;
//!   7. spread duration, against bumps of the pinned spread.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The bond, its quote and the government zero rates
//! are made-up data for illustration, not a market record: a fictional
//! logistics issuer.
//!
//! Run:  cargo run -p helixio-examples --example bonds-spread_measures

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, CallableBond, CollateralSpec, Currency, Curve, DayCountFraction, FixedRateBond,
    FlatSpread, Frequency, MarketContext, PriceBasis, YieldCurve, YieldQuoteConvention,
    curve_yield_at, pv_weighted_time, spread_over_curve, z_spread,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a 4.85% semiannual
// bond of a fictional issuer, "Harborline Logistics", maturing 1 March 2032,
// quoted 99.60 clean on 12 million of face; a Treasury curve stated from
// continuously compounded zero rates, a little above the SOFR swaps.
const ISSUE: Date = date(2026, 3, 1);
const MATURITY: Date = date(2032, 3, 1);
const COUPON: f64 = 0.0485;
const QUOTE: f64 = 99.60;
const FACE: f64 = 12_000_000.0;
const GOVERNMENT_ZEROS: [(u32, f64); 6] = [
    (1, 0.0386),
    (2, 0.0380),
    (3, 0.0380),
    (5, 0.0386),
    (7, 0.0395),
    (10, 0.0408),
];
const KEY: &str = "HARBORLINE-2032";
const SETTLEMENT: Date = MARKET_DATE;
const STREET: YieldQuoteConvention = YieldQuoteConvention::UsStreet;

/// The remaining payment dates: 1 March and 1 September, to maturity.
fn payments() -> Vec<Date> {
    (0..11)
        .map(|k| date(2027 + k / 2, if k % 2 == 0 { 3 } else { 9 }, 1))
        .collect()
}

/// The k-th remaining flow per 100 face: a coupon, and the face at the end.
fn amount(k: usize) -> f64 {
    100.0 * COUPON / 2.0
        + if k == payments().len() - 1 {
            100.0
        } else {
            0.0
        }
}

/// ACT/365 Fixed years from settlement, the time the z-spread compounds on.
fn years(paid: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(SETTLEMENT, paid)
}

/// A flat security spread, as a curve a market can pin.
fn flat(spread: f64) -> Result<Curve> {
    Ok(Curve::FlatSpread(FlatSpread::new(MARKET_DATE, spread)?))
}

// --- 1. The swap curve and a government curve --------------------------------
// The swap curve is the SOFR OIS curve the USD recipe marks from the close: it
// is what a bond swapped to floating is funded against. No recipe builds a
// Treasury curve from these quotes, so the government curve is stated
// directly from its zero rates, read linearly between nodes.
fn curves() -> Result<(MarketContext, Curve, Curve)> {
    let usd = CollateralSpec::from(Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (swap, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let close = MARKET_DATE;
    let nodes: Vec<(Date, f64)> = GOVERNMENT_ZEROS
        .iter()
        .map(|&(years, rate)| (close + jiff::Span::new().months(12 * years), rate))
        .collect();
    let government = Curve::from_zero_rates(close, &nodes, DayCountFraction::Act365Fixed)?;
    let maturity = MATURITY;
    let (on_swaps, on_government) = (
        swap.view::<f64>().discount(maturity)?,
        government.view::<f64>().discount(maturity)?,
    );
    println!("discount to maturity: swaps {on_swaps:.6}, government {on_government:.6}");
    assert!(
        on_government < on_swaps,
        "Treasuries yield above swaps here"
    );
    Ok((market, (*swap).clone(), government))
}

// --- 2. A clean quote to cash, and a yield to price and back -----------------
// Bonds are quoted clean so the price does not jump on every coupon date; the
// cash is the clean price plus the accrued coupon, the seller's share of the
// coupon the buyer will collect in full. The yield is the one street rate that
// discounts the flows to that price; turning a round yield back into a price
// is the trader's other everyday question, and the two are inverses.
fn quote_to_cash(bond: &FixedRateBond) -> Result<(f64, f64)> {
    let settlement = SETTLEMENT;
    let accrued = bond.accrued(settlement);
    let dirty = QUOTE + accrued;
    let y = bond.yield_(QUOTE, settlement, PriceBasis::Clean, STREET, None)?;
    let at_five = bond.price(0.05, settlement, PriceBasis::Clean, STREET, None);
    println!("accrued per 100      {accrued:.6}");
    println!("cash per 100         {dirty:.6}");
    println!("cash on the face     {:.2}", dirty * FACE / 100.0);
    println!("yield of {QUOTE:.2}      {:.6}%", y * 100.0);
    println!("clean at 5.00%       {at_five:.6}");
    let price = |basis| bond.price(y, settlement, basis, STREET, None);
    assert!((price(PriceBasis::Dirty) - price(PriceBasis::Clean) - accrued).abs() < 1e-12);
    assert!(
        (price(PriceBasis::Clean) - QUOTE).abs() < 1e-10,
        "the yield reprices the quote"
    );
    assert!(
        (bond.yield_(at_five, settlement, PriceBasis::Clean, STREET, None)? - 0.05).abs() < 1e-12
    );
    // Below par means a yield above the coupon; a higher yield means a lower price.
    assert!(y > COUPON && at_five < QUOTE);
    Ok((dirty, y))
}

// --- 3. DV01 from the yield ----------------------------------------------------
// DV01 is the cash a one-basis-point fall in yield makes, per 100 of face: the
// number a trader multiplies by a yield move to read P&L, and divides into
// another bond's DV01 to size a hedge. It is checked against central
// differences of the dirty price one basis point either side.
fn dv01(bond: &FixedRateBond, y: f64) -> Result<()> {
    let settlement = SETTLEMENT;
    let dv01 = bond.dv01(y, settlement, STREET, None)?;
    let h = 0.0001;
    let up = bond.price(y + h, settlement, PriceBasis::Dirty, STREET, None);
    let down = bond.price(y - h, settlement, PriceBasis::Dirty, STREET, None);
    println!("DV01 per 100         {dv01:.6}");
    println!("DV01 on the face     {:.2}", dv01 * FACE / 100.0);
    assert!((dv01 - (down - up) / 2.0).abs() < 1e-7);
    Ok(())
}

// --- 4. The z-spread over the swap curve ---------------------------------------
// A yield spread compares two single numbers; the z-spread uses the whole
// curve. It is the one continuous spread that, added to every zero rate of the
// swap curve, discounts each flow to the dirty price. A clean quote and its
// dirty price are the same trade, so they give the same spread.
fn the_z_spread(
    bond: &FixedRateBond,
    market: &MarketContext,
    swap: &Curve,
    dirty: f64,
) -> Result<f64> {
    let z = z_spread(bond, market, QUOTE, PriceBasis::Clean, None)?;
    let z_from_dirty = z_spread(bond, market, dirty, PriceBasis::Dirty, None)?;
    println!("z-spread             {:.4} bp", z * 10_000.0);
    println!("from the dirty       {:.4} bp", z_from_dirty * 10_000.0);
    let curve = swap.view::<f64>();
    let mut by_hand = 0.0;
    for (k, paid) in payments().into_iter().enumerate() {
        by_hand += amount(k) * curve.discount(paid)? * (-z * years(paid)).exp();
    }
    assert!(
        (by_hand - dirty).abs() < 1e-8,
        "the spread discounts the flows to the dirty price"
    );
    assert!((z_from_dirty - z).abs() < 1e-12);
    assert!(z > 0.0, "the issuer pays over the risk-free curve");
    Ok(z)
}

// --- 5. Pinning the z-spread reprices the quote -----------------------------
// Pin the z-spread under the bond's own key and value the bond on it: the
// quote comes back, and a second z-spread on top finds nothing left. This is
// how a desk marks an illiquid bond: hold its spread, let the curve move.
fn pinned(
    bond: &FixedRateBond,
    market: &MarketContext,
    z: f64,
    dirty: f64,
) -> Result<(AnyInstrument, f64)> {
    let pinned = market.clone().with_security_spread(KEY, flat(z)?);
    let on_spread = AnyInstrument::from(CallableBond::new(bond.clone(), Vec::new()).spread_by(KEY));
    let repriced = on_spread.npv(&pinned)?;
    let residual = z_spread(bond, &pinned, QUOTE, PriceBasis::Clean, Some(KEY))?;
    println!("value on the spread  {repriced:.6}");
    println!("residual spread      {:.8} bp", residual.abs() * 10_000.0);
    assert!((repriced - dirty).abs() < 1e-8);
    assert!(residual.abs() < 1e-10);
    Ok((on_spread, repriced))
}

// --- 6. G-spread and I-spread -------------------------------------------------
// The G-spread is the bond's yield over the government curve's yield at the
// bond's maturity; the I-spread is the same over the swap curve. Both curve
// yields are read on the street convention so the subtraction is like for
// like. Their difference is therefore exactly the swap spread at maturity.
fn yield_spreads(
    bond: &FixedRateBond,
    swap: &Curve,
    government: &Curve,
    dirty: f64,
    y: f64,
) -> Result<()> {
    let (settlement, maturity) = (SETTLEMENT, MATURITY);
    let bond_basis = STREET
        .basis(Frequency::SemiAnnual)
        .expect("a compounding convention");
    let curve_basis = STREET
        .basis(Frequency::Annual)
        .expect("a compounding convention");
    let (swap, government) = (swap.view::<f64>(), government.view::<f64>());
    let g_spread = spread_over_curve(bond, &government, dirty, settlement, bond_basis)?;
    let i_spread = spread_over_curve(bond, &swap, dirty, settlement, bond_basis)?;
    let government_yield = curve_yield_at(&government, maturity, curve_basis)?;
    let swap_yield = curve_yield_at(&swap, maturity, curve_basis)?;
    println!("bond yield           {:.6}%", y * 100.0);
    println!("government at mat.   {:.6}%", government_yield * 100.0);
    println!("swaps at mat.        {:.6}%", swap_yield * 100.0);
    println!("G-spread             {:.4} bp", g_spread * 10_000.0);
    println!("I-spread             {:.4} bp", i_spread * 10_000.0);
    assert!((g_spread - (y - government_yield)).abs() < 1e-12);
    assert!((i_spread - (y - swap_yield)).abs() < 1e-12);
    assert!(((g_spread - i_spread) - (swap_yield - government_yield)).abs() < 1e-15);
    // The government curve sits above the swap curve here, so the G-spread is tighter.
    assert!(g_spread < i_spread);
    Ok(())
}

// --- 7. Spread duration --------------------------------------------------------
// Spread duration is the price sensitivity to the spread alone, the curve held
// still: the PV-weighted mean time of the flows discounted at the curve plus
// the spread. It is what a credit desk hedges with CDS rather than with
// swaps. The flows go in as (time, value on the curve) pairs, and the result
// is checked against bumping the pinned spread one basis point either side.
fn spread_duration(
    market: &MarketContext,
    swap: &Curve,
    on_spread: &AnyInstrument,
    z: f64,
    repriced: f64,
) -> Result<()> {
    let curve = swap.view::<f64>();
    let mut flows = Vec::new();
    for (k, paid) in payments().into_iter().enumerate() {
        flows.push((years(paid), amount(k) * curve.discount(paid)?));
    }
    let continuous = YieldQuoteConvention::Continuous
        .basis(Frequency::Annual)
        .expect("a compounding convention");
    let duration = pv_weighted_time(&flows, z, continuous);
    let h = 0.0001;
    let at = |s: f64| -> Result<f64> {
        Ok(on_spread.npv(&market.clone().with_security_spread(KEY, flat(z + s)?))?)
    };
    let by_bumping = (at(-h)? - at(h)?) / (2.0 * h) / repriced;
    println!("spread duration      {duration:.6}");
    println!("by bumping           {by_bumping:.6}");
    assert!((duration - by_bumping).abs() < 1e-5);
    Ok(())
}

fn main() -> Result<()> {
    let bond = FixedRateBond::bullet(
        Currency::new("USD")?,
        ISSUE,
        MATURITY,
        COUPON,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )?;
    let (market, swap, government) = curves()?;
    let (dirty, y) = quote_to_cash(&bond)?;
    dv01(&bond, y)?;
    let z = the_z_spread(&bond, &market, &swap, dirty)?;
    let (on_spread, repriced) = pinned(&bond, &market, z, dirty)?;
    yield_spreads(&bond, &swap, &government, dirty, y)?;
    spread_duration(&market, &swap, &on_spread, z, repriced)
}
