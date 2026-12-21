//! A portfolio of books on one market: held, sliced and grouped by the
//! books' metadata, consolidated into one book, and reported and explained by
//! group on one pair of markets. The quotes and prices here are made up.

use crate::common::d;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use helixrs::statics::securities::{BondMeasure, CouponType};
use helixrs::{
    AnyInstrument, BondQuoteMark, BondStatic, Book, BookPnlError, CallableBond, CollateralSpec,
    Column, Currency, CurveRecipe, CurveRecipes, DataSource, DayCountFraction, Demand, Dimension,
    ExplainLeg, FixedRateBond, Frequency, FxSpot, Locator, MarketContext, MarketData,
    MarketDataSource, Period, Portfolio, PricingError, Records, RiskError, SourceError,
    StripQuotes, Trade, presets, report_records, template,
};
use jiff::civil::Date;

const UST: &str = "US0000000006";
const GILT: &str = "GB0000000002";
const TENORS: [&str; 6] = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"];

pub(crate) fn d1() -> Date {
    d(2026, 10, 1)
}

pub(crate) fn d2() -> Date {
    d(2026, 10, 2)
}

fn strip(template: &str, level: f64, observed: Date) -> StripQuotes {
    StripQuotes {
        template: template.to_owned(),
        observed,
        entries: TENORS
            .iter()
            .enumerate()
            .map(|(i, t)| {
                (
                    Locator::Tenor(t.parse::<Period>().unwrap()),
                    level + 0.0005 * f64::from(u32::try_from(i).unwrap()),
                )
            })
            .collect(),
        convexity: Vec::new(),
    }
}

/// A desk serving USD and GBP OIS strips, GBPUSD, SOFR prints and clean prices
/// for the two bonds. Every level moves on every call, the prints included,
/// unless the desk is [`steady`](Desk::steady): then the prints come back
/// unchanged, as a real source's mostly do.
pub(crate) struct Desk {
    calls: AtomicUsize,
    down: AtomicBool,
    steady: AtomicBool,
}

impl Desk {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Desk {
            calls: AtomicUsize::new(0),
            down: AtomicBool::new(false),
            steady: AtomicBool::new(false),
        })
    }

    /// A desk whose prints never move, whatever the call.
    pub(crate) fn steady() -> Arc<Self> {
        let desk = Self::new();
        desk.steady.store(true, Ordering::SeqCst);
        desk
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// Every later fetch is refused.
    pub(crate) fn go_down(&self) {
        self.down.store(true, Ordering::SeqCst);
    }
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(SourceError::Source {
                source: "desk".into(),
                message: "down".into(),
            });
        }
        let n = f64::from(u32::try_from(self.calls.fetch_add(1, Ordering::SeqCst)).unwrap());
        let moved = if self.steady.load(Ordering::SeqCst) {
            0.0
        } else {
            n
        };
        let held = [
            strip("USD-SOFR-OIS", 0.040 + 1e-4 * n, as_of),
            strip("GBP-SONIA-OIS", 0.038 - 1e-4 * n, as_of),
        ];
        Ok(MarketData {
            strips: held
                .into_iter()
                .filter(|s| demand.strips.iter().any(|k| k.template == s.template))
                .collect(),
            fixings: demand
                .fixings
                .iter()
                .map(|(s, day)| (s.clone(), *day, 0.0431 + 1e-6 * moved))
                .collect(),
            fx: demand
                .fx
                .iter()
                .map(|pair| FxSpot {
                    pair: *pair,
                    rate: 1.30 + 0.01 * n,
                    observed: as_of,
                })
                .collect(),
            bond_quotes: [(UST, 101.0 + 0.25 * n), (GILT, 99.0 - 0.15 * n)]
                .into_iter()
                .filter(|(id, _)| demand.bond_quotes.iter().any(|asked| asked == id))
                .map(|(id, value)| BondQuoteMark {
                    id: id.to_owned(),
                    value,
                    measure: BondMeasure::CleanPrice,
                    observed: as_of,
                })
                .collect(),
            ..MarketData::default()
        })
    }
}

