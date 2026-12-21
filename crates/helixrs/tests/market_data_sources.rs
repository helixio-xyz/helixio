//! A book's demand, one fetch, and the market built from the answer — or
//! every gap named at once.

use crate::common::d;
use std::sync::atomic::{AtomicUsize, Ordering};

use jiff::civil::Date;
use std::sync::Arc;

use helixrs::DataSource;
use helixrs::statics::recipes::Role;
use helixrs::statics::templates::xccy::CsaSpec;
use helixrs::{
    AnyInstrument, BondFutureOption, Book, CollateralSpec, Counterparty, CurrencyPair, CurveId,
    CurveRecipe, CurveRecipes, Demand, EquityOption, EquitySpotMark, ExerciseStyle, FixingStore,
    FuturePriceMark, FxRates, FxSpot, Gap, ListedFutureId, Locator, MarketContext, MarketData,
    MarketDataSource, MarketKey, MarketKeyError, OptionKind, Period, PremiumStyle, PricingError,
    ProjectionSpec, QuoteSheet, RecipeAsk, RecipeSource, RecipeSpec, SnapshotError, SourceError,
    StripQuotes, Trade, npv, template,
};

fn as_of() -> Date {
    d(2026, 10, 2)
}

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().unwrap()
}

fn key(code: &str) -> CollateralSpec {
    code.parse().unwrap()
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

fn book(trades: Vec<AnyInstrument>) -> Book {
    Book::of(
        trades
            .into_iter()
            .enumerate()
            .map(|(i, t)| Trade::new(format!("T{i}"), t, 1.0))
            .collect(),
    )
}

/// A recipe of par swaps on one OIS template, its index telescoping — the
/// grid a desk publishes as one strip.
fn swaps_only(currency: &str, ois: &str, index: &str) -> CurveRecipe {
    CurveRecipe::new(currency)
        .with_par_swaps(ois)
        .unwrap()
        .with_telescoping(index)
}

fn swaps_only_recipes() -> CurveRecipes {
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert(key("USD"), swaps_only("USD", "USD-SOFR-OIS", "SOFR"))
        .unwrap();
    recipes
        .insert(
            key("EUR"),
            swaps_only("EUR", "EUR-ESTR-OIS", "ESTR")
                .with_own_strip("EURIBOR", "EUR-EURIBOR-3M-IRS")
                .unwrap(),
        )
        .unwrap();
    recipes
}

/// What a book's fetch builds on `self` from `source`: the book carries the
/// market, fetches at the market's date, and hands its market back.
trait FetchFor {
    fn fetch_for(&self, book: &Book, source: DataSource) -> Result<MarketContext, SnapshotError>;
}

impl FetchFor for MarketContext {
    fn fetch_for(&self, book: &Book, source: DataSource) -> Result<MarketContext, SnapshotError> {
        let mut book = book
            .clone()
            .attach_market(self.clone().with_data_source(Some(source)));
        book.fetch_market_data(self.reference_date())?;
        Ok(book.market_context().unwrap().clone())
    }
}

fn market() -> MarketContext {
    MarketContext::new(as_of()).with_recipes(swaps_only_recipes())
}

const TENORS: [&str; 6] = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"];

fn strip(template: &str, level: f64) -> StripQuotes {
    StripQuotes {
        template: template.to_owned(),
        observed: as_of(),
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

/// Everything a desk publishes, served by template, series and pair; it
/// answers only what a demand asks and it holds, and counts its calls.
struct Desk {
    strips: Vec<StripQuotes>,
    fixing_level: Option<f64>,
    fx: Vec<FxSpot>,
    calls: AtomicUsize,
}

impl Desk {
    fn full() -> Self {
        Desk {
            strips: vec![
                strip("USD-SOFR-OIS", 0.040),
                strip("EUR-ESTR-OIS", 0.022),
                strip("EUR-EURIBOR-3M-IRS", 0.024),
            ],
            fixing_level: Some(0.0431),
            fx: vec![FxSpot {
                pair: CurrencyPair::new(ccy("EUR"), ccy("USD")),
                rate: 1.10,
                observed: as_of(),
            }],
            calls: AtomicUsize::new(0),
        }
    }
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, _: Date) -> Result<MarketData, SourceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(MarketData {
            strips: self
                .strips
                .iter()
                .filter(|s| demand.strips.iter().any(|k| k.template == s.template))
                .cloned()
                .collect(),
            fixings: self.fixing_level.map_or_else(Vec::new, |level| {
                demand
                    .fixings
                    .iter()
                    .map(|(s, day)| {
                        let value = if s.starts_with("FX-") { 1_380.0 } else { level };
                        (s.clone(), *day, value)
                    })
                    .collect()
            }),
            fx: self.fx.clone(),
            ..MarketData::default()
        })
    }
}

// --- The demand ------------------------------------------------------------------

#[test]
fn a_sofr_swap_demands_its_recipes_strips_and_nothing_it_does_not_read() {
    let trade = swap("USD-SOFR-OIS", as_of(), 0.04);
    let bare = MarketContext::new(as_of());
    let demand = bare.demand(&book(vec![trade])).unwrap();

    let shipped = bare.try_recipe(&key("USD")).unwrap();
    let mut templates: Vec<String> = shipped
        .discount()
        .iter()
        .map(|s| s.template.clone())
        .collect();
    templates.sort();
    templates.dedup();
    let demanded: Vec<String> = demand.strips.iter().map(|k| k.template.clone()).collect();
    assert_eq!(demanded, templates);
    assert!(demand.strips.iter().all(|k| k.key == key("USD")));
    assert_eq!(demand.keys, vec![key("USD")]);
    assert!(demand.fixings.is_empty(), "{:?}", demand.fixings);
    assert!(demand.fx.is_empty());
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);
}

#[test]
fn a_held_curve_is_not_demanded() {
    let trade = swap("USD-SOFR-OIS", as_of(), 0.04);
    let held = market()
        .with_recipe_quotes(key("USD"), &sheet_of(&strip("USD-SOFR-OIS", 0.04)))
        .unwrap();
    let demand = held.demand(&book(vec![trade])).unwrap();
    assert!(demand.strips.is_empty(), "{:?}", demand.strips);
    assert!(demand.keys.is_empty());
}

#[test]
fn seasoned_resets_are_demanded_by_series_and_date() {
    let seasoned = swap("USD-SOFR-OIS", d(2026, 6, 1), 0.04);
    let demand = market().demand(&book(vec![seasoned])).unwrap();
    assert!(!demand.fixings.is_empty());
    assert!(
        demand
            .fixings
            .iter()
            .all(|(s, day)| s == "USD-SOFR" && *day < as_of())
    );
    // A print the market already holds is not demanded again.
    let first = demand.fixings[0].clone();
    let holding = market().with_fixings(
        FixingStore::from_observations(&[(first.0.as_str(), first.1, 0.043)]).unwrap(),
    );
    let fewer = holding
        .demand(&book(vec![swap("USD-SOFR-OIS", d(2026, 6, 1), 0.04)]))
        .unwrap();
    assert_eq!(fewer.fixings.len(), demand.fixings.len() - 1);
}

#[test]
fn an_fx_fixing_shares_the_fixings_family() {
    // A KRW NDF traded in early September fixes two Seoul days before its
    // early-October settlement — passed on the market's date, not yet paid.
    let ndf = template("KRW-USD-NDF")
        .unwrap()
        .ndf(d(2026, 9, 1), "1M".parse().unwrap(), 1.0e7, 1_380.0, false)
        .unwrap();
    let demand = market()
        .demand(&book(vec![AnyInstrument::FxForward(ndf)]))
        .unwrap();
    assert!(
        demand.fixings.iter().any(|(s, _)| s == "FX-USDKRW"),
        "{:?}",
        demand.fixings
    );
}

#[test]
fn an_nds_strip_is_demanded_for_the_index_it_projects() {
    // helixio's KRW recipe projects KRW-CD-3M off the KRW-CD-NDS strip; a
    // book holding a CD NDS asks for it, not for an unresolved projection.
    let nds = template("KRW-CD-NDS")
        .unwrap()
        .nds(as_of(), "2Y".parse().unwrap(), 1.0e10, 0.03, false)
        .unwrap();
    let demand = MarketContext::new(as_of())
        .demand(&book(vec![nds]))
        .unwrap();
    let templates: Vec<&str> = demand.strips.iter().map(|k| k.template.as_str()).collect();
    assert!(templates.contains(&"KRW-CD-NDS"), "{templates:?}");
    assert!(templates.contains(&"KRW-KOFR-OIS"), "{templates:?}");
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);
}

