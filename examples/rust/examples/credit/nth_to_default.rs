//! An nth-to-default basket: protection on the first, second... default, in
//! eight steps — the Rust twin of `examples/python/credit/nth_to_default.py`,
//! step for step on the same verbs.
//!
//! What it is: a basket default swap references a small list of names. A
//! first-to-default swap pays the loss on whichever name defaults first and
//! then ends; a second-to-default pays only once two have defaulted. The
//! seller of a first-to-default earns more than any single name pays, for the
//! risk of the worst of several; how much more depends on correlation.
//!
//! Convention: booked on the standard CDS calendar (quarterly IMM premium
//! dates, Act/360), each name keyed by its full credit identity and priced on
//! its own curve and recovery. Default times are joined by a one-factor
//! copula, Gaussian or double-t, its correlation stated in the contract or
//! read from the market under a key; only a market correlation carries a
//! risk row.
//!
//! What it shows: 1. the rates curve; 2. the names and their single-name
//! spreads; 3. first to default between the widest name and the sum; 4. each
//! later default cheaper; 5. more correlation, cheaper first default; 6.
//! buyer, seller, par and a contract-term correlation; 7. the double-t copula;
//! 8. correlation, recovery and credit risk.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The four fictional names, their hazards, the recovery and the
//! basket correlation are made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example credit-nth_to_default

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{CORRELATION, CS01, RECOVERY01};
use helixrs::{
    AnyInstrument, Book, CreditCurveId, CreditDefaultSwap, Currency, DayCountFraction, FlatHazard,
    MarketContext, NthToDefaultSwap, Records, Survival, cds_standard, report_records,
};

// Made-up data for illustration, not a market record. Four fictional
// investment-grade names on flat hazards with 40% recovery, and the basket's
// default correlation as the desk marks it, under the key "BIRDS".
const NAMES: [(&str, f64); 4] = [
    ("ORIOLE", 0.018),
    ("PELICAN", 0.014),
    ("QUILLON", 0.011),
    ("ROSEWAY", 0.008),
];
const RECOVERY: f64 = 0.40;
const CORRELATION_MARK: f64 = 0.30;
const KEY: &str = "BIRDS";
const NOTIONAL: f64 = 15_000_000.0;
const SPREAD: f64 = 0.0300;

/// How a basket reads its correlation: the market's under `KEY`, or a stated one.
#[derive(Clone, Copy)]
enum Rho {
    Market,
    Stated(f64),
}

/// The rates with every name's curve and the basket correlation `rho`.
fn correlated(rates: &MarketContext, rho: f64) -> Result<MarketContext> {
    let mut market = rates.clone();
    for (name, hazard) in NAMES {
        let curve = Survival::FlatHazard(FlatHazard::new(
            MARKET_DATE,
            hazard,
            DayCountFraction::Act365Fixed,
        )?);
        market = market.with_credit_curve(
            format!("{name}/SeniorUnSec/XR14/USD").parse()?,
            curve,
            Some(RECOVERY),
        );
    }
    Ok(market.with_basket_correlation(KEY, rho)?)
}

/// Five years of nth-to-default protection on the four names.
fn basket(n: usize, spread: f64, rho: Rho, buys: bool) -> Result<NthToDefaultSwap> {
    let usd: Currency = Currency::USD;
    let entities = NAMES
        .iter()
        .map(|(name, _)| Ok(format!("{name}/SeniorUnSec/XR14/USD").parse::<CreditCurveId>()?))
        .collect::<Result<Vec<_>>>()?;
    let stated = match rho {
        Rho::Market => 0.0,
        Rho::Stated(rho) => rho,
    };
    let swap = NthToDefaultSwap::standard(
        &cds_standard(),
        MARKET_DATE,
        entities,
        n,
        usd,
        5,
        NOTIONAL,
        spread,
        stated,
        buys,
    )?;
    Ok(match rho {
        Rho::Market => swap.on_market_correlation(KEY),
        Rho::Stated(_) => swap,
    })
}

