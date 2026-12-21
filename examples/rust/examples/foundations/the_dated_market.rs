//! The dated market: quote sheets, recipes, dates, a data source, a book, in
//! six steps — the Rust twin of `examples/python/foundations/the_dated_market.py`.
//!
//! What it is: everything a valuation reads from outside a trade lives in one
//! `MarketContext`. It holds reference data with no date (the curve recipes,
//! its data source), one history of fixings stamped with the day each became
//! known, and a snapshot of solved curves for each date it has been marked on.
//! This example builds that market from a quote sheet, takes the recipe apart,
//! marks a second date, wires a data source that answers what a book asks for,
//! and hands the market to a book that then values by date alone.
//!
//! Convention: a recipe is keyed by collateral: "USD" is USD cash
//! collateralised in USD, which discounts on the SOFR curve and projects SOFR
//! from it. It builds the curve segment by segment, short end first: a
//! one-week deposit, the next Fed meeting, SOFR futures (100 minus the rate),
//! then OIS swaps. A print is published the next business morning, so a close
//! holds every print up to the previous business day.
//!
//! What it shows:
//! 1. a bare market already knows every recipe it can build;
//! 2. a quote sheet through a recipe: one pillar per quote, every quote reprices;
//! 3. the recipe by hand: calibration instruments, then a solve, is the same market;
//! 4. one market on several dates, with one history of prints;
//! 5. a data source answers exactly what a book demands, or names every gap;
//! 6. a book carries its market and values by date, summing its trades.
//!
//! Market: `USD_SOFR_LADDER`, `USD_SOFR_CLOSE`, `EUR_CLOSE`, `USD_SOFR_PRINTS`
//! and `FX_SPOTS` from the shared market in `src/lib.rs`. The 3 November sheet
//! (the close moved up one basis point) and the 2 November SOFR print are
//! made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example foundations-the_dated_market

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::BTreeSet;
use std::sync::Arc;

use helixio_examples::{
    EUR_CLOSE, FX_SPOTS, MARKET_DATE, Prints, Sheet, USD_SOFR_CLOSE, USD_SOFR_LADDER,
    USD_SOFR_PRINTS, fixings, fx_rates, quote_sheet,
};
use helixrs::calibration::CalibrationInstrument;
use helixrs::{
    AnyInstrument, AnyTemplate, Book, Currency, CurrencyPair, DataSource, Demand, Locator,
    MarketContext, MarketData, MarketDataSource, QuoteSheet, Side, SourceError, StripQuotes,
    Termination, YieldCurve, template,
};

/// The next business day, Tuesday 3 November 2026.
const NEXT_DAY: Date = date(2026, 11, 3);
/// Made-up data for illustration, not a market record: Monday 2 November's
/// SOFR print, published on the morning of the 3rd.
const MONDAY_PRINT: Prints = &[("USD-SOFR", MARKET_DATE, 0.0396)];
/// Made-up data for illustration: the 3 November close is every par quote one
/// basis point above Monday's.
const TUESDAY_SHIFT: f64 = 0.0001;

fn shifted(rows: Sheet, by: f64) -> Result<QuoteSheet> {
    Ok(QuoteSheet::from_rows(
        rows.iter().map(|&(t, l, q)| (t, l, q + by)),
    )?)
}

// Python reads a calibration instrument's pillar, instrument and quote through methods; Rust
// holds them as fields, so these three name the same readings.
fn pillar(calibration_instrument: &CalibrationInstrument) -> Date {
    calibration_instrument.pillar
}
fn instrument(calibration_instrument: &CalibrationInstrument) -> &AnyInstrument {
    &calibration_instrument.instrument
}
fn quote(calibration_instrument: &CalibrationInstrument) -> f64 {
    calibration_instrument.quote
}