#[test]
fn a_cd_nds_book_fetches_and_values_on_the_shipped_krw_recipe() {
    // helixio's KRW recipe: KOFR swaps, and 3M CD off the CD NDS strip,
    // solved over the dollar curve and the offshore won curve. Both are
    // built in the same fetch, after the KRW key: the NDS must wait for them.
    let nds = template("KRW-CD-NDS")
        .unwrap()
        .nds(as_of(), "2Y".parse().unwrap(), 1.0e10, 0.031, false)
        .unwrap();
    let outrights: Vec<(Locator, f64)> = ["1M", "3M", "6M", "1Y", "2Y"]
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let points = 2.0 * f64::from(u32::try_from(i).unwrap() + 1);
            (
                Locator::Tenor(t.parse::<Period>().unwrap()),
                1_385.0 - points,
            )
        })
        .collect();
    let desk = Desk {
        strips: vec![
            strip("USD-SOFR-OIS", 0.040),
            strip("KRW-KOFR-OIS", 0.028),
            strip("KRW-CD-NDS", 0.030),
            StripQuotes {
                template: "KRW-USD-NDF".to_owned(),
                observed: as_of(),
                entries: outrights,
                convexity: Vec::new(),
            },
        ],
        fixing_level: Some(0.03),
        fx: vec![FxSpot {
            pair: CurrencyPair::new(ccy("USD"), ccy("KRW")),
            rate: 1_385.0,
            observed: as_of(),
        }],
        calls: AtomicUsize::new(0),
    };
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert(key("USD"), swaps_only("USD", "USD-SOFR-OIS", "SOFR"))
        .unwrap();
    let built = MarketContext::new(as_of())
        .with_recipes(recipes)
        .fetch_for(&book(vec![nds.clone()]), DataSource::new(Arc::new(desk)))
        .unwrap();
    assert!(
        built
            .curve(&CurveId::Projection("KRW-CD-3M".to_owned()))
            .is_some()
    );
    assert!(nds.npv(&built).unwrap().is_finite());
}

#[test]
fn a_projection_no_recipe_floats_on_is_listed_not_raised() {
    // The swaps-only EUR recipe strips EURIBOR 3M; nothing floats on 6M.
    let six = swap("EUR-EURIBOR-6M-IRS", as_of(), 0.024);
    let demand = market().demand(&book(vec![six])).unwrap();
    assert!(
        demand
            .unresolved
            .iter()
            .any(|u| u.curve == CurveId::Projection("EUR-EURIBOR-6M".to_owned())),
        "{:?}",
        demand.unresolved
    );
}

#[test]
fn an_own_strip_is_demanded_with_its_currencys_discount() {
    let three = swap("EUR-EURIBOR-3M-IRS", as_of(), 0.024);
    let demand = market().demand(&book(vec![three])).unwrap();
    let templates: Vec<&str> = demand.strips.iter().map(|k| k.template.as_str()).collect();
    assert_eq!(templates, vec!["EUR-ESTR-OIS", "EUR-EURIBOR-3M-IRS"]);
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);
}

/// TRY flows under a EUR CSA, triangulated through USD: its sources are EUR's
/// own curve and TRY and EUR under USD, each from an FX-swap strip of
/// outrights consistent with flat rates.
fn triangulated_recipes() -> CurveRecipes {
    let mut recipes = swaps_only_recipes();
    for (k, currency, fx_swaps) in [
        ("TRY-CSA-USD", "TRY", "TRY-USD-FXSWAP"),
        ("EUR-CSA-USD", "EUR", "EUR-USD-FXSWAP"),
    ] {
        recipes
            .insert(
                key(k),
                CurveRecipe::new(currency).with_fx_swaps(fx_swaps).unwrap(),
            )
            .unwrap();
    }
    recipes
        .insert(
            key("TRY-CSA-EUR"),
            CurveRecipe::new("TRY").with_discount_via("USD"),
        )
        .unwrap();
    recipes
}

const USDTRY: f64 = 49.5;

/// Outrights, quote per base, at `spot` carried by the rate gap `gap`.
fn outrights(template: &str, spot: f64, gap: f64) -> StripQuotes {
    StripQuotes {
        template: template.to_owned(),
        observed: as_of(),
        entries: ["6M", "1Y", "2Y", "3Y", "5Y"]
            .iter()
            .map(|t| {
                let tenor = t.parse::<Period>().unwrap();
                let years = f64::from(tenor.in_months().unwrap()) / 12.0;
                (Locator::Tenor(tenor), spot * (gap * years).exp())
            })
            .collect(),
        convexity: Vec::new(),
    }
}

fn triangulated_desk() -> Desk {
    let mut desk = Desk::full();
    desk.strips
        .push(outrights("TRY-USD-FXSWAP", 1.0 / USDTRY, -0.15));
    desk.strips.push(outrights("EUR-USD-FXSWAP", 1.10, 0.002));
    desk.fx.push(FxSpot {
        pair: CurrencyPair::new(ccy("TRY"), ccy("USD")),
        rate: 1.0 / USDTRY,
        observed: as_of(),
    });
    desk
}

/// A EUR-collateralised TRY fixed / USD SOFR swap, on a market holding USD
/// under EUR already: the one key left to build is TRY under EUR.
fn try_under_eur_book() -> (MarketContext, Book) {
    use helixrs::CrossCurrencySwap;
    use helixrs::statics::templates::xccy::try_usd_ccs;
    let template = try_usd_ccs().with_csa(CsaSpec::eur_estr());
    let swap = CrossCurrencySwap::from_template(
        &template,
        d(2026, 10, 6),
        d(2031, 10, 6),
        1e7,
        1.0 / USDTRY,
        0.35,
    )
    .unwrap();
    let flat = Arc::new(
        helixrs::Curve::flat(as_of(), 0.032, helixrs::DayCountFraction::Act365Fixed).unwrap(),
    );
    let market = MarketContext::new(as_of())
        .with_recipes(triangulated_recipes())
        .with_discount(CollateralSpec::under_csa(ccy("USD"), ccy("EUR")), flat);
    (
        market,
        book(vec![AnyInstrument::CrossCurrency(Box::new(swap))]),
    )
}

#[test]
fn a_triangulated_recipe_demands_its_sources_and_snapshots() {
    let (market, trades) = try_under_eur_book();
    let demand = market.demand(&trades).unwrap();
    for k in ["EUR", "USD", "TRY-CSA-USD", "EUR-CSA-USD", "TRY-CSA-EUR"] {
        assert!(
            demand.keys.contains(&key(k)),
            "{k} not demanded: {:?}",
            demand.keys
        );
    }
    assert!(
        demand
            .unresolved
            .iter()
            .all(|u| u.curve != CurveId::Discount(key("TRY-CSA-EUR"))),
        "{:?}",
        demand.unresolved
    );
    assert!(!demand.strips.iter().any(|s| s.key == key("TRY-CSA-EUR")));

    let built = market
        .fetch_for(&trades, DataSource::new(Arc::new(triangulated_desk())))
        .unwrap();
    assert_eq!(built.discount_via(ccy("TRY"), ccy("EUR")), Some(ccy("USD")));
    for k in ["EUR", "TRY-CSA-USD", "EUR-CSA-USD"] {
        assert!(
            built.curve(&CurveId::Discount(key(k))).is_some(),
            "{k} not calibrated"
        );
    }
    let value = trades.npv_on(&built).unwrap();
    assert!(value.is_finite(), "{value}");
}

#[test]
fn a_triangulated_sources_missing_quotes_are_its_gap() {
    let (market, trades) = try_under_eur_book();
    let mut desk = triangulated_desk();
    desk.strips.retain(|s| s.template != "EUR-USD-FXSWAP");
    let err = market
        .fetch_for(&trades, DataSource::new(Arc::new(desk)))
        .unwrap_err();
    let SnapshotError::Gaps(gaps) = &err else {
        panic!("{err}")
    };
    assert!(
        gaps.iter()
            .any(|g| matches!(g, Gap::Strip(k) if k.template == "EUR-USD-FXSWAP" && k.key == key("EUR-CSA-USD"))),
        "{err}"
    );
    assert!(!err.to_string().contains("does not build"), "{err}");
}

#[test]
fn a_foreign_trade_demands_its_spot_in_market_order() {
    let eur = swap("EUR-ESTR-OIS", as_of(), 0.022);
    let usd = swap("USD-SOFR-OIS", as_of(), 0.04);
    let demand = market()
        .demand(&book(vec![eur, usd]).reporting_in(ccy("USD")))
        .unwrap();
    assert_eq!(demand.fx, vec![CurrencyPair::new(ccy("EUR"), ccy("USD"))]);
    assert_eq!(demand.reporting, Some(ccy("USD")));
}

#[test]
fn a_mixed_book_without_a_reporting_currency_is_refused() {
    let eur = swap("EUR-ESTR-OIS", as_of(), 0.022);
    let usd = swap("USD-SOFR-OIS", as_of(), 0.04);
    assert!(matches!(
        market().demand(&book(vec![eur, usd])),
        Err(PricingError::MixedCurrencyBook { .. })
    ));
}