fn wrap(swap: NthToDefaultSwap) -> AnyInstrument {
    AnyInstrument::from(swap)
}

fn first_to_default(market: &MarketContext) -> Result<f64> {
    Ok(wrap(basket(1, SPREAD, Rho::Market, true)?).par_spread(market)?)
}

/// Every value the report holds under `measure`.
fn rows(report: &Records, measure: &str) -> Vec<f64> {
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    (0..report.len())
        .filter(|&i| measures[i] == measure)
        .map(|i| values[i])
        .collect()
}

// --- 1. Mark the rates curve ---------------------------------------------------
// Premium and default payments discount on USD SOFR OIS.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The names and their single-name spreads ---------------------------------
// Each name's survival curve under its identity, as for a single-name CDS, and
// the basket's correlation under a key. The single-name par spreads are the
// yardstick: each sits near its hazard x (1 - recovery).
fn the_names(rates: &MarketContext) -> Result<(MarketContext, Vec<f64>)> {
    let usd: Currency = Currency::USD;
    let market = correlated(rates, CORRELATION_MARK)?;
    let mut singles = Vec::new();
    for (name, _) in NAMES {
        let cds = CreditDefaultSwap::standard(&cds_standard(), MARKET_DATE, name, usd, 5, 1.0)
            .with_coupon(0.0100)
            .build()
            .expect("a standard contract");
        let spread = AnyInstrument::Cds(cds).par_spread(&market)?;
        println!("  {name:<8} single-name 5Y {:7.2}bp", spread * 1e4);
        singles.push(spread);
    }
    Ok((market, singles))
}

// --- 3. First to default ---------------------------------------------------------
// The first default is at least as likely as the riskiest name's own, so the
// first-to-default spread is wider than the widest single name; it is at most
// the chance that any of them defaults, so narrower than the sum of all four,
// which is what four separate contracts would cost.
fn first(market: &MarketContext, singles: &[f64]) -> Result<f64> {
    let first = first_to_default(market)?;
    println!("first to default {:.2}bp", first * 1e4);
    let widest = singles.iter().copied().fold(f64::MIN, f64::max);
    assert!(widest < first && first < singles.iter().sum::<f64>());
    Ok(first)
}

// --- 4. Later defaults --------------------------------------------------------------
// A second default needs a first, a third needs two: each later trigger is
// less likely, so each is cheaper than the one before.
fn later_defaults(market: &MarketContext, first: f64) -> Result<()> {
    let nth = (1..=NAMES.len())
        .map(|n| Ok(wrap(basket(n, SPREAD, Rho::Market, true)?).par_spread(market)?))
        .collect::<Result<Vec<f64>>>()?;
    println!(
        "nth to default: {:?}",
        nth.iter()
            .map(|s| format!("{:.2}bp", s * 1e4))
            .collect::<Vec<_>>()
    );
    assert_eq!(nth[0], first);
    assert!(
        nth.windows(2).all(|w| w[0] > w[1] && w[1] > 0.0),
        "each later default is cheaper"
    );
    Ok(())
}

// --- 5. Correlation -------------------------------------------------------------------
// With independent defaults the first to default is close to the sum of the
// names. The more correlated they are, the more they default together or not
// at all: the chance of at least one default falls towards the riskiest
// name's own, and the first-to-default spread with it.
fn by_correlation(rates: &MarketContext) -> Result<()> {
    let mut spreads = Vec::new();
    for rho in [0.0, 0.3, 0.6, 0.9] {
        let spread = first_to_default(&correlated(rates, rho)?)?;
        println!(
            "  correlation {rho:.1}: first to default {:.2}bp",
            spread * 1e4
        );
        spreads.push(spread);
    }
    assert!(
        spreads.windows(2).all(|w| w[0] > w[1]),
        "more correlation, cheaper first default"
    );
    Ok(())
}

