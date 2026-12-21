//! A bond total return swap: a bond's return for a funding leg, in seven
//! steps — the Rust twin of `examples/python/financing/bond_trs.py`, step for
//! step on the same verbs.
//!
//! What it is: in a total return swap on a bond, the total-return receiver
//! gets everything the bond earns, its coupons and its price change, and pays
//! a funding rate on the cash the bond would have cost: synthetic ownership.
//! The dealer paying the return holds the bond, finances it in repo, and
//! earns the collateral forward rate plus a margin.
//!
//! Convention: the swap resets on a schedule (quarterly here). Each period the
//! receiver is paid the clean price change plus the coupons paid, per its
//! notional, and pays funding on notional x opening dirty price / 100 at the collateral
//! forward rate plus the margin, Act/360. A swap whose reset has passed needs the
//! price struck then. Supply a clean-price fixing or restate from the reset.
//!
//! What it shows: 1. the rates curve; 2. the GC repo curve that carries it; 3.
//! the swap at today's price, its rows adding to its value; 4. the payer's
//! mirror; 5. the fair funding margin and a margin's cost by hand; 6. past a
//! reset, supply a published price; 7. restated with fixed-margin funding.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The GC repo spread, the bond, the reset dates, the restated
//! price and the margins are made-up data for illustration, not a market
//! record.
//!
//! Run:  cargo run -p helixio-examples --example financing-bond_trs

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BondTotalReturnSwap, Currency, Curve, DayCountFraction, FixedRateBond,
    Frequency, MarketContext, PriceBasis, RepoSpread, forward_price,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record. GC repo 12bp under SOFR;
// a 4.5% note maturing May 2035; a one-year swap on 10 million resetting
// quarterly; and, for the restatement, the price struck at the February reset.
const GC_SPREAD: [(Date, f64); 1] = [(date(2027, 11, 2), -0.0012)];
const NOTIONAL: f64 = 10_000_000.0;
const RESETS: [Date; 5] = [
    date(2026, 11, 2),
    date(2027, 2, 2),
    date(2027, 5, 3),
    date(2027, 8, 2),
    date(2027, 11, 2),
];
const LATER: Date = date(2027, 3, 1);
const STRUCK_IN_FEBRUARY: f64 = 103.50;

/// The close's rates and GC repo, as seen on `day`.
fn market_on(day: Date) -> Result<MarketContext> {
    let pillars: Vec<(Date, f64)> = GC_SPREAD.iter().map(|&(d, s)| (d, s)).collect();
    let gc = RepoSpread::new(day, &pillars, DayCountFraction::Act360)?;
    Ok(MarketContext::new(day)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_repo_spread("USGC", Curve::RepoSpread(gc), "discount(USD)".parse()?))
}

/// A total return swap on the note, received, with GC bond carry.
fn trs(bond: &FixedRateBond, initial_price: f64, resets: &[Date]) -> Result<BondTotalReturnSwap> {
    Ok(BondTotalReturnSwap::new(
        bond.clone(),
        NOTIONAL,
        initial_price,
        resets.to_vec(),
        "USGC",
    )?)
}

fn wrap(swap: BondTotalReturnSwap) -> AnyInstrument {
    AnyInstrument::from(swap)
}

/// Days between two dates as an Act/360 fraction.
fn act360(start: Date, end: Date) -> f64 {
    f64::from((end - start).get_days()) / 360.0
}

// --- 1. Mark the rates curve ---------------------------------------------------
// The swap's payments discount on USD SOFR OIS.
fn mark_the_rates() -> Result<MarketContext> {
    let rates = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &rates.contents()[..2]);
    Ok(rates)
}

// --- 2. The repo curve ------------------------------------------------------------
// The repo curve carries the bond. Unnamed floating funding uses the
// collateral curve for projection.
fn repo_curve() -> Result<MarketContext> {
    let market = market_on(MARKET_DATE)?;
    println!(
        "GC repo discount to a year {:.8}",
        market.repo_discount("USGC", RESETS[4])?
    );
    Ok(market)
}