#[test]
fn a_cross_collateral_key_demands_its_peers_and_its_pair() {
    let under_eur = template("USD-SOFR-OIS")
        .unwrap()
        .swap(as_of())
        .unwrap()
        .with_fixed_rate(0.04)
        .with_counterparty(&Counterparty::new(
            "MEGABANK",
            CsaSpec::on("EUR-ESTR").unwrap(),
        ))
        .build()
        .unwrap();
    let demand = market().demand(&book(vec![under_eur])).unwrap();
    // USD under EUR is derived through the switch: the demand asks for the
    // one curve the pair is solved as, EUR under USD, and its strips.
    assert_eq!(
        demand.keys,
        vec![
            key("EUR"),
            key("USD"),
            key("EUR-CSA-USD"),
            key("USD-CSA-EUR")
        ]
    );
    let mut cross: Vec<&str> = demand
        .strips
        .iter()
        .filter(|k| k.key == key("EUR-CSA-USD"))
        .map(|k| k.template.as_str())
        .collect();
    cross.sort_unstable();
    assert_eq!(cross, ["EUR-USD-ESTR-SOFR-BASIS", "EUR-USD-FXSWAP"]);
    assert!(!demand.strips.iter().any(|k| k.key == key("USD-CSA-EUR")));
    assert_eq!(demand.fx, vec![CurrencyPair::new(ccy("EUR"), ccy("USD"))]);
}

#[test]
fn a_book_declares_what_sources_do_not_serve_yet() {
    let demand = market()
        .demand(&book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]))
        .unwrap();
    assert!(demand.out_of_scope.is_empty(), "{:?}", demand.out_of_scope);
}

// --- The snapshot ----------------------------------------------------------------

fn sheet_of(strip: &StripQuotes) -> QuoteSheet {
    strip
        .entries
        .iter()
        .fold(QuoteSheet::new(), |sheet, (locator, value)| {
            sheet.with(&strip.template, locator.clone(), *value)
        })
}

fn usd_eur_swap_book() -> Book {
    book(vec![
        swap("USD-SOFR-OIS", as_of(), 0.040),
        swap("USD-SOFR-OIS", d(2026, 6, 1), 0.041),
        swap("EUR-ESTR-OIS", as_of(), 0.022),
        swap("EUR-EURIBOR-3M-IRS", as_of(), 0.024),
    ])
    .reporting_in(ccy("USD"))
}

#[test]
fn one_fetch_answers_a_whole_book() {
    let trades: Vec<AnyInstrument> = (0..50)
        .map(|i| {
            let code = ["USD-SOFR-OIS", "EUR-ESTR-OIS", "EUR-EURIBOR-3M-IRS"][i % 3];
            swap(code, as_of(), 0.03)
        })
        .collect();
    let desk = Arc::new(Desk::full());
    market()
        .fetch_for(
            &book(trades).reporting_in(ccy("USD")),
            DataSource::new(desk.clone()),
        )
        .unwrap();
    assert_eq!(desk.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn the_snapshot_prices_its_book_and_leaves_the_receiver_alone() {
    let receiver = market();
    let desk = Arc::new(Desk::full());
    let built = receiver
        .fetch_for(&usd_eur_swap_book(), DataSource::new(desk.clone()))
        .unwrap();
    for trade in usd_eur_swap_book().trades() {
        npv(&built, std::slice::from_ref(&trade.instrument))
            .unwrap_or_else(|e| panic!("{}: {e}", trade.id));
    }
    usd_eur_swap_book().npv_on(&built).unwrap();
    assert!(receiver.curves().is_empty());
    assert!(receiver.fixings().is_empty());
}

#[test]
fn the_snapshot_equals_the_market_built_by_hand() {
    let desk = Arc::new(Desk::full());
    let book = usd_eur_swap_book();
    let snapped = market()
        .fetch_for(&book, DataSource::new(desk.clone()))
        .unwrap();

    let demand = market().demand(&book).unwrap();
    let prints: Vec<(&str, Date, f64)> = demand
        .fixings
        .iter()
        .map(|(s, day)| (s.as_str(), *day, 0.0431))
        .collect();
    let by_hand = market()
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("EUR"), ccy("USD")), 1.10)]).unwrap(),
        )
        .with_fixings(FixingStore::from_observations(&prints).unwrap())
        .with_recipe_quotes(key("EUR"), &{
            let mut sheet = sheet_of(&strip("EUR-ESTR-OIS", 0.022));
            for (l, v) in &strip("EUR-EURIBOR-3M-IRS", 0.024).entries {
                sheet.push("EUR-EURIBOR-3M-IRS", l.clone(), *v);
            }
            sheet
        })
        .unwrap()
        .with_recipe_quotes(key("USD"), &sheet_of(&strip("USD-SOFR-OIS", 0.040)))
        .unwrap();
    // The same state at the date; the histories differ only in when each
    // print was known — learnt by the fetch, against pinned by hand.
    assert_eq!(snapped.fixings(), by_hand.fixings());
    assert_eq!(snapped.curves().len(), by_hand.curves().len());
    assert_eq!(
        snapped
            .clone()
            .with_fixings(FixingStore::new())
            .fixing_history()
            .versions()
            .len(),
        snapped.fixing_history().versions().len(),
        "with_fixings replaces only pinned prints; the fetched ones stay"
    );
    assert_eq!(
        book.npv_on(&snapped).unwrap(),
        book.npv_on(&by_hand).unwrap()
    );
}

#[test]
fn every_gap_is_named_at_once() {
    let mut desk = Desk::full();
    desk.strips.retain(|s| s.template != "EUR-ESTR-OIS");
    desk.fixing_level = None;
    desk.fx.clear();
    let desk = Arc::new(desk);
    let err = market()
        .fetch_for(&usd_eur_swap_book(), DataSource::new(desk.clone()))
        .unwrap_err();
    let SnapshotError::Gaps(gaps) = &err else {
        panic!("{err}")
    };
    assert!(
        gaps.iter()
            .any(|g| matches!(g, Gap::Strip(k) if k.template == "EUR-ESTR-OIS"))
    );
    assert!(
        gaps.iter()
            .any(|g| matches!(g, Gap::Fixing { series, .. } if series == "USD-SOFR"))
    );
    assert!(
        gaps.iter()
            .any(|g| matches!(g, Gap::Fx(p) if p.contains("EUR") && p.contains("USD")))
    );
    let message = err.to_string();
    for part in ["EUR-ESTR-OIS", "USD-SOFR", "fx"] {
        assert!(message.contains(part), "{part} missing from {message}");
    }
}

#[test]
fn an_empty_strip_is_a_gap() {
    let mut desk = Desk::full();
    for s in &mut desk.strips {
        if s.template == "USD-SOFR-OIS" {
            s.entries.clear();
        }
    }
    let desk = Arc::new(desk);
    let err = market()
        .fetch_for(&usd_eur_swap_book(), DataSource::new(desk.clone()))
        .unwrap_err();
    assert!(
        matches!(&err, SnapshotError::Gaps(g) if g.iter().any(|g| matches!(g, Gap::Strip(k) if k.template == "USD-SOFR-OIS"))),
        "{err}"
    );
}

#[test]
fn an_unresolved_curve_is_a_gap() {
    let desk = Arc::new(Desk::full());
    let err = market()
        .fetch_for(
            &book(vec![swap("EUR-EURIBOR-6M-IRS", as_of(), 0.024)]),
            DataSource::new(desk.clone()),
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("projection(EUR-EURIBOR-6M)"),
        "{err}"
    );
}

struct Down;

impl MarketDataSource for Down {
    fn fetch(&self, _: &Demand, _: Date) -> Result<MarketData, SourceError> {
        Err(SourceError::Source {
            source: "Down".to_owned(),
            message: "503 from the vendor".to_owned(),
        })
    }
}

#[test]
fn a_failing_source_is_not_a_gap() {
    let err = market()
        .fetch_for(&usd_eur_swap_book(), DataSource::new(Arc::new(Down)))
        .unwrap_err();
    assert!(matches!(
        err,
        SnapshotError::Source(SourceError::Source { .. })
    ));
    assert!(err.to_string().contains("503"), "{err}");
}

#[test]
fn a_mark_from_the_future_is_refused() {
    let mut desk = Desk::full();
    desk.strips[0].observed = d(2026, 10, 5);
    let desk = Arc::new(desk);
    let err = market()
        .fetch_for(&usd_eur_swap_book(), DataSource::new(desk.clone()))
        .unwrap_err();
    assert!(matches!(err, SnapshotError::FromTheFuture { .. }), "{err}");
    assert!(err.to_string().contains("2026-10-05"), "{err}");
}

#[test]
fn an_older_stamp_is_accepted() {
    let mut desk = Desk::full();
    for s in &mut desk.strips {
        s.observed = d(2026, 10, 1);
    }
    let desk = Arc::new(desk);
    let built = market()
        .fetch_for(&usd_eur_swap_book(), DataSource::new(desk.clone()))
        .unwrap();
    // The older marks were used: the market they built prices the book.
    for trade in usd_eur_swap_book().trades() {
        npv(&built, std::slice::from_ref(&trade.instrument))
            .unwrap_or_else(|e| panic!("{}: {e}", trade.id));
    }
}

