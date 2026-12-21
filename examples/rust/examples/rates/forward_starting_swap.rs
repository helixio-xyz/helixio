//! A USD SOFR 2Y2Y forward-starting swap on the 2 November 2026 close, in six
//! steps — the Rust twin of `examples/python/rates/forward_starting_swap.py`,
//! step for step on the same verbs.
//!
//! What it is: a forward-starting overnight-indexed swap, a two-year SOFR swap
//! whose first accrual day is two years after spot. A desk trades it to take a
//! view on, or hedge, the rate the market expects two to four years out
//! without carrying the next two years' rate risk. Here the desk pays fixed on
//! it, so it gains if that forward rate rises.
//!
//! Convention: USD SOFR OIS spot is two New York business days after the trade
//! date. A forward tenor "2Y2Y" starts two years after spot and runs two years
//! from there, each end rolled to a New York business day. Both legs pay
//! annually, two business days after each period ends; the fixed leg accrues
//! Act/360 and the floating leg compounds daily SOFR over the period.
//!
//! What it shows:
//! 1. one ladder of quotes (cash, the policy meeting, futures, swaps) marks
//!    one curve, and every quote reprices on it;
//! 2. the forward start rolls off spot to business days, and the draft knows;
//! 3. the value is the par spread on the annuity, and the cashflows add up;
//! 4. the forward rate is what two spot swaps imply between their ends;
//! 5. risk lives in the quotes at the swap's two ends and nowhere past them;
//! 6. a misread front quote reprices just as well, moves the front forwards,
//!    and barely touches a forward two years out.
//!
//! Market: `USD_SOFR_LADDER` (made-up closes for every segment the USD recipe
//! builds from) from the shared market in `src/lib.rs`. The trade terms are
//! made up.
//!
//! Run:  cargo run -p helixio-examples --example rates-forward_starting_swap

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::HashMap;

use helixio_examples::{MARKET_DATE, USD_SOFR_LADDER, quote_sheet};
use helixrs::trading::presets::{DV01, NPV, PAR_LADDER};
use helixrs::{
    AnyInstrument, AnyTemplate, Book, CalibrationInstrument, Currency, Locator, MarketContext,
    QuoteSheet, Side, Termination, WindowEnd, YieldCurve, report_records, template,
};

const NOTIONAL: f64 = 50e6;
/// Made-up trade term: the desk pays 3.70% against SOFR.
const FIXED: f64 = 0.0370;
/// Two New York business days after Monday 2 November.
const SPOT: Date = date(2026, 11, 4);

/// The ladder's own rows of one template, in sheet order.
fn rows_of(
    template: &str,
) -> impl Iterator<Item = &'static (&'static str, &'static str, f64)> + '_ {
    USD_SOFR_LADDER
        .iter()
        .filter(move |(t, _, _)| *t == template)
}

/// A calibration instrument's column label, the label Python's `CalibrationInstrument.label()` reads.
fn label(calibration_instrument: &CalibrationInstrument) -> String {
    calibration_instrument.column_label()
}

