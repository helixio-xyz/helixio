//! A market asking its source again for what it fetched: the refresh ports,
//! what a refresh asks, what it leaves alone, and how it fails.
//!
//! The quotes, prints and reference data here are made up.

use crate::common::{d, usd};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use jiff::civil::Date;

use helixrs::statics::securities::{BondMeasure, CouponType, PriceBasis};
use helixrs::{
    BondQuoteMark, BondStatic, Book, CollateralSpec, CurrencyPair, Curve, CurveRecipe,
    CurveRecipes, DataSource, DayCountFraction, Demand, FixedRateBond, Frequency, FxRates, FxSpot,
    Gap, Locator, MarketContext, MarketData, MarketDataSource, Period, Portfolio, SecurityAnswer,
    SecurityAsk, SecuritySource, SnapshotError, SourceError, StripQuotes, Trade, template,
    z_spread,
};

const UST: &str = "US0000000004";
const PRINT: (&str, i32, u32, u32) = ("USD-SOFR", 2026, 10, 1);

fn as_of() -> Date {
    d(2026, 10, 2)
}

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().unwrap()
}

fn key(code: &str) -> CollateralSpec {
    code.parse().unwrap()
}

fn eurusd() -> CurrencyPair {
    CurrencyPair::new(ccy("EUR"), ccy("USD"))
}

fn recipes() -> CurveRecipes {
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert(
            key("USD"),
            CurveRecipe::new("USD")
                .with_par_swaps("USD-SOFR-OIS")
                .unwrap()
                .with_telescoping("SOFR"),
        )
        .unwrap();
    recipes
}

fn strip(level: f64, on: Date) -> StripQuotes {
    StripQuotes {
        template: "USD-SOFR-OIS".to_owned(),
        observed: on,
        entries: ["1Y", "2Y", "5Y", "10Y"]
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

/// A desk whose levels the test moves, counting each port and keeping the
/// demands a refresh carried.
struct Desk {
    rate: Mutex<f64>,
    spot: Mutex<f64>,
    print: Mutex<f64>,
    price: Mutex<f64>,
    fetches: AtomicUsize,
    refreshes: AtomicUsize,
    refreshed: Mutex<Vec<Demand>>,
    down: AtomicBool,
    without_strips: AtomicBool,
}

impl Desk {
    fn new() -> Arc<Self> {
        Arc::new(Desk {
            rate: Mutex::new(0.040),
            spot: Mutex::new(1.10),
            print: Mutex::new(0.0431),
            price: Mutex::new(98.5),
            fetches: AtomicUsize::new(0),
            refreshes: AtomicUsize::new(0),
            refreshed: Mutex::new(Vec::new()),
            down: AtomicBool::new(false),
            without_strips: AtomicBool::new(false),
        })
    }

    fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }

    fn refreshes(&self) -> usize {
        self.refreshes.load(Ordering::SeqCst)
    }

    fn answer(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(SourceError::Source {
                source: "desk".into(),
                message: "down".into(),
            });
        }
        let strips = if demand.strips.is_empty() || self.without_strips.load(Ordering::SeqCst) {
            Vec::new()
        } else {
            vec![strip(*self.rate.lock().unwrap(), as_of)]
        };
        Ok(MarketData {
            strips,
            fixings: demand
                .fixings
                .iter()
                .map(|(s, day)| (s.clone(), *day, *self.print.lock().unwrap()))
                .collect(),
            fx: demand
                .fx
                .iter()
                .map(|pair| FxSpot {
                    pair: *pair,
                    rate: *self.spot.lock().unwrap(),
                    observed: as_of,
                })
                .collect(),
            bond_quotes: demand
                .bond_quotes
                .iter()
                .map(|id| BondQuoteMark {
                    id: id.clone(),
                    value: *self.price.lock().unwrap(),
                    measure: BondMeasure::CleanPrice,
                    observed: as_of,
                })
                .collect(),
            ..MarketData::default()
        })
    }
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        self.answer(demand, as_of)
    }

    fn refresh(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        self.refreshed.lock().unwrap().push(demand.clone());
        self.answer(demand, as_of)
    }
}

/// A source with `fetch` alone, counting it.
struct FetchOnly(Arc<Desk>);

impl MarketDataSource for FetchOnly {
    fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        self.0.fetch(demand, as_of)
    }
}

fn market_on(desk: &Arc<Desk>) -> MarketContext {
    MarketContext::new(as_of())
        .with_recipes(recipes())
        .with_data_source(Some(DataSource::new(desk.clone())))
}