// The financed position behind the swap: its exposure and margin, a day of
// funding P&L, and a partial unwind.
fn financed_and_margined(
    bond: &FixedRateBond,
    market: &MarketContext,
    resets: &[Date],
    spot: f64,
) -> Result<()> {
    let secured = trs(bond, spot, resets)?.with_independent_amount(0.20)?;
    assert!((secured.cash_out() - 0.80 * secured.funding_amount()).abs() < 1e-6);
    assert!((secured.exposure(500.)? - secured.cash_out() - 500.).abs() < 1e-6);
    let book = helixrs::trading::Book::of(vec![helixrs::trading::Trade::new(
        "TRS",
        wrap(secured),
        1.0,
    )]);
    let book = book.attach_market(market.clone());
    let report = book.financing_report(
        market,
        None,
        "counterparty",
        &[("TRS".into(), "A".into())].into(),
        &helixrs::trading::FinancingMargin::default(),
    )?;
    let measures = report["measure"].text().expect("missing measures");
    for name in ["exposure", "repo_dv01", "bond_dv01", "funding_spread01"] {
        assert!(measures.iter().any(|m| m == name));
    }
    let priced = book.trades()[0]
        .unwind_at_market(market, None, Some(NOTIONAL / 4.), 0.)
        .expect("unwind at market");
    let successor = priced
        .reset_trs(resets[1], vec![STRUCK_IN_FEBRUARY], None, None, None, None)
        .expect("reset the swap");
    assert_eq!(successor.quantity, 0.75);
    assert!(successor.events(resets[1]).is_empty());
    let (pv, risk) = book.risk(None)?;
    let frame = helixrs::RiskFrame::new(&risk, pv, market);
    let balances = frame.financing_risk(&book.financing_positions(), Some(market))?;
    assert_eq!(balances.len(), 1);
    let cash_out = balances
        .column("cash_out")
        .and_then(|c| c.numbers())
        .expect("missing cash out");
    let exposure = balances
        .column("exposure")
        .and_then(|c| c.numbers())
        .expect("missing exposure");
    assert_eq!(cash_out, exposure);
    let terms = helixrs::trading::FinancingMargin {
        default: Some(helixrs::MarginAgreement {
            counterparty_threshold: 10000.,
            ..Default::default()
        }),
        settled: [("TRS".to_owned(), 5000.)].into(),
        pending: [("TRS".to_owned(), 2000.)].into(),
        ..Default::default()
    };
    let margined = book.financing_risk_with_margin(None, Some(market), &terms)?;
    for (name, deduction) in [("net_exposure", 5000.), ("margin_call", 17000.)] {
        let values = margined
            .column(name)
            .and_then(|c| c.numbers())
            .expect("missing margin");
        assert_eq!(values[0], cash_out[0] - deduction);
    }
    // One day of USD funding at 3.6% on ten million costs the receiver 1,000.
    let daily = trs(bond, spot, resets)?
        .with_funding_notional(NOTIONAL)
        .with_funding_gearing(0.)
        .with_funding_margin(0.036)
        .with_funding_valuation(helixrs::FundingValuation::Accrual);
    let pnl = helixrs::trading::Book::default()
        .add("daily", wrap(daily), 1.)
        .financing_pnl(market, &market_on(date(2026, 11, 3))?)?;
    for (name, expected) in [("funding_accrual", -1000.), ("residual", 0.)] {
        let values = pnl
            .column(name)
            .and_then(|c| c.numbers())
            .expect("missing P&L");
        assert!((values[0] - expected).abs() < 1e-7);
    }
    // Close one quarter, with an agreed USD gain paid two days later.
    let reduced = book.trades()[0]
        .unwind(RESETS[1], date(2027, 2, 4), Some(NOTIONAL / 4.), 12500., 0.)
        .expect("agreed unwind");
    assert_eq!(reduced.quantity, 0.75);
    assert_eq!(reduced.quantity_at(RESETS[0]), 1.);
    let history = helixrs::trading::Book::of(vec![reduced]).financing_lifecycle();
    let events = history.events(RESETS[1]);
    assert_eq!(
        events
            .column("pending_usd")
            .and_then(|c| c.numbers())
            .expect("missing cash"),
        &[12500.]
    );
    Ok(())
}

