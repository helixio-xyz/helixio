//! Closed vocabularies, refused inputs, and the error each layer raises — the
//! Rust twin of `examples/python/foundations/errors_and_vocabularies.py`, step
//! for step on the same verbs.
//!
//! What it is: how the library says "no". Every convention a desk names (a
//! frequency, a day count, a business-day rule, a risk measure) belongs to a
//! closed set: a spelling parses to a member or is refused on the spot with
//! the list of what the set accepts. Past parsing, every refusal has a type,
//! and the type names the layer that refused: pricing, risk, calibration or
//! market data. A desk's overnight batch depends on this: it values what it
//! can and keeps, for each trade it could not value, exactly what was missing.
//!
//! Convention: a misspelled argument is a caller's mistake, so it is a parse
//! error (`FromStr::Err`) raised before any layer runs. A refusal from a layer
//! is that layer's own error type (`PricingError`, `CalibrationError`,
//! `MarketDataError`, ...). Python raises one class per layer under one root,
//! `HelixError`, with named subclasses (`MissingMarketInputError`,
//! `MissingFixingError`, `ConvergenceError`); a Rust error answers the same
//! questions from the value: `missing_input`, `trade`, `is_unconverged`, the
//! `MissingFixing` variant. The helpers below name the Python class each
//! error crosses as, decided the way Python decides it.
//!
//! What it shows:
//!   1. a closed vocabulary parses many spellings to one member, and back;
//!   2. a spelling outside the set is refused with what the set accepts;
//!   3. a member and its code are interchangeable wherever one is taken;
//!   4. a risk measure is a vocabulary with a grammar;
//!   5. every refusal names the layer that refused;
//!   6. a missing market input names what is missing and for which trade;
//!   7. a batch that values what it can and keeps every refusal.
//!
//! Market: `USD_SOFR_CLOSE`, `USD_SOFR_PRINTS` and `MARKET_DATE` from the
//! shared market in `src/lib.rs`. The market built here holds the USD curve
//! only, on purpose, so that a EUR trade has something to be refused for.
//!
//! Run:  cargo run -p helixio-examples --example foundations-errors_and_vocabularies

use helixrs::Result;
use jiff::civil::{Date, date};
use std::fmt::Debug;
use std::str::FromStr;
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings, quote_sheet};
use helixrs::{
    Aggregation, AnyInstrument, AnyTemplate, Basis, Book, BusinessDayConvention, Calendar,
    CalibrationError, CollateralSpec, Currency, DayCountFraction, Frequency, MarketContext,
    MarketDataError, Measure, PricingError, RiskAxis, Scale, Termination, calendar, calibrate_on,
    template,
};

/// The Python class a pricing refusal crosses as.
fn pricing_class(error: &PricingError) -> &'static str {
    if error.missing_input().is_some() {
        "MissingMarketInputError"
    } else if error.is_unsolved() {
        "SolveError"
    } else {
        "PricingError"
    }
}

/// The Python class a market-data refusal crosses as.
fn market_data_class(error: &MarketDataError) -> &'static str {
    match error {
        MarketDataError::MissingFixing { .. } => "MissingFixingError",
        MarketDataError::MissingFxRate { .. } => "MissingFxRateError",
        _ => "MarketDataError",
    }
}

/// The Python class a calibration refusal crosses as.
fn calibration_class(error: &CalibrationError) -> &'static str {
    if error.is_unconverged() {
        "ConvergenceError"
    } else {
        "CalibrationError"
    }
}

/// A one-trade book carrying `market`, so a refusal names its trade.
fn booked(trade_id: &str, instrument: &AnyInstrument, market: &MarketContext) -> Book {
    Book::new()
        .add(trade_id, instrument.clone(), 1.0)
        .attach_market(market.clone())
}

