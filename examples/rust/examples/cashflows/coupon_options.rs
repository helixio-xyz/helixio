//! Caps, floors, collars and digitals on a leg's EURIBOR coupons — the Rust
//! twin of `examples/python/cashflows/coupon_options.py`, step for step on the
//! same verbs.
//!
//! What it is: options written on each coupon's rate rather than on the trade
//! as a whole. A capped floating leg is what a borrower with a rate cap pays; a
//! floored one is what a lender with a floor receives; a collar is both; a
//! digital pays a fixed amount when the rate ends past a strike. Each option is
//! valued caplet by caplet off a vol surface the market holds.
//!
//! Convention: EUR quarterly EURIBOR 3M on ACT/360 over TARGET, every coupon
//! carrying the same option. Caplets are valued under the normal (Bachelier)
//! model on a vol grid by expiry, the way EUR caps are quoted since rates went
//! negative. A digital still to fix is replicated as a tight call spread, so its
//! value follows the smile's slope as well as its level.
//!
//! What it shows:
//!   1. one market from the EUR close and a cap vol grid;
//!   2. the plain leg, and what a capped leg needs beyond it;
//!   3. cap-floor parity: capped plus floored is plain plus fixed, whatever the
//!      vol;
//!   4. a collar is the cap and the floor, each against the plain leg;
//!   5. a digital call plus a digital put at one strike is a fixed leg;
//!   6. raising the vols cheapens the capped leg and enriches the floored leg,
//!      and parity still holds.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
//! market in `src/lib.rs`. The cap vol grid and the trade terms below are made
//! up for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example cashflows-coupon_options

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::{
    AnyIndex, Calendar, Collar, CollateralSpec, Currency, Digital, DigitalStrike, Direction,
    LagAdjustment, Leg, LegTerms, MarketContext, PaymentRule, RateVolSurface, Schedule,
    VolConvention, calendar, fixed_rate_leg, ibor_leg_on_index, index,
};

// Made-up data for illustration, not a market record: normal caplet vols for
// EURIBOR 3M, by expiry in years, one column for the index's 0.25Y tenor.
const CAP_EXPIRIES: [f64; 5] = [0.5, 1.0, 2.0, 3.0, 5.0];
const CAP_TENORS: [f64; 1] = [0.25];
const CAP_VOLS: [f64; 5] = [0.0068, 0.0074, 0.0079, 0.0081, 0.0083];
// Made-up trade terms: 12 million receiving EURIBOR 3M for three years.
const NOTIONAL: f64 = 12_000_000.0;
const STRIKE: f64 = 0.0240;
const EFFECTIVE: Date = date(2026, 12, 7);
const TERMINATION: Date = date(2029, 12, 7);

/// The leg's present value on `market`, discounted on EUR collateral.
fn npv(leg: &Leg, market: &MarketContext) -> Result<f64> {
    Ok(leg.npv_on(market, &Currency::EUR.into())?)
}

/// What the leg declares it needs from a market, as `(role, key)` pairs.
fn market_data_needs(leg: &Leg) -> Vec<(String, String)> {
    let projections = leg.projections();
    let eur = CollateralSpec::from(Currency::EUR);
    leg.risk_factors(&eur, &projections).needs()
}

fn collared(leg: &Leg, cap: Option<f64>, floor: Option<f64>) -> Result<Leg> {
    Ok(leg.clone().with_collar(Collar::new(cap, floor)?))
}

// --- 1. Mark the market with its cap vols --------------------------------------
// The recipe builds the curves from the sheet. No recipe builds a vol surface
// from swap quotes, so the cap vols are joined with the market's own verb,
// filed under the currency whose caps they price.
fn marked(scale: f64) -> Result<MarketContext> {
    let rows: Vec<Vec<f64>> = CAP_VOLS.iter().map(|v| vec![v * scale]).collect();
    let surface = RateVolSurface::new(
        CAP_EXPIRIES.to_vec(),
        CAP_TENORS.to_vec(),
        &rows,
        VolConvention::Normal,
    )?;
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_cap_vols(Currency::EUR, surface))
}

// --- 2. The plain leg and what an option adds -----------------------------------
// The plain leg needs a discount curve and the EURIBOR 3M projection. Capping
// its coupons adds one input: the cap vol surface. The leg declares it, so a
// market without it refuses by name rather than pricing the option at zero.
fn legs() -> Result<(Schedule, LegTerms, Leg, Leg)> {
    let target: Arc<dyn Calendar> = calendar("EUTA")?;
    let quarterly = Schedule::builder(
        EFFECTIVE,
        TERMINATION,
        helixrs::Frequency::Quarterly,
        target.as_ref(),
    )
    .with_business_day_convention("ModFollowing".parse()?)
    .with_roll_convention("None".parse()?)
    .with_stub("ShortInitial".parse()?)
    .build()?;
    let pays = quarterly.payment_dates(&LagAdjustment::business_days(
        2,
        "Following".parse()?,
        target.clone(),
    ));
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: "ACT/360".parse()?,
        currency: Currency::EUR,
        direction: Direction::Receive,
        payment: PaymentRule::business_days(2, target),
    };
    let Some(AnyIndex::Ibor(euribor)) = index("EUR-EURIBOR-3M") else {
        panic!("EUR-EURIBOR-3M is a registered term index");
    };
    let plain = ibor_leg_on_index(&quarterly, &terms, &euribor, 1.0, 0.0);
    let fixed_at_strike = fixed_rate_leg(&quarterly, &terms, STRIKE);
    assert_eq!(
        fixed_at_strike.payment_dates(),
        pays,
        "the strip pays on the schedule's lagged dates"
    );
    Ok((quarterly, terms, plain, fixed_at_strike))
}