// --- 1. The recipes a bare market knows ----------------------------------------
// A market with nothing in it already knows how to build every curve the
// library ships a recipe for. Each row is one segment of one curve: the
// collateral key it is marked under, the curve it builds, the segment's role,
// and the template whose quotes solve it. A row with no template is derived
// from another curve rather than quoted: SOFR projection telescopes off the
// USD discount curve, since one OIS curve does both jobs.
fn recipes(base: &MarketContext) {
    let rows = base.recipes();
    let (key, curve, role, template) = (
        rows["key"].text().expect("text"),
        rows["curve"].text().expect("text"),
        rows["role"].text().expect("text"),
        rows["template"].text().expect("text"),
    );
    let keys: BTreeSet<&str> = key.iter().map(String::as_str).collect();
    let first: Vec<&str> = keys.iter().take(8).copied().collect();
    println!("{} recipe keys: {}, ...", keys.len(), first.join(", "));
    let mut quoted = Vec::new();
    for i in (0..rows.len()).filter(|&i| key[i] == "USD") {
        let named = if template[i].is_empty() {
            "(derived)"
        } else {
            template[i].as_str()
        };
        println!("  USD  {:<17} {:<12} {named}", curve[i], role[i]);
        if !template[i].is_empty() {
            quoted.push(template[i].as_str());
        }
    }
    assert!(["USD", "EUR", "GBP"].iter().all(|k| keys.contains(k)));
    let mut ladder: Vec<&str> = USD_SOFR_LADDER.iter().map(|(t, _, _)| *t).collect();
    ladder.dedup();
    assert_eq!(quoted, ladder, "the ladder names every quoted USD segment");
}