fn recipes() -> CurveRecipes {
    let mut recipes = CurveRecipes::with_defaults();
    for (ccy, ois, index) in [
        ("USD", "USD-SOFR-OIS", "SOFR"),
        ("GBP", "GBP-SONIA-OIS", "SONIA"),
    ] {
        recipes
            .insert(
                ccy.parse::<CollateralSpec>().unwrap(),
                CurveRecipe::new(ccy)
                    .with_par_swaps(ois)
                    .unwrap()
                    .with_telescoping(index),
            )
            .unwrap();
    }
    recipes
}

fn stat(id: &str, ccy: &str, coupon: f64, issue: Date, maturity: Date) -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: ccy.parse().expect("a currency code"),
        coupon_rate: coupon,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue,
        maturity,
    })
}

fn statics() -> [BondStatic; 2] {
    [
        stat(UST, "USD", 0.045, d(2023, 11, 15), d(2033, 11, 15)),
        stat(GILT, "GBP", 0.045, d(2009, 9, 7), d(2034, 9, 7)),
    ]
}

fn bond(security: &BondStatic) -> AnyInstrument {
    let bond = FixedRateBond::from_security(security).expect("a valid static");
    AnyInstrument::Callable(Box::new(
        CallableBond::new(bond, Vec::new()).spread_by(&security.instrument_id),
    ))
}

fn swap(trade_date: Date, rate: f64) -> AnyInstrument {
    template("USD-SOFR-OIS")
        .unwrap()
        .swap(trade_date)
        .unwrap()
        .with_fixed_rate(rate)
        .build()
        .unwrap()
}

pub(crate) fn usd() -> Currency {
    "USD".parse().unwrap()
}

/// Seasoned and new USD swaps, the first paying a coupon in October 2026.
pub(crate) fn swaps() -> Vec<Trade> {
    vec![
        Trade::new("OLD", swap(d(2025, 10, 3), 0.03), 1.0),
        Trade::new("NEW", swap(d1(), 0.04), -2.0),
    ]
}

pub(crate) fn treasuries() -> Vec<Trade> {
    vec![Trade::new("UST", bond(&statics()[0]), 3.0)]
}

pub(crate) fn gilts() -> Vec<Trade> {
    vec![Trade::new("GILT", bond(&statics()[1]), -2.0)]
}

/// An undated market with the recipes and the two securities, fetching from `desk`.
pub(crate) fn desk_market(desk: &Arc<Desk>) -> MarketContext {
    MarketContext::undated()
        .with_recipes(recipes())
        .with_securities(statics())
        .expect("no conflict")
        .with_data_source(Some(DataSource::new(desk.clone())))
}

/// Three described books: swaps in London, Treasuries in New York, gilts in London.
pub(crate) fn books() -> Vec<Book> {
    vec![
        Book::of(swaps())
            .labelled(Dimension::Name, "SWAPS")
            .labelled(Dimension::Desk, "RATES")
            .labelled(Dimension::TradingLocation, "LDN")
            .labelled(Dimension::AccountingTreatment, "FVTPL"),
        Book::of(treasuries())
            .labelled(Dimension::Name, "UST")
            .labelled(Dimension::Desk, "GOVT")
            .labelled(Dimension::TradingLocation, "NYC")
            .labelled(Dimension::AccountingTreatment, "FVTPL"),
        Book::of(gilts())
            .labelled(Dimension::Name, "GILTS")
            .labelled(Dimension::Desk, "GOVT")
            .labelled(Dimension::TradingLocation, "LDN"),
    ]
}

/// The three books as a USD portfolio on `desk`'s market, fetched at [`d1`].
pub(crate) fn portfolio(desk: &Arc<Desk>) -> Portfolio {
    let mut portfolio = Portfolio::of(books())
        .reporting_in(usd())
        .attach_market(desk_market(desk));
    portfolio.fetch_market_data(d1()).expect("fetched");
    portfolio
}

