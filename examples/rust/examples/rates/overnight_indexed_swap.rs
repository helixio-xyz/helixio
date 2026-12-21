//! A USD SOFR overnight indexed swap at the 2 November 2026 close, in six
//! steps — the Rust twin of `examples/python/rates/overnight_indexed_swap.py`,
//! step for step on the same verbs.
//!
//! What it is: an overnight indexed swap (OIS) exchanges a fixed rate for the
//! daily overnight rate compounded over each period. With SOFR it is the
//! benchmark USD swap: the curve is quoted in it, collateral earns it, and
//! every other USD trade is discounted off the curve it builds.
//!
//! Convention: USD SOFR OIS (the `USD-SOFR-OIS` template). Spot is two New
//! York business days after the trade date; both legs pay annually, two
//! business days after each period ends (the payment lag that gives time to
//! compound the last print); the fixed leg accrues Act/360; the floating
//! coupon is the daily SOFR prints compounded over the period, each published
//! the next business morning.
//!
//! What it shows:
//!   1. one statement from the USD close and the published prints to a market;
//!   2. a fresh swap from spot reprices its own quote, and the payer mirrors
//!      the receiver;
//!   3. a seasoned swap needs every print since its start, and no other;
//!   4. the cashflows: paid after the period ends, and summing to the value;
//!   5. risk by quoted tenor: the ladder sums to the par DV01 and matches a
//!      1bp move in the quotes;
//!   6. a hedge from the ladder flattens the bucket it sits in.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS`
//! (synthetic) from the shared market in `src/lib.rs`.
//!
//! Run:  cargo run -p helixio-examples --example rates-overnight_indexed_swap

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{PAR_DV01, PAR_LADDER};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, MarketContext, Records, Scenario, Side,
    Termination, report_records, template,
};
use jiff::civil::{Date, date};

/// The SOFR OIS quote for `tenor` on the sheet.
fn sofr(tenor: &str) -> f64 {
    USD_SOFR_CLOSE
        .iter()
        .find(|(_, l, _)| *l == tenor)
        .map(|(_, _, q)| *q)
        .expect("quoted")
}

