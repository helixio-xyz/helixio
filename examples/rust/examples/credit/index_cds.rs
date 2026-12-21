//! An index credit default swap: protection on a whole basket of names, in
//! seven steps — the Rust twin of `examples/python/credit/index_cds.py`, step
//! for step on the same verbs.
//!
//! What it is: a credit index (CDX North America Investment Grade here) is a
//! basket of names traded as one contract. The buyer pays a fixed running
//! coupon on the notional and is paid, name by name, the loss on each name's
//! weight as it defaults: the market's way to buy or sell credit in bulk, and
//! the hedge single-name and tranche books are quoted against.
//!
//! Convention: a new series rolls every six months, on 20 March and 20
//! September; the newest is on the run. A series' five-year contract matures
//! on the 20 June or 20 December five years and three months after its roll.
//! CDX IG pays a fixed 100bp quarterly on the IMM dates, Act/360, so the value
//! at the market spread changes hands upfront. The index is valued on its own
//! curve under FAMILY.SERIESvVERSION; a credit event removes the name and
//! re-versions the series (v1 becomes v2), the remaining notional scaled by
//! the index factor.
//!
//! What it shows: 1. the rates curve; 2. the on-the-run series, its roll and
//! maturity; 3. value, par spread and upfront on the index curve; 4. buyer and
//! seller, and the index factor; 5. intrinsic value and basis against the
//! constituents; 6. a credit event and the re-versioned series; 7. index CS01
//! against a bump.
//!
//! Limitations: partial in this release. Constituent reference data and the
//! index's loss schedule are not modelled (the constituents are stated by
//! hand), beyond the series roll dates; index options are the CDS option's
//! Index style.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The index hazard, the five fictional constituents, the
//! recovery and the credit event are made-up data for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example credit-index_cds

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{CS01, NPV};
use helixrs::{
    AnyInstrument, Book, CreditCurveId, CreditEvent, CreditIndexFamily, CreditIndexTemplate,
    Currency, DayCountFraction, FlatHazard, IndexCreditDefaultSwap, MarketContext, ReferenceEntity,
    Scenario, Survival, index_intrinsic, report_records,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. The index curve as a
// flat hazard (about 57bp of par spread at 40% recovery), five fictional
// constituents of equal weight around it, and a credit event on one of them
// settled at a 30% auction recovery.
const FAMILY: &str = "CDX.NA.IG";
const INDEX_HAZARD: f64 = 0.0095;
const RECOVERY: f64 = 0.40;
const CONSTITUENTS: [(&str, f64); 5] = [
    ("ALDERWOOD", 0.0060),
    ("BRAMBLE", 0.0080),
    ("CEDARLINE", 0.0095),
    ("DUNMORE", 0.0110),
    ("EASTFIELD", 0.0130),
];
const WEIGHT: f64 = 0.2;
const DEFAULTED: &str = "DUNMORE";
const AUCTION: f64 = 0.30;
const EVENT: Date = date(2026, 11, 18);
const NOTIONAL: f64 = 25_000_000.0;
const COUPON: f64 = 0.0100;

/// A flat-hazard survival curve from the close.
fn flat(hazard: f64) -> Result<Survival> {
    Ok(Survival::FlatHazard(FlatHazard::new(
        MARKET_DATE,
        hazard,
        DayCountFraction::Act365Fixed,
    )?))
}

/// The market with each constituent on its own flat hazard (or all on `same`).
fn with_constituents(market: MarketContext, same: Option<f64>) -> Result<MarketContext> {
    CONSTITUENTS
        .iter()
        .try_fold(market, |market, (name, hazard)| {
            let id: CreditCurveId = format!("{name}/SeniorUnSec/XR14/USD").parse()?;
            Ok(market.with_credit_curve(id, flat(same.unwrap_or(*hazard))?, Some(RECOVERY)))
        })
}

fn wrap(index: IndexCreditDefaultSwap) -> AnyInstrument {
    AnyInstrument::from(index)
}

// --- 1. Mark the rates curve ---------------------------------------------------
// The index's premium and default payments discount on USD SOFR OIS, as any
// cleared USD credit contract does.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The series on the run ---------------------------------------------------
// On 2 November the newest series is the one that rolled on 20 September. Its
// five-year contract matures on 20 December five years and three months later;
// the next series rolls on 20 March and will take the run from it.
fn the_series(family: &CreditIndexTemplate) -> u32 {
    let close = MARKET_DATE;
    let series = family.on_the_run(close);
    let rolled = family.series_roll(series);
    let maturity = family.series_maturity(series, 5);
    println!("{FAMILY} series {series}: rolled {rolled}, 5Y matures {maturity}");
    assert!(rolled <= close && close < family.series_roll(series + 1));
    assert_eq!(maturity, date(rolled.year() + 5, rolled.month() + 3, 20));
    series
}

// --- 3. The contract on the index's own curve -----------------------------------
// The index curve is marked from the index's own quote and pinned under the
// series' identity, version 1 while every name survives. The buyer pays the
// fixed 100bp for protection the curve prices near hazard x (1 - recovery);
// the shortfall, paid to the buyer at settlement, is the upfront.
fn on_the_index_curve(
    family: &CreditIndexTemplate,
    series: u32,
    rates: &MarketContext,
) -> Result<(IndexCreditDefaultSwap, MarketContext, f64, f64)> {
    let identity = format!("{FAMILY}.{series}v1");
    let market =
        rates
            .clone()
            .with_credit_curve(identity.parse()?, flat(INDEX_HAZARD)?, Some(RECOVERY));
    let index = IndexCreditDefaultSwap::standard(family, MARKET_DATE, series, 5, NOTIONAL, true)
        .with_version(1);
    let (npv, par) = (
        wrap(index.clone()).npv(&market)?,
        wrap(index.clone()).par_spread(&market)?,
    );
    println!(
        "{identity}: value to the buyer {npv:.2}, par spread {:.2}bp",
        par * 1e4
    );
    assert!((par - INDEX_HAZARD * (1.0 - RECOVERY)).abs() < 0.0005);
    assert_eq!(npv < 0.0, par < COUPON, "paying above par costs the buyer");
    Ok((index, market, npv, par))
}

// --- 4. Buyer, seller and the index factor ---------------------------------------
// The seller is the buyer's mirror. A series that has already lost names trades
// on its remaining notional, the original times the index factor, and its value
// scales with it.
fn sides_and_factor(
    family: &CreditIndexTemplate,
    series: u32,
    index: &IndexCreditDefaultSwap,
    market: &MarketContext,
    npv: f64,
) -> Result<()> {
    let seller = IndexCreditDefaultSwap::standard(family, MARKET_DATE, series, 5, NOTIONAL, false)
        .with_version(1);
    let seller = wrap(seller).npv(market)?;
    let factored = wrap(index.clone().with_index_factor(0.8)?).npv(market)?;
    println!("seller {seller:.2}  at an index factor of 0.8 {factored:.2}");
    assert_eq!(seller, -npv);
    assert!((factored - 0.8 * npv).abs() < 1e-6);
    Ok(())
}

// --- 5. Intrinsic value and the basis --------------------------------------------
// The index can be replicated by single-name contracts on its constituents,
// each at its weight. That portfolio's value is the index's intrinsic value,
// and its spread the intrinsic spread; the gap to the index's own quote is the
// index basis, which arbitrage keeps small but never quite closes. When every
// name sits on the index's own hazard, the replication is exact.
fn intrinsic(
    index: &IndexCreditDefaultSwap,
    market: MarketContext,
    npv: f64,
    par: f64,
) -> Result<MarketContext> {
    let weights = CONSTITUENTS
        .iter()
        .map(|(name, _)| {
            Ok((
                format!("{name}/SeniorUnSec/XR14").parse::<ReferenceEntity>()?,
                WEIGHT,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let uniform = with_constituents(market.clone(), Some(INDEX_HAZARD))?;
    let same = index_intrinsic(index, &weights, &uniform)?;
    assert!(
        (same.value - wrap(index.clone()).npv(&uniform)?).abs() < 1e-6,
        "no dispersion, no basis"
    );
    let market = with_constituents(market, None)?;
    let dispersed = index_intrinsic(index, &weights, &market)?;
    let basis = par - dispersed.spread;
    println!(
        "intrinsic {:.2} at {:.2}bp; basis {:+.2}bp",
        dispersed.value,
        dispersed.spread * 1e4,
        basis * 1e4
    );
    assert!(
        (dispersed.value - npv) * basis < 0.0,
        "a wider intrinsic spread is more protection for the buyer"
    );
    Ok(market)
}

// --- 6. A credit event ------------------------------------------------------------
// Dunmore defaults on 18 November and the auction fixes its recovery at 30%.
// The protection on its weight settles at once, notional x weight x (1 -
// recovery), less the premium the buyer accrued on that weight since the last
// coupon. The series carries on without it as version 2, the remaining names'
// notional on the same coupon: on the same index curve it is worth exactly the
// surviving weight's share of the original contract.
fn credit_event(
    series: u32,
    index: &IndexCreditDefaultSwap,
    market: &MarketContext,
    npv: f64,
) -> Result<()> {
    let event = CreditEvent {
        entity: DEFAULTED.to_owned(),
        weight: WEIGHT,
        auction_recovery: AUCTION,
        event_date: EVENT,
    };
    let (version2, settled) = index.after_credit_event(&event)?;
    println!("{settled:?}");
    assert!(
        (settled.protection - NOTIONAL * WEIGHT * (1.0 - AUCTION)).abs() < 1e-6,
        "the loss on the defaulted weight"
    );
    assert!(
        settled.accrued < 0.0,
        "the buyer owes the premium accrued on the weight"
    );
    let version2 = wrap(version2);
    let refused = version2
        .npv(market)
        .expect_err("a re-versioned series must read its own curve");
    assert!(
        refused
            .to_string()
            .contains(&format!("{FAMILY}.{series}v2")),
        "version 2 reads a curve of its own"
    );
    let after = market.clone().with_credit_curve(
        format!("{FAMILY}.{series}v2").parse()?,
        flat(INDEX_HAZARD)?,
        Some(RECOVERY),
    );
    let value = version2.npv(&after)?;
    println!("version 2 on the same curve {value:.2}");
    assert!((value - (1.0 - WEIGHT) * npv).abs() < 1e-6);
    Ok(())
}

// --- 7. Index CS01 ------------------------------------------------------------------
// One basis point more hazard on the index curve; the protection buyer gains.
// The book's CS01 and the bump agree to first order.
fn index_cs01(series: u32, index: &IndexCreditDefaultSwap, market: &MarketContext) -> Result<()> {
    let close = MARKET_DATE;
    let book = Book::new()
        .add("CDX-5Y-BUY", wrap(index.clone()), 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[NPV, CS01], close)?);
    println!("{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let cs01 = (0..report.len())
        .find(|&i| measures[i] == "CS01")
        .map(|i| values[i])
        .expect("a CS01 row");
    let shift = Scenario::new("+1bp").shift(
        format!("credit({FAMILY}.{series}v1)").parse::<helixrs::Selector>()?,
        0.0001,
    );
    let pnl = book.under(&shift, close)?.npv(close)? - book.npv(close)?;
    println!("CS01 {cs01:.2} against the bump {pnl:.2}");
    assert!(cs01 > 0.0 && (pnl - cs01).abs() < 0.01 * cs01);
    Ok(())
}

fn main() -> Result<()> {
    let family = FAMILY.parse::<CreditIndexFamily>()?.template();
    let rates = mark_the_rates()?;
    let series = the_series(&family);
    let (index, market, npv, par) = on_the_index_curve(&family, series, &rates)?;
    sides_and_factor(&family, series, &index, &market, npv)?;
    let market = intrinsic(&index, market, npv, par)?;
    credit_event(series, &index, &market, npv)?;
    index_cs01(series, &index, &market)
}
