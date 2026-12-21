//! A European option on a Treasury-style note at the 2 November 2026 close —
//! the Rust twin of `examples/python/bonds/bond_option.py`, step for step on
//! the same verbs.
//!
//! What it is: the right to buy (call) or sell (put) a fixed-rate note at a
//! stated price on one expiry date. Dealers write these for asset managers who
//! want to add or shed duration at a level, and they are the building block of
//! callable bonds. The option is on the note's price, but the market quotes
//! its volatility in yield terms, so the desk converts one into the other.
//!
//! Convention: strikes are quoted per 100 clean, as the note trades; the cash
//! paid at exercise is the strike plus the accrued on the exercise settlement
//! date (the dirty strike). The yield-vol engine prices Black on the forward
//! dirty price, with a price volatility of yield vol x forward duration x
//! forward yield (lognormal surface) or yield vol x forward duration x forward
//! price (normal surface), and discounts the payoff from expiry on the
//! collateral curve. The Hull-White engine instead prices the note as a
//! portfolio of zero-coupon options (Jamshidian's decomposition) on a fitted
//! short-rate model. Expiry is measured on ACT/365 Fixed from the valuation
//! date.
//!
//! What it shows:
//!   1. Black on the forward price, and the price volatility it uses;
//!   2. put-call parity: a call less a put is a forward purchase at the strike;
//!   3. three ways to state one strike: clean, dirty, or as a yield;
//!   4. the premium rebuilt from the Black-76 kernel;
//!   5. a normal (basis-point) yield vol surface;
//!   6. the Hull-White engine: parity holds there too, and vol adds value.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The note, the yield vol surfaces and the Hull-White
//! parameters are made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example bonds-bond_option

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BondOption, BondOptionDiagnostics, BondOptionEngine, BondStrike, CallableBond,
    Currency, DayCountFraction, FixedRateBond, Frequency, MarketContext, OptionKind, PriceBasis,
    RateVolSurface, VolConvention, YieldCurve, YieldQuoteConvention, black76,
    bond_option_diagnostics, forward_price,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a fictional 3.75%
// semiannual note maturing in August 2033, six-month options on it struck at
// 99.50 clean, yield vol surfaces by expiry (rows) x underlying tenor
// (columns, years), and Hull-White mean reversion 3% with sigma 90bp.
const EXPIRY: Date = date(2027, 5, 3);
const STRIKE: f64 = 99.50;
const EXPIRIES: [f64; 4] = [0.25, 0.5, 1.0, 2.0];
const TENORS: [f64; 3] = [2.0, 5.0, 10.0];
const LOGNORMAL_VOLS: [[f64; 3]; 4] = [
    [0.235, 0.215, 0.205],
    [0.230, 0.212, 0.202],
    [0.224, 0.208, 0.199],
    [0.218, 0.204, 0.196],
];
const NORMAL_VOLS: [[f64; 3]; 4] = [
    [0.0094, 0.0089, 0.0084],
    [0.0093, 0.0088, 0.0083],
    [0.0091, 0.0087, 0.0082],
    [0.0089, 0.0085, 0.0081],
];
const MEAN_REVERSION: f64 = 0.03;
const SIGMA: f64 = 0.009;

/// The desk's view of one option: its market and the note under it.
struct Desk {
    note: FixedRateBond,
    curves: MarketContext,
    market: MarketContext,
    df: f64,
}

fn surface(vols: [[f64; 3]; 4], convention: VolConvention) -> Result<RateVolSurface> {
    let rows: Vec<Vec<f64>> = vols.iter().map(|row| row.to_vec()).collect();
    Ok(RateVolSurface::new(
        EXPIRIES.to_vec(),
        TENORS.to_vec(),
        &rows,
        convention,
    )?)
}

impl Desk {
    fn new() -> Result<Self> {
        let usd = Currency::new("USD")?;
        let note = FixedRateBond::bullet(
            usd,
            date(2023, 8, 15),
            date(2033, 8, 15),
            0.0375,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
        )?;
        let curves = MarketContext::new(MARKET_DATE)
            .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
        let market = curves
            .clone()
            .with_bond_yield_vols("USD", surface(LOGNORMAL_VOLS, VolConvention::Lognormal)?)
            .with_hull_white(usd, MEAN_REVERSION, SIGMA);
        let (discount, _) = market
            .curve(&"discount(USD)".parse()?)
            .expect("the USD discount curve");
        let df = discount.view::<f64>().discount(EXPIRY)?;
        Ok(Self {
            note,
            curves,
            market,
            df,
        })
    }

