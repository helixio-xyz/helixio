//! A bond forward: a bond bought today for delivery later, financed by repo,
//! in seven steps — the Rust twin of `examples/python/financing/bond_forward.py`,
//! step for step on the same verbs.
//!
//! What it is: a bond forward fixes today the price at which a bond changes
//! hands on a later date. Holding the bond to delivery earns its coupons and
//! costs its financing, so the fair forward price is the spot price carried
//! forward on the repo rate, less the coupons paid on the way: the "carry".
//!
//! Convention: prices per 100 of face, clean without accrued interest, dirty
//! (invoice) with it. The forward is carried on the repo curve the bond
//! finances on (GC, a spread under SOFR), simple interest on Act/360; a coupon
//! paid before delivery is taken out, financed to delivery at repo. The
//! contract pays notional x (forward - strike) / 100 at delivery, discounted
//! on SOFR OIS; the strike is clean unless the contract says dirty.
//!
//! What it shows: 1. the rates curve; 2. the GC repo curve; 3. spot and
//! forward, positive carry; 4. the forward by hand; 5. struck at the forward
//! and a point above; 6. buyer and seller, a dirty strike, the payoff row; 7.
//! dearer financing raises the forward.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The GC repo spread and the bond and forward terms are made-up
//! data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example financing-bond_forward

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BondForward, CouponDiscounting, Currency, Curve, DayCountFraction,
    FixedRateBond, Frequency, MarketContext, PriceBasis, RepoSpread, forward_price,
    forward_price_with_coupon_discounting,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. GC repo 12bp under SOFR
// out to a year; a 4.5% semiannual note maturing May 2035; a forward for
// delivery on 1 June 2027 on 10 million of face.
const GC_SPREAD: [(Date, f64); 1] = [(date(2027, 11, 2), -0.0012)];
const DELIVERY: Date = date(2027, 6, 1);
const NOTIONAL: f64 = 10_000_000.0;
const COUPONS_BEFORE_DELIVERY: [Date; 2] = [date(2026, 11, 15), date(2027, 5, 15)];

/// The rates with GC repo `shift` above the made-up spread under SOFR.
fn financed(rates: &MarketContext, shift: f64) -> Result<MarketContext> {
    let pillars: Vec<(Date, f64)> = GC_SPREAD.iter().map(|&(d, s)| (d, s + shift)).collect();
    let spread = RepoSpread::new(MARKET_DATE, &pillars, DayCountFraction::Act360)?;
    Ok(rates
        .clone()
        .with_repo_spread("USGC", Curve::RepoSpread(spread), "discount(USD)".parse()?))
}

/// A forward on the note for delivery on 1 June, financed on GC.
fn forward_on(bond: &FixedRateBond, strike: f64) -> Result<BondForward> {
    let delivery = DELIVERY;
    Ok(BondForward::new(
        bond.clone(),
        NOTIONAL,
        strike,
        delivery,
        delivery,
        "USGC",
    )?)
}

fn npv(forward: BondForward, market: &MarketContext) -> Result<f64> {
    Ok(AnyInstrument::from(forward).npv(market)?)
}

// --- 1. Mark the rates curve ---------------------------------------------------
// The bond's flows and the forward's payoff discount on USD SOFR OIS.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The repo curve -------------------------------------------------------------
// The cost of holding the bond is what it costs to finance it: GC repo, marked
// as a simple spread under SOFR.
fn repo_curve(rates: &MarketContext) -> Result<MarketContext> {
    let market = financed(rates, 0.0)?;
    println!(
        "GC repo discount to delivery {:.8}",
        market.repo_discount("USGC", DELIVERY)?
    );
    Ok(market)
}

// --- 3. Spot and forward ---------------------------------------------------------------
// Today's price is the forward to today. To 1 June the bond earns 4.5% a year
// and costs about 3.7% to finance: positive carry, so the forward clean price
// sits below the spot clean price. Dirty prices also lose the two coupons the
// holder collects on the way.
fn spot_and_forward(bond: &FixedRateBond, market: &MarketContext) -> Result<(f64, f64, f64)> {
    let (close, delivery, gc) = (MARKET_DATE, DELIVERY, Some("USGC"));
    let spot_clean = forward_price(bond, market, close, PriceBasis::Clean, gc)?;
    let spot_dirty = forward_price(bond, market, close, PriceBasis::Dirty, gc)?;
    let forward = forward_price(bond, market, delivery, PriceBasis::Clean, gc)?;
    let forward_dirty = forward_price(bond, market, delivery, PriceBasis::Dirty, gc)?;
    println!(
        "spot {spot_clean:.6} clean, {spot_dirty:.6} dirty; forward {forward:.6} clean, {forward_dirty:.6} dirty"
    );
    assert!(forward < spot_clean, "positive carry");
    assert!(
        (spot_dirty - spot_clean - bond.accrued(close)).abs() < 1e-9,
        "dirty is clean plus accrued"
    );
    // Remove coupons at CSA while still financing delivery at repo.
    let csa_clean = forward_price_with_coupon_discounting(
        bond,
        market,
        delivery,
        PriceBasis::Clean,
        gc,
        CouponDiscounting::Csa,
    )?;
    let csa_trade = forward_on(bond, csa_clean)?.with_coupon_discounting(CouponDiscounting::Csa);
    assert!(npv(csa_trade, market)?.abs() < 1e-6);
    println!("forward clean with CSA coupon discounting {csa_clean:.6}");
    Ok((spot_dirty, forward, forward_dirty))
}

