//! What a long-lived market learns: a fixing history dated by when each value
//! was known, recipes a source returns held per date, and the book's fetch in
//! the halves an asynchronous caller drives.

use crate::common::d;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use helixrs::statics::recipes::{ProjectionSpec, Role};
use helixrs::{
    AnyInstrument, Book, CollateralSpec, CurveRecipe, CurveRecipes, DataSource, Demand,
    FixingHistory, FixingStore, FxSpot, Locator, MarketContext, MarketData, MarketDataSource,
    Period, RecipeAsk, RecipeSource, RecipeSpec, SnapshotError, SourceError, StripQuotes, Trade,
    template,
};
use jiff::civil::Date;

fn d1() -> Date {
    d(2026, 10, 2)
}

fn d2() -> Date {
    d(2026, 10, 5)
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

/// A desk serving USD and EUR OIS strips, every fixing at a level that rises
/// by `restate` on each call (a restatement), and the spots asked. It counts
/// its calls and keeps every demand it was asked.
struct Desk {
    restate: f64,
    calls: AtomicUsize,
    asked: Mutex<Vec<Demand>>,
}

impl Desk {
    fn new(restate: f64) -> Arc<Self> {
        Arc::new(Desk {
            restate,
            calls: AtomicUsize::new(0),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last(&self) -> Demand {
        self.asked.lock().unwrap().last().cloned().unwrap()
    }
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, as_of: Date) -> Result<MarketData, SourceError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        self.asked.lock().unwrap().push(demand.clone());
        let level = 0.0431 + self.restate * f64::from(u32::try_from(n).unwrap());
        let held = [
            strip("USD-SOFR-OIS", 0.040, as_of),
            strip("EUR-ESTR-OIS", 0.022, as_of),
        ];
        Ok(MarketData {
            strips: held
                .into_iter()
                .filter(|s| demand.strips.iter().any(|k| k.template == s.template))
                .collect(),
            fixings: demand
                .fixings
                .iter()
                .map(|(s, day)| (s.clone(), *day, level))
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

/// Serves a swaps-only USD recipe whose projection is telescoping before
/// 2026-10-05 and an own strip from then on — a version that takes effect
/// later — and counts its calls.
struct Recipes {
    calls: AtomicUsize,
}

impl Recipes {
    fn new() -> Arc<Self> {
        Arc::new(Recipes {
            calls: AtomicUsize::new(0),
        })
    }

    fn version(as_of: Date) -> RecipeSpec {
        let mut spec = RecipeSpec::new(key("USD"), "USD");
        spec.discount
            .push((Role::ParSwaps, "USD-SOFR-OIS".to_owned()));
        spec.projection.insert(
            "SOFR".to_owned(),
            if as_of < d2() {
                ProjectionSpec::Telescoping
            } else {
                ProjectionSpec::Strip("USD-SOFR-OIS".to_owned())
            },
        );
        spec
    }
}

impl RecipeSource for Recipes {
    fn recipes(&self, ask: &RecipeAsk) -> Result<Vec<RecipeSpec>, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(if ask.keys.contains(&key("USD")) {
            vec![Recipes::version(ask.as_of)]
        } else {
            Vec::new()
        })
    }
}

fn swaps_only() -> CurveRecipes {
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

/// A SOFR swap traded in June: it reads every print since.
fn seasoned() -> Book {
    Book::new().with(Trade::new(
        "SEASONED",
        swap("USD-SOFR-OIS", d(2026, 6, 1), 0.041),
        1.0,
    ))
}

fn fetching(book: Book, desk: &Arc<Desk>) -> Book {
    book.attach_market(
        MarketContext::undated()
            .with_recipes(swaps_only())
            .with_data_source(Some(DataSource::new(desk.clone()))),
    )
}

// --- The history ------------------------------------------------------------------

#[test]
fn a_history_keeps_every_version_with_its_knowledge_date() {
    let history = FixingHistory::new()
        .with_fetched(&[("SOFR".to_owned(), d(2026, 10, 1), 0.0430)], d1())
        .with_fetched(&[("SOFR".to_owned(), d(2026, 10, 1), 0.0431)], d2());
    assert_eq!(history.versions().len(), 2);
    assert_eq!(
        history
            .as_known_on(d1())
            .view::<f64>()
            .try_fixing("SOFR", d(2026, 10, 1)),
        Some(0.0430)
    );
    assert_eq!(
        history
            .as_known_on(d2())
            .view::<f64>()
            .try_fixing("SOFR", d(2026, 10, 1)),
        Some(0.0431)
    );
    assert!(
        history.as_known_on(d(2026, 9, 30)).is_empty(),
        "not dated yet"
    );
    assert!(history.learnt_before("SOFR", d(2026, 10, 1), d(2026, 10, 3)));
    assert!(!history.learnt_before("SOFR", d(2026, 10, 1), d2()));
}

fn d3() -> Date {
    d(2026, 10, 6)
}

/// One SOFR print dated before every date these tests fetch on.
fn sofr(value: f64) -> [(String, Date, f64); 1] {
    [("SOFR".to_owned(), d(2026, 10, 1), value)]
}

fn asked_again(history: &FixingHistory, on: Date) -> bool {
    history.learnt_before("SOFR", d(2026, 10, 1), on)
}

#[test]
fn a_print_returned_unchanged_is_confirmed_on_that_date() {
    let learnt = FixingHistory::new().with_fetched(&sofr(0.0430), d1());
    assert!(asked_again(&learnt, d2()), "a later date asks once");
    let confirmed = learnt.clone().with_fetched(&sofr(0.0430), d2());
    assert!(!asked_again(&confirmed, d2()), "and then has checked it");
    assert!(
        !asked_again(&confirmed, d1()),
        "the date it was learnt on never asked"
    );
    assert!(
        asked_again(&confirmed, d3()),
        "a date later still asks once"
    );
    // Nothing about the print changed: the same one version, and equal histories.
    assert_eq!(confirmed.versions(), learnt.versions());
    assert_eq!(confirmed, learnt);
    assert_ne!(
        learnt,
        FixingHistory::new().with_fetched(&sofr(0.0431), d1())
    );
}

#[test]
fn a_confirmation_covers_an_earlier_date_reading_the_same_value() {
    let history = FixingHistory::new()
        .with_fetched(&sofr(0.0430), d1())
        .with_fetched(&sofr(0.0430), d3());
    assert!(!asked_again(&history, d3()));
    assert!(
        !asked_again(&history, d2()),
        "the source's answer on a later date is the value this date reads"
    );
}

#[test]
fn a_restated_print_is_a_new_version_and_is_not_asked_on_its_date() {
    let history = FixingHistory::new()
        .with_fetched(&sofr(0.0430), d1())
        .with_fetched(&sofr(0.0431), d2());
    assert_eq!(history.versions().len(), 2);
    assert!(!asked_again(&history, d2()));
    assert!(asked_again(&history, d3()));
    assert_eq!(
        history
            .as_known_on(d1())
            .view::<f64>()
            .try_fixing("SOFR", d(2026, 10, 1)),
        Some(0.0430),
        "the earlier date keeps what it knew"
    );
}

#[test]
fn forgetting_a_dates_fetch_forgets_what_it_confirmed() {
    let history = FixingHistory::new()
        .with_fetched(&sofr(0.0430), d1())
        .with_fetched(&sofr(0.0430), d2());
    assert!(!asked_again(&history, d2()));
    let forgotten = history.without_fetched_on(d2());
    assert!(
        asked_again(&forgotten, d2()),
        "a same-day re-fetch asks for a print the day confirmed"
    );
    assert_eq!(
        forgotten.versions().len(),
        1,
        "the version learnt earlier is kept"
    );
}

#[test]
fn a_pin_is_neither_confirmed_nor_asked() {
    let pinned = FixingHistory::new().with_pinned_added(
        &FixingStore::from_observations(&[("SOFR", d(2026, 10, 1), 0.0430)]).unwrap(),
        Some(d1()),
    );
    let fetched = pinned.clone().with_fetched(&sofr(0.0430), d2());
    assert!(!asked_again(&fetched, d2()) && !asked_again(&fetched, d3()));
    assert_eq!(fetched, pinned);
}

#[test]
fn a_print_learnt_later_does_not_reach_an_earlier_date() {
    let history = FixingHistory::new().with_fetched(&[("EURIBOR".to_owned(), d1(), 0.021)], d2());
    assert!(history.as_known_on(d1()).is_empty());
    assert_eq!(history.as_known_on(d2()).len(), 1);
}

#[test]
fn a_restatement_reaches_the_date_it_was_learnt_on() {
    let desk = Desk::new(0.0001);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    let at_d1 = book.npv(d1()).unwrap();
    book.fetch_market_data(d2()).unwrap();
    // The new date asked again for the prints the first fetch learnt.
    let asked = desk.last().fixings;
    assert!(asked.iter().any(|(_, day)| *day < d1()), "{asked:?}");
    let market = book.market_context().unwrap();
    let print = d(2026, 7, 1);
    assert_eq!(
        market
            .clone()
            .on(d1())
            .fixings()
            .view::<f64>()
            .try_fixing("USD-SOFR", print),
        Some(0.0431)
    );
    assert_eq!(
        market
            .clone()
            .on(d2())
            .fixings()
            .view::<f64>()
            .try_fixing("USD-SOFR", print),
        Some(0.0432)
    );
    assert_eq!(
        book.npv(d1()).unwrap().to_bits(),
        at_d1.to_bits(),
        "the earlier date is unmoved"
    );
    // Asked again the same day, nothing is re-asked.
    let mut again = book.clone();
    again.fetch_market_data(d2()).unwrap();
    assert_eq!(desk.calls(), 2);
}

/// A fetch on a later date asks again for the prints an earlier date learnt.
/// Where the source returns them unchanged, that is the end of it: the later
/// date has checked them, and no further call there asks. The history
/// records the check of an unchanged print, so later verbs on that date do
/// not fetch the same fixings again.
#[test]
fn an_unchanged_print_is_asked_once_on_the_later_date() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    book.fetch_market_data(d2()).unwrap();
    assert!(
        desk.last().fixings.iter().any(|(_, day)| *day < d1()),
        "the later date asks again for what the earlier one learnt"
    );
    assert_eq!(desk.calls(), 2);
    assert!(book.needs_no_fetch(d2()), "the later date has checked them");
    book.fetch_market_data(d2()).unwrap();
    assert_eq!(
        desk.calls(),
        2,
        "a second fetch on the later date asks nothing"
    );
}

/// Three dates held with unchanged prints: reading the middle one again asks
/// nothing, since the last date's fetch returned the value it reads.
#[test]
fn an_earlier_date_read_again_asks_nothing() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    for day in [d1(), d2(), d3()] {
        book.fetch_market_data(day).unwrap();
    }
    assert_eq!(desk.calls(), 3);
    let at_d2 = book.npv(d2()).unwrap();
    book.fetch_market_data(d2()).unwrap();
    book.fetch_market_data(d1()).unwrap();
    assert_eq!(desk.calls(), 3, "neither earlier date asks again");
    assert_eq!(book.npv(d2()).unwrap().to_bits(), at_d2.to_bits());
}

/// After an explain from one date to the next, a report at the later date
/// fetches nothing where the prints came back unchanged.
#[test]
fn reports_after_an_explain_across_days_fetch_nothing() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    let before = book.npv(d1()).unwrap();
    book.explain_pnl(d1(), d2(), &helixrs::default_order())
        .unwrap();
    let calls = desk.calls();
    assert!(book.needs_no_fetch(d2()));
    for _ in 0..2 {
        book.fetch_market_data(d2()).unwrap();
        book.report(&[helixrs::presets::NPV, helixrs::presets::DV01], d2())
            .unwrap();
    }
    assert_eq!(desk.calls(), calls, "the later date is held and checked");
    assert_eq!(book.npv(d1()).unwrap().to_bits(), before.to_bits());
}

/// A history saved and read back keeps its prints and forgets what it had
/// confirmed, so its next fetch asks once. Confirmation flags leave no trace in the bytes.
#[cfg(feature = "serde")]
#[test]
fn a_history_read_back_has_confirmed_nothing() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    book.fetch_market_data(d2()).unwrap();
    let history = book.market_context().unwrap().fixing_history().clone();
    let saved = helixrs::persist::to_bytes(&history).unwrap();
    let read: FixingHistory = helixrs::persist::from_bytes(&saved).unwrap();
    assert_eq!(read, history);
    assert!(
        read.versions()
            .iter()
            .all(|v| !history.learnt_before(v.0, v.1, d2()))
    );
    assert!(
        read.versions()
            .iter()
            .any(|v| read.learnt_before(v.0, v.1, d2())),
        "what it confirmed is not saved"
    );
    assert_eq!(
        helixrs::persist::to_bytes(&read).unwrap(),
        saved,
        "confirmation flags must not change the saved history"
    );
}

#[test]
fn a_pinned_print_is_never_asked_again() {
    let desk = Desk::new(0.0);
    let mut first = fetching(seasoned(), &desk);
    first.fetch_market_data(d1()).unwrap();
    let prints: Vec<(String, Date, f64)> = first
        .market_context()
        .unwrap()
        .fixings()
        .parameter_keys()
        .into_iter()
        .zip(first.market_context().unwrap().fixings().parameters())
        .map(|((s, day), v)| (s.to_owned(), day, *v))
        .collect();
    let observations: Vec<(&str, Date, f64)> = prints
        .iter()
        .map(|(s, day, v)| (s.as_str(), *day, *v))
        .collect();
    let pinned = MarketContext::undated()
        .with_recipes(swaps_only())
        .with_fixings(FixingStore::from_observations(&observations).unwrap())
        .on(d2());
    let demand = pinned.demand(&seasoned()).unwrap();
    assert!(
        demand.fixings.iter().all(|(_, day)| *day >= d1()),
        "only prints not pinned are asked: {:?}",
        demand.fixings
    );
}

#[test]
fn pinning_replaces_only_what_was_pinned() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    let market = book.market_context().unwrap().clone();
    let cleared = market.clone().with_fixings(FixingStore::new());
    assert_eq!(cleared.fixing_history(), market.fixing_history());
    let pinned = market.with_fixings(FixingStore::from_observations(&[("X", d1(), 0.01)]).unwrap());
    assert_eq!(
        pinned.with_fixings(FixingStore::new()).fixing_history(),
        cleared.fixing_history()
    );
}

#[test]
fn calibration_does_not_read_ahead() {
    let base = MarketContext::new(d1()).with_recipes(swaps_only());
    let ahead = base
        .clone()
        .with_fixings(FixingStore::from_observations(&[("USD-SOFR", d2(), 0.5)]).unwrap());
    assert!(ahead.fixings().is_empty(), "the view at d1 has not seen d2");
    let sheet = |m: &MarketContext| {
        let mut sheet = helixrs::QuoteSheet::new();
        for (l, v) in &strip("USD-SOFR-OIS", 0.04, d1()).entries {
            sheet.push("USD-SOFR-OIS", l.clone(), *v);
        }
        m.clone().with_recipe_quotes(key("USD"), &sheet).unwrap()
    };
    let swap = swap("USD-SOFR-OIS", d1(), 0.04);
    assert_eq!(
        helixrs::npv(&sheet(&base), std::slice::from_ref(&swap))
            .unwrap()
            .to_bits(),
        helixrs::npv(&sheet(&ahead), std::slice::from_ref(&swap))
            .unwrap()
            .to_bits()
    );
}

// --- Recipes per date ----------------------------------------------------------------

#[test]
fn a_later_recipe_version_reaches_the_later_date_only() {
    let book = Book::new().with(Trade::new("U", swap("USD-SOFR-OIS", d1(), 0.04), 1.0));
    let recipes = Recipes::new();
    let market = MarketContext::undated();
    let at = |date: Date, m: MarketContext| {
        m.on(date)
            .with_recipes_from(&book, recipes.as_ref())
            .unwrap()
    };
    let first = at(d1(), market);
    let both = at(d2(), first.clone());
    assert_eq!(
        both.try_recipe(&key("USD")),
        Some(Recipes::version(d2()).to_recipe().unwrap())
    );
    let back = both.on(d1());
    assert_eq!(
        back.try_recipe(&key("USD")),
        Some(Recipes::version(d1()).to_recipe().unwrap())
    );
    assert_eq!(recipes.calls.load(Ordering::SeqCst), 2);
    // Asked at d1 already: no second request there.
    let _ = back.with_recipes_from(&book, recipes.as_ref()).unwrap();
    assert_eq!(recipes.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn the_callers_recipe_wins_and_is_not_asked() {
    let book = Book::new().with(Trade::new("U", swap("USD-SOFR-OIS", d1(), 0.04), 1.0));
    let market = MarketContext::new(d1()).with_recipes(swaps_only());
    assert!(market.recipe_ask(&book).unwrap().is_none());
    let recipes = Recipes::new();
    let after = market.with_recipes_from(&book, recipes.as_ref()).unwrap();
    assert_eq!(recipes.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        after.try_recipe(&key("USD")),
        swaps_only().resolve(&key("USD"))
    );
}

#[test]
fn a_top_up_does_not_ask_for_recipes_again() {
    let desk = Desk::new(0.0);
    let recipes = Recipes::new();
    let source = DataSource::new(desk.clone()).with_recipes(recipes.clone());
    let mut book = Book::new()
        .with(Trade::new("U", swap("USD-SOFR-OIS", d1(), 0.04), 1.0))
        .attach_market(MarketContext::undated().with_data_source(Some(source)));
    book.fetch_market_data(d1()).unwrap();
    assert_eq!(recipes.calls.load(Ordering::SeqCst), 1);
    let mut book = book.with(Trade::new(
        "S",
        swap("USD-SOFR-OIS", d(2026, 6, 1), 0.041),
        1.0,
    ));
    book.fetch_market_data(d1()).unwrap();
    assert_eq!(desk.calls(), 2, "the seasoned trade's prints were fetched");
    assert_eq!(
        recipes.calls.load(Ordering::SeqCst),
        1,
        "USD was already asked at d1"
    );
}

// --- The halves -----------------------------------------------------------------

#[test]
fn the_halves_by_hand_equal_the_fetch() {
    let desk = Desk::new(0.0);
    let mut sync = fetching(seasoned(), &desk);
    sync.fetch_market_data(d1()).unwrap();

    let other = Desk::new(0.0);
    let mut halves = fetching(seasoned(), &other);
    assert!(
        halves.recipe_ask(d1()).unwrap().is_none(),
        "the caller's recipes set every key, so no recipe source is asked"
    );
    let demand = halves.market_data_demand(d1(), &[]).unwrap();
    assert!(demand.asks());
    let data = other.fetch(&demand, d1()).unwrap();
    halves.install_market_data(&demand, &data).unwrap();

    assert_eq!(halves.market_context(), sync.market_context());
    assert_eq!(
        halves.npv(d1()).unwrap().to_bits(),
        sync.npv(d1()).unwrap().to_bits()
    );
    assert_eq!(halves.last_fetch(), sync.last_fetch());
}

#[test]
fn a_held_date_asks_nothing() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    let report = book.last_fetch().clone();
    let market = book.market_context().cloned();
    assert!(book.recipe_ask(d1()).unwrap().is_none());
    let demand = book.market_data_demand(d1(), &[]).unwrap();
    assert!(!demand.asks());
    book.install_market_data(&demand, &MarketData::default())
        .unwrap();
    assert_eq!(book.last_fetch(), &report);
    assert_eq!(book.market_context().cloned(), market);
}

#[test]
fn an_unresolved_curve_is_refused_at_install() {
    let mut book = Book::new().with(Trade::new(
        "E",
        swap("EUR-EURIBOR-6M-IRS", d1(), 0.024),
        1.0,
    ));
    let demand = book.market_data_demand(d1(), &[]).unwrap();
    let err = book
        .install_market_data(&demand, &MarketData::default())
        .unwrap_err();
    assert!(matches!(err, SnapshotError::Gaps(_)), "{err}");
    assert!(
        book.last_fetch()
            .rows
            .iter()
            .any(|(family, _, status, _)| *family == "unresolved" && *status == "absent")
    );
}

#[test]
fn a_stale_demand_is_refused() {
    let desk = Desk::new(0.0);
    let mut book = fetching(
        Book::new().with(Trade::new("U", swap("USD-SOFR-OIS", d1(), 0.04), 1.0)),
        &desk,
    );
    let demand = book.market_data_demand(d1(), &[]).unwrap();
    let mut more = book.with(Trade::new(
        "S",
        swap("USD-SOFR-OIS", d(2026, 6, 1), 0.041),
        1.0,
    ));
    let data = desk.fetch(&demand, d1()).unwrap();
    let err = more.install_market_data(&demand, &data).unwrap_err();
    assert!(err.to_string().contains("market_data_demand"), "{err}");
}

// --- Pins outrank fetches, and are dated -----------------------------------------

#[test]
fn a_pin_over_a_fetched_print_is_read_and_never_asked_again() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    let market = book.market_context().unwrap().clone();
    let (series, day) = {
        let (s, day) = market.fixings().parameter_keys()[0];
        (s.to_owned(), day)
    };
    let pinned = market
        .with_fixings(FixingStore::from_observations(&[(series.as_str(), day, 0.5)]).unwrap());
    let read = |m: &MarketContext| m.fixings().view::<f64>().try_fixing(&series, day);
    assert_eq!(read(&pinned), Some(0.5), "the pin outranks the fetch");
    let later = pinned.on(d2());
    assert_eq!(read(&later), Some(0.5), "and stays read at a later date");
    let demand = later.demand(&seasoned()).unwrap();
    assert!(
        !demand.fixings.contains(&(series.clone(), day)),
        "a pin is not asked again"
    );
}

#[test]
fn pinning_the_view_back_does_not_read_ahead() {
    let desk = Desk::new(0.0001);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    book.fetch_market_data(d2()).unwrap();
    let market = book.market_context().unwrap().clone().on(d2());
    let repinned = market.clone().with_fixings(market.fixings().clone());
    let print = d(2026, 7, 1);
    let read = |m: MarketContext| m.fixings().view::<f64>().try_fixing("USD-SOFR", print);
    assert_eq!(
        read(repinned.clone().on(d1())),
        Some(0.0431),
        "the first version"
    );
    assert_eq!(read(repinned.on(d2())), Some(0.0432));
}

#[test]
fn an_added_pin_outranks_a_fetch_from_its_date() {
    let history = FixingHistory::new()
        .with_fetched(&[("SOFR".to_owned(), d1(), 0.0430)], d2())
        .with_pinned_added(
            &FixingStore::from_observations(&[("SOFR", d1(), 0.0440)]).unwrap(),
            Some(d2()),
        );
    let at = |on| {
        history
            .as_known_on(on)
            .view::<f64>()
            .try_fixing("SOFR", d1())
    };
    assert_eq!(at(d1()), None, "neither was known on the print's date");
    assert_eq!(at(d2()), Some(0.0440));
    assert!(!history.learnt_before("SOFR", d1(), d(2026, 10, 9)));
}

#[test]
fn a_print_learnt_later_and_pinned_back_stays_unseen_before() {
    let learnt = FixingHistory::new().with_fetched(&[("EURIBOR".to_owned(), d1(), 0.021)], d2());
    let view = learnt.as_known_on(d2());
    let repinned = learnt.with_pinned(view, Some(d2()));
    assert!(
        repinned.as_known_on(d1()).is_empty(),
        "known on d2, not before"
    );
    assert_eq!(repinned.as_known_on(d2()).len(), 1);
}

#[test]
fn an_unchanged_print_fetched_again_adds_no_version() {
    let print = |v| [("SOFR".to_owned(), d(2026, 10, 1), v)];
    let history = FixingHistory::new()
        .with_fetched(&print(0.0430), d1())
        .with_fetched(&print(0.0430), d2());
    assert_eq!(history.versions().len(), 1, "a repeat is not a restatement");
    assert_eq!(
        history.with_fetched(&print(0.0431), d2()).versions().len(),
        2
    );
}

// --- The fetch's bookkeeping ------------------------------------------------------

/// A source that is down.
struct Down;

impl MarketDataSource for Down {
    fn fetch(&self, _: &Demand, _: Date) -> Result<MarketData, SourceError> {
        Err(SourceError::Source {
            source: "Down".to_owned(),
            message: "503".to_owned(),
        })
    }
}

#[test]
fn a_failed_fetch_reports_what_it_asked_not_the_last_date() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    assert!(book.last_fetch().rows.iter().all(|r| r.2 == "answered"));
    let down = book
        .market_context()
        .unwrap()
        .clone()
        .with_data_source(Some(DataSource::new(Arc::new(Down))));
    let mut book = book.attach_market(down);
    assert!(book.fetch_market_data(d2()).is_err());
    let rows = &book.last_fetch().rows;
    assert!(
        !rows.is_empty() && rows.iter().all(|r| r.2 != "answered"),
        "{rows:?}"
    );
}

