//! A bank's EURIBOR-linked note at the 2 November 2026 close: coupons, face,
//! issuer — the Rust twin of `examples/python/bonds/structured_note.py`, step
//! for step on the same verbs.
//!
//! What it is: a structured note is a bond whose coupons are any leg the issuer
//! cares to write: here three years of three-month EURIBOR plus a margin, paid
//! quarterly, with the face redeemed on the last coupon date. An investor buys
//! it from the issuing bank's medium-term-note programme; the bank hedges the
//! coupons with swaps and keeps the funding. The investor carries the bank's
//! credit, so the note is priced off the risk-free curves and then marked down
//! for the issuer: by a spread on its discounting, or by the issuer's survival
//! probabilities.
//!
//! Convention: EURIBOR 3M fixes two TARGET business days before each quarterly
//! period starts, accrues ACT/360, and pays on the period end rolled modified
//! following. The note's coupons project on the EURIBOR 3M curve and discount
//! on €STR; it is quoted dirty per 100 of face. An issuer spread lowers the
//! discounting only, never the projected coupons. A credit-tagged note is
//! weighted by the issuer's survival and recovers a fraction of the face on
//! default.
//!
//! What it shows:
//!   1. the coupon leg: EURIBOR 3M plus a margin, received quarterly;
//!   2. the note is its coupons plus its discounted face;
//!   3. the issuer spread implied by a quote, pinned, gives the quote back;
//!   4. tagged to the issuer's credit: no hazard is the plain note, more is less.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the
//! shared market in `src/lib.rs`. The note, its quote and the issuer's hazard
//! rates are made-up data for illustration, not a market record: a fictional
//! bank.
//!
//! Run:  cargo run -p helixio-examples --example bonds-structured_note

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::{
    AnyIndex, AnyInstrument, Calendar, CollateralSpec, CreditCurveId, Currency, Curve, Direction,
    FlatHazard, FlatSpread, LagAdjustment, Leg, LegTerms, MarketContext, PaymentRule, RiskFactors,
    Schedule, StructuredNote, Survival, YieldCurve, calendar, ibor_leg_on_index, index,
    note_dirty_price, note_z_spread,
};

// Made-up data for illustration, not a market record: a three-year note of a
// fictional bank, "Corvina Bank", paying EURIBOR 3M + 60bp quarterly on eight
// million of face from 6 November 2026, quoted 98.40 dirty; the bank's senior
// unsecured credit at flat hazard rates of 1% and 3% a year, 40% recovery.
const START: Date = date(2026, 11, 6);
const END: Date = date(2029, 11, 6);
const FACE: f64 = 8_000_000.0;
const MARGIN: f64 = 0.0060;
const QUOTE: f64 = 98.40;
const ISSUER: &str = "CORVINA/SeniorUnSec/MM14/EUR";
const KEY: &str = "CORVINA-NOTE-2029";
const RECOVERY: f64 = 0.40;

/// A flat spread from the close, as a curve a market can pin.
fn flat(spread: f64) -> Result<Curve> {
    Ok(Curve::FlatSpread(FlatSpread::new(MARKET_DATE, spread)?))
}