// --- 6. Buyer, seller and par -------------------------------------------------------------
// At 300bp running the buyer pays more than the first default's par spread, so
// its contract has a negative value; the seller holds the opposite, and a
// basket struck at par is worth nothing. A correlation written into the
// contract at the same 30% gives the same value as the market's.
fn sides(market: &MarketContext, first: f64) -> Result<f64> {
    let buyer = wrap(basket(1, SPREAD, Rho::Market, true)?).npv(market)?;
    let seller = wrap(basket(1, SPREAD, Rho::Market, false)?).npv(market)?;
    let at_par = wrap(basket(1, first, Rho::Market, true)?).npv(market)?;
    let stated = wrap(basket(1, SPREAD, Rho::Stated(CORRELATION_MARK), true)?).npv(market)?;
    println!(
        "buyer {buyer:.2}  seller {seller:.2}  at par {at_par:.2e}  contract correlation {stated:.2}"
    );
    assert_eq!(buyer < 0.0, first < SPREAD);
    assert!(seller == -buyer && at_par.abs() < 1e-6);
    assert!((stated - buyer).abs() < 1e-6);
    Ok(buyer)
}

// --- 7. The copula ------------------------------------------------------------------------
// The double-t copula, four degrees of freedom on the factor and on each name,
// puts more weight on joint defaults in the tails than the Gaussian at the same
// correlation, so the first default's spread moves.
fn copula(market: &MarketContext, first: f64) -> Result<()> {
    let student =
        wrap(basket(1, SPREAD, Rho::Market, true)?.with_student_t(4.0, 4.0)?).par_spread(market)?;
    println!(
        "first to default: Gaussian {:.2}bp, double-t(4) {:.2}bp",
        first * 1e4,
        student * 1e4
    );
    assert!((student - first).abs() > 1e-5);
    Ok(())
}

// --- 8. Risk ------------------------------------------------------------------------------
// The first-to-default buyer is short correlation: one point more loses money,
// and a one-point move of the market's correlation agrees. Recovery risk comes
// one row per name (a higher recovery pays less on default), and the buyer is
// long credit protection (positive CS01). A correlation stated in the
// contract cannot move, so it has no risk row.
fn risk(rates: &MarketContext, market: &MarketContext, buyer: f64) -> Result<()> {
    let close = MARKET_DATE;
    let ftd = wrap(basket(1, SPREAD, Rho::Market, true)?);
    let book = Book::new()
        .add("BIRDS-FTD", ftd.clone(), 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[CORRELATION, RECOVERY01, CS01], close)?);
    println!("{report}");
    let (correlation, recoveries, cs01) = (
        rows(&report, "CORRELATION")[0],
        rows(&report, "RECOVERY01"),
        rows(&report, "CS01")[0],
    );
    let bumped = ftd.npv(&correlated(rates, CORRELATION_MARK + 0.01)?)? - buyer;
    println!("correlation {correlation:.2} per point, one point by hand {bumped:.2}");
    assert!(correlation < 0.0 && (bumped - correlation).abs() < 0.02 * correlation.abs());
    assert!(recoveries.len() == NAMES.len() && recoveries.iter().all(|v| *v < 0.0) && cs01 > 0.0);
    let fixed = wrap(basket(1, SPREAD, Rho::Stated(CORRELATION_MARK), true)?);
    let fixed_book = Book::new()
        .add("BIRDS-FTD-FIXED", fixed, 1.0)
        .attach_market(market.clone());
    let fixed_rows = report_records(&fixed_book.report(&[CORRELATION, CS01], close)?);
    assert!(
        rows(&fixed_rows, "CORRELATION").is_empty(),
        "a contract-term correlation carries no risk row"
    );
    Ok(())
}

fn main() -> Result<()> {
    let rates = mark_the_rates()?;
    let (market, singles) = the_names(&rates)?;
    let first = first(&market, &singles)?;
    later_defaults(&market, first)?;
    by_correlation(&rates)?;
    let buyer = sides(&market, first)?;
    copula(&market, first)?;
    risk(&rates, &market, buyer)
}
