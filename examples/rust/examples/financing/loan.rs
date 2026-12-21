//! A term loan, fixed and floating, amortising, credit-risky and callable, in
//! eight steps — the Rust twin of `examples/python/financing/loan.py`, step
//! for step on the same verbs.
//!
//! What it is: the lender pays the principal out today (the drawdown) and the
//! borrower pays interest each period and the principal back (the servicing).
//! A loan book values each loan as a fixed-income asset: its fair rate, its
//! rate risk, the borrower's credit, and the options the contract grants,
//! above all the borrower's right to prepay.
//!
//! Convention: five annual periods from spot, 4 November, interest on
//! Act/360. Fixed at a stated rate, or SOFR compounded plus a margin.
//! Principal repaid at maturity or in straight-line instalments. Tagged to its
//! borrower, the servicing is survival-weighted with recovery on the
//! outstanding; the drawdown is not. Callable or puttable loans are priced on
//! a Hull-White lattice.
//!
//! What it shows: 1. the rates curve; 2. lender, borrower and the par rate;
//! 3. the rows, interest by hand; 4. straight-line amortisation; 5. a SOFR
//! loan and its par margin; 6. the borrower's credit; 7. prepayment and the
//! lender's put; 8. the option grows with volatility.
//!
//! Limitations: `CallableMoneyMarket` is partial in this release. A floating
//! loan's basis to its index is deterministic on the lattice; no OAS quote on
//! a credit-tagged or undrawn loan.
//!
//! Market: `USD_SOFR_CLOSE` and `USD_SOFR_PRINTS` from the shared market in
//! `src/lib.rs`. The loan terms, the borrower's hazard and recovery and the
//! Hull-White parameters are made-up data for illustration, not a market
//! record; the borrower is fictional.
//!
//! Run:  cargo run -p helixio-examples --example financing-loan

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::{
    AnyInstrument, Callability, CallableMoneyMarket, CreditLinkedMoneyMarket, Currency,
    DayCountFraction, FlatHazard, MarketContext, MoneyMarket, MoneyMarketDirection,
    MoneyMarketKind, Schedule, Survival,
};

// Made-up data for illustration, not a market record. A five-year loan of 25
// million to a fictional manufacturer, Larkspur Industries, at 5.25% fixed or
// SOFR + 175bp; Larkspur on a flat 2.5% hazard with 40% recovery; prepayment
// or put at par on each anniversary; Hull-White mean reversion 3%, vol 1%.
const NOTIONAL: f64 = 25_000_000.0;
const RATE: f64 = 0.0525;
const MARGIN: f64 = 0.0175;
const LARKSPUR: &str = "LARKSPUR/SeniorUnSec/XR14/USD";
const HAZARD: f64 = 0.025;
const RECOVERY: f64 = 0.40;
const MEAN_REVERSION: f64 = 0.03;
const SIGMA: f64 = 0.01;

/// The loan's schedule and currency, which every loan here shares.
struct Terms {
    schedule: Schedule,
    usd: Currency,
}

impl Terms {
    /// The five-year fixed loan at `rate`, Act/360, from the lender's side unless `borrower`.
    fn fixed(&self, rate: f64, borrower: bool) -> MoneyMarket {
        MoneyMarket::fixed(
            MoneyMarketKind::Loan,
            if borrower {
                MoneyMarketDirection::Borrow
            } else {
                MoneyMarketDirection::Lend
            },
            self.usd,
            &self.schedule,
            DayCountFraction::Act360,
            NOTIONAL,
            rate,
        )
    }

    /// The lender's side of the five-year SOFR loan at `margin` over.
    fn floating(&self, margin: f64) -> Result<AnyInstrument> {
        let loan = MoneyMarket::floating(
            MoneyMarketKind::Loan,
            MoneyMarketDirection::Lend,
            self.usd,
            &self.schedule,
            DayCountFraction::Act360,
            NOTIONAL,
            "USD-SOFR",
            margin,
        )?;
        Ok(wrap(loan))
    }
}

fn wrap(loan: MoneyMarket) -> AnyInstrument {
    AnyInstrument::from(loan)
}

// --- 1. Mark the rates curve ---------------------------------------------------
// A USD loan discounts, and its floating version projects, on SOFR OIS.
fn mark_the_rates(usd: Currency) -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("rates: {:?}", &market.contents()[..2]);
    Ok(market)
}