/// A strip on `template` at `tenors`, each quote from `quote(years)`.
fn strip_on(template: &str, tenors: &[&str], quote: impl Fn(f64) -> f64) -> StripQuotes {
    StripQuotes {
        template: template.to_owned(),
        observed: as_of(),
        entries: tenors
            .iter()
            .map(|t| {
                let period: Period = t.parse().unwrap();
                let years = match t.chars().last() {
                    Some('M') => t[..t.len() - 1].parse::<f64>().unwrap() / 12.0,
                    _ => t[..t.len() - 1].parse::<f64>().unwrap(),
                };
                (Locator::Tenor(period), quote(years))
            })
            .collect(),
        convexity: Vec::new(),
    }
}

/// The desk, publishing the cross-currency and offshore strips as well.
fn full_desk() -> Desk {
    let mut desk = Desk::full();
    // EUR/USD FX swaps as outrights in USD per EUR.
    desk.strips
        .push(strip_on("EUR-USD-FXSWAP", &["1M", "3M", "6M", "1Y"], |t| {
            1.10 * (0.018 * t).exp()
        }));
    desk.strips.push(strip_on(
        "EUR-USD-ESTR-SOFR-BASIS",
        &["2Y", "3Y", "5Y", "10Y"],
        |_| -0.0015,
    ));
    desk.strips.push(strip_on(
        "KRW-USD-NDF",
        &["1M", "3M", "6M", "1Y", "2Y"],
        |t| 1_380.0 * (-0.015 * t).exp(),
    ));
    desk.fx.push(FxSpot {
        pair: CurrencyPair::new(ccy("USD"), ccy("KRW")),
        rate: 1_380.0,
        observed: as_of(),
    });
    desk
}

#[test]
fn the_snapshot_prices_swaps_basis_fx_swaps_and_ndfs() {
    use helixrs::statics::templates::registry;
    use helixrs::{
        FxSwapQuote, fx_swap_calibration_instrument, tenor_basis_calibration_instrument,
    };
    let basis = tenor_basis_calibration_instrument(
        "EUR-ESTR-EURIBOR-BASIS",
        &registry::lookup("EUR-ESTR-EURIBOR-BASIS").unwrap(),
        as_of(),
        "5Y".parse().unwrap(),
        0.001,
        1.0e7,
    )
    .unwrap()
    .instrument
    .as_ref()
    .clone();
    let under_eur = template("USD-SOFR-OIS")
        .unwrap()
        .swap(as_of())
        .unwrap()
        .with_fixed_rate(0.04)
        .with_counterparty(&Counterparty::new(
            "MEGABANK",
            CsaSpec::on("EUR-ESTR").unwrap(),
        ))
        .build()
        .unwrap();
    let fx_swap = fx_swap_calibration_instrument(
        "USD-EUR-FXSWAP",
        &registry::lookup("USD-EUR-FXSWAP").unwrap(),
        as_of(),
        "6M".parse().unwrap(),
        FxSwapQuote::Outright(0.90),
        1.0e7,
        1.0 / 1.10,
    )
    .unwrap()
    .instrument
    .as_ref()
    .clone();
    let ndf = template("KRW-USD-NDF")
        .unwrap()
        .ndf(as_of(), "3M".parse().unwrap(), 1.0e7, 1_370.0, false)
        .unwrap();
    let fixed_ndf = template("KRW-USD-NDF")
        .unwrap()
        .ndf(d(2026, 9, 1), "1M".parse().unwrap(), 1.0e7, 1_380.0, false)
        .unwrap();
    // Each NDF discounts its KRW leg on the NDF-implied curve.
    let offshore = |f: helixrs::FxForward| f.with_collateral(key("USD"), key("KRW-CSA-USD"));
    let mut trades = vec![
        basis,
        under_eur,
        fx_swap,
        AnyInstrument::FxForward(offshore(ndf)),
        AnyInstrument::FxForward(offshore(fixed_ndf)),
    ];
    trades.extend(
        usd_eur_swap_book()
            .trades()
            .iter()
            .map(|t| (*t.instrument).clone()),
    );
    let everything = book(trades).reporting_in(ccy("USD"));

    let desk = Arc::new(full_desk());
    let built = market()
        .fetch_for(&everything, DataSource::new(desk.clone()))
        .unwrap_or_else(|e| panic!("{e}"));
    for trade in everything.trades() {
        npv(&built, std::slice::from_ref(&trade.instrument))
            .unwrap_or_else(|e| panic!("{}: {e}", trade.id));
    }
    everything.npv_on(&built).unwrap();
}

// --- Recipes from a source -------------------------------------------------------

/// Serves one USD recipe — par swaps on SOFR only — and counts its calls.
struct DeskRecipes {
    spec: RecipeSpec,
    asked: std::sync::Mutex<Vec<RecipeAsk>>,
}

impl DeskRecipes {
    fn usd_swaps_only() -> Self {
        let mut spec = RecipeSpec::new(key("USD"), "USD");
        spec.discount
            .push((Role::ParSwaps, "USD-SOFR-OIS".to_owned()));
        spec.projection
            .insert("SOFR".to_owned(), ProjectionSpec::Telescoping);
        DeskRecipes {
            spec,
            asked: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl RecipeSource for DeskRecipes {
    fn recipes(&self, ask: &RecipeAsk) -> Result<Vec<RecipeSpec>, SourceError> {
        self.asked.lock().unwrap().push(ask.clone());
        Ok(vec![self.spec.clone()])
    }
}

#[test]
fn a_source_recipe_overrides_the_shipped_base() {
    // On the shipped USD recipe the snapshot would want deposits, the policy
    // path and futures too; the desk's recipe asks for swaps alone.
    let bare = MarketContext::new(as_of());
    let usd = book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]);
    assert!(bare.demand(&usd).unwrap().strips.len() > 1);

    let recipes = Arc::new(DeskRecipes::usd_swaps_only());
    let desk = Arc::new(Desk::full());
    let built = bare
        .fetch_for(
            &usd,
            DataSource::new(desk.clone()).with_recipes(recipes.clone()),
        )
        .unwrap();
    assert_eq!(
        built.try_recipe(&key("USD")).unwrap(),
        recipes.spec.to_recipe().unwrap()
    );
    assert_eq!(recipes.asked.lock().unwrap()[0].keys, vec![key("USD")]);
    usd.npv_on(&built).unwrap();
}

#[test]
fn the_callers_overlay_wins_over_a_source() {
    let mut caller = CurveRecipes::with_defaults();
    let theirs = swaps_only("USD", "USD-SOFR-OIS", "SOFR")
        .with_window("USD-SOFR-OIS", d(2026, 10, 6), d(2026, 12, 10))
        .unwrap();
    caller.insert(key("USD"), theirs.clone()).unwrap();
    let recipes = Arc::new(DeskRecipes::usd_swaps_only());
    let desk = Arc::new(Desk::full());
    // The caller's window is not on the desk's strip, so the build stops there
    // — but only after the caller's recipe, not the source's, was used.
    let err = MarketContext::new(as_of())
        .with_recipes(caller)
        .fetch_for(
            &book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]),
            DataSource::new(desk.clone()).with_recipes(recipes.clone()),
        )
        .unwrap_err();
    assert!(matches!(err, SnapshotError::Calibration { .. }), "{err}");
    assert!(err.to_string().to_lowercase().contains("window"), "{err}");
}

#[test]
fn an_invalid_source_recipe_is_refused_before_anything_is_fetched() {
    let mut recipes = DeskRecipes::usd_swaps_only();
    recipes.spec.discount[0].1 = "USD-NOPE-OIS".to_owned();
    let recipes = Arc::new(recipes);
    let desk = Arc::new(Desk::full());
    let err = MarketContext::new(as_of())
        .fetch_for(
            &book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]),
            DataSource::new(desk.clone()).with_recipes(recipes.clone()),
        )
        .unwrap_err();
    assert!(matches!(err, SnapshotError::Recipe(_)), "{err}");
    let message = err.to_string();
    assert!(
        message.contains("USD") && message.contains("USD-NOPE-OIS"),
        "{message}"
    );
    assert_eq!(desk.calls.load(Ordering::SeqCst), 0);
}

/// A desk that also answers a print dated after the fetch date.
struct Ahead(Desk);

impl MarketDataSource for Ahead {
    fn fetch(&self, demand: &Demand, on: Date) -> Result<MarketData, SourceError> {
        let mut data = self.0.fetch(demand, on)?;
        data.fixings
            .push(("USD-SOFR".to_owned(), on + jiff::Span::new().days(3), 0.04));
        Ok(data)
    }
}

#[test]
fn a_fixing_from_the_future_is_refused() {
    let err = market()
        .fetch_for(
            &usd_eur_swap_book(),
            DataSource::new(Arc::new(Ahead(Desk::full()))),
        )
        .unwrap_err();
    assert!(matches!(err, SnapshotError::FromTheFuture { .. }), "{err}");
}