// --- 4. The forward by hand -----------------------------------------------------------
// Buy the bond today at its dirty price and finance it on repo; the coupons it
// pays before delivery repay part of the financing on their dates. What is
// still owed at delivery, the spot less the coupons, each at its repo
// discount, all grown to delivery at repo, is the forward dirty price.
fn by_hand(market: &MarketContext, spot_dirty: f64, forward_dirty: f64) -> Result<()> {
    let coupon = 100.0 * 0.045 / 2.0;
    let paid_away = COUPONS_BEFORE_DELIVERY
        .iter()
        .map(|&day| Ok(coupon * market.repo_discount("USGC", day)?))
        .sum::<Result<f64>>()?;
    let by_hand = (spot_dirty - paid_away) / market.repo_discount("USGC", DELIVERY)?;
    println!("forward dirty by hand {by_hand:.6}");
    assert!((by_hand - forward_dirty).abs() < 1e-9);
    Ok(())
}

// --- 5. Struck at the forward, and a point above ---------------------------------------
// The buyer of a forward struck at the forward price pays exactly what the bond
// will be worth: the contract is worth nothing. Struck one point higher, the
// buyer overpays one point on 10 million of face, 100,000 at delivery,
// discounted to today.
fn struck(
    usd: Currency,
    bond: &FixedRateBond,
    market: &MarketContext,
    forward: f64,
) -> Result<f64> {
    let at_market = npv(forward_on(bond, forward)?, market)?;
    let above = npv(forward_on(bond, forward + 1.0)?, market)?;
    let point = NOTIONAL / 100.0 * market.discount_factor(usd, usd, DELIVERY)?;
    println!(
        "at the forward {at_market:.6}; one point above {above:.2}, by hand {:.2}",
        -point
    );
    assert!(at_market.abs() < 1e-6);
    assert!((above + point).abs() < 1e-6);
    Ok(above)
}

// --- 6. Buyer, seller, a dirty strike and the payoff row ---------------------------------
// The seller holds the buyer's value with the sign turned. A strike quoted
// dirty, struck at the forward dirty price, is the same contract and worth
// nothing too. The cashflow table holds the one payoff at delivery, worth the
// contract's value.
fn sides(
    bond: &FixedRateBond,
    market: &MarketContext,
    (forward, forward_dirty, above): (f64, f64, f64),
) -> Result<()> {
    let seller = npv(
        forward_on(bond, forward + 1.0)?.with_position(helixrs::Position::Short),
        market,
    )?;
    let dirty = npv(
        forward_on(bond, forward_dirty)?.with_strike_basis(helixrs::PriceBasis::Dirty),
        market,
    )?;
    let table = AnyInstrument::from(forward_on(bond, forward + 1.0)?).cashflow_records(market)?;
    println!("{table}");
    let (kinds, pvs) = (
        table["kind"].text().expect("text"),
        table["pv"].numbers().expect("numbers"),
    );
    assert_eq!(seller, -above);
    assert!(dirty.abs() < 1e-6);
    assert!(kinds.len() == 1 && kinds[0] == "ForwardPayoff" && (pvs[0] - above).abs() < 1e-6);
    Ok(())
}

// --- 7. Dearer financing ---------------------------------------------------------------
// Repo 50bp dearer (GC 38bp over SOFR) costs the holder more to carry the
// bond, so the forward price rises: the buyer must pay more later for having
// left the financing to the seller. The forward bought at the old price is now
// worth something to its buyer.
fn dearer_financing(bond: &FixedRateBond, rates: &MarketContext, forward: f64) -> Result<()> {
    let dear = financed(rates, 0.0050)?;
    let dearer = forward_price(bond, &dear, DELIVERY, PriceBasis::Clean, Some("USGC"))?;
    let old = npv(forward_on(bond, forward)?, &dear)?;
    println!("forward at GC+50bp {dearer:.6}; the old contract now {old:.2}");
    assert!(dearer > forward);
    assert!(old > 0.0);
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let rates = mark_the_rates()?;
    let market = repo_curve(&rates)?;
    let bond = FixedRateBond::bullet(
        usd,
        date(2025, 5, 15),
        date(2035, 5, 15),
        0.045,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )?;
    let (spot_dirty, forward, forward_dirty) = spot_and_forward(&bond, &market)?;
    by_hand(&market, spot_dirty, forward_dirty)?;
    let above = struck(usd, &bond, &market, forward)?;
    sides(&bond, &market, (forward, forward_dirty, above))?;
    dearer_financing(&bond, &rates, forward)
}