fn usd_and_spot(desk: &Arc<Desk>) -> MarketContext {
    market_on(desk)
        .fetch_keys(&[("discount", "USD"), ("fx", "EUR/USD")])
        .expect("a fetch")
}

fn df(market: &MarketContext) -> f64 {
    market
        .discount_factor(usd(), usd(), d(2031, 10, 2))
        .expect("the USD curve")
}

fn print_key() -> String {
    let (series, y, m, day) = PRINT;
    format!("{series}@{}", d(y, m, day))
}

// --- The ports ---------------------------------------------------------------------

#[test]
fn a_source_with_fetch_alone_is_refreshed_through_fetch() {
    let desk = Desk::new();
    let market = MarketContext::new(as_of())
        .with_recipes(recipes())
        .with_data_source(Some(DataSource::new(Arc::new(FetchOnly(desk.clone())))))
        .fetch_keys(&[("discount", "USD")])
        .expect("a fetch");
    assert_eq!(desk.fetches(), 1);
    *desk.rate.lock().unwrap() = 0.045;
    let refreshed = market.refresh().expect("a refresh");
    assert_eq!(desk.fetches(), 2, "the default refresh asks through fetch");
    assert_eq!(desk.refreshes(), 0);
    assert!(df(&refreshed) < df(&market));
}

#[test]
fn a_security_source_with_securities_alone_is_refreshed_through_it() {
    struct Statics(AtomicUsize);
    impl SecuritySource for Statics {
        fn securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(ask
                .ids
                .iter()
                .map(|id| (id.clone(), stat(id)))
                .collect::<Vec<_>>()
                .into())
        }
    }
    let source = Statics(AtomicUsize::new(0));
    let ask = SecurityAsk {
        ids: vec![UST.to_owned()],
        quotes_as_of: None,
        names_as_of: None,
    };
    let answer = source.refresh_securities(&ask).expect("an answer");
    assert_eq!(answer.securities.len(), 1);
    assert_eq!(source.0.load(Ordering::SeqCst), 1);
}

#[test]
fn a_plain_fetch_never_uses_the_refresh_port() {
    let desk = Desk::new();
    let market = usd_and_spot(&desk);
    let _ = market
        .fetch_keys(&[("fixing", print_key().as_str())])
        .expect("a top-up");
    assert_eq!(desk.fetches(), 2);
    assert_eq!(desk.refreshes(), 0);
}

// --- What a refresh asks -------------------------------------------------------------

#[test]
fn a_moved_quote_is_picked_up_and_the_receiver_is_unchanged() {
    let desk = Desk::new();
    let market = usd_and_spot(&desk);
    let (before_df, before_spot) = (df(&market), market.fx_rate(eurusd()));
    *desk.rate.lock().unwrap() = 0.045;
    *desk.spot.lock().unwrap() = 1.20;

    let refreshed = market.refresh().expect("a refresh");
    assert_eq!((desk.fetches(), desk.refreshes()), (1, 1));
    assert!(df(&refreshed) < before_df);
    assert_eq!(refreshed.fx_rate(eurusd()), Some(1.20));
    assert_eq!(df(&market), before_df, "the receiver is unchanged");
    assert_eq!(market.fx_rate(eurusd()), before_spot);
}

#[test]
fn two_fetches_are_refreshed_in_one_call() {
    let desk = Desk::new();
    let market = market_on(&desk)
        .fetch_keys(&[("discount", "USD")])
        .expect("a fetch")
        .fetch_keys(&[("fx", "EUR/USD")])
        .expect("a top-up");
    assert_eq!(desk.fetches(), 2);
    market.refresh().expect("a refresh");
    assert_eq!(desk.refreshes(), 1);
    let asked = desk.refreshed.lock().unwrap();
    assert_eq!(asked[0].keys, vec![key("USD")]);
    assert_eq!(asked[0].fx, vec![eurusd()]);
    assert!(!asked[0].strips.is_empty());
}

#[test]
fn a_market_that_fetched_nothing_calls_no_source() {
    let desk = Desk::new();
    let pinned = market_on(&desk).with_fx_rates(FxRates::from_quotes(&[(eurusd(), 1.15)]).unwrap());
    let refreshed = pinned.refresh().expect("nothing to ask");
    assert_eq!((desk.fetches(), desk.refreshes()), (0, 0));
    assert_eq!(refreshed, pinned);
}