// --- Marks through the port ------------------------------------------------------

const ACME: &str = "ACME";

fn zn() -> ListedFutureId {
    "CBOT-ZN-2027-03".parse().unwrap()
}

fn equity_option() -> AnyInstrument {
    AnyInstrument::EquityOption(Box::new(
        EquityOption::new(
            ACME,
            ccy("USD"),
            OptionKind::Call,
            100.0,
            d(2027, 1, 8),
            1.0,
        )
        .unwrap(),
    ))
}

fn future_option() -> AnyInstrument {
    AnyInstrument::BondFutureOption(Box::new(
        BondFutureOption::new(
            zn(),
            d(2027, 2, 19),
            111.0,
            OptionKind::Call,
            PremiumStyle::Paid,
            ExerciseStyle::American,
            ccy("USD"),
        )
        .unwrap(),
    ))
}

/// The desk, also publishing one level for every equity spot and one for
/// every future price a demand names — each where it holds one — and keeping
/// every demand it was asked.
struct MarkDesk {
    desk: Desk,
    spot: Option<(f64, Date)>,
    price: Option<(f64, Date)>,
    asked: std::sync::Mutex<Vec<Demand>>,
}

impl MarkDesk {
    fn full() -> Self {
        MarkDesk {
            desk: Desk::full(),
            spot: Some((123.0, as_of())),
            price: Some((111.25, as_of())),
            asked: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.desk.calls.load(Ordering::SeqCst)
    }
}

impl MarketDataSource for MarkDesk {
    fn fetch(&self, demand: &Demand, on: Date) -> Result<MarketData, SourceError> {
        self.asked.lock().unwrap().push(demand.clone());
        let mut data = self.desk.fetch(demand, on)?;
        if let Some((price, observed)) = self.spot {
            data.equity_spots = demand
                .equity_spots
                .iter()
                .map(|name| EquitySpotMark {
                    name: name.clone(),
                    price,
                    observed,
                })
                .collect();
        }
        if let Some((price, observed)) = self.price {
            data.future_prices = demand
                .future_prices
                .iter()
                .map(|contract| FuturePriceMark {
                    contract: contract.clone(),
                    price,
                    observed,
                })
                .collect();
        }
        Ok(data)
    }
}

/// `market()` fetching from `desk`.
fn sourced(desk: &Arc<MarkDesk>) -> MarketContext {
    market().with_data_source(Some(DataSource::new(desk.clone())))
}

#[test]
fn an_equity_option_demands_its_spot_and_no_longer_lists_it_out_of_scope() {
    let demand = market().demand(&book(vec![equity_option()])).unwrap();
    assert_eq!(demand.equity_spots, vec![ACME.to_owned()]);
    assert!(demand.future_prices.is_empty());
    assert!(demand.asks());
    assert!(
        !demand
            .out_of_scope
            .iter()
            .any(|label| label.contains("spot")),
        "{:?}",
        demand.out_of_scope
    );
    // Its vol surface is still an input no source serves.
    assert!(
        demand.out_of_scope.contains(&format!("equity-vol({ACME})")),
        "{:?}",
        demand.out_of_scope
    );
}

#[test]
fn a_held_mark_is_not_demanded() {
    let holding = market()
        .with_equity_spot(ACME, 100.0)
        .unwrap()
        .with_future_price(zn(), 111.0)
        .unwrap();
    let demand = holding
        .demand(&book(vec![equity_option(), future_option()]))
        .unwrap();
    assert!(demand.equity_spots.is_empty(), "{:?}", demand.equity_spots);
    assert!(
        demand.future_prices.is_empty(),
        "{:?}",
        demand.future_prices
    );
}

#[test]
fn a_future_option_demands_its_futures_price() {
    let demand = market().demand(&book(vec![future_option()])).unwrap();
    assert_eq!(demand.future_prices, vec![zn()]);
    assert!(demand.equity_spots.is_empty());
    assert!(
        !demand
            .out_of_scope
            .iter()
            .any(|label| label.contains("future-price")),
        "{:?}",
        demand.out_of_scope
    );
}

#[test]
fn market_data_defaults_its_marks_to_empty() {
    let data = MarketData {
        strips: vec![strip("USD-SOFR-OIS", 0.04)],
        ..MarketData::default()
    };
    assert!(data.equity_spots.is_empty() && data.future_prices.is_empty());
    // A source that answers neither still builds a market for a book that
    // reads neither.
    let usd = book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]);
    let demand = market().demand(&usd).unwrap();
    let built = market().with_market_data(&demand, &data).unwrap();
    usd.npv_on(&built).unwrap();
}

#[test]
fn a_missing_mark_is_a_gap_named_with_every_other() {
    let mut desk = MarkDesk::full();
    desk.spot = None;
    desk.desk.strips.clear();
    let desk = Arc::new(desk);
    let err = sourced(&desk)
        .fetch(&book(vec![equity_option(), future_option()]))
        .unwrap_err();
    let SnapshotError::Gaps(gaps) = &err else {
        panic!("{err}")
    };
    assert!(gaps.contains(&Gap::EquitySpot(ACME.to_owned())), "{err}");
    assert!(!gaps.contains(&Gap::FuturePrice(zn())), "{err}");
    assert!(
        gaps.iter()
            .any(|g| matches!(g, Gap::Strip(k) if k.template == "USD-SOFR-OIS")),
        "{err}"
    );
    assert!(err.to_string().contains("equity_spot ACME"), "{err}");
}

#[test]
fn a_mark_stamped_after_the_market_is_refused_naming_it_and_both_dates() {
    let mut desk = MarkDesk::full();
    desk.spot = Some((123.0, d(2026, 10, 5)));
    let desk = Arc::new(desk);
    let err = sourced(&desk)
        .fetch(&book(vec![equity_option()]))
        .unwrap_err();
    assert!(matches!(err, SnapshotError::FromTheFuture { .. }), "{err}");
    let message = err.to_string();
    for part in ["equity_spot ACME", "2026-10-05", "2026-10-02"] {
        assert!(message.contains(part), "{part} missing from {message}");
    }

    let mut desk = MarkDesk::full();
    desk.price = Some((111.25, d(2026, 10, 5)));
    let desk = Arc::new(desk);
    let err = sourced(&desk)
        .fetch(&book(vec![future_option()]))
        .unwrap_err();
    assert!(
        err.to_string().contains("future_price CBOT-ZN-2027-03"),
        "{err}"
    );
}

#[test]
fn a_top_up_adds_its_marks_to_the_fetched_record() {
    let desk = Arc::new(MarkDesk::full());
    let first = sourced(&desk).fetch(&book(vec![equity_option()])).unwrap();
    let record = first.fetched().unwrap();
    assert_eq!(record.equity_spots.len(), 1);
    assert!(record.future_prices.is_empty());

    let second = first.fetch(&book(vec![future_option()])).unwrap();
    let record = second.fetched().unwrap();
    assert_eq!(
        record.equity_spots,
        vec![EquitySpotMark {
            name: ACME.to_owned(),
            price: 123.0,
            observed: as_of(),
        }]
    );
    assert_eq!(
        record.future_prices,
        vec![FuturePriceMark {
            contract: zn(),
            price: 111.25,
            observed: as_of(),
        }]
    );
    // The top-up asked for the price alone: the curve and the spot were held.
    let asked = desk.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert!(asked[1].strips.is_empty() && asked[1].equity_spots.is_empty());
    assert_eq!(asked[1].future_prices, vec![zn()]);
}

#[test]
fn a_fetched_mark_is_the_markets_own() {
    let desk = Arc::new(MarkDesk::full());
    let receiver = sourced(&desk);
    let built = receiver
        .fetch(&book(vec![equity_option(), future_option()]))
        .unwrap();
    assert_eq!(built.equity_spot(ACME), Some(123.0));
    assert!(built.has(helixrs::MarketKind::EquitySpot, ACME));
    assert_eq!(built.future_price(&zn()), Some(111.25));
    assert!(built.has(helixrs::MarketKind::FuturePrice, "CBOT-ZN-2027-03"));
    // Installed with the curves, in one call, the receiver left alone.
    assert!(built.has(helixrs::MarketKind::Discount, "USD"));
    assert_eq!(desk.calls(), 1);
    assert_eq!(receiver.equity_spot(ACME), None);
}

#[test]
fn a_mark_that_is_no_price_is_malformed_not_installed() {
    let mut desk = MarkDesk::full();
    desk.spot = Some((-1.0, as_of()));
    let desk = Arc::new(desk);
    let err = sourced(&desk)
        .fetch(&book(vec![equity_option()]))
        .unwrap_err();
    assert!(matches!(err, SnapshotError::Malformed(_)), "{err}");
    assert!(err.to_string().contains("equity_spot ACME"), "{err}");
}

