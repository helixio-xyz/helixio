//! Curve helpers at the 2 November 2026 close: three sets of calibration instruments a rates desk
//! builds by hand — the Rust twin of `examples/python/curves/curve_helpers.py`,
//! step for step on the same verbs.
//!
//! What it is: a curve is solved from instruments the desk can quote. A helper
//! (a calibration instrument) is one such instrument with its quote declared: a deposit, a
//! future, a swap, a policy-meeting swap, a year-end turn, an FX swap, a basis
//! swap. A recipe binds a quote sheet to calibration instruments for you; building them yourself
//! is how a desk adds a convexity adjustment, a turn, or a curve no recipe
//! lists. One market verb solves any list of calibration instruments and pins every curve they
//! determine, reading which curves those are off the instruments themselves.
//!
//! Convention: USD SOFR spot is two New York business days out; a SOFR future
//! is quoted as 100 minus its rate over the three-month IMM period; a
//! policy-meeting swap covers the window from the day after one FOMC decision
//! to the day after the next; the year-end turn is the jump in overnight
//! funding over the first business days of January. EUR cash collateralised in
//! USD discounts on its own curve, quoted by EUR/USD FX swaps (forward points,
//! in USD per EUR) to a year and by EUR/USD cross-currency basis swaps beyond.
//!
//! What it shows:
//! 1. a mix of SOFR deposits, futures and swaps matches the recipe bit
//!    for bit, and a futures convexity adjustment lowers the forward;
//! 2. a policy path solves into a step curve whose pillars carry the deciding
//!    meeting, and its risk reads per decision;
//! 3. a collateral curve from FX swaps and a basis swap, for EUR under a USD
//!    CSA, sits beside the EUR curve by the basis.
//!
//! Market: `USD_SOFR_LADDER`, `USD_SOFR_CLOSE`, `EUR_CLOSE` and `FX_SPOTS`
//! from the shared market in `src/lib.rs`. The convexity, the policy path, the
//! turn, the FX swap points and the basis are made up for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example curves-curve_helpers