/// The `discount(USD)` forward from `start` to `end` on `market`.
fn forward(market: &MarketContext, start: Date, end: Date) -> Result<f64> {
    let (curve, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the market holds the USD discount curve");
    Ok(curve.view::<f64>().forward_rate(start, end)?)
}

// --- 1. Mark the curve from the ladder -----------------------------------------
// A USD desk's front end is quoted in several instruments, each the most liquid
// for its horizon: a one-week deposit, the policy-meeting swap that covers the
// window after the 9 December FOMC decision, three SOFR futures quoted as a
// price (100 minus the rate), then par OIS from two years out. The USD recipe
// names which template builds each segment; the sheet says where. Each quote
// binds to a calibration instrument, a real instrument with its quote declared, and an OIS both
// discounts and projects on the one curve they solve. A future is solved as a
// rate with no convexity adjustment: a modelling choice, stated rather than
// hidden.
fn mark_the_curve(base: &MarketContext) -> Result<MarketContext> {
    let sheet = quote_sheet(&[USD_SOFR_LADDER])?;
    println!("the USD recipe: {}", base.recipe(Currency::USD)?);
    let market = base.with_recipe_quotes(Currency::USD, &sheet)?;
    let calibration_instruments =
        base.recipe_calibration_instruments(&Currency::USD.into(), &sheet)?;
    assert_eq!(
        calibration_instruments.len(),
        USD_SOFR_LADDER.len(),
        "one calibration instrument per quote"
    );
    let mut contents = market.contents();
    contents.sort();
    assert_eq!(
        contents,
        [
            ("discount", "USD".to_owned()),
            ("projection", "USD-SOFR".to_owned())
        ]
    );
    for calibration_instrument in &calibration_instruments {
        let value = calibration_instrument.instrument.npv(&market)?;
        println!(
            "  {:>16}  reprices to {value:+.1e}",
            label(calibration_instrument)
        );
        assert!(
            value.abs() < 1e-9,
            "{} must reprice on the curve it solved",
            label(calibration_instrument)
        );
    }
    Ok(market)
}

// --- 2. Strike the 2Y2Y -----------------------------------------------------------
// The desk says "2Y2Y"; the template turns that into dates. Spot is Wednesday 4
// November 2026; two years on is Saturday 4 November 2028, which rolls to the
// following Monday, and the swap runs two years from there. The fixed rate is
// a term of the trade: struck off-market here, so the swap has a value.
fn strike(sofr: &AnyTemplate) -> Result<AnyInstrument> {
    let swap = sofr
        .swap(MARKET_DATE)?
        .with_maturity("2Y2Y".parse::<Termination>()?)?
        .with_notional(NOTIONAL)
        .with_side(Side::Payer)
        .with_fixed_rate(FIXED)
        .build()?;
    let dates = swap.contract_dates();
    let (effective, termination) = (dates[0].1, dates[1].1);
    println!("\n2Y2Y payer: {effective} to {termination}");
    let two_years_on = date(SPOT.year() + 2, SPOT.month(), SPOT.day());
    assert!(effective >= two_years_on, "starts two years after spot");
    assert!(
        effective.weekday().to_monday_zero_offset() < 5
            && termination.weekday().to_monday_zero_offset() < 5,
        "business days"
    );
    assert!(
        (effective - two_years_on).get_days() <= 3,
        "rolled, not moved"
    );
    Ok(swap)
}

// --- 3. The value is the par spread on the annuity -------------------------------
// A swap's annuity is what one unit of fixed rate is worth: the sum of each
// fixed period's year fraction times its discount factor. The par rate is the
// fixed rate that makes the swap worth nothing, so an off-market payer is worth
// (par - fixed) x annuity x notional. The cashflow table is the valuation: each
// fixed coupon is notional x rate x year fraction, and the row PVs sum to the
// NPV. Each period pays two business days after it ends, so the discount
// factor is read on the payment date, not the accrual end.
fn the_value(swap: &AnyInstrument, market: &MarketContext) -> Result<f64> {
    let npv = swap.npv(market)?;
    let par = swap.par_rate(market)?;
    let table = swap.cashflow_records(market)?;
    println!("{table}");
    let (kinds, taus, amounts, pvs, ends, pays) = (
        table["kind"].text().expect("text"),
        table["year_fraction"].numbers().expect("numbers"),
        table["amount"].numbers().expect("numbers"),
        table["pv"].numbers().expect("numbers"),
        table["accrual_end"].dates().expect("dates"),
        table["payment_date"].dates().expect("dates"),
    );
    let fixed_rows: Vec<usize> = (0..table.len()).filter(|&i| kinds[i] == "Fixed").collect();
    for &i in &fixed_rows {
        assert!((amounts[i] - NOTIONAL * FIXED * taus[i]).abs() < 1e-6);
        assert!(pays[i] > ends[i], "paid after the period ends");
    }
    assert!(
        (pvs.iter().sum::<f64>() - npv).abs() < 1e-6,
        "the rows are the valuation"
    );
    // The payer pays fixed: negative PVs.
    let annuity = -fixed_rows.iter().map(|&i| pvs[i]).sum::<f64>() / FIXED;
    println!(
        "NPV {npv:.2}  par {:.5}%  annuity {annuity:.0} per unit rate",
        par * 100.0
    );
    assert!(
        (npv - (par - FIXED) * annuity).abs() < 1e-3,
        "the value is the par spread on the annuity"
    );
    assert_eq!(npv > 0.0, par > FIXED, "a payer below par is in the money");
    Ok(par)
}

// --- 4. The forward from two spot swaps ------------------------------------------
// A 4Y swap is a 2Y swap followed by a 2Y2Y: the same days, in two pieces. So
// the 4Y par rate times its annuity is the 2Y's plus the forward's, and the
// forward par rate is the annuity-weighted difference of two spot rates:
//   S(2Y2Y) = (S(4Y) A(4Y) - S(2Y) A(2Y)) / (A(4Y) - A(2Y)).
// This is how a desk reads a forward off a screen of spot swaps. It holds to a
// fraction of a basis point here, not exactly, because the forward rolls its
// periods off its own start (the Monday) while the spot swaps roll off spot (the
// 4th): a couple of days of accrual shift between periods.
fn the_forward(sofr: &AnyTemplate, market: &MarketContext, par: f64) -> Result<()> {
    let spot_swap = |tenor: &str| -> Result<AnyInstrument> {
        Ok(sofr
            .swap(MARKET_DATE)?
            .with_maturity(tenor.parse::<Termination>()?)?
            .with_notional(1.0)
            .at_par(market)?)
    };
    let annuity_of = |trade: &AnyInstrument| -> Result<f64> {
        let rows = trade.cashflow_records(market)?;
        let (kinds, pvs) = (
            rows["kind"].text().expect("text"),
            rows["pv"].numbers().expect("numbers"),
        );
        let fixed: f64 = (0..rows.len())
            .filter(|&i| kinds[i] == "Fixed")
            .map(|i| pvs[i])
            .sum();
        Ok(fixed.abs() / trade.par_rate(market)?)
    };
    let (two, four) = (spot_swap("2Y")?, spot_swap("4Y")?);
    let (s2, s4) = (two.par_rate(market)?, four.par_rate(market)?);
    let (a2, a4) = (annuity_of(&two)?, annuity_of(&four)?);
    let implied = (s4 * a4 - s2 * a2) / (a4 - a2);
    println!(
        "\n2Y {:.5}%, 4Y {:.5}%: implied 2Y2Y {:.5}% against the swap's par {:.5}%",
        s2 * 100.0,
        s4 * 100.0,
        implied * 100.0,
        par * 100.0
    );
    assert!(
        (implied - par).abs() < 1e-5,
        "the forward is the spot swaps' difference, to the roll"
    );
    assert_eq!(
        par > s4,
        s4 > s2,
        "a rising spot curve has the forward above the long spot"
    );
    Ok(())
}

// --- 5. Risk by the quotes the desk trades -------------------------------------
// The par ladder bumps each quote on the sheet and re-solves the curve. A payer
// forward is short the quote at its start and long the quotes around its end:
// raise the 2Y quote with the longer ones held, and the curve must lower the
// forward from two years on to keep those swaps at par, so the payer loses.
// Raise the 3Y or 5Y quote, bracketing the 4Y end, and the forward rises with
// them. The hedge is the classic one: receive 2Y, pay 3Y and 5Y. Nothing past
// 5Y carries risk, because nothing the swap reads lies past it, and the front
// quotes carry next to none, because the 2Y swap pins the start.
fn risk(swap: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let book = Book::new()
        .add("SOFR-2Y2Y-PAY", swap.clone(), 1.0)
        .attach_market(market.clone());
    let report = report_records(&book.report(&[NPV, DV01, PAR_LADDER], MARKET_DATE)?);
    println!("{report}");
    let (measures, labels, values) = (
        report["measure"].text().expect("text"),
        report["label"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let ladder: HashMap<&str, f64> = (0..report.len())
        .filter(|&i| measures[i] == "PAR_LADDER")
        .map(|i| (labels[i].as_str(), values[i]))
        .collect();
    assert!(
        ladder["2Y"] < 0.0 && 0.0 < ladder["3Y"] && ladder["5Y"] > 0.0,
        "short the start, long the end"
    );
    assert!(
        ladder["10Y"] == 0.0 && ladder["30Y"] == 0.0,
        "no risk past the 5Y quote"
    );
    let swaps: Vec<&str> = rows_of("USD-SOFR-OIS")
        .map(|(_, tenor, _)| *tenor)
        .collect();
    assert!(
        ladder
            .iter()
            .filter(|(label, _)| !swaps.contains(label))
            .all(|(_, v)| v.abs() < 1e-3 * ladder["2Y"].abs()),
        "the front barely matters"
    );
    Ok(())
}

// --- 6. Where the front of the sheet matters --------------------------------------
// The policy quote covers the window from the day after the 9 December decision
// to the next meeting. Write the same rate down as a swap from spot instead, a
// common keying slip, and every calibration instrument still reprices: a residual check cannot
// tell the two sheets apart. The front forwards can, and they move by basis
// points. The 2Y2Y barely moves, because the 2Y, 3Y and 5Y swaps pin its ends
// whatever the front looks like. The lesson cuts both ways: the sheet must be
// keyed right for front-end trades, and a forward is hedged where it lives.
fn the_front(
    base: &MarketContext,
    market: &MarketContext,
    swap: &AnyInstrument,
    par: f64,
) -> Result<()> {
    let policy = *rows_of("USD-SOFR-MeetingOIS")
        .next()
        .expect("a policy quote");
    let meeting = base
        .recipe_calibration_instruments(&Currency::USD.into(), &QuoteSheet::from_rows([policy])?)?
        .remove(0);
    let window_end = meeting.pillar;
    let mut misread = QuoteSheet::from_rows(
        USD_SOFR_LADDER
            .iter()
            .copied()
            .filter(|(t, _, _)| *t != "USD-SOFR-MeetingOIS"),
    )?;
    misread.push(
        "USD-SOFR-MeetingOIS",
        Locator::Window(WindowEnd::Date(SPOT), WindowEnd::Date(window_end)),
        policy.2,
    );
    let wrong = base.with_recipe_quotes(Currency::USD, &misread)?;
    for calibration_instrument in
        base.recipe_calibration_instruments(&Currency::USD.into(), &misread)?
    {
        assert!(
            calibration_instrument.instrument.npv(&wrong)?.abs() < 1e-9,
            "{} reprices on the misread sheet too",
            label(&calibration_instrument)
        );
    }
    let december = date(2026, 12, 10);
    let front_right = forward(market, SPOT, december)?;
    let front_wrong = forward(&wrong, SPOT, december)?;
    let (front_move, forward_move) = (front_wrong - front_right, swap.par_rate(&wrong)? - par);
    println!(
        "\nmisread policy quote: spot-to-December forward moves {:+.2}bp, the 2Y2Y par {:+.4}bp",
        front_move * 1e4,
        forward_move * 1e4
    );
    assert!(
        front_move.abs() > 10.0 * forward_move.abs(),
        "the front moves, the forward barely"
    );
    Ok(())
}

fn main() -> Result<()> {
    let base = MarketContext::new(MARKET_DATE);
    let sofr = template("USD-SOFR-OIS")?;
    let market = mark_the_curve(&base)?;
    let swap = strike(&sofr)?;
    let par = the_value(&swap, &market)?;
    the_forward(&sofr, &market, par)?;
    risk(&swap, &market)?;
    the_front(&base, &market, &swap, par)
}
