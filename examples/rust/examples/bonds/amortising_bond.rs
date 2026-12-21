//! A sinking-fund bond beside its bullet twin at the 2 November 2026 close, in
//! six steps — the Rust twin of `examples/python/bonds/amortising_bond.py`,
//! step for step on the same verbs.
//!
//! What it is: an amortising (sinking) fixed-rate bond repays its face in
//! instalments before maturity instead of all at once. Project-finance,
//! utility and municipal issuers use it so that no single date carries the
//! whole redemption. The holder is repaid sooner than on a bullet of the same
//! maturity, so the bond is shorter: less life, less rate risk.
//!
//! Convention: the outstanding fraction is the share of the original face
//! still alive. Each coupon is the rate on the face alive during its period,
//! and a sink is paid on a coupon date, from which the fraction is the lower
//! one. Pricing works per 100 of the original face; the market quotes per 100
//! of the face alive at settlement, and the two differ by the outstanding
//! fraction. The bond pays semi-annually on 30/360, so every period is half a
//! year.
//!
//! What it shows:
//! 1. the USD SOFR market the bonds are valued on;
//! 2. a bullet and its sinking twin, and the face alive date by date;
//! 3. the cashflows: each coupon on the face alive, the sinks adding to the face;
//! 4. both valued: the sinker has the shorter average life and the smaller DV01;
//! 5. one price per original face and per current face, after two sinks;
//! 6. the yield from the screen price, and why a premium sinker yields less.
//!
//! Limitations: the profile is a schedule, not an option: the issuer may not
//! sink more or less than stated, and no sinking-fund call or purchase in the
//! market is modelled.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The bond's terms, its sinking schedule, the yield and the
//! clean quote are made up for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example bonds-amortising_bond

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Currency;
use helixrs::Result;
use helixrs::{
    CollateralSpec, DayCountFraction, FixedRateBond, Frequency, MarketContext, PriceBasis,
    YieldQuoteConvention,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: ten million of a 4.5%
// bond of 15 August 2036, issued 15 August 2026. The sinker repays a fifth of
// the face on each of its last five coupon dates, the last being maturity.
const ISSUE: Date = date(2026, 8, 15);
const MATURITY: Date = date(2036, 8, 15);
const COUPON: f64 = 0.045;
const FACE: f64 = 10_000_000.0;
/// The fraction alive in each of the last four of the 20 coupon periods; the
/// first sixteen are whole.
const SUNK: [f64; 4] = [0.8, 0.6, 0.4, 0.2];
/// T+1.
const SETTLEMENT: Date = date(2026, 11, 3);
/// The one yield both bonds are measured at in step 4.
const YIELD: f64 = 0.046;
/// The one clean price both bonds are bought at in step 6.
const CLEAN_QUOTE: f64 = 101.25;
/// A settlement date after two sinks.
const SEASONED: Date = date(2035, 5, 15);
const FIRST_SINK: Date = date(2034, 8, 15);
const UST: YieldQuoteConvention = YieldQuoteConvention::UsStreet;

fn profile() -> Vec<f64> {
    let mut outstanding = vec![1.0; 16];
    outstanding.extend(SUNK);
    outstanding
}

// --- 1. The USD market -----------------------------------------------------------
// One discount curve, bootstrapped from the SOFR par closes. A bond's value off
// the curve is each flow times the discount factor to its payment date, so the
// factors to the first sink and to maturity bracket where the principal lands.
fn the_usd_market() -> Result<MarketContext> {
    let usd = Currency::USD;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(CollateralSpec::from(usd), &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let df_sink = market.discount_factor(usd, usd, FIRST_SINK)?;
    let df_maturity = market.discount_factor(usd, usd, MATURITY)?;
    println!("discount factor to {FIRST_SINK} {df_sink:.6}, to {MATURITY} {df_maturity:.6}");
    assert!(
        df_maturity < df_sink && df_sink < 1.0,
        "a later dollar is worth less"
    );
    Ok(market)
}

// --- 2. The bullet and its sinking twin ------------------------------------------
// The sinker is the bullet with a notional profile: one outstanding fraction
// per coupon period, starting at 1 and never rising. A sink has happened on its
// own date, so the fraction steps down on the coupon date itself, and nothing
// is alive at maturity. The bullet stays whole to the end.
fn the_twins() -> Result<(FixedRateBond, FixedRateBond)> {
    let bullet = FixedRateBond::bullet(
        Currency::USD,
        ISSUE,
        MATURITY,
        COUPON,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        FACE,
    )?;
    let sinker = bullet.clone().with_amortisation(profile())?;
    assert!(sinker.is_amortising() && !bullet.is_amortising());
    let probes: [Date; 6] = [
        SETTLEMENT,
        date(2034, 8, 14),
        FIRST_SINK,
        SEASONED,
        date(2036, 2, 15),
        MATURITY,
    ];
    let mut fractions = Vec::new();
    for at in probes {
        let fraction = sinker.outstanding_fraction(at);
        println!(
            "alive on {at}  {fraction:.2}  face {:.0}  bullet {:.0}",
            sinker.current_face(at),
            bullet.current_face(at)
        );
        assert_eq!(sinker.current_face(at), FACE * fraction);
        fractions.push(fraction);
    }
    assert_eq!(
        fractions,
        [1.0, 1.0, 0.8, 0.6, 0.2, 0.0],
        "each sink takes a fifth, on its own date"
    );
    assert_eq!(bullet.outstanding_fraction(date(2036, 2, 15)), 1.0);
    Ok((bullet, sinker))
}

// --- 3. The cashflows ------------------------------------------------------------
// One row per coupon and one per repayment. A coupon is the rate times half a
// year times the face alive in its period, so it shrinks after each sink; the
// repayments are five equal fifths and add up to the whole face. Nothing is
// created or lost: the sinker pays less interest only because it owes less.
fn the_cashflows(sinker: &FixedRateBond, market: &MarketContext) -> Result<Vec<(Date, f64)>> {
    let table = sinker.instrument().cashflow_records(market)?;
    let (kinds, paid, notionals, amounts) = (
        table["kind"].text().expect("text"),
        table["payment_date"].dates().expect("dates"),
        table["notional"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
    );
    let mut coupons = Vec::new();
    let mut sinks = Vec::new();
    for i in 0..table.len() {
        let day = paid[i].expect("a payment date");
        match kinds[i].as_str() {
            "Fixed" => coupons.push((day, notionals[i], amounts[i])),
            "Redemption" => sinks.push((day, amounts[i])),
            _ => {}
        }
    }
    for &(day, alive, amount) in &coupons[14..] {
        let repaid: f64 = sinks
            .iter()
            .filter(|&&(d, _)| d == day)
            .map(|&(_, principal)| principal)
            .sum();
        println!("{day}  alive {alive:.0}  coupon {amount:.2}  principal {repaid:.2}");
    }
    assert_eq!((coupons.len(), sinks.len()), (20, 5));
    for (&(_, alive, amount), fraction) in coupons.iter().zip(profile()) {
        assert!(
            (alive - FACE * fraction).abs() < 1e-6,
            "the coupon's notional is the face alive"
        );
        assert!(
            (amount - alive * COUPON / 2.0).abs() < 1e-6,
            "the coupon is the rate on the face alive"
        );
    }
    assert!(
        sinks
            .iter()
            .all(|&(_, amount)| (amount - FACE / 5.0).abs() < 1e-6),
        "five equal sinks"
    );
    let principal: f64 = sinks.iter().map(|&(_, amount)| amount).sum();
    assert!(
        (principal - FACE).abs() < 1e-6,
        "the principal adds up to the face"
    );
    let interest: f64 = coupons.iter().map(|&(_, _, amount)| amount).sum();
    println!(
        "interest paid over the life: sinker {interest:.2}, bullet {:.2}",
        FACE * COUPON * 10.0
    );
    assert!(interest < FACE * COUPON * 10.0);
    Ok(sinks)
}

// --- 4. Both bonds valued --------------------------------------------------------
// Off the curve each bond is its flows discounted; a bond books itself as a
// callable with no calls. The weighted-average life is the mean time to a
// dollar of principal: the bullet's is its maturity, the sinker's one year
// short of it on this schedule. At one yield, DV01 (the price change per 100 of
// original face for one basis point) follows the life down. Macaulay duration,
// which also counts the coupons and discounts them, sits below the life.
fn average_life(principal: &[(Date, f64)]) -> f64 {
    principal
        .iter()
        .map(|&(paid, amount)| f64::from((paid - SETTLEMENT).get_days()) / 365.25 * amount)
        .sum::<f64>()
        / FACE
}

fn both_valued(
    bullet: &FixedRateBond,
    sinker: &FixedRateBond,
    sinks: &[(Date, f64)],
    market: &MarketContext,
) -> Result<()> {
    let settlement = SETTLEMENT;
    assert_eq!(sinker.instrument().product_name(), "CallableBond");
    let values = [
        bullet.instrument().npv(market)?,
        sinker.instrument().npv(market)?,
    ];
    let lives = [average_life(&[(MATURITY, FACE)]), average_life(sinks)];
    println!(
        "off the SOFR curve: bullet {:.2}, sinker {:.2}",
        values[0], values[1]
    );
    let mut measures = Vec::new();
    for ((name, bond), life) in [("bullet", bullet), ("sinker", sinker)]
        .into_iter()
        .zip(lives)
    {
        let price = bond.price(YIELD, settlement, PriceBasis::Clean, UST, None);
        let macaulay = bond.macaulay_duration(YIELD, settlement, UST, None)?;
        let dv01 = bond.dv01(YIELD, settlement, UST, None)?;
        println!(
            "{name} at {:.2}%: clean {price:.4}, life {life:.3}y, Macaulay {macaulay:.4}, DV01 {dv01:.5}",
            YIELD * 100.0
        );
        assert!(
            macaulay < life,
            "coupons arrive before the principal they are paid on"
        );
        measures.push((price, macaulay, dv01));
    }
    assert!(
        (lives[0] - lives[1] - 1.0).abs() < 0.01,
        "sinks at 8, 8.5, 9, 9.5 and 10 years average 9"
    );
    assert!(
        measures[1].1 < measures[0].1 && measures[1].2 < measures[0].2,
        "the sinker is the shorter bond"
    );
    let h = 0.0001;
    let bumped = [-h, h].map(|s| sinker.price(YIELD + s, settlement, PriceBasis::Dirty, UST, None));
    assert!(
        (measures[1].2 - (bumped[0] - bumped[1]) / 2.0).abs() < 1e-7,
        "DV01 is the one-basis-point bump"
    );
    Ok(())
}

// --- 5. Per original face and per current face -----------------------------------
// By May 2035 two sinks have been paid and 60% of the face is alive. The
// pricing methods still answer per 100 of the original face, so the number is
// near 60; the screen quotes per 100 of what the buyer actually gets, near 100.
// The two differ by exactly the outstanding fraction, accrued included, and a
// bullet's two prices are one. At maturity nothing is alive to quote against.
fn two_faces(bullet: &FixedRateBond, sinker: &FixedRateBond) -> f64 {
    let seasoned = SEASONED;
    let alive = sinker.outstanding_fraction(seasoned);
    let original = sinker.price(YIELD, seasoned, PriceBasis::Clean, UST, None);
    let screen = sinker
        .per_current_face(original, seasoned)
        .expect("face alive");
    let accrued = sinker.accrued(seasoned);
    let accrued_on_screen = sinker
        .per_current_face(accrued, seasoned)
        .expect("face alive");
    println!(
        "on {seasoned}: clean {original:.6} per original face, {screen:.6} per current face, {alive:.2} alive"
    );
    println!("accrued {accrued:.6} per original face, {accrued_on_screen:.6} per current face");
    assert!(
        (original - screen * alive).abs() < 1e-12,
        "the two prices differ by the outstanding fraction"
    );
    assert!(
        (sinker.per_original_face(screen, seasoned) - original).abs() < 1e-12,
        "and convert back"
    );
    assert!(
        (accrued_on_screen - 100.0 * COUPON * 90.0 / 360.0).abs() < 1e-12,
        "three months on the face alive"
    );
    assert_eq!(
        bullet.per_current_face(original, seasoned),
        Some(original),
        "a bullet's screen price is its price"
    );
    let first_sink = FIRST_SINK;
    let at_par = sinker.price(COUPON, first_sink, PriceBasis::Dirty, UST, None);
    let quoted = sinker
        .per_current_face(at_par, first_sink)
        .expect("face alive");
    assert!(
        (quoted - 100.0).abs() < 1e-9,
        "at its coupon the remaining face is par"
    );
    assert_eq!(sinker.per_original_face(100.0, MATURITY), 0.0);
    assert!(sinker.per_current_face(100.0, MATURITY).is_none());
    screen
}

// --- 6. The yield from the screen price ------------------------------------------
// A quote per current face goes back to the original-face basis before the
// yield is solved, and the yield that priced it comes back. Then both bonds at
// one clean price above par today: the premium is written off against par, and
// the sinker returns par sooner, so the same premium costs it more yield.
fn the_yield(bullet: &FixedRateBond, sinker: &FixedRateBond, screen: f64) -> Result<()> {
    let (seasoned, settlement) = (SEASONED, SETTLEMENT);
    let solved = sinker.yield_(
        sinker.per_original_face(screen, seasoned),
        seasoned,
        PriceBasis::Clean,
        UST,
        None,
    )?;
    println!(
        "yield of {screen:.6} per current face on {seasoned}: {:.5}%",
        solved * 100.0
    );
    assert!(
        (solved - YIELD).abs() < 1e-10,
        "the yield round-trips through the screen price"
    );
    let mut bought = Vec::new();
    for bond in [bullet, sinker] {
        let y = bond.yield_(CLEAN_QUOTE, settlement, PriceBasis::Clean, UST, None)?;
        assert!(
            (bond.price(y, settlement, PriceBasis::Clean, UST, None) - CLEAN_QUOTE).abs() < 1e-9,
            "the quote inverts"
        );
        bought.push(y);
    }
    println!(
        "at {CLEAN_QUOTE:.2} clean today: bullet {:.5}%, sinker {:.5}%",
        bought[0] * 100.0,
        bought[1] * 100.0
    );
    assert!(
        bought[1] < bought[0] && bought[0] < COUPON,
        "a premium sinker yields less than its bullet"
    );
    Ok(())
}

fn main() -> Result<()> {
    let market = the_usd_market()?;
    let (bullet, sinker) = the_twins()?;
    let sinks = the_cashflows(&sinker, &market)?;
    both_valued(&bullet, &sinker, &sinks, &market)?;
    let screen = two_faces(&bullet, &sinker);
    the_yield(&bullet, &sinker, screen)
}
