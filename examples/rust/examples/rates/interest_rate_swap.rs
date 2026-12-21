//! A EURIBOR 3M interest rate swap at the 2 November 2026 close, in six steps
//! — the Rust twin of `examples/python/rates/interest_rate_swap.py`, step for
//! step on the same verbs.
//!
//! What it is: the plain-vanilla swap. One side pays a fixed rate, the other
//! pays three-month EURIBOR, on the same notional, for a run of years. It is
//! the instrument the euro curve is quoted in, so a desk books it, strikes it
//! at par, reads its cashflows and hedges its delta every day.
//!
//! Convention: EUR EURIBOR 3M IRS (the `EUR-EURIBOR-3M-IRS` template). Spot
//! is two TARGET business days after the trade date; the fixed leg pays
//! annually on 30/360, the floating leg quarterly on Act/360; each EURIBOR
//! coupon fixes two TARGET days before its period starts. The market
//! discounts at €STR (the collateral rate) and projects EURIBOR off a separate
//! curve: two curves, one swap.
//!
//! What it shows:
//!   1. one statement from the EUR close to a market holding both curves;
//!   2. a new swap struck at par is worth nothing, and its par rate is the
//!      quote on the sheet;
//!   3. off market, payer is minus receiver and value is linear in the fixed
//!      rate: the slope is the annuity;
//!   4. the cashflows behind the value, which sum to it;
//!   5. a seasoned swap needs exactly its current EURIBOR fixing;
//!   6. delta by curve sums to DV01, and DV01 matches a 1bp bump.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and
//! `EUR_ESTR_PRINTS` (synthetic) from the shared market in `src/lib.rs`,
//! plus one EURIBOR 3M fixing held in this file.
//!
//! Run:  cargo run -p helixio-examples --example rates-interest_rate_swap

use helixio_examples::{EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE, Prints, fixings, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{DV01, DV01_BY_CURVE};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, MarketContext, ProductBuilder, Scenario, Side,
    Termination, report_records, template,
};
use jiff::civil::date;

// Made-up data for illustration, not a market record: the EURIBOR 3M fixing
// of Thursday 20 August 2026, which the seasoned swap in step 5 has accrued on.
const EURIBOR_FIXING: Prints = &[("EUR-EURIBOR-3M", date(2026, 8, 20), 0.02478)];

const NOTIONAL: f64 = 50e6;

/// The EURIBOR 3M swap quote for `tenor` on the EUR sheet.
fn euribor(tenor: &str) -> f64 {
    EUR_CLOSE
        .iter()
        .find(|(t, l, _)| *t == "EUR-EURIBOR-3M-IRS" && *l == tenor)
        .map(|(_, _, q)| *q)
        .expect("quoted")
}

/// A EUR market from the close, holding `prints`.
fn marked(prints: &[Prints]) -> Result<MarketContext> {
    Ok(MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(prints)?)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?)
}

// --- 1. Mark the EUR curves ----------------------------------------------------
// The EUR recipe reads the sheet in two layers. €STR OIS quotes solve the
// discount curve: a collateralised swap's cash earns €STR, so €STR is the rate
// its cashflows are discounted at. EURIBOR 3M swap quotes then solve the
// EURIBOR projection curve on top of that discount curve. EURIBOR carries bank
// credit and term premium over €STR, which is why its quotes sit some 15bp
// above the €STR ones at every tenor.
fn mark_the_curves() -> Result<MarketContext> {
    let market = marked(&[EUR_ESTR_PRINTS, EURIBOR_FIXING])?;
    let curves: Vec<_> = market
        .contents()
        .into_iter()
        .filter(|(role, _)| *role != "fixing")
        .collect();
    println!("curves: {curves:?}");
    assert!(curves.iter().any(|(r, k)| *r == "discount" && k == "EUR"));
    assert!(
        curves
            .iter()
            .any(|(r, k)| *r == "projection" && k == "EUR-EURIBOR-3M")
    );
    Ok(market)
}