use helixio_examples::{
    EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_LADDER, fx_rates, quote_sheet,
};
use helixrs::Result;
use helixrs::statics::templates::registry;
use helixrs::trading::presets::PAR_LADDER;
use helixrs::{
    AnyInstrument, Book, CalibrationError, CalibrationInstrument, CalibrationOptions, Currency,
    Curve, FutureContract, FxSwapQuote, Interpolation, KnotKind, MarketContext, MeetingLocator,
    Period, QuoteSheet, YieldCurve, calibrate_curve_helpers,
    cross_currency_calibration_instruments, deposit_calibration_instrument,
    future_calibration_instrument, fx_swap_calibration_instrument, meeting_calibration_instrument,
    meeting_overnight_swap, par_calibration_instruments, report_records,
    turn_calibration_instrument,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record.
/// Futures-over-forward, in rate, on each contract.
const CONVEXITY: f64 = 0.0003;
const MEET: &str = "USD-SOFR-MeetingOIS";
/// The window after the 9 December decision, to the turn.
const DECEMBER: (Date, Date) = (date(2026, 12, 10), date(2026, 12, 31));
const TURN: (Date, Date) = (date(2026, 12, 31), date(2027, 1, 4));
/// After the 2nd to 6th decisions from here.
const LEVELS: [f64; 5] = [0.0372, 0.0350, 0.0350, 0.0335, 0.0335];
const TURN_JUMP: f64 = 0.0035;
/// EUR/USD forward points, USD per EUR.
const FX_POINTS: [(&str, f64); 2] = [("3M", 0.0042), ("6M", 0.0083)];
/// EUR/USD €STR-SOFR basis, on the EUR leg.
const BASIS_2Y: f64 = -0.0011;

fn valuation() -> Date {
    MARKET_DATE
}

/// The quotes of one template, as `(locator, quote)`.
fn rows_of(template: &str) -> impl Iterator<Item = (&'static str, f64)> + '_ {
    USD_SOFR_LADDER
        .iter()
        .filter(move |(t, _, _)| *t == template)
        .map(|(_, locator, quote)| (*locator, *quote))
}

/// Par OIS calibration instruments at `(tenor, rate)` pairs.
fn swaps(quotes: &[(&str, f64)]) -> Result<Vec<CalibrationInstrument>> {
    let tenors = quotes
        .iter()
        .map(|(t, _)| t.parse())
        .collect::<std::result::Result<Vec<Period>, _>>()?;
    let rates: Vec<f64> = quotes.iter().map(|(_, r)| *r).collect();
    Ok(par_calibration_instruments(
        "USD-SOFR-OIS",
        valuation(),
        &tenors,
        &rates,
        1.0,
    )?)
}

/// A calibration instrument's column label, the label Python's `CalibrationInstrument.label()` reads.
fn label(calibration_instrument: &CalibrationInstrument) -> String {
    calibration_instrument.column_label()
}

/// The tags of a step curve's knots, as Python's `DiscountCurve.knot_tags()` reads them.
fn knot_tags(curve: &Curve) -> Vec<String> {
    let Curve::Step(knotted) = curve else {
        unreachable!("a knotted ladder solves into a step curve");
    };
    knotted.knot_kinds().iter().map(KnotKind::tag).collect()
}

/// The market's curve under `key`.
fn curve(market: &MarketContext, key: &str) -> Result<std::sync::Arc<Curve>> {
    Ok(market
        .curve(&key.parse()?)
        .expect("the market holds the curve")
        .0)
}

/// The deposit, futures and swaps as calibration instruments, the meeting left out.
fn sofr_ladder(convexity: f64) -> Result<Vec<CalibrationInstrument>> {
    let depo = registry::lookup("USD-SOFR-DEPO").expect("registered");
    let fut = registry::lookup("USD-SOFR-3M-FUT").expect("registered");
    let (tenor, rate) = rows_of("USD-SOFR-DEPO").next().expect("a deposit quote");
    let mut calibration_instruments = vec![deposit_calibration_instrument(
        "USD-SOFR-DEPO",
        &depo,
        valuation(),
        tenor.parse()?,
        rate,
        1.0,
    )?];
    for (contract, price) in rows_of("USD-SOFR-3M-FUT") {
        calibration_instruments.push(future_calibration_instrument(
            "USD-SOFR-3M-FUT",
            &fut,
            FutureContract::parse(contract)?,
            price,
            convexity,
            1.0,
        )?);
    }
    calibration_instruments.extend(swaps(&rows_of("USD-SOFR-OIS").collect::<Vec<_>>())?);
    Ok(calibration_instruments)
}

fn solve(
    base: &MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    scheme: Interpolation,
) -> std::result::Result<MarketContext, CalibrationError> {
    let options = CalibrationOptions {
        scheme,
        ..CalibrationOptions::default()
    };
    calibrate_curve_helpers(base, calibration_instruments, &options).map(|(market, _)| market)
}

// --- 1. SOFR calibration instruments ------------------------------------------------------
// Cash at the front, futures in the first year, swaps behind: three families,
// one curve. Built by hand with no convexity, the calibration instruments are exactly what the
// recipe binds the same sheet to, so the two curves agree to the last bit of
// rounding. A future's daily margining makes its rate sit above the forward
// rate for the same period (the convexity bias), so a desk subtracts an
// adjustment before solving: the curve's forward over the contract falls by it.
// An OIS discounts and projects on one curve, so the solve pins both roles.
fn mixed_ladder(base: &MarketContext) -> Result<()> {
    let calibration_instruments = sofr_ladder(0.0)?;
    let market = base.with_curve_helpers(&calibration_instruments)?;
    let sheet = QuoteSheet::from_rows(
        USD_SOFR_LADDER
            .iter()
            .copied()
            .filter(|(t, _, _)| *t != MEET),
    )?;
    let recipe = base.with_recipe_quotes(Currency::USD, &sheet)?;
    let mut contents = market.contents();
    contents.sort();
    println!("the SOFR calibration instruments determine: {contents:?}");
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
            "  {:>6}  reprices to {value:+.1e}",
            label(calibration_instrument)
        );
        assert!(
            value.abs() < 1e-9,
            "{} must reprice",
            label(calibration_instrument)
        );
    }
    let labels: Vec<String> = calibration_instruments.iter().map(label).collect();
    let quoted: Vec<&str> = ["USD-SOFR-DEPO", "USD-SOFR-3M-FUT", "USD-SOFR-OIS"]
        .into_iter()
        .flat_map(|t| rows_of(t).map(|(locator, _)| locator))
        .collect();
    assert_eq!(labels, quoted, "labelled as the desk quotes");
    let (by_hand, by_recipe) = (
        curve(&market, "discount(USD)")?,
        curve(&recipe, "discount(USD)")?,
    );
    let (by_hand, by_recipe) = (by_hand.view::<f64>(), by_recipe.view::<f64>());
    for day in [date(2027, 6, 1), date(2031, 11, 6), date(2056, 11, 8)] {
        assert!(
            (by_hand.discount(day)? - by_recipe.discount(day)?).abs() < 1e-14,
            "the recipe is these calibration instruments"
        );
    }
    // The JUN27 contract's period.
    let june = (date(2027, 6, 16), date(2027, 9, 15));
    let adjusted = curve(
        &base.with_curve_helpers(&sofr_ladder(CONVEXITY)?)?,
        "discount(USD)",
    )?;
    let raw_fwd = by_hand.forward_rate(june.0, june.1)?;
    let adj_fwd = adjusted.view::<f64>().forward_rate(june.0, june.1)?;
    println!(
        "JUN27 forward {:.5}% raw, {:.5}% after {:.0}bp convexity",
        raw_fwd * 100.0,
        adj_fwd * 100.0,
        CONVEXITY * 1e4
    );
    assert!(
        adj_fwd < raw_fwd,
        "the adjustment lowers the forward under the future"
    );
    Ok(())
}

