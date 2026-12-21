//! A bond by identifier: the market fetches what it lacks and reads the bond
//! — the Rust twin of `examples/python/bonds/bond_handle.py`, step for step on
//! the same verbs.
//!
//! What it is: a risk desk with two corporate identifiers and a dated market,
//! wanting each bond's price, yield, z-spread and DV01 at the 2 November 2026
//! close. `MarketContext::bond` resolves the identifier through the market's
//! data source: the bond's reference data first, then its price at the
//! market's date. The market already holds the swap curve, so only the price
//! is fetched. Every reading is a method with no argument.
//!
//! Convention: the price is the clean quote, per 100 of face, at the bond's
//! settlement date. The yield is on the security's own convention; the
//! z-spread is the continuously compounded spread over the discount curve of
//! the bond's currency that reprices the quote; DV01 is per 100 of face at the
//! yield. The I-spread is the yield over the par SOFR swap rate from the
//! swap's spot date to the bond's maturity, restated on the yield's
//! semi-annual compounding; the asset-swap spread is the
//! par-par spread over SOFR. A bond whose specification states a call at par
//! is still the bullet to maturity for its price, yield, spreads and DV01; the
//! call is read only by the yield to call and the yield to worst. A bank
//! bond that switches to floating is read to its switch, callable at par:
//! every reading, its yield included, is the fixed bullet's to that date.
//!
//! What it shows:
//!   1. the swap curve from the close, on a market with a data source;
//!   2. a bond resolved by its ticker: static, then price, from the source;
//!   3. its readings and its spreads to swaps, and that the market asked
//!      of is unchanged;
//!   4. a bond with a par call three months before maturity: its call yields;
//!      and a bank bond read to its switch to floating;
//!   5. both bonds as one table;
//!   6. a what-if price.
//!
//! Market: `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared
//! market in `src/lib.rs`. The source, the bonds, their identifiers and their
//! prices are made-up data for illustration, not a market record: two
//! fictional issuers.
//!
//! Run:  cargo run -p helixio-examples --example bonds-bond_handle

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::{Arc, Mutex};

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::statics::securities::{BondMeasure, CallKind, CallPrice, Callability, CouponType};
use helixrs::{
    BondQuoteMark, BondStatic, CollateralSpec, Column, Currency, DataSource, DayCountFraction,
    Demand, FloatSwitch, Frequency, MarketBond, MarketContext, MarketData, MarketDataSource,
    SecurityAnswer, SecurityAsk, SecuritySource, SourceError, clean_price,
};

// Made-up data for illustration, not a market record.
const BULLET: &str = "US0000HARB32";
const BULLET_TICKER: &str = "HARBORLINE 4.85 03/01/32";
const CALLED: &str = "US0000KESL35";
const PAR_CALL: Date = date(2035, 6, 1);
const BANK: &str = "US0000GRBK31";
const SWITCH: Date = date(2030, 11, 1);
const PRICES: [(&str, f64); 3] = [(BULLET, 99.60), (CALLED, 101.25), (BANK, 100.75)];

fn specs() -> Vec<BondStatic> {
    let bullet = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: BULLET.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.0485,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: date(2026, 3, 1),
        maturity: date(2032, 3, 1),
    })
    .with_aliases([BULLET_TICKER]);
    let mut called = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: CALLED.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.0525,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Thirty360,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: date(2025, 9, 1),
        maturity: date(2035, 9, 1),
    });
    called.call_put_schedule = vec![Callability {
        kind: CallKind::Call,
        date: PAR_CALL,
        price: CallPrice::Clean(100.0),
    }];
    // A 6NC5: fixed to its switch a year before maturity, then SOFR + 1.28%.
    let bank = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: BANK.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.0500,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::Thirty360,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: date(2025, 11, 1),
        maturity: date(2031, 11, 1),
    })
    .with_switch(FloatSwitch::new(SWITCH, "USD-SOFR", 0.0128));
    vec![bullet, called, bank]
}