#[test]
fn a_books_fetch_reports_an_answered_and_a_missing_mark() {
    let mut desk = MarkDesk::full();
    desk.price = None;
    let desk = Arc::new(desk);
    let mut trades = book(vec![equity_option(), future_option()]).attach_market(sourced(&desk));
    let err = trades.fetch_market_data(as_of()).unwrap_err();
    assert!(
        matches!(&err, SnapshotError::Gaps(g) if g == &vec![Gap::FuturePrice(zn())]),
        "{err}"
    );
    let rows = &trades.last_fetch().rows;
    assert!(
        rows.contains(&("equity_spot", ACME.to_owned(), "answered", String::new())),
        "{rows:?}"
    );
    assert!(
        rows.contains(&(
            "future_price",
            "CBOT-ZN-2027-03".to_owned(),
            "missing",
            String::new()
        )),
        "{rows:?}"
    );

    // Answered in full, the book keeps the market and both rows are answered.
    let desk = Arc::new(MarkDesk::full());
    let mut trades = book(vec![equity_option(), future_option()]).attach_market(sourced(&desk));
    trades.fetch_market_data(as_of()).unwrap();
    assert_eq!(
        trades.market_context().unwrap().equity_spot(ACME),
        Some(123.0)
    );
    assert!(
        trades
            .last_fetch()
            .rows
            .iter()
            .filter(|r| r.0 == "equity_spot" || r.0 == "future_price")
            .all(|r| r.2 == "answered")
    );
}

// --- The keys a market is fetched by ---------------------------------------------

#[test]
fn every_fetchable_row_of_contents_parses_back_to_its_key() {
    let desk = Arc::new(MarkDesk::full());
    let built = sourced(&desk)
        .fetch(&usd_eur_swap_book())
        .unwrap()
        .fetch(&book(vec![equity_option(), future_option()]))
        .unwrap();
    let mut seen: Vec<&str> = Vec::new();
    for (kind, key) in built.contents() {
        if !MarketKey::KINDS.contains(&kind) {
            continue;
        }
        let parsed = MarketKey::parse(kind, &key).unwrap_or_else(|e| panic!("{kind} {key}: {e}"));
        assert_eq!((parsed.kind(), parsed.key()), (kind, key));
        if !seen.contains(&kind) {
            seen.push(kind);
        }
    }
    seen.sort_unstable();
    // The security and bond-quote kinds are held to the same rule in
    // `bond_quotes.rs`, on a market that holds a security, the credit kind in
    // `credit_quotes.rs`, on a market that fetched a credit curve, and the
    // FX vol kind in `fx_vol_quotes.rs`, on a market that fetched a surface.
    let mut kinds: Vec<&str> = MarketKey::KINDS
        .into_iter()
        .filter(|kind| !matches!(*kind, "security" | "bond_quote" | "credit" | "fx_vol"))
        .collect();
    kinds.sort_unstable();
    assert_eq!(seen, kinds, "contents() printed every fetchable kind");

    assert_eq!(
        MarketKey::parse("fixing", "USD-SOFR@2026-10-01").unwrap(),
        MarketKey::Fixing {
            series: "USD-SOFR".to_owned(),
            date: d(2026, 10, 1),
        }
    );
    assert_eq!(
        MarketKey::parse("fx", "EUR/USD").unwrap(),
        MarketKey::Fx(CurrencyPair::new(ccy("EUR"), ccy("USD")))
    );
    assert_eq!(
        MarketKey::parse("future_price", "CBOT-ZN-2027-03").unwrap(),
        MarketKey::FuturePrice(zn())
    );
}

#[test]
fn a_key_demands_what_a_book_reading_it_would() {
    let m = market();
    let discount = m.demand_of(&[("discount", "USD")]).unwrap();
    assert_eq!(discount.keys, vec![key("USD")]);
    let templates: Vec<&str> = discount
        .strips
        .iter()
        .map(|k| k.template.as_str())
        .collect();
    assert_eq!(templates, vec!["USD-SOFR-OIS"]);
    assert_eq!(discount.as_of, as_of());
    assert_eq!(discount.reporting, None);

    let projection = m.demand_of(&[("projection", "EUR-EURIBOR-3M")]).unwrap();
    let templates: Vec<&str> = projection
        .strips
        .iter()
        .map(|k| k.template.as_str())
        .collect();
    assert_eq!(templates, vec!["EUR-ESTR-OIS", "EUR-EURIBOR-3M-IRS"]);

    let fx = m.demand_of(&[("fx", "USD/EUR")]).unwrap();
    assert_eq!(fx.fx, vec![CurrencyPair::new(ccy("EUR"), ccy("USD"))]);

    let fixing = m.demand_of(&[("fixing", "USD-SOFR@2026-10-01")]).unwrap();
    assert_eq!(
        fixing.fixings,
        vec![("USD-SOFR".to_owned(), d(2026, 10, 1))]
    );

    let marks = m
        .demand_of(&[("equity_spot", ACME), ("future_price", "CBOT-ZN-2027-03")])
        .unwrap();
    assert_eq!(marks.equity_spots, vec![ACME.to_owned()]);
    assert_eq!(marks.future_prices, vec![zn()]);
    assert!(marks.strips.is_empty() && marks.out_of_scope.is_empty());

    // A curve no recipe builds is listed, as for a book.
    let unbuilt = m.demand_of(&[("projection", "EUR-EURIBOR-6M")]).unwrap();
    assert_eq!(
        unbuilt.unresolved[0].curve,
        CurveId::Projection("EUR-EURIBOR-6M".to_owned())
    );
}

#[test]
fn a_held_key_is_not_asked_again() {
    let holding = market()
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("EUR"), ccy("USD")), 1.10)]).unwrap(),
        )
        .with_equity_spot(ACME, 100.0)
        .unwrap()
        .with_fixings(
            FixingStore::from_observations(&[("USD-SOFR", d(2026, 10, 1), 0.043)]).unwrap(),
        );
    let keys = [
        ("fx", "EUR/USD"),
        ("fx", "USD/EUR"),
        ("equity_spot", ACME),
        ("fixing", "USD-SOFR@2026-10-01"),
        ("future_price", "CBOT-ZN-2027-03"),
    ];
    let demand = holding.demand_of(&keys).unwrap();
    assert!(demand.fx.is_empty() && demand.equity_spots.is_empty());
    assert!(demand.fixings.is_empty());
    assert_eq!(demand.future_prices, vec![zn()]);

    // And so the source is never asked for it.
    let desk = Arc::new(MarkDesk::full());
    let built = holding
        .with_data_source(Some(DataSource::new(desk.clone())))
        .fetch_keys(&keys)
        .unwrap();
    let asked = desk.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].fx.is_empty() && asked[0].equity_spots.is_empty());
    assert_eq!(built.equity_spot(ACME), Some(100.0));
    assert_eq!(built.future_price(&zn()), Some(111.25));
}

#[test]
fn a_kind_no_source_serves_is_refused_by_name_before_any_call() {
    let err = market()
        .demand_of(&[("discount", "USD"), ("swaption_vol", "USD")])
        .unwrap_err();
    assert_eq!(
        err,
        MarketKeyError::Unsupported {
            kind: "swaption_vol".to_owned()
        }
    );
    let message = err.to_string();
    assert!(
        message.contains("swaption_vol") && message.contains("equity_spot"),
        "{message}"
    );

    let desk = Arc::new(MarkDesk::full());
    let err = sourced(&desk)
        .fetch_keys(&[("discount", "USD"), ("repo", "ACME")])
        .unwrap_err();
    assert!(
        matches!(&err, SnapshotError::Key(MarketKeyError::Unsupported { kind }) if kind == "repo"),
        "{err}"
    );
    assert_eq!(desk.calls(), 0);

    // A key its kind does not spell is refused the same way.
    for (kind, bad) in [
        ("fixing", "USD-SOFR"),
        ("fixing", "USD-SOFR@yesterday"),
        ("fx", "EURO"),
        ("future_price", "ZN"),
        ("equity_spot", ""),
    ] {
        assert!(
            matches!(
                MarketKey::parse(kind, bad),
                Err(MarketKeyError::Malformed { kind: k, .. }) if k == kind
            ),
            "{kind} {bad}"
        );
    }
}

// --- A market's own fetch ----------------------------------------------------------

#[test]
fn a_market_fetches_what_a_book_needs_in_one_call() {
    let desk = Arc::new(MarkDesk::full());
    let receiver = sourced(&desk);
    let before = receiver.contents();
    let trades = usd_eur_swap_book();
    let built = receiver.fetch(&trades).unwrap();
    assert_eq!(desk.calls(), 1);
    assert_eq!(receiver.contents(), before, "the receiver is unchanged");
    assert!(receiver.fetched().is_none());
    trades.npv_on(&built).unwrap();

    // Nothing is missing now: no call, and the market comes back as it is.
    let again = built.fetch(&trades).unwrap();
    assert_eq!(desk.calls(), 1);
    assert_eq!(again.contents(), built.contents());
    assert_eq!(again.fetched(), built.fetched());
}