/// One spelling parsed, printed, and parsed back from its code.
fn round_trip<T>(spelling: &str, member: &T, code: fn(&T) -> String) -> Result<()>
where
    T: FromStr + PartialEq + Debug,
    helixrs::Error: From<T::Err>,
{
    let parsed: T = spelling.parse()?;
    println!("{spelling:<14} -> {}", code(&parsed));
    assert_eq!(&parsed, member);
    assert_eq!(&code(&parsed).parse::<T>()?, member);
    Ok(())
}

// --- 1. A closed vocabulary parses and prints ----------------------------------
// A term sheet says "semi-annual", a confirmation "6M", a config file
// "semi_annual": the same frequency. Each spelling parses to one member, the
// member prints its canonical code, and the code parses back to the member.
// A class lists its members in the library's order and parses any alias its
// parser accepts ("MODFOLLOWING" is Modified Following).
fn vocabularies() -> Result<()> {
    for spelling in ["6M", "SemiAnnual", "semi_annual"] {
        round_trip(spelling, &Frequency::SemiAnnual, |f| f.code())?;
    }
    round_trip("act/360", &DayCountFraction::Act360, |d| {
        d.code().to_owned()
    })?;
    round_trip(
        "MODFOLLOWING",
        &BusinessDayConvention::ModifiedFollowing,
        |b| b.code().to_owned(),
    )?;
    let members = BusinessDayConvention::members();
    println!(
        "business-day conventions: {}",
        members
            .iter()
            .map(|m| m.code())
            .collect::<Vec<_>>()
            .join(" ")
    );
    assert!(members.contains(&BusinessDayConvention::Following));
    Ok(())
}

// --- 2. A spelling outside the set is refused ----------------------------------
// "ACT/0" has an invalid denominator and is refused before any
// pricing runs, as a plain parse error (Python's ValueError), a caller's mistake. The
// message names the vocabulary, repeats the spelling, and lists every code
// the set accepts. Aliases parse to their canonical code.
fn refused_spelling() -> Result<()> {
    let Err(refusal) = "ACT/0".parse::<DayCountFraction>() else {
        panic!("ACT/0 must be refused");
    };
    let message = refusal.to_string();
    println!("{message}");
    assert!(message.starts_with("unknown "));
    let accepted = refusal.accepted();
    assert!(accepted.contains(&"ACT/360") && !accepted.contains(&"ACT/0"));
    for code in accepted {
        let canonical = code.parse::<DayCountFraction>()?.code();
        assert_eq!(canonical.parse::<DayCountFraction>()?.code(), canonical);
    }
    println!(
        "{} day-count spellings accepted, each has a stable canonical code",
        accepted.len()
    );
    Ok(())
}

// --- 3. A member and its code are interchangeable ------------------------------
// Wherever a parameter takes a vocabulary it takes the typed member or its
// code, and both are the same rule. Sunday 31 January 2027 shows why the rule
// matters: Following rolls it into February, but Modified Following refuses to
// leave the month and goes back to Friday 29 January. Month-end swap dates
// use Modified Following for exactly this reason.
fn member_or_code() -> Result<()> {
    // Python's `Calendar("USNY")`: the lookup hands back the market's calendar.
    let new_york: Arc<dyn Calendar> = calendar("USNY")?;
    let month_end = date(2027, 1, 31);
    let modified = new_york.adjust(month_end, BusinessDayConvention::ModifiedFollowing);
    assert_eq!(
        modified,
        new_york.adjust(month_end, "MODFOLLOWING".parse()?)
    );
    let following = new_york.adjust(month_end, BusinessDayConvention::Following);
    println!(
        "{month_end} adjusts to {following} under Following, {modified} under Modified Following"
    );
    assert!(following > month_end && following.month() != month_end.month());
    assert!(modified < month_end && modified.month() == month_end.month());
    Ok(())
}

