//! Indices and fixings: what a floating rate is, and what a market must hold of
//! it — the Rust twin of `examples/python/foundations/indices_and_fixings.py`,
//! step for step.
//!
//! What it is: a floating coupon pays an index: an overnight rate compounded
//! over the period (SOFR, €STR, SONIA) or a term rate fixed once at its start
//! (Term SOFR, EURIBOR). The index is reference data: a name, a currency, a day
//! count, a fixing calendar and a lag. What it printed is market data, held by
//! the market as fixings. This example resolves indices, reads their
//! conventions, builds one the registry does not carry, projects their rates
//! off the marked curve and then shows the one rule every product applies when
//! it decides whether to read a fixing or project it.
//!
//! Convention: an overnight rate is published the next business morning for
//! the day before, so at a close the desk holds every print except that day's
//! own. A term rate fixes a set number of business days before its period
//! starts, on its own calendar, and quotes over its own window: the value date
//! advanced by the tenor under the index's convention. A reset before the
//! valuation date must be published; one on it is read if printed and
//! projected if not; one after it is projected.
//!
//! What it shows:
//!   1. a registry code resolves to an index carrying its conventions;
//!   2. a term index has a tenor, an overnight index refuses to invent one;
//!   3. a term index's fixing date and window, rebuilt from its calendar;
//!   4. an index of your own, built from its conventions, registers nothing;
//!   5. projecting each kind of rate off the marked curve, by hand alongside;
//!   6. publishing prints to a market, and the publications it refuses;
//!   7. the prints a seasoned trade needs, and its refusal without them;
//!   8. read or projected: the observation rule around the valuation date.
//!
//! Python resolves every kind through one `Index` class; Rust resolves the
//! `AnyIndex` union, whose term and overnight arms hold their conventions as
//! fields. The small accessors below (`day_count`, `fixing_calendar`,
//! `fixing_lag_days`, `tenor`) read those fields under Python's method names.
//!
//! Market: `MARKET_DATE` (the 2 November 2026 close), `USD_SOFR_CLOSE` (made-up
//! par closes) and the published `USD_SOFR_PRINTS`, `EUR_ESTR_PRINTS` and
//! `GBP_SONIA_PRINTS` from the shared market in `src/lib.rs`. The trade terms,
//! the in-house index and the 2 and 3 November prints in step 8 are made up for
//! illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example foundations-indices_and_fixings

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{
    EUR_ESTR_PRINTS, GBP_SONIA_PRINTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings,
    quote_sheet,
};
use helixrs::{
    AnyIndex, AnyInstrument, BusinessDayConvention, Calendar, Currency, DayCountFraction,
    FixingKey, FixingStore, IborIndex, MarketContext, Period, Termination, YieldCurve, calendar,
    index, index_codes, template,
};

/// The first IMM date after the close, Wednesday 16 December 2026: a period
/// start a futures-hedged desk lives on, and a business day on every calendar here.
const ACCRUAL_START: Date = date(2026, 12, 16);

fn resolve(code: &str) -> AnyIndex {
    index(code).unwrap_or_else(|| panic!("{code} is a registered index"))
}

/// The registry code, which each rate arm builds from its own parts.
fn code(index: &AnyIndex) -> String {
    match index {
        AnyIndex::Overnight(i) => i.code(),
        AnyIndex::Ibor(i) => i.code(),
        AnyIndex::Price(i) => i.code(),
        other => other.name().to_owned(),
    }
}

fn day_count(index: &AnyIndex) -> DayCountFraction {
    match index {
        AnyIndex::Overnight(i) => i.day_count,
        AnyIndex::Ibor(i) => i.day_count,
        _ => unreachable!("rate indices only"),
    }
}

fn fixing_calendar(index: &AnyIndex) -> Arc<dyn Calendar> {
    match index {
        AnyIndex::Overnight(i) => i.fixing_calendar.clone(),
        AnyIndex::Ibor(i) => i.fixing_calendar.clone(),
        _ => unreachable!("rate indices only"),
    }
}