// --- 2. The policy path ----------------------------------------------------------
// A policy rate sits at a level and moves on the day the committee decides, so
// a desk quotes the front of the curve as a path: one meeting-dated swap per
// FOMC window. An ordinal counts decisions from today (2 is the second); a
// pair of dates is an explicit window. The December window here stops at year
// end, where a turn calibration instrument takes over for the first business days of January:
// balance sheets shrink over the turn, so overnight funding jumps for those
// days, and the desk quotes the level plus the jump. A swap behind anchors the
// rest. The calibration instruments determine a step curve, flat between knots, whose knots
// carry what set them: the meeting, the turn, or nothing in particular.
fn policy_path(base: &MarketContext) -> Result<()> {
    let meet = registry::lookup(MEET).expect("registered");
    let december = MeetingLocator::Window {
        start: DECEMBER.0,
        end: DECEMBER.1,
    };
    let mut path = vec![
        meeting_calibration_instrument(MEET, &meet, valuation(), december, LEVELS[0], 1.0, None)?,
        turn_calibration_instrument(MEET, &meet, TURN.0, TURN.1, LEVELS[0] + TURN_JUMP, 1.0)?,
    ];
    for (ordinal, level) in (2..).zip(LEVELS) {
        path.push(meeting_calibration_instrument(
            MEET,
            &meet,
            valuation(),
            MeetingLocator::Ordinal(ordinal),
            level,
            1.0,
            None,
        )?);
    }
    path.extend(swaps(&[("2Y", 0.0345)])?);
    let step = base.with_curve_helpers(&path)?;
    let discount = curve(&step, "discount(USD)")?;
    let tags = knot_tags(&discount);
    println!("\nthe step curve's knots: {tags:?}");
    println!(
        "the path's labels: {:?}",
        path.iter().map(label).collect::<Vec<_>>()
    );
    let mut expected = vec!["meeting:FED".to_owned(), "turn".to_owned()];
    expected.extend(vec!["meeting:FED".to_owned(); LEVELS.len()]);
    expected.push("anon".to_owned());
    assert_eq!(tags, expected);
    let view = discount.view::<f64>();
    let (before, across, after) = (
        view.forward_rate(date(2026, 12, 24), TURN.0)?,
        view.forward_rate(TURN.0, TURN.1)?,
        view.forward_rate(TURN.1, date(2027, 1, 11))?,
    );
    println!(
        "forward into, across and out of the turn: {:.4}%, {:.4}%, {:.4}%",
        before * 100.0,
        across * 100.0,
        after * 100.0
    );
    assert!(
        across > before && across > after,
        "the turn reads above both neighbours"
    );
    // Any window's swap prices at its level on the path: the third decision's is
    // the second level quoted.
    let third = AnyInstrument::Ois(meeting_overnight_swap(
        MEET,
        &meet,
        valuation(),
        MeetingLocator::Ordinal(3),
        0.04,
        1.0,
        None,
    )?);
    let dates = third.contract_dates();
    let par = third.par_rate(&step)?;
    println!(
        "the third decision's window: {} to {}, par {:.4}%",
        dates[0].1,
        dates[1].1,
        par * 100.0
    );
    assert!((par - LEVELS[1]).abs() < 1e-9);
    // Risk reads per decision: a one-year swap's par ladder has one row per calibration instrument,
    // the meetings, the turn and the swap, labelled as the path is.
    let one_year = swaps(&[("1Y", 0.036)])?[0].instrument.as_ref().clone();
    let ladder = report_records(
        &Book::new()
            .add("SOFR-1Y", one_year, 1e6)
            .attach_market(step.clone())
            .report(&[PAR_LADDER], valuation())?,
    );
    println!("{ladder}");
    let path_labels: Vec<String> = path.iter().map(label).collect();
    assert_eq!(
        ladder["label"].text().expect("a label column"),
        path_labels.as_slice()
    );
    match solve(base, &path, Interpolation::MonotoneConvex) {
        Err(refused @ CalibrationError::StepRequiresLogLinear { .. }) => {
            println!("another scheme: {refused}");
            assert!(refused.to_string().contains("log-linear"));
            Ok(())
        }
        other => panic!("a step curve cannot be log-linear, got {other:?}"),
    }
}

