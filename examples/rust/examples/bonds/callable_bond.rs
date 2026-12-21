//! A callable corporate bond at the 2 November 2026 close: the issuer's
//! option — the Rust twin of `examples/python/bonds/callable_bond.py`, step for
//! step on the same verbs.
//!
//! What it is: a fixed-coupon corporate bond the issuer may redeem early, at
//! par, on set dates. The holder owns the plain bond and has sold the issuer a
//! Bermudan option to buy it back. When rates fall the issuer calls and
//! refinances cheaper, so the holder's upside is capped; the price of that cap
//! is the option the holder is short.
//!
//! Convention: a USD corporate pays semiannually on 30/360 and settles T+1;
//! prices are quoted clean per 100 of face. The call is an issuer right,
//! exercised on the lattice whenever calling is worth more to the issuer than
//! letting the bond run. The option is priced on a one-factor Hull-White
//! lattice fitted to the SOFR discount curve. The street compares a callable by
//! its option-adjusted spread (OAS), the flat spread over the curve that
//! reprices the quote on that lattice, and by its yield to worst, the lowest
//! yield over every redemption date the issuer could choose.
//!
//! What it shows:
//!   1. the call is the holder's loss: callable below the bullet;
//!   2. OAS from a quoted price and back, continuous and semiannual;
//!   3. yield to each call, and the yield to worst as their minimum;
//!   4. effective duration, convexity and DV01, against bumps of the OAS;
//!   5. a put is the holder's option: it adds value instead.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The bond, its quote and the Hull-White parameters
//! are made-up data for illustration, not a market record: a fictional utility
//! issuer.
//!
//! Run:  cargo run -p helixio-examples --example bonds-callable_bond

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Callability, CallableBond, Currency, DayCountFraction, FixedRateBond, Frequency,
    MarketContext, PriceBasis, YieldQuoteConvention, callable_oas, clean_price_at_oas,
    compounded_oas, effective_risk, hull_white_mean_reversion_label, hull_white_sigma_label,
    yield_to_call, yield_to_maturity_scenario, yield_to_worst,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a seven-year 5.40%
// semiannual bond of a fictional utility, "Northwind Power", callable at par
// on two coupon dates, quoted 102.40 clean; Hull-White mean reversion 3% and
// a normal short-rate vol of 95bp a year.
const ISSUE: Date = date(2025, 8, 15);
const MATURITY: Date = date(2032, 8, 15);
const FIRST_CALL: Date = date(2028, 8, 15);
const SECOND_CALL: Date = date(2030, 8, 15);
const COUPON: f64 = 0.054;
const QUOTE: f64 = 102.40;
const MEAN_REVERSION: f64 = 0.03;
const SIGMA: f64 = 0.0095;
const SETTLEMENT: Date = MARKET_DATE;
const STREET: YieldQuoteConvention = YieldQuoteConvention::UsStreet;

/// The 5.40% semiannual 30/360 bond from its issue date to `maturity`.
fn fixed_rate_bond(maturity: Date) -> Result<FixedRateBond> {
    Ok(FixedRateBond::bullet(
        Currency::new("USD")?,
        ISSUE,
        maturity,
        COUPON,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )?)
}

fn callable_bond(bond: &FixedRateBond, schedule: Vec<Callability>) -> AnyInstrument {
    AnyInstrument::from(CallableBond::new(bond.clone(), schedule))
}

// --- 1. The call is the holder's loss -----------------------------------------
// The market is the SOFR curve plus the Hull-White parameters the lattice
// needs: the curve fixes today's discount factors, the model how rates may
// move from here. An empty schedule is the bullet on the same lattice, so the
// difference between the two values is the issuer's call option and nothing
// else. The holder is short it, so the callable is always worth less.
fn the_call(bond: &FixedRateBond) -> Result<(MarketContext, AnyInstrument, f64)> {
    let usd = Currency::new("USD")?;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_pinned_input(hull_white_mean_reversion_label(usd), MEAN_REVERSION)
        .with_pinned_input(hull_white_sigma_label(usd), SIGMA);
    let callable = callable_bond(
        bond,
        vec![
            Callability::call(FIRST_CALL, 100.0),
            Callability::call(SECOND_CALL, 100.0),
        ],
    );
    let bullet = callable_bond(bond, Vec::new());
    let (bullet_value, callable_value) = (bullet.npv(&market)?, callable.npv(&market)?);
    println!("bullet, dirty per 100    {bullet_value:.6}");
    println!("callable, dirty per 100  {callable_value:.6}");
    println!(
        "issuer's call worth      {:.6}",
        bullet_value - callable_value
    );
    assert!(
        callable_value < bullet_value,
        "the holder is short the call"
    );
    Ok((market, callable, bullet_value))
}

// --- 2. OAS from a quoted price and back --------------------------------------
// The quote prices in two things the curve does not: the issuer's credit and
// liquidity. The OAS is the flat continuously compounded spread added to the
// curve, on the same lattice and with the call still exercised optimally,
// that brings the model price to the quote. "Option-adjusted" because the
// option's value is already taken out: what is left is pay for credit. Desks
// quote it at the bond's own frequency, m (exp(s/m) - 1).
fn oas(callable: &AnyInstrument, market: &MarketContext) -> Result<(f64, f64)> {
    let oas = callable_oas(callable, market, QUOTE)?;
    let repriced = clean_price_at_oas(callable, market, oas)?;
    let semiannual = compounded_oas(oas, Frequency::SemiAnnual);
    println!("quoted clean             {QUOTE:.4}");
    println!("OAS, continuous          {:.3} bp", oas * 10_000.0);
    println!("OAS, semiannual          {:.3} bp", semiannual * 10_000.0);
    println!("repriced clean           {repriced:.6}");
    assert!(
        (repriced - QUOTE).abs() < 1e-6,
        "the OAS gives the quote back"
    );
    assert!(
        clean_price_at_oas(callable, market, oas + 0.0001)? < repriced,
        "price falls as spread rises"
    );
    assert!((semiannual - 2.0 * ((oas / 2.0).exp() - 1.0)).abs() < 1e-15);
    Ok((oas, repriced))
}