// --- 1. The coupon leg ----------------------------------------------------------
// The coupons are an ordinary floating leg: a quarterly schedule on the TARGET
// calendar, each period paying EURIBOR 3M fixed two business days before it
// starts, plus the margin, on ACT/360. The first period starts after today, so
// every coupon is still projected off the EURIBOR curve and no fixing is
// needed. The note receives this leg: from the investor's side.
fn coupon_leg(market: &MarketContext) -> Result<(Leg, Vec<Date>, f64)> {
    let target: Arc<dyn Calendar> = calendar("EUTA")?;
    let quarterly = Schedule::builder(START, END, helixrs::Frequency::Quarterly, target.as_ref())
        .with_business_day_convention("ModFollowing".parse()?)
        .with_roll_convention("None".parse()?)
        .with_stub("ShortInitial".parse()?)
        .build()?;
    let paying = quarterly.payment_dates(&LagAdjustment::business_days(
        0,
        "Following".parse()?,
        target,
    ));
    let terms = LegTerms {
        notional: FACE,
        day_count: "ACT/360".parse()?,
        currency: Currency::EUR,
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    let Some(AnyIndex::Ibor(euribor)) = index("EUR-EURIBOR-3M") else {
        panic!("a registered term index");
    };
    let leg: Leg = ibor_leg_on_index(&quarterly, &terms, &euribor, 1.0, MARGIN);
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let collateral = CollateralSpec::from(Currency::EUR);
    let resolved =
        view.resolve(&RiskFactors::discounted_by(&collateral).projecting("EUR-EURIBOR-3M"))?;
    let coupons: f64 = leg.npv::<f64, _>(&resolved.disc, &resolved, &resolved.fixings)?;
    let last = paying.last().copied().expect("a coupon");
    println!("coupons             {}, last paid {last}", paying.len());
    println!("coupons, today      {coupons:.2}");
    assert_eq!(paying.len(), 12, "three years of quarters");
    assert!(coupons > 0.0, "a received leg of positive rates");
    Ok((leg, paying, coupons))
}

// --- 2. The note is its coupons plus its discounted face -------------------------
// Wrapping the leg as a note adds one flow: the face, redeemed on the last
// payment date, discounted on €STR like everything else. Nothing else is
// added, so the note's value splits exactly into the two. Desks quote it per
// 100 of face.
fn the_note(
    market: &MarketContext,
    leg: &Leg,
    paying: &[Date],
    coupons: f64,
) -> Result<(StructuredNote, f64)> {
    let structured_note = StructuredNote::new(leg, FACE, Currency::EUR.into())?;
    let note = AnyInstrument::from(structured_note.clone());
    let value = note.npv(market)?;
    let (estr, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    let face_today = FACE
        * estr
            .view::<f64>()
            .discount(*paying.last().expect("a coupon"))?;
    let dirty = note_dirty_price(&note, market)?;
    println!("face, discounted    {face_today:.2}");
    println!("note                {value:.2}");
    println!("per 100             {dirty:.6}");
    assert!((value - (coupons + face_today)).abs() < 1e-6);
    assert!((dirty - value / FACE * 100.0).abs() < 1e-12);
    // EURIBOR plus a margin projects above the €STR discounting, so a risk-free
    // floater with a positive margin is worth more than par.
    assert!(dirty > 100.0);
    Ok((structured_note, value))
}

// --- 3. The issuer spread implied by a quote -----------------------------------
// The note trades at 98.40, below its risk-free value: the market charges for
// the bank's credit and the note's illiquidity. The z-spread is the flat
// spread on the note's discounting that reprices that quote; the coupons still
// project spread-free, since EURIBOR does not care who pays it. Pinned under
// the note's own key, the spread gives the quote back, and a wider one gives a
// lower price.
fn issuer_spread(market: &MarketContext, note: &StructuredNote) -> Result<()> {
    let plain = AnyInstrument::from(note.clone());
    let z = note_z_spread(&plain, market, QUOTE)?;
    let pinned = market.clone().with_security_spread(KEY, flat(z)?);
    let marked = AnyInstrument::from(note.clone().spread_by(KEY));
    let repriced = note_dirty_price(&marked, &pinned)?;
    let wider = note_dirty_price(
        &marked,
        &market.clone().with_security_spread(KEY, flat(z + 0.0001)?),
    )?;
    println!("quoted per 100      {QUOTE:.2}");
    println!("z-spread            {:.4} bp", z * 10_000.0);
    println!("repriced per 100    {repriced:.6}");
    println!("at +1bp per 100     {wider:.6}");
    assert!(
        z > 0.0,
        "a quote below the risk-free value implies a positive spread"
    );
    assert!((repriced - QUOTE).abs() < 1e-8);
    assert!(wider < repriced, "price falls as the spread rises");
    Ok(())
}

// --- 4. Tagged to the issuer's credit ---------------------------------------------
// Instead of a spread, the note can carry the bank's credit curve: each
// coupon is weighted by the probability the bank survives to pay it, and a
// default inside a period recovers 40% of the face at the period's midpoint.
// With zero hazard nothing can default, so the tagged note is the plain note;
// each step up in the hazard rate takes value away.
fn issuer_credit(market: &MarketContext, note: &StructuredNote, value: f64) -> Result<()> {
    let issuer: CreditCurveId = ISSUER.parse()?;
    let credit_market = |hazard: f64| -> Result<MarketContext> {
        let curve = Survival::FlatHazard(FlatHazard::new(
            MARKET_DATE,
            hazard,
            "ACT/365.FIXED".parse()?,
        )?);
        Ok(market
            .clone()
            .with_credit_curve(issuer.clone(), curve, Some(RECOVERY)))
    };
    let tagged = AnyInstrument::from(note.clone().issued_by(issuer.clone()));
    let riskless = tagged.npv(&credit_market(0.0)?)?;
    let low = tagged.npv(&credit_market(0.01)?)?;
    let high = tagged.npv(&credit_market(0.03)?)?;
    println!("no default risk     {riskless:.2}");
    println!("hazard 1%           {low:.2}");
    println!("hazard 3%           {high:.2}");
    assert!(
        (riskless - value).abs() < 1e-6,
        "no hazard is the plain note"
    );
    assert!(riskless > low && low > high, "more hazard, less value");
    // Recovery puts a floor under the loss: even at 3% a year the note keeps
    // more than the recovered fraction of its risk-free value.
    assert!(high > RECOVERY * riskless);
    Ok(())
}

fn main() -> Result<()> {
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let (leg, paying, coupons) = coupon_leg(&market)?;
    let (note, value) = the_note(&market, &leg, &paying, coupons)?;
    issuer_spread(&market, &note)?;
    issuer_credit(&market, &note, value)
}
