//! A book's report by trade against each trade reported alone.
//!
//! The reference is a book holding one trade, reported on the same market:
//! one risk pass per trade. `report_by_trade` records a block of trades once
//! and sweeps it per trade, and is held here to the same rows, to the bit.

use crate::common::{d, eur, usd};
use helixrs::trading::presets::{DV01, NPV, PAR_DV01, PAR_LADDER, Preset};
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Column, CurrencyPair, FixingKey, FixingStore, FxRates,
    MarketContext, QuoteSheet, Records, Side, Termination, report_records, template,
};
use jiff::civil::{Date, Weekday};

fn close() -> Date {
    d(2026, 11, 2)
}

/// Made-up par closes on the two overnight curves.
const SHEET: &[(&str, &str, f64)] = &[
    ("USD-SOFR-OIS", "1M", 0.03948),
    ("USD-SOFR-OIS", "6M", 0.03874),
    ("USD-SOFR-OIS", "1Y", 0.03812),
    ("USD-SOFR-OIS", "2Y", 0.03745),
    ("USD-SOFR-OIS", "5Y", 0.03768),
    ("USD-SOFR-OIS", "10Y", 0.03951),
    ("USD-SOFR-OIS", "30Y", 0.04052),
];
const EUR_SHEET: &[(&str, &str, f64)] = &[
    ("EUR-ESTR-OIS", "1M", 0.0244),
    ("EUR-ESTR-OIS", "1Y", 0.0231),
    ("EUR-ESTR-OIS", "2Y", 0.0229),
    ("EUR-ESTR-OIS", "5Y", 0.0241),
    ("EUR-ESTR-OIS", "10Y", 0.0262),
    ("EUR-ESTR-OIS", "30Y", 0.0271),
];

/// Two overnight curves from par quotes, a spot between them, and two months
/// of weekday prints of each index (made up) for the seasoned trades to read.
fn market() -> MarketContext {
    let mut prints = Vec::new();
    let mut day = close() - jiff::Span::new().days(60);
    while day < close() {
        if !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday) {
            prints.push((FixingKey::Typed("USD-SOFR".to_owned()), day, 0.039));
            prints.push((FixingKey::Typed("EUR-ESTR".to_owned()), day, 0.0244));
        }
        day += jiff::Span::new().days(1);
    }
    MarketContext::new(close())
        .with_fixings(FixingStore::from_observations_checked(&prints).expect("known indices"))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.0825)]).expect("a spot"),
        )
        .with_recipe_quotes(
            CollateralSpec::Currency(usd()),
            &QuoteSheet::from_rows(SHEET.iter().copied()).expect("a sheet"),
        )
        .expect("a USD curve")
        .with_recipe_quotes(
            CollateralSpec::Currency(eur()),
            &QuoteSheet::from_rows(EUR_SHEET.iter().copied()).expect("a sheet"),
        )
        .expect("a EUR curve")
}

/// Trade `i`: a swap on one of the two curves, its tenor, size, rate and
/// side varying with `i`; every fifth one traded three weeks before the
/// close, so it reads prints.
fn swap(i: usize, both: bool) -> AnyInstrument {
    let name = if both && i % 3 == 1 {
        "EUR-ESTR-OIS"
    } else {
        "USD-SOFR-OIS"
    };
    let traded = if i % 5 == 4 { d(2026, 10, 12) } else { close() };
    let tenors = ["1Y", "2Y", "3Y", "5Y", "7Y", "10Y", "20Y"];
    let step = f64::from(u32::try_from(i % 41).expect("below 41"));
    template(name)
        .expect("a template")
        .swap(traded)
        .expect("a builder")
        .with_maturity(
            tenors[i % tenors.len()]
                .parse::<Termination>()
                .expect("a tenor"),
        )
        .expect("a maturity")
        .with_notional(1e6 + 1e4 * step)
        .with_fixed_rate(0.03 + 0.0001 * step)
        .with_side(if i.is_multiple_of(2) {
            Side::Receiver
        } else {
            Side::Payer
        })
        .build()
        .expect("a swap")
}