/// Whether `parts` sum to `whole` within the specification's tolerance.
pub(crate) fn sums(parts: &[f64], whole: f64) -> bool {
    let scale: f64 = parts.iter().map(|v| v.abs()).sum();
    (parts.iter().sum::<f64>() - whole).abs() <= 1e-9 * scale + 1e-9
}

pub(crate) fn text<'r>(table: &'r Records, name: &str) -> &'r [String] {
    match table.column(name) {
        Some(Column::Text(values)) => values,
        other => panic!("{name} is not a text column: {other:?}"),
    }
}

pub(crate) fn numbers<'r>(table: &'r Records, name: &str) -> &'r [f64] {
    match table.column(name) {
        Some(Column::Number(values)) => values,
        other => panic!("{name} is not a number column: {other:?}"),
    }
}

fn keys(groups: &[(Vec<String>, Book)]) -> Vec<Vec<&str>> {
    groups
        .iter()
        .map(|(key, _)| key.iter().map(String::as_str).collect())
        .collect()
}

fn ids(book: &Book) -> Vec<&str> {
    book.trades().iter().map(|t| t.id.as_str()).collect()
}

// --- Holding ---------------------------------------------------------------------

#[test]
fn a_portfolio_lists_its_books_in_order() {
    let portfolio = Portfolio::of(books());
    assert_eq!(portfolio.len(), 3);
    assert!(!portfolio.is_empty());
    let names: Vec<_> = portfolio
        .books()
        .iter()
        .map(|b| b.label(Dimension::Name).unwrap())
        .collect();
    assert_eq!(names, ["SWAPS", "UST", "GILTS"]);
    assert!(Portfolio::new().is_empty());
    assert!(Portfolio::new().consolidated().is_empty());
}

#[test]
fn a_member_books_own_market_is_not_read() {
    let desk = Desk::new();
    let whole = portfolio(&desk);
    let on_d1 = whole.market_context().unwrap().clone();
    // The same book carrying a market fetched later, at moved levels.
    let mut elsewhere = Book::of(swaps()).attach_market(desk_market(&desk));
    elsewhere.fetch_market_data(d1()).unwrap();
    assert!(
        elsewhere.npv(d1()).unwrap() != Book::of(swaps()).npv_on(&on_d1).unwrap(),
        "the member's own market values it differently"
    );
    let held = Portfolio::of(vec![elsewhere]).attach_market(on_d1.clone());
    assert!(held.books()[0].market_context().is_none());
    assert_eq!(
        held.consolidated().npv(d1()).unwrap().to_bits(),
        Book::of(swaps()).npv_on(&on_d1).unwrap().to_bits()
    );
}

#[test]
fn a_portfolio_with_no_market_groups_but_does_not_value() {
    let portfolio = Portfolio::of(books()).reporting_in(usd());
    assert_eq!(portfolio.by(&[Dimension::Desk]).len(), 2);
    assert_eq!(portfolio.matching(&[(Dimension::Desk, "GOVT")]).len(), 2);
    let refused = portfolio.consolidated().npv(d1()).unwrap_err();
    assert!(
        matches!(refused, PricingError::NoSnapshot { as_of } if as_of == d1()),
        "{refused}"
    );
    let refused = portfolio
        .report(&[presets::NPV], d1(), &[Dimension::Desk])
        .unwrap_err();
    assert!(refused.to_string().contains("2026-10-01"), "{refused}");
}

#[test]
fn a_mixed_currency_portfolio_states_its_reporting_currency() {
    let desk = Desk::new();
    let market = portfolio(&desk).market_context().unwrap().clone();
    let unstated = Portfolio::of(books()).attach_market(market.clone());
    let refused = unstated.consolidated().npv(d1()).unwrap_err();
    assert!(
        matches!(refused, PricingError::MixedCurrencyBook { .. }),
        "{refused}"
    );
    let direct = Book::of([swaps(), treasuries(), gilts()].concat())
        .npv_on(&market)
        .unwrap_err();
    assert_eq!(refused.to_string(), direct.to_string());
    // A slice in one currency needs none.
    let usd_only = unstated.matching(&[(Dimension::Desk, "RATES")]);
    assert!(usd_only.consolidated().npv(d1()).is_ok());
    assert!(
        unstated
            .reporting_in(usd())
            .consolidated()
            .npv(d1())
            .is_ok()
    );
}

