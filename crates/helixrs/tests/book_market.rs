//! A market holding many dates, and a book carrying it: reference data stated
//! once, one fixing history, a snapshot per date — fetched by the book, once
//! per date, through the market's data source, and never by a valuation verb.
//!
//! # Oracle
//!
//! Where a figure is pinned to its bits, it is one of Helixio's own values,
//! pinned to detect regressions.

use crate::common::d;
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use helixrs::{
    AnyInstrument, Book, BookPnlError, CollateralSpec, CurrencyPair, Curve, CurveRecipe,
    CurveRecipes, DataSource, Demand, FixingStore, FxSpot, Locator, MarketContext, MarketData,
    MarketDataSource, Period, PiecewiseDiscount, PricingError, Sensitivity, SnapshotError,
    SourceError, StripQuotes, Trade, set_data_source, template,
};
use jiff::civil::Date;

fn d1() -> Date {
    d(2026, 10, 1)
}

fn d2() -> Date {
    d(2026, 10, 2)
}

fn key(code: &str) -> CollateralSpec {
    code.parse().unwrap()
}

const TENORS: [&str; 6] = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"];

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

/// A desk serving USD and EUR OIS strips and the EURUSD spot. Its level moves
/// up one basis point on every call, so a second fetch of one date sees a
/// moved market. It counts its calls and keeps every demand it was asked.
struct Desk {
    calls: AtomicUsize,
    asked: Mutex<Vec<Demand>>,
}

