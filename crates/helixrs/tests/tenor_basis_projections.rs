//! A recipe projecting an index off a tenor basis strip: 6M EURIBOR from the
//! 3M curve and the 3s6s basis, the way the market quotes it.
//!
//! The truth is a EUR market built from €STR, 3M and 6M EURIBOR par swaps.
//! The basis quotes are read off it, and the 6M curve is rebuilt from the 3M
//! swaps and those quotes alone.

use crate::common::d;
use std::collections::BTreeSet;
use std::sync::Arc;

use helixrs::products::tenor_basis_calibration_instrument;
use helixrs::statics::recipes::{BasisLegsReason, RecipeError, Role};
use helixrs::statics::templates::AnyTemplate;
use helixrs::statics::templates::registry::{lookup, quote_family};
use helixrs::{
    AnyInstrument, Book, CollateralSpec, CurveId, CurveRecipe, CurveRecipes, DataSource, Demand,
    Locator, MarketContext, MarketData, MarketDataSource, Period, ProjectionSpec, QuoteSheet,
    RecipeSpec, SourceError, StripQuotes, Trade, YieldCurve, template,
};
use jiff::civil::Date;

const THREE: &str = "EUR-EURIBOR-3M";
const SIX: &str = "EUR-EURIBOR-6M";
const MARKET_BASIS: &str = "EUR-EURIBOR-3M-6M-BASIS";
const SIX_LEG_BASIS: &str = "EUR-EURIBOR-6M-3M-BASIS";
const TENORS: [&str; 6] = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"];
const ESTR: [f64; 6] = [0.0215, 0.0222, 0.0230, 0.0245, 0.0270, 0.0290];
const EURIBOR_3M: [f64; 6] = [0.0240, 0.0248, 0.0256, 0.0270, 0.0294, 0.0312];
const EURIBOR_6M: [f64; 6] = [0.0249, 0.0257, 0.0265, 0.0278, 0.0299, 0.0310];
const NOTIONAL: f64 = 10_000_000.0;

fn as_of() -> Date {
    d(2026, 10, 2)
}

fn eur() -> CollateralSpec {
    "EUR".parse().unwrap()
}

fn tenor(t: &str) -> Period {
    t.parse().unwrap()
}

fn sheet(template: &str, quotes: &[f64]) -> QuoteSheet {
    TENORS
        .iter()
        .zip(quotes)
        .fold(QuoteSheet::new(), |s, (t, q)| {
            s.with(template, Locator::Tenor(tenor(t)), *q)
        })
}

fn merged(sheets: &[QuoteSheet]) -> QuoteSheet {
    sheets.iter().fold(QuoteSheet::new(), |out, s| {
        s.entries()
            .iter()
            .fold(out, |o, e| o.with(&e.template, e.locator.clone(), e.value))
    })
}

/// €STR par swaps, telescoping, with 3M EURIBOR off its swaps, labelled
/// `three`.
fn base_recipe(three: &str) -> CurveRecipe {
    CurveRecipe::new("EUR")
        .with_par_swaps("EUR-ESTR-OIS")
        .unwrap()
        .with_telescoping("ESTR")
        .with_own_strip(three, "EUR-EURIBOR-3M-IRS")
        .unwrap()
}

fn market_with(recipe: CurveRecipe) -> MarketContext {
    let mut recipes = CurveRecipes::with_defaults();
    recipes.insert(eur(), recipe).unwrap();
    MarketContext::new(as_of()).with_recipes(recipes)
}