/// An overnight rate's publication lag, a term rate's fixing lag.
fn fixing_lag_days(index: &AnyIndex) -> u16 {
    match index {
        AnyIndex::Overnight(i) => i.publication_lag_days,
        AnyIndex::Ibor(i) => i.fixing_lag_days,
        _ => unreachable!("rate indices only"),
    }
}

/// Only a term index has a tenor; Python raises where this answers `None`.
fn tenor(index: &AnyIndex) -> Option<Period> {
    match index {
        AnyIndex::Ibor(i) => Some(i.tenor),
        _ => None,
    }
}

fn all_prints() -> Result<FixingStore> {
    fixings(&[USD_SOFR_PRINTS, EUR_ESTR_PRINTS, GBP_SONIA_PRINTS])
}

// --- 1. Resolve an index from the registry -----------------------------------
// A code resolves to an index carrying its conventions; matching ignores case
// and the code written back is the registered one. The lag column is the
// index's own, in business days: a publication lag for an overnight rate, the
// spot lag a term rate fixes ahead of its value date. The fixing calendar is
// the publisher's, not a currency's: SOFR follows the New York Fed's own
// holidays, Term SOFR the bond-market calendar.
fn resolve_from_the_registry() {
    println!(
        "{:<17} {:<10} {:<14} {:<16} {:>3}",
        "code", "kind", "day count", "fixing calendar", "lag"
    );
    for spelling in [
        "usd-sofr",
        "EUR-ESTR",
        "GBP-SONIA",
        "USD-SOFR-TERM-3M",
        "EUR-EURIBOR-3M",
    ] {
        let index = resolve(spelling);
        println!(
            "{:<17} {:<10} {:<14} {:<16} {:>3}",
            code(&index),
            index.kind(),
            day_count(&index).code(),
            fixing_calendar(&index).name(),
            fixing_lag_days(&index)
        );
        assert_eq!(code(&index), spelling.to_uppercase());
        assert!(matches!(
            day_count(&index),
            DayCountFraction::Act360 | DayCountFraction::Act365Fixed
        ));
    }
    // The registry is enumerable as (kind, accessor, code), and every code
    // resolves to an index of the kind it is listed under.
    let listed = index_codes();
    let mut kinds: Vec<&str> = listed.iter().map(|(kind, _, _)| *kind).collect();
    kinds.sort_unstable();
    kinds.dedup();
    println!("{} registered indices of kinds {kinds:?}", listed.len());
    for (kind, _, listed_code) in &listed {
        let index = resolve(listed_code);
        assert!(code(&index) == *listed_code && index.kind() == *kind);
    }
}

// --- 2. Overnight and term: the tenor ----------------------------------------
// A term index quotes one rate for a fixed window, so it has a tenor. An
// overnight index quotes a one-day rate a coupon compounds over whatever period
// it has, so it has none, and asking for one is refused rather than guessed.
fn the_tenor() {
    assert_eq!(
        tenor(&resolve("USD-SOFR-TERM-3M")).map(|t| t.to_string()),
        Some("3M".to_owned())
    );
    assert!(
        tenor(&resolve("USD-SOFR")).is_none(),
        "an overnight index carries no tenor"
    );
    println!("tenor of USD-SOFR: none, an overnight index carries no tenor");
}

// --- 3. A term index's fixing date and window --------------------------------
// A period starting on the IMM date fixes two business days earlier on the
// index's fixing calendar, and the rate it fixes covers the index's own window:
// the start advanced by the tenor under the index's business-day convention and
// end-of-month rule. That window need not match the coupon's accrual period;
// the index decides the rate, the coupon decides the accrual.
fn fixing_and_window() {
    let start = ACCRUAL_START;
    for spelling in ["USD-SOFR-TERM-3M", "EUR-EURIBOR-3M"] {
        let any = resolve(spelling);
        let AnyIndex::Ibor(term) = &any else {
            unreachable!("a term index")
        };
        let (fixing, window_end) = (term.fixing_date(start), term.maturity_date(start));
        println!(
            "{:<17} fixes {fixing} for {start} to {window_end}",
            code(&any)
        );
        let calendar = fixing_calendar(&any);
        assert_eq!(
            fixing,
            calendar.add_business_days(start, -i64::from(fixing_lag_days(&any)))
        );
        assert_eq!(
            window_end,
            calendar.advance(
                start,
                tenor(&any).expect("a term index"),
                term.business_day_convention(),
                term.end_of_month()
            )
        );
    }
}