/// The rows of `measure` in a risk report, as `(label, value)`.
fn rows_of(report: &Records, measure: &str) -> Vec<(String, f64)> {
    let (measures, labels, values) = (
        report["measure"].text().expect("text"),
        report["label"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    (0..report.len())
        .filter(|&i| measures[i] == measure)
        .map(|i| (labels[i].clone(), values[i]))
        .collect()
}

fn bucket(ladder: &[(String, f64)], tenor: &str) -> f64 {
    ladder
        .iter()
        .find(|(t, _)| t == tenor)
        .map(|(_, v)| *v)
        .expect("a quoted tenor")
}

// --- 1. Mark the curve ---------------------------------------------------------
// A SOFR OIS both projects SOFR and is the instrument collateralised USD cash
// is discounted at, so one curve does both jobs: the USD recipe solves it so
// that every swap on the sheet prices to par. The prints are history the
// floating legs of seasoned trades have already accrued.
fn mark_the_curve() -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let curves: Vec<_> = market
        .contents()
        .into_iter()
        .filter(|(r, _)| *r != "fixing")
        .collect();
    println!(
        "market holds: {curves:?} + {} prints",
        USD_SOFR_PRINTS.len()
    );
    assert!(curves.iter().any(|(r, k)| *r == "discount" && k == "USD"));
    Ok(market)
}

// --- 2. A fresh swap from spot ------------------------------------------------
// A 10Y swap from spot is the 10Y quote itself, so its par rate is the quote.
// Struck off market, receiving 4.10% when par is lower is worth something, and
// paying it is worth exactly the opposite: the same two legs, the other way
// round.
fn fresh_swap(sofr_ois: &AnyTemplate, market: &MarketContext) -> Result<AnyInstrument> {
    let ten_year = sofr_ois
        .swap(MARKET_DATE)?
        .with_maturity("10Y".parse::<Termination>()?)?
        .with_notional(1e6);
    let fresh = ten_year.clone().at_par(market)?;
    let par = fresh.par_rate(market)?;
    let receive = ten_year
        .clone()
        .with_fixed_rate(0.0410)
        .with_side(Side::Receiver)
        .build()?
        .npv(market)?;
    let pay = ten_year
        .with_fixed_rate(0.0410)
        .with_side(Side::Payer)
        .build()?
        .npv(market)?;
    println!(
        "10Y par {:.5}% (sheet {:.5}%); receive 4.10%: {receive:.2}, pay: {pay:.2}",
        par * 100.0,
        sofr("10Y") * 100.0
    );
    assert!((par - sofr("10Y")).abs() < 1e-10);
    assert!(fresh.npv(market)?.abs() < 1e-9);
    assert!(receive > 0.0 && pay == -receive);
    Ok(fresh)
}

// --- 3. A seasoned swap needs every print since its start ---------------------
// Traded Thursday 15 October, so spot is Monday 19 October. Its first floating
// coupon compounds every SOFR print from that day to the period's end; the ten
// published up to Friday 30 October are fact, the rest are projected. The
// valuation asks for exactly those ten: not 2 November's own print, which is
// published only tomorrow morning.
fn seasoned_swap(sofr_ois: &AnyTemplate) -> Result<AnyInstrument> {
    let seasoned = sofr_ois
        .swap(date(2026, 10, 15))?
        .with_maturity("10Y".parse::<Termination>()?)?
        .with_notional(80e6)
        .with_fixed_rate(0.0381)
        .with_side(Side::Payer)
        .build()?;
    let dates = seasoned.contract_dates();
    let needed = seasoned.fixings_needed(MARKET_DATE);
    println!(
        "seasoned: {} to {}, needs {} prints",
        dates[0].1,
        dates[1].1,
        needed.len()
    );
    assert_eq!(dates[0], ("effective", date(2026, 10, 19)));
    let published: Vec<(String, Date)> = USD_SOFR_PRINTS
        .iter()
        .map(|(index, day, _)| ((*index).to_owned(), *day))
        .collect();
    assert_eq!(needed, published);
    Ok(seasoned)
}

// --- 4. The cashflows ---------------------------------------------------------
// One row per annual coupon on each leg. Each pays two business days after its
// accrual period ends, the lag that lets the last print be compounded before
// the cash moves. A fixed coupon is notional x rate x Act/360 fraction; the
// rows' present values add up to the swap's value.
fn cashflows(seasoned: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let table = seasoned.cashflow_records(market)?;
    println!("{table}");
    let (kinds, ends, paid) = (
        table["kind"].text().expect("text"),
        table["accrual_end"].dates().expect("dates"),
        table["payment_date"].dates().expect("dates"),
    );
    let (rates, taus, amounts, pvs) = (
        table["rate"].numbers().expect("numbers"),
        table["year_fraction"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    for i in 0..table.len() {
        assert!(paid[i] > ends[i], "paid after the period it accrues over");
        if kinds[i] == "Fixed" {
            assert!((amounts[i] - 80e6 * rates[i] * taus[i]).abs() < 1e-6);
        }
    }
    assert!((pvs.iter().sum::<f64>() - seasoned.npv(market)?).abs() < 1e-6);
    Ok(())
}

// --- 5. Risk by the tenors the desk quotes ------------------------------------
// The par ladder moves each quote on the sheet by 1bp in turn, re-solves the
// curve, and reprices: the risk a trader hedges with the swaps they can trade.
// A swap with ten years left loads almost all of it on the 10Y quote. Nothing
// past 10Y carries risk, since no cashflow reaches past it. The ladder adds up
// to the par DV01, which is what moving every quote 1bp together gives, to
// first order.
fn risk(book: &Book) -> Result<Vec<(String, f64)>> {
    let today = MARKET_DATE;
    let report = report_records(&book.report(&[PAR_DV01, PAR_LADDER], today)?);
    println!("{report}");
    let ladder = rows_of(&report, "PAR_LADDER");
    let par_dv01 = rows_of(&report, "PAR_DV01")[0].1;
    let moved = book
        .under(
            &Scenario::new("+1bp").shift(
                "rate_quotes(discount(USD))".parse::<helixrs::Selector>()?,
                0.0001,
            ),
            today,
        )?
        .npv(today)?
        - book.npv(today)?;
    println!("PAR_DV01 {par_dv01:.2}; every quote +1bp {moved:.2}");
    let tenors: Vec<&str> = ladder.iter().map(|(t, _)| t.as_str()).collect();
    let quoted: Vec<&str> = USD_SOFR_CLOSE.iter().map(|(_, l, _)| *l).collect();
    assert_eq!(tenors, quoted, "one row per quoted tenor");
    assert!((ladder.iter().map(|(_, v)| v).sum::<f64>() - par_dv01).abs() < 1e-6 * par_dv01.abs());
    assert!(
        ["15Y", "20Y", "30Y"]
            .iter()
            .all(|t| bucket(&ladder, t) == 0.0),
        "no risk past the last cashflow"
    );
    let largest = ladder
        .iter()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .expect("rows");
    assert_eq!(largest.0, "10Y");
    assert!((moved - par_dv01).abs() < 0.01 * par_dv01.abs());
    Ok(ladder)
}

// --- 6. A hedge from the ladder -----------------------------------------------
// To flatten the 10Y bucket the desk receives fixed on a fresh 10Y par swap,
// sized by the ratio of the two trades' 10Y risk. Risk is linear in quantity,
// so the hedged book carries none on the 10Y quote; what remains is the small
// curve risk from the seasoned swap's dates sitting two weeks off spot.
fn hedge(
    seasoned: AnyInstrument,
    fresh: AnyInstrument,
    ladder: &[(String, f64)],
    book: &Book,
    market: &MarketContext,
) -> Result<()> {
    let today = MARKET_DATE;
    let unit = Book::new()
        .add("unit", fresh.clone(), 1.0)
        .attach_market(market.clone());
    let per_unit = bucket(
        &rows_of(
            &report_records(&unit.report(&[PAR_LADDER], today)?),
            "PAR_LADDER",
        ),
        "10Y",
    );
    let quantity = -bucket(ladder, "10Y") / per_unit;
    let hedged = Book::new()
        .add("SOFR-10Y-PAY", seasoned, 1.0)
        .add("HEDGE-10Y", fresh, quantity)
        .attach_market(market.clone());
    let after = rows_of(
        &report_records(&hedged.report(&[PAR_LADDER], today)?),
        "PAR_LADDER",
    );
    let residual = bucket(&after, "10Y");
    println!("hedge: {quantity:.1} x 1mm 10Y par swaps; 10Y bucket after {residual:.6}");
    assert!(residual.abs() < 1e-6 * bucket(ladder, "10Y").abs());
    assert!(
        (hedged.npv(today)? - book.npv(today)?).abs() < 1e-6,
        "a par hedge costs nothing"
    );
    Ok(())
}

fn main() -> Result<()> {
    let sofr_ois = template("USD-SOFR-OIS")?;
    let market = mark_the_curve()?;
    let fresh = fresh_swap(&sofr_ois, &market)?;
    let seasoned = seasoned_swap(&sofr_ois)?;
    cashflows(&seasoned, &market)?;
    let book = Book::new()
        .add("SOFR-10Y-PAY", seasoned.clone(), 1.0)
        .attach_market(market.clone());
    let ladder = risk(&book)?;
    hedge(seasoned, fresh, &ladder, &book, &market)
}