#[test]
fn the_snapshot_at_another_date_is_left_alone() {
    let desk = Desk::new();
    let later = d(2026, 10, 5);
    let market = usd_and_spot(&desk)
        .on(later)
        .fetch_keys(&[("fx", "EUR/USD")])
        .expect("a fetch at the later date");
    *desk.spot.lock().unwrap() = 1.20;
    *desk.rate.lock().unwrap() = 0.045;

    let refreshed = market.refresh().expect("a refresh");
    assert_eq!(desk.refreshes(), 1);
    let asked = desk.refreshed.lock().unwrap();
    assert_eq!(asked[0].as_of, later);
    assert!(
        asked[0].strips.is_empty(),
        "the other date's curve is not asked"
    );
    assert_eq!(refreshed.fx_rate(eurusd()), Some(1.20));
    let earlier = refreshed.clone().on(as_of());
    assert_eq!(earlier.fx_rate(eurusd()), Some(1.10));
    assert_eq!(df(&earlier), df(&market.clone().on(as_of())));
}

#[test]
fn a_refresh_can_be_refreshed_again() {
    let desk = Desk::new();
    let market = usd_and_spot(&desk);
    *desk.spot.lock().unwrap() = 1.20;
    let once = market.refresh().expect("a refresh");
    *desk.spot.lock().unwrap() = 1.30;
    let twice = once.refresh().expect("a second refresh");
    assert_eq!(desk.refreshes(), 2);
    assert_eq!(twice.fx_rate(eurusd()), Some(1.30));
    let asked = desk.refreshed.lock().unwrap();
    assert_eq!(asked[0], asked[1], "the same demand each time");
}

// --- Pins --------------------------------------------------------------------------

#[test]
fn a_spot_pinned_after_the_fetch_is_neither_asked_nor_replaced() {
    let desk = Desk::new();
    let market =
        usd_and_spot(&desk).with_fx_rates(FxRates::from_quotes(&[(eurusd(), 1.15)]).unwrap());
    *desk.spot.lock().unwrap() = 1.20;
    *desk.rate.lock().unwrap() = 0.045;

    let refreshed = market.refresh().expect("a refresh");
    assert_eq!(refreshed.fx_rate(eurusd()), Some(1.15));
    let asked = desk.refreshed.lock().unwrap();
    assert!(asked[0].fx.is_empty(), "the pinned spot is not asked");
    assert_eq!(asked[0].keys, vec![key("USD")], "the curve still is");
    assert!(df(&refreshed) < df(&market));
}

#[test]
fn a_curve_pinned_after_the_fetch_is_neither_asked_nor_replaced() {
    let desk = Desk::new();
    let flat = Arc::new(Curve::flat(as_of(), 0.03, DayCountFraction::Act365Fixed).unwrap());
    let market = usd_and_spot(&desk).with_discount(key("USD"), flat);
    *desk.rate.lock().unwrap() = 0.045;
    *desk.spot.lock().unwrap() = 1.20;

    let refreshed = market.refresh().expect("a refresh");
    assert_eq!(df(&refreshed), df(&market), "the pinned curve is kept");
    assert_eq!(refreshed.fx_rate(eurusd()), Some(1.20));
    let asked = desk.refreshed.lock().unwrap();
    assert!(asked[0].keys.is_empty() && asked[0].strips.is_empty());
}

// --- Fixings ------------------------------------------------------------------------

#[test]
fn a_restated_fixing_replaces_the_version_this_date_learnt() {
    let desk = Desk::new();
    let (series, y, m, day) = PRINT;
    let market = market_on(&desk)
        .fetch_keys(&[("fixing", print_key().as_str())])
        .expect("a fetch");
    assert_eq!(market.try_fixing(series, d(y, m, day)), Some(0.0431));

    // Unchanged: no version is added.
    let same = market.refresh().expect("a refresh");
    assert_eq!(
        same.fixing_history().versions(),
        market.fixing_history().versions()
    );

    *desk.print.lock().unwrap() = 0.0433;
    let restated = market.refresh().expect("a refresh");
    assert_eq!(restated.try_fixing(series, d(y, m, day)), Some(0.0433));
    assert_eq!(
        restated.fixing_history().versions(),
        vec![(series, d(y, m, day), as_of(), false, 0.0433)]
    );
    assert_eq!(market.try_fixing(series, d(y, m, day)), Some(0.0431));
}

// --- Bond quotes ---------------------------------------------------------------------

fn stat(id: &str) -> BondStatic {
    BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: id.into(),
        currency: helixrs::Currency::USD,
        coupon_rate: 0.045,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2023, 11, 15),
        maturity: d(2033, 11, 15),
    })
}

