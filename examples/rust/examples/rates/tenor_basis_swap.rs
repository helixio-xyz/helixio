//! An €STR against EURIBOR 3M tenor basis swap at the 2 November 2026 close
//! — the Rust twin of `examples/python/rates/tenor_basis_swap.py`, step for
//! step on the same verbs.
//!
//! What it is: a tenor basis swap exchanges two floating rates in one
//! currency, here compounded €STR against three-month EURIBOR, one leg
//! carrying a fixed spread. EURIBOR is an unsecured term rate and fixes above
//! the overnight rate, so the €STR leg needs a positive spread to be worth the
//! same. Desks use the swap to move risk between the two curves, and the
//! spread it trades at is the market's price of that gap.
//!
//! Convention: EUR €STR against EURIBOR 3M (the `EUR-ESTR-EURIBOR-BASIS`
//! template). Both legs pay quarterly on Act/360 over the same accrual dates;
//! the €STR leg compounds the daily prints, the EURIBOR leg fixes two TARGET
//! days before each period. By default the holder receives €STR plus the
//! spread and pays EURIBOR flat. Python moves the spread with `spread_leg=`;
//! Rust passes the template's two legs the other way round to `from_legs`.
//!
//! What it shows:
//!   1. the EUR close builds two projection curves on one discount curve;
//!   2. the par spread is the spread at which the swap is worth nothing;
//!   3. value is linear in the spread: the slope is the spread leg's annuity;
//!   4. moving the spread to the EURIBOR leg flips its sign;
//!   5. the cashflows: two legs on their own indices, summing to the value;
//!   6. the risk sits on the two projection curves and nearly cancels.
//!
//! Market: `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and
//! `EUR_ESTR_PRINTS` (synthetic) from the shared market in `src/lib.rs`.
//!
//! Run:  cargo run -p helixio-examples --example rates-tenor_basis_swap

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::BTreeMap;

use helixio_examples::{EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE, fixings, quote_sheet};
use helixrs::statics::templates::TenorBasisTemplate;
use helixrs::trading::presets::{DV01, DV01_BY_CURVE};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, MarketContext, TenorBasisSwap, market_data_needs,
    report_records, template,
};

/// Five years from spot (two TARGET days after the close) on 60 million euros.
const START: Date = date(2026, 11, 4);
const END: Date = date(2031, 11, 4);
const NOTIONAL: f64 = 60e6;

/// The swap at `spread`, received on the €STR leg against EURIBOR flat.
fn tenor_basis_swap(basis: &TenorBasisTemplate, spread: f64) -> Result<AnyInstrument> {
    let swap = TenorBasisSwap::from_template(basis, START, END, NOTIONAL, spread)?;
    Ok(AnyInstrument::from(swap))
}

// --- 1. Mark the EUR curves ----------------------------------------------------
// €STR OIS quotes solve the €STR curve, which both discounts collateralised
// euros and projects €STR. EURIBOR 3M swap quotes solve the EURIBOR curve on
// top of it. The basis swap reads both projections: their difference is the
// basis it prices.
fn mark_the_curves(basis: &TenorBasisTemplate) -> Result<MarketContext> {
    let market = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[EUR_ESTR_PRINTS])?)
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?;
    let flat = tenor_basis_swap(basis, 0.0)?;
    let needs = market_data_needs(&flat)?.needs();
    println!("the swap reads: {needs:?}");
    let has = |role: &str, key: &str| needs.iter().any(|(r, k)| r == role && k == key);
    assert!(has("projection", "EUR-ESTR") && has("second_projection", "EUR-EURIBOR-3M"));
    Ok(market)
}

// --- 2. The par spread --------------------------------------------------------
// With no spread, receiving €STR and paying EURIBOR loses money: EURIBOR fixes
// higher. The par spread is the margin on the €STR leg that makes the swap
// worth nothing; it is positive, and it is the number a basis trader quotes.
fn par_spread(basis: &TenorBasisTemplate, market: &MarketContext) -> Result<(f64, AnyInstrument)> {
    let flat = tenor_basis_swap(basis, 0.0)?;
    let spread = flat.par_spread(market)?;
    let at_par = tenor_basis_swap(basis, spread)?;
    println!(
        "at zero spread {:.2}; par spread {:.3}bp; at par {:.6}",
        flat.npv(market)?,
        spread * 1e4,
        at_par.npv(market)?
    );
    assert!(flat.npv(market)? < 0.0 && 0.0 < spread);
    assert!(at_par.npv(market)?.abs() < 1e-6);
    Ok((spread, at_par))
}