impl Desk {
    fn new() -> Arc<Self> {
        Arc::new(Desk {
            calls: AtomicUsize::new(0),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        self.asked.lock().unwrap().push(demand.clone());
        let bump = 1e-4 * f64::from(u32::try_from(n).unwrap());
        let held = [
            strip("USD-SOFR-OIS", 0.040 + bump, as_of),
            strip("EUR-ESTR-OIS", 0.022 + bump, as_of),
        ];
        Ok(MarketData {
            strips: held
                .into_iter()
                .filter(|s| demand.strips.iter().any(|k| k.template == s.template))
                .collect(),
            fixings: demand
                .fixings
                .iter()
                .map(|(s, day)| (s.clone(), *day, 0.0431 + bump))
                .collect(),
            fx: demand
                .fx
                .iter()
                .map(|pair| FxSpot {
                    pair: *pair,
                    rate: 1.10,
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
        ("EUR", "EUR-ESTR-OIS", "ESTR"),
    ] {
        recipes
            .insert(
                key(ccy),
                CurveRecipe::new(ccy)
                    .with_par_swaps(ois)
                    .unwrap()
                    .with_telescoping(index),
            )
            .unwrap();
    }
    recipes
}

fn swap(code: &str, trade_date: Date, rate: f64) -> AnyInstrument {
    template(code)
        .unwrap()
        .swap(trade_date)
        .unwrap()
        .with_fixed_rate(rate)
        .build()
        .unwrap()
}

fn usd_book() -> Book {
    Book::new().with(Trade::new("USD-1", swap("USD-SOFR-OIS", d1(), 0.04), 1.0))
}

/// An undated market carrying the recipes, fetching from `desk`.
fn desk_market(desk: &Arc<Desk>) -> MarketContext {
    MarketContext::undated()
        .with_recipes(recipes())
        .with_data_source(Some(DataSource::new(desk.clone())))
}

fn flat(reference: Date, df: f64) -> Arc<Curve> {
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(reference, &[(d(2031, 1, 1), df)]).unwrap(),
    ))
}

/// The process default source is one slot; tests that set it take turns.
static DEFAULT: Mutex<()> = Mutex::new(());

// --- The market's dates ------------------------------------------------------------

#[test]
fn a_later_print_is_invisible_to_an_earlier_date() {
    let both =
        FixingStore::from_observations(&[("SOFR", d1(), 0.043), ("SOFR", d2(), 0.044)]).unwrap();
    let first = FixingStore::from_observations(&[("SOFR", d1(), 0.043)]).unwrap();
    let curve = flat(d1(), 0.8);
    let with_both = MarketContext::new(d1())
        .with_discount(key("USD"), Arc::clone(&curve))
        .with_fixings(both.clone());
    let with_first = MarketContext::new(d1())
        .with_discount(key("USD"), curve)
        .with_fixings(first);
    assert_eq!(
        with_both.lift::<f64>().parameters().len(),
        with_first.lift::<f64>().parameters().len()
    );
    assert_eq!(
        with_both.fixing_history().versions().len(),
        2,
        "the history keeps every print"
    );
    assert_eq!(
        with_both.fixings().len(),
        1,
        "the view at d1 holds only d1's print"
    );
    assert_eq!(
        with_both.clone().on(d2()).lift::<f64>().parameters().len(),
        2,
        "at d2 both prints are seen, and no curve is held there"
    );
}

#[test]
fn moving_the_date_sets_a_snapshot_aside_and_brings_it_back() {
    let m = MarketContext::new(d1()).with_discount(key("USD"), flat(d1(), 0.8));
    let moved = m.clone().on(d2());
    assert!(moved.curves().is_empty(), "d2 holds an empty snapshot");
    assert_eq!(moved.dates(), vec![d1(), d2()]);
    let back = moved.on(d1());
    assert_eq!(back, m);
    assert_eq!(back.dates(), vec![d1()], "an empty snapshot is not kept");
    assert_eq!(m.clone().without(d1()).curves().len(), 0);
}

#[test]
fn a_mismatch_at_one_date_does_not_refuse_another() {
    let m = MarketContext::new(d1()).with_discount(key("USD"), flat(d2(), 0.8));
    assert!(m.view(&m.lift::<f64>()).is_err());
    let at_d2 = m.clone().on(d2());
    assert!(at_d2.view(&at_d2.lift::<f64>()).is_ok());
    let back = at_d2.on(d1());
    assert!(back.view(&back.lift::<f64>()).is_err());
}

#[test]
fn an_undated_market_takes_no_dated_curve_and_does_not_value() {
    let undated = MarketContext::undated();
    let pinned = undated.clone().with_discount(
        CollateralSpec::under_csa("USD".parse().unwrap(), "EUR".parse().unwrap()),
        flat(d1(), 0.8),
    );
    let err = pinned.view(&pinned.lift::<f64>()).unwrap_err();
    assert!(err.to_string().contains("date"), "{err}");
    assert!(matches!(
        undated.view(&undated.lift::<f64>()),
        Err(PricingError::Undated)
    ));
    assert_eq!(undated.as_of(), None);
    assert!(undated.dates().is_empty());
}

#[test]
fn reference_data_is_stated_once_for_every_date() {
    let m = MarketContext::undated()
        .with_recipes(recipes())
        .on(d1())
        .on(d2());
    assert!(m.try_recipe(&key("USD")).is_some());
    assert!(m.clone().on(d1()).try_recipe(&key("USD")).is_some());
}

// --- The data source ---------------------------------------------------------------

#[test]
fn the_default_source_is_copied_when_a_market_is_built() {
    let _turn = DEFAULT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let a = Desk::new();
    let b = Desk::new();
    set_data_source(Some(DataSource::new(a.clone())));
    let market = MarketContext::undated().with_recipes(recipes());
    set_data_source(Some(DataSource::new(b.clone())));
    let mut book = usd_book().attach_market(market);
    book.fetch_market_data(d1()).unwrap();
    assert_eq!((a.calls(), b.calls()), (1, 0));
    set_data_source(None);
    assert!(helixrs::market::source::data_source().is_none());
}

#[test]
fn offline_overrides_the_default() {
    let _turn = DEFAULT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let desk = Desk::new();
    set_data_source(Some(DataSource::new(desk.clone())));
    let market = MarketContext::undated()
        .with_recipes(recipes())
        .with_data_source(None);
    set_data_source(None);
    let mut book = usd_book().attach_market(market);
    let err = book.fetch_market_data(d1()).unwrap_err();
    assert!(matches!(err, SnapshotError::Gaps(_)), "{err}");
    assert!(err.to_string().contains("USD-SOFR-OIS"), "{err}");
    assert_eq!(desk.calls(), 0);
    assert!(
        book.last_fetch()
            .rows
            .iter()
            .any(|(family, _, status, _)| *family == "strip" && *status == "missing")
    );
}

// --- The book's fetch --------------------------------------------------------------

#[test]
fn a_date_is_fetched_once_and_kept_beside_the_others() {
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let at_d1 = book.npv(d1()).unwrap();
    book.fetch_market_data(d1()).unwrap();
    assert_eq!(desk.calls(), 1, "a held date asks nothing");
    book.fetch_market_data(d2()).unwrap();
    assert_eq!(desk.calls(), 2);
    assert_eq!(book.market_context().unwrap().dates(), vec![d1(), d2()]);
    assert_eq!(book.npv(d1()).unwrap().to_bits(), at_d1.to_bits());
    assert!(book.npv(d2()).is_ok());
    assert!(
        book.last_fetch()
            .rows
            .iter()
            .all(|(_, _, status, _)| *status == "answered")
    );
}

#[test]
fn a_trade_added_later_fetches_only_its_own_gap() {
    let desk = Desk::new();
    let mut book = usd_book()
        .reporting_in("USD".parse().unwrap())
        .attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let mut book = book.with(Trade::new("EUR-1", swap("EUR-ESTR-OIS", d1(), 0.022), 1.0));
    book.fetch_market_data(d1()).unwrap();
    assert_eq!(desk.calls(), 2);
    let last = desk.asked.lock().unwrap().last().cloned().unwrap();
    let templates: Vec<&str> = last.strips.iter().map(|s| s.template.as_str()).collect();
    assert_eq!(templates, vec!["EUR-ESTR-OIS"]);
    assert_eq!(
        last.fx,
        vec![CurrencyPair::new(
            "EUR".parse().unwrap(),
            "USD".parse().unwrap()
        )]
    );
    assert!(book.npv(d1()).is_ok());
}

#[test]
fn a_rust_verb_never_fetches() {
    let desk = Desk::new();
    let book = usd_book().attach_market(desk_market(&desk).on(d1()));
    assert!(book.npv(d1()).is_err(), "the snapshot is empty");
    let err = book.npv(d2()).unwrap_err();
    assert!(matches!(err, PricingError::NoSnapshot { .. }));
    assert!(err.to_string().contains("fetch_market_data"), "{err}");
    assert!(usd_book().npv(d1()).is_err(), "no market at all");
    assert_eq!(desk.calls(), 0);
}

#[test]
fn the_risk_pass_carries_the_value() {
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let (npv, risk) = book.risk(d1()).unwrap();
    assert_eq!(npv.to_bits(), book.npv(d1()).unwrap().to_bits());
    assert!(!risk.is_empty());
}

#[test]
fn a_scenario_shocks_the_fetched_market() {
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let up = book
        .under(&helixrs::Scenario::parallel("+1bp", 1e-4), d1())
        .unwrap();
    assert_ne!(up.npv(d1()).unwrap(), book.npv(d1()).unwrap());
    assert_eq!(desk.calls(), 1);
}

#[test]
fn a_sensitivity_kind_is_spelled_and_refused_by_name() {
    assert_eq!(
        Sensitivity::from_str("recovery-quote-held").unwrap(),
        Sensitivity::RecoveryQuoteHeld
    );
    let err = Sensitivity::from_str("vega").unwrap_err().to_string();
    assert!(
        err.contains("correlation") && err.contains("recovery"),
        "{err}"
    );
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let market = book.market_context().unwrap().clone();
    assert_eq!(
        book.credit_bumps(Sensitivity::Recovery, 0.01, d1())
            .unwrap(),
        helixrs::recovery_sensitivities(&book, &market, 0.01).unwrap()
    );
}

/// Every dated verb takes the date or `None`: with none given it reads the
/// date of the market the book carries, and refuses where that has none.
#[test]
fn a_dated_verb_reads_the_markets_date_where_none_is_given() {
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let dated = book.market_context().unwrap().clone().on(d1());
    let book = book.attach_market(dated);
    let scenario = helixrs::Scenario::parallel("+1bp", 1e-4);
    assert_eq!(
        book.under(&scenario, None).unwrap().npv(None).unwrap(),
        book.under(&scenario, d1()).unwrap().npv(d1()).unwrap()
    );
    assert_eq!(
        book.credit_bumps(Sensitivity::Recovery, 0.01, None)
            .unwrap(),
        book.credit_bumps(Sensitivity::Recovery, 0.01, d1())
            .unwrap()
    );
    let named = |presets: Vec<&'static helixrs::Preset>| -> Vec<&'static str> {
        presets.iter().map(|p| p.name()).collect()
    };
    assert_eq!(
        named(book.available_measures(None).unwrap()),
        named(book.available_measures(d1()).unwrap())
    );
    let undated = usd_book().attach_market(helixrs::MarketContext::undated());
    assert!(matches!(
        undated.under(&scenario, None),
        Err(helixrs::ScenarioError::Pricing(
            helixrs::PricingError::Undated
        ))
    ));
}

// --- P&L on the book --------------------------------------------------------------

#[test]
fn a_same_day_refetch_is_explained() {
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let before = book.npv(d1()).unwrap();
    let report = book
        .explain_pnl(d1(), d1(), &helixrs::default_order())
        .unwrap();
    let after = book.npv(d1()).unwrap();
    assert_eq!(desk.calls(), 2);
    assert!(
        (after - before).abs() > 0.0,
        "the desk moved one basis point"
    );
    assert_eq!(report.after.to_bits(), after.to_bits());
    assert!((report.explained() - (after - before)).abs() < 1e-6);
}

/// A print the day's earlier fetch learnt is asked for again by the same-day
/// re-fetch, so a fixing restated during the day reaches the reset leg. A
/// demand re-asking only what an earlier date had learnt would never see a
/// print corrected at 14:30, and would attribute the move to the curves.
#[test]
fn a_same_day_refetch_sees_a_restated_fixing() {
    let desk = Desk::new();
    // Traded a month before the valuation, so September's prints are read.
    let seasoned = Book::new().with(Trade::new(
        "USD-0",
        swap("USD-SOFR-OIS", d(2026, 9, 1), 0.04),
        1.0,
    ));
    let mut book = seasoned.attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let first = desk.asked.lock().unwrap()[0].clone();
    assert!(!first.fixings.is_empty(), "the seasoned swap reads prints");
    let (series, day) = first.fixings[0].clone();
    let learnt = book.market_context().unwrap().fixing(&series, day).unwrap();

    let before = book.npv(d1()).unwrap();
    let report = book
        .explain_pnl(d1(), d1(), &helixrs::default_order())
        .unwrap();
    let after = book.npv(d1()).unwrap();

    let again = desk.asked.lock().unwrap()[1].clone();
    assert_eq!(
        again.fixings, first.fixings,
        "the re-fetch asks for every print the day's fetch learnt"
    );
    let restated = book.market_context().unwrap().fixing(&series, day).unwrap();
    assert_eq!(
        restated,
        learnt + 1e-4,
        "the restated print is the one held"
    );
    assert!((report.explained() - (after - before)).abs() < 1e-6);
}

/// The desk serves curves and nothing else: a same-day explain on a market
/// that also holds hand-pinned vols carries them across the refetch, so the
/// explain runs and the book still holds them after it.
#[test]
fn a_same_day_refetch_keeps_what_the_source_does_not_serve() {
    use helixrs::{RateVolSurface, VolConvention};
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let usd = "USD".parse().unwrap();
    let vols = RateVolSurface::new(
        vec![0.25, 1.0, 5.0],
        vec![1.0, 30.0],
        &[vec![0.01; 2], vec![0.01; 2], vec![0.01; 2]],
        VolConvention::Normal,
    )
    .unwrap();
    let pinned = book
        .market_context()
        .unwrap()
        .clone()
        .with_swaption_vols(usd, vols.clone());
    let mut book = book.attach_market(pinned);
    let before = book.npv(d1()).unwrap();
    let report = book
        .explain_pnl(d1(), d1(), &helixrs::default_order())
        .expect("the explain runs over the carried vols");
    let after = book.npv(d1()).unwrap();
    assert!((report.explained() - (after - before)).abs() < 1e-6);
    let market = book.market_context().unwrap();
    assert_eq!(market.swaption_vols(usd).unwrap(), &vols);
}

/// Across days the explain opens with the cash paid in the window and the
/// carry — the starting quotes rebuilt at the ending date, each print learnt
/// in between at its forecast — and the legs close to the move plus the cash.
#[test]
fn a_pnl_across_days_takes_the_cash_and_the_carry() {
    use helixrs::ExplainLeg;
    let desk = Desk::new();
    // Traded a year before, so its first annual coupon pays inside the window.
    let seasoned = Book::new().with(Trade::new(
        "USD-0",
        swap("USD-SOFR-OIS", d(2025, 10, 3), 0.03),
        1.0,
    ));
    let mut book = seasoned.attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let before = book.npv(d1()).unwrap();
    let end = d(2026, 10, 16);
    let report = book
        .explain_pnl(d1(), end, &helixrs::default_order())
        .unwrap();
    let after = book.npv(end).unwrap();
    assert_eq!(desk.calls(), 2, "the end is one fetch");
    assert_eq!(book.market_context().unwrap().dates(), vec![d1(), end]);
    assert_eq!(report.legs[0].0, ExplainLeg::Cash);
    assert_eq!(report.legs[1].0, ExplainLeg::Carry);
    assert!(report.cash != 0.0, "the coupon pays inside the window");
    assert_eq!(report.legs[0].1, report.cash);
    assert!(
        report
            .legs
            .iter()
            .any(|(leg, _)| *leg == ExplainLeg::Resets),
        "the prints learnt since the start are published from their forecasts"
    );
    assert_eq!(report.before.to_bits(), before.to_bits());
    assert_eq!(report.after.to_bits(), after.to_bits());
    assert!((report.actual() - (after - before + report.cash)).abs() < 1e-9);
    assert!((report.explained() - report.actual()).abs() < 1e-6);
    let records = report.records();
    let Some(helixrs::Column::Text(labels)) = records.column("axis") else {
        panic!("the legs are labelled")
    };
    assert_eq!(&labels[..2], ["cash", "carry"]);
}

#[test]
fn a_pnl_backward_or_from_an_unfetched_snapshot_is_refused() {
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d2()).unwrap();
    let err = book
        .explain_pnl(d2(), d1(), &helixrs::default_order())
        .unwrap_err();
    assert!(matches!(err, BookPnlError::Backward { .. }), "{err}");

    let held = MarketContext::new(d1())
        .with_discount(key("USD"), flat(d1(), 0.8))
        .with_data_source(Some(DataSource::new(desk.clone())));
    let mut book = usd_book().attach_market(held);
    let err = book
        .explain_pnl(d1(), d2(), &helixrs::default_order())
        .unwrap_err();
    assert!(matches!(err, BookPnlError::NothingToRoll { .. }), "{err}");
    assert_eq!(
        book.market_context().unwrap().dates(),
        vec![d1()],
        "a refused explain leaves the book's market as it was"
    );
}

#[test]
fn a_prediction_across_days_is_refused() {
    let desk = Desk::new();
    let mut book = usd_book().attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let err = book.predicted_pnl(d1(), d2()).unwrap_err();
    assert!(matches!(err, BookPnlError::AcrossDays { .. }));
    assert!(err.to_string().contains("explain_pnl"), "{err}");
    assert_eq!(desk.calls(), 1);
}

/// The across-days explain's legs, pinned to the bit before the rolled market
/// and the cash leg are shared with the forward-looking carry and roll: the
/// refactor must leave every leg where it was.
#[test]
fn a_pnl_across_days_is_pinned_to_its_legs() {
    let desk = Desk::new();
    let seasoned = Book::new().with(Trade::new(
        "USD-0",
        swap("USD-SOFR-OIS", d(2025, 10, 3), 0.03),
        1.0,
    ));
    let mut book = seasoned.attach_market(desk_market(&desk));
    book.fetch_market_data(d1()).unwrap();
    let report = book
        .explain_pnl(d1(), d(2026, 10, 16), &helixrs::default_order())
        .unwrap();
    let legs: Vec<String> = report.legs.iter().map(|(l, _)| format!("{l:?}")).collect();
    let pinned: Vec<&str> = PINNED_LEGS.iter().map(|(l, _)| *l).collect();
    assert_eq!(legs, pinned);
    for ((leg, value), (_, bits)) in report.legs.iter().zip(PINNED_LEGS) {
        crate::common::assert_pinned(*value, f64::from_bits(*bits), &format!("{leg:?}"));
    }
    let (before, after, cash) = PINNED_TOTALS;
    crate::common::assert_pinned(report.before, f64::from_bits(before), "before");
    crate::common::assert_pinned(report.after, f64::from_bits(after), "after");
    crate::common::assert_pinned(report.cash, f64::from_bits(cash), "cash");
}

const PINNED_LEGS: &[(&str, u64)] = &[
    ("Cash", 13907483459679396248),
    ("Carry", 4684086741884986192),
    ("Resets", 13875347933140819968),
    ("Axis(Rate)", 13887834385901524992),
    ("Axis(Credit)", 0),
    ("Axis(Fx)", 0),
    ("Axis(Inflation)", 0),
    ("Axis(SecuritySpread)", 0),
    ("Axis(Repo)", 0),
    ("Axis(FxVol)", 0),
    ("Axis(RateVol)", 0),
    ("Axis(Correlation)", 0),
    ("Axis(Recovery)", 0),
    ("Axis(CreditVol)", 0),
    ("Axis(InflationVol)", 0),
    ("Axis(FuturePrice)", 0),
    ("Axis(Equity)", 0),
    ("Axis(EquityVol)", 0),
    ("Unexplained", 0),
];
const PINNED_TOTALS: (u64, u64, u64) = (
    13_920_495_395_407_131_912,
    13_919_352_743_765_715_756,
    13_907_483_459_679_396_248,
);