// --- 4. A risk measure is a vocabulary with a grammar --------------------------
// A measure is spelled delta:<axis>[:<basis>[:<aggregation>]][:<scale>]: rate
// risk, against par quotes, one row per quote, in basis points. Parsing the
// spelling and building it from typed parts give the same value. The default
// parts (zero basis, total aggregation) drop out when it prints, and a measure
// that states no scale carries none: the report chooses one. The scale is the
// last segment; anywhere else the spelling is refused.
fn measures() -> Result<()> {
    let parsed: Measure = "delta:rate:par:ladder:bp".parse()?;
    let built = Measure::sensitivity(
        RiskAxis::Rate,
        Basis::Par,
        Aggregation::Ladder,
        Some(Scale::Bp),
    );
    let shortest = Measure::delta(RiskAxis::Rate);
    println!("parsed {parsed}, built {built}, shortest {shortest}");
    assert!(
        parsed == built
            && parsed.axis() == Some(RiskAxis::Rate)
            && parsed.scale() == Some(Scale::Bp)
    );
    assert!(shortest == "delta:rate:zero:total".parse()? && shortest.scale().is_none());
    assert_eq!(Measure::Npv.axis(), None, "a value has no axis");
    assert_eq!(Scale::Bp.factor(), 1e-4);
    assert_eq!(Scale::custom(1e6).map(Scale::factor), Some(1e6));
    match "delta:bp:rate".parse::<Measure>() {
        Err(misplaced) => {
            let message = misplaced.to_string();
            println!(
                "delta:bp:rate: {}",
                message.split(';').next().unwrap_or_default()
            );
        }
        Ok(_) => panic!("a scale before the axis must be refused"),
    }
    Ok(())
}

/// The three swaps of steps 5 to 7. Trade terms are made up for illustration.
struct Trades {
    seasoned: AnyInstrument,
    euro: AnyInstrument,
    fresh: AnyInstrument,
}

fn swap(
    sofr: &AnyTemplate,
    traded: Date,
    tenor: &str,
    notional: f64,
    rate: f64,
) -> Result<AnyInstrument> {
    Ok(sofr
        .swap(traded)?
        .with_maturity(tenor.parse::<Termination>()?)?
        .with_notional(notional)
        .with_fixed_rate(rate)
        .build()?)
}

// --- 5. Every refusal names its layer ------------------------------------------
// One failure from each layer, on a USD market that holds the curve and none
// of the SOFR prints. A swap traded on 20 October has accrued overnight
// interest since spot, so pricing refuses for want of a print. The market
// data layer refuses 2 November's own SOFR print, which the New York Fed only
// publishes the next morning. Calibration refuses a curve with no instruments
// to solve for.
fn layers(
    usd_curve_only: &MarketContext,
    with_prints: &MarketContext,
    trades: &Trades,
) -> Result<()> {
    let close = MARKET_DATE;
    let (index, day, print) = USD_SOFR_PRINTS[USD_SOFR_PRINTS.len() - 1];
    assert_eq!(
        with_prints.fixing(index, day)?,
        print,
        "a published print is held"
    );
    let reset = booked("SEASONED", &trades.seasoned, usd_curve_only)
        .npv(close)
        .expect_err("a reset is missing");
    let tonight = with_prints
        .fixing("USD-SOFR", close)
        .expect_err("not published until tomorrow");
    let empty = calibrate_on(
        &helixrs::MarketContext::new(close),
        &[],
        &helixrs::CalibrationOptions::default(),
    )
    .expect_err("a curve needs an instrument");
    for (what, class, layer, named) in [
        (
            "a seasoned swap's reset",
            pricing_class(&reset),
            "PricingError",
            "MissingMarketInputError",
        ),
        (
            "tonight's unpublished print",
            market_data_class(&tonight),
            "MarketDataError",
            "MissingFixingError",
        ),
        (
            "a curve with no instruments",
            calibration_class(&empty),
            "CalibrationError",
            "CalibrationError",
        ),
    ] {
        println!("{what:<28} {class:<24} under {layer}");
        assert_eq!(class, named);
    }
    Ok(())
}