    fn option(
        &self,
        kind: OptionKind,
        strike: BondStrike,
        engine: BondOptionEngine,
    ) -> Result<AnyInstrument> {
        let option = BondOption::new(
            CallableBond::new(self.note.clone(), Vec::new()),
            EXPIRY,
            strike,
            kind,
        )?
        .with_engine(engine);
        Ok(AnyInstrument::from(option))
    }

    fn clean(&self, kind: OptionKind) -> Result<AnyInstrument> {
        self.option(kind, BondStrike::Clean(STRIKE), BondOptionEngine::YieldVol)
    }
}

// --- 1. Black on the forward price ---------------------------------------------
// The note's forward dirty price at exercise settlement is today's dirty price
// carried on the curve. The surface quotes a yield vol for a six-month expiry
// on a (roughly) seven-year note; the engine turns it into a price vol through
// the forward's duration and yield, because a 1% relative move in yield moves
// the price by duration x yield percent. A call is worth more than its
// discounted intrinsic value and less than the discounted forward itself.
fn black_on_the_forward(desk: &Desk) -> Result<(f64, BondOptionDiagnostics)> {
    let call = desk.clean(OptionKind::Call)?;
    let premium = call.npv(&desk.market)?;
    let seen = bond_option_diagnostics(&call, &desk.market)?;
    let (forward, strike) = (seen.forward_dirty, seen.dirty_strike);
    for (field, value) in [
        ("forward_dirty", seen.forward_dirty),
        ("forward_yield", seen.forward_yield),
        ("forward_duration", seen.forward_duration),
        ("yield_vol", seen.yield_vol),
        ("price_vol", seen.price_vol),
        ("accrued_at_exercise", seen.accrued_at_exercise),
        ("dirty_strike", seen.dirty_strike),
        ("expiry_years", seen.expiry_years),
    ] {
        println!("{field:20} {value:.6}");
    }
    println!("{:20} {premium:.6}", "call premium");
    let carried = forward_price(&desk.note, &desk.market, EXPIRY, PriceBasis::Dirty, None)?;
    assert_eq!(forward, carried, "spot carried to exercise");
    assert!(
        (strike - (STRIKE + seen.accrued_at_exercise)).abs() < 1e-12,
        "a clean strike pays the accrued on top"
    );
    assert!(
        (seen.price_vol - seen.yield_vol * seen.forward_duration * seen.forward_yield).abs()
            < 1e-15
    );
    assert!(desk.df * (forward - strike).max(0.0) < premium && premium < desk.df * forward);
    Ok((premium, seen))
}

// --- 2. Put-call parity ------------------------------------------------------
// Long a call and short a put at the same strike is buying the note forward
// at the strike, whatever the volatility: C - P = DF(T) (F - K). A dealer uses
// it to check a vol quote is consistent across the two sides.
fn parity(desk: &Desk, premium: f64, seen: &BondOptionDiagnostics) -> Result<()> {
    let put_premium = desk.clean(OptionKind::Put)?.npv(&desk.market)?;
    let forward_purchase = desk.df * (seen.forward_dirty - seen.dirty_strike);
    println!("call - put           {:.6}", premium - put_premium);
    println!("DF (F - K)           {forward_purchase:.6}");
    assert!(((premium - put_premium) - forward_purchase).abs() < 1e-10);
    Ok(())
}

// --- 3. Three ways to state one strike ---------------------------------------
// A client may write the strike clean (99.50), dirty (99.50 plus the accrued
// at exercise), or as the yield at which the note prices 99.50 clean on the
// exercise date. All three are the same economic option, and price the same.
fn three_strikes(desk: &Desk, premium: f64, seen: &BondOptionDiagnostics) -> Result<()> {
    let strike_yield = desk.note.yield_(
        STRIKE,
        EXPIRY,
        PriceBasis::Clean,
        YieldQuoteConvention::Default,
        None,
    )?;
    let dirty = BondStrike::Dirty(STRIKE + seen.accrued_at_exercise);
    let by_dirty = desk
        .option(OptionKind::Call, dirty, BondOptionEngine::YieldVol)?
        .npv(&desk.market)?;
    let at_yield = BondStrike::Yield(strike_yield);
    let by_yield = desk
        .option(OptionKind::Call, at_yield, BondOptionEngine::YieldVol)?
        .npv(&desk.market)?;
    println!("strike yield         {:.6}%", strike_yield * 100.0);
    println!("struck dirty         {by_dirty:.6}");
    println!("struck at yield      {by_yield:.6}");
    assert!((by_dirty - premium).abs() < 1e-12);
    assert!((by_yield - premium).abs() < 1e-9);
    Ok(())
}