// --- 3. A collateral curve from FX swaps and a basis swap ---------------------------
// EUR cash flows under a USD CSA earn the rate the USD collateral is
// remunerated at, translated into EUR, so they discount on their own curve:
// EUR-CSA-USD, not the €STR curve. The market that quotes it is the FX market.
// An FX swap's forward points are where covered interest parity puts the EUR
// discount factor given the USD one; past a year, cross-currency basis swaps
// take over, and the basis is the spread on the €STR leg that makes the swap
// fair. Both kinds solve the same key, so one set of calibration instruments determines it, on top of the
// USD and EUR curves the shared close already marks.
fn collateral_curve(base: &MarketContext) -> Result<()> {
    let spot = FX_SPOTS
        .iter()
        .find(|(b, q, _)| (*b, *q) == ("EUR", "USD"))
        .map(|(_, _, rate)| *rate)
        .expect("a EUR/USD spot");
    let both = base
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(Currency::EUR, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?);
    let fxswap = registry::lookup("EUR-USD-FXSWAP").expect("registered");
    let mut csa = FX_POINTS
        .iter()
        .map(|(tenor, points)| {
            Ok(fx_swap_calibration_instrument(
                "EUR-USD-FXSWAP",
                &fxswap,
                valuation(),
                tenor.parse()?,
                FxSwapQuote::Points(*points),
                1.0,
                spot,
            )?)
        })
        .collect::<Result<Vec<CalibrationInstrument>>>()?;
    for basis in cross_currency_calibration_instruments(
        "EUR-USD-ESTR-SOFR-BASIS",
        valuation(),
        &["2Y".parse()?],
        &[BASIS_2Y],
        1.0,
        spot,
    )? {
        csa.push(CalibrationInstrument::spread(
            basis.pillar,
            std::sync::Arc::unwrap_or_clone(basis.instrument),
            basis.quote,
        ));
    }
    let eur = both.with_curve_helpers(&csa)?;
    let held = both.contents();
    let added: Vec<_> = eur
        .contents()
        .into_iter()
        .filter(|c| !held.contains(c))
        .collect();
    println!("\nthe collateral calibration instruments add: {added:?}");
    assert_eq!(added, [("discount", "EUR-CSA-USD".to_owned())]);
    for calibration_instrument in &csa {
        assert!(
            calibration_instrument.instrument.npv(&eur)?.abs() < 1e-6,
            "{} must reprice",
            label(calibration_instrument)
        );
    }
    let two_years = date(2028, 11, 6);
    let under_usd = curve(&eur, "discount(EUR-CSA-USD)")?
        .view::<f64>()
        .zero_rate(two_years)?;
    let own = curve(&eur, "discount(EUR)")?
        .view::<f64>()
        .zero_rate(two_years)?;
    println!(
        "2Y zero: EUR under a USD CSA {:.4}%, EUR on €STR {:.4}%",
        under_usd * 100.0,
        own * 100.0
    );
    assert_eq!(
        under_usd < own,
        BASIS_2Y < 0.0,
        "the collateral curve sits off €STR by the basis"
    );
    println!("every helper reprices on the curve it solved");
    Ok(())
}

fn main() -> Result<()> {
    let base = MarketContext::new(valuation());
    mixed_ladder(&base)?;
    policy_path(&base)?;
    collateral_curve(&base)
}