/// A source that answers nothing: every key a gap.
struct Silent;

impl MarketDataSource for Silent {
    fn fetch(&self, _: &Demand, _: Date) -> Result<MarketData, SourceError> {
        Ok(MarketData::default())
    }
}

/// A failed fetch — the source down, or every key a gap — leaves a sourced
/// book's market where it was: its date, its dates, and a value at that date.
#[test]
fn a_failed_fetch_leaves_the_sourced_book_where_it_was() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    let value = book.npv(d1()).unwrap();
    for source in [
        DataSource::new(Arc::new(Down)),
        DataSource::new(Arc::new(Silent)),
    ] {
        let failing = book
            .market_context()
            .unwrap()
            .clone()
            .with_data_source(Some(source));
        let mut book = book.clone().attach_market(failing);
        assert!(book.fetch_market_data(d2()).is_err());
        let market = book.market_context().unwrap();
        assert_eq!(market.as_of(), Some(d1()));
        assert_eq!(market.dates(), vec![d1()]);
        assert_eq!(book.npv(d1()).unwrap().to_bits(), value.to_bits());
    }
}

#[test]
fn an_empty_stale_demand_is_refused() {
    let desk = Desk::new(0.0);
    let mut book = fetching(
        Book::new().with(Trade::new("U", swap("USD-SOFR-OIS", d1(), 0.04), 1.0)),
        &desk,
    );
    book.fetch_market_data(d1()).unwrap();
    let empty = book.market_data_demand(d1(), &[]).unwrap();
    assert!(!empty.asks());
    let mut more = book.with(Trade::new(
        "S",
        swap("USD-SOFR-OIS", d(2026, 6, 1), 0.041),
        1.0,
    ));
    let err = more
        .install_market_data(&empty, &MarketData::default())
        .unwrap_err();
    assert!(err.to_string().contains("market_data_demand"), "{err}");
}

