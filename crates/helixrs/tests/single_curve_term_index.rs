//! A recipe whose discount is a term-index swap strip: one curve, discounting
//! the swaps that mark it and projecting their index.

use helixrs::statics::recipes::{CurveRecipe, CurveRecipes};
use helixrs::{
    Book, CollateralSpec, CurveId, Locator, MarketContext, Measure, Period, QuoteSheet, RiskAxis,
    Trade, npv, par_calibration_instruments,
};
use jiff::civil::Date;

fn date(y: i32, m: u32, d: u32) -> Date {
    helixrs::dates::from_ymd(y, m, d).expect("a real date")
}

fn key(ccy: &str) -> CollateralSpec {
    CollateralSpec::Currency(ccy.parse().expect("a currency"))
}

fn sheet(template: &str, pairs: &[(&str, f64)]) -> QuoteSheet {
    pairs.iter().fold(QuoteSheet::new(), |sheet, (t, q)| {
        sheet.with(
            template,
            Locator::Tenor(t.parse::<Period>().expect("a tenor")),
            *q,
        )
    })
}

const QUOTES: [(&str, f64); 4] = [
    ("2Y", 0.0238),
    ("5Y", 0.0258),
    ("10Y", 0.0272),
    ("20Y", 0.0280),
];

/// EUR remarked as a single-curve market: the 6M EURIBOR swaps are the
/// discount, and 6M EURIBOR reads the same curve.
fn single_curve() -> CurveRecipes {
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert(
            key("EUR"),
            CurveRecipe::new("EUR")
                .with_par_swaps("EUR-EURIBOR-6M-IRS")
                .expect("an IRS is a par swap")
                .with_telescoping("EUR-EURIBOR-6M"),
        )
        .expect("a recipe");
    recipes
}

fn market(valuation: Date) -> MarketContext {
    MarketContext::new(valuation)
        .with_recipes(single_curve())
        .with_recipe_quotes(key("EUR"), &sheet("EUR-EURIBOR-6M-IRS", &QUOTES))
        .expect("one strip builds the curve")
}

fn calibration_instruments(valuation: Date) -> Vec<helixrs::CalibrationInstrument> {
    let tenors: Vec<Period> = QUOTES.iter().map(|(t, _)| t.parse().unwrap()).collect();
    let rates: Vec<f64> = QUOTES.iter().map(|(_, q)| *q).collect();
    par_calibration_instruments(
        "EUR-EURIBOR-6M-IRS",
        valuation,
        &tenors,
        &rates,
        1_000_000.0,
    )
    .expect("calibration_instruments")
}

#[test]
fn one_term_index_strip_is_the_discount_and_the_projection() {
    let valuation = date(2026, 10, 1);
    let market = market(valuation);
    let mut contents = market.contents();
    contents.sort();
    assert_eq!(
        contents,
        vec![
            ("discount", "EUR".to_owned()),
            ("projection", "EUR-EURIBOR-6M".to_owned()),
        ]
    );
    let (disc, _) = market
        .curve(&CurveId::Discount(key("EUR")))
        .expect("pinned");
    let (proj, _) = market
        .curve(&CurveId::Projection("EUR-EURIBOR-6M".into()))
        .expect("pinned");
    assert!(std::sync::Arc::ptr_eq(&disc, &proj), "one curve, two roles");
    for calibration_instrument in &calibration_instruments(valuation) {
        let value = npv(
            &market,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .expect("prices");
        assert!(value.abs() < 1e-6, "{value}");
    }
}

#[test]
fn a_swap_on_the_strip_risks_its_own_pillar_and_no_other_curve() {
    let valuation = date(2026, 10, 1);
    let market = market(valuation);
    let five = calibration_instruments(valuation).remove(1);
    let book = Book::new().with(Trade::new("SWAP", five.instrument.clone(), 1.0));
    let rows = book
        .report_on(
            &market,
            &[Measure::par_ladder(RiskAxis::Rate).per_basis_point()],
        )
        .expect("reports");
    let labels: Vec<String> = rows.iter().map(|r| r.label.to_string()).collect();
    assert_eq!(
        labels,
        ["2Y", "5Y", "10Y", "20Y"],
        "the strip's pillars alone"
    );
    for row in &rows {
        if row.label.to_string() == "5Y" {
            assert!(row.value.abs() > 100.0, "{}", row.value);
        } else {
            assert!(row.value.abs() < 1e-6, "{}: {}", row.label, row.value);
        }
    }
}

#[test]
fn a_term_index_strip_off_the_discount_list_still_needs_a_discount() {
    // The default EUR recipe projects 6M EURIBOR nowhere and 3M off its own
    // strip over ESTR: the 3M swaps alone build nothing.
    let err = MarketContext::new(date(2026, 10, 1))
        .with_recipe_quotes(key("EUR"), &sheet("EUR-EURIBOR-3M-IRS", &QUOTES))
        .expect_err("no discount curve");
    assert!(err.to_string().contains("discount(EUR)"), "{err}");
}