// --- 4. The premium rebuilt from the Black-76 kernel -------------------------
// Nothing hidden: the engine's resolved inputs through Black-76 (undiscounted,
// on the forward), discounted from expiry, land on the booked premium to the
// bit. Face is 100, so the per-100 premium is the value.
fn black_by_hand(desk: &Desk, premium: f64, seen: &BondOptionDiagnostics) -> Result<()> {
    let undiscounted: f64 = black76(
        seen.forward_dirty,
        seen.dirty_strike,
        seen.price_vol,
        seen.expiry_years,
        OptionKind::Call,
    )?;
    println!("Black-76 x DF        {:.6}", undiscounted * desk.df);
    assert_eq!(undiscounted * desk.df, premium);
    let days = (EXPIRY - MARKET_DATE).get_days();
    assert_eq!(seen.expiry_years, f64::from(days) / 365.0);
    Ok(())
}

// --- 5. A normal yield vol surface -------------------------------------------
// Quoted in basis points of yield, a normal vol converts with the forward
// price instead of the forward yield, and the premium is Bachelier's on the
// price. The forward and the parity relation do not depend on the surface.
fn normal_vols(desk: &Desk, seen: &BondOptionDiagnostics) -> Result<()> {
    let on_normal = desk
        .curves
        .clone()
        .with_bond_yield_vols("USD", surface(NORMAL_VOLS, VolConvention::Normal)?);
    let call = desk.clean(OptionKind::Call)?;
    let normal_premium = call.npv(&on_normal)?;
    let normal_seen = bond_option_diagnostics(&call, &on_normal)?;
    println!(
        "normal yield vol     {:.2} bp",
        normal_seen.yield_vol * 10_000.0
    );
    println!("normal price vol     {:.6} per 100", normal_seen.price_vol);
    println!("normal premium       {normal_premium:.6}");
    let forward = seen.forward_dirty;
    assert!(
        (normal_seen.price_vol - normal_seen.yield_vol * normal_seen.forward_duration * forward)
            .abs()
            < 1e-12
    );
    assert_eq!(normal_seen.forward_dirty, forward);
    let put = desk.clean(OptionKind::Put)?.npv(&on_normal)?;
    assert!(((normal_premium - put) - desk.df * (forward - seen.dirty_strike)).abs() < 1e-10);
    Ok(())
}

// --- 6. The Hull-White engine ------------------------------------------------
// Under a one-factor short-rate model the note's price at expiry is
// decreasing in the short rate, so the call splits into calls on each
// remaining cash flow, each struck at that flow's value at the critical rate
// (Jamshidian). The model is fitted to today's curve, so the forward is the
// same and parity holds as before; more short-rate volatility means a more
// valuable option.
fn hull_white(desk: &Desk, seen: &BondOptionDiagnostics) -> Result<()> {
    let strike = BondStrike::Clean(STRIKE);
    let hw_call = desk.option(OptionKind::Call, strike, BondOptionEngine::HullWhite)?;
    let hw_put = desk.option(OptionKind::Put, strike, BondOptionEngine::HullWhite)?;
    let hw_premium = hw_call.npv(&desk.market)?;
    let calmer =
        desk.market
            .clone()
            .with_hull_white(Currency::new("USD")?, MEAN_REVERSION, SIGMA / 2.0);
    let calm_premium = hw_call.npv(&calmer)?;
    println!("Hull-White call      {hw_premium:.6}");
    println!("  at half the sigma  {calm_premium:.6}");
    let forward_purchase = desk.df * (seen.forward_dirty - seen.dirty_strike);
    assert!(((hw_premium - hw_put.npv(&desk.market)?) - forward_purchase).abs() < 1e-9);
    assert!(calm_premium < hw_premium, "vol adds value");
    Ok(())
}

fn main() -> Result<()> {
    let desk = Desk::new()?;
    let (premium, seen) = black_on_the_forward(&desk)?;
    parity(&desk, premium, &seen)?;
    three_strikes(&desk, premium, &seen)?;
    black_by_hand(&desk, premium, &seen)?;
    normal_vols(&desk, &seen)?;
    hull_white(&desk, &seen)
}