/// Pinning the full set again on a later date keeps what the earlier date
/// knew: an unchanged print adds no version, a changed one is a restatement
/// from the new date, and a print left out is no longer pinned.
#[test]
fn pinning_again_keeps_what_the_earlier_date_knew() {
    let (sep29, sep30) = (d(2026, 9, 29), d(2026, 9, 30));
    let first = FixingStore::from_observations(&[
        ("SOFR", sep29, 0.0430),
        ("SOFR", sep30, 0.0431),
        ("ESTR", sep30, 0.0190),
    ])
    .unwrap();
    let again = FixingStore::from_observations(&[
        ("SOFR", sep29, 0.0430),
        ("SOFR", sep30, 0.0435),
        ("SOFR", d1(), 0.0432),
    ])
    .unwrap();
    let market = MarketContext::new(d1())
        .with_fixings(first)
        .on(d2())
        .with_fixings(again);
    let history = market.fixing_history();
    let versions: Vec<(&str, Date, Date, f64)> = history
        .versions()
        .into_iter()
        .map(|(i, date, known, _, v)| (i, date, known, v))
        .collect();
    assert_eq!(
        versions,
        vec![
            ("SOFR", sep29, d1(), 0.0430),
            ("SOFR", sep30, d1(), 0.0431),
            ("SOFR", sep30, d2(), 0.0435),
            ("SOFR", d1(), d2(), 0.0432),
        ],
        "{versions:?}"
    );
    // Back on the first date both September prints read as pinned then.
    assert_eq!(history.as_known_on(d1()).len(), 2);
    assert_eq!(market.on(d1()).fixings().len(), 2);
}

/// The async halves undo their move as the one-call fetch does: a refused
/// `install_market_data` puts back the market `market_data_demand` moved away from, and a
/// successful one keeps the new date.
#[test]
fn a_failed_install_undoes_the_move() {
    let desk = Desk::new(0.0);
    let mut book = fetching(seasoned(), &desk);
    book.fetch_market_data(d1()).unwrap();
    let demand = book.market_data_demand(d2(), &[]).unwrap();
    assert_eq!(book.market_context().unwrap().as_of(), Some(d2()));
    assert!(
        book.install_market_data(&demand, &MarketData::default())
            .is_err()
    );
    let market = book.market_context().unwrap();
    assert_eq!(market.as_of(), Some(d1()));
    assert_eq!(market.dates(), vec![d1()]);
    // The same halves answered in full settle on the new date.
    book.fetch_market_data(d2()).unwrap();
    assert_eq!(book.market_context().unwrap().as_of(), Some(d2()));
}
