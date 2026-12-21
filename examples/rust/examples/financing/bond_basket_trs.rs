//! A total return swap on a basket of bonds: three bonds, one funding leg, in
//! seven steps — the Rust twin of
//! `examples/python/financing/bond_basket_trs.py`, step for step on the same
//! verbs.
//!
//! What it is: a total return swap on a basket pays its receiver everything a
//! portfolio of bonds earns, coupons and price changes, against one funding
//! leg on the cash the portfolio would have cost. A fund takes a whole bond
//! portfolio synthetically in a single trade; the dealer who holds the bonds
//! earns the funding and hedges by repoing each bond out, some as general
//! collateral (GC) and some "special", in demand and so cheaper to finance.
//!
//! Convention: a constituent is a bond, a weight and a starting clean price.
//! The weight is face of that bond per unit of the package notional, so 0.5
//! on 10 million is 5 million face. Each reset period the receiver is paid
//! the weighted sum of the bonds' clean price changes plus the coupons paid,
//! each bond carried forward on its own repo curve, and pays funding on
//! notional x the weighted opening dirty price / 100, Act/360. No funding index is
//! named here, so funding projects off the USD discount curve (SOFR) plus the
//! margin.
//!
//! What it shows: 1. the rates curve; 2. two repo curves, GC and a special
//! under it; 3. the basket swap, one funding leg on the weighted starting
//! price; 4. its value is the weighted sum of the single-bond swaps; 5. the
//! payer's mirror; 6. the fair funding margin, a weighted repo spread; 7.
//! rate and repo risk add up over the bonds.
//!
//! Limitations: a reset in the past must be restated with the prices struck
//! then, as for the single-bond swap (`financing-bond_trs` shows that). The
//! weights are fixed face amounts: the basket does not rebalance.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The repo spreads, the three bonds, their weights, the
//! notional and the reset dates are made-up data for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example financing-bond_basket_trs

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{DV01, REPO01};
use helixrs::{
    AnyInstrument, BasketConstituent, BondBasket, BondTotalReturnSwap, Book, Currency, Curve,
    DayCountFraction, FixedRateBond, Frequency, MarketContext, PriceBasis, RepoSpread,
    forward_price, market_data_needs, report_records,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. GC repo 12bp under SOFR
// and a special 40bp under GC; three notes as (issued, maturity, coupon,
// weight, repo curve), the 2035 the special; a one-year swap on 10 million
// resetting quarterly.
const GC_SPREAD: [(Date, f64); 1] = [(date(2027, 11, 2), -0.0012)];
const SPECIAL_SPREAD: [(Date, f64); 1] = [(date(2027, 11, 2), -0.0040)];
const NOTES: [(Date, Date, f64, f64, &str); 3] = [
    (date(2024, 8, 15), date(2029, 8, 15), 0.0375, 0.5, "USGC"),
    (date(2024, 11, 15), date(2031, 11, 15), 0.0400, 0.3, "USGC"),
    (date(2025, 5, 15), date(2035, 5, 15), 0.0450, 0.2, "SPECIAL"),
];
const NOTIONAL: f64 = 10_000_000.0;
const RESETS: [Date; 5] = [
    date(2026, 11, 2),
    date(2027, 2, 2),
    date(2027, 5, 3),
    date(2027, 8, 2),
    date(2027, 11, 2),
];

fn resets() -> Vec<Date> {
    RESETS.to_vec()
}

/// The total return of the basket, received, on the package's GC curve.
fn basket_swap(constituents: &[BasketConstituent]) -> Result<BondTotalReturnSwap> {
    Ok(BondTotalReturnSwap::on_basket(
        BondBasket::new(constituents.to_vec())?,
        NOTIONAL,
        resets(),
        "USGC",
    )?)
}

fn wrap(swap: BondTotalReturnSwap) -> AnyInstrument {
    AnyInstrument::from(swap)
}

/// A repo spread curve from its made-up pillars.
fn spread(pillars: &[(Date, f64)]) -> Result<Curve> {
    let pillars: Vec<(Date, f64)> = pillars.iter().map(|&(d, s)| (d, s)).collect();
    Ok(Curve::RepoSpread(RepoSpread::new(
        MARKET_DATE,
        &pillars,
        DayCountFraction::Act360,
    )?))
}

/// DV01 and REPO01 of `(name, instrument, quantity)` trades, in one book.
fn risk(market: &MarketContext, trades: Vec<(String, AnyInstrument, f64)>) -> Result<(f64, f64)> {
    let mut book = Book::new();
    for (name, instrument, quantity) in trades {
        book = book.add(name, instrument, quantity);
    }
    let book = book.attach_market(market.clone());
    let report = report_records(&book.report(&[DV01, REPO01], MARKET_DATE)?);
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let read = |measure: &str| {
        (0..report.len())
            .find(|&i| measures[i] == measure)
            .map(|i| values[i])
            .expect("a row")
    };
    Ok((read("DV01"), read("REPO01")))
}

// --- 1. Mark the rates curve ---------------------------------------------------
// The swap's payments discount on USD SOFR OIS, and its funding projects there.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The repo curves -----------------------------------------------------------
// The dealer paying the return holds the bonds and finances each in repo. Two
// of them finance at GC, a spread under SOFR; the 2035 is special, a further
// spread under GC. A lower repo rate discounts less, so the special's factor
// is the higher.
fn repo_curves(rates: MarketContext) -> Result<MarketContext> {
    let usd: Currency = Currency::USD;
    let market = rates
        .with_repo_spread("USGC", spread(&GC_SPREAD)?, "discount(USD)".parse()?)
        .with_repo_spread("SPECIAL", spread(&SPECIAL_SPREAD)?, "repo(USGC)".parse()?);
    let end = RESETS[4];
    let (gc, special) = (
        market.repo_discount("USGC", end)?,
        market.repo_discount("SPECIAL", end)?,
    );
    println!("repo discount to a year: GC {gc:.8}, special {special:.8}");
    assert!(market.discount_factor(usd, usd, end)? < gc && gc < special);
    Ok(market)
}

// --- 3. The basket swap ---------------------------------------------------------------
// Each note enters at its clean price today, with its weight and the repo
// curve it is carried on. The package has one funding leg, on the cash the
// whole portfolio costs: notional x the weighted opening dirty price / 100. Each
// Return row is the weighted price change plus coupons of all three notes.
fn the_basket_swap(market: &MarketContext) -> Result<(Vec<BasketConstituent>, f64, f64)> {
    let mut constituents = Vec::new();
    for (issued, maturity, coupon, weight, key) in NOTES {
        let bond = FixedRateBond::bullet(
            Currency::USD,
            issued,
            maturity,
            coupon,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
        )?;
        let initial_price =
            forward_price(&bond, market, MARKET_DATE, PriceBasis::Clean, Some(key))?;
        constituents.push(BasketConstituent {
            bond,
            weight,
            initial_price,
            repo_key: Some(key.to_owned()),
            issuer: None,
        });
    }
    let swap = wrap(basket_swap(&constituents)?);
    let carried_on: Vec<String> = market_data_needs(&swap)?
        .needs()
        .into_iter()
        .filter(|(role, _)| role == "repo_basket")
        .map(|(_, key)| key)
        .collect();
    println!(
        "{} on {} bonds, carried on {carried_on:?}",
        swap.product_name(),
        constituents.len()
    );
    for (note, c) in NOTES.iter().zip(&constituents) {
        println!(
            "  {:.2}% {} weight {:.1} from {:.6}",
            note.2 * 100.0,
            note.1,
            note.3,
            c.initial_price
        );
    }
    let table = swap.cashflow_records(market)?;
    println!("{table}");
    let (kinds, notionals, taus, dfs, pvs) = (
        table["kind"].text().expect("text"),
        table["notional"].numbers().expect("numbers"),
        table["year_fraction"].numbers().expect("numbers"),
        table["discount_factor"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    let funding: Vec<usize> = (0..table.len())
        .filter(|&i| kinds[i] == "Funding")
        .collect();
    let cash = NOTIONAL
        * constituents
            .iter()
            .map(|c| c.weight * (c.initial_price + c.bond.accrued(RESETS[0])))
            .sum::<f64>()
        / 100.0;
    let value = swap.npv(market)?;
    println!("financed cash {cash:.2}; value to the receiver {value:.2}");
    assert_eq!(swap.product_name(), "BondTotalReturnSwap");
    assert!(
        carried_on
            .iter()
            .zip(NOTES)
            .all(|(key, note)| key == note.4)
    );
    assert!(funding.iter().all(|&i| (notionals[i] - cash).abs() < 1e-6));
    assert!((pvs.iter().sum::<f64>() - value).abs() < 1e-6);
    let annuity = funding
        .iter()
        .map(|&i| notionals[i] * taus[i] * dfs[i])
        .sum();
    Ok((constituents, value, annuity))
}

// --- 4. The weighted sum of the single-bond swaps ----------------------------------------
// The basket is replicated: it is worth what the three single-bond swaps on
// the same terms are worth, each on the full notional and scaled by its
// weight. Each is worth less than nothing to the receiver, who pays SOFR flat
// for a bond the dealer finances below SOFR; the special gives up the most.
fn weighted_sum(
    market: &MarketContext,
    constituents: &[BasketConstituent],
    value: f64,
) -> Result<Vec<AnyInstrument>> {
    let mut singles = Vec::new();
    let mut shares = Vec::new();
    for (note, c) in NOTES.iter().zip(constituents) {
        let single = wrap(BondTotalReturnSwap::new(
            c.bond.clone(),
            NOTIONAL,
            c.initial_price,
            resets(),
            note.4,
        )?);
        let share = c.weight * single.npv(market)?;
        println!(
            "  {:.2}% {} on {}: share {share:.2}",
            note.2 * 100.0,
            note.1,
            note.4
        );
        shares.push(share);
        singles.push(single);
    }
    let sum: f64 = shares.iter().sum();
    println!("sum of the shares {sum:.2}, the basket {value:.2}");
    assert!((sum - value).abs() < 1e-6);
    let per_unit: Vec<f64> = shares.iter().zip(NOTES).map(|(s, n)| s / n.3).collect();
    assert!(per_unit[2] < per_unit[0].min(per_unit[1]) && per_unit[0].min(per_unit[1]) < 0.0);
    Ok(singles)
}

// --- 5. Receiver and payer --------------------------------------------------------------
// The dealer paying the total return holds every row with the sign turned.
fn payer(market: &MarketContext, constituents: &[BasketConstituent], value: f64) -> Result<()> {
    let payer = wrap(basket_swap(constituents)?.paying_total_return()).npv(market)?;
    println!("payer {payer:.2}");
    assert_eq!(payer, -value);
    Ok(())
}

// --- 6. The fair funding margin -------------------------------------------------------------
// The par spread is the margin over SOFR at which the swap is worth nothing.
// It is negative: the receiver should pay about what the bonds cost to
// finance, a blend of the GC and special spreads under SOFR, so it lies
// between the two. By hand it is the value over the funding annuity, the
// financed cash x each period's Act/360 fraction, discounted.
fn fair_margin(
    market: &MarketContext,
    constituents: &[BasketConstituent],
    (value, annuity): (f64, f64),
) -> Result<()> {
    let fair = wrap(basket_swap(constituents)?).par_spread(market)?;
    let restruck = wrap(basket_swap(constituents)?.with_funding_margin(fair)).npv(market)?;
    println!(
        "fair funding margin {:+.2}bp, by hand {:+.2}bp; restruck {restruck:.6}",
        fair * 1e4,
        value / annuity * 1e4
    );
    assert!(restruck.abs() < 1e-6 && (fair - value / annuity).abs() < 1e-12);
    assert!(GC_SPREAD[0].1 + SPECIAL_SPREAD[0].1 < fair && fair < GC_SPREAD[0].1);
    Ok(())
}

// --- 7. Risk ---------------------------------------------------------------------------------
// DV01 is the value change for 1bp on the rates curve, REPO01 for 1bp on the
// repo curves. The receiver is long the bonds, so it loses when rates rise;
// a higher repo rate raises the forward prices it is paid on, so it gains.
// Both add up over the single-bond swaps held at their weights.
fn rate_and_repo_risk(
    market: &MarketContext,
    constituents: &[BasketConstituent],
    singles: Vec<AnyInstrument>,
) -> Result<()> {
    let basket = vec![("BASKET".to_owned(), wrap(basket_swap(constituents)?), 1.0)];
    let (dv01, repo01) = risk(market, basket)?;
    let parts = singles
        .into_iter()
        .zip(NOTES)
        .enumerate()
        .map(|(i, (single, note))| (format!("NOTE-{i}"), single, note.3))
        .collect();
    let (parts_dv01, parts_repo01) = risk(market, parts)?;
    println!(
        "DV01 {dv01:.2}, the bonds' {parts_dv01:.2}; REPO01 {repo01:.2}, the bonds' {parts_repo01:.2}"
    );
    assert!(dv01 < 0.0 && 0.0 < repo01);
    assert!((dv01 - parts_dv01).abs() < 1e-6 && (repo01 - parts_repo01).abs() < 1e-6);
    Ok(())
}

fn main() -> Result<()> {
    let market = repo_curves(mark_the_rates()?)?;
    let (constituents, value, annuity) = the_basket_swap(&market)?;
    let singles = weighted_sum(&market, &constituents, value)?;
    payer(&market, &constituents, value)?;
    fair_margin(&market, &constituents, (value, annuity))?;
    rate_and_repo_risk(&market, &constituents, singles)
}