// --- 3. Yield to each call, and the yield to worst ----------------------------
// A yield needs one set of cash flows, and a callable has several: one for
// each date the issuer might redeem. Each call date is a scenario in which the
// bond pays its coupons to that date and then the call price. The yield to
// worst is the lowest of these yields and the yield to maturity: the return a
// buyer is sure of whatever the issuer does. A par call on a coupon date is
// exactly a shorter bond maturing that day.
fn yields(bond: &FixedRateBond, callable: &AnyInstrument) -> Result<()> {
    let settlement = SETTLEMENT;
    let dirty = QUOTE + bond.accrued(settlement);
    let to_maturity = bond.yield_(dirty, settlement, PriceBasis::Dirty, STREET, None)?;
    let to_first = yield_to_call(callable, dirty, FIRST_CALL, settlement, STREET, None)?;
    let to_second = yield_to_call(callable, dirty, SECOND_CALL, settlement, STREET, None)?;
    let (worst_date, worst) = yield_to_worst(callable, dirty, settlement, STREET, None)?;
    println!("yield to maturity        {:.6}%", to_maturity * 100.0);
    println!("yield to {}    {:.6}%", FIRST_CALL, to_first * 100.0);
    println!("yield to {}    {:.6}%", SECOND_CALL, to_second * 100.0);
    println!(
        "yield to worst           {:.6}% on {worst_date}",
        worst * 100.0
    );
    assert_eq!(worst, to_maturity.min(to_first).min(to_second));
    assert_eq!(
        yield_to_maturity_scenario(callable, dirty, settlement, STREET, None)?,
        to_maturity
    );
    let shorter = fixed_rate_bond(FIRST_CALL)?;
    assert!(
        (to_first - shorter.yield_(dirty, settlement, PriceBasis::Dirty, STREET, None)?).abs()
            < 1e-12
    );
    // Bought above par, an early par call returns less of the premium paid, so
    // the first call is worse than running to maturity.
    assert!(to_first < to_maturity);
    Ok(())
}

// --- 4. Effective duration, convexity and DV01 --------------------------------
// A bullet's yield duration assumes the flows are fixed, but the callable's
// flows depend on rates: as rates fall the call comes into the money and the
// bond stops gaining. Effective measures shift the whole curve on the lattice
// (the OAS is exactly such a parallel shift) and let the exercise respond.
// They are read here against central differences of one basis point.
fn effective(
    callable: &AnyInstrument,
    market: &MarketContext,
    oas: f64,
    repriced: f64,
) -> Result<()> {
    let moments = effective_risk(callable, market, oas)?;
    let (duration, convexity, dv01) = (
        moments.effective_duration(),
        moments.effective_convexity(),
        moments.effective_dv01(),
    );
    let h = 0.0001;
    let up = clean_price_at_oas(callable, market, oas + h)?;
    let down = clean_price_at_oas(callable, market, oas - h)?;
    println!("effective duration       {duration:.6}");
    println!("effective convexity      {convexity:.6}");
    println!("effective DV01 per 100   {dv01:.6}");
    println!("bumped DV01 per 100      {:.6}", (down - up) / 2.0);
    assert!(
        (dv01 - (down - up) / 2.0).abs() < 1e-6,
        "DV01 is the one-basis-point bump"
    );
    assert!((duration - (down - up) / (2.0 * h) / repriced).abs() < 1e-4);
    assert!((convexity - (up - 2.0 * repriced + down) / (h * h) / repriced).abs() < 0.5);
    assert!(dv01 > 0.0);
    Ok(())
}

// --- 5. A put is the holder's option -----------------------------------------
// Swap the issuer's call for a holder's put at par on one date: if rates have
// risen (or the issuer's credit has weakened) the holder hands the bond back
// at par. The holder is now long an option, so the bond is worth more than the
// bullet, and its value lies between the bullet and the bullet plus a sure
// par redemption.
fn the_put(
    bond: &FixedRateBond,
    market: &MarketContext,
    bullet_value: f64,
    callable: &AnyInstrument,
) -> Result<()> {
    let putable = callable_bond(bond, vec![Callability::put(date(2029, 8, 15), 100.0)]);
    let putable_value = putable.npv(market)?;
    println!("putable, dirty per 100   {putable_value:.6}");
    println!(
        "holder's put worth       {:.6}",
        putable_value - bullet_value
    );
    assert!(putable_value > bullet_value && bullet_value > callable.npv(market)?);
    Ok(())
}

fn main() -> Result<()> {
    let bond = fixed_rate_bond(MATURITY)?;
    let (market, callable, bullet_value) = the_call(&bond)?;
    let (oas, repriced) = oas(&callable, &market)?;
    yields(&bond, &callable)?;
    effective(&callable, &market, oas, repriced)?;
    the_put(&bond, &market, bullet_value, &callable)
}