#[test]
fn a_market_fetch_equals_a_books_fetch() {
    let trades = usd_eur_swap_book();
    let by_market = sourced(&Arc::new(MarkDesk::full())).fetch(&trades).unwrap();
    let by_book = market()
        .fetch_for(&trades, DataSource::new(Arc::new(Desk::full())))
        .unwrap();
    assert_eq!(by_market.contents(), by_book.contents());
    assert_eq!(
        trades.npv_on(&by_market).unwrap(),
        trades.npv_on(&by_book).unwrap()
    );
}

#[test]
fn keys_are_fetched_with_no_book() {
    let desk = Arc::new(MarkDesk::full());
    let receiver = sourced(&desk);
    let built = receiver
        .fetch_keys(&[("discount", "USD"), ("fx", "EUR/USD")])
        .unwrap();
    assert_eq!(desk.calls(), 1);
    assert!(built.has(helixrs::MarketKind::Discount, "USD"));
    assert!(built.has(helixrs::MarketKind::Fx, "EUR/USD"));
    assert!(receiver.contents().is_empty());

    let again = built
        .fetch_keys(&[("discount", "USD"), ("fx", "EUR/USD")])
        .unwrap();
    assert_eq!(desk.calls(), 1);
    assert_eq!(again.contents(), built.contents());
}

#[test]
fn a_market_fetch_asks_the_source_for_its_recipes_first() {
    // On the shipped USD recipe the demand names more than swaps; the desk's
    // recipe asks for swaps alone, and the desk publishes swaps alone.
    let recipes = Arc::new(DeskRecipes::usd_swaps_only());
    let source =
        |desk: &Arc<Desk>| Some(DataSource::new(desk.clone()).with_recipes(recipes.clone()));
    let usd = book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]);
    let desk = Arc::new(Desk::full());
    let built = MarketContext::new(as_of())
        .with_data_source(source(&desk))
        .fetch(&usd)
        .unwrap();
    assert_eq!(
        built.try_recipe(&key("USD")).unwrap(),
        recipes.spec.to_recipe().unwrap()
    );
    usd.npv_on(&built).unwrap();

    let desk = Arc::new(Desk::full());
    let keyed = MarketContext::new(as_of())
        .with_data_source(source(&desk))
        .fetch_keys(&[("discount", "USD")])
        .unwrap();
    assert!(keyed.has(helixrs::MarketKind::Discount, "USD"));
    assert_eq!(desk.calls.load(Ordering::SeqCst), 1);
    let asked = recipes.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|ask| ask.keys == vec![key("USD")]));
}

#[test]
fn a_market_fetch_names_every_gap_and_builds_nothing() {
    // The source answers the strips only: the fixing and the spot are gaps.
    let mut desk = MarkDesk::full();
    desk.desk.fixing_level = None;
    desk.desk.fx.clear();
    let desk = Arc::new(desk);
    let err = sourced(&desk).fetch(&usd_eur_swap_book()).unwrap_err();
    let SnapshotError::Gaps(gaps) = &err else {
        panic!("{err}")
    };
    assert!(
        gaps.iter().any(|g| matches!(g, Gap::Fixing { .. })),
        "{err}"
    );
    assert!(gaps.iter().any(|g| matches!(g, Gap::Fx(_))), "{err}");
    assert!(!gaps.iter().any(|g| matches!(g, Gap::Strip(_))), "{err}");
    assert_eq!(desk.calls(), 1);
}

#[test]
fn a_market_with_no_source_reports_every_demanded_input_as_a_gap() {
    let offline = market().with_data_source(None);
    let trades = book(vec![
        swap("USD-SOFR-OIS", d(2026, 6, 1), 0.041),
        swap("EUR-ESTR-OIS", as_of(), 0.022),
        equity_option(),
        future_option(),
    ])
    .reporting_in(ccy("USD"));
    let demand = offline.demand(&trades).unwrap();
    let demanded = demand.strips.len()
        + demand.fixings.len()
        + demand.fx.len()
        + demand.equity_spots.len()
        + demand.future_prices.len();
    assert!(demand.strips.len() >= 2 && !demand.fixings.is_empty());
    let err = offline.fetch(&trades).unwrap_err();
    let SnapshotError::Gaps(gaps) = &err else {
        panic!("{err}")
    };
    assert_eq!(gaps.len(), demanded, "{err}");

    let keys = [
        ("discount", "USD"),
        ("fx", "EUR/USD"),
        ("equity_spot", ACME),
    ];
    let err = offline.fetch_keys(&keys).unwrap_err();
    let SnapshotError::Gaps(gaps) = &err else {
        panic!("{err}")
    };
    assert_eq!(gaps.len(), 3, "{err}");
}

#[test]
fn a_raising_source_is_a_source_error_from_both_market_verbs() {
    let down = market().with_data_source(Some(DataSource::new(Arc::new(Down))));
    for err in [
        down.fetch(&usd_eur_swap_book()).unwrap_err(),
        down.fetch_keys(&[("discount", "USD"), ("equity_spot", ACME)])
            .unwrap_err(),
    ] {
        assert!(
            matches!(
                &err,
                SnapshotError::Source(SourceError::Source { source, .. }) if source == "Down"
            ),
            "{err}"
        );
        assert!(err.to_string().contains("503"), "{err}");
    }
}

// --- The reporting currency's curve ---------------------------------------------

/// The swaps-only recipes with GBP beside them: one strip builds each curve.
fn reporting_market() -> MarketContext {
    let mut recipes = swaps_only_recipes();
    recipes
        .insert(key("GBP"), swaps_only("GBP", "GBP-SONIA-OIS", "SONIA"))
        .unwrap();
    MarketContext::new(as_of()).with_recipes(recipes)
}

/// `desk` publishing the GBP strip and the GBP/USD spot as well.
fn with_gbp(mut desk: Desk) -> Desk {
    desk.strips.push(strip("GBP-SONIA-OIS", 0.035));
    desk.fx.push(FxSpot {
        pair: CurrencyPair::new(ccy("GBP"), ccy("USD")),
        rate: 1.25,
        observed: as_of(),
    });
    desk
}

fn gbp_book() -> Book {
    book(vec![swap("GBP-SONIA-OIS", as_of(), 0.03)])
}

fn names_key(demand: &Demand, code: &str) -> bool {
    demand.keys.contains(&key(code)) || demand.strips.iter().any(|s| s.key == key(code))
}

#[test]
fn a_book_reporting_in_a_currency_it_holds_no_trade_in_is_valued_from_one_fetch() {
    let desk = Arc::new(with_gbp(Desk::full()));
    let in_usd = gbp_book().reporting_in(ccy("USD"));
    let built = reporting_market()
        .fetch_for(&in_usd, DataSource::new(desk.clone()))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(desk.calls.load(Ordering::SeqCst), 1);
    assert!(built.curve(&CurveId::Discount(key("USD"))).is_some());

    // The GBP value at today's rate: the quoted spot carried back from its
    // settlement on the two curves, so near the quote and not equal to it.
    let today = built
        .fx_rate_today_under(CurrencyPair::new(ccy("GBP"), ccy("USD")), ccy("GBP"))
        .unwrap();
    assert!(
        (today / 1.25 - 1.0).abs() < 1e-3 && today != 1.25,
        "{today}"
    );
    let value = in_usd.npv_on(&built).unwrap_or_else(|e| panic!("{e}"));
    let local = gbp_book().npv_on(&built).unwrap();
    assert!(local.abs() > 1.0, "{local}");
    assert!(
        (value - local * today).abs() < 1e-9 * local.abs(),
        "{value} {local}"
    );
}

#[test]
fn the_demand_names_the_reporting_currencys_curve() {
    let bare = reporting_market();
    let demand = bare.demand(&gbp_book().reporting_in(ccy("USD"))).unwrap();
    assert_eq!(demand.keys, vec![key("GBP"), key("USD")]);
    let usd: Vec<&str> = demand
        .strips
        .iter()
        .filter(|s| s.key == key("USD"))
        .map(|s| s.template.as_str())
        .collect();
    assert_eq!(usd, ["USD-SOFR-OIS"], "the templates the USD recipe names");
    assert_eq!(demand.fx, vec![CurrencyPair::new(ccy("GBP"), ccy("USD"))]);
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);
}

#[test]
fn a_held_reporting_curve_is_not_demanded() {
    let held = reporting_market()
        .with_recipe_quotes(key("USD"), &sheet_of(&strip("USD-SOFR-OIS", 0.04)))
        .unwrap();
    let demand = held.demand(&gbp_book().reporting_in(ccy("USD"))).unwrap();
    assert!(!names_key(&demand, "USD"), "{:?}", demand.keys);
    assert_eq!(demand.keys, vec![key("GBP")]);
}