fn needs(plain: &Leg) -> Result<()> {
    let plain_needs = market_data_needs(plain);
    let capped_needs = market_data_needs(&collared(plain, Some(STRIKE), None)?);
    println!("plain leg needs   {plain_needs:?}");
    println!("capped leg needs  {capped_needs:?}");
    assert!(
        plain_needs.iter().all(|n| capped_needs.contains(n))
            && capped_needs.len() > plain_needs.len(),
        "an option only adds inputs"
    );
    Ok(())
}

// --- 3. Cap-floor parity -----------------------------------------------------------
// A capped coupon pays min(r, K), a floored one max(r, K), and min + max is r +
// K whatever r turns out to be. So a capped leg plus a floored leg is the
// plain leg plus a fixed leg at K, exactly, at any vol: the options cancel.
// The capped leg is the plain leg less the caplets the holder sold; the
// floored leg is the plain leg plus the floorlets it bought.
fn parity(
    plain: &Leg,
    fixed_at_strike: &Leg,
    market: &MarketContext,
) -> Result<(f64, f64, f64, f64)> {
    let capped = npv(&collared(plain, Some(STRIKE), None)?, market)?;
    let floored = npv(&collared(plain, None, Some(STRIKE))?, market)?;
    let (base, fixed) = (npv(plain, market)?, npv(fixed_at_strike, market)?);
    println!("capped {capped:.2}  plain {base:.2}  floored {floored:.2}  fixed at K {fixed:.2}");
    println!(
        "capped + floored {:.2}  plain + fixed {:.2}",
        capped + floored,
        base + fixed
    );
    assert!(capped < base && base < floored);
    assert!((capped + floored - base - fixed).abs() < 1e-6);
    Ok((capped, floored, base, fixed))
}

// --- 4. A collar is a cap and a floor ----------------------------------------------
// A 2.10% floor and a 2.80% cap on every coupon: the receiver gives up rates
// above 2.80% in exchange for protection below 2.10%. Its value is the plain
// leg, less the caplets, plus the floorlets, each read against the plain leg.
fn collar(plain: &Leg, base: f64, market: &MarketContext) -> Result<()> {
    let (cap, floor) = (0.0280, 0.0210);
    let both = npv(&collared(plain, Some(cap), Some(floor))?, market)?;
    let pieces = npv(&collared(plain, Some(cap), None)?, market)?
        + npv(&collared(plain, None, Some(floor))?, market)?
        - base;
    println!("collared {both:.2}  cap + floor - plain {pieces:.2}");
    assert!((both - pieces).abs() < 1e-6);
    Ok(())
}

// --- 5. Digitals ---------------------------------------------------------------
// A cash-or-nothing digital call pays a fixed rate when EURIBOR fixes above
// the strike; the put pays it when it fixes below. One of them always pays,
// so a call and a put at one strike, both bought and both "naked" (the coupon
// pays the digital only, not its own rate), are a fixed leg at the payout
// rate, whatever the smile.
fn digitals(
    plain: &Leg,
    quarterly: &Schedule,
    terms: &LegTerms,
    market: &MarketContext,
) -> Result<()> {
    let payout = 0.0050;
    let side = DigitalStrike {
        strike: STRIKE,
        payoff: Some(payout),
        long: true,
    };
    let digital = |call: Option<DigitalStrike>, put: Option<DigitalStrike>| -> Result<f64> {
        let leg = plain
            .clone()
            .with_digital(Digital::new(call, put, true, Digital::DEFAULT_GAP)?);
        npv(&leg, market)
    };
    let call = digital(Some(side), None)?;
    let put = digital(None, Some(side))?;
    let fixed_payout = npv(&fixed_rate_leg(quarterly, terms, payout), market)?;
    println!(
        "digital call {call:.2}  put {put:.2}  sum {:.2}  fixed at payout {fixed_payout:.2}",
        call + put
    );
    assert!(call > 0.0 && put > 0.0);
    assert!((call + put - fixed_payout).abs() < 1e-6);
    Ok(())
}

// --- 6. More vol ---------------------------------------------------------------
// Both caplets and floorlets gain value with vol. The capped leg's holder is
// short the caplets, so it loses; the floored leg's holder is long the
// floorlets, so it gains. The plain leg does not see the vols at all, and
// parity holds on the new surface as it did on the old.
fn more_vol(plain: &Leg, (capped, floored, base, fixed): (f64, f64, f64, f64)) -> Result<()> {
    let stressed = marked(1.25)?;
    let capped_up = npv(&collared(plain, Some(STRIKE), None)?, &stressed)?;
    let floored_up = npv(&collared(plain, None, Some(STRIKE))?, &stressed)?;
    println!(
        "vols x1.25: capped {capped_up:.2} ({:+.2}), floored {floored_up:.2} ({:+.2})",
        capped_up - capped,
        floored_up - floored
    );
    assert!(capped_up < capped && floored_up > floored);
    assert_eq!(npv(plain, &stressed)?, base);
    assert!((capped_up + floored_up - base - fixed).abs() < 1e-6);
    Ok(())
}

fn main() -> Result<()> {
    let market = marked(1.0)?;
    println!("{:?}", market.contents());
    let (quarterly, terms, plain, fixed_at_strike) = legs()?;
    needs(&plain)?;
    let values = parity(&plain, &fixed_at_strike, &market)?;
    collar(&plain, values.2, &market)?;
    digitals(&plain, &quarterly, &terms, &market)?;
    more_vol(&plain, values)
}
