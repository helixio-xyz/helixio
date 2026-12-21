//! A synthetic CDO tranche on a credit index, in eight steps — the Rust twin of
//! `examples/python/credit/cdo_tranche.py`, step for step on the same verbs.
//!
//! What it is: a tranche slices an index pool's default losses by seniority.
//! Protection on the 0-3% equity tranche pays the first 3% of pool losses, the
//! 3-7% mezzanine the next 4%, and so on up to the super senior. Tranches are
//! how the market trades default correlation: how likely names are to default
//! together, which decides where pool losses land in the capital structure.
//!
//! Convention: standard tranches reference the on-the-run index pool, keyed
//! FAMILY.SERIESvVERSION, with the index's maturity and quarterly IMM premium
//! dates (Act/360). Defaults are correlated by a one-factor Gaussian copula in
//! the large-pool limit, each tranche read off a base-correlation skew by
//! detachment. A credit event erodes tranches from the bottom by the loss and
//! writes them down from the top by the recovery, the remaining tranche
//! restated on the surviving pool.
//!
//! What it shows: 1. the rates curve; 2. the index curve and the skew; 3. the
//! capital structure; 4. buyer, seller and par; 5. the copula; 6. a finite
//! pool; 7. a credit event; 8. correlation and credit risk.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The index hazard, recovery, skew, pool notional and credit
//! event are made-up data for illustration, not a market record; the defaulted
//! name is fictional.
//!
//! Run:  cargo run -p helixio-examples --example credit-cdo_tranche

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::trading::presets::{CORRELATION, CS01, RECOVERY01};
use helixrs::{
    AnyInstrument, BaseCorrelation, Book, CdoTranche, CreditCurveId, CreditEvent,
    CreditIndexFamily, CreditIndexId, CreditIndexTemplate, Currency, DayCountFraction, FlatHazard,
    MarketContext, Survival, report_records,
};

// Made-up data for illustration, not a market record. The index curve as a
// flat hazard with 40% recovery, the base-correlation skew by detachment, a
// 50 million pool, and a default of one 0.8% name settled at a 30% auction
// recovery.
const FAMILY: &str = "CDX.NA.IG";
const HAZARD: f64 = 0.0095;
const RECOVERY: f64 = 0.40;
const SKEW: [(f64, f64); 4] = [(0.03, 0.32), (0.07, 0.41), (0.15, 0.52), (1.00, 0.70)];
const POOL: f64 = 50_000_000.0;
const STRUCTURE: [(f64, f64); 4] = [(0.00, 0.03), (0.03, 0.07), (0.07, 0.15), (0.15, 1.00)];
const DEFAULTED: &str = "DUNMORE";
const WEIGHT: f64 = 0.008;
const AUCTION: f64 = 0.30;
const EVENT: Date = date(2026, 11, 18);

/// The index family and its on-the-run series, which every tranche here is on.
struct Index {
    family: CreditIndexTemplate,
    series: u32,
}

impl Index {
    fn identity(&self) -> String {
        format!("{FAMILY}.{}v1", self.series)
    }

    /// Five years of protection on the attach-detach slice of the pool.
    fn tranche(&self, attach: f64, detach: f64, spread: f64, buys: bool) -> Result<CdoTranche> {
        let close = MARKET_DATE;
        Ok(CdoTranche::standard(
            &self.family,
            close,
            self.series,
            5,
            POOL,
            attach,
            detach,
            spread,
            buys,
        )?)
    }

    /// The rates with the index curve and the skew, every node moved by `shift`.
    fn correlated(&self, rates: &MarketContext, shift: f64) -> Result<MarketContext> {
        let skew: Vec<(f64, f64)> = SKEW.iter().map(|&(d, rho)| (d, rho + shift)).collect();
        let credit: CreditCurveId = self.identity().parse()?;
        let index: CreditIndexId = self.identity().parse()?;
        let curve = Survival::FlatHazard(FlatHazard::new(
            MARKET_DATE,
            HAZARD,
            DayCountFraction::Act365Fixed,
        )?);
        Ok(rates
            .clone()
            .with_credit_curve(credit, curve, Some(RECOVERY))
            .with_base_correlation(index, Arc::new(BaseCorrelation::new(&skew)?)))
    }
}

fn wrap(tranche: CdoTranche) -> AnyInstrument {
    AnyInstrument::from(tranche)
}