// --- Consolidating ------------------------------------------------------------------

#[test]
fn the_consolidated_book_is_the_book_of_the_same_trades() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let market = portfolio.market_context().unwrap().clone();
    let whole = portfolio.consolidated();
    let direct = Book::of([swaps(), treasuries(), gilts()].concat()).reporting_in(usd());
    assert_eq!(ids(&whole), ["OLD", "NEW", "UST", "GILT"]);
    assert_eq!(
        whole.npv(d1()).unwrap().to_bits(),
        direct.npv_on(&market).unwrap().to_bits()
    );
    let (value, risk) = whole.risk(d1()).unwrap();
    let (direct_value, direct_risk) = direct.risk_on(&market).unwrap();
    assert_eq!(value.to_bits(), direct_value.to_bits());
    assert_eq!(risk.entries(), direct_risk.entries());
    let measures = [presets::NPV, presets::DV01, presets::DV01_BY_CURVE];
    assert_eq!(
        whole.report(&measures, d1()).unwrap(),
        direct.report_on(&market, &measures).unwrap()
    );
    // Instruments are shared with the member books, not copied.
    assert!(Arc::ptr_eq(
        &whole.trades()[0].instrument,
        &portfolio.books()[0].trades()[0].instrument
    ));
}

#[test]
fn equal_and_opposite_positions_in_two_books_net_to_no_risk() {
    let desk = Desk::new();
    let market = portfolio(&desk).market_context().unwrap().clone();
    let held = Arc::new(swap(d1(), 0.04));
    let long = Book::new().add("T1", Arc::clone(&held), 1.0);
    let short = Book::new().add("T1", Arc::clone(&held), -1.0);
    let held = Arc::clone(&held);
    let whole = Portfolio::of(vec![long, short])
        .attach_market(market)
        .consolidated();
    assert_eq!(ids(&whole), ["T1", "T1"], "a repeated id keeps both rows");
    assert_eq!(whole.npv_by_trade(d1()).unwrap().len(), 2);
    assert_eq!(whole.npv(d1()).unwrap(), 0.0);
    let one_side = Book::new()
        .add("T1", held, 1.0)
        .report_on(whole.market_context().unwrap(), &[presets::DV01])
        .unwrap()[0]
        .value;
    let rows = whole.report(&[presets::DV01_BY_CURVE], d1()).unwrap();
    assert!(!rows.is_empty() && one_side.abs() > 1e-6);
    // Zero to the round-off of the pass that sums the two sides.
    assert!(
        rows.iter()
            .all(|row| row.value.abs() <= 1e-9 * one_side.abs()),
        "{rows:?} against {one_side}"
    );
}

#[test]
fn a_handed_back_book_carries_what_its_members_share() {
    let portfolio = Portfolio::of(books());
    let groups = portfolio.by(&[Dimension::Desk]);
    let govt = &groups[1].1;
    assert_eq!(govt.label(Dimension::Desk), Some("GOVT"));
    assert_eq!(govt.label(Dimension::Name), None);
    assert_eq!(govt.label(Dimension::TradingLocation), None);
    assert_eq!(govt.label(Dimension::AccountingTreatment), None);
    let rates = &groups[0].1;
    for dimension in Dimension::members() {
        assert_eq!(
            rates.label(*dimension),
            portfolio.books()[0].label(*dimension)
        );
    }
    let whole = portfolio.consolidated();
    assert!(
        Dimension::members()
            .iter()
            .all(|d| whole.label(*d).is_none())
    );
}

// --- Slicing and grouping -----------------------------------------------------------

