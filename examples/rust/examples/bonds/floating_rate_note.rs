//! A EURIBOR floating-rate note at the 2 November 2026 close, in four steps —
//! the Rust twin of `examples/python/bonds/floating_rate_note.py`, step for
//! step on the same verbs.
//!
//! What it is: a bank's senior floating-rate note. It pays three-month EURIBOR
//! plus a fixed quoted margin every quarter and redeems at par. Because the
//! coupon resets every quarter, its interest-rate risk is small and short;
//! what an FRN investor really holds is the issuer's spread, for five years.
//! FRN desks therefore trade it on a margin, not on a yield.
//!
//! Convention: each coupon fixes two TARGET business days before its period
//! starts, at the EURIBOR 3M fixing plus the margin, and accrues ACT/360 on
//! the modified-following quarterly schedule. The coupon running today is
//! already known; later ones are projected off the EURIBOR 3M curve and
//! discounted on the €STR curve (the two-curve world since 2008). Prices are
//! quoted clean per 100, with accrued on top.
//!
//! What it shows:
//!   1. the running coupon is fixed: it needs exactly one published fixing;
//!   2. later coupons project forward plus margin, and the rows sum to the value;
//!   3. the discount margin reprices the quote, and the simple margin is closed form;
//!   4. spread duration against a one-basis-point bump of a security spread.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the
//! shared market in `src/lib.rs`. The note and its first EURIBOR fixing are
//! made-up data for illustration, not a market record: a fictional five-year
//! senior FRN issued on 15 September 2026.
//!
//! Run:  cargo run -p helixio-examples --example bonds-floating_rate_note

use helixio_examples::{EUR_CLOSE, MARKET_DATE, Prints, fixings, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyIndex, AnyInstrument, CollateralSpec, Currency, Curve, DayCountFraction, FlatSpread,
    FloatingRateNote, IborIndex, MarketContext, Records, YieldCurve, frn_discount_margin,
    frn_simple_margin, frn_spread_duration, index,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: a five-year FRN paying
// EURIBOR 3M + 65bp, and the EURIBOR 3M fixing of Friday 11 September 2026
// its first coupon fixed on. The note is quoted at 99.65 clean.
const INDEX: &str = "EUR-EURIBOR-3M";
const ISSUE: Date = date(2026, 9, 15);
const MATURITY: Date = date(2031, 9, 15);
const MARGIN: f64 = 0.0065;
const FIXING: Prints = &[("EUR-EURIBOR-3M", date(2026, 9, 11), 0.0208)];
const QUOTED_CLEAN: f64 = 99.65;

/// EURIBOR 3M from the index registry: Python's `hlx.Index(INDEX)`, which
/// Rust resolves to its term-index arm, an `IborIndex`.
fn euribor() -> IborIndex {
    match index(INDEX) {
        Some(AnyIndex::Ibor(index)) => index,
        _ => panic!("EURIBOR 3M is a registered term index"),
    }
}

/// The note per 100 of face, optionally discounted with a security spread on top.
fn note(security_spread: Option<&str>) -> AnyInstrument {
    let mut note = FloatingRateNote::new(&euribor(), ISSUE, MATURITY, MARGIN, 100.0)
        .expect("a well-formed note");
    if let Some(key) = security_spread {
        note = note.spread_by(key);
    }
    AnyInstrument::from(note)
}

fn marked(prints: Prints) -> Result<MarketContext> {
    let eur = CollateralSpec::from(Currency::EUR);
    Ok(MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[prints])?)
        .with_recipe_quotes(&eur, &quote_sheet(&[EUR_CLOSE])?)?)
}

fn numbers<'a>(table: &'a Records, name: &str) -> &'a [f64] {
    table[name].numbers().expect("a number column")
}

fn dates<'a>(table: &'a Records, name: &str) -> &'a [Option<Date>] {
    table[name].dates().expect("a date column")
}

// --- 1. The running coupon is fixed -------------------------------------------
// The coupon from 15 September to 15 December fixed on 11 September, two TARGET
// days before it started: whatever the curve now says about EURIBOR, that
// period pays the published fixing plus the margin. A valuation therefore needs
// exactly that one print, and refuses without it rather than projecting a rate
// that is already known.
fn running_coupon(frn: &AnyInstrument) -> Result<(MarketContext, Records, f64)> {
    let (index, day, fixing) = FIXING[0];
    let needed = frn.fixings_needed(MARKET_DATE);
    println!("fixings the note needs: {needed:?}");
    assert_eq!(needed, [(index.to_owned(), day)]);
    let refused = frn
        .npv(&marked(&[])?)
        .expect_err("a fixed coupon must refuse to value without its fixing");
    println!("without it: {refused}");
    let market = marked(FIXING)?;
    let table = frn.cashflow_records(&market)?;
    println!("{table}");
    let running = numbers(&table, "rate")[0];
    let start = dates(&table, "accrual_start")[0].expect("a coupon accrues");
    let end = dates(&table, "accrual_end")[0].expect("a coupon accrues");
    let accrued = running * DayCountFraction::Act360.year_fraction(start, MARKET_DATE) * 100.0;
    println!(
        "running coupon  {:.4}% on {start} to {end}",
        running * 100.0
    );
    println!("accrued per 100 {accrued:.6}");
    assert_eq!(dates(&table, "fixing_date")[0], Some(day));
    assert_eq!(running, fixing + MARGIN, "the fixing plus the margin");
    assert!(
        (numbers(&table, "amount")[0] - running * numbers(&table, "year_fraction")[0] * 100.0)
            .abs()
            < 1e-12
    );
    Ok((market, table, accrued))
}

