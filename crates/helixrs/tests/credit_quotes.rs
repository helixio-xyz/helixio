//! Credit curves through the data-source port: a demand names them, a source
//! answers a ladder of CDS quotes, and a fetch builds and pins the survival
//! curve — as a hand calibration would.
//!
//! The sovereign and index family names are public market names; the quotes and
//! every other figure here are made up, not a market record.

use crate::common::d;
use std::sync::Arc;

use helixrs::DataSource;
use helixrs::statics::imm::cds_standard_maturity;
use helixrs::statics::templates::credit::{cds_standard, cdx_na_hy, cdx_na_ig};
use helixrs::{
    AnyInstrument, Book, CalibrationOptions, CollateralSpec, CreditCurveId, CreditDefaultSwap,
    CreditQuoteKind, CreditQuotes, Curve, CurveId, CurveRecipe, CurveRecipes, DayCountFraction,
    Demand, Gap, IndexCreditDefaultSwap, Locator, MarketContext, MarketData, MarketDataSource,
    MarketKey, Period, PiecewiseDiscount, Scenario, Selector, Shift, SnapshotError, SourceError,
    StripQuotes, Trade, npv,
};
use jiff::civil::Date;

const TURKEY: &str = "TURKEY/SeniorUnSec/CR14/USD";
const CDX_45: &str = "CDX.NA.IG.45v1";
const NOTIONAL: f64 = 10_000_000.0;
const RECOVERY: f64 = 0.25;
const SPREADS: [(&str, f64); 6] = [
    ("1Y", 0.0090),
    ("2Y", 0.0128),
    ("3Y", 0.0167),
    ("5Y", 0.0237),
    ("7Y", 0.0281),
    ("10Y", 0.0319),
];

fn as_of() -> Date {
    d(2026, 10, 2)
}

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().unwrap()
}

fn key(code: &str) -> CollateralSpec {
    code.parse().unwrap()
}

fn cid(spelled: &str) -> CreditCurveId {
    spelled.parse().unwrap()
}

fn tenor(spelled: &str) -> Period {
    spelled.parse().unwrap()
}

fn years(spelled: &str) -> u32 {
    spelled.trim_end_matches('Y').parse().unwrap()
}

/// The standard contract on `credit` at `tenor_years`, at `coupon`.
fn cds(credit: &str, tenor_years: u32, coupon: f64) -> CreditDefaultSwap {
    CreditDefaultSwap::standard(
        &cds_standard(),
        as_of(),
        cid(credit),
        ccy("USD"),
        cds_standard_maturity(as_of(), format!("{tenor_years}Y").parse().expect("a tenor"))
            .expect("a standard maturity"),
        NOTIONAL,
    )
    .with_coupon(coupon)
    .build()
    .expect("a standard contract")
}

fn index(series: u32, tenor_years: u32) -> IndexCreditDefaultSwap {
    IndexCreditDefaultSwap::standard(&cdx_na_ig(), as_of(), series, tenor_years, NOTIONAL, true)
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

fn turkey_book() -> Book {
    book(vec![AnyInstrument::Cds(cds(TURKEY, 5, 0.01))])
}

fn recipes() -> CurveRecipes {
    let mut recipes = CurveRecipes::with_defaults();
    for (currency, ois, label) in [
        ("USD", "USD-SOFR-OIS", "SOFR"),
        ("EUR", "EUR-ESTR-OIS", "ESTR"),
    ] {
        recipes
            .insert(
                key(currency),
                CurveRecipe::new(currency)
                    .with_par_swaps(ois)
                    .unwrap()
                    .with_telescoping(label),
            )
            .unwrap();
    }
    recipes
}

fn market() -> MarketContext {
    MarketContext::new(as_of()).with_recipes(recipes())
}

fn strip(template: &str, level: f64) -> StripQuotes {
    StripQuotes {
        template: template.to_owned(),
        observed: as_of(),
        entries: ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]
            .iter()
            .enumerate()
            .map(|(i, t)| {
                (
                    Locator::Tenor(tenor(t)),
                    level + 0.0005 * f64::from(u32::try_from(i).unwrap()),
                )
            })
            .collect(),
        convexity: Vec::new(),
    }
}

fn spread_ladder(credit: &str) -> CreditQuotes {
    CreditQuotes {
        credit: cid(credit),
        observed: as_of(),
        recovery: RECOVERY,
        coupon: None,
        entries: SPREADS
            .iter()
            .map(|(t, q)| (tenor(t), *q, CreditQuoteKind::Spread))
            .collect(),
    }
}

/// A desk publishing two OIS strips and whatever credit ladders it is given;
/// it answers only what a demand asks.
struct Desk {
    credit: Vec<CreditQuotes>,
}

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, _: Date) -> Result<MarketData, SourceError> {
        Ok(MarketData {
            strips: [strip("USD-SOFR-OIS", 0.040), strip("EUR-ESTR-OIS", 0.022)]
                .into_iter()
                .filter(|s| demand.strips.iter().any(|k| k.template == s.template))
                .collect(),
            credit: self
                .credit
                .iter()
                .filter(|q| demand.credit.contains(&q.credit))
                .cloned()
                .collect(),
            ..MarketData::default()
        })
    }
}

fn sourced(credit: Vec<CreditQuotes>) -> MarketContext {
    market().with_data_source(Some(DataSource::new(Arc::new(Desk { credit }))))
}

fn value(market: &MarketContext, instrument: &AnyInstrument) -> f64 {
    npv(market, std::slice::from_ref(instrument)).unwrap()
}

fn flat(rate: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2030, 1, 1), d(2045, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of(), date);
            (date, (-rate * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(as_of(), &pillars).unwrap(),
    ))
}

// --- The demand ------------------------------------------------------------------

#[test]
fn a_single_name_swap_demands_its_curve_and_not_its_recovery_as_out_of_scope() {
    let demand = market().demand(&turkey_book()).unwrap();
    assert_eq!(demand.credit, vec![cid(TURKEY)]);
    assert!(
        !demand
            .out_of_scope
            .iter()
            .any(|label| label.contains("TURKEY")),
        "{:?}",
        demand.out_of_scope
    );
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);
    assert!(demand.asks());
}