// --- 4. An index of your own ---------------------------------------------------
// A rate the registry does not carry (an in-house funding index, a new
// benchmark) is built from its conventions. Building one registers nothing:
// the value is passed where it is used, and its code still does not resolve,
// so no other book can pick it up by name.
fn your_own_index() -> Result<AnyIndex> {
    let start = ACCRUAL_START;
    let new_york = calendar("USNY")?;
    let desk = AnyIndex::Ibor(IborIndex::new(helixrs::IborIndexTerms {
        name: "DESKIBOR".into(),
        currency: helixrs::Currency::USD,
        tenor: "6M".parse()?,
        day_count: DayCountFraction::Act360,
        fixing_calendar: new_york.clone(),
        fixing_lag_days: 2,
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
        end_of_month: true,
    }));
    let AnyIndex::Ibor(built) = &desk else {
        unreachable!("a term index")
    };
    println!(
        "built {} ({}): fixes {} for {start}",
        code(&desk),
        desk.kind(),
        built.fixing_date(start)
    );
    assert!(code(&desk) == "USD-DESKIBOR-6M" && desk.kind() == "Ibor");
    assert_eq!(
        new_york.add_business_days(built.fixing_date(start), 2),
        start
    );
    assert!(
        index(&code(&desk)).is_none(),
        "a built index must not register itself"
    );
    Ok(desk)
}

