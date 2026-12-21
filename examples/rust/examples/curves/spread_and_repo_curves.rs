//! Spread curves: what an issuer's discounting adds over its currency's curve,
//! and what a repo trade's financing adds over the overnight curve, in six
//! steps — the Rust twin of `examples/python/curves/spread_and_repo_curves.py`,
//! step for step on the same verbs.
//!
//! What it is: two curves that never stand alone. A security spread curve marks
//! how much more an issuer's bonds discount than the curve their currency is
//! priced on. A repo spread curve marks general collateral (GC) financing as a
//! spread to SOFR, and a bond trading special as a further spread to GC.
//!
//! Convention: a security spread is continuously compounded on ACT/365F: its
//! factor to a date is exp(-s t), multiplying the base curve's factor. Repo is
//! a money-market rate: simple, on ACT/360, so a repo spread adds in
//! simple-rate space, 1/P = 1/P_base + s * tau. Both are dated marks, linear in
//! time between their pillars and flat outside them.
//!
//! What it shows:
//!  1. a flat spread is one number and no risk parameter;
//!  2. a dated spread interpolates linearly in time and holds flat outside;
//!  3. filed under a security, the spread multiplies the base curve's factor;
//!  4. GC and a special are marked as spreads, each over its own base;
//!  5. the market records which base each repo curve sits over;
//!  6. along the chain the spreads add to the base in 1/P, and a special finances cheaper.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs` for the base curve. The issuer spreads and repo marks are made
//! up here.
//!
//! Python's `curves.SpreadCurve` is Rust's `PiecewiseSpread` (its `spread` read
//! is `spread_at`), `SpreadCurve.flat` is `FlatSpread`, and
//! `curves.RepoSpreadCurve` is `RepoSpread`.
//!
//! Run:  cargo run -p helixio-examples --example curves-spread_and_repo_curves

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    CollateralSpec, Currency, Curve, DayCountFraction, FlatSpread, MarketContext, PiecewiseSpread,
    RepoSpread, YieldCurve,
};
use jiff::civil::{Date, date};

const ONE: Date = date(2027, 11, 2);
const THREE: Date = date(2029, 11, 2);
const FIVE: Date = date(2031, 11, 3);
const SIX_MONTHS: Date = date(2027, 5, 3);

// Made-up data for illustration, not a market record: a fictional issuer's
// spread (85bp at one year, 140bp at five), its flat 120bp read, and the repo
// marks: GC 4bp under SOFR at one week and 8bp under at one year, and one
// Treasury issue special, 45bp under GC.
const ISSUER: &str = "NORTHWIND-2031";
const ISSUER_SPREADS: [(Date, f64); 2] = [(ONE, 0.0085), (FIVE, 0.0140)];
const FLAT_SPREAD: f64 = 0.0120;
const GC_MARKS: [(Date, f64); 2] = [(date(2026, 11, 9), -0.0004), (ONE, -0.0008)];
const SPECIAL_MARKS: [(Date, f64); 1] = [(ONE, -0.0045)];

/// Calendar days from the close to `d`.
fn days(d: Date) -> f64 {
    f64::from((d - MARKET_DATE).get_days())
}

/// ACT/365F from the close, the clock a security spread compounds on.
fn years(d: Date) -> f64 {
    days(d) / 365.0
}

/// ACT/360 from the close, the money-market clock repo accrues on.
fn accrual(d: Date) -> f64 {
    days(d) / 360.0
}

/// Dated marks as `(date, value)`.
fn marks(rows: &[(Date, f64)]) -> Vec<(Date, f64)> {
    rows.iter().map(|(d, v)| (*d, *v)).collect()
}

// --- 1. A flat spread --------------------------------------------------------
// One spread for every date: the issuer's bonds discount 120bp over the base
// whatever their maturity. It has no pillars, so it carries no risk of its own:
// a book on it shows no spread risk until the spread is dated.
fn flat_spread() -> Result<()> {
    let flat = Curve::FlatSpread(FlatSpread::new(MARKET_DATE, FLAT_SPREAD)?);
    let view = flat.view::<f64>();
    let five = FIVE;
    println!(
        "flat 120bp: factor 5Y {:.10}  exp(-s t) {:.10}",
        view.discount(five)?,
        (-FLAT_SPREAD * years(five)).exp()
    );
    assert!((view.discount(five)? - (-FLAT_SPREAD * years(five)).exp()).abs() < 1e-15);
    assert_eq!(view.discount(MARKET_DATE)?, 1.0);
    Ok(())
}

// --- 2. A dated spread ---------------------------------------------------------
// A credit desk marks an issuer's spread by tenor, usually rising with
// maturity: more time, more chance of trouble. Between pillars the spread is a
// straight line in time; before the first and after the last it is flat, so a
// 20-year bond of a five-year-marked issuer discounts at the five-year spread.
fn dated_spread() -> Result<PiecewiseSpread> {
    let dated = PiecewiseSpread::new(MARKET_DATE, &marks(&ISSUER_SPREADS))?;
    let (one, three, five) = (ONE, THREE, FIVE);
    let weight = (years(three) - years(one)) / (years(five) - years(one));
    let by_line = ISSUER_SPREADS[0].1 + weight * (ISSUER_SPREADS[1].1 - ISSUER_SPREADS[0].1);
    let factor = dated.view::<f64>().discount(three)?;
    println!(
        "dated: spread 3Y {:.8}  by the line {by_line:.8}  factor 3Y {factor:.10}",
        dated.spread_at(three)?
    );
    assert!((dated.spread_at(three)? - by_line).abs() < 1e-15);
    assert_eq!(
        dated.spread_at(date(2046, 11, 2))?,
        ISSUER_SPREADS[1].1,
        "flat after the last pillar"
    );
    assert_eq!(
        dated.spread_at(date(2027, 1, 4))?,
        ISSUER_SPREADS[0].1,
        "flat before the first"
    );
    assert!((factor - (-dated.spread_at(three)? * years(three)).exp()).abs() < 1e-15);
    Ok(dated)
}