// --- 3. Linear in the spread --------------------------------------------------
// The spread is a fixed margin paid on the €STR leg's schedule, so every basis
// point of it is worth that leg's annuity, at any spread. The value of a swap
// struck at any spread is the gap to par times that annuity.
fn linear(basis: &TenorBasisTemplate, market: &MarketContext, spread: f64) -> Result<()> {
    let at = |s: f64| -> Result<f64> { Ok(tenor_basis_swap(basis, s)?.npv(market)?) };
    let annuity = (at(0.0001)? - at(0.0)?) / 1e-4;
    println!("one basis point of spread is worth {:.2}", annuity * 1e-4);
    assert!(((at(0.0021)? - at(0.0020)?) / 1e-4 - annuity).abs() < 1e-3);
    assert!((at(0.0015)? - (0.0015 - spread) * annuity).abs() < 1e-3);
    Ok(())
}

// --- 4. The spread on the other leg -------------------------------------------
// Some desks quote the basis as EURIBOR plus a (negative) spread against €STR
// flat. Naming the EURIBOR index with `spread_leg=` books it that way: the
// holder now receives EURIBOR plus the spread. The two legs share their dates
// and day count, so the annuity is the same and the par spread is the same
// size with the opposite sign.
fn other_leg(basis: &TenorBasisTemplate, market: &MarketContext, spread: f64) -> Result<()> {
    let moved = TenorBasisSwap::from_legs(&basis.base, &basis.spread, START, END, NOTIONAL, 0.0)?;
    let other = AnyInstrument::from(moved).par_spread(market)?;
    println!("par spread on EURIBOR {:.3}bp", other * 1e4);
    assert!(other < 0.0 && 0.0 < spread);
    assert!((other + spread).abs() < 1e-8);
    Ok(())
}

// --- 5. The cashflows ---------------------------------------------------------
// One row per quarterly coupon on each leg, each tagged with the index it
// pays. The €STR leg is received and the EURIBOR leg paid; the legs have the
// same number of coupons, and every row's pv adds up to the swap's value.
fn cashflows(at_par: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let table = at_par.cashflow_records(market)?;
    println!("{table}");
    let (indices, directions, pvs) = (
        table["index"].text().expect("text"),
        table["direction"].text().expect("text"),
        table["pv"].numbers().expect("numbers"),
    );
    let mut legs: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for i in 0..table.len() {
        *legs
            .entry((indices[i].as_str(), directions[i].as_str()))
            .or_default() += 1;
    }
    println!("coupons per leg: {legs:?}");
    let keys: Vec<_> = legs.keys().copied().collect();
    assert_eq!(keys, [("EUR-ESTR", "receive"), ("EUR-EURIBOR-3M", "pay")]);
    assert!(
        legs.values().all(|n| Some(n) == legs.values().next()),
        "both legs pay on the same quarterly dates"
    );
    assert!((pvs.iter().sum::<f64>() - at_par.npv(market)?).abs() < 1e-6);
    Ok(())
}

// --- 6. Risk on two curves ----------------------------------------------------
// A parallel move in all rates barely touches a basis swap: what it gains on
// the €STR projection it loses on the EURIBOR one. Its real exposure is to
// the gap between the two curves, which DV01 by curve shows as two large,
// opposite numbers whose sum is the small total.
fn risk(at_par: AnyInstrument, market: &MarketContext) -> Result<()> {
    let today = MARKET_DATE;
    let book = Book::new()
        .add("ESTR-EURIBOR-5Y", at_par, 1.0)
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
    let by_curve: Vec<(&str, f64)> = (0..report.len())
        .filter(|&i| measures[i] == "DV01_BY_CURVE")
        .map(|i| (curves[i].as_str(), values[i]))
        .collect();
    let on = |curve: &str| {
        by_curve
            .iter()
            .find(|(c, _)| *c == curve)
            .map(|(_, v)| *v)
            .expect("a row")
    };
    let (estr, euribor) = (on("projection(EUR-ESTR)"), on("projection(EUR-EURIBOR-3M)"));
    assert!(estr > 0.0 && 0.0 > euribor, "receive €STR, pay EURIBOR");
    assert!(
        dv01.abs() < 0.01 * estr.abs().min(euribor.abs()),
        "the two projections nearly cancel"
    );
    assert!(
        (by_curve.iter().map(|(_, v)| v).sum::<f64>() - dv01).abs() < 1e-6 * estr.abs().max(1.0)
    );
    Ok(())
}

fn main() -> Result<()> {
    let AnyTemplate::TenorBasis(basis) = template("EUR-ESTR-EURIBOR-BASIS")? else {
        unreachable!("a tenor basis template")
    };
    let market = mark_the_curves(&basis)?;
    let (spread, at_par) = par_spread(&basis, &market)?;
    linear(&basis, &market, spread)?;
    other_leg(&basis, &market, spread)?;
    cashflows(&at_par, &market)?;
    risk(at_par, &market)
}