fn price_of(id: &str) -> f64 {
    PRICES
        .iter()
        .find(|(i, _)| *i == id)
        .map_or(f64::NAN, |(_, p)| *p)
}

/// A made-up desk serving the bonds' reference data and clean prices. It
/// keeps count of what it was asked.
#[derive(Default)]
struct Desk {
    asked: Mutex<Vec<(&'static str, Vec<String>)>>,
}

impl Desk {
    fn asked(&self) -> Vec<(&'static str, Vec<String>)> {
        self.asked.lock().expect("an unpoisoned lock").clone()
    }
}

impl SecuritySource for Desk {
    fn securities(&self, ask: &SecurityAsk) -> std::result::Result<SecurityAnswer, SourceError> {
        self.asked
            .lock()
            .expect("an unpoisoned lock")
            .push(("securities", ask.ids.clone()));
        let securities = ask
            .ids
            .iter()
            .filter_map(|id| {
                specs()
                    .into_iter()
                    .find(|s| s.is_known_as(id))
                    .map(|s| (id.clone(), s))
            })
            .collect();
        Ok(SecurityAnswer {
            securities,
            bond_quotes: Vec::new(),
        })
    }
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, as_of: Date) -> std::result::Result<MarketData, SourceError> {
        self.asked
            .lock()
            .expect("an unpoisoned lock")
            .push(("fetch", demand.bond_quotes.clone()));
        Ok(MarketData {
            bond_quotes: demand
                .bond_quotes
                .iter()
                .map(|id| BondQuoteMark {
                    id: id.clone(),
                    value: price_of(id),
                    measure: BondMeasure::CleanPrice,
                    observed: as_of,
                })
                .collect(),
            ..MarketData::default()
        })
    }
}

// --- 1. The swap curve from the close, on a market with a data source --------
fn the_market(desk: &Arc<Desk>) -> Result<MarketContext> {
    let usd = CollateralSpec::from(Currency::USD);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_data_source(Some(
            DataSource::new(desk.clone()).with_securities(desk.clone()),
        ));
    assert!(market.has(helixrs::MarketKind::Discount, "USD"));
    Ok(market)
}

// --- 2. A bond resolved by its ticker ----------------------------------------
// The market lacks the bond: its reference data is asked of the source by the
// ticker given, then its price at the market's date. The curve is held, so it
// is not fetched.
fn by_ticker(market: &MarketContext, desk: &Desk) -> Result<MarketBond> {
    let bond = market.bond(BULLET_TICKER)?;
    println!(
        "resolved             {BULLET_TICKER} -> {}",
        bond.identifier()
    );
    println!("source asked         {:?}", desk.asked());
    assert_eq!(bond.identifier(), BULLET);
    assert_eq!(
        desk.asked(),
        [
            ("securities", vec![BULLET_TICKER.to_owned()]),
            ("fetch", vec![BULLET.to_owned()]),
        ]
    );
    Ok(bond)
}

// --- 3. Its readings ---------------------------------------------------------
// Each reading is the function it wraps at the bond's price and settlement.
// The handle holds the market it built; the market asked of is unchanged.
fn readings(market: &MarketContext, bond: &MarketBond) -> Result<()> {
    let y = bond.yield_to_maturity()?;
    println!(
        "clean / dirty        {:.4} / {:.4}",
        bond.clean(),
        bond.dirty()
    );
    println!("yield                {:.4}%", y * 100.0);
    println!("z-spread             {:.2} bp", bond.z_spread()? * 10_000.0);
    println!("DV01 per 100         {:.5}", bond.dv01()?);
    println!("modified duration    {:.4}", bond.modified_duration()?);
    // Spreads to swaps: the yield over the par SOFR swap rate to maturity,
    // restated semi-annually as the yield compounds, and the par-par
    // asset-swap spread over SOFR. Both against USD's reference swap, SOFR
    // OIS, with no argument.
    let i_spread = bond.i_spread(None)?;
    println!("I-spread             {:.2} bp", i_spread * 10_000.0);
    println!(
        "asset-swap spread    {:.2} bp",
        bond.asset_swap_spread(None)? * 10_000.0
    );
    // The swap rate does not depend on the bond's price, so at another price
    // the I-spread moves by exactly the yield's move.
    let moved = bond.with_price(99.0)?;
    let i_move = moved.i_spread(None)? - i_spread;
    assert!((i_move - (moved.yield_to_maturity()? - y)).abs() < 1e-12);
    assert!((bond.clean() - price_of(BULLET)).abs() < 1e-7);
    let basis = bond.spec().quoted_yield_basis();
    assert!((clean_price(bond.bond(), y, bond.settlement(), basis) - bond.clean()).abs() < 1e-7);
    assert_eq!(bond.call_date(), None);
    assert!(!market.has(helixrs::MarketKind::Security, BULLET));
    Ok(())
}

