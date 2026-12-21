//! A EURIBOR 3M forward rate agreement at the 2 November 2026 close, in six
//! steps — the Rust twin of `examples/python/rates/fra.py`, step for step on
//! the same verbs.
//!
//! What it is: a forward rate agreement (FRA) locks in a borrowing rate for
//! one future period. The buyer pays a struck rate and receives the EURIBOR
//! fixing for that period, on a notional that is never exchanged: only the
//! difference changes hands. A "3x6" starts three months after spot and runs
//! one index tenor, to six months. FRAs are how a desk trades and hedges the
//! front of the EURIBOR curve one quarter at a time.
//!
//! Convention: EUR EURIBOR 3M FRA (the `EUR-EURIBOR-3M-FRA` template). The
//! period starts the stated tenor after spot (two TARGET days after the trade
//! date) and runs three months, Modified Following; EURIBOR fixes two TARGET
//! days before it starts; Act/360. The difference is settled at the start of
//! the period, discounted by the fixing itself: N x tau x (F - K) / (1 + tau x F).
//!
//! What it shows:
//!   1. the EUR close builds the EURIBOR projection a FRA reads;
//!   2. the contract: its period, its fixing date, and no fixing needed yet;
//!   3. its forward, its value, the buyer as the seller's mirror, and zero
//!      value at the forward;
//!   4. the settlement amount by hand from its one cashflow row;
//!   5. the FRA forward is the coupon a swap projects for the same quarter;
//!   6. its risk sits on the projection curve and matches a 1bp bump.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and
//! `EUR_ESTR_PRINTS` (synthetic) from the shared market in `src/lib.rs`.
//!
//! Run:  cargo run -p helixio-examples --example rates-fra

use helixio_examples::{EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE, fixings, quote_sheet};
use helixrs::Result;
use helixrs::statics::templates::FraTemplate;
use helixrs::trading::presets::{DV01, DV01_BY_CURVE};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, ForwardRateAgreement, MarketContext, Period,
    Scenario, Termination, market_data_needs, report_records, template,
};
use jiff::civil::Date;

const NOTIONAL: f64 = 25e6;
const STRUCK: f64 = 0.0240;

/// The 3x6 at `rate`, bought (pay fixed) or sold.
fn three_by_six(fras: &FraTemplate, rate: f64, seller: bool) -> Result<AnyInstrument> {
    let fra = ForwardRateAgreement::from_template(
        fras,
        MARKET_DATE,
        Some("3M".parse::<Period>()?),
        NOTIONAL,
        rate,
    );
    Ok(AnyInstrument::Fra(if seller {
        fra.with_side(helixrs::Side::Receiver)
    } else {
        fra
    }))
}

/// The date the contract names `name`.
fn named(fra: &AnyInstrument, name: &str) -> Date {
    fra.contract_dates()
        .into_iter()
        .find(|(n, _)| *n == name)
        .map(|(_, d)| d)
        .expect("a contract date")
}

// --- 1. Mark the EUR curves ----------------------------------------------------
// A FRA reads two curves: the EURIBOR 3M projection for the forward fixing,
// and the €STR discount curve for the settlement it pays at the period's
// start. The EUR recipe solves both from the close.
fn mark_the_curves(buyer: &AnyInstrument) -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[EUR_ESTR_PRINTS])?)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let needs = market_data_needs(buyer)?.needs();
    println!("the FRA reads: {needs:?}");
    assert!(
        needs
            .iter()
            .any(|(r, k)| r == "projection" && k == "EUR-EURIBOR-3M")
    );
    Ok(market)
}

// --- 2. The contract ----------------------------------------------------------
// Three months after spot (4 November) the period starts on 4 February 2027
// and runs to 4 May; EURIBOR for it fixes two TARGET days earlier. Until that
// day the fixing is a forecast, so a FRA traded today needs no print.
fn contract(buyer: &AnyInstrument) {
    println!("3x6: {:?}", buyer.contract_dates());
    assert!(named(buyer, "fixing_date") < named(buyer, "accrual_start"));
    assert!(named(buyer, "accrual_start") < named(buyer, "accrual_end"));
    assert!(buyer.fixings_needed(MARKET_DATE).is_empty());
}

// --- 3. Forward, value, mirror ------------------------------------------------
// The forward is the EURIBOR fixing the curve projects for the period: the
// rate that makes the FRA worth nothing, so it is its par rate. Buying at a
// struck rate below the forward gains; the seller holds the same contract the
// other way round and is worth exactly the opposite.
fn forward_and_value(
    fras: &FraTemplate,
    buyer: &AnyInstrument,
    market: &MarketContext,
) -> Result<f64> {
    let forward = buyer.par_rate(market)?;
    let npv = buyer.npv(market)?;
    let seller = three_by_six(fras, STRUCK, true)?.npv(market)?;
    let fair = three_by_six(fras, forward, false)?.npv(market)?;
    println!(
        "forward {:.5}%; buyer at 2.40% worth {npv:.2}; seller {seller:.2}",
        forward * 100.0
    );
    assert!(
        (forward - STRUCK) * npv > 0.0,
        "the buyer gains when the forward is above the strike"
    );
    assert_eq!(seller, -npv);
    assert!(fair.abs() < 1e-6);
    Ok(forward)
}

