//! A single-asset repack note at the 2 November 2026 close: an SPV, a bond, a
//! swap, and the gap — the Rust twin of `examples/python/bonds/repack_note.py`,
//! step for step on the same verbs.
//!
//! What it is: a special-purpose vehicle (SPV) buys a corporate bond and enters
//! an asset swap with an arranging bank: the SPV pays the bond's fixed coupons
//! to the bank and receives three-month EURIBOR plus a spread, which it passes
//! to the notes it issues. Investors get a floating note on the bond issuer's
//! credit; the bank holds a swap secured only on that bond. If the issuer
//! defaults, the swap terminates, the bond is sold for its recovery, and the
//! bank is paid its swap close-out from that recovery first (bank senior).
//! Whatever the recovery does not cover is the bank's loss: the repack "gap".
//!
//! Convention: the swap is par-par, the SPV buys the bond at par and the swap's
//! floating leg runs on the face. Recourse is limited to the collateral, so the
//! bank and the noteholders together own exactly the bond, nothing more. The
//! gap is charged on the floating reset dates: on each, the issuer's default
//! probability over the period times the gap expected if it defaults then,
//! discounted. The swap exposure behind the gap is read under a one-factor
//! Hull-White model of EUR rates.
//!
//! What it shows:
//!   1. the structure: the collateral, the swap, the bank's and the notes' sides;
//!   2. the collateral is conserved: the bank plus every note is the bond;
//!   3. the gap charge, row by row;
//!   4. recovery closes the gap;
//!   5. what the closed form refuses: a valuation trigger needs the simulation.
//!
//! Limitations (the repack note is partial): the closed-form engines refuse
//! a valuation trigger; only the Monte Carlo simulation
//! (`simulate_repack_gap`) prices one. A cross-currency note is priced by the simulation alone, its
//! issuer's survival read as is (no quanto default adjustment) and its FX rate
//! lognormal. Stochastic recovery is the simulation's alone, independent of the
//! state, with no risk row. Under correlation the issuer's CDS reprices within
//! 1bp, not exactly. This example stays on the independent closed form.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR par closes) from the shared
//! market in `src/lib.rs`. The issuer's credit (a flat 2.4% hazard), the
//! recoveries, the Hull-White parameters and the bond and swap terms are
//! made-up data for illustration, not a market record; the issuer, Exampleco,
//! is fictional.
//!
//! Run:  cargo run -p helixio-examples --example bonds-repack_note