#[test]
fn an_index_swap_demands_its_series() {
    let demand = market()
        .demand(&book(vec![AnyInstrument::IndexCds(Box::new(index(45, 5)))]))
        .unwrap();
    assert_eq!(demand.credit, vec![cid(CDX_45)]);
    assert_eq!(demand.keys, vec![key("USD")], "the family's currency");
}

#[test]
fn a_held_credit_curve_is_not_demanded_and_its_recovery_stays_as_it_was() {
    let built = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap();
    let demand = built.demand(&turkey_book()).unwrap();
    assert!(demand.credit.is_empty());
    assert!(!demand.asks());
}

#[test]
fn the_curves_currency_is_demanded_for_a_swap_collateralised_elsewhere() {
    // A USD swap under EUR collateral discounts on USD-CSA-EUR, held here, so
    // the USD curve is demanded only because the quotes are solved on it.
    let mut trade = cds(TURKEY, 5, 0.01);
    trade.collateral = CollateralSpec::under_csa(ccy("USD"), ccy("EUR"));
    let trades = book(vec![AnyInstrument::Cds(trade)]);
    let under_eur = market().with_discount(key("USD-CSA-EUR"), flat(0.03));
    let demand = under_eur.demand(&trades).unwrap();
    assert_eq!(demand.credit, vec![cid(TURKEY)]);
    assert_eq!(demand.keys, vec![key("USD")]);
    assert_eq!(
        demand
            .strips
            .iter()
            .map(|s| (s.key.clone(), s.template.as_str()))
            .collect::<Vec<_>>(),
        vec![(key("USD"), "USD-SOFR-OIS")]
    );

    // Holding the USD curve too, only the ladder is left to ask for.
    let holding = under_eur.with_discount(key("USD"), flat(0.04));
    let demand = holding.demand(&trades).unwrap();
    assert_eq!(demand.credit, vec![cid(TURKEY)]);
    assert!(demand.keys.is_empty() && demand.strips.is_empty());
}

#[test]
fn an_index_family_with_no_standard_contract_is_unresolved_not_demanded() {
    let unknown = cid("CDX.EM.45v1");
    let demand = market().demand_of(&[("credit", "CDX.EM.45v1")]).unwrap();
    assert!(demand.credit.is_empty());
    assert_eq!(demand.unresolved.len(), 1);
    assert_eq!(demand.unresolved[0].curve, CurveId::Credit(unknown));
}

// --- The answer ------------------------------------------------------------------

fn refused(quotes: CreditQuotes) -> String {
    let err = sourced(vec![quotes]).fetch(&turkey_book()).unwrap_err();
    assert!(
        matches!(
            err,
            SnapshotError::Malformed(_) | SnapshotError::FromTheFuture { .. }
        ),
        "{err}"
    );
    err.to_string()
}

#[test]
fn a_malformed_ladder_is_refused_naming_the_curve() {
    let upfronts = CreditQuotes {
        entries: vec![(tenor("5Y"), 0.06, CreditQuoteKind::Upfront)],
        ..spread_ladder(TURKEY)
    };
    let message = refused(upfronts);
    assert!(
        message.contains(TURKEY) && message.contains("running coupon"),
        "{message}"
    );

    let quoted = CreditQuotes {
        entries: vec![(tenor("5Y"), 0.0237, CreditQuoteKind::Quoted)],
        ..spread_ladder(TURKEY)
    };
    let message = refused(quoted);
    assert!(
        message.contains(TURKEY)
            && message.contains("quoted spread")
            && message.contains("running coupon"),
        "{message}"
    );

    let mut unordered = spread_ladder(TURKEY);
    unordered.entries.swap(1, 2);
    let message = refused(unordered);
    assert!(
        message.contains(TURKEY) && message.contains("increasing"),
        "{message}"
    );

    for recovery in [1.0, -0.1, f64::NAN] {
        let message = refused(CreditQuotes {
            recovery,
            ..spread_ladder(TURKEY)
        });
        assert!(
            message.contains(TURKEY) && message.contains("recovery"),
            "{message}"
        );
    }

    let weekly = CreditQuotes {
        entries: vec![(tenor("2W"), 0.01, CreditQuoteKind::Spread)],
        ..spread_ladder(TURKEY)
    };
    let message = refused(weekly);
    assert!(
        message.contains(TURKEY) && message.contains("whole months"),
        "{message}"
    );

    let message = refused(CreditQuotes {
        observed: d(2026, 10, 5),
        ..spread_ladder(TURKEY)
    });
    assert!(
        message.contains(TURKEY)
            && message.contains("2026-10-05")
            && message.contains("2026-10-02"),
        "{message}"
    );
}

#[test]
fn an_unanswered_curve_is_a_gap_naming_its_identity() {
    let source = sourced(Vec::new());
    let err = source.fetch(&turkey_book()).unwrap_err();
    assert!(
        matches!(&err, SnapshotError::Gaps(g) if g == &vec![Gap::Credit(cid(TURKEY))]),
        "{err}"
    );
    assert!(
        err.to_string().contains(&format!("credit {TURKEY}")),
        "{err}"
    );

    // An empty ladder is absent, as an empty strip is.
    let empty = CreditQuotes {
        entries: Vec::new(),
        ..spread_ladder(TURKEY)
    };
    let err = sourced(vec![empty]).fetch(&turkey_book()).unwrap_err();
    assert!(
        matches!(&err, SnapshotError::Gaps(g) if g.len() == 1),
        "{err}"
    );
}

#[test]
fn the_report_and_an_explicit_key_carry_the_credit_family() {
    let built = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap();
    let rows = &built.last_fetch().rows;
    assert!(
        rows.contains(&("credit", TURKEY.to_owned(), "answered", String::new())),
        "{rows:?}"
    );

    let key = MarketKey::parse("credit", TURKEY).unwrap();
    assert_eq!((key.kind(), key.key()), ("credit", TURKEY.to_owned()));
    assert!(
        MarketKey::parse("credit", "TURKEY").is_err(),
        "a bare entity"
    );

    let keyed = sourced(vec![spread_ladder(TURKEY)])
        .fetch_keys(&[("credit", TURKEY)])
        .unwrap();
    assert!(keyed.credit_curve(&cid(TURKEY)).is_ok());
    assert!(keyed.contents().contains(&("credit", TURKEY.to_owned())));
}

