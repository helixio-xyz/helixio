//! A USD money-market deposit at the 2 November 2026 close, in five steps —
//! the Rust twin of `examples/python/rates/money_market_deposit.py`, step for
//! step on the same verbs.
//!
//! What it is: the simplest rates product. Lend cash today, receive it back
//! with simple interest at maturity. Deposits fund the front end of every
//! bank's book, and the shortest one quoted is the first calibration instrument of the USD
//! curve, so the curve must give it back exactly.
//!
//! Convention: USD SOFR deposit (the `USD-SOFR-DEPO` template). It starts on
//! the trade date (no spot lag for overnight-linked cash), accrues Act/360
//! simple interest, and makes one payment of principal plus interest at
//! maturity. The lender's value is the discounted repayment less the
//! principal handed over today.
//!
//! What it shows:
//!   1. the USD close read off every segment, the overnight deposit first;
//!   2. an overnight deposit from today reprices its own quote;
//!   3. a three-month loan: its fair rate, the borrower as the lender's
//!      mirror, and zero value at the fair rate;
//!   4. the value and the fair rate by hand from two discount factors;
//!   5. risk lands on the calibration instruments the loan spans and nowhere past them.
//!
//! Market: `USD_SOFR_LADDER` (made-up deposit, policy-meeting, futures and
//! swap closes) and `USD_SOFR_PRINTS` (synthetic) from the
//! shared market in `src/lib.rs`.
//!
//! Run:  cargo run -p helixio-examples --example rates-money_market_deposit

use helixio_examples::{MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::statics::templates::DepositTemplate;
use helixrs::trading::presets::{PAR_DV01, PAR_LADDER};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, MarketContext, MoneyMarket, MoneyMarketDirection,
    MoneyMarketKind, YieldCurve, report_records, template,
};
use jiff::civil::{Date, date};

/// Lend 20 million dollars from today to Tuesday 2 February 2027 at 3.90%.
const MATURITY: Date = date(2027, 2, 2);
const NOTIONAL: f64 = 20e6;
const RATE: f64 = 0.0390;

/// A deposit from today to `maturity` at `rate`, lent or borrowed.
fn money_market_deposit(
    depos: &DepositTemplate,
    maturity: Date,
    rate: f64,
    lending: bool,
) -> Result<AnyInstrument> {
    let direction = if lending {
        MoneyMarketDirection::Lend
    } else {
        MoneyMarketDirection::Borrow
    };
    Ok(AnyInstrument::from(MoneyMarket::over(
        MoneyMarketKind::Deposit,
        direction,
        depos.currency.parse()?,
        MARKET_DATE,
        maturity,
        depos.day_count,
        NOTIONAL,
        rate,
    )))
}

// --- 1. Mark the curve from every segment --------------------------------------
// The ladder quotes the short end in the instruments that trade there: an
// overnight deposit at the last SOFR print, an OIS over the window the
// 9 December policy meeting opens, three SOFR futures, then swaps. The recipe
// solves one curve through them, each calibration instrument pinning the curve up to its own end
// date.
fn mark_the_curve() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_LADDER])?)?;
    let curves: Vec<_> = market
        .contents()
        .into_iter()
        .filter(|(r, _)| *r != "fixing")
        .collect();
    println!("curves: {curves:?}");
    Ok(market)
}

// --- 2. The overnight deposit reprices its quote -------------------------------
// An overnight deposit from today to Tuesday 3 November is the curve's first
// calibration instrument, so its fair rate is the quote the curve was solved to hit.
fn overnight(depos: &DepositTemplate, market: &MarketContext) -> Result<()> {
    let night = money_market_deposit(depos, date(2026, 11, 3), 0.0, true)?;
    let quote = USD_SOFR_LADDER
        .iter()
        .find(|(t, _, _)| *t == "USD-SOFR-DEPO")
        .map(|(_, _, q)| *q)
        .expect("1D");
    println!(
        "1D: {:?} fair {:.5}%",
        night.contract_dates(),
        night.par_rate(market)? * 100.0
    );
    assert!((night.par_rate(market)? - quote).abs() < 1e-12);
    Ok(())
}