// --- 2. Projected coupons and the value ---------------------------------------
// Every later coupon projects EURIBOR 3M over its own window off the EURIBOR
// curve and adds the margin; the face comes back at maturity. Each row is
// discounted on €STR, and the rows' present values add up to the note's value:
// the table is the valuation. The EURIBOR curve sits above €STR (the
// term-unsecured basis), so on top of the margin the coupons out-earn the
// discounting and the note is worth more than par plus accrued.
fn projected_coupons(
    frn: &AnyInstrument,
    market: &MarketContext,
    table: &Records,
    accrued: f64,
) -> Result<f64> {
    let value = frn.npv(market)?;
    let (projection, _) = market
        .curve(&format!("projection({INDEX})").parse()?)
        .expect("the EURIBOR 3M curve");
    let projection = projection.view::<f64>();
    let euribor = euribor();
    let (kinds, rates, starts) = (
        table["kind"].text().expect("a text column"),
        numbers(table, "rate"),
        dates(table, "accrual_start"),
    );
    for k in 1..kinds.len() {
        if kinds[k] == "Ibor" {
            let forward = euribor.forecast(&projection, starts[k].expect("a coupon accrues"))?;
            assert!(
                (rates[k] - (forward + MARGIN)).abs() < 1e-15,
                "forward plus margin"
            );
        }
    }
    let coupons = kinds.iter().filter(|k| *k == "Ibor").count();
    println!("coupons {coupons}, then the face; value per 100 {value:.6}");
    assert!(
        (numbers(table, "pv").iter().sum::<f64>() - value).abs() < 1e-10,
        "the rows are the valuation"
    );
    assert!(value > 100.0 + accrued);
    Ok(value)
}

// --- 3. Discount margin and simple margin -------------------------------------
// The street quotes the note at 99.65 clean, below the risk-free value: the
// market wants more spread than the curves give. The discount margin is the
// flat continuously compounded spread over €STR that discounts the projected
// flows back to the dirty quote. The simple margin is the quick closed form a
// salesperson quotes: the coupon margin plus the pull to par spread evenly over
// the remaining ACT/360 years, no curve involved. A lower price means a wider
// margin, and the risk-free value itself has no margin over the curve.
fn margins(
    frn: &AnyInstrument,
    market: &MarketContext,
    table: &Records,
    accrued: f64,
    value: f64,
) -> Result<()> {
    let dm = frn_discount_margin(frn, market, QUOTED_CLEAN)?;
    let sm = frn_simple_margin(frn, QUOTED_CLEAN, MARKET_DATE)?;
    println!("quoted clean     {QUOTED_CLEAN:.2}");
    println!("discount margin  {:.4} bp", dm * 10_000.0);
    println!("simple margin    {:.4} bp", sm * 10_000.0);
    let (discount, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the EUR discount curve");
    let discount = discount.view::<f64>();
    let mut repriced = 0.0;
    for (amount, paid) in numbers(table, "amount")
        .iter()
        .zip(dates(table, "payment_date"))
    {
        let paid = paid.expect("every flow pays");
        let t = f64::from((paid - MARKET_DATE).get_days()) / 365.0;
        repriced += amount * discount.discount(paid)? * (-dm * t).exp();
    }
    assert!(
        (repriced - (QUOTED_CLEAN + accrued)).abs() < 1e-7,
        "the margin reprices the dirty quote"
    );
    assert!(dm > 0.0);
    assert!(
        frn_discount_margin(frn, market, value - accrued)?.abs() < 1e-9,
        "fair price, no margin"
    );
    assert!(
        frn_discount_margin(frn, market, QUOTED_CLEAN - 0.5)? > dm,
        "lower price, wider margin"
    );
    let years = DayCountFraction::Act360.year_fraction(MARKET_DATE, MATURITY);
    assert!((sm - ((100.0 - QUOTED_CLEAN) / years / 100.0 + MARGIN)).abs() < 1e-15);
    Ok(())
}

// --- 4. Spread duration --------------------------------------------------------
// A floater's rate risk ends at the next reset, but its spread risk runs to
// maturity: a widening of the issuer's spread is never reset away. Spread
// duration is the percentage price change per unit of spread on the
// discounting. Booked with a real security spread, a one-basis-point bump
// either side gives it back by central difference: about four and a half
// years, close to the note's remaining life.
fn spread_risk(frn: &AnyInstrument, market: &MarketContext, value: f64) -> Result<()> {
    let sd = frn_spread_duration(frn, market)?;
    let spread_note = note(Some("FRN-SPREAD"));
    let h = 0.0001;
    let at = |bump: f64| -> Result<f64> {
        let spread = Curve::FlatSpread(FlatSpread::new(MARKET_DATE, bump)?);
        Ok(spread_note.npv(&market.clone().with_security_spread("FRN-SPREAD", spread))?)
    };
    let (up, centre, down) = (at(h)?, at(0.0)?, at(-h)?);
    let bumped = (down - up) / (2.0 * h) / centre;
    println!("spread duration  {sd:.6}  by bump {bumped:.6}");
    assert!(
        (centre - value).abs() < 1e-12,
        "a zero spread is the plain note"
    );
    assert!((sd - bumped).abs() < 1e-6);
    let years = DayCountFraction::Act360.year_fraction(MARKET_DATE, MATURITY);
    assert!(0.0 < sd && sd < years);
    Ok(())
}

fn main() -> Result<()> {
    let frn = note(None);
    let (market, table, accrued) = running_coupon(&frn)?;
    let value = projected_coupons(&frn, &market, &table, accrued)?;
    margins(&frn, &market, &table, accrued, value)?;
    spread_risk(&frn, &market, value)
}