// --- 3. Over a base ------------------------------------------------------------
// Filed under the security's key, the spread does not replace the USD curve; a
// bond naming the security discounts on the USD curve's factor times the
// spread's. So a positive spread always discounts more: the issuer's dollar
// later is worth less than a collateralised dollar later.
fn over_a_base(dated: &PiecewiseSpread) -> Result<MarketContext> {
    let usd = CollateralSpec::from(Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_security_spread(ISSUER, Curve::PiecewiseSpread(dated.clone()));
    for (role, key) in market.contents() {
        println!("  {role:<16} {key}");
    }
    let three = THREE;
    let (base, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let base_3y = base.view::<f64>().discount(three)?;
    let risky_3y = base_3y * dated.view::<f64>().discount(three)?;
    println!("3Y factor: SOFR {base_3y:.10}  {ISSUER} {risky_3y:.10}");
    assert!(risky_3y < base_3y);
    assert!(
        market
            .contents()
            .iter()
            .any(|(_, key)| key.contains(ISSUER)),
        "the spread is filed under the security"
    );
    Ok(market)
}

// --- 4. Repo marks --------------------------------------------------------------
// A repo desk lends cash against bonds. General collateral, any Treasury, trades
// a few basis points under SOFR. A bond in demand (to deliver into a short, or
// cheapest to deliver into a future) trades special: lenders of that bond accept
// a lower rate on the cash, so its repo sits well under GC.
fn repo_marks() -> Result<(RepoSpread, RepoSpread)> {
    let today = MARKET_DATE;
    let gc = RepoSpread::new(today, &marks(&GC_MARKS), DayCountFraction::Act360)?;
    let special = RepoSpread::new(today, &marks(&SPECIAL_MARKS), DayCountFraction::Act360)?;
    let six = SIX_MONTHS;
    println!(
        "repo day count {}; GC at 6M {:+.6}; special {:+.6}",
        gc.day_count().code(),
        gc.spread(six)?,
        special.spread(six)?
    );
    assert_eq!(gc.spread(date(2026, 11, 3))?, GC_MARKS[0].1);
    assert_eq!(gc.spread(date(2028, 11, 2))?, GC_MARKS[1].1);
    assert!(
        GC_MARKS[1].1 < gc.spread(six)? && gc.spread(six)? < GC_MARKS[0].1,
        "between two marks, between their values"
    );
    Ok((gc, special))
}

// --- 5. The chain of bases ------------------------------------------------------
// GC is marked over the SOFR discount curve, and the special over GC: when GC
// moves, the special moves with it, which is how the desk marks it. The market
// records each curve's base so a pricer resolves the whole chain.
fn chain(market: MarketContext, gc: &RepoSpread, special: &RepoSpread) -> Result<MarketContext> {
    let market = market
        .with_repo_spread(
            "USGC",
            Curve::RepoSpread(gc.clone()),
            "discount(USD)".parse()?,
        )
        .with_repo_spread(
            "UST-2036",
            Curve::RepoSpread(special.clone()),
            "repo(USGC)".parse()?,
        );
    let over = |key: &str| market.repo_base(key).map_or_default(ToString::to_string);
    println!(
        "repo(USGC) over {}; repo(UST-2036) over {}",
        over("USGC"),
        over("UST-2036")
    );
    assert_eq!(over("USGC"), "discount(USD)");
    assert_eq!(over("UST-2036"), "repo(USGC)");
    Ok(market)
}

// --- 6. Compose the chain -------------------------------------------------------
// Each key stores only its own spread: its factor alone is 1/(1 + s tau). The
// factor a trade financed on the special reads, `repo_discount`, resolves the
// chain: the spreads add to the base in 1/P, as simple rates do. A negative
// spread lowers 1/P, so a special's factor sits above the base's: cash lent
// against a special bond costs less, which is what "special" means.
fn compose(market: &MarketContext, gc: &RepoSpread, special: &RepoSpread) -> Result<()> {
    let six = SIX_MONTHS;
    let read = |id: &str| -> Result<f64> {
        let (curve, _) = market.curve(&id.parse()?).expect("held");
        Ok(curve.view::<f64>().discount(six)?)
    };
    let (base_6m, stored) = (read("discount(USD)")?, read("repo(USGC)")?);
    let special_6m = market.repo_discount("UST-2036", six)?;
    let gc_6m = market.repo_discount("USGC", six)?;
    let composed = 1.0 / (1.0 / base_6m + (gc.spread(six)? + special.spread(six)?) * accrual(six));
    println!(
        "6M factor: SOFR {base_6m:.10}  GC {gc_6m:.10}  special {special_6m:.10}  by hand {composed:.10}"
    );
    assert!((1.0 / stored - (1.0 + gc.spread(six)? * accrual(six))).abs() < 1e-15);
    assert!((special_6m - composed).abs() < 1e-15);
    assert!(
        base_6m < gc_6m && gc_6m < special_6m,
        "each step down the chain finances more cheaply"
    );
    Ok(())
}

fn main() -> Result<()> {
    flat_spread()?;
    let dated = dated_spread()?;
    let market = over_a_base(&dated)?;
    let (gc, special) = repo_marks()?;
    let market = chain(market, &gc, &special)?;
    compose(&market, &gc, &special)
}