#[test]
fn a_portfolio_is_sliced_by_metadata() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let name = |p: &Portfolio| -> Vec<String> {
        p.books()
            .iter()
            .map(|b| b.label(Dimension::Name).unwrap().to_owned())
            .collect()
    };
    let govt = portfolio.matching(&[(Dimension::Desk, "GOVT")]);
    assert_eq!(name(&govt), ["UST", "GILTS"]);
    assert_eq!(govt.reporting(), Some(usd()));
    assert_eq!(govt.market_context().unwrap().dates(), vec![d1()]);
    let both = portfolio.matching(&[
        (Dimension::Desk, "GOVT"),
        (Dimension::TradingLocation, "LDN"),
    ]);
    assert_eq!(name(&both), ["GILTS"]);
    let unset = portfolio.matching(&[(Dimension::AccountingTreatment, "")]);
    assert_eq!(name(&unset), ["GILTS"]);
    assert_eq!(portfolio.matching(&[(Dimension::Business, "")]).len(), 3);
    assert!(portfolio.matching(&[(Dimension::Desk, "FX")]).is_empty());
    assert!(portfolio.matching(&[(Dimension::Desk, "govt")]).is_empty());
    assert_eq!(portfolio.matching(&[]).len(), 3);
}

#[test]
fn a_portfolio_is_grouped_into_one_book_per_key() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let by_location = portfolio.by(&[Dimension::TradingLocation]);
    assert_eq!(keys(&by_location), [["LDN"], ["NYC"]]);
    assert_eq!(ids(&by_location[0].1), ["OLD", "NEW", "GILT"]);
    assert_eq!(ids(&by_location[1].1), ["UST"]);
    let two = portfolio.by(&[Dimension::Desk, Dimension::TradingLocation]);
    assert_eq!(
        keys(&two),
        [["RATES", "LDN"], ["GOVT", "NYC"], ["GOVT", "LDN"]]
    );
    let by_treatment = portfolio.by(&[Dimension::AccountingTreatment]);
    assert_eq!(keys(&by_treatment), [["FVTPL"], [""]]);
    assert_eq!(ids(&by_treatment[1].1), ["GILT"]);
    assert_eq!(portfolio.by(&[Dimension::Name]).len(), 3);
    // Every book falls in exactly one group, on the portfolio's market and currency.
    for groups in [&by_location, &two, &by_treatment] {
        let trades: usize = groups.iter().map(|(_, book)| book.len()).sum();
        assert_eq!(trades, 4);
        for (_, book) in groups {
            assert_eq!(book.market_context().unwrap().dates(), vec![d1()]);
            assert!(book.npv(d1()).is_ok());
        }
    }
    let values: Vec<f64> = by_location
        .iter()
        .map(|(_, book)| book.npv(d1()).unwrap())
        .collect();
    assert!(sums(&values, portfolio.consolidated().npv(d1()).unwrap()));
    let whole = portfolio.by(&[]);
    assert_eq!(whole.len(), 1);
    assert!(whole[0].0.is_empty());
    assert_eq!(whole[0].1, portfolio.consolidated());
}

// --- Saving -------------------------------------------------------------------------

#[cfg(feature = "serde")]
#[test]
fn a_saved_portfolio_reads_back_with_its_books_and_metadata() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let bytes = helixrs::persist::to_bytes(&portfolio).expect("a portfolio saves");
    let back: Portfolio = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(back, portfolio);
    assert_eq!(back.reporting(), Some(usd()));
    assert_eq!(back.books()[2].label(Dimension::Desk), Some("GOVT"));
    assert_eq!(
        back.consolidated().npv(d1()).unwrap().to_bits(),
        portfolio.consolidated().npv(d1()).unwrap().to_bits()
    );
}

// --- The grouped report -------------------------------------------------------------

