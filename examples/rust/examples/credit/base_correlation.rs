//! Base correlation from tranche quotes, and the index skew, in six steps — the
//! Rust twin of `examples/python/credit/base_correlation.py`, step for step on
//! the same verbs.
//!
//! What it is: index tranches are quoted in price, an upfront paid for
//! protection on each slice of the pool's losses. Base correlation turns those
//! prices into one comparable number per detachment point: the correlation at
//! which the 0-to-detachment tranche reprices. Solved from the bottom up, the
//! numbers form the correlation skew, off which any other slice of the same
//! pool, a bespoke tranche, is priced. The index skew is the companion
//! adjustment: the scaling of the constituents' own curves that makes them add
//! up to the index's quote.
//!
//! Convention: CDX.NA.IG tranches attach and detach at 0-3-7-15%. Equity pays
//! 500bp running and the rest 100bp, quarterly on the IMM dates (Act/360); the
//! quote is the upfront the protection buyer pays, in per cent of the
//! tranche's notional (negative when the buyer receives it). Defaults are
//! correlated by a one-factor Gaussian copula in the large-pool limit. A
//! mezzanine tranche is the difference of two base tranches, each at its own
//! detachment's correlation, read linearly between the solved pillars and flat
//! beyond them. The index skew is one hazard multiplier per index maturity,
//! applied to every constituent's curve.
//!
//! What it shows: 1. the rates curve and the index curve; 2. tranche quotes,
//! and the base correlation calibrated to them; 3. every quoted tranche
//! reprices to its quote; 4. a bespoke 5-8% tranche priced between the
//! pillars; 5. expected loss: correlation moves loss between tranches, never
//! the total; 6. the index skew: constituents scaled to add up to the index.
//!
//! Limitations: the 15-100% super senior is not a calibration quote: the whole
//! pool's loss does not depend on correlation, so no correlation at 100% is
//! implied by it; its price follows from the three below it.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The index hazard, recovery, tranche upfronts, pool notional
//! and the five constituents with their hazards are made-up data for
//! illustration, not a market record; the constituents are fictional, a toy
//! stand-in for the 125 names of the real index.
//!
//! Run:  cargo run -p helixio-examples --example credit-base_correlation

use helixrs::Currency;
use helixrs::Result;
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::{
    AnyInstrument, BaseCorrelation, CdoTranche, Copula, CreditCurveId, CreditIndexFamily,
    CreditIndexId, CreditIndexTemplate, DayCountFraction, FlatHazard, IndexCreditDefaultSwap,
    MarketContext, ReferenceEntity, Survival, SurvivalProbability, Tolerance,
    calibrate_base_correlation, expected_tranche_loss, index_intrinsic, index_skew,
};

// Made-up data for illustration, not a market record. The index curve as a
// flat hazard with 40% recovery; one quote per standard tranche as (attach,
// detach, running coupon, upfront); a 50 million pool; and five fictional
// constituents of equal weight whose hazards average a little under the
// index's own.
const FAMILY: &str = "CDX.NA.IG";
const HAZARD: f64 = 0.0095;
const RECOVERY: f64 = 0.40;
const QUOTES: [(f64, f64, f64, f64); 3] = [
    (0.00, 0.03, 0.0500, 0.3000),
    (0.03, 0.07, 0.0100, 0.0700),
    (0.07, 0.15, 0.0100, -0.0075),
];
const POOL: f64 = 50_000_000.0;
const BESPOKE: (f64, f64) = (0.05, 0.08);
const CONSTITUENTS: [(&str, f64); 5] = [
    ("ALDERWOOD", 0.0055),
    ("BRAMBLE", 0.0075),
    ("CEDARLINE", 0.0090),
    ("DUNMORE", 0.0105),
    ("EASTFIELD", 0.0125),
];
const WEIGHT: f64 = 0.2;
const NOTIONAL: f64 = 25_000_000.0;

/// The index family and its on-the-run series, which every contract here is on.
struct Index {
    family: CreditIndexTemplate,
    series: u32,
}