/// What is left of `price` once the market's pinned spread is applied.
fn residual(market: &MarketContext, price: f64) -> f64 {
    let bond = FixedRateBond::from_security(&stat(UST)).expect("a valid static");
    z_spread(&bond, market, price, PriceBasis::Clean, Some(UST)).expect("solves")
}

#[test]
fn a_refreshed_bond_quote_is_solved_again() {
    let desk = Desk::new();
    let market = market_on(&desk)
        .with_securities([stat(UST)])
        .expect("no conflict")
        .fetch_keys(&[("discount", "USD"), ("bond_quote", UST)])
        .expect("a fetch");
    assert_eq!(
        market.try_bond_quote(UST),
        Some((98.5, BondMeasure::CleanPrice))
    );
    assert!(residual(&market, 98.5).abs() < 1e-7);

    *desk.price.lock().unwrap() = 97.0;
    let refreshed = market.refresh().expect("a refresh");
    assert_eq!(
        refreshed.try_bond_quote(UST),
        Some((97.0, BondMeasure::CleanPrice))
    );
    assert!(residual(&refreshed, 97.0).abs() < 1e-7);
    assert!(residual(&refreshed, 98.5).abs() > 1e-4);
}

#[test]
fn a_quote_the_market_data_port_leaves_out_is_asked_of_the_security_port() {
    /// Statics and quotes together, counting each port.
    struct Reference {
        price: Mutex<f64>,
        asks: AtomicUsize,
        refreshes: AtomicUsize,
    }
    impl Reference {
        fn answer(&self, ask: &SecurityAsk) -> SecurityAnswer {
            SecurityAnswer {
                securities: ask.ids.iter().map(|id| (id.clone(), stat(id))).collect(),
                bond_quotes: ask.quotes_as_of.map_or_else(Vec::new, |on| {
                    ask.ids
                        .iter()
                        .map(|id| BondQuoteMark {
                            id: id.clone(),
                            value: *self.price.lock().unwrap(),
                            measure: BondMeasure::CleanPrice,
                            observed: on,
                        })
                        .collect()
                }),
            }
        }
    }
    impl SecuritySource for Reference {
        fn securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError> {
            self.asks.fetch_add(1, Ordering::SeqCst);
            Ok(self.answer(ask))
        }
        fn refresh_securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError> {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            Ok(self.answer(ask))
        }
    }
    /// A market-data port that serves curves and no bond quote.
    struct CurvesOnly(Arc<Desk>);
    impl MarketDataSource for CurvesOnly {
        fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
            let mut data = self.0.fetch(demand, as_of)?;
            data.bond_quotes.clear();
            Ok(data)
        }
    }

    let desk = Desk::new();
    let reference = Arc::new(Reference {
        price: Mutex::new(98.5),
        asks: AtomicUsize::new(0),
        refreshes: AtomicUsize::new(0),
    });
    let source =
        DataSource::new(Arc::new(CurvesOnly(desk.clone()))).with_securities(reference.clone());
    let market = MarketContext::new(as_of())
        .with_recipes(recipes())
        .with_data_source(Some(source))
        .fetch_keys(&[("discount", "USD")])
        .expect("the curve")
        .with_securities_from(&[UST], reference.as_ref(), true)
        .expect("the security and its quote");
    assert_eq!(reference.asks.load(Ordering::SeqCst), 1);
    assert!(residual(&market, 98.5).abs() < 1e-7);

    *reference.price.lock().unwrap() = 97.0;
    let refreshed = market.refresh().expect("a refresh");
    assert_eq!(reference.refreshes.load(Ordering::SeqCst), 1);
    assert_eq!(reference.asks.load(Ordering::SeqCst), 1);
    assert!(residual(&refreshed, 97.0).abs() < 1e-7);
}

// --- Failures -----------------------------------------------------------------------

#[test]
fn a_failing_source_raises_and_changes_nothing() {
    let desk = Desk::new();
    let market = usd_and_spot(&desk);
    let before = df(&market);
    desk.down.store(true, Ordering::SeqCst);
    assert!(matches!(
        market.refresh(),
        Err(SnapshotError::Source(SourceError::Source { .. }))
    ));
    assert_eq!(df(&market), before);
}