#[test]
fn a_grouped_report_is_each_groups_own_report_under_its_key() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let measures = [presets::NPV, presets::DV01, presets::DV01_BY_CURVE];
    let by = [Dimension::Desk, Dimension::AccountingTreatment];
    let table = portfolio.report(&measures, d1(), &by).unwrap();
    let columns: Vec<_> = table.columns().collect();
    assert_eq!(
        columns,
        [
            "desk",
            "accounting_treatment",
            "measure",
            "label",
            "value",
            "scale",
            "curve",
            "date"
        ]
    );
    let mut at = 0;
    for (key, book) in portfolio.by(&by) {
        let own = report_records(&book.report(&measures, d1()).unwrap());
        for row in 0..own.len() {
            assert_eq!(text(&table, "desk")[at + row], key[0]);
            assert_eq!(text(&table, "accounting_treatment")[at + row], key[1]);
            assert_eq!(text(&table, "label")[at + row], text(&own, "label")[row]);
            assert_eq!(
                numbers(&table, "value")[at + row].to_bits(),
                numbers(&own, "value")[row].to_bits()
            );
        }
        at += own.len();
    }
    assert_eq!(at, table.len());
    assert_eq!(text(&table, "accounting_treatment")[table.len() - 1], "");
    // No date stated is the market's date.
    assert_eq!(portfolio.report(&measures, None, &by).unwrap(), table);
}

#[test]
fn an_ungrouped_report_is_the_consolidated_report() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let measures = [presets::NPV, presets::DV01, presets::DV01_BY_CURVE];
    let table = portfolio.report(&measures, d1(), &[]).unwrap();
    let whole = report_records(&portfolio.consolidated().report(&measures, d1()).unwrap());
    assert_eq!(table, whole);
    assert_eq!(table.columns().next(), Some("measure"));
    assert_eq!(
        Portfolio::new()
            .report(&[presets::NPV], d1(), &[Dimension::Desk])
            .unwrap_err()
            .to_string(),
        Book::new()
            .report(&[presets::NPV], d1())
            .unwrap_err()
            .to_string()
    );
}

#[test]
fn first_order_measures_sum_across_groups_to_the_portfolio() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let measures = [presets::NPV, presets::DV01, presets::DV01_BY_CURVE];
    let whole = portfolio.report(&measures, d1(), &[]).unwrap();
    for by in [Dimension::Desk, Dimension::TradingLocation, Dimension::Name] {
        let grouped = portfolio.report(&measures, d1(), &[by]).unwrap();
        for row in 0..whole.len() {
            let key = (&text(&whole, "measure")[row], &text(&whole, "label")[row]);
            let parts: Vec<f64> = (0..grouped.len())
                .filter(|at| {
                    (
                        &text(&grouped, "measure")[*at],
                        &text(&grouped, "label")[*at],
                    ) == key
                })
                .map(|at| numbers(&grouped, "value")[at])
                .collect();
            assert!(
                sums(&parts, numbers(&whole, "value")[row]),
                "{key:?} by {by}: {parts:?} vs {}",
                numbers(&whole, "value")[row]
            );
        }
    }
    assert!(
        text(&whole, "label")
            .iter()
            .any(|label| label == "discount(GBP)")
    );
}

#[test]
fn a_measure_a_book_refuses_is_refused_before_anything_is_valued() {
    // No market: a valuation would fail on the missing snapshot first.
    let portfolio = Portfolio::of(books()).reporting_in(usd());
    let refused = portfolio
        .report(&[presets::RECOVERY_BUMPED], d1(), &[Dimension::Desk])
        .unwrap_err();
    assert!(
        matches!(refused, RiskError::NotInOnePass { .. }),
        "{refused}"
    );
    let desk = Desk::new();
    let market = crate::portfolio::portfolio(&desk)
        .market_context()
        .unwrap()
        .clone();
    let book = Book::of(swaps())
        .report_on(&market, &[presets::RECOVERY_BUMPED])
        .unwrap_err();
    assert_eq!(refused.to_string(), book.to_string());
}

// --- The grouped explain ------------------------------------------------------------