// --- 4. A bond with a par call -----------------------------------------------
// Trading above par, it is worst to its call: the issuer would redeem at 100
// three months early. Its price and z-spread are the bullet's; its yield, as
// the street quotes it, is the yield to worst.
fn the_par_call(market: &MarketContext) -> Result<()> {
    let called = market.bond(CALLED)?;
    let (worst_date, worst) = called.yield_to_worst()?;
    let to_call = called.yield_to_call()?;
    println!("par call             {:?}", called.call_date());
    println!("yield to call        {:.4}%", to_call * 100.0);
    println!("yield to worst       {:.4}% on {worst_date}", worst * 100.0);
    assert_eq!(called.call_date(), Some(PAR_CALL));
    assert!(to_call < called.yield_to_maturity()?);
    assert_eq!((worst_date, worst), (PAR_CALL, to_call));
    assert_eq!(called.quoted_yield()?, worst);

    // A bank bond switching to floating is quoted to its switch: the bond is
    // the fixed bullet to that date, so its yield is the yield to the switch.
    let bank = market.bond(BANK)?;
    let y = bank.yield_to_maturity()?;
    println!(
        "switch to floating   {:?}, maturity {}",
        bank.call_date(),
        bank.spec().maturity
    );
    println!("yield to switch      {:.4}%", y * 100.0);
    assert_eq!(bank.call_date(), Some(SWITCH));
    assert_eq!(bank.bond().maturity(), SWITCH);
    assert_eq!(y, bank.yield_to_call()?);
    assert_eq!(bank.yield_to_worst()?, (SWITCH, y));
    Ok(())
}

// --- 5. Both bonds as one table ----------------------------------------------
fn the_table(market: &MarketContext) -> Result<()> {
    let both = market.bonds(&[BULLET, CALLED])?;
    let table = helixrs::market::market_bond::readings(&both)?;
    println!("{table}");
    assert_eq!(table.len(), 2);
    match table.column("call_date") {
        Some(Column::Date(dates)) => assert_eq!(dates, &[None, Some(PAR_CALL)]),
        other => panic!("call_date is dates, not {other:?}"),
    }
    Ok(())
}

// --- 6. A what-if price ------------------------------------------------------
// The same bond at another price: a new handle, the original unchanged.
fn what_if(bond: &MarketBond) -> Result<()> {
    let cheaper = bond.with_price(98.60)?;
    println!(
        "at 98.60             yield {:.4}%, z-spread {:.2} bp",
        cheaper.yield_to_maturity()? * 100.0,
        cheaper.z_spread()? * 10_000.0
    );
    assert!(cheaper.yield_to_maturity()? > bond.yield_to_maturity()?);
    assert!(cheaper.z_spread()? > bond.z_spread()?);
    assert!((bond.clean() - price_of(BULLET)).abs() < 1e-7);
    Ok(())
}

fn main() -> Result<()> {
    let desk = Arc::new(Desk::default());
    let market = the_market(&desk)?;
    let bond = by_ticker(&market, &desk)?;
    readings(&market, &bond)?;
    the_par_call(&market)?;
    the_table(&market)?;
    what_if(&bond)
}
