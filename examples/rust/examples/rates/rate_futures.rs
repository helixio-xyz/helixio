//! Three-month SOFR futures at the 2 November 2026 close, in seven steps —
//! the Rust twin of `examples/python/rates/rate_futures.py`, step for step on
//! the same verbs.
//!
//! What it is: a listed SOFR future settles on the SOFR compounded over one
//! IMM quarter, quoted as a price: 100 minus that rate. Margin moves daily
//! with the price, so a position is worth the price change times the
//! contracts times the point value. The quarterly strip is the most liquid
//! way to trade where the Fed takes SOFR over the next few years, and the USD
//! curve is built through it.
//!
//! Convention: CME three-month SOFR futures (the `USD-SOFR-3M-FUT` template).
//! The reference quarter runs from the third Wednesday of the contract month
//! to the third Wednesday three months later; daily SOFR is compounded over
//! it; trading stops the business day before the quarter ends; 1bp of price
//! is worth $25 a contract. Daily margining makes the futures rate sit above
//! the forward rate by a convexity adjustment, which a short-rate model
//! supplies.
//!
//! Limitations: exchange trading calendars are not modelled, so the last
//! trading day is computed on the SOFR fixing calendar. Python books a listed
//! contract with `Template.rate_future_contract`; Rust's spelling is
//! `RateFuture::for_contract`, wrapped below under the Python name.
//!
//! What it shows:
//!   1. the USD close read off every segment, three futures among them;
//!   2. the listed contracts: reference quarter and last trading day;
//!   3. a contract in its reference quarter needs every print since it began;
//!   4. the fair price reprices the futures quotes the curve was built from;
//!   5. a position is worth the price move times contracts and point value;
//!   6. under Hull-White, convexity lowers the fair price and grows with expiry;
//!   7. the position's DV01 is the value of a 1bp move in its price.
//!
//! Market: `USD_SOFR_LADDER` (made-up deposit, policy-meeting, futures and
//! swap closes) and `USD_SOFR_PRINTS` (synthetic) from the
//! shared market in `src/lib.rs`, plus Hull-White parameters held in this file.
//!
//! Run:  cargo run -p helixio-examples --example rates-rate_futures

use helixio_examples::{MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::DV01;
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, FutureTemplate, MarketContext, PricingRiskFactors,
    RateFuture, futures_convexity, futures_price, report_records, template,
};
use jiff::civil::Weekday;

// Made-up data for illustration, not a market record: Hull-White mean
// reversion and short-rate volatility for USD, as a calibration to caps or
// swaptions would supply them.
const HULL_WHITE: (f64, f64) = (0.03, 0.008);

const LISTED: [(&str, (i32, u32)); 3] = [
    ("MAR27", (2027, 3)),
    ("JUN27", (2027, 6)),
    ("SEP27", (2027, 9)),
];

/// The listed contract for a delivery month: Python's `rate_future_contract`.
fn rate_future_contract(
    futures: &FutureTemplate,
    (year, month): (i32, u32),
    contracts: f64,
    traded_price: f64,
    short: bool,
) -> Result<RateFuture> {
    let future = RateFuture::for_contract(futures, year, month, contracts, traded_price)?;
    Ok(if short {
        future.with_position(helixrs::Position::Short)
    } else {
        future
    })
}

/// The fair price and the convexity adjustment, read on the market's resolved view.
fn priced(future: &RateFuture, market: &MarketContext) -> Result<(f64, f64)> {
    let instrument = AnyInstrument::RateFuture(future.clone());
    Ok(market.priced(&instrument.risk_factors()?, |view| {
        Ok((
            futures_price(future, view)?,
            futures_convexity(future, view)?,
        ))
    })?)
}

/// The value of a position on `market`.
fn npv(future: &RateFuture, market: &MarketContext) -> Result<f64> {
    Ok(AnyInstrument::RateFuture(future.clone()).npv(market)?)
}

/// The quoted price of a listed contract on the ladder.
fn quoted(code: &str) -> f64 {
    USD_SOFR_LADDER
        .iter()
        .find(|(_, l, _)| *l == code)
        .map(|(_, _, q)| *q)
        .expect("quoted")
}

// --- 1. Mark the curve from every segment --------------------------------------
// The short end is quoted in what trades there: an overnight deposit, an OIS
// over the December policy meeting's window, then the three quarterly futures
// that start after it. Each
// future pins the curve over its reference quarter; swaps take over from two
// years. The recipe reads a future's price as 100 minus its rate.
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

// --- 2. The listed contracts ---------------------------------------------------
// A contract is named by its month. Its reference quarter starts on that
// month's third Wednesday (the IMM date) and ends on the next IMM date; the
// position's accrual dates are that quarter; trading stops the business day
// before it ends, once all but the last print is known.
fn listed(futures: &FutureTemplate) -> Result<()> {
    for (code, (year, month)) in LISTED {
        let (start, end) = futures.reference_period(year, month)?;
        let last = futures
            .last_trading_day(year, month)?
            .expect("a sourced rule");
        let position = AnyInstrument::RateFuture(rate_future_contract(
            futures,
            (year, month),
            1.0,
            96.0,
            false,
        )?);
        println!("{code}: quarter {start} to {end}, last trades {last}");
        assert!(
            start.weekday() == Weekday::Wednesday && (15..=21).contains(&start.day()),
            "third Wednesday"
        );
        assert_eq!(
            position.contract_dates(),
            [("accrual_start", start), ("accrual_end", end)]
        );
        assert!(start < last && last < end);
    }
    Ok(())
}