// --- 2. A quote sheet through a recipe -----------------------------------------
// A sheet is what a desk writes down at the close: template, locator, quote.
// Locators are what each market quotes by: a tenor for a deposit or a swap, a
// meeting date for a policy-dated OIS, a contract code for a future. The
// recipe turns each quote into a calibration instrument, the instrument struck at that quote,
// and solves the curve so every calibration instrument is worth nothing on it: one pillar per
// quote. Pricing each calibration instrument back is the check that the market says what the
// sheet said. A template the recipe does not list is refused where it is
// written, naming the templates it does list.
fn through_a_recipe(base: &MarketContext) -> Result<(MarketContext, Vec<CalibrationInstrument>)> {
    let ladder = quote_sheet(&[USD_SOFR_LADDER])?;
    let market = base.clone().with_recipe_quotes(Currency::USD, &ladder)?;
    let (curve, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    println!(
        "{} quotes -> {} pillars",
        USD_SOFR_LADDER.len(),
        curve.parameter_count()
    );
    let calibration_instruments =
        base.recipe_calibration_instruments(&Currency::USD.into(), &ladder)?;
    let mut worst: f64 = 0.0;
    for calibration_instrument in &calibration_instruments {
        worst = worst.max(instrument(calibration_instrument).npv(&market)?.abs());
        println!(
            "  {}  quote {:.5}",
            pillar(calibration_instrument),
            quote(calibration_instrument)
        );
    }
    println!("largest calibration instrument value per unit notional: {worst:.1e}");
    assert_eq!(
        curve.parameter_count(),
        USD_SOFR_LADDER.len(),
        "one pillar per quote"
    );
    assert!(
        worst < 1e-12,
        "every quote reprices on the market it marked"
    );
    let stray = QuoteSheet::from_rows([("EUR-ESTR-OIS", "5Y", 0.0247)])?;
    let refused = base
        .clone()
        .with_recipe_quotes(Currency::USD, &stray)
        .expect_err("a template the recipe does not list must be refused")
        .to_string();
    println!(
        "unlisted template refused: {} ...",
        &refused[..80.min(refused.len())]
    );
    assert!(refused.contains("USD-SOFR-OIS"));
    Ok((market, calibration_instruments))
}

// --- 3. The recipe by hand -----------------------------------------------------
// `with_recipe_quotes` is the recipe's calibration instruments followed by one solve. Taking the
// two steps apart lets a desk inspect, drop or add a calibration instrument before it solves;
// since the two routes are one computation, they give the same market, to the
// last bit.
fn by_hand(
    base: &MarketContext,
    market: &MarketContext,
    calibration_instruments: &[CalibrationInstrument],
) -> Result<()> {
    let by_hand = base.with_curve_helpers(calibration_instruments)?;
    let (curve, _) = by_hand
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let five_years = curve.view::<f64>().discount(date(2031, 11, 4))?;
    println!("5Y discount factor {five_years:.10}");
    assert!(by_hand == *market, "one computation, two spellings");
    assert!(0.0 < five_years && five_years < 1.0);
    Ok(())
}

// --- 4. One market, several dates ----------------------------------------------
// `on(date)` moves the market to another date and keeps the snapshots it has;
// `without(date)` drops one. Fixings are not per date: they are one history,
// each print stamped with the day it became known. Pinning the history again
// on the 3rd with Monday's print added stores one new version, known from the
// 3rd; the older prints keep the close as the day they were known, so the
// close still values exactly as it did. A receiver struck before both closes
// loses when the second sheet is a basis point higher.
fn several_dates(seasoned: &AnyInstrument) -> Result<MarketContext> {
    let (close, next_day) = (MARKET_DATE, NEXT_DAY);
    let dated = MarketContext::new(close)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .on(next_day)
        .with_recipe_quotes(Currency::USD, &shifted(USD_SOFR_CLOSE, TUESDAY_SHIFT)?)?
        .with_fixings(fixings(&[USD_SOFR_PRINTS, MONDAY_PRINT])?);
    let shown: Vec<String> = dated.dates().iter().map(Date::to_string).collect();
    let as_of = dated.as_of().expect("the market is dated");
    println!("dates {shown:?}, as of {as_of}");
    let versions = dated.fixing_history().versions();
    for (_, day, known, _, _) in &versions[versions.len() - 3..] {
        println!("  print for {day} known on {known}");
    }
    assert!(dated.dates() == [close, next_day] && dated.reference_date() == next_day);
    assert_eq!(versions.len(), USD_SOFR_PRINTS.len() + 1);
    assert!(
        versions
            .iter()
            .all(|(_, day, known, _, _)| *known == if *day < close { close } else { next_day })
    );
    let (monday, tuesday) = (
        seasoned.npv(&dated.clone().on(close))?,
        seasoned.npv(&dated)?,
    );
    let before = MarketContext::new(close)
        .with_fixings(fixings(&[USD_SOFR_PRINTS])?)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    println!("seasoned receiver: {close} {monday:.2}, {next_day} {tuesday:.2}");
    assert_eq!(
        monday,
        seasoned.npv(&before)?,
        "a print pinned later does not change what the close knew"
    );
    assert!(tuesday < monday, "a receiver loses when rates rise");
    let trimmed = dated.clone().without(close);
    assert!(trimmed.dates() == [next_day] && seasoned.npv(&trimmed)? == tuesday);
    Ok(dated)
}

/// The desk's sheet held in memory: answers every strip it holds that the
/// market asks for, observed on the day, and the SOFR prints.
struct DeskSheet {
    sheet: Vec<(&'static str, &'static str, f64)>,
}

impl MarketDataSource for DeskSheet {
    fn fetch(&self, demand: &Demand, as_of: Date) -> std::result::Result<MarketData, SourceError> {
        let unreadable = |message: String| SourceError::Source {
            source: "desk sheet".to_owned(),
            message,
        };
        let mut strips = Vec::new();
        for asked in &demand.strips {
            let entries = self
                .sheet
                .iter()
                .filter(|(t, _, _)| *t == asked.template)
                .map(|(_, locator, q)| {
                    Ok((
                        Locator::parse(locator).map_err(|e| unreadable(e.to_string()))?,
                        *q,
                    ))
                })
                .collect::<std::result::Result<Vec<_>, SourceError>>()?;
            if !entries.is_empty() {
                strips.push(StripQuotes {
                    template: asked.template.clone(),
                    observed: as_of,
                    entries,
                    convexity: Vec::new(),
                });
            }
        }
        let fixings = USD_SOFR_PRINTS
            .iter()
            .map(|(series, day, value)| ((*series).to_owned(), *day, *value))
            .collect();
        Ok(MarketData {
            strips,
            fixings,
            fx: Vec::new(),
            ..MarketData::default()
        })
    }
}

fn sourced(only: Option<&str>) -> MarketContext {
    let sheet = USD_SOFR_LADDER
        .iter()
        .copied()
        .filter(|(t, _, _)| only.is_none_or(|kept| kept == *t))
        .collect();
    MarketContext::new(MARKET_DATE)
        .with_data_source(Some(DataSource::new(Arc::new(DeskSheet { sheet }))))
}

// --- 5. A data source ----------------------------------------------------------
// A source is anything with `fetch(demand, as_of)`. The market works out what a
// book needs from outside (the quote strips its curves' recipes name, the
// prints its resets read), asks the source once, and builds the snapshot from
// the answer. This source is the desk's sheet held in memory, so the run is
// offline. The demand names exactly what the book reads: four USD strips and
// the six prints the seasoned swap has accrued. A complete answer prices; a
// valuation on the 3rd needs Monday's print, which the source does not hold,
// so that fetch is refused and the book stays on the close; a source holding
// only the swaps leaves three strips unanswered, and the refusal names every
// gap at once rather than the first.
fn data_source(seasoned: &AnyInstrument, market: &MarketContext) -> Result<()> {
    let close = MARKET_DATE;
    let book = Book::new().add("SOFR-5Y-RCV", seasoned.clone(), 1.0);
    let source = sourced(None);
    let demand = source.demand(&book)?;
    let mut strips: Vec<&str> = demand.strips.iter().map(|s| s.template.as_str()).collect();
    let demanded: Vec<Date> = demand.fixings.iter().map(|(_, day)| *day).collect();
    println!("strips demanded: {strips:?}");
    println!(
        "prints demanded: {:?}",
        demanded.iter().map(Date::to_string).collect::<Vec<_>>()
    );
    let mut ladder: Vec<&str> = USD_SOFR_LADDER.iter().map(|(t, _, _)| *t).collect();
    strips.sort_unstable();
    ladder.sort_unstable();
    ladder.dedup();
    assert_eq!(strips, ladder);
    let accrued: Vec<Date> = USD_SOFR_PRINTS
        .iter()
        .map(|(_, day, _)| *day)
        .filter(|d| *d >= date(2026, 10, 23))
        .collect();
    assert_eq!(demanded, accrued);
    let mut book = book.attach_market(source);
    book.fetch_market_data(close)?;
    let rows = &book.last_fetch().rows;
    let answered = rows
        .iter()
        .filter(|(_, _, status, _)| *status == "answered")
        .count();
    let npv = book.npv(close)?;
    println!("answered {answered} of {}; npv {npv:.2}", rows.len());
    assert_eq!(answered, rows.len());
    let pinned = market.clone().with_fixings(fixings(&[USD_SOFR_PRINTS])?);
    assert_eq!(
        npv,
        seasoned.npv(&pinned)?,
        "a fetched market is the same market"
    );
    let refused = book
        .fetch_market_data(NEXT_DAY)
        .expect_err("the 2 November print is not on the source");
    let refused = refused.to_string();
    println!(
        "3 November refused: {} ...",
        &refused[..80.min(refused.len())]
    );
    assert!(refused.contains("2026-11-02"));
    assert_eq!(book.market_context().expect("attached").dates(), [close]);
    assert_eq!(book.npv(close)?, npv);
    let mut thin = Book::new()
        .add("SOFR-5Y-RCV", seasoned.clone(), 1.0)
        .attach_market(sourced(Some("USD-SOFR-OIS")));
    let gaps = thin
        .fetch_market_data(close)
        .expect_err("an incomplete answer must be refused")
        .to_string();
    println!(
        "swaps-only source refused: {} ...",
        &gaps[..60.min(gaps.len())]
    );
    assert!(gaps.contains("3 gap(s)"));
    Ok(())
}

// --- 6. A book carries its market ----------------------------------------------
// A book is handed its market once; from then on every verb takes only the
// date, and reads that date's snapshot. Its value is the sum of its trades'
// values on that snapshot, each times its quantity. A date the market holds
// no snapshot for is refused by name, and the book keeps the market it had. A
// book in two currencies reports in the one it is told: each trade in its own
// currency and converted at today's rate (spot carried back from its spot
// date), and the converted column sums to the book's value.
fn books(
    seasoned: &AnyInstrument,
    fresh: &AnyInstrument,
    market: &MarketContext,
    dated: &MarketContext,
) -> Result<()> {
    let (close, next_day) = (MARKET_DATE, NEXT_DAY);
    let desk = Book::new()
        .add("SOFR-5Y-RCV", seasoned.clone(), 1.0)
        .add("SOFR-3Y-PAY", fresh.clone(), 1.0)
        .attach_market(dated.clone());
    let (first, second) = (desk.npv(close)?, desk.npv(next_day)?);
    println!("book: {close} {first:.2}, {next_day} {second:.2}");
    let snapshot = dated.clone().on(close);
    let by_trade = desk
        .trades()
        .iter()
        .map(|t| Ok(t.instrument.npv(&snapshot)? * t.quantity))
        .sum::<Result<f64>>()?;
    assert!((first - by_trade).abs() < 1e-6);
    let refused = desk
        .npv(date(2026, 11, 4))
        .expect_err("a date the market does not hold must be refused");
    let refused = refused.to_string();
    println!(
        "4 November refused: {} ...",
        &refused[..70.min(refused.len())]
    );
    assert!(refused.contains("2026-11-04"));
    assert_eq!(desk.npv(close)?, first);
    let (eur, dollars) = (Currency::EUR, Currency::USD);
    let euro = template("EUR-ESTR-OIS")?
        .swap(close)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(25e6)
        .with_fixed_rate(0.0240)
        .build()?;
    let two = market
        .clone()
        .with_recipe_quotes(eur, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?);
    let mixed = Book::new()
        .add("SOFR-3Y-PAY", fresh.clone(), 1.0)
        .add("ESTR-5Y-RCV", euro, 1.0)
        .reporting_in(dollars)
        .attach_market(two.clone());
    let rows = mixed.npv_by_trade(None)?;
    let (trades, ccys, pnl_ccys) = (
        rows["trade"].text().expect("text"),
        rows["npv_ccy"].text().expect("text"),
        rows["pnl_ccy"].text().expect("text"),
    );
    let (local, pnl) = (
        rows["npv_local"].numbers().expect("numbers"),
        rows["npv_pnl"].numbers().expect("numbers"),
    );
    for i in 0..trades.len() {
        println!(
            "  {:<12} {} {:>14.2}  in USD {:>14.2}",
            trades[i], ccys[i], local[i], pnl[i]
        );
    }
    let total = mixed.npv(close)?;
    println!("  {:<12} USD {:>14}  in USD {total:>14.2}", "book", "");
    assert!(ccys == ["USD", "EUR"] && pnl_ccys == ["USD", "USD"]);
    let today = two.fx_rate_today(CurrencyPair::new(eur, dollars), eur, dollars)?;
    assert!((pnl[1] - local[1] * today).abs() < 1e-6);
    assert!((pnl.iter().sum::<f64>() - total).abs() < 1e-6);
    Ok(())
}

fn trades(sofr: &AnyTemplate) -> Result<(AnyInstrument, AnyInstrument)> {
    // Traded Wednesday 21 October, so it accrues from Friday 23 October: by the
    // close it has accrued six SOFR prints, 23 to 30 October.
    let seasoned = sofr
        .swap(date(2026, 10, 21))?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(45e6)
        .with_fixed_rate(0.0368)
        .build()?;
    let fresh = sofr
        .swap(MARKET_DATE)?
        .with_maturity("3Y".parse::<Termination>()?)?
        .with_notional(30e6)
        .with_side(Side::Payer)
        .with_fixed_rate(0.0371)
        .build()?;
    Ok((seasoned, fresh))
}

fn main() -> Result<()> {
    let (seasoned, fresh) = trades(&template("USD-SOFR-OIS")?)?;
    let base = MarketContext::new(MARKET_DATE);
    recipes(&base);
    let (market, calibration_instruments) = through_a_recipe(&base)?;
    by_hand(&base, &market, &calibration_instruments)?;
    let dated = several_dates(&seasoned)?;
    data_source(&seasoned, &market)?;
    books(&seasoned, &fresh, &market, &dated)
}