#[test]
fn a_same_day_explain_fetches_once_and_matches_each_groups_own() {
    let desk = Desk::new();
    let mut portfolio = portfolio(&desk);
    assert_eq!(desk.calls(), 1);
    let before = portfolio.market_context().unwrap().clone();
    let order = helixrs::default_order();
    let by = [Dimension::Name];
    let explained = portfolio.explain_pnl(d1(), d1(), &order, &by).unwrap();
    assert_eq!(desk.calls(), 2, "one fetch for three groups");
    let after = portfolio.market_context().unwrap().clone();
    let total = explained.total();
    assert!(total.actual() != 0.0);
    let whole = helixrs::explain_pnl(&portfolio.consolidated(), &before, &after, &order).unwrap();
    assert_eq!(total.legs, whole.legs);
    let legs = explained.records();
    assert_eq!(
        legs.columns().collect::<Vec<_>>(),
        ["name", "axis", "value"]
    );
    let mut at = 0;
    for (key, book) in portfolio.by(&by) {
        let own = helixrs::explain_pnl(&book, &before, &after, &order).unwrap();
        assert_eq!(own.legs.len(), total.legs.len());
        for (leg, value) in &own.legs {
            assert_eq!(text(legs, "name")[at], key[0]);
            assert_eq!(text(legs, "axis")[at], leg.to_string());
            assert_eq!(numbers(legs, "value")[at].to_bits(), value.to_bits());
            at += 1;
        }
    }
    assert_eq!(at, legs.len());
    for (row, (_, value)) in total.legs.iter().enumerate() {
        let parts: Vec<f64> = (0..3)
            .map(|group| numbers(legs, "value")[group * total.legs.len() + row])
            .collect();
        assert!(sums(&parts, *value));
    }
}

#[test]
fn an_ungrouped_explain_lists_the_portfolios_own_legs() {
    let desk = Desk::new();
    let mut portfolio = portfolio(&desk);
    let explained = portfolio
        .explain_pnl(d1(), d2(), &helixrs::default_order(), &[])
        .unwrap();
    assert_eq!(*explained.records(), explained.total().records());
    assert_eq!(explained.records().columns().next(), Some("axis"));
}

#[test]
fn an_explain_across_days_sums_across_groups_leg_by_leg() {
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let end = d(2026, 10, 16);
    let order = helixrs::default_order();
    let value_before = portfolio.consolidated().npv(d1()).unwrap();
    for by in [
        vec![Dimension::Name],
        vec![Dimension::Desk, Dimension::TradingLocation],
    ] {
        let mut portfolio = portfolio.clone();
        let calls = desk.calls();
        let explained = portfolio.explain_pnl(d1(), end, &order, &by).unwrap();
        assert_eq!(desk.calls(), calls + 1, "the end is one fetch");
        let total = explained.total();
        assert_eq!(total.before.to_bits(), value_before.to_bits());
        assert_eq!(
            total.after.to_bits(),
            portfolio.consolidated().npv(end).unwrap().to_bits()
        );
        assert!(total.cash != 0.0, "the seasoned swap pays its coupon");
        assert!((total.explained() - total.actual()).abs() < 1e-6);
        assert_eq!(total.legs[0].0, ExplainLeg::Cash);
        assert_eq!(total.legs[1].0, ExplainLeg::Carry);
        let legs = explained.records();
        let groups = portfolio.by(&by).len();
        let listed = total.legs.len();
        assert_eq!(legs.len(), groups * listed);
        for group in 0..groups {
            let axes = &text(legs, "axis")[group * listed..(group + 1) * listed];
            assert_eq!(&axes[..2], ["cash", "carry"]);
            assert_eq!(
                axes.last().map(String::as_str),
                Some(""),
                "unexplained closes each group"
            );
            assert!(axes.iter().any(|axis| axis == "rate"));
        }
        for (row, (leg, value)) in total.legs.iter().enumerate() {
            let parts: Vec<f64> = (0..groups)
                .map(|group| numbers(legs, "value")[group * listed + row])
                .collect();
            assert!(sums(&parts, *value), "{leg}: {parts:?} vs {value}");
        }
        let all: Vec<f64> = numbers(legs, "value").to_vec();
        assert!(
            sums(&all, total.actual()) || (all.iter().sum::<f64>() - total.actual()).abs() < 1e-6
        );
        // Only the swaps pay cash; only the bonds move on their quotes.
        let first = &numbers(legs, "value")[..listed];
        assert_eq!(first[0].to_bits(), total.cash.to_bits());
        assert_eq!(
            text(legs, by[0].code())[0],
            if by.len() == 1 { "SWAPS" } else { "RATES" }
        );
    }
}