impl Index {
    fn identity(&self) -> String {
        format!("{FAMILY}.{}v1", self.series)
    }

    /// Five years of protection on the attach-detach slice of the pool.
    fn tranche(&self, attach: f64, detach: f64, spread: f64, upfront: f64) -> Result<CdoTranche> {
        Ok(CdoTranche::standard(
            &self.family,
            MARKET_DATE,
            self.series,
            5,
            POOL,
            attach,
            detach,
            spread,
            true,
        )?
        .with_upfront(upfront))
    }
}

fn flat(hazard: f64) -> Result<Arc<Survival>> {
    Ok(Arc::new(Survival::FlatHazard(FlatHazard::new(
        MARKET_DATE,
        hazard,
        DayCountFraction::Act365Fixed,
    )?)))
}

fn npv(tranche: CdoTranche, market: &MarketContext) -> Result<f64> {
    Ok(AnyInstrument::from(tranche).npv(market)?)
}

fn par(tranche: CdoTranche, market: &MarketContext) -> Result<f64> {
    Ok(AnyInstrument::from(tranche).par_spread(market)?)
}

fn wrap(index: &IndexCreditDefaultSwap) -> AnyInstrument {
    AnyInstrument::from(index.clone())
}

// --- 1. Mark the rates curve and the index curve ----------------------------------
// Tranche premium and loss payments discount on USD SOFR OIS. The pool's names
// default, on average, at the index curve's hazard, pinned under the series'
// identity; what the market does not yet hold is how together they default.
fn mark_the_market(index: &Index, index_curve: &Arc<Survival>) -> Result<MarketContext> {
    let credit: CreditCurveId = index.identity().parse()?;
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_credit_curve(credit, index_curve.clone(), Some(RECOVERY));
    println!(
        "{}: hazard {:.2}%, recovery {:.0}%",
        index.identity(),
        HAZARD * 100.0,
        RECOVERY * 100.0
    );
    let refused = npv(index.tranche(0.00, 0.03, 0.0500, 0.0)?, &market)
        .expect_err("a tranche needs a base correlation");
    println!("no skew yet: {refused}");
    Ok(market)
}