fn par(tranche: CdoTranche, market: &MarketContext) -> Result<f64> {
    Ok(wrap(tranche).par_spread(market)?)
}

// --- 1. Mark the rates curve ---------------------------------------------------
// Tranche premium and loss payments discount on USD SOFR OIS.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The index curve and the skew ----------------------------------------------
// The pool's names default, on average, at the index curve's hazard; the skew
// says how together. Both are pinned under the series' identity, so a tranche
// on this series finds them.
fn index_and_skew(index: &Index, rates: &MarketContext) -> Result<MarketContext> {
    let market = index.correlated(rates, 0.0)?;
    println!(
        "{}: hazard {:.2}%, recovery {:.0}%, skew {SKEW:?}",
        index.identity(),
        HAZARD * 100.0,
        RECOVERY * 100.0
    );
    Ok(market)
}

// --- 3. The capital structure -------------------------------------------------------
// Each tranche's par spread is the running spread at which its premium pays
// for its expected loss. Losses hit the bottom first, so equity is the widest
// by far and each more senior tranche tighter than the one below it.
fn capital_structure(index: &Index, market: &MarketContext) -> Result<Vec<f64>> {
    let pars = STRUCTURE
        .iter()
        .map(|&(a, d)| par(index.tranche(a, d, 0.0100, true)?, market))
        .collect::<Result<Vec<f64>>>()?;
    for ((a, d), p) in STRUCTURE.iter().zip(&pars) {
        println!(
            "  {:3.0}%-{:3.0}%  par spread {:9.2}bp",
            a * 100.0,
            d * 100.0,
            p * 1e4
        );
    }
    assert!(
        pars.windows(2).all(|w| w[0] > w[1] && w[1] > 0.0),
        "the more senior, the tighter"
    );
    Ok(pars)
}

// --- 4. Buyer, seller and par -------------------------------------------------------
// The protection seller holds the buyer's value with the sign turned; a
// tranche struck at its par spread is worth nothing. Equity at 100bp running
// pays far less than its risk, so the buyer's contract is worth a lot: in
// practice the equity tranche trades with an upfront.
fn buyer_seller_par(index: &Index, market: &MarketContext, equity_par: f64) -> Result<()> {
    let buyer = wrap(index.tranche(0.00, 0.03, 0.0100, true)?).npv(market)?;
    let seller = wrap(index.tranche(0.00, 0.03, 0.0100, false)?).npv(market)?;
    let at_par = wrap(index.tranche(0.00, 0.03, equity_par, true)?).npv(market)?;
    println!("equity at 100bp: buyer {buyer:.2}  seller {seller:.2}  at par {at_par:.2e}");
    assert_eq!(seller, -buyer);
    assert!(at_par.abs() < 1e-6);
    Ok(())
}

// --- 5. The copula ----------------------------------------------------------------------
// The double-t copula, four degrees of freedom on the common factor and on
// each name, has fatter tails than the Gaussian: more weight on many names
// defaulting together. The equity tranche's spread moves with it.
fn copula(index: &Index, market: &MarketContext, equity_par: f64) -> Result<()> {
    let student = par(
        index
            .tranche(0.00, 0.03, 0.0100, true)?
            .with_student_t(4.0, 4.0)?,
        market,
    )?;
    println!(
        "equity par: Gaussian {:.2}bp, double-t(4) {:.2}bp",
        equity_par * 1e4,
        student * 1e4
    );
    assert!(
        (student - equity_par).abs() > 1e-4,
        "the copula moves the equity spread"
    );
    Ok(())
}

// --- 6. A finite pool --------------------------------------------------------------------
// The large-pool limit treats the pool as infinitely many small names. With a
// stated number of identical names the count of defaults is binomial given the
// factor; the more names, the closer the limit. A pool of no names is refused.
fn finite_pool(index: &Index, market: &MarketContext, equity_par: f64) -> Result<()> {
    let small = par(
        index.tranche(0.00, 0.03, 0.0100, true)?.with_names(125)?,
        market,
    )?;
    let large = par(
        index
            .tranche(0.00, 0.03, 0.0100, true)?
            .with_names(10_000)?,
        market,
    )?;
    println!(
        "equity par: 125 names {:.2}bp, 10,000 names {:.2}bp, limit {:.2}bp",
        small * 1e4,
        large * 1e4,
        equity_par * 1e4
    );
    assert!((large - equity_par).abs() < (small - equity_par).abs());
    let refused = index
        .tranche(0.00, 0.03, 0.0100, true)?
        .with_names(0)
        .expect_err("a pool of no names");
    println!("no names: {refused}");
    Ok(())
}