// --- The build -------------------------------------------------------------------

#[test]
fn a_fetched_spread_curve_reprices_its_quotes_and_values_the_book() {
    let built = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap();
    for (t, spread) in SPREADS {
        let at_par = value(&built, &AnyInstrument::Cds(cds(TURKEY, years(t), spread)));
        assert!(at_par.abs() < 1e-6 * NOTIONAL, "{t}: {at_par}");
    }
    let (_, recovery) = built.credit_curve(&cid(TURKEY)).unwrap();
    assert_eq!(recovery, Some(RECOVERY));
    // Protection bought at 100bp where the market pays 237bp is in the money.
    let held = turkey_book().npv_on(&built).unwrap();
    assert!(held > 0.0, "{held}");
}

#[test]
fn a_fetched_upfront_curve_reprices_its_upfronts() {
    // The upfronts the spread curve implies at a 100bp coupon, answered back.
    let by_spread = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap();
    let upfront_of = |market: &MarketContext, years: u32| {
        let contract = cds(TURKEY, years, 0.01);
        let bare = value(market, &AnyInstrument::Cds(contract.clone()));
        let paid = value(market, &AnyInstrument::Cds(contract.with_upfront(1.0)));
        bare / (bare - paid)
    };
    let upfronts: Vec<(Period, f64, CreditQuoteKind)> = SPREADS
        .iter()
        .map(|(t, _)| {
            (
                tenor(t),
                upfront_of(&by_spread, years(t)),
                CreditQuoteKind::Upfront,
            )
        })
        .collect();
    assert!(
        upfronts[3].1 > 0.0,
        "the buyer pays to buy 237bp protection at 100bp"
    );
    let ladder = CreditQuotes {
        coupon: Some(0.01),
        entries: upfronts.clone(),
        ..spread_ladder(TURKEY)
    };
    let built = sourced(vec![ladder]).fetch(&turkey_book()).unwrap();
    for (t, upfront, _) in &upfronts {
        let years = years(&t.to_string());
        let settled = cds(TURKEY, years, 0.01).with_upfront(*upfront);
        let residual = value(&built, &AnyInstrument::Cds(settled));
        assert!(residual.abs() < 1e-6 * NOTIONAL, "{t}: {residual}");
        assert!((upfront_of(&built, years) - upfront).abs() < 1e-9, "{t}");
    }
    // The same curve either way: the two ladders are one market.
    let (a, _) = by_spread.credit_curve(&cid(TURKEY)).unwrap();
    let (b, _) = built.credit_curve(&cid(TURKEY)).unwrap();
    for (x, y) in a.parameters().iter().zip(b.parameters()) {
        assert!((x - y).abs() < 1e-9, "{x} vs {y}");
    }
}

#[test]
fn a_quote_scenario_re_solves_a_fetched_curve_as_a_hand_built_one() {
    let built = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap();
    let refit = built
        .survival_refit(&cid(TURKEY))
        .expect("pinned with its ladder");
    assert_eq!(
        refit.quotes(),
        SPREADS.iter().map(|(_, q)| *q).collect::<Vec<_>>()
    );
    let scenario = Scenario::new("wider").with(
        Selector::credit_quotes(cid(TURKEY)),
        Shift::Parallel(0.0010),
    );
    let shocked = built.under(&scenario).expect("re-solves");
    let mut moved = spread_ladder(TURKEY);
    for entry in &mut moved.entries {
        entry.1 += 0.0010;
    }
    let by_fetch = sourced(vec![moved]).fetch(&turkey_book()).unwrap();
    let (a, _) = shocked.credit_curve(&cid(TURKEY)).unwrap();
    let (b, _) = by_fetch.credit_curve(&cid(TURKEY)).unwrap();
    assert_eq!(a.parameters(), b.parameters());
    assert!(turkey_book().npv_on(&shocked).unwrap() > turkey_book().npv_on(&built).unwrap());
}

#[test]
fn an_index_curve_is_built_on_its_own_series() {
    // Series 45 is off the run on the market's date: series 47 rolled in
    // September 2026.
    assert_eq!(cdx_na_ig().on_the_run(as_of()), 47);
    let ladder = CreditQuotes {
        credit: cid(CDX_45),
        observed: as_of(),
        recovery: 0.40,
        coupon: Some(0.01),
        entries: vec![
            (tenor("3Y"), -0.012, CreditQuoteKind::Upfront),
            (tenor("5Y"), -0.018, CreditQuoteKind::Upfront),
        ],
    };
    let trades = book(vec![AnyInstrument::IndexCds(Box::new(index(45, 5)))]);
    let built = sourced(vec![ladder]).fetch(&trades).unwrap();
    let refit = built
        .survival_refit(&cid(CDX_45))
        .expect("pinned with its ladder");
    let pillars: Vec<Date> = refit
        .calibration_instruments
        .iter()
        .map(|r| r.pillar)
        .collect();
    assert_eq!(
        pillars,
        vec![d(2028, 12, 20), d(2030, 12, 20)],
        "series 45's own dates"
    );
    assert_eq!(pillars[1], index(45, 5).cds.maturity());
    // The five-year contract carries the answered upfront: the buyer is paid.
    let settled = index(45, 5).with_upfront(-0.018);
    let residual = value(&built, &AnyInstrument::IndexCds(Box::new(settled)));
    assert!(residual.abs() < 1e-6 * NOTIONAL, "{residual}");
    trades.npv_on(&built).unwrap();
}