#[test]
fn an_input_no_longer_answered_is_a_named_gap() {
    let desk = Desk::new();
    let market = usd_and_spot(&desk);
    desk.without_strips.store(true, Ordering::SeqCst);
    match market.refresh() {
        Err(SnapshotError::Gaps(gaps)) => {
            assert!(
                gaps.iter().any(
                    |gap| matches!(gap, Gap::Strip(strip) if strip.template == "USD-SOFR-OIS")
                ),
                "{gaps:?}"
            );
        }
        other => panic!("expected gaps, got {other:?}"),
    }
}

#[test]
fn a_strip_that_does_not_solve_raises_and_changes_nothing() {
    let desk = Desk::new();
    let market = usd_and_spot(&desk);
    let before = df(&market);
    *desk.rate.lock().unwrap() = f64::NAN;
    assert!(market.refresh().is_err());
    assert_eq!(df(&market), before);
}

#[test]
fn an_offline_market_names_every_fetched_input_as_a_gap() {
    let desk = Desk::new();
    let offline = usd_and_spot(&desk).with_data_source(None);
    match offline.refresh() {
        Err(SnapshotError::Gaps(gaps)) => {
            assert!(
                gaps.iter().any(|gap| matches!(gap, Gap::Strip(_))),
                "{gaps:?}"
            );
            assert!(gaps.iter().any(|gap| matches!(gap, Gap::Fx(_))), "{gaps:?}");
        }
        other => panic!("expected gaps, got {other:?}"),
    }
    assert_eq!(desk.refreshes(), 0);
}

#[test]
fn a_refresh_writes_a_fetch_report() {
    let desk = Desk::new();
    let market = market_on(&desk)
        .fetch_keys(&[
            ("discount", "USD"),
            ("fx", "EUR/USD"),
            ("fixing", print_key().as_str()),
        ])
        .expect("a fetch");
    let refreshed = market.refresh().expect("a refresh");
    let rows = &refreshed.last_fetch().rows;
    for family in ["strip", "fx", "fixing"] {
        assert!(
            rows.iter()
                .any(|row| row.0 == family && row.2 == "answered"),
            "{family}: {rows:?}"
        );
    }
    assert!(rows.iter().all(|row| row.2 == "answered"), "{rows:?}");
}

// --- A book and a portfolio ---------------------------------------------------------

fn usd_swap_book(desk: &Arc<Desk>) -> Book {
    let swap = template("USD-SOFR-OIS")
        .unwrap()
        .swap(as_of())
        .unwrap()
        .with_fixed_rate(0.03)
        .build()
        .unwrap();
    Book::of(vec![Trade::new("T0", swap, 1.0)]).attach_market(market_on(desk))
}

fn value(book: &Book) -> f64 {
    df(book.market_context().expect("a market"))
}

#[test]
fn a_book_refreshes_in_place() {
    let desk = Desk::new();
    let mut book = usd_swap_book(&desk);
    book.fetch_market_data(as_of()).expect("a fetch");
    let before = value(&book);
    book.refresh_market_data(as_of())
        .expect("an unchanged refresh");
    assert_eq!(value(&book), before);

    *desk.rate.lock().unwrap() = 0.045;
    book.refresh_market_data(as_of()).expect("a refresh");
    assert_eq!((desk.fetches(), desk.refreshes()), (1, 2));
    assert!(value(&book) < before);
    assert!(
        book.last_fetch()
            .rows
            .iter()
            .any(|row| row.0 == "strip" && row.2 == "answered")
    );
}

#[test]
fn a_refused_book_refresh_keeps_the_market_it_had() {
    let desk = Desk::new();
    let mut book = usd_swap_book(&desk);
    book.fetch_market_data(as_of()).expect("a fetch");
    let before = value(&book);
    desk.down.store(true, Ordering::SeqCst);
    assert!(book.refresh_market_data(as_of()).is_err());
    assert_eq!(value(&book), before);
}

#[test]
fn a_portfolio_refreshes_in_place() {
    let desk = Desk::new();
    let mut portfolio = Portfolio::of(vec![usd_swap_book(&desk)]).attach_market(market_on(&desk));
    portfolio.fetch_market_data(as_of()).expect("a fetch");
    let before = df(portfolio.market_context().expect("a market"));
    *desk.rate.lock().unwrap() = 0.045;
    portfolio.refresh_market_data(as_of()).expect("a refresh");
    assert_eq!(desk.refreshes(), 1);
    assert!(df(portfolio.market_context().expect("a market")) < before);

    desk.down.store(true, Ordering::SeqCst);
    let held = df(portfolio.market_context().expect("a market"));
    assert!(portfolio.refresh_market_data(as_of()).is_err());
    assert_eq!(df(portfolio.market_context().expect("a market")), held);
}