// --- 4. The settlement by hand ------------------------------------------------
// A FRA has one cashflow: the difference, paid when the period starts, so it
// is discounted over the period at the fixing itself (the "discounted
// settlement" of the FRA market). Then it is discounted to today on the €STR
// curve like any other payment.
fn settlement(buyer: &AnyInstrument, market: &MarketContext, forward: f64) -> Result<(f64, f64)> {
    let row = buyer.cashflow_records(market)?;
    println!("{row}");
    let number = |name: &str| row[name].numbers().expect("numbers")[0];
    let (tau, df, amount, pv) = (
        number("year_fraction"),
        number("discount_factor"),
        number("amount"),
        number("pv"),
    );
    let paid = row["payment_date"].dates().expect("dates")[0].expect("a payment date");
    let by_hand = NOTIONAL * tau * (forward - STRUCK) / (1.0 + tau * forward);
    println!("settlement {amount:.2}; by hand {by_hand:.2}; paid {paid}");
    assert_eq!(
        paid,
        named(buyer, "accrual_start"),
        "settled at the start of the period"
    );
    assert!((amount - by_hand).abs() < 1e-6);
    assert!((pv - by_hand * df).abs() < 1e-6 && (pv - buyer.npv(market)?).abs() < 1e-6);
    Ok((tau, df))
}

// --- 5. One curve projects FRAs and swaps alike -------------------------------
// A one-year EURIBOR swap's second floating coupon covers the very same
// quarter as the 3x6. Both read the same projection curve, so the swap's
// projected coupon rate is the FRA forward: a FRA strip and a swap's floating
// leg are the same forwards, packaged differently.
fn same_as_the_swap(buyer: &AnyInstrument, market: &MarketContext, forward: f64) -> Result<()> {
    let swap = template("EUR-EURIBOR-3M-IRS")?
        .swap(MARKET_DATE)?
        .with_maturity("1Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .at_par(market)?;
    let coupons = swap.cashflow_records(market)?;
    let (kinds, starts, rates) = (
        coupons["kind"].text().expect("text"),
        coupons["accrual_start"].dates().expect("dates"),
        coupons["rate"].numbers().expect("numbers"),
    );
    let start = Some(named(buyer, "accrual_start"));
    let same_quarter: Vec<f64> = (0..coupons.len())
        .filter(|&i| kinds[i] == "Ibor" && starts[i] == start)
        .map(|i| rates[i])
        .collect();
    println!(
        "the 1Y swap projects {:.5}% for the same quarter",
        same_quarter[0] * 100.0
    );
    assert!((same_quarter[0] - forward).abs() < 1e-12);
    Ok(())
}

// --- 6. Risk ------------------------------------------------------------------
// The buyer is long the forward rate: a 1bp rise in the EURIBOR curve is worth
// about notional x tau x 1bp, discounted. Almost all of it is projection risk;
// the discount curve moves only the small settlement. DV01 agrees with
// bumping every curve 1bp and repricing.
fn risk(buyer: AnyInstrument, market: &MarketContext, (tau, df): (f64, f64)) -> Result<()> {
    let today = MARKET_DATE;
    let book = Book::new()
        .add("FRA-3X6", buyer, 1.0)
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
            .map(|i| values[i])
            .expect("a row")
    };
    let bumped = book
        .under(
            &Scenario::new("+1bp").shift("rate".parse::<helixrs::Selector>()?, 0.0001),
            today,
        )?
        .npv(today)?
        - book.npv(today)?;
    let rule = NOTIONAL * tau * 1e-4 * df;
    println!("DV01 {dv01:.2}; N x tau x 1bp x df = {rule:.2}; +1bp bump {bumped:.2}");
    assert!(dv01 > 0.0);
    assert!(on("projection(EUR-EURIBOR-3M)").abs() > 100.0 * on("discount(EUR)").abs());
    assert!((dv01 - rule).abs() < 0.05 * dv01);
    assert!((bumped - dv01).abs() < 0.01 * dv01);
    Ok(())
}

fn main() -> Result<()> {
    let AnyTemplate::Fra(fras) = template("EUR-EURIBOR-3M-FRA")? else {
        unreachable!("a FRA template")
    };
    let buyer = three_by_six(&fras, STRUCK, false)?;
    let market = mark_the_curves(&buyer)?;
    contract(&buyer);
    let forward = forward_and_value(&fras, &buyer, &market)?;
    let settled = settlement(&buyer, &market, forward)?;
    same_as_the_swap(&buyer, &market, forward)?;
    risk(buyer, &market, settled)
}