#[test]
fn a_ladder_that_does_not_solve_fails_naming_the_curve() {
    // 500bp to one year and 10bp to two implies a negative hazard between.
    let inverted = CreditQuotes {
        entries: vec![
            (tenor("1Y"), 0.0500, CreditQuoteKind::Spread),
            (tenor("2Y"), 0.0010, CreditQuoteKind::Spread),
        ],
        ..spread_ladder(TURKEY)
    };
    let err = sourced(vec![inverted]).fetch(&turkey_book()).unwrap_err();
    assert!(
        matches!(&err, SnapshotError::Credit { credit, .. } if credit == &cid(TURKEY)),
        "{err}"
    );
    assert!(err.to_string().contains(TURKEY), "{err}");
}

#[test]
fn an_index_tenor_that_has_matured_is_malformed_not_a_panic() {
    let stale = CreditQuotes {
        credit: cid("CDX.NA.IG.39v1"),
        observed: as_of(),
        recovery: 0.40,
        coupon: Some(0.01),
        entries: vec![(tenor("3Y"), 0.0, CreditQuoteKind::Upfront)],
    };
    let err = sourced(vec![stale])
        .fetch_keys(&[("credit", "CDX.NA.IG.39v1")])
        .unwrap_err();
    assert!(
        matches!(&err, SnapshotError::Malformed(m) if m.contains("CDX.NA.IG.39v1") && m.contains("matured")),
        "{err}"
    );
}

/// A source that serves its own USD recipe, and counts what it was asked.
struct RecipeDesk {
    asked: std::sync::Mutex<Vec<CollateralSpec>>,
}

impl helixrs::RecipeSource for RecipeDesk {
    fn recipes(&self, ask: &helixrs::RecipeAsk) -> Result<Vec<helixrs::RecipeSpec>, SourceError> {
        self.asked.lock().unwrap().extend(ask.keys.iter().cloned());
        Ok(Vec::new())
    }
}

#[test]
fn a_recipe_source_is_asked_about_the_curves_currency() {
    let ask = |fetch: &dyn Fn(&MarketContext) -> Result<MarketContext, SnapshotError>| {
        let recipes = Arc::new(RecipeDesk {
            asked: std::sync::Mutex::new(Vec::new()),
        });
        let desk = Arc::new(Desk {
            credit: vec![spread_ladder(TURKEY)],
        });
        let source = DataSource::new(desk).with_recipes(recipes.clone());
        // No recipe of the caller's: a key the caller sets is never asked.
        // The shipped recipe's strips go unanswered, which is not the point.
        let bare = MarketContext::new(as_of()).with_data_source(Some(source));
        let _gaps = fetch(&bare);
        recipes.asked.lock().unwrap().clone()
    };
    // By key, where no discount key is named beside the credit curve.
    assert_eq!(
        ask(&|m| m.fetch_keys(&[("credit", TURKEY)])),
        vec![key("USD")]
    );
    // By book, where the trade discounts under another collateral.
    let mut trade = cds(TURKEY, 5, 0.01);
    trade.collateral = CollateralSpec::under_csa(ccy("USD"), ccy("EUR"));
    let trades = book(vec![AnyInstrument::Cds(trade)]);
    let asked = ask(&|m| {
        m.clone()
            .with_discount(key("USD-CSA-EUR"), flat(0.03))
            .fetch(&trades)
    });
    assert!(asked.contains(&key("USD")), "{asked:?}");
}

// --- Saved state -------------------------------------------------------------------

#[cfg(feature = "serde")]
#[test]
fn a_fetched_credit_curve_survives_a_save_and_load() {
    let built = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap()
        .with_data_source(None);
    let bytes = helixrs::persist::to_bytes(&built).expect("a market saves");
    let back: MarketContext = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    assert_eq!(
        back.fetched().expect("the record").credit,
        vec![spread_ladder(TURKEY)]
    );
    let (curve, recovery) = back.credit_curve(&cid(TURKEY)).unwrap();
    let (was, _) = built.credit_curve(&cid(TURKEY)).unwrap();
    assert_eq!(curve.parameters(), was.parameters());
    assert_eq!(recovery, Some(RECOVERY));
    assert_eq!(
        turkey_book().npv_on(&back).unwrap(),
        turkey_book().npv_on(&built).unwrap()
    );
    let scenario = Scenario::new("wider").with(
        Selector::credit_quotes(cid(TURKEY)),
        Shift::Parallel(0.0010),
    );
    back.under(&scenario)
        .expect("the loaded curve still re-solves");
}

#[cfg(feature = "serde")]
#[test]
fn a_curve_fetched_from_quoted_spreads_survives_a_save_and_load() {
    let ladder = quoted_ladder(TURKEY, 0.01);
    let built = sourced(vec![ladder.clone()])
        .fetch(&turkey_book())
        .unwrap()
        .with_data_source(None);
    let bytes = helixrs::persist::to_bytes(&built).expect("a market saves");
    let back: MarketContext = helixrs::persist::from_bytes(&bytes).expect("and reads back");
    // What was fetched is kept as it was answered: quoted spreads.
    assert_eq!(back.fetched().expect("the record").credit, vec![ladder]);
    let (curve, _) = back.credit_curve(&cid(TURKEY)).unwrap();
    let (was, _) = built.credit_curve(&cid(TURKEY)).unwrap();
    assert_eq!(curve.parameters(), was.parameters());
    assert_eq!(
        turkey_book().npv_on(&back).unwrap(),
        turkey_book().npv_on(&built).unwrap()
    );
}

// --- Quoted spreads --------------------------------------------------------------

/// Turkey's ladder as quoted spreads against `coupon`.
fn quoted_ladder(credit: &str, coupon: f64) -> CreditQuotes {
    CreditQuotes {
        coupon: Some(coupon),
        entries: SPREADS
            .iter()
            .map(|(t, q)| (tenor(t), *q, CreditQuoteKind::Quoted))
            .collect(),
        ..spread_ladder(credit)
    }
}

/// The upfront, as a fraction of notional on the buyer's side, at which
/// `contract` is worth nothing on `market`: its value is linear in the
/// upfront, so none paid and the whole notional paid fix it.
fn upfront_on(market: &MarketContext, contract: &AnyInstrument) -> f64 {
    let paying_all = match contract.clone() {
        AnyInstrument::Cds(c) => AnyInstrument::Cds(c.with_upfront(1.0)),
        AnyInstrument::IndexCds(i) => AnyInstrument::IndexCds(Box::new((*i).with_upfront(1.0))),
        other => panic!("not a credit default swap: {other:?}"),
    };
    let bare = value(market, contract);
    bare / (bare - value(market, &paying_all))
}