// --- 7. A credit event --------------------------------------------------------------------
// Dunmore, 0.8% of the pool, defaults and recovers 30%. The pool loses 0.8% x
// 70% = 0.56%, which the equity tranche absorbs from the bottom: its buyer is
// paid that loss, and its detachment, restated on the 99.2% of the pool that
// survives, falls. The 30% recovered is written off the top of the capital
// structure, so the super senior shrinks and pays no loss.
fn credit_event(index: &Index) -> Result<()> {
    let event = CreditEvent {
        entity: DEFAULTED.to_owned(),
        weight: WEIGHT,
        auction_recovery: AUCTION,
        event_date: EVENT,
    };
    let loss = WEIGHT * (1.0 - AUCTION);
    let (_, eroded) = index
        .tranche(0.00, 0.03, 0.0100, true)?
        .after_credit_event(&event)?;
    let (_, topped) = index
        .tranche(0.15, 1.00, 0.0100, true)?
        .after_credit_event(&event)?;
    println!("{eroded:?}");
    println!("{topped:?}");
    assert!((eroded.protection - POOL * loss).abs() < 1e-6);
    assert!(
        (eroded.detach - (0.03 - loss) / (1.0 - WEIGHT)).abs() < 1e-12 && eroded.write_down == 0.0
    );
    assert!(topped.protection == 0.0 && (topped.write_down - POOL * WEIGHT * AUCTION).abs() < 1e-6);
    Ok(())
}

// --- 8. Correlation and credit risk ---------------------------------------------------------
// More correlation means names default together or not at all: the chance of
// a small loss falls, so equity's expected loss falls and its protection is
// worth less. The equity buyer is short correlation, its risk on the 3%
// detachment's node; moving the whole skew one point agrees. It is long
// credit protection (positive CS01) and loses when recovery rises.
fn correlation_risk(index: &Index, rates: &MarketContext, market: &MarketContext) -> Result<()> {
    let trade = index.tranche(0.00, 0.03, 0.0100, true)?;
    let (delta, gamma) = trade.parallel_correlation_risk(market)?;
    let equity = wrap(trade);
    let book = Book::new()
        .add("CDX-0-3-BUY", equity.clone(), 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[CORRELATION, CS01, RECOVERY01], MARKET_DATE)?);
    println!("{report}");
    let (measures, labels, values) = (
        report["measure"].text().expect("text"),
        report["label"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let read = |name: &str| {
        (0..report.len())
            .find(|&i| measures[i] == name)
            .map(|i| values[i])
            .expect("a row")
    };
    let correlation: Vec<usize> = (0..report.len())
        .filter(|&i| measures[i] == "CORRELATION")
        .collect();
    let total: f64 = correlation.iter().map(|&i| values[i]).sum();
    let bumped = equity.npv(&index.correlated(rates, 0.01)?)? - equity.npv(market)?;
    println!("correlation risk {total:.2} per point, one point by hand {bumped:.2}");
    assert!(total < 0.0 && read("CS01") > 0.0 && read("RECOVERY01") < 0.0);
    assert!(
        correlation.iter().all(|&i| labels[i].ends_with("3%")),
        "on the equity detachment's node"
    );
    assert!((bumped - total).abs() < 0.02 * total.abs());
    assert!((delta * 0.01 - total).abs() < 1e-8 * total.abs());
    println!("parallel gamma {:.2} per point squared", gamma * 0.0001);
    Ok(())
}

fn main() -> Result<()> {
    let family = FAMILY.parse::<CreditIndexFamily>()?.template();
    let series = family.on_the_run(MARKET_DATE);
    let index = Index { family, series };
    let rates = mark_the_rates()?;
    let market = index_and_skew(&index, &rates)?;
    let pars = capital_structure(&index, &market)?;
    buyer_seller_par(&index, &market, pars[0])?;
    copula(&index, &market, pars[0])?;
    finite_pool(&index, &market, pars[0])?;
    credit_event(&index)?;
    correlation_risk(&index, &rates, &market)
}