// --- 2. Calibrate base correlation to the tranche quotes ---------------------------
// Each quote is a tranche carrying its coupon and upfront, worth nothing at
// the right correlation. Equity fixes the 3% correlation alone; 3-7% is the
// 0-7% tranche less the equity just solved, so it fixes the 7% correlation;
// and so on up. The correlations rise with detachment: the skew. One flat
// correlation cannot match all three prices, because the market pays more for
// senior protection than a Gaussian copula at the equity's correlation would.
fn calibrate(
    index: &Index,
    index_curve: &Survival,
    market: &MarketContext,
) -> Result<(BaseCorrelation, Vec<f64>)> {
    let quoted = QUOTES
        .iter()
        .map(|&(a, d, coupon, upfront)| index.tranche(a, d, coupon, upfront))
        .collect::<Result<Vec<_>>>()?;
    let (discount, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let calibrated = calibrate_base_correlation(
        &discount,
        index_curve,
        Some(RECOVERY),
        &quoted,
        Tolerance::default(),
    )?;
    let skew = calibrated.curve;
    let rhos: Vec<f64> = QUOTES.iter().map(|q| skew.correlation(q.1)).collect();
    for (&(attach, detach, coupon, upfront), rho) in QUOTES.iter().zip(&rhos) {
        println!(
            "  {:2.0}%-{:2.0}%  {:.0}bp + {:.2}% upfront  correlation at {:.0}%: {rho:.4}",
            attach * 100.0,
            detach * 100.0,
            coupon * 1e4,
            upfront * 100.0,
            detach * 100.0
        );
    }
    assert!(
        rhos[0] > 0.0 && rhos[2] < 1.0 && rhos.windows(2).all(|w| w[0] < w[1]),
        "the skew rises with detachment"
    );
    Ok((skew, rhos))
}

// --- 3. Reprice the quotes on the calibrated market ---------------------------------
// The skew is pinned under the series' identity, where a tranche on this
// series finds it. The round trip: each quoted tranche is worth nothing, and
// the upfront that makes its coupon fair, the value of the same tranche with
// no upfront over its notional, is the quote.
fn reprice(
    index: &Index,
    market: MarketContext,
    skew: &BaseCorrelation,
    rhos: &[f64],
) -> Result<MarketContext> {
    let id: CreditIndexId = index.identity().parse()?;
    let market = market.with_base_correlation(id.clone(), Arc::new(skew.clone()));
    let held = market.base_correlation(&id).expect("the skew just pinned");
    assert_eq!(held.correlation(0.07), rhos[1]);
    for &(attach, detach, coupon, upfront) in &QUOTES {
        let fair =
            npv(index.tranche(attach, detach, coupon, 0.0)?, &market)? / (POOL * (detach - attach));
        println!(
            "  {:2.0}%-{:2.0}%  quoted {:.4}%  repriced {:.4}%",
            attach * 100.0,
            detach * 100.0,
            upfront * 100.0,
            fair * 100.0
        );
        let contract = npv(index.tranche(attach, detach, coupon, upfront)?, &market)?;
        assert!((fair - upfront).abs() < 1e-9 && contract.abs() < 1e-6 * POOL);
    }
    Ok(market)
}

// --- 4. A bespoke tranche between the pillars ----------------------------------------
// A 5-8% tranche is not quoted. It is the 0-8% base tranche less the 0-5%,
// each at a correlation read off the skew between pillars. It sits inside the
// 3-15% band, so its par spread lies between those of the two quoted
// tranches it straddles.
fn bespoke(
    index: &Index,
    market: &MarketContext,
    skew: &BaseCorrelation,
    rhos: &[f64],
) -> Result<()> {
    let (low, high) = BESPOKE;
    let pars = [(0.03, 0.07), BESPOKE, (0.07, 0.15)]
        .iter()
        .map(|&(a, d)| par(index.tranche(a, d, 0.0100, 0.0)?, market))
        .collect::<Result<Vec<f64>>>()?;
    println!(
        "correlation at {:.0}% {:.4}, at {:.0}% {:.4}",
        low * 100.0,
        skew.correlation(low),
        high * 100.0,
        skew.correlation(high)
    );
    println!(
        "par spreads: 3-7% {:.2}bp, 5-8% {:.2}bp, 7-15% {:.2}bp",
        pars[0] * 1e4,
        pars[1] * 1e4,
        pars[2] * 1e4
    );
    assert!(rhos[0] < skew.correlation(low) && skew.correlation(low) < rhos[1]);
    assert!(rhos[1] < skew.correlation(high) && skew.correlation(high) < rhos[2]);
    assert!(pars[0] > pars[1] && pars[1] > pars[2] && pars[2] > 0.0);
    Ok(())
}

// --- 5. Expected loss across the capital structure -----------------------------------
// At maturity the pool's expected loss is the default probability times the
// loss given default, whatever the correlation. Correlation only decides who
// bears it: each tranche's share is the difference of two base tranches'
// expected losses. The four shares add up to the pool's, and the bespoke
// tranche's loss per unit of thickness lies between its neighbours'.
fn expected_loss(index: &Index, index_curve: &Survival, skew: &BaseCorrelation) -> Result<()> {
    let maturity = index.family.series_maturity(index.series, 5);
    let pd = 1.0 - index_curve.view::<f64>().survival_probability(maturity)?;
    let lgd = 1.0 - RECOVERY;
    // The expected loss of the 0-to-detach tranche, as a fraction of the pool.
    let base_loss = |detach: f64| {
        if detach > 0.0 {
            let rho = skew.correlation(detach);
            expected_tranche_loss(pd, lgd, 0.0, detach, rho, Copula::Gaussian)
        } else {
            0.0
        }
    };
    let shares: Vec<f64> = [(0.00, 0.03), (0.03, 0.07), (0.07, 0.15), (0.15, 1.00)]
        .iter()
        .map(|&(a, d)| base_loss(d) - base_loss(a))
        .collect();
    let (low, high) = BESPOKE;
    let bespoke = (base_loss(high) - base_loss(low)) / (high - low);
    let total: f64 = shares.iter().sum();
    println!(
        "to {maturity}: default probability {:.4}%, pool expected loss {:.4}%",
        pd * 100.0,
        pd * lgd * 100.0
    );
    println!(
        "  shares of the pool: {:.4}%, {:.4}%, {:.4}%, {:.4}%; sum {:.4}%",
        shares[0] * 100.0,
        shares[1] * 100.0,
        shares[2] * 100.0,
        shares[3] * 100.0,
        total * 100.0
    );
    println!(
        "  5-8% loses {:.2}% of its notional; 3-7% {:.2}%, 7-15% {:.2}%",
        bespoke * 100.0,
        shares[1] / 0.04 * 100.0,
        shares[2] / 0.08 * 100.0
    );
    assert!(
        (total - pd * lgd).abs() < 1e-9,
        "correlation moves loss around, it does not create it"
    );
    assert!(shares[1] / 0.04 > bespoke && bespoke > shares[2] / 0.08);
    Ok(())
}

// --- 6. The index skew ----------------------------------------------------------------
// The index trades on its own quote, and the constituents' single-name curves
// need not add up to it: here they are tighter on average, so the replicating
// portfolio's value (the intrinsic) is less protection than the index's. The
// index skew is the hazard multiplier, one per index maturity, that scales
// every constituent until intrinsic equals the index. Factors above one say
// the index trades wide of its names, a positive basis. On the adjusted curves
// the pool reprices the index at every maturity.
fn the_index_skew(index: &Index, mut market: MarketContext) -> Result<()> {
    let mut weights = Vec::new();
    for (name, hazard) in CONSTITUENTS {
        let credit: CreditCurveId = format!("{name}/SeniorUnSec/XR14/USD").parse()?;
        market = market.with_credit_curve(credit, flat(hazard)?, Some(RECOVERY));
        weights.push((
            format!("{name}/SeniorUnSec/XR14").parse::<ReferenceEntity>()?,
            WEIGHT,
        ));
    }
    let indices: Vec<IndexCreditDefaultSwap> = [3, 5, 7]
        .into_iter()
        .map(|years| {
            IndexCreditDefaultSwap::standard(
                &index.family,
                MARKET_DATE,
                index.series,
                years,
                NOTIONAL,
                true,
            )
            .with_version(1)
        })
        .collect();
    let skew = index_skew(&indices, &weights, &market)?;
    let adjusted = skew.adjusted_market(&market, &weights)?;
    for (contract, (pillar, factor)) in indices.iter().zip(&skew.segments) {
        let before = index_intrinsic(contract, &weights, &market)?;
        let after = index_intrinsic(contract, &weights, &adjusted)?.value;
        let value = wrap(contract).npv(&market)?;
        let basis = wrap(contract).par_spread(&market)? - before.spread;
        println!(
            "  to {pillar}: factor {factor:.4}, basis {:+.2}bp, index {value:.2}, intrinsic {:.2} -> {after:.2}",
            basis * 1e4,
            before.value
        );
        assert!(*factor > 1.0 && basis > 0.0 && before.value < value);
        assert!((after - value).abs() < 1e-3);
    }
    Ok(())
}

fn main() -> Result<()> {
    let family = FAMILY.parse::<CreditIndexFamily>()?.template();
    let series = family.on_the_run(MARKET_DATE);
    let index = Index { family, series };
    let index_curve = flat(HAZARD)?;
    let market = mark_the_market(&index, &index_curve)?;
    let (skew, rhos) = calibrate(&index, &index_curve, &market)?;
    let market = reprice(&index, market, &skew, &rhos)?;
    bespoke(&index, &market, &skew, &rhos)?;
    expected_loss(&index, &index_curve, &skew)?;
    the_index_skew(&index, market)
}
