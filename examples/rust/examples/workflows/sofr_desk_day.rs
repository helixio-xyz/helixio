//! A USD SOFR desk's day at the 2 November 2026 close, in seven steps — the
//! Rust twin of `examples/python/workflows/sofr_desk_day.py`, step for step on
//! the same verbs.
//!
//! What it is: a rates desk running USD overnight-indexed swaps marks its curve
//! from the closing par quotes, values the book it already holds, strikes a new
//! trade at par, reads its risk by quoted tenor, stresses the quotes and, the
//! next morning, attributes what the newly published SOFR print made.
//!
//! Convention: USD SOFR OIS spot is two New York business days after the trade
//! date, both legs pay annually, the fixed leg accrues Act/360, and the
//! floating leg compounds each day's SOFR print over its period. A print is
//! published the following business morning, so at a close the desk holds
//! every print except that day's own.
//!
//! What it shows:
//!   1. one statement from a quote sheet to a market that prices;
//!   2. a seasoned trade needs exactly the prints it has accrued, and no more;
//!   3. a new trade struck at par is worth nothing;
//!   4. risk by the tenors on the sheet, in one pass;
//!   5. the cashflows behind the value;
//!   6. a stress of the quotes, against DV01 to first order;
//!   7. what the morning's print made, read per print.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS`
//! (synthetic) from the shared market in `src/lib.rs`.
//!
//! Run:  cargo run -p helixio-examples --example workflows-sofr_desk_day

use helixio_examples::{
    MARKET_DATE, Prints, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet,
};
use helixrs::Result;
use helixrs::trading::presets::{DV01, NPV, PAR_LADDER};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, CollateralSpec, Currency, MarketContext, PricingError,
    Scenario, Side, Termination, default_order, explain_pnl, report_records, reset_pnl, template,
};
use jiff::civil::{Date, date};

/// The SOFR OIS tenors on the sheet, in sheet order.
fn tenors() -> Vec<&'static str> {
    USD_SOFR_CLOSE.iter().map(|(_, tenor, _)| *tenor).collect()
}

/// A USD market marked from the close, holding `prints`.
fn marked(prints: Prints) -> Result<MarketContext> {
    let usd = CollateralSpec::from(Currency::USD);
    Ok(MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[prints])?)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?)
}