// --- 3. A three-month loan ----------------------------------------------------
// The fair rate is the one at which the repayment, discounted, is worth exactly
// the cash lent. The curve prices a cut at the December meeting, so three
// months of cash earns less than a night of it does, and lending at 3.90% beats
// the fair rate. The borrower holds the same deposit from the other side.
fn three_months(depos: &DepositTemplate, market: &MarketContext) -> Result<AnyInstrument> {
    let lent = money_market_deposit(depos, MATURITY, RATE, true)?;
    let borrowed = money_market_deposit(depos, MATURITY, RATE, false)?;
    let fair = lent.par_rate(market)?;
    let at_fair = money_market_deposit(depos, MATURITY, fair, true)?;
    let (lent_npv, borrowed_npv) = (lent.npv(market)?, borrowed.npv(market)?);
    println!(
        "fair {:.5}%; lend at 3.90%: {lent_npv:.2}; borrow: {borrowed_npv:.2}",
        fair * 100.0
    );
    assert!(
        (RATE - fair) * lent_npv > 0.0,
        "lending above the fair rate gains"
    );
    assert_eq!(borrowed_npv, -lent_npv);
    assert!(at_fair.npv(market)?.abs() < 1e-6);
    Ok(lent)
}

// --- 4. By hand from two discount factors -------------------------------------
// The repayment is N x (1 + r x tau) at maturity, tau = days / 360. Its value
// today is that times the discount factor to maturity, less the principal
// paid today (discount factor one). The fair rate solves for zero value:
// (DF(start) / DF(maturity) - 1) / tau.
fn by_hand(lent: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let (curve, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let curve = curve.view::<f64>();
    let (df_start, df_end) = (curve.discount(MARKET_DATE)?, curve.discount(MATURITY)?);
    let tau = f64::from((MATURITY - MARKET_DATE).get_days()) / 360.0;
    let value = NOTIONAL * (1.0 + RATE * tau) * df_end - NOTIONAL * df_start;
    let fair = (df_start / df_end - 1.0) / tau;
    println!(
        "tau {tau:.6}, DF {df_end:.8}: value {value:.2}, fair {:.5}%",
        fair * 100.0
    );
    assert!((value - lent.npv(market)?).abs() < 1e-6);
    assert!((fair - lent.par_rate(market)?).abs() < 1e-12);
    Ok(())
}

// --- 5. Risk on the calibration instruments it spans --------------------------------------------
// A lender at a fixed rate loses when rates rise: the repayment is discounted
// harder. The par ladder places that loss on the calibration instruments whose quotes shape the
// curve out to 2 February: the overnight deposit, the December meeting and the
// March future: the forward past the meeting's 28 January pillar is flat out
// to the March contract's, and the loan's last days read it. Calibration instruments past those
// three carry nothing. The ladder adds up to the par DV01.
fn risk(lent: AnyInstrument, market: &MarketContext) -> Result<()> {
    let today = MARKET_DATE;
    let book = Book::new()
        .add("DEPO-3M", lent, 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[PAR_DV01, PAR_LADDER], today)?);
    println!("{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let ladder: Vec<f64> = (0..report.len())
        .filter(|&i| measures[i] == "PAR_LADDER")
        .map(|i| values[i])
        .collect();
    let par_dv01 = (0..report.len())
        .find(|&i| measures[i] == "PAR_DV01")
        .map(|i| values[i])
        .expect("a row");
    assert!(par_dv01 < 0.0, "a fixed-rate lender loses when rates rise");
    assert!((ladder.iter().sum::<f64>() - par_dv01).abs() < 1e-6 * par_dv01.abs());
    assert!(
        ladder[3..].iter().all(|v| *v == 0.0),
        "nothing past the calibration instruments the loan spans"
    );
    Ok(())
}

fn main() -> Result<()> {
    let AnyTemplate::Deposit(depos) = template("USD-SOFR-DEPO")? else {
        unreachable!("a deposit template")
    };
    let market = mark_the_curve()?;
    overnight(&depos, &market)?;
    let lent = three_months(&depos, &market)?;
    by_hand(&lent, &market)?;
    risk(lent, &market)
}