#[test]
fn the_portfolio_keeps_the_market_it_explained_on() {
    let desk = Desk::new();
    let mut portfolio = portfolio(&desk);
    portfolio
        .explain_pnl(d1(), d2(), &helixrs::default_order(), &[Dimension::Desk])
        .unwrap();
    assert_eq!(
        portfolio.market_context().unwrap().dates(),
        vec![d1(), d2()]
    );
    let calls = desk.calls();
    portfolio
        .report(&[presets::NPV, presets::DV01], d2(), &[Dimension::Desk])
        .unwrap();
    portfolio.fetch_market_data(d2()).unwrap();
    assert_eq!(desk.calls(), calls, "the ending date is already held");
}

/// Prints the later date's fetch returned unchanged are checked, not asked
/// again: once every report at the ending date fetched the same fixings.
#[test]
fn reports_after_an_explain_fetch_nothing_where_the_prints_are_unchanged() {
    let desk = Desk::steady();
    let mut portfolio = portfolio(&desk);
    let explained = portfolio
        .explain_pnl(d1(), d2(), &helixrs::default_order(), &[Dimension::Desk])
        .unwrap();
    let calls = desk.calls();
    assert_eq!(calls, 2, "one fetch per date");
    let grouped = portfolio
        .report(&[presets::NPV, presets::DV01], d2(), &[Dimension::Desk])
        .unwrap();
    let whole = portfolio.report(&[presets::NPV], d2(), &[]).unwrap();
    portfolio.fetch_market_data(d2()).unwrap();
    portfolio.fetch_market_data(d1()).unwrap();
    assert_eq!(desk.calls(), calls, "neither date asks the source again");
    assert!(!grouped.is_empty());
    assert_eq!(
        numbers(&whole, "value")[0].to_bits(),
        explained.total().after.to_bits(),
        "the report reads the market the explain ended on"
    );
}

#[test]
fn a_refused_fetch_leaves_the_portfolios_market_as_it_was() {
    let desk = Desk::new();
    let mut portfolio = portfolio(&desk);
    let value = portfolio.consolidated().npv(d1()).unwrap();
    desk.go_down();
    for end in [d1(), d2()] {
        let refused = portfolio
            .explain_pnl(d1(), end, &helixrs::default_order(), &[Dimension::Desk])
            .unwrap_err();
        assert!(matches!(refused, BookPnlError::Snapshot(_)), "{refused}");
        let market = portfolio.market_context().unwrap();
        assert_eq!(market.dates(), vec![d1()]);
        assert_eq!(market.as_of(), Some(d1()));
        assert_eq!(
            portfolio.consolidated().npv(d1()).unwrap().to_bits(),
            value.to_bits()
        );
    }
    assert!(portfolio.fetch_market_data(d2()).is_err());
    assert_eq!(portfolio.market_context().unwrap().dates(), vec![d1()]);
}

#[test]
fn a_lens_view_of_the_consolidated_book_cannot_explain_what_the_portfolio_does() {
    // The view fetches only its own demand at the ending date, and the roll
    // then asks it for a curve the starting market held for the bonds.
    let desk = Desk::new();
    let portfolio = portfolio(&desk);
    let mut view = portfolio
        .consolidated()
        .through(&helixrs::Lens::Currency(usd()));
    assert_eq!(view.len(), 3);
    let refused = view
        .explain_pnl(d1(), d2(), &helixrs::default_order())
        .unwrap_err();
    assert!(refused.to_string().contains("discount(GBP)"), "{refused}");
}