// --- 5. Projecting a rate off the curve --------------------------------------
// An index projects its rate off a discount curve as simple interest over its
// own window on its own day count: (P(start) / P(end) - 1) / tau. A term rate
// spans its tenor; an overnight rate spans one business day of its publisher's
// calendar. Both are read off the same SOFR curve the shared close marks.
fn project(desk: &AnyIndex) -> Result<MarketContext> {
    let start = ACCRUAL_START;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (curve, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD discount curve");
    let view = curve.view::<f64>();
    let act360 = DayCountFraction::Act360;
    let window_end = |index: &AnyIndex| match index {
        AnyIndex::Ibor(term) => term.maturity_date(start),
        _ => fixing_calendar(index).add_business_days(start, 1),
    };
    for index in [
        resolve("USD-SOFR-TERM-3M"),
        desk.clone(),
        resolve("USD-SOFR"),
    ] {
        let end = window_end(&index);
        let projected = index.forecast(&view, start)?;
        let by_hand =
            (view.discount(start)? / view.discount(end)? - 1.0) / act360.year_fraction(start, end);
        println!(
            "{:<17} projects {:.6}% over {start} to {end}",
            code(&index),
            100.0 * projected
        );
        assert_eq!(day_count(&index), act360);
        assert!((projected - by_hand).abs() < 1e-12);
    }
    Ok(market)
}

// --- 6. Publishing prints to a market ----------------------------------------
// A market holds what each index printed, keyed by index and date. Reading a
// date the store holds returns the print; `try_fixing` answers None for a date
// nothing was published on, such as the close itself. A mistyped index (a zero
// for an O) is refused when published, and so is one date printed twice at two
// different rates: a fixing is a fact, and a store does not pick between two.
fn publish(market: MarketContext) -> Result<MarketContext> {
    let market = market.with_fixings(all_prints()?);
    let table = market.fixings();
    for ((index, day), rate) in table
        .parameter_keys()
        .iter()
        .zip(table.parameters())
        .take(3)
    {
        println!("{index:<10} {day}  {rate:.5}");
    }
    let every = [USD_SOFR_PRINTS, EUR_ESTR_PRINTS, GBP_SONIA_PRINTS].concat();
    assert_eq!(table.len(), every.len());
    let read = table.view::<f64>();
    for (index, day, rate) in &every {
        assert_eq!(read.fixing(index, *day)?, *rate);
    }
    assert_eq!(market.try_fixing("USD-SOFR", MARKET_DATE), None);
    let day = date(2026, 10, 30);
    for bad in [
        vec![(FixingKey::from("USD-S0FR"), day, 0.0395)],
        vec![
            (FixingKey::from("USD-SOFR"), day, 0.0395),
            (FixingKey::from("USD-SOFR"), day, 0.0396),
        ],
    ] {
        let refused = FixingStore::from_observations_checked(&bad)
            .expect_err("a mistyped index or a conflicting print must be refused");
        println!(
            "refused: {}",
            refused.to_string().split(';').next().unwrap_or_default()
        );
    }
    Ok(market)
}

// --- 7. The prints a seasoned trade needs ---------------------------------------
// A two-year SOFR receiver traded Tuesday 20 October 2026 started accruing at
// spot, Thursday 22 October. At the close it has accrued 22 to 30 October, so
// its valuation needs exactly those prints: not the earlier ones the market
// also holds, and not the close's own, which is projected until tomorrow.
// Without them the valuation is refused, naming the first missing date.
fn seasoned_trade(market: &MarketContext) -> Result<(AnyInstrument, f64)> {
    let seasoned = template("USD-SOFR-OIS")?
        .swap(date(2026, 10, 20))?
        .with_maturity("2Y".parse::<Termination>()?)?
        .with_notional(25e6)
        .with_fixed_rate(0.0381)
        .build()?;
    let needed = seasoned.fixings_needed(MARKET_DATE);
    let shown: Vec<String> = needed.iter().map(|(_, day)| day.to_string()).collect();
    println!("prints needed: {}", shown.join(", "));
    let accrued: Vec<(String, Date)> = USD_SOFR_PRINTS
        .iter()
        .map(|(index, day, _)| ((*index).to_owned(), *day))
        .filter(|(_, day)| *day >= date(2026, 10, 22))
        .collect();
    assert_eq!(needed, accrued);
    let bare = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let refused = seasoned
        .npv(&bare)
        .expect_err("a seasoned trade must refuse to value without its prints");
    println!("without them: {refused}");
    assert!(refused.to_string().contains("2026-10-22"));
    let projected_value = seasoned.npv(market)?;
    println!("value with the prints, today's reset projected: {projected_value:.2}");
    Ok((seasoned, projected_value))
}

// --- 8. Read or projected: the observation rule ------------------------------
// Suppose the close's own print is already in hand (published early, for the
// illustration): the reset on the valuation date is then read instead of
// projected, and the value moves. A print dated after the valuation date is
// not seen at all, so a stored value cannot leak tomorrow into today; the same
// market moved past that date reads it.
fn observation_rule(
    market: &MarketContext,
    seasoned: &AnyInstrument,
    projected_value: f64,
) -> Result<()> {
    let (close_print, next_day, next_print) = (0.0399, date(2026, 11, 3), 0.0397);
    let mut observations: Vec<(FixingKey, Date, f64)> =
        [USD_SOFR_PRINTS, EUR_ESTR_PRINTS, GBP_SONIA_PRINTS]
            .concat()
            .iter()
            .map(|(index, day, rate)| (FixingKey::from(*index), *day, *rate))
            .collect();
    observations.push((FixingKey::from("USD-SOFR"), MARKET_DATE, close_print));
    observations.push((FixingKey::from("USD-SOFR"), next_day, next_print));
    let printed = market
        .clone()
        .with_fixings(FixingStore::from_observations_checked(&observations)?);
    let printed_value = seasoned.npv(&printed)?;
    println!("value with today's reset printed:             {printed_value:.2}");
    assert_ne!(printed_value, projected_value);
    assert_eq!(
        printed.try_fixing("USD-SOFR", MARKET_DATE),
        Some(close_print)
    );
    assert_eq!(printed.try_fixing("USD-SOFR", next_day), None);
    assert_eq!(
        printed
            .on(date(2026, 11, 4))
            .try_fixing("USD-SOFR", next_day),
        Some(next_print)
    );
    Ok(())
}

fn main() -> Result<()> {
    resolve_from_the_registry();
    the_tenor();
    fixing_and_window();
    let desk = your_own_index()?;
    let market = project(&desk)?;
    let market = publish(market)?;
    let (seasoned, projected_value) = seasoned_trade(&market)?;
    observation_rule(&market, &seasoned, projected_value)
}