// --- 1. Mark the curve ---------------------------------------------------------
// One statement from the quote sheet to a market that prices. The USD recipe
// knows that a SOFR OIS discounts and projects on one curve; the template knows
// how to date each swap; the market knows the day. The sheet is the swaps the
// desk has quotes for, one curve pillar per quote.
fn mark_the_curve() -> Result<MarketContext> {
    let market = marked(USD_SOFR_PRINTS)?;
    println!(
        "market holds: {:?} + {} prints",
        &market.contents()[..2],
        USD_SOFR_PRINTS.len()
    );
    let (discount, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the market holds the USD discount curve");
    assert_eq!(
        discount.parameter_count(),
        USD_SOFR_CLOSE.len(),
        "one pillar per quote"
    );
    Ok(market)
}

// --- 2. A seasoned trade needs exactly the prints it has accrued ---------------
// Traded Thursday 22 October, so spot (the first accrual day) is Monday 26
// October. By the 2 November close it has accrued 26 to 30 October, and the
// valuation asks for exactly those prints: not the earlier ones the market also
// holds, and not 2 November's, which is projected off the curve until it is
// published tomorrow morning.
fn seasoned_trade(sofr: &AnyTemplate) -> Result<AnyInstrument> {
    let seasoned = sofr
        .swap(date(2026, 10, 22))?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(40e6)
        .with_fixed_rate(0.0372)
        .build()?;
    assert_eq!(
        seasoned.contract_dates()[0],
        ("effective", date(2026, 10, 26))
    );
    let needed = seasoned.fixings_needed(MARKET_DATE);
    println!(
        "prints the seasoned trade needs: {:?}",
        needed
            .iter()
            .map(|(_, d)| d.to_string())
            .collect::<Vec<_>>()
    );
    let accrued: Vec<(String, Date)> = USD_SOFR_PRINTS
        .iter()
        .map(|(index, day, _)| ((*index).to_owned(), *day))
        .filter(|(_, day)| *day >= date(2026, 10, 26))
        .collect();
    assert_eq!(needed, accrued);
    let refused = seasoned
        .npv(&marked(&[])?)
        .expect_err("a seasoned trade must refuse to value without its prints");
    println!("without them: {refused}");
    assert!(refused.to_string().contains("2026-10-26"));
    Ok(seasoned)
}

// --- 3. A new trade struck at par ---------------------------------------------
// The draft takes everything the template and the desk decide (dates, legs,
// notional, side); the one term the market decides, the fixed rate, is struck
// against it. A trade struck at par is worth nothing on the market it was
// struck on. "2Y2Y" is a two-year swap starting two years forward.
fn new_trade(sofr: &AnyTemplate, market: &MarketContext) -> Result<AnyInstrument> {
    let new = sofr
        .swap(MARKET_DATE)?
        .with_maturity("2Y2Y".parse::<Termination>()?)?
        .with_notional(75e6)
        .with_side(Side::Payer)
        .at_par(market)?;
    println!("2Y2Y payer struck at {:.5}%", new.par_rate(market)? * 100.0);
    assert!(new.npv(market)?.abs() < 1e-6);
    Ok(new)
}

// --- 4. Risk by the tenors the desk quotes ------------------------------------
// One pass, three measures. Each ladder row is a quote on the sheet, with the
// curve it moved beside it. Nothing past the 5Y quote carries risk, because
// neither trade reaches past it: the curve beyond its last cashflow does not
// touch it. Returns the DV01, which the stress compares against.
fn risk(book: &Book, market: &MarketContext) -> Result<f64> {
    let book = book.clone().attach_market(market.clone());
    let report = report_records(&book.report(&[NPV, DV01, PAR_LADDER], MARKET_DATE)?);
    println!("{report}");
    let (measures, labels, curves, values) = (
        report["measure"].text().expect("text"),
        report["label"].text().expect("text"),
        report["curve"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let tenors = tenors();
    let five_year = tenors.iter().position(|t| *t == "5Y").expect("5Y quoted");
    let ladder: Vec<usize> = (0..report.len())
        .filter(|&i| measures[i] == "PAR_LADDER")
        .collect();
    let at = |i: usize| {
        tenors
            .iter()
            .position(|t| *t == labels[i])
            .unwrap_or_else(|| panic!("{} is not a quoted tenor", labels[i]))
    };
    assert!(ladder.iter().all(|&i| curves[i] == "discount(USD)"));
    let past_5y: Vec<usize> = ladder
        .iter()
        .copied()
        .filter(|&i| at(i) > five_year)
        .collect();
    assert!(
        !past_5y.is_empty() && past_5y.iter().all(|&i| values[i] == 0.0),
        "no risk past the 5Y quote"
    );
    let dv01 = (0..report.len())
        .find(|&i| measures[i] == "DV01")
        .map(|i| values[i])
        .expect("a DV01 row");
    Ok(dv01)
}

// --- 5. The cashflows behind the value -----------------------------------------
// One row per coupon. A fixed coupon is notional x rate x year fraction, and
// the present values of all the rows add up to the trade's value: the records
// are the valuation, not a report beside it.
fn cashflows(seasoned: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let table = seasoned.cashflow_records(market)?;
    println!("{table}");
    let (kinds, rates, taus, amounts, pvs) = (
        table["kind"].text().expect("text"),
        table["rate"].numbers().expect("numbers"),
        table["year_fraction"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    for i in 0..table.len() {
        if kinds[i] == "Fixed" {
            assert!((amounts[i] - 40e6 * rates[i] * taus[i]).abs() < 1e-6);
        }
    }
    assert!((pvs.iter().sum::<f64>() - seasoned.npv(market)?).abs() < 1e-6);
    Ok(())
}

// --- 6. A stress in the quotes the desk trades --------------------------------
// Move every par quote up 25bp and bootstrap again. To first order the book's
// P&L is DV01 times the move; the rest is convexity. The scenario hands back a
// new book on the shocked market and leaves the base book as it was.
fn stress(book: &Book, market: &MarketContext, dv01: f64) -> Result<()> {
    let book = book.clone().attach_market(market.clone());
    let up = book.under(
        &Scenario::new("+25bp").shift(
            "rate_quotes(discount(USD))".parse::<helixrs::Selector>()?,
            0.0025,
        ),
        MARKET_DATE,
    )?;
    let pnl = up.npv(MARKET_DATE)? - book.npv(MARKET_DATE)?;
    println!(
        "+25bp in the quotes: P&L {pnl:.2} against DV01 x 25 = {:.2}",
        dv01 * 25.0
    );
    assert!(
        (pnl - dv01 * 25.0).abs() <= 0.05 * (dv01 * 25.0).abs(),
        "first order within convexity"
    );
    let by_trade = book
        .trades()
        .iter()
        .map(|t| Ok(t.instrument.npv(market)? * t.quantity))
        .sum::<std::result::Result<f64, PricingError>>()?;
    assert_eq!(book.npv(MARKET_DATE)?, by_trade);
    Ok(())
}

// --- 7. What the morning's print made ---------------------------------------
// Friday 30 October's print came out on the morning of 2 November. Last night
// the seasoned trade projected that day off the curve; now it is known. The
// reset P&L reads that one step per print: the forecast the print replaced,
// the print, the move, the trade's sensitivity to that day, and the P&L. The
// P&L explain walks the same step first, before any curve move.
fn reset(book: &Book, market: &MarketContext) -> Result<()> {
    let (_, published, print) = USD_SOFR_PRINTS[USD_SOFR_PRINTS.len() - 1];
    let last_night = marked(&USD_SOFR_PRINTS[..USD_SOFR_PRINTS.len() - 1])?;
    let reset = reset_pnl(book, &last_night, market)?;
    let row = reset.records();
    println!("{row}");
    assert_eq!(row["date"].dates().expect("dates"), [Some(published)]);
    assert_eq!(row["print"].numbers().expect("numbers"), [print]);
    let (move_bp, risk_bp, pnl) = (
        row["move_bp"].numbers().expect("numbers")[0],
        row["risk_bp"].numbers().expect("numbers")[0],
        row["pnl"].numbers().expect("numbers")[0],
    );
    assert!((move_bp * risk_bp - pnl).abs() <= 1e-3 * pnl.abs().max(1.0));
    let legs = explain_pnl(book, &last_night, market, &default_order())?.records();
    assert_eq!(legs["axis"].text().expect("text")[0], "resets");
    assert_eq!(legs["value"].numbers().expect("numbers")[0], reset.total);
    println!(
        "the 30 October print made {:.2}; the explain's first leg carries it",
        reset.total
    );
    Ok(())
}

fn main() -> Result<()> {
    let sofr = template("USD-SOFR-OIS")?;
    let market = mark_the_curve()?;
    let seasoned = seasoned_trade(&sofr)?;
    let new = new_trade(&sofr, &market)?;
    let book = Book::new()
        .add("SOFR-5Y-RCV", seasoned.clone(), 1.0)
        .add("SOFR-2Y2Y-PAY", new, 1.0);
    let dv01 = risk(&book, &market)?;
    cashflows(&seasoned, &market)?;
    stress(&book, &market, dv01)?;
    reset(&book, &market)
}