// --- 2. A fixed loan ----------------------------------------------------------------
// Lend 25 million for five years at 5.25%, well above the swap curve: the
// lender's position is worth more than nothing, the borrower's (the same loan
// booked from its side) exactly the opposite. The par rate is the rate at
// which the loan is worth nothing on this curve; restruck there, it is.
fn fixed_loan(terms: &Terms, market: &MarketContext) -> Result<f64> {
    let loan = wrap(terms.fixed(RATE, false));
    let par = loan.par_rate(market)?;
    let borrowed = wrap(terms.fixed(RATE, true)).npv(market)?;
    println!(
        "lender {:.2}  borrower {borrowed:.2}  par rate {:.6}%",
        loan.npv(market)?,
        par * 100.0
    );
    assert_eq!(borrowed, -loan.npv(market)?);
    assert_eq!(loan.npv(market)? > 0.0, RATE > par);
    assert!(wrap(terms.fixed(par, false)).npv(market)?.abs() < 1e-6);
    Ok(par)
}

// --- 3. The rows behind the value --------------------------------------------------
// The drawdown paid on 4 November, five interest rows, and the principal
// received back. Each interest row is notional x rate x its Act/360 fraction;
// the rows' present values add up to the loan's value.
fn rows(terms: &Terms, market: &MarketContext) -> Result<()> {
    let loan = wrap(terms.fixed(RATE, false));
    let table = loan.cashflow_records(market)?;
    println!("{table}");
    let (kinds, starts, ends, amounts, pvs) = (
        table["kind"].text().expect("text"),
        table["accrual_start"].dates().expect("dates"),
        table["accrual_end"].dates().expect("dates"),
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    for i in (0..table.len()).filter(|&i| kinds[i] == "Fixed") {
        let days = f64::from((ends[i].expect("an end") - starts[i].expect("a start")).get_days());
        assert!((amounts[i] - NOTIONAL * RATE * days / 360.0).abs() < 1e-6);
    }
    assert!((pvs.iter().sum::<f64>() - loan.npv(market)?).abs() < 1e-6);
    Ok(())
}

// --- 4. Straight-line amortisation -------------------------------------------------------
// The principal falls by a fifth each year and each year's interest accrues on
// what is still outstanding. At the same above-market rate, less principal
// outstanding earns less excess interest: worth less to the lender, but still
// worth more than nothing.
fn amortisation(terms: &Terms, market: &MarketContext) -> Result<()> {
    let amortising = wrap(terms.fixed(RATE, false).amortising_straight_line());
    let table = amortising.cashflow_records(market)?;
    let (kinds, notionals) = (
        table["kind"].text().expect("text"),
        table["notional"].numbers().expect("numbers"),
    );
    let outstanding: Vec<f64> = (0..table.len())
        .filter(|&i| kinds[i] == "Fixed")
        .map(|i| notionals[i])
        .collect();
    let value = amortising.npv(market)?;
    println!("outstanding: {outstanding:?} value {value:.2}");
    let expected: Vec<f64> = (0..5).map(|i| NOTIONAL * f64::from(5 - i) / 5.0).collect();
    assert_eq!(outstanding, expected);
    assert!(0.0 < value && value < wrap(terms.fixed(RATE, false)).npv(market)?);
    Ok(())
}

// --- 5. A SOFR loan -----------------------------------------------------------------------
// Floating at SOFR + 175bp. The par margin is the margin at which it is worth
// nothing: projected and discounted on the same SOFR curve, the index leg alone
// reprices the principal to par, so the par margin is nil, and every basis
// point of margin is the lender's profit.
fn sofr_loan(terms: &Terms, market: &MarketContext) -> Result<()> {
    let floater = terms.floating(MARGIN)?;
    let par_margin = floater.par_spread(market)?;
    println!(
        "SOFR + 175bp: lender {:.2}, par margin {:.4}bp",
        floater.npv(market)?,
        par_margin * 1e4
    );
    assert!(par_margin.abs() < 1e-6);
    assert!(floater.npv(market)? > 0.0 && terms.floating(par_margin)?.npv(market)?.abs() < 1e-6);
    Ok(())
}

// --- 6. The borrower's credit ---------------------------------------------------------------
// Tagged to Larkspur, the interest and principal are weighted by its survival,
// with 40% of the principal outstanding recovered on a default, while the
// drawdown the lender pays today is certain. The loan is worth less to the
// lender, and its fair rate rises by about the borrower's credit spread.
fn borrower_credit(terms: &Terms, market: &MarketContext, par: f64) -> Result<()> {
    let survival = Survival::FlatHazard(FlatHazard::new(
        MARKET_DATE,
        HAZARD,
        DayCountFraction::Act365Fixed,
    )?);
    let risky =
        market
            .clone()
            .with_credit_curve(LARKSPUR.parse()?, Arc::new(survival), Some(RECOVERY));
    let loan = wrap(terms.fixed(RATE, false));
    let tagged = AnyInstrument::from(CreditLinkedMoneyMarket::new(
        terms.fixed(RATE, false),
        LARKSPUR.parse()?,
    )?);
    println!(
        "tagged to {LARKSPUR}: {:.2}, fair rate {:.6}%",
        tagged.npv(&risky)?,
        tagged.par_rate(&risky)? * 100.0
    );
    assert!(tagged.npv(&risky)? < loan.npv(&risky)?);
    assert!(tagged.par_rate(&risky)? > loan.par_rate(&risky)?);
    assert!(((tagged.par_rate(&risky)? - par) - HAZARD * (1.0 - RECOVERY)).abs() < 0.0025);
    Ok(())
}

/// The loan with an exercise right on every anniversary but the last.
fn with_rights(terms: &Terms, right: fn(Date, f64) -> Callability) -> Result<AnyInstrument> {
    let dates = &terms.schedule.dates;
    let rights = dates[1..dates.len() - 1]
        .iter()
        .map(|&d| right(d, 100.0))
        .collect();
    Ok(AnyInstrument::from(CallableMoneyMarket::new(
        terms.fixed(RATE, false),
        rights,
    )?))
}

// --- 7. Prepayment and the lender's put ---------------------------------------------------------
// On a Hull-White lattice the loan is valued backwards, period by period. A
// borrower who may repay at par on each anniversary (a call) will do so when
// rates have fallen enough to refinance cheaper: the right is the borrower's,
// so it costs the lender. A lender who may demand repayment at par (a put)
// will when rates have risen: that right is worth having. Without either
// right the lattice gives back the plain loan.
fn rights(terms: &Terms, market: &MarketContext) -> Result<(MarketContext, f64)> {
    let lattice = market
        .clone()
        .with_hull_white(terms.usd, MEAN_REVERSION, SIGMA);
    let prepayable = with_rights(terms, Callability::call)?.npv(&lattice)?;
    let puttable = with_rights(terms, Callability::put)?.npv(&lattice)?;
    let bullet = wrap(terms.fixed(RATE, false)).npv(&lattice)?;
    println!("bullet {bullet:.2}  prepayable {prepayable:.2}  puttable {puttable:.2}");
    assert_eq!(bullet, wrap(terms.fixed(RATE, false)).npv(market)?);
    assert!(prepayable < bullet && bullet < puttable);
    Ok((lattice, prepayable))
}

// --- 8. The option grows with volatility -----------------------------------------------------------
// The more rates can move, the more likely they move far enough to make the
// borrower prepay: doubling the short-rate vol makes the prepayment right
// worth more, the prepayable loan worth less to the lender.
fn volatility(terms: &Terms, market: &MarketContext, prepayable: f64) -> Result<()> {
    let wild = market
        .clone()
        .with_hull_white(terms.usd, MEAN_REVERSION, 2.0 * SIGMA);
    let wilder = with_rights(terms, Callability::call)?.npv(&wild)?;
    println!(
        "prepayable at {:.0}% vol {prepayable:.2}, at {:.0}% {wilder:.2}",
        SIGMA * 100.0,
        2.0 * SIGMA * 100.0
    );
    assert!(wilder < prepayable);
    Ok(())
}

fn main() -> Result<()> {
    let usd: Currency = Currency::USD;
    let market = mark_the_rates(usd)?;
    let schedule = Schedule::from_dates((0..6).map(|i| date(2026 + i, 11, 4)).collect())?;
    let terms = Terms { schedule, usd };
    let par = fixed_loan(&terms, &market)?;
    rows(&terms, &market)?;
    amortisation(&terms, &market)?;
    sofr_loan(&terms, &market)?;
    borrower_credit(&terms, &market, par)?;
    let (_, prepayable) = rights(&terms, &market)?;
    volatility(&terms, &market, prepayable)
}