// --- 6. A missing input names what and for whom --------------------------------
// A EUR swap on a USD-only market has no curve to discount on. The refusal
// names the kind of input and its key in the spelling the market lists its
// contents in ("discount(EUR)"), and the trade it was missing for, so a batch
// report can say which trade needs which input without parsing prose.
fn missing_input(usd_curve_only: &MarketContext, trades: &Trades) {
    let missing = booked("ESTR-4Y", &trades.euro, usd_curve_only)
        .npv(MARKET_DATE)
        .expect_err("no EUR curve");
    let (kind, key) = missing.missing_input().expect("a missing input");
    let trade = missing.trade().expect("the trade it was missing for");
    let message = missing.to_string();
    println!("kind {kind}, key {key}, trade {trade}");
    println!("message: {}", message.split(';').next().unwrap_or_default());
    assert_eq!((kind, key.as_str(), trade), ("discount", "EUR", "ESTR-4Y"));
    assert!(message.starts_with(&format!("trade {trade}: ")));
    assert!(message.contains(&format!("{kind}({key})")));
    assert!(
        !usd_curve_only.contents().contains(&(kind, key.clone())),
        "named as the market lists it"
    );
}

// --- 7. A batch that values what it can ----------------------------------------
// An overnight run over three trades: the fresh USD swap values; the EUR swap
// lacks its curve; the seasoned USD swap lacks its first accrued print, the
// one fixed on its effective (spot) date. The batch keeps going and keeps,
// per refused trade, the input that stopped it: the morning's to-do list.
fn batch(
    usd_curve_only: &MarketContext,
    with_prints: &MarketContext,
    trades: &Trades,
) -> Result<()> {
    let close = MARKET_DATE;
    let (mut valued, mut refused) = (Vec::new(), Vec::new());
    for (trade_id, instrument) in [
        ("SOFR-7Y", &trades.fresh),
        ("ESTR-4Y", &trades.euro),
        ("SEASONED", &trades.seasoned),
    ] {
        match booked(trade_id, instrument, usd_curve_only).npv(close) {
            Ok(value) => valued.push((trade_id, value)),
            Err(error) => {
                let (kind, key) = error.missing_input().expect("a missing input");
                refused.push((trade_id, format!("{kind}({key})")));
            }
        }
    }
    for (trade_id, value) in &valued {
        println!("valued   {trade_id:<9} {value:.2}");
    }
    for (trade_id, needs) in &refused {
        println!("refused  {trade_id:<9} needs {needs}");
    }
    let (_, effective) = trades.seasoned.contract_dates()[0];
    assert_eq!(
        valued.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["SOFR-7Y"]
    );
    assert_eq!(
        refused,
        [
            ("ESTR-4Y", "discount(EUR)".to_owned()),
            ("SEASONED", format!("fixing(USD-SOFR@{effective})")),
        ]
    );
    assert_eq!(
        booked("SEASONED", &trades.seasoned, with_prints).npv(close)?,
        trades.seasoned.npv(with_prints)?,
        "with its prints it values"
    );
    Ok(())
}

fn main() -> Result<()> {
    vocabularies()?;
    refused_spelling()?;
    member_or_code()?;
    measures()?;
    let usd = CollateralSpec::from(Currency::USD);
    let usd_curve_only = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let with_prints = usd_curve_only
        .clone()
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?);
    let (sofr, estr) = (template("USD-SOFR-OIS")?, template("EUR-ESTR-OIS")?);
    let trades = Trades {
        seasoned: swap(&sofr, date(2026, 10, 20), "3Y", 25e6, 0.0379)?,
        euro: swap(&estr, MARKET_DATE, "4Y", 30e6, 0.0241)?,
        fresh: swap(&sofr, MARKET_DATE, "7Y", 15e6, 0.0384)?,
    };
    layers(&usd_curve_only, &with_prints, &trades)?;
    missing_input(&usd_curve_only, &trades);
    batch(&usd_curve_only, &with_prints, &trades)
}