/// What a quoted `spread` at `t` converts to for `contract`, by the public
/// route: the flat curve a one-tenor par ladder at that spread solves, and the
/// contract's upfront on it.
fn converted(
    like: &CreditQuotes,
    trades: &Book,
    t: &str,
    spread: f64,
    contract: &AnyInstrument,
) -> f64 {
    let single = CreditQuotes {
        coupon: None,
        entries: vec![(tenor(t), spread, CreditQuoteKind::Spread)],
        ..like.clone()
    };
    let flat = sourced(vec![single]).fetch(trades).unwrap();
    upfront_on(&flat, contract)
}

fn turkey(years: u32, coupon: f64) -> AnyInstrument {
    AnyInstrument::Cds(cds(TURKEY, years, coupon))
}

fn hazards(market: &MarketContext, credit: &str) -> Vec<f64> {
    let (curve, _) = market.credit_curve(&cid(credit)).unwrap();
    curve.parameters().to_vec()
}

#[test]
fn a_quoted_spread_at_the_coupon_means_no_upfront() {
    for coupon in [0.01, 0.05] {
        let ladder = CreditQuotes {
            coupon: Some(coupon),
            entries: vec![(tenor("5Y"), coupon, CreditQuoteKind::Quoted)],
            ..spread_ladder(TURKEY)
        };
        let built = sourced(vec![ladder]).fetch(&turkey_book()).unwrap();
        let upfront = upfront_on(&built, &turkey(5, coupon));
        assert!(upfront.abs() < 1e-9, "{coupon}: {upfront}");
    }
}

#[test]
fn a_single_quoted_spread_agrees_with_a_single_par_spread() {
    let one = |kind, coupon| CreditQuotes {
        coupon,
        entries: vec![(tenor("5Y"), 0.0237, kind)],
        ..spread_ladder(TURKEY)
    };
    let par = sourced(vec![one(CreditQuoteKind::Spread, None)])
        .fetch(&turkey_book())
        .unwrap();
    for coupon in [0.01, 0.05] {
        let quoted = sourced(vec![one(CreditQuoteKind::Quoted, Some(coupon))])
            .fetch(&turkey_book())
            .unwrap();
        for (a, b) in hazards(&par, TURKEY).iter().zip(hazards(&quoted, TURKEY)) {
            assert!((a - b).abs() < 1e-9, "{coupon}: {a} vs {b}");
        }
    }
}

#[test]
fn a_sloped_quoted_ladder_is_not_a_par_ladder() {
    let par = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap();
    let quoted = sourced(vec![quoted_ladder(TURKEY, 0.01)])
        .fetch(&turkey_book())
        .unwrap();
    let (a, b) = (hazards(&par, TURKEY), hazards(&quoted, TURKEY));
    // The first tenor is one quote either way; the rising ladder parts them.
    assert!((a[0] - b[0]).abs() < 1e-9, "{} vs {}", a[0], b[0]);
    assert!((a[5] - b[5]).abs() > 1e-5, "{} vs {}", a[5], b[5]);
    // Read as par, the ten-year quote is the contract's fair spread; read as
    // quoted it is not, by a basis point or more on this curve.
    let ten = AnyInstrument::Cds(cds(TURKEY, 10, 0.0319));
    assert!(value(&par, &ten).abs() < 1e-6 * NOTIONAL);
    assert!(value(&quoted, &ten).abs() > 1e-4 * NOTIONAL);
}

#[test]
fn the_coupon_matters_to_a_quoted_spread() {
    let mut curves = Vec::new();
    for coupon in [0.01, 0.05] {
        let ladder = quoted_ladder(TURKEY, coupon);
        let built = sourced(vec![ladder.clone()]).fetch(&turkey_book()).unwrap();
        // Each tenor's contract at the coupon has the upfront its quote
        // converts to on its own flat curve.
        for (t, spread) in SPREADS {
            let contract = turkey(years(t), coupon);
            let expected = converted(&ladder, &turkey_book(), t, spread, &contract);
            let got = upfront_on(&built, &contract);
            assert!(
                (got - expected).abs() < 1e-9,
                "{coupon} {t}: {got} vs {expected}"
            );
        }
        curves.push(hazards(&built, TURKEY));
    }
    assert!(
        (curves[0][5] - curves[1][5]).abs() > 1e-6,
        "{} vs {}",
        curves[0][5],
        curves[1][5]
    );
}

#[test]
fn a_quoted_ladder_is_pinned_as_upfronts() {
    let ladder = quoted_ladder(TURKEY, 0.01);
    let built = sourced(vec![ladder.clone()]).fetch(&turkey_book()).unwrap();
    let upfronts: Vec<f64> = SPREADS
        .iter()
        .map(|(t, spread)| converted(&ladder, &turkey_book(), t, *spread, &turkey(years(t), 0.01)))
        .collect();
    let refit = built
        .survival_refit(&cid(TURKEY))
        .expect("pinned with its ladder");
    for (pinned, upfront) in refit.quotes().iter().zip(&upfronts) {
        assert!((pinned - upfront).abs() < 1e-9, "{pinned} vs {upfront}");
    }
    assert!(
        upfronts[3] > 0.0,
        "237bp against a 100bp coupon: the buyer pays"
    );

    // A quote scenario moves those upfronts: a point of notional on each.
    let scenario =
        Scenario::new("dearer").with(Selector::credit_quotes(cid(TURKEY)), Shift::Parallel(0.01));
    let shocked = built.under(&scenario).expect("re-solves");
    let moved = CreditQuotes {
        entries: SPREADS
            .iter()
            .zip(&upfronts)
            .map(|((t, _), upfront)| (tenor(t), upfront + 0.01, CreditQuoteKind::Upfront))
            .collect(),
        ..ladder
    };
    let by_fetch = sourced(vec![moved]).fetch(&turkey_book()).unwrap();
    for (a, b) in hazards(&shocked, TURKEY)
        .iter()
        .zip(hazards(&by_fetch, TURKEY))
    {
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }
}