#[test]
fn a_reporting_curve_held_under_the_trades_collateral_is_enough() {
    let flat = Arc::new(
        helixrs::Curve::flat(as_of(), 0.04, helixrs::DayCountFraction::Act365Fixed).unwrap(),
    );
    let under_gbp =
        reporting_market().with_discount(CollateralSpec::under_csa(ccy("USD"), ccy("GBP")), flat);
    let in_usd = gbp_book().reporting_in(ccy("USD"));
    let demand = under_gbp.demand(&in_usd).unwrap();
    assert!(!names_key(&demand, "USD"), "{:?}", demand.keys);

    let desk = Arc::new(with_gbp(Desk::full()));
    let built = under_gbp
        .fetch_for(&in_usd, DataSource::new(desk.clone()))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(built.curve(&CurveId::Discount(key("USD"))).is_none());
    let value = in_usd.npv_on(&built).unwrap_or_else(|e| panic!("{e}"));
    assert!(value.is_finite() && value != 0.0, "{value}");
}

#[test]
fn a_book_reporting_in_its_own_currency_demands_nothing_more() {
    for trades in [gbp_book(), gbp_book().reporting_in(ccy("GBP"))] {
        let demand = reporting_market().demand(&trades).unwrap();
        assert_eq!(demand.keys, vec![key("GBP")]);
        assert!(demand.strips.iter().all(|s| s.key == key("GBP")));
        assert!(demand.fx.is_empty(), "{:?}", demand.fx);
    }
}

#[test]
fn a_trade_under_a_third_currencys_collateral_demands_the_reporting_currencys_own_curve() {
    // A USD swap under a EUR CSA, reported in GBP: three currencies, and the
    // conversion reads GBP on its own collateral, never GBP under EUR.
    let under_eur = template("USD-SOFR-OIS")
        .unwrap()
        .swap(as_of())
        .unwrap()
        .with_fixed_rate(0.04)
        .with_counterparty(&Counterparty::new(
            "MEGABANK",
            CsaSpec::on("EUR-ESTR").unwrap(),
        ))
        .build()
        .unwrap();
    let in_gbp = book(vec![under_eur]).reporting_in(ccy("GBP"));
    let demand = reporting_market().demand(&in_gbp).unwrap();
    assert!(demand.keys.contains(&key("GBP")), "{:?}", demand.keys);
    assert!(!names_key(&demand, "GBP-CSA-EUR"), "{:?}", demand.keys);
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);

    let desk = Arc::new(with_gbp(full_desk()));
    let built = reporting_market()
        .fetch_for(&in_gbp, DataSource::new(desk.clone()))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(desk.calls.load(Ordering::SeqCst), 1);
    let value = in_gbp.npv_on(&built).unwrap_or_else(|e| panic!("{e}"));
    assert!(value.is_finite() && value != 0.0, "{value}");
}

#[test]
fn a_reporting_currency_no_recipe_builds_is_named_before_anything_is_valued() {
    // A currency the shipped recipes do not build a curve for.
    let orphan = ccy("ISK");
    let bare = reporting_market();
    assert!(bare.try_recipe(&CollateralSpec::Currency(orphan)).is_none());
    let in_isk = gbp_book().reporting_in(orphan);
    let demand = bare.demand(&in_isk).unwrap();
    let listed = demand
        .unresolved
        .iter()
        .find(|u| u.curve == CurveId::Discount(CollateralSpec::Currency(orphan)))
        .unwrap_or_else(|| panic!("{:?}", demand.unresolved));
    assert!(!listed.reason.is_empty());

    let desk = Arc::new(with_gbp(Desk::full()));
    let err = bare
        .fetch_for(&in_isk, DataSource::new(desk.clone()))
        .unwrap_err();
    assert!(err.to_string().contains("discount(ISK)"), "{err}");
}

// --- A future's convexity adjustment in a source's answer ------------------------

fn futures_and_swaps_recipes() -> CurveRecipes {
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert(
            key("USD"),
            CurveRecipe::new("USD")
                .with_futures("USD-SOFR-3M-FUT")
                .unwrap()
                .with_par_swaps("USD-SOFR-OIS")
                .unwrap()
                .with_telescoping("SOFR"),
        )
        .unwrap();
    recipes
}

fn contract(code: &str) -> Locator {
    Locator::Contract(code.to_owned())
}

const SEP27: (f64, f64) = (96.00, 0.000_05);
const DEC27: (f64, f64) = (95.95, 0.000_10);

fn futures_strip(convexity: Vec<(Locator, f64)>) -> StripQuotes {
    StripQuotes {
        template: "USD-SOFR-3M-FUT".to_owned(),
        observed: as_of(),
        entries: vec![(contract("SEP27"), SEP27.0), (contract("DEC27"), DEC27.0)],
        convexity,
    }
}

fn long_swaps() -> StripQuotes {
    StripQuotes {
        template: "USD-SOFR-OIS".to_owned(),
        observed: as_of(),
        entries: vec![
            (Locator::Tenor("4Y".parse::<Period>().unwrap()), 0.0425),
            (Locator::Tenor("10Y".parse::<Period>().unwrap()), 0.0470),
        ],
        convexity: Vec::new(),
    }
}

fn futures_desk(futures: StripQuotes) -> DataSource {
    DataSource::new(Arc::new(Desk {
        strips: vec![futures, long_swaps()],
        fixing_level: None,
        fx: Vec::new(),
        calls: AtomicUsize::new(0),
    }))
}

fn futures_receiver() -> MarketContext {
    MarketContext::new(as_of()).with_recipes(futures_and_swaps_recipes())
}

fn usd_factors(market: &MarketContext) -> Vec<f64> {
    let (curve, _) = market
        .curve(&CurveId::Discount(key("USD")))
        .expect("the USD discount");
    let view = curve.view::<f64>();
    [
        d(2027, 9, 15),
        d(2027, 12, 15),
        d(2028, 3, 15),
        d(2030, 10, 6),
    ]
    .iter()
    .map(|day| helixrs::YieldCurve::discount(&view, *day).unwrap())
    .collect()
}

/// The sheet that states what `futures` and the swap strip state.
fn sheet_with(adjusted: bool) -> QuoteSheet {
    let mut sheet = QuoteSheet::new();
    for (code, (price, convexity)) in [("SEP27", SEP27), ("DEC27", DEC27)] {
        if adjusted {
            sheet.push_with_convexity("USD-SOFR-3M-FUT", contract(code), price, convexity);
        } else {
            sheet.push("USD-SOFR-3M-FUT", contract(code), price);
        }
    }
    for (l, v) in &long_swaps().entries {
        sheet.push("USD-SOFR-OIS", l.clone(), *v);
    }
    sheet
}

#[test]
fn a_futures_strip_with_adjustments_builds_the_sheets_market() {
    let trade = book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]);
    let adjustments = vec![(contract("SEP27"), SEP27.1), (contract("DEC27"), DEC27.1)];
    let snapped = futures_receiver()
        .fetch_for(&trade, futures_desk(futures_strip(adjustments)))
        .unwrap();
    let by_hand = futures_receiver()
        .with_recipe_quotes(key("USD"), &sheet_with(true))
        .unwrap();
    assert_eq!(usd_factors(&snapped), usd_factors(&by_hand));

    // An answer stating no adjustment is read as it was: the plain sheet.
    let plain = futures_receiver()
        .fetch_for(&trade, futures_desk(futures_strip(Vec::new())))
        .unwrap();
    let plain_by_hand = futures_receiver()
        .with_recipe_quotes(key("USD"), &sheet_with(false))
        .unwrap();
    assert_eq!(usd_factors(&plain), usd_factors(&plain_by_hand));
    assert_ne!(usd_factors(&plain), usd_factors(&snapped));
}

#[test]
fn an_adjustment_with_no_quote_under_it_is_refused() {
    let trade = book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]);
    let err = futures_receiver()
        .fetch_for(
            &trade,
            futures_desk(futures_strip(vec![(contract("MAR28"), 0.0001)])),
        )
        .expect_err("MAR28 is not quoted");
    assert!(matches!(err, SnapshotError::Calibration { .. }), "{err}");
    assert!(err.to_string().contains("MAR28"), "{err}");
}

#[cfg(feature = "serde")]
#[test]
fn a_saved_market_keeps_the_adjustments_it_was_answered_with() {
    let trade = book(vec![swap("USD-SOFR-OIS", as_of(), 0.04)]);
    let adjustments = vec![(contract("SEP27"), SEP27.1), (contract("DEC27"), DEC27.1)];
    let built = futures_receiver()
        .fetch_for(&trade, futures_desk(futures_strip(adjustments.clone())))
        .unwrap();
    let bytes = helixrs::persist::to_bytes(&built).expect("a market saves");
    let back: MarketContext = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    let futures = back
        .fetched()
        .expect("the record")
        .strips
        .iter()
        .find(|s| s.template == "USD-SOFR-3M-FUT")
        .expect("the futures strip")
        .clone();
    assert_eq!(futures.convexity, adjustments);
    assert_eq!(usd_factors(&back), usd_factors(&built));
}
