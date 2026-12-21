//! A credit-linked note: a bond that carries a name's default risk, in seven
//! steps — the Rust twin of `examples/python/credit/credit_linked_note.py`,
//! step for step on the same verbs.
//!
//! What it is: a credit-linked note (CLN) is a funded way to sell protection.
//! The investor pays the face up front and receives a coupon above the
//! riskless rate; if the reference entity survives to maturity the face is
//! repaid, and if it defaults the note ends early and pays back only the
//! recovery on the face. The investor is long the credit, as a CDS seller is,
//! but has paid cash for it.
//!
//! Convention: booked on the standard CDS calendar, coupons quarterly on the
//! IMM dates, Act/360, maturing on the 20 June or 20 December roll, the
//! reference credit keyed by its full identity. The value has three parts:
//! survival-weighted coupons, the survival-weighted redemption of the face,
//! and the recovery on the face paid at a default. A note may fix its recovery
//! in its terms instead of reading the market's.
//!
//! What it shows: 1. the rates curve; 2. the reference name and its CDS
//! spread; 3. the note's three components, which add up to its value; 4. the
//! issuer's mirror; 5. the price of credit; 6. a fixed recovery; 7. the
//! investor's risk.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The name's hazard and recovery and the note's terms are
//! made-up data for illustration, not a market record; the reference entity is
//! fictional.
//!
//! Run:  cargo run -p helixio-examples --example credit-credit_linked_note

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{CS01, DV01, RECOVERY01};
use helixrs::{
    AnyInstrument, Book, CreditDefaultSwap, CreditLinkedNote, Currency, DayCountFraction,
    FlatHazard, MarketContext, PricingRiskFactors, Scenario, Survival, cds_standard,
    report_records,
};

// Made-up data for illustration, not a market record. A fictional utility,
// Halcyon Power, on a flat 1.8% hazard with 40% recovery (about 107bp of CDS
// spread), and a five-year note on it paying 5.20% on 5 million of face.
const NAME: &str = "HALCYON";
const HALCYON: &str = "HALCYON/SeniorUnSec/XR14/USD";
const HAZARD: f64 = 0.018;
const RECOVERY: f64 = 0.40;
const FACE: f64 = 5_000_000.0;
const COUPON: f64 = 0.0520;
const FIXED_RECOVERY: f64 = 0.25;

/// The rates market with Halcyon on a flat `hazard`.
fn name_on(rates: &MarketContext, hazard: f64) -> Result<MarketContext> {
    let curve = Survival::FlatHazard(FlatHazard::new(
        MARKET_DATE,
        hazard,
        DayCountFraction::Act365Fixed,
    )?);
    Ok(rates
        .clone()
        .with_credit_curve(HALCYON.parse()?, curve, Some(RECOVERY)))
}

/// The investor's `(coupons, redemption, recovery)`.
fn note_components(note: &CreditLinkedNote, market: &MarketContext) -> Result<(f64, f64, f64)> {
    let instrument = AnyInstrument::from(note.clone());
    let parts = market.priced(&instrument.risk_factors()?, |view| note.components(view))?;
    Ok((parts.coupons, parts.redemption, parts.recovery))
}

fn npv(note: &CreditLinkedNote, market: &MarketContext) -> Result<f64> {
    Ok(AnyInstrument::from(note.clone()).npv(market)?)
}

// --- 1. Mark the rates curve ---------------------------------------------------
// The note's cash discounts on USD SOFR OIS: the riskless curve the coupon's
// credit spread is measured against.
fn mark_the_rates(usd: Currency) -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The reference name -------------------------------------------------------
// The note's credit is the name's CDS credit: the same survival curve, keyed by
// the same identity. Its five-year CDS par spread is what a desk would charge
// to sell the same protection unfunded.
fn the_name(usd: Currency, rates: &MarketContext) -> Result<MarketContext> {
    let market = name_on(rates, HAZARD)?;
    let cds = CreditDefaultSwap::standard(&cds_standard(), MARKET_DATE, NAME, usd, 5, FACE)
        .with_coupon(0.0100)
        .build()
        .expect("a standard contract");
    let spread = AnyInstrument::Cds(cds).par_spread(&market)?;
    println!("{HALCYON}: 5Y CDS par spread {:.2}bp", spread * 1e4);
    assert!((spread - HAZARD * (1.0 - RECOVERY)).abs() < 0.0005);
    Ok(market)
}