/// The rows each trade's own one-trade book reports on `market`, under its
/// id.
///
/// The one market the book under test holds, not a second build of it: a par
/// reading over two curves adds them in the order their ladders sit in
/// memory, so two builds of one market can differ in a total's last bit.
fn alone(
    trades: &[(String, AnyInstrument)],
    market: &MarketContext,
    shape: impl Fn(Book) -> Book,
    m: &[Preset],
) -> Records {
    let (mut ids, mut rows) = (Vec::new(), Vec::new());
    for (id, instrument) in trades {
        let book = shape(Book::new().add(id.clone(), instrument.clone(), 1.0))
            .attach_market(market.clone());
        let own = book.report(m, close()).expect("reports");
        ids.extend(std::iter::repeat_n(id.clone(), own.len()));
        rows.extend(own);
    }
    let mut columns = vec![("trade", Column::Text(ids))];
    columns.extend(report_records(&rows).iter().cloned());
    Records::new(columns)
}

/// The two tables are the same cells, the numbers to the bit.
fn same(by_trade: &Records, reference: &Records) {
    assert_eq!(by_trade.len(), reference.len(), "row counts");
    let cell = |r: &Records, name: &str, at: usize| -> String {
        match &r[name] {
            Column::Text(t) => t[at].clone(),
            Column::Number(n) => format!("{:e} ({:#x})", n[at], n[at].to_bits()),
            Column::Date(dates) => format!("{:?}", dates[at]),
        }
    };
    for name in by_trade.columns() {
        if by_trade[name] != reference[name] {
            let at = (0..by_trade.len())
                .find(|i| cell(by_trade, name, *i) != cell(reference, name, *i))
                .expect("a differing cell");
            let row =
                |r: &Records| -> Vec<String> { r.columns().map(|c| cell(r, c, at)).collect() };
            panic!(
                "{name} row {at}:\n  {:?}\n  {:?}",
                row(by_trade),
                row(reference)
            );
        }
    }
    assert_eq!(by_trade, reference);
    let bits = |r: &Records| -> Vec<u64> {
        r["value"]
            .numbers()
            .expect("numbers")
            .iter()
            .map(|v| v.to_bits())
            .collect()
    };
    assert_eq!(bits(by_trade), bits(reference));
}

const MEASURES: [Preset; 4] = [NPV, DV01, PAR_DV01, PAR_LADDER];

/// One currency, more than two blocks, seasoned trades among them.
#[test]
fn a_report_by_trade_is_each_trade_reported_alone() {
    let trades: Vec<_> = (0..600)
        .map(|i| (format!("T{i}"), swap(i, false)))
        .collect();
    let market = market();
    let book = trades
        .iter()
        .fold(Book::new(), |b, (id, i)| b.add(id.clone(), i.clone(), 1.0))
        .attach_market(market.clone());
    let by_trade = book.report_by_trade(&MEASURES, close()).expect("reports");
    assert!(by_trade.len() > 600 * 3);
    same(&by_trade, &alone(&trades, &market, |b| b, &MEASURES));
}

/// Two currencies reported in one: a converted trade's rows carry the
/// conversion's risk, as its own book's do, whichever trade of its block
/// read the rate first.
#[test]
fn a_converted_trade_reports_as_it_does_alone() {
    let trades: Vec<_> = (0..300).map(|i| (format!("T{i}"), swap(i, true))).collect();
    let market = market();
    let book = trades
        .iter()
        .fold(Book::new(), |b, (id, i)| b.add(id.clone(), i.clone(), 1.0))
        .reporting_in(usd())
        .attach_market(market.clone());
    let by_trade = book.report_by_trade(&MEASURES, close()).expect("reports");
    same(
        &by_trade,
        &alone(&trades, &market, |b| b.reporting_in(usd()), &MEASURES),
    );
}

/// A book of two currencies with none declared has no one currency to report
/// in: each trade is still reported in its own, as it is alone.
#[test]
fn a_mixed_book_with_no_reporting_currency_reports_each_trade_in_its_own() {
    let trades: Vec<_> = (0..12).map(|i| (format!("T{i}"), swap(i, true))).collect();
    let market = market();
    let book = trades
        .iter()
        .fold(Book::new(), |b, (id, i)| b.add(id.clone(), i.clone(), 1.0))
        .attach_market(market.clone());
    let by_trade = book.report_by_trade(&MEASURES, close()).expect("reports");
    same(&by_trade, &alone(&trades, &market, |b| b, &MEASURES));
}