#[test]
fn an_index_series_is_fetched_from_quoted_spreads_at_500() {
    const HY_47: &str = "CDX.NA.HY.47v1";
    let contract = |tenor_years: u32| {
        AnyInstrument::IndexCds(Box::new(IndexCreditDefaultSwap::standard(
            &cdx_na_hy(),
            as_of(),
            47,
            tenor_years,
            NOTIONAL,
            true,
        )))
    };
    let ladder = CreditQuotes {
        credit: cid(HY_47),
        observed: as_of(),
        recovery: 0.30,
        coupon: Some(0.05),
        entries: vec![
            (tenor("3Y"), 0.0338, CreditQuoteKind::Quoted),
            (tenor("5Y"), 0.0363, CreditQuoteKind::Quoted),
        ],
    };
    let trades = book(vec![contract(5)]);
    let built = sourced(vec![ladder.clone()]).fetch(&trades).unwrap();
    let refit = built
        .survival_refit(&cid(HY_47))
        .expect("pinned with its ladder");
    let pillars: Vec<Date> = refit
        .calibration_instruments
        .iter()
        .map(|r| r.pillar)
        .collect();
    assert_eq!(pillars, vec![d(2029, 12, 20), d(2031, 12, 20)]);
    for (t, spread) in [("3Y", 0.0338), ("5Y", 0.0363)] {
        let expected = converted(&ladder, &trades, t, spread, &contract(years(t)));
        let got = upfront_on(&built, &contract(years(t)));
        assert!((got - expected).abs() < 1e-9, "{t}: {got} vs {expected}");
        assert!(
            got < 0.0,
            "{t}: quoted inside its 500bp coupon, the buyer is paid"
        );
    }
    trades.npv_on(&built).unwrap();
}

// --- A ladder stated directly ----------------------------------------------------

/// A market holding the USD discount curve a fetch builds and nothing else:
/// what a ladder stated directly is solved on, so the two can be compared.
fn usd_only() -> MarketContext {
    let fetched = sourced(vec![spread_ladder(TURKEY)])
        .fetch(&turkey_book())
        .unwrap();
    let (usd, _) = fetched
        .curve(&CurveId::Discount(key("USD")))
        .expect("the fetch built it");
    market().with_discount(key("USD"), usd)
}

fn options() -> CalibrationOptions {
    CalibrationOptions::default()
}

fn index_ladder() -> CreditQuotes {
    CreditQuotes {
        credit: cid(CDX_45),
        observed: as_of(),
        recovery: 0.40,
        coupon: Some(0.01),
        entries: vec![
            (tenor("3Y"), -0.012, CreditQuoteKind::Upfront),
            (tenor("5Y"), 0.0061, CreditQuoteKind::Quoted),
        ],
    }
}

#[test]
fn a_stated_ladder_gives_the_fetched_curve() {
    let upfronts = CreditQuotes {
        coupon: Some(0.01),
        entries: vec![
            (tenor("3Y"), 0.012, CreditQuoteKind::Upfront),
            (tenor("5Y"), 0.058, CreditQuoteKind::Upfront),
        ],
        ..spread_ladder(TURKEY)
    };
    for ladder in [
        spread_ladder(TURKEY),
        quoted_ladder(TURKEY, 0.01),
        quoted_ladder(TURKEY, 0.05),
        upfronts,
    ] {
        let fetched = sourced(vec![ladder.clone()]).fetch(&turkey_book()).unwrap();
        let stated = usd_only()
            .with_credit_quotes_using(&ladder, &options())
            .unwrap();
        let (a, b) = (hazards(&fetched, TURKEY), hazards(&stated, TURKEY));
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert!((x - y).abs() < 1e-9, "{x} vs {y}");
        }
        let (_, recovery) = stated.credit_curve(&cid(TURKEY)).unwrap();
        assert_eq!(recovery, Some(RECOVERY));
        // A book values on it, reading the stated recovery.
        let (on_stated, on_fetched) = (
            turkey_book().npv_on(&stated).unwrap(),
            turkey_book().npv_on(&fetched).unwrap(),
        );
        assert!((on_stated - on_fetched).abs() < 1e-6 * NOTIONAL);
    }

    // An index series, on its own contract.
    let trades = book(vec![AnyInstrument::IndexCds(Box::new(index(45, 5)))]);
    let fetched = sourced(vec![index_ladder()]).fetch(&trades).unwrap();
    let stated = usd_only()
        .with_credit_quotes_using(&index_ladder(), &options())
        .unwrap();
    for (x, y) in hazards(&fetched, CDX_45)
        .iter()
        .zip(hazards(&stated, CDX_45))
    {
        assert!((x - y).abs() < 1e-9, "{x} vs {y}");
    }
    let refit = stated.survival_refit(&cid(CDX_45)).expect("its ladder");
    let pillars: Vec<Date> = refit
        .calibration_instruments
        .iter()
        .map(|r| r.pillar)
        .collect();
    assert_eq!(pillars, vec![d(2028, 12, 20), d(2030, 12, 20)]);
}

#[test]
fn a_mixed_ladder_reprices_each_tenor_in_its_own_kind() {
    let base = usd_only();
    let ten_year = base
        .quoted_to_upfront_using(
            &cid(TURKEY),
            tenor("10Y"),
            0.0319,
            0.01,
            RECOVERY,
            &options(),
        )
        .unwrap();
    let ladder = CreditQuotes {
        coupon: Some(0.01),
        entries: vec![
            (tenor("1Y"), 0.0090, CreditQuoteKind::Spread),
            (tenor("5Y"), 0.0237, CreditQuoteKind::Quoted),
            (tenor("10Y"), ten_year, CreditQuoteKind::Upfront),
        ],
        ..spread_ladder(TURKEY)
    };
    let built = base.with_credit_quotes_using(&ladder, &options()).unwrap();
    // The par spread is the one-year contract's fair spread.
    assert!(value(&built, &turkey(1, 0.0090)).abs() < 1e-6 * NOTIONAL);
    // The quoted spread is the upfront it converts to.
    let five_year = base
        .quoted_to_upfront_using(
            &cid(TURKEY),
            tenor("5Y"),
            0.0237,
            0.01,
            RECOVERY,
            &options(),
        )
        .unwrap();
    assert!((upfront_on(&built, &turkey(5, 0.01)) - five_year).abs() < 1e-9);
    // The upfront is the ten-year contract's.
    assert!((upfront_on(&built, &turkey(10, 0.01)) - ten_year).abs() < 1e-9);
}