// --- 2. A new swap struck at par -----------------------------------------------
// The template fixes the dates and legs; the desk picks tenor, notional and
// side; the one term the market decides, the fixed rate, is struck with
// `at_par`. A 7Y swap from spot is exactly the instrument behind the 7Y quote,
// so the curve built to reprice that quote gives it back as the par rate. On
// the market it was struck on, a par swap is worth nothing: that is the
// definition of par.
fn draft(irs: &AnyTemplate) -> Result<ProductBuilder> {
    Ok(irs
        .swap(MARKET_DATE)?
        .with_maturity("7Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL))
}

fn struck_at_par(irs: &AnyTemplate, market: &MarketContext) -> Result<(AnyInstrument, f64)> {
    let new = draft(irs)?.with_side(Side::Payer).at_par(market)?;
    let par = new.par_rate(market)?;
    println!("dates: {:?}", new.contract_dates());
    println!(
        "7Y payer struck at {:.5}% (sheet: {:.5}%), worth {:.2}",
        par * 100.0,
        euribor("7Y") * 100.0,
        new.npv(market)?
    );
    assert_eq!(
        new.contract_dates()[0],
        ("effective", date(2026, 11, 4)),
        "spot is T+2 TARGET"
    );
    assert!(
        (par - euribor("7Y")).abs() < 1e-10,
        "the curve reprices its own quote"
    );
    assert!(new.npv(market)?.abs() < 1e-6);
    Ok((new, par))
}

// --- 3. Off market: the mirror and the annuity --------------------------------
// A swap struck at any other rate is worth the gap to par times the annuity:
// the present value of 1 unit of fixed rate paid on the fixed schedule. The
// receiver of fixed gains when the struck rate is above par; the payer is the
// same two legs the other way round, so exactly the negative. Because the
// floating leg does not depend on the struck rate, value is linear in it: one
// basis point is worth the same at any strike.
fn off_market(irs: &AnyTemplate, market: &MarketContext, par: f64) -> Result<()> {
    let struck = |rate: f64, side: Side| -> Result<f64> {
        Ok(draft(irs)?
            .with_fixed_rate(rate)
            .with_side(side)
            .build()?
            .npv(market)?)
    };
    let receiver = struck(0.0250, Side::Receiver)?;
    let payer = struck(0.0250, Side::Payer)?;
    let annuity = (struck(0.0251, Side::Receiver)? - receiver) / 1e-4;
    let slope_high = (struck(0.0301, Side::Receiver)? - struck(0.0300, Side::Receiver)?) / 1e-4;
    println!("receive 2.50%: {receiver:.2}; pay 2.50%: {payer:.2}");
    println!(
        "annuity {annuity:.0} per unit of rate ({:.2} per bp)",
        annuity * 1e-4
    );
    assert_eq!(payer, -receiver);
    assert!(receiver < 0.0, "receiving below par gives value away");
    assert!(
        (annuity - slope_high).abs() < 1e-3,
        "value is linear in the fixed rate"
    );
    assert!((receiver - (0.0250 - par) * annuity).abs() < 1e-3);
    Ok(())
}

// --- 4. The cashflows behind the value ----------------------------------------
// One row per coupon. A fixed coupon is notional x rate x year fraction; a
// EURIBOR coupon is notional x projected fixing x Act/360 fraction. Each row's
// pv is its amount, signed by direction, times the discount factor to its
// payment date, and the rows add up to the swap's value. The first EURIBOR
// coupon fixes today, two TARGET days before spot; the market holds no
// EURIBOR print for today, so that one is projected off the curve too.
fn cashflows(new: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let table = new.cashflow_records(market)?;
    println!("{table}");
    let (kinds, directions, fixing_dates) = (
        table["kind"].text().expect("text"),
        table["direction"].text().expect("text"),
        table["fixing_date"].dates().expect("dates"),
    );
    let (rates, taus, amounts, dfs, pvs) = (
        table["rate"].numbers().expect("numbers"),
        table["year_fraction"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
        table["discount_factor"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
    );
    for i in 0..table.len() {
        let sign = if directions[i] == "receive" {
            1.0
        } else {
            -1.0
        };
        assert!(
            (amounts[i] - NOTIONAL * rates[i] * taus[i]).abs() < 1e-6,
            "coupon = N x rate x tau"
        );
        assert!((pvs[i] - sign * amounts[i] * dfs[i]).abs() < 1e-6);
    }
    let first_ibor = kinds
        .iter()
        .position(|k| k == "Ibor")
        .expect("a EURIBOR coupon");
    assert_eq!(fixing_dates[first_ibor], Some(MARKET_DATE));
    assert!((pvs.iter().sum::<f64>() - new.npv(market)?).abs() < 1e-6);
    Ok(())
}

// --- 5. A seasoned swap needs its current fixing ------------------------------
// Traded on 20 August, the swap started on 24 August and its current EURIBOR
// coupon fixed on the trade date itself. That print is history, not a forecast,
// so the valuation asks for it, and for no other: earlier fixings belong to no
// live coupon and later ones are still projected.
fn seasoned(irs: &AnyTemplate, market: &MarketContext) -> Result<()> {
    let (index, day, print) = EURIBOR_FIXING[0];
    let seasoned = irs
        .swap(date(2026, 8, 20))?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(30e6)
        .with_fixed_rate(0.0249)
        .with_side(Side::Receiver)
        .build()?;
    let needed = seasoned.fixings_needed(MARKET_DATE);
    println!("the seasoned swap needs: {needed:?}");
    assert_eq!(needed, [(index.to_owned(), day)]);
    let refused = seasoned
        .npv(&marked(&[])?)
        .expect_err("a seasoned swap must refuse to value without its fixing");
    println!("without it: {refused}");
    let current = seasoned.cashflow_records(market)?;
    let (kinds, fixing_dates, rates) = (
        current["kind"].text().expect("text"),
        current["fixing_date"].dates().expect("dates"),
        current["rate"].numbers().expect("numbers"),
    );
    let fixed_by_print: Vec<f64> = (0..current.len())
        .filter(|&i| kinds[i] == "Ibor" && fixing_dates[i] == Some(day))
        .map(|i| rates[i])
        .collect();
    println!(
        "seasoned receiver worth {:.2}; current coupon at {:.5}%",
        seasoned.npv(market)?,
        fixed_by_print[0] * 100.0
    );
    assert_eq!(fixed_by_print, [print], "the live coupon pays the print");
    Ok(())
}

// --- 6. Delta by curve, and DV01 against a bump -------------------------------
// DV01 is the value change for a 1bp parallel rise in zero rates. Split by
// curve, a par payer's risk sits almost wholly on the EURIBOR projection: a
// higher forward raises every floating coupon it receives. The discount
// curve's share is small because at par the two legs' present values are equal
// and discounting moves them nearly together. The pieces add up to the total,
// and the total is what bumping every curve 1bp and repricing gives, to first
// order.
fn risk(new: AnyInstrument, market: &MarketContext) -> Result<()> {
    let today = MARKET_DATE;
    let book = Book::new()
        .add("EUR-7Y-PAY", new, 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[DV01, DV01_BY_CURVE], today)?);
    println!("{report}");
    let (measures, curves, values) = (
        report["measure"].text().expect("text"),
        report["curve"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let dv01 = (0..report.len())
        .find(|&i| measures[i] == "DV01")
        .map(|i| values[i])
        .expect("a DV01 row");
    let on = |curve: &str| {
        (0..report.len())
            .find(|&i| measures[i] == "DV01_BY_CURVE" && curves[i] == curve)
            .map_or(0.0, |i| values[i])
    };
    let by_curve: f64 = (0..report.len())
        .filter(|&i| measures[i] == "DV01_BY_CURVE")
        .map(|i| values[i])
        .sum();
    let bumped = book
        .under(
            &Scenario::new("+1bp").shift("rate".parse::<helixrs::Selector>()?, 0.0001),
            today,
        )?
        .npv(today)?
        - book.npv(today)?;
    println!("DV01 {dv01:.2}; +1bp on every curve {bumped:.2}");
    assert!(dv01 > 0.0, "a payer gains when rates rise");
    assert!((by_curve - dv01).abs() < 1e-6 * dv01.abs());
    assert!(on("projection(EUR-EURIBOR-3M)").abs() > 10.0 * on("discount(EUR)").abs());
    assert!(
        (bumped - dv01).abs() < 0.01 * dv01.abs(),
        "first order within convexity"
    );
    Ok(())
}

fn main() -> Result<()> {
    let irs = template("EUR-EURIBOR-3M-IRS")?;
    let market = mark_the_curves()?;
    let (new, par) = struck_at_par(&irs, &market)?;
    off_market(&irs, &market, par)?;
    cashflows(&new, &market)?;
    seasoned(&irs, &market)?;
    risk(new, &market)
}