// --- 3. A contract in its reference quarter -----------------------------------
// The September contract's quarter began on 16 September, so its settlement
// rate already contains every SOFR print since that day. The valuation asks
// for all of them; the shared market holds prints only from 19 October, so it
// refuses rather than guessing the rest.
fn in_its_quarter(futures: &FutureTemplate, market: &MarketContext) -> Result<()> {
    let september = rate_future_contract(futures, (2026, 9), 1.0, 96.0, false)?;
    let needed = AnyInstrument::RateFuture(september.clone()).fixings_needed(MARKET_DATE);
    let (first, last) = (needed[0].1, needed[needed.len() - 1].1);
    println!("SEP26 needs {} prints, {first} to {last}", needed.len());
    assert_eq!(first, futures.reference_period(2026, 9)?.0);
    assert_eq!(
        last,
        USD_SOFR_PRINTS[USD_SOFR_PRINTS.len() - 1].1,
        "up to the last published print"
    );
    let refused = priced(&september, market)
        .expect_err("a contract in its quarter must refuse to price without its prints");
    println!("on this market: {refused}");
    Ok(())
}

// --- 4. The fair price reprices the strip -------------------------------------
// With no convexity, the fair price is 100 minus the SOFR forward compounded
// over the quarter, read off the curve. The curve was solved through these
// three prices, so it gives each back.
fn reprices(futures: &FutureTemplate, market: &MarketContext) -> Result<()> {
    for (code, month) in LISTED {
        let (fair, _) = priced(
            &rate_future_contract(futures, month, 1.0, 96.0, false)?,
            market,
        )?;
        println!("{code}: fair {fair:.4}, quoted {:.4}", quoted(code));
        assert!((fair - quoted(code)).abs() < 1e-9);
    }
    Ok(())
}

// --- 5. A position's value ----------------------------------------------------
// Twenty MAR27 contracts bought at 96.18 are worth the price gained since,
// times contracts, times the point value. The point value is the contract's,
// not the trade's: every position on every contract earns the same per bp.
// A short is the same position with the other sign.
fn position(futures: &FutureTemplate, market: &MarketContext) -> Result<RateFuture> {
    let long = rate_future_contract(futures, (2027, 3), 20.0, 96.18, false)?;
    let short = rate_future_contract(futures, (2027, 3), 20.0, 96.18, true)?;
    let other = rate_future_contract(futures, (2027, 6), 5.0, 96.40, false)?;
    let ((fair_mar, _), (fair_jun, _)) = (priced(&long, market)?, priced(&other, market)?);
    let long_npv = npv(&long, market)?;
    let per_bp = long_npv / ((fair_mar - 96.18) * 100.0 * 20.0);
    println!("20 MAR27 long from 96.18: {long_npv:.2}; ${per_bp:.2} per bp per contract");
    assert!(long_npv > 0.0 && npv(&short, market)? == -long_npv);
    assert!((npv(&other, market)? / ((fair_jun - 96.40) * 100.0 * 5.0) - per_bp).abs() < 1e-9);
    Ok(long)
}

// --- 6. Convexity under Hull-White --------------------------------------------
// A long future gains margin when rates fall, just as cash is cheaper to fund,
// and loses it when they rise; a forward settles once. That asymmetry makes
// the futures rate exceed the forward rate, by more the further out the
// quarter. Under Hull-White the adjustment reads directly as a rate, and the
// adjusted price is the forward price less 100 times it.
fn convexity(futures: &FutureTemplate, market: &MarketContext) -> Result<()> {
    let modelled = market
        .clone()
        .with_hull_white(Currency::USD, HULL_WHITE.0, HULL_WHITE.1);
    let mut previous = 0.0;
    for (code, month) in LISTED.into_iter().chain([("DEC27", (2027, 12))]) {
        let plain = rate_future_contract(futures, month, 1.0, 96.0, false)?;
        let adjusted = plain.clone().with_hull_white_convexity();
        let ((fair, _), (lower, convexity)) =
            (priced(&plain, &modelled)?, priced(&adjusted, &modelled)?);
        println!(
            "{code}: convexity {:.4}bp, price {fair:.5} -> {lower:.5}",
            convexity * 1e4
        );
        assert!(convexity > previous, "convexity grows with expiry");
        assert!(((fair - lower) - 100.0 * convexity).abs() < 1e-10);
        previous = convexity;
    }
    Ok(())
}

// --- 7. Risk ------------------------------------------------------------------
// A long future is short rates: when the curve rises 1bp the forward rises
// about 1bp and the price falls about 0.01. So the DV01 is close to minus the
// value of a 0.01 price move on the position.
fn risk(futures: &FutureTemplate, long: &RateFuture, market: &MarketContext) -> Result<()> {
    let today = MARKET_DATE;
    let book = Book::new()
        .add("SFR-MAR27", AnyInstrument::RateFuture(long.clone()), 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[DV01], today)?);
    println!("{report}");
    let dv01 = report["value"].numbers().expect("numbers")[0];
    let cheaper = npv(
        &rate_future_contract(futures, (2027, 3), 20.0, 96.17, false)?,
        market,
    )?;
    let price_bp = cheaper - npv(long, market)?;
    println!("DV01 {dv01:.2}; a 0.01 price move is worth {price_bp:.2}");
    assert!(dv01 < 0.0);
    assert!((dv01 + price_bp).abs() < 0.02 * price_bp);
    Ok(())
}

fn main() -> Result<()> {
    let AnyTemplate::Future(futures) = template("USD-SOFR-3M-FUT")? else {
        unreachable!("a futures template")
    };
    let market = mark_the_curve()?;
    listed(&futures)?;
    in_its_quarter(&futures, &market)?;
    reprices(&futures, &market)?;
    let long = position(&futures, &market)?;
    convexity(&futures, &market)?;
    risk(&futures, &long, &market)
}