#[test]
fn a_stated_ladder_is_refused_as_a_fetched_one_is() {
    for kind in [CreditQuoteKind::Upfront, CreditQuoteKind::Quoted] {
        let ladder = CreditQuotes {
            entries: vec![(tenor("5Y"), 0.02, kind)],
            ..spread_ladder(TURKEY)
        };
        let stated = usd_only()
            .with_credit_quotes_using(&ladder, &options())
            .unwrap_err();
        assert!(matches!(stated, SnapshotError::Malformed(_)), "{stated}");
        // The same words a fetch of that ladder gives.
        assert_eq!(stated.to_string(), refused(ladder));
    }
    let mut unordered = spread_ladder(TURKEY);
    unordered.entries.swap(1, 2);
    let stated = usd_only()
        .with_credit_quotes_using(&unordered, &options())
        .unwrap_err();
    assert_eq!(stated.to_string(), refused(unordered));
}

#[test]
fn a_stated_ladder_needs_its_currencys_discount_curve() {
    let err = market()
        .with_credit_quotes_using(&spread_ladder(TURKEY), &options())
        .unwrap_err();
    let message = err.to_string();
    assert!(matches!(err, SnapshotError::Malformed(_)), "{message}");
    assert!(
        message.contains(TURKEY) && message.contains("USD discount curve"),
        "{message}"
    );
}

#[test]
fn a_quote_scenario_works_on_a_curve_built_directly() {
    let ladder = quoted_ladder(TURKEY, 0.01);
    let built = usd_only()
        .with_credit_quotes_using(&ladder, &options())
        .unwrap();
    let refit = built.survival_refit(&cid(TURKEY)).expect("its ladder");
    // A quoted entry is held as the upfront it converted to.
    let five_year = usd_only()
        .quoted_to_upfront_using(
            &cid(TURKEY),
            tenor("5Y"),
            0.0237,
            0.01,
            RECOVERY,
            &options(),
        )
        .unwrap();
    assert!((refit.quotes()[3] - five_year).abs() < 1e-9);
    let scenario =
        Scenario::new("dearer").with(Selector::credit_quotes(cid(TURKEY)), Shift::Parallel(0.01));
    let shocked = built.under(&scenario).expect("re-solves");
    assert!((upfront_on(&shocked, &turkey(5, 0.01)) - (five_year + 0.01)).abs() < 1e-9);
    assert!(turkey_book().npv_on(&shocked).unwrap() > turkey_book().npv_on(&built).unwrap());
}

#[test]
fn a_stated_ladder_replaces_a_held_curve() {
    let wide = quoted_ladder(TURKEY, 0.05);
    let first = usd_only()
        .with_credit_quotes_using(&spread_ladder(TURKEY), &options())
        .unwrap();
    let replaced = first.with_credit_quotes_using(&wide, &options()).unwrap();
    let alone = usd_only()
        .with_credit_quotes_using(&wide, &options())
        .unwrap();
    assert_eq!(hazards(&replaced, TURKEY), hazards(&alone, TURKEY));
    assert_ne!(hazards(&replaced, TURKEY), hazards(&first, TURKEY));
}

// --- Converting between a quoted spread and an upfront ----------------------------

#[test]
fn a_quoted_spread_and_an_upfront_convert_to_each_other() {
    let base = usd_only();
    for coupon in [0.01, 0.05] {
        // At the coupon there is nothing to pay.
        let none = base
            .quoted_to_upfront_using(
                &cid(TURKEY),
                tenor("5Y"),
                coupon,
                coupon,
                RECOVERY,
                &options(),
            )
            .unwrap();
        assert!(none.abs() < 1e-9, "{coupon}: {none}");
        for (t, spread) in SPREADS {
            let upfront = base
                .quoted_to_upfront_using(
                    &cid(TURKEY),
                    tenor(t),
                    spread,
                    coupon,
                    RECOVERY,
                    &options(),
                )
                .unwrap();
            // Above the coupon the buyer pays; below it the buyer is paid.
            assert_eq!(upfront > 0.0, spread > coupon, "{coupon} {t}: {upfront}");
            let back = base
                .upfront_to_quoted_using(
                    &cid(TURKEY),
                    tenor(t),
                    upfront,
                    coupon,
                    RECOVERY,
                    &options(),
                )
                .unwrap();
            assert!(
                (back - spread).abs() < 1e-9,
                "{coupon} {t}: {back} vs {spread}"
            );
        }
    }
    // The market holds what it held: a conversion pins nothing.
    assert!(base.credit_curve(&cid(TURKEY)).is_err());
}

#[test]
fn the_conversion_is_the_fetchs() {
    for coupon in [0.01, 0.05] {
        let ladder = CreditQuotes {
            coupon: Some(coupon),
            entries: vec![(tenor("5Y"), 0.0237, CreditQuoteKind::Quoted)],
            ..spread_ladder(TURKEY)
        };
        let fetched = sourced(vec![ladder]).fetch(&turkey_book()).unwrap();
        let converted = usd_only()
            .quoted_to_upfront_using(
                &cid(TURKEY),
                tenor("5Y"),
                0.0237,
                coupon,
                RECOVERY,
                &options(),
            )
            .unwrap();
        let on_curve = upfront_on(&fetched, &turkey(5, coupon));
        assert!(
            (on_curve - converted).abs() < 1e-9,
            "{coupon}: {on_curve} vs {converted}"
        );
    }
}