use helixio_examples::{EUR_CLOSE, MARKET_DATE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, AssetSwap, Book, CallableBond, CreditCurveId, Currency, DayCountFraction,
    FixedRateBond, FlatHazard, Frequency, GapCharge, MarketContext, Period, PricingRiskFactors,
    RepackNote, RepackRole, Survival, ValuationTrigger, YieldCurve, repack_gap,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: Exampleco's senior
// unsecured 3.60% annual bond, 30/360, from 4 November 2026 to 4 November 2031,
// two million face, swapped into EURIBOR 3M + 65bp. Its credit is a flat 2.4%
// hazard; Hull-White mean reversion 3%, normal vol 1%.
const ISSUER: &str = "EXAMPLECO/SeniorUnSec/MM14/EUR";
const FACE: f64 = 2_000_000.0;
const START: Date = date(2026, 11, 4);
const MATURITY: Date = date(2031, 11, 4);
const COUPON: f64 = 0.036;
const SPREAD: f64 = 0.0065;
const HAZARD: f64 = 0.024;
const EURIBOR: &str = "EUR-EURIBOR-3M";

fn eur() -> Currency {
    Currency::new("EUR").expect("a registered currency")
}

/// The collateral: tagged to its issuer's credit, or the plain bond.
fn bond(issuer: Option<&CreditCurveId>) -> Result<CallableBond> {
    let plain = FixedRateBond::bullet(
        eur(),
        START,
        MATURITY,
        COUPON,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        FACE,
    )?;
    let callable = CallableBond::new(plain, Vec::new());
    Ok(match issuer {
        Some(issuer) => callable.issued_by(issuer.clone()),
        None => callable,
    })
}

/// The EUR close, the issuer's credit at `recovery`, and the rate model.
fn market_recovering(recovery: f64) -> Result<MarketContext> {
    let close = MARKET_DATE;
    let hazard = Survival::FlatHazard(FlatHazard::new(close, HAZARD, "ACT/365.FIXED".parse()?)?);
    Ok(MarketContext::new(close)
        .with_recipe_quotes(eur(), &quote_sheet(&[EUR_CLOSE])?)?
        .with_credit_curve(ISSUER.parse()?, hazard, Some(recovery))
        .with_hull_white(eur(), 0.03, 0.01))
}

/// The closed-form gap charge of `note` on `market`.
fn gap_on(note: &RepackNote, market: &MarketContext) -> Result<GapCharge<f64>> {
    let instrument = AnyInstrument::from(note.clone());
    let factors = instrument.risk_factors()?;
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    Ok(repack_gap(note, &view.resolve(&factors)?)?)
}

// --- 1. The structure -----------------------------------------------------------
// What no recipe builds joins the market by hand: the issuer's survival curve
// with its recovery, and the Hull-White parameters the swap's future exposure
// is read under. The swap is struck on the plain bond at par; the note is booked
// twice, once from the bank's side (its swap facing the SPV, less the gap it
// bears) and once per unit of note notional (what an investor holds).
fn the_structure(market: &MarketContext) -> Result<(AssetSwap, RepackNote, RepackNote)> {
    let swap = AssetSwap::new(
        bond(None)?,
        START,
        EURIBOR,
        "3M".parse::<Period>()?,
        FACE,
        100.0,
        SPREAD,
    )?;
    let bank = RepackNote::new(swap.clone(), ISSUER.parse()?, FACE)?;
    let notes = bank.clone().with_role(RepackRole::Noteholder);
    println!(
        "bank side       {:.2}",
        AnyInstrument::from(bank.clone()).npv(market)?
    );
    println!(
        "one unit note   {:.6}",
        AnyInstrument::from(notes.clone()).npv(market)?
    );
    Ok((swap, bank, notes))
}

// --- 2. The collateral is conserved ------------------------------------------
// Recourse is limited to the bond, so whatever the swap is worth to the bank is
// taken from the noteholders and nothing comes from outside: the bank's side
// plus every note (the notional's worth of units) is exactly the
// credit-risky bond's value.
fn collateral_conserved(
    market: &MarketContext,
    bank: &RepackNote,
    notes: &RepackNote,
) -> Result<()> {
    let book = Book::new()
        .add("BANK-SWAP", AnyInstrument::from(bank.clone()), 1.0)
        .add("NOTES", AnyInstrument::from(notes.clone()), FACE)
        .attach_market(market.clone());
    let held = book.npv(MARKET_DATE)?;
    let collateral = AnyInstrument::from(bond(Some(&ISSUER.parse()?))?).npv(market)?;
    println!("bank + notes    {held:.2}");
    println!("collateral      {collateral:.2}");
    assert!(
        (held - collateral).abs() < 1e-10 * collateral,
        "the structure holds the bond and nothing else"
    );
    Ok(())
}

// --- 3. The gap charge, row by row ---------------------------------------------
// On each floating reset date the charge adds the probability the issuer
// defaults in the period ending there, times the gap the bank expects if it
// does (the swap's positive close-out less the recovery left for it,
// undiscounted at the date), discounted to today on €STR. The charge is the
// sum of the rows, and every row is that product.
fn gap_charge(market: &MarketContext, bank: &RepackNote) -> Result<()> {
    let gap = gap_on(bank, market)?;
    let (estr, _) = market
        .curve(&"discount(EUR)".parse()?)
        .expect("the €STR curve");
    let estr = estr.view::<f64>();
    println!("default dates   {}", gap.records().len());
    println!("gap charge      {:.2}", gap.charge);
    for row in gap.rows.iter().take(4) {
        println!(
            "  {}  p {:.6}  gap {:12.2}  part {:10.4}",
            row.date, row.default_probability, row.expected_gap, row.contribution
        );
    }
    let total: f64 = gap.rows.iter().map(|row| row.contribution).sum();
    assert!(
        (total - gap.charge).abs() < 1e-12 * gap.charge.abs().max(1.0),
        "the charge is its rows"
    );
    for row in &gap.rows {
        let expected = row.default_probability * row.expected_gap * estr.discount(row.date)?;
        assert!(
            (row.contribution - expected).abs() < 1e-9,
            "probability x gap x discount"
        );
    }
    assert!(gap.charge > 0.0);
    Ok(())
}

// --- 4. Recovery closes the gap ----------------------------------------------
// The bank is paid from the bond's recovery first. The more the bond recovers,
// the less of the swap's close-out is left unpaid; at a high enough recovery
// the gap is gone entirely.
fn recovery_closes_the_gap(bank: &RepackNote) -> Result<()> {
    let recoveries = [0.02, 0.05, 0.10, 0.40];
    let charges = recoveries
        .iter()
        .map(|&r| Ok(gap_on(bank, &market_recovering(r)?)?.charge))
        .collect::<Result<Vec<f64>>>()?;
    for (r, c) in recoveries.iter().zip(&charges) {
        println!("recovery {r:.2}   charge {c:12.4}");
    }
    assert!(
        charges.windows(2).all(|w| w[0] > w[1]),
        "more recovery, less gap"
    );
    let last = charges[charges.len() - 1];
    assert!(
        (0.0..1e-6).contains(&last),
        "recovery covers the swap: no gap"
    );
    Ok(())
}

// --- 5. What the closed form refuses -----------------------------------------
// Many repacks carry a valuation trigger: if the collateral's market value
// falls below a level on a monitoring date, the deal unwinds and the bond is
// sold some days later. The path-dependence of that sale is beyond the closed
// forms, which refuse it rather than ignore it; the Monte Carlo simulation
// prices it (not run here).
fn trigger_refused(market: &MarketContext, swap: AssetSwap) -> Result<()> {
    let trigger = ValuationTrigger {
        level: 0.80,
        monitoring: vec![date(2027, 11, 4), date(2028, 11, 6)],
        liquidation_lag_days: 10,
    };
    let triggered = RepackNote::new(swap, ISSUER.parse()?, FACE)?.with_trigger(trigger)?;
    let Err(refused) = gap_on(&triggered, market) else {
        panic!("the closed forms must refuse a valuation trigger");
    };
    println!("closed form with a trigger: {refused}");
    Ok(())
}

fn main() -> Result<()> {
    let market = market_recovering(0.05)?;
    let (swap, bank, notes) = the_structure(&market)?;
    collateral_conserved(&market, &bank, &notes)?;
    gap_charge(&market, &bank)?;
    recovery_closes_the_gap(&bank)?;
    trigger_refused(&market, swap)
}