// --- 3. The swap struck at today's price ---------------------------------------------
// Struck at the bond's clean price today, carried on repo. Each Return row is
// a period's price change plus coupons on the notional; each Funding row is
// the funding rate on the financed cash for the period. The rows' present values
// add up to the swap's value.
fn struck_today(
    bond: &FixedRateBond,
    market: &MarketContext,
    resets: &[Date],
) -> Result<(f64, f64)> {
    let spot = forward_price(bond, market, MARKET_DATE, PriceBasis::Clean, Some("USGC"))?;
    financed_and_margined(bond, market, resets, spot)?;
    // USD bond, EUR funding at 0.92 EUR per USD at inception.
    let eur = Currency::EUR;
    let cross_market = market
        .clone()
        .with_discount(
            helixrs::CollateralSpec::from(eur),
            Curve::flat(MARKET_DATE, 0.02, DayCountFraction::Act365Fixed)?,
        )
        .with_fx_rates(helixio_examples::fx_rates(&[("EUR", "USD", 1.08)])?);
    let cross = trs(bond, spot, resets)?.with_cross_currency(eur, 0.92, None, None)?;
    println!("EUR-funded TRS PV {:.2}", wrap(cross).npv(&cross_market)?);
    let partial = trs(bond, spot, resets)?
        .with_trs_funding(helixrs::TrsFunding::PartiallyFunded, Some(0.10))?;
    let full = trs(bond, spot, resets)?.with_trs_funding(helixrs::TrsFunding::FullyFunded, None)?;
    assert!((partial.funded_notional() - 0.9 * partial.initial_dirty_value()).abs() < 1e-6);
    assert_eq!(full.funded_notional(), 0.0);
    println!(
        "Partial funding {:.2}, fully funded PV {:.2}",
        partial.funding_amount(),
        wrap(full).npv(market)?
    );
    let swap = wrap(trs(bond, spot, resets)?);
    for &horizon in helixrs::ReinvestmentHorizon::members() {
        let reinvested = wrap(trs(bond, spot, resets)?.reinvesting_coupons(horizon));
        println!(
            "{} reinvested PV {:.2}",
            horizon.code(),
            reinvested.npv(market)?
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
    println!(
        "struck at {spot:.6}: value to the receiver {:.2}",
        swap.npv(market)?
    );
    assert!(
        funding.iter().all(|&i| (notionals[i]
            - NOTIONAL * (spot + bond.accrued(resets[0])) / 100.0)
            .abs()
            < 1e-6),
        "funding on the financed cash"
    );
    assert!((pvs.iter().sum::<f64>() - swap.npv(market)?).abs() < 1e-6);
    let annuity = funding
        .iter()
        .map(|&i| notionals[i] * taus[i] * dfs[i])
        .sum();
    Ok((spot, annuity))
}

// --- 4. Receiver and payer --------------------------------------------------------------
// The dealer paying the total return holds every row with the sign turned.
fn payer(bond: &FixedRateBond, market: &MarketContext, resets: &[Date], spot: f64) -> Result<()> {
    let receiver = wrap(trs(bond, spot, resets)?).npv(market)?;
    let payer = wrap(trs(bond, spot, resets)?.paying_total_return()).npv(market)?;
    println!("payer {payer:.2}");
    assert_eq!(payer, -receiver);
    Ok(())
}

// --- 5. The fair funding margin -------------------------------------------------------------
// The par spread is the funding margin over the collateral forward at which the swap is worth
// nothing: the price of the synthetic ownership. Each basis point of margin
// costs the receiver the financed cash x the period's Act/360 fraction,
// discounted from each funding payment.
fn fair_margin(
    bond: &FixedRateBond,
    market: &MarketContext,
    resets: &[Date],
    (spot, annuity): (f64, f64),
) -> Result<()> {
    let swap = wrap(trs(bond, spot, resets)?);
    let fair = swap.par_spread(market)?;
    let restruck = wrap(trs(bond, spot, resets)?.with_funding_margin(fair)).npv(market)?;
    println!(
        "fair funding margin {:+.2}bp; restruck {restruck:.6}",
        fair * 1e4
    );
    assert!(restruck.abs() < 1e-6);
    let ten = wrap(trs(bond, spot, resets)?.with_funding_margin(0.0010)).npv(market)?
        - swap.npv(market)?;
    println!("10bp of margin {ten:.2}, by hand {:.2}", -0.0010 * annuity);
    assert!((ten + 0.0010 * annuity).abs() < 1e-6);
    Ok(())
}

// --- 6. Past a reset ---------------------------------------------------------------------
// On 1 March the February reset has passed: the price struck then is history
// the market does not hold. The swap is refused, naming the reset to restate
// from.
fn past_a_reset(bond: &FixedRateBond, resets: &[Date], spot: f64) -> Result<MarketContext> {
    let later = market_on(LATER)?;
    let refused = wrap(trs(bond, spot, resets)?)
        .npv(&later)
        .expect_err("a reset in the past must be restated");
    println!("on 1 March: {refused}");
    assert!(refused.to_string().contains("2027-02-02"));
    let indexed = wrap(
        trs(bond, spot, resets)?
            .with_reset_price_indices(vec!["BOND-UST".to_owned()])?
            .with_funding_gearing(0.)
            .with_funding_margin(0.04)
            .with_required_settlement_fixings()?,
    );
    assert_eq!(
        helixrs::trs_settlement_fixings(&indexed, resets[0], resets[1])?,
        vec![("BOND-UST".to_owned(), resets[1])]
    );
    assert_eq!(
        indexed.fixings_needed(LATER),
        vec![("BOND-UST".to_owned(), resets[1])]
    );
    let fixed = later
        .clone()
        .with_fixings(helixrs::FixingStore::from_observations(&[(
            "BOND-UST",
            resets[1],
            STRUCK_IN_FEBRUARY,
        )])?);
    let table = indexed.cashflow_records(&fixed)?;
    let pv = table["pv"].numbers().expect("prices").iter().sum::<f64>();
    assert!((pv - indexed.npv(&fixed)?).abs() < 1e-6);
    Ok(later)
}

// --- 7. Restated, with fixed-margin funding ------------------------------------------------
// Restated from the February reset at the price struck then. Its first funding
// period has begun, so it is booked here with fixed funding, the margin alone
// (zero gearing on the floating rate), known in advance. A point less margin saves
// the financed cash, including accrued interest, one point a year over each
// remaining period, paid at its end and discounted there.
fn restated(bond: &FixedRateBond, later: &MarketContext, resets: &[Date]) -> Result<()> {
    let usd: Currency = Currency::USD;
    let restated = &resets[1..];
    let at = |margin: f64| -> Result<f64> {
        let swap = trs(bond, STRUCK_IN_FEBRUARY, restated)?
            .with_funding_gearing(0.0)
            .with_funding_margin(margin);
        Ok(wrap(swap).npv(later)?)
    };
    let (four, three) = (at(0.04)?, at(0.03)?);
    let saving = restated
        .windows(2)
        .map(|w| {
            Ok(
                NOTIONAL * (STRUCK_IN_FEBRUARY + bond.accrued(restated[0])) / 100.0
                    * 0.01
                    * act360(w[0], w[1])
                    * later.discount_factor(usd, usd, w[1])?,
            )
        })
        .sum::<Result<f64>>()?;
    println!(
        "restated at 4%: {four:.2}; a point less margin {:.2}, by hand {saving:.2}",
        three - four
    );
    assert!(((three - four) - saving).abs() < 1e-6);
    Ok(())
}

fn main() -> Result<()> {
    let resets: Vec<Date> = RESETS.to_vec();
    mark_the_rates()?;
    let market = repo_curve()?;
    let bond = FixedRateBond::bullet(
        Currency::USD,
        date(2025, 5, 15),
        date(2035, 5, 15),
        0.045,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )?;
    let (spot, annuity) = struck_today(&bond, &market, &resets)?;
    payer(&bond, &market, &resets, spot)?;
    fair_margin(&bond, &market, &resets, (spot, annuity))?;
    let later = past_a_reset(&bond, &resets, spot)?;
    restated(&bond, &later, &resets)
}