#[test]
fn an_index_series_converts_on_its_own_contract() {
    // Series 45 matures in December 2030 whatever is on the run.
    let base = usd_only();
    let credit = cid(CDX_45);
    let upfront = base
        .quoted_to_upfront_using(&credit, tenor("5Y"), 0.0061, 0.01, 0.40, &options())
        .unwrap();
    assert!(
        upfront < 0.0,
        "61bp against a 100bp coupon: the buyer is paid"
    );
    let built = base
        .with_credit_quotes_using(&index_ladder(), &options())
        .unwrap();
    let contract = AnyInstrument::IndexCds(Box::new(index(45, 5)));
    assert!((upfront_on(&built, &contract) - upfront).abs() < 1e-9);
    let back = base
        .upfront_to_quoted_using(&credit, tenor("5Y"), upfront, 0.01, 0.40, &options())
        .unwrap();
    assert!((back - 0.0061).abs() < 1e-9, "{back}");
    // An index is quoted at whole years.
    let err = base
        .quoted_to_upfront_using(&credit, tenor("18M"), 0.0061, 0.01, 0.40, &options())
        .unwrap_err();
    assert!(err.to_string().contains("whole years"), "{err}");
}

#[test]
fn a_conversion_refuses_what_is_not_a_quote() {
    let base = usd_only();
    for (spread, coupon, recovery, word) in [
        (f64::NAN, 0.01, RECOVERY, "quote"),
        (0.02, f64::INFINITY, RECOVERY, "coupon"),
        (0.02, 0.01, 1.0, "recovery"),
    ] {
        let err = base
            .quoted_to_upfront_using(
                &cid(TURKEY),
                tenor("5Y"),
                spread,
                coupon,
                recovery,
                &options(),
            )
            .unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains(TURKEY) && message.contains(word),
            "{message}"
        );
    }
    let err = market()
        .upfront_to_quoted_using(&cid(TURKEY), tenor("5Y"), 0.05, 0.01, RECOVERY, &options())
        .unwrap_err();
    assert!(err.to_string().contains("USD discount curve"), "{err}");
}

/// A snapshot of many names solves them on several threads and pins them in
/// the order they were answered: every curve, its recovery and the ladder it
/// was solved from are those of binding the ladders one at a time, to the
/// bit, whichever kind of quote a ladder holds.
#[test]
fn many_names_build_as_they_do_one_at_a_time() {
    let ladders: Vec<CreditQuotes> = (0..60)
        .map(|i| {
            let step = f64::from(u32::try_from(i).unwrap());
            let (kind, coupon) = match i % 3 {
                0 => (CreditQuoteKind::Spread, None),
                1 => (CreditQuoteKind::Quoted, Some(0.01)),
                _ => (CreditQuoteKind::Upfront, Some(0.01)),
            };
            CreditQuotes {
                credit: cid(&format!("NAME{i}/SeniorUnSec/CR14/USD")),
                coupon,
                entries: SPREADS
                    .iter()
                    .map(|(t, q)| {
                        let quote = if kind == CreditQuoteKind::Upfront {
                            0.002 * f64::from(years(t)) + 0.0002 * step
                        } else {
                            q + 0.0001 * step
                        };
                        (tenor(t), quote, kind)
                    })
                    .collect(),
                ..spread_ladder(TURKEY)
            }
        })
        .collect();
    let base = usd_only();
    let demand = base.demand(&Book::of(Vec::new())).unwrap();
    let data = MarketData {
        credit: ladders.clone(),
        ..MarketData::default()
    };
    let together = base.with_market_data(&demand, &data).unwrap();
    let in_turn = ladders.iter().fold(base, |market, ladder| {
        market.with_credit_quotes_using(ladder, &options()).unwrap()
    });
    let curves = together.credit_curves();
    assert_eq!(curves.len(), 60);
    assert_eq!(curves, in_turn.credit_curves());
    for ladder in &ladders {
        let id = CurveId::Credit(ladder.credit.clone());
        let ladder = |market: &MarketContext| {
            let provenance = market.provenance(&id).expect("a ladder");
            (
                provenance.entries().to_vec(),
                provenance.jacobian().to_vec(),
            )
        };
        assert_eq!(ladder(&together), ladder(&in_turn), "{id:?}");
    }
}

/// The plain forms are the `_using` forms on the default options: the same
/// pinned curve, the same upfront and the same quoted spread, to the bit.
#[test]
fn the_plain_credit_forms_are_the_default_options() {
    let ladder = spread_ladder(TURKEY);
    let plain = usd_only().with_credit_quotes(&ladder).unwrap();
    let stated = usd_only()
        .with_credit_quotes_using(&ladder, &CalibrationOptions::default())
        .unwrap();
    let (a, _) = plain.credit_curve(&cid(TURKEY)).unwrap();
    let (b, _) = stated.credit_curve(&cid(TURKEY)).unwrap();
    assert_eq!(a.parameters().len(), b.parameters().len());
    for (x, y) in a.parameters().iter().zip(b.parameters()) {
        assert_eq!(x.to_bits(), y.to_bits(), "{x} vs {y}");
    }

    let upfront = plain
        .quoted_to_upfront(&cid(TURKEY), tenor("5Y"), 0.0237, 0.01, RECOVERY)
        .unwrap();
    let upfront_stated = plain
        .quoted_to_upfront_using(
            &cid(TURKEY),
            tenor("5Y"),
            0.0237,
            0.01,
            RECOVERY,
            &CalibrationOptions::default(),
        )
        .unwrap();
    assert_eq!(upfront.to_bits(), upfront_stated.to_bits());

    let spread = plain
        .upfront_to_quoted(&cid(TURKEY), tenor("5Y"), upfront, 0.01, RECOVERY)
        .unwrap();
    let spread_stated = plain
        .upfront_to_quoted_using(
            &cid(TURKEY),
            tenor("5Y"),
            upfront,
            0.01,
            RECOVERY,
            &CalibrationOptions::default(),
        )
        .unwrap();
    assert_eq!(spread.to_bits(), spread_stated.to_bits());
    assert!((spread - 0.0237).abs() < 1e-9, "{spread}");
}