fn swaps_sheet() -> QuoteSheet {
    merged(&[
        sheet("EUR-ESTR-OIS", &ESTR),
        sheet("EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
    ])
}

/// The truth: 6M EURIBOR off its own par swaps.
fn truth() -> MarketContext {
    let recipe = base_recipe(THREE)
        .with_own_strip(SIX, "EUR-EURIBOR-6M-IRS")
        .unwrap();
    market_with(recipe)
        .with_recipe_quotes(
            eur(),
            &merged(&[swaps_sheet(), sheet("EUR-EURIBOR-6M-IRS", &EURIBOR_6M)]),
        )
        .unwrap()
}

/// The fair spread of `code`'s basis swap at each tenor on `market`.
fn fair_spreads(code: &str, market: &MarketContext) -> Vec<f64> {
    let t = lookup(code).unwrap();
    TENORS
        .iter()
        .map(|tn| {
            tenor_basis_calibration_instrument(code, &t, as_of(), tenor(tn), 0.0, NOTIONAL)
                .unwrap()
                .instrument
                .par_spread(market)
                .unwrap()
        })
        .collect()
}

fn basis_recipe(code: &str) -> CurveRecipe {
    base_recipe(THREE).with_basis_strip(SIX, code).unwrap()
}

/// The market built with 6M EURIBOR off `code` at `quotes`.
fn basis_market(code: &str, quotes: &[f64]) -> MarketContext {
    market_with(basis_recipe(code))
        .with_recipe_quotes(eur(), &merged(&[swaps_sheet(), sheet(code, quotes)]))
        .unwrap()
}

fn projection(market: &MarketContext, index: &str) -> Arc<helixrs::Curve> {
    market
        .curve(&CurveId::Projection(index.to_owned()))
        .unwrap_or_else(|| panic!("{index} is pinned"))
        .0
}

fn df(curve: &helixrs::Curve, date: Date) -> f64 {
    curve.view::<f64>().discount(date).unwrap()
}

const DATES: [(i32, u32, u32); 5] = [
    (2027, 10, 6),
    (2028, 10, 6),
    (2031, 10, 6),
    (2036, 10, 6),
    (2056, 10, 6),
];

// --- the template -----------------------------------------------------------------

#[test]
fn the_market_quoted_3s6s_carries_its_spread_on_the_3m_leg() {
    let Some(AnyTemplate::TenorBasis(t)) = lookup(MARKET_BASIS) else {
        panic!("{MARKET_BASIS} is a tenor basis template");
    };
    assert_eq!(t.spread.index_code, THREE);
    assert_eq!(t.base.index_code, SIX);
    assert_eq!(quote_family(MARKET_BASIS), Ok("TenorBasis"));
    // The other 3s6s is unchanged: its spread is on the 6M leg.
    let Some(AnyTemplate::TenorBasis(other)) = lookup(SIX_LEG_BASIS) else {
        panic!("{SIX_LEG_BASIS} stays registered");
    };
    assert_eq!(other.spread.index_code, SIX);
    assert_eq!(other.base.index_code, THREE);
}

#[test]
fn its_quote_is_the_6m_less_the_3m_par_rate() {
    let truth = truth();
    let five = fair_spreads(MARKET_BASIS, &truth)[3];
    let difference = EURIBOR_6M[3] - EURIBOR_3M[3];
    assert!(five > 0.0, "{five}");
    assert!(
        (five - difference).abs() < 0.5e-4,
        "5Y basis {five} against the par rate difference {difference}"
    );
}

// --- the recipe -------------------------------------------------------------------

#[test]
fn a_6m_projection_is_solved_from_the_3m_curve_and_the_basis() {
    let truth = truth();
    let quotes = fair_spreads(MARKET_BASIS, &truth);
    let built = basis_market(MARKET_BASIS, &quotes);
    let six = projection(&built, SIX);
    // Every basis quote reprices on the curves built.
    let calibration_instruments = built
        .recipe_calibration_instruments(&eur(), &sheet(MARKET_BASIS, &quotes))
        .unwrap();
    for calibration_instrument in &calibration_instruments {
        assert_eq!(calibration_instrument.solves_index.as_deref(), Some(SIX));
        let fair = calibration_instrument
            .instrument
            .par_spread(&built)
            .unwrap();
        assert!(
            (fair - calibration_instrument.quote).abs() < 1e-10,
            "{}: {fair} against {}",
            calibration_instrument.pillar,
            calibration_instrument.quote
        );
    }
    // The 3M curve is the one its swaps solve, untouched by the basis.
    let three_alone = market_with(base_recipe(THREE))
        .with_recipe_quotes(eur(), &swaps_sheet())
        .unwrap();
    let (built3, alone3) = (projection(&built, THREE), projection(&three_alone, THREE));
    for (y, m, dd) in DATES {
        let date = d(y, m, dd);
        assert!(
            (df(&built3, date) - df(&alone3, date)).abs() < 1e-14,
            "{date}"
        );
        // The 6M curve sits near the truth's: the same forwards, other nodes.
        let truth6 = df(&projection(&truth, SIX), date);
        assert!((df(&six, date) - truth6).abs() < 1e-4, "{date}");
    }
}

#[test]
fn either_3s6s_template_gives_the_same_6m_curve() {
    let truth = truth();
    let quoted_on_3m = fair_spreads(MARKET_BASIS, &truth);
    let first = basis_market(MARKET_BASIS, &quoted_on_3m);
    // The same market restated on the 6M leg: each quote the spread that
    // makes that template's swap worth nothing on the first build's curves.
    let quoted_on_6m = fair_spreads(SIX_LEG_BASIS, &first);
    let second = basis_market(SIX_LEG_BASIS, &quoted_on_6m);
    let (a, b) = (projection(&first, SIX), projection(&second, SIX));
    for (y, m, dd) in DATES {
        let date = d(y, m, dd);
        assert!((df(&a, date) - df(&b, date)).abs() < 1e-9, "{date}");
    }
    // On the 6M-leg template the quotes are the 3M-leg ones' negatives, near
    // enough: the legs' annuities differ.
    for (on3, on6) in quoted_on_3m.iter().zip(&quoted_on_6m) {
        assert!((on3 + on6).abs() < 0.1e-4, "{on3} against {on6}");
    }
}

#[test]
fn the_basis_may_be_stated_before_the_curve_it_is_quoted_against() {
    let truth = truth();
    let quotes = fair_spreads(MARKET_BASIS, &truth);
    let first = CurveRecipe::new("EUR")
        .with_basis_strip(SIX, MARKET_BASIS)
        .unwrap()
        .with_par_swaps("EUR-ESTR-OIS")
        .unwrap()
        .with_telescoping("ESTR")
        .with_own_strip(THREE, "EUR-EURIBOR-3M-IRS")
        .unwrap();
    first.check_basis_projections().unwrap();
    let built = market_with(first)
        .with_recipe_quotes(
            eur(),
            &merged(&[swaps_sheet(), sheet(MARKET_BASIS, &quotes)]),
        )
        .unwrap();
    let reference = basis_market(MARKET_BASIS, &quotes);
    for (y, m, dd) in DATES {
        let date = d(y, m, dd);
        assert_eq!(
            df(&projection(&built, SIX), date),
            df(&projection(&reference, SIX), date)
        );
    }
}

#[test]
fn a_peer_labelled_by_name_is_projected_by_its_code() {
    // helixio's own EUR recipe labels its 3M projection `EURIBOR`.
    let recipe = base_recipe("EURIBOR")
        .with_basis_strip(SIX, MARKET_BASIS)
        .unwrap();
    recipe.check_basis_projections().unwrap();
    assert_eq!(
        recipe.basis_legs(SIX),
        Some((SIX.to_owned(), THREE.to_owned()))
    );
}

#[test]
fn a_spec_names_a_basis_as_it_names_a_swap_strip() {
    let mut spec = RecipeSpec::new(eur(), "EUR");
    spec.discount
        .push((Role::ParSwaps, "EUR-ESTR-OIS".to_owned()));
    spec.projection
        .insert("ESTR".to_owned(), ProjectionSpec::Telescoping);
    spec.projection.insert(
        THREE.to_owned(),
        ProjectionSpec::Strip("EUR-EURIBOR-3M-IRS".to_owned()),
    );
    spec.projection.insert(
        SIX.to_owned(),
        ProjectionSpec::Strip(MARKET_BASIS.to_owned()),
    );
    let recipe = spec.to_recipe().unwrap();
    assert_eq!(recipe.own_strip(SIX), Some(MARKET_BASIS));
    assert_eq!(RecipeSpec::of(eur(), &recipe), spec);
    // A basis is never a discount segment.
    let mut discount = RecipeSpec::new(eur(), "EUR");
    discount
        .discount
        .push((Role::TenorBasis, MARKET_BASIS.to_owned()));
    assert!(discount.to_recipe().is_err());
}

// --- refusals ---------------------------------------------------------------------

fn refusal(index: &str, recipe: CurveRecipe) -> String {
    let recipe = recipe.with_basis_strip(index, MARKET_BASIS).unwrap();
    let err = recipe.check_basis_projections().unwrap_err();
    // The binder refuses the same recipe, before any curve is solved.
    let bound = market_with(recipe)
        .with_recipe_quotes(eur(), &swaps_sheet())
        .unwrap_err()
        .to_string();
    let message = err.to_string();
    assert!(bound.contains(&message), "{bound}");
    message
}

#[test]
fn an_index_neither_leg_projects_is_refused() {
    let message = refusal("EUR-EURIBOR-1M", base_recipe(THREE));
    assert!(
        message.contains("the template's legs are EUR-EURIBOR-3M and EUR-EURIBOR-6M"),
        "{message}"
    );
}

#[test]
fn a_basis_whose_other_leg_is_not_projected_is_refused() {
    let swaps_only = CurveRecipe::new("EUR")
        .with_par_swaps("EUR-ESTR-OIS")
        .unwrap()
        .with_telescoping("ESTR");
    let message = refusal(SIX, swaps_only);
    assert!(
        message.contains("the basis is quoted against EUR-EURIBOR-3M"),
        "{message}"
    );
    let err = CurveRecipe::new("EUR")
        .with_basis_strip(SIX, MARKET_BASIS)
        .unwrap()
        .check_basis_projections()
        .unwrap_err();
    let RecipeError::BasisLegs { reason, .. } = err else {
        panic!("a basis-legs refusal: {err}");
    };
    assert!(matches!(*reason, BasisLegsReason::PeerNotProjected { .. }));
}

#[test]
fn a_label_both_legs_share_is_refused() {
    let message = refusal("EURIBOR", base_recipe(THREE));
    assert!(
        message.contains("name the projection by its index code"),
        "{message}"
    );
}

#[test]
fn a_template_of_another_family_is_still_refused_as_a_projection_strip() {
    for code in ["EUR-EURIBOR-3M-FRA", "EUR-ESTR-3M-FUT"] {
        assert!(matches!(
            CurveRecipe::new("EUR").with_own_strip(THREE, code),
            Err(RecipeError::Family { .. })
        ));
        assert!(matches!(
            CurveRecipe::new("EUR").with_basis_strip(THREE, code),
            Err(RecipeError::Family { .. })
        ));
    }
    // A swap strip is not a basis strip.
    assert!(
        CurveRecipe::new("EUR")
            .with_basis_strip(SIX, "EUR-EURIBOR-6M-IRS")
            .is_err()
    );
}

// --- the fetch --------------------------------------------------------------------

fn six_month_swap() -> AnyInstrument {
    template("EUR-EURIBOR-6M-IRS")
        .unwrap()
        .swap(as_of())
        .unwrap()
        .with_fixed_rate(0.027)
        .build()
        .unwrap()
}

fn book() -> Book {
    Book::of(vec![Trade::new("6M", six_month_swap(), 1.0)])
}

#[test]
fn a_6m_book_demands_the_basis_and_the_curve_it_is_quoted_against() {
    let demand = market_with(basis_recipe(MARKET_BASIS))
        .demand(&book())
        .unwrap();
    let templates: Vec<&str> = demand.strips.iter().map(|k| k.template.as_str()).collect();
    let distinct: BTreeSet<&str> = templates.iter().copied().collect();
    assert_eq!(templates.len(), distinct.len(), "{templates:?}");
    assert_eq!(
        distinct,
        BTreeSet::from(["EUR-ESTR-OIS", "EUR-EURIBOR-3M-IRS", MARKET_BASIS])
    );
    assert!(demand.unresolved.is_empty(), "{:?}", demand.unresolved);
}

/// A desk answering every strip it holds that a demand asks for.
struct Desk(Vec<StripQuotes>);

impl MarketDataSource for Desk {
    fn fetch(&self, demand: &Demand, _: Date) -> Result<MarketData, SourceError> {
        Ok(MarketData {
            strips: self
                .0
                .iter()
                .filter(|s| demand.strips.iter().any(|k| k.template == s.template))
                .cloned()
                .collect(),
            ..MarketData::default()
        })
    }
}

fn strip(template: &str, quotes: &[f64]) -> StripQuotes {
    StripQuotes {
        template: template.to_owned(),
        observed: as_of(),
        entries: TENORS
            .iter()
            .zip(quotes)
            .map(|(t, q)| (Locator::Tenor(tenor(t)), *q))
            .collect(),
        convexity: Vec::new(),
    }
}

#[test]
fn a_fetch_through_the_basis_values_a_6m_swap() {
    let quotes = fair_spreads(MARKET_BASIS, &truth());
    let desk = Desk(vec![
        strip("EUR-ESTR-OIS", &ESTR),
        strip("EUR-EURIBOR-3M-IRS", &EURIBOR_3M),
        strip(MARKET_BASIS, &quotes),
        // Held, but no recipe reads it: never asked for.
        strip("EUR-EURIBOR-6M-IRS", &EURIBOR_6M),
    ]);
    let mut b = book().attach_market(
        market_with(basis_recipe(MARKET_BASIS))
            .with_data_source(Some(DataSource::new(Arc::new(desk)))),
    );
    b.fetch_market_data(as_of()).unwrap();
    let market = b.market_context().unwrap().clone();
    let value = six_month_swap().npv(&market).unwrap();
    assert!(value.is_finite());
    // The recipe table lists the basis as the 6M projection's own strip.
    let table = market.recipes();
    let column = |name| match table.column(name) {
        Some(helixrs::Column::Text(v)) => v.clone(),
        _ => panic!("a text column {name}"),
    };
    let (curve, role, tmpl) = (column("curve"), column("role"), column("template"));
    assert!(
        (0..curve.len()).any(|i| curve[i] == format!("projection({SIX})")
            && role[i] == "own_strip"
            && tmpl[i] == MARKET_BASIS),
        "{curve:?} {role:?} {tmpl:?}"
    );
}