// --- 3. The note's three components ---------------------------------------------
// The investor's value is the coupons weighted by survival to each payment,
// plus the face weighted by survival to maturity, plus the recovery on the face
// weighted by the chance of default in each period. The three add up to the
// note's value; with a coupon well above the riskless rate and the credit
// spread together, it is worth more than its face.
fn components(note: &CreditLinkedNote, market: &MarketContext) -> Result<((f64, f64, f64), f64)> {
    let (coupons, redemption, recovery) = note_components(note, market)?;
    let value = npv(note, market)?;
    println!(
        "coupons {coupons:.2}  redemption {redemption:.2}  recovery {recovery:.2}  value {value:.2}"
    );
    assert!((value - (coupons + redemption + recovery)).abs() < 1e-6);
    assert!(
        redemption < FACE && recovery < RECOVERY * FACE,
        "both are weighted by probabilities"
    );
    Ok(((coupons, redemption, recovery), value))
}

// --- 4. Issuer and investor -------------------------------------------------------
// The issuing bank owes the coupons, the redemption and the recovery: the same
// note from the other side.
fn issuer(note: &CreditLinkedNote, market: &MarketContext, value: f64) -> Result<()> {
    let issued = npv(
        &note.clone().with_position(helixrs::Position::Short),
        market,
    )?;
    println!("issuer {issued:.2}");
    assert_eq!(issued, -value);
    Ok(())
}

// --- 5. The price of credit -------------------------------------------------------
// On a name that cannot default, every coupon and the face are paid for
// certain and nothing is left to recover: the note is a riskless bond, worth
// more. The gap is what the credit risk costs the investor, and what the
// coupon's spread is paid for.
fn price_of_credit(
    note: &CreditLinkedNote,
    rates: &MarketContext,
    (coupons, redemption, _): (f64, f64, f64),
    value: f64,
) -> Result<()> {
    let riskless = name_on(rates, 0.0)?;
    let (r_coupons, r_redemption, r_recovery) = note_components(note, &riskless)?;
    let certain = npv(note, &riskless)?;
    println!(
        "riskless value {certain:.2}; credit costs {:.2}",
        certain - value
    );
    assert!(certain > value);
    assert!(r_recovery == 0.0 && r_coupons > coupons && r_redemption > redemption);
    Ok(())
}

// --- 6. A fixed recovery ------------------------------------------------------------
// Some notes fix the recovery in their terms (a "digital" or fixed-recovery
// CLN) rather than settling at the auction. Fixed at 25% against the market's
// 40%, the investor recovers less on a default; the coupons and the redemption,
// which are paid only on survival, are unchanged.
fn fixed_recovery(
    note: &CreditLinkedNote,
    market: &MarketContext,
    (coupons, redemption, recovery): (f64, f64, f64),
) -> Result<()> {
    let fixed = note.clone().with_fixed_recovery(FIXED_RECOVERY);
    let (f_coupons, f_redemption, f_recovery) = note_components(&fixed, market)?;
    println!(
        "fixed 25% recovery: recovery {f_recovery:.2}, value {:.2}",
        npv(&fixed, market)?
    );
    assert_eq!((f_coupons, f_redemption), (coupons, redemption));
    assert!(
        (f_recovery - recovery * FIXED_RECOVERY / RECOVERY).abs() < 1e-6,
        "recovery scales with the rate"
    );
    Ok(())
}

// --- 7. The investor's risk ---------------------------------------------------------
// The investor is long the credit: one basis point more hazard loses money
// (negative CS01), as for a protection seller. It holds a fixed-coupon bond,
// so higher rates lose money too (negative DV01). A higher recovery pays more
// on default (positive RECOVERY01). The CS01 agrees with a bump of the curve.
fn investor_risk(note: &CreditLinkedNote, market: &MarketContext) -> Result<()> {
    let close = MARKET_DATE;
    let instrument = AnyInstrument::from(note.clone());
    let book = Book::new()
        .add("HAL-CLN", instrument, 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[CS01, DV01, RECOVERY01], close)?);
    println!("{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let read = |name: &str| {
        (0..report.len())
            .find(|&i| measures[i] == name)
            .map(|i| values[i])
            .expect("a row")
    };
    let pnl = book
        .under(
            &Scenario::new("+1bp").shift(
                format!("credit({HALCYON})").parse::<helixrs::Selector>()?,
                0.0001,
            ),
            close,
        )?
        .npv(close)?
        - book.npv(close)?;
    println!("CS01 {:.2} against the bump {pnl:.2}", read("CS01"));
    assert!(read("CS01") < 0.0 && read("DV01") < 0.0 && read("RECOVERY01") > 0.0);
    assert!((pnl - read("CS01")).abs() < 0.01 * read("CS01").abs());
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let rates = mark_the_rates(usd)?;
    let market = the_name(usd, &rates)?;
    let note = CreditLinkedNote::standard(&cds_standard(), MARKET_DATE, NAME, usd, 5, FACE, COUPON);
    let (parts, value) = components(&note, &market)?;
    issuer(&note, &market, value)?;
    price_of_credit(&note, &rates, parts, value)?;
    fixed_recovery(&note, &market, parts)?;
    investor_risk(&note, &market)
}
