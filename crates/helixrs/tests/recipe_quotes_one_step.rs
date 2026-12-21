//! `with_recipe_quotes`: one statement from a quote sheet to a market holding
//! the solved curves under the roles the recipe's topology implies — equal to
//! the hand-built market to the bit, with the long path unchanged beneath it.
//! A swaps-only sheet is the commonest case: one template, its tenors.

use helixrs::market::store::PinnedCurve;
use helixrs::statics::templates::registry;
use helixrs::{
    Book, CalibrationError, CalibrationOptions, CollateralSpec, CurveId, Interpolation, Locator,
    MarketContext, Measure, Period, PricingError, QuoteSheet, RiskAxis, Tolerance, Trade,
    calibrate_on, calibrate_recipe, npv, par_calibration_instruments, swap_builder_on_tenor,
};
use jiff::civil::Date;

fn date(y: i32, m: u32, d: u32) -> Date {
    helixrs::dates::from_ymd(y, m, d).expect("a real date")
}

fn key(ccy: &str) -> CollateralSpec {
    CollateralSpec::Currency(ccy.parse().expect("a currency"))
}

/// A swaps-only sheet on one template.
fn sheet(template: &str, pairs: &[(&str, f64)]) -> QuoteSheet {
    pairs.iter().fold(QuoteSheet::new(), |sheet, (t, q)| {
        sheet.with(
            template,
            Locator::Tenor(t.parse::<Period>().expect("a tenor")),
            *q,
        )
    })
}

const HERO: [(&str, f64); 6] = [
    ("1Y", 0.0400),
    ("2Y", 0.0410),
    ("3Y", 0.0420),
    ("5Y", 0.0430),
    ("10Y", 0.0440),
    ("30Y", 0.0450),
];

/// The README hero's market, built the long way: calibration instruments, solve, pin twice.
fn hero_by_hand(valuation: Date) -> MarketContext {
    let tenors: Vec<Period> = HERO.iter().map(|(t, _)| t.parse().unwrap()).collect();
    let rates: Vec<f64> = HERO.iter().map(|(_, q)| *q).collect();
    let calibration_instruments =
        par_calibration_instruments("USD-SOFR-OIS", valuation, &tenors, &rates, 1.0)
            .expect("calibration_instruments");
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let curve = PinnedCurve::from(solved);
    MarketContext::new(valuation)
        .with_discount(key("USD"), curve.clone())
        .with_projection("USD-SOFR", curve)
}

#[test]
fn the_hero_in_one_statement_is_the_hero_by_hand() {
    let valuation = date(2026, 9, 25);
    let market = MarketContext::new(valuation)
        .with_recipe_quotes(key("USD"), &sheet("USD-SOFR-OIS", &HERO))
        .expect("one statement");
    assert_eq!(market, hero_by_hand(valuation));

    // The book reports the same seven rows to the bit, and the report rows are
    // labelled by tenor with their curve beside them.
    let sofr = registry::lookup("USD-SOFR-OIS").expect("registered");
    let swap = swap_builder_on_tenor(valuation, "2Y2Y".parse().unwrap(), &sofr, "USD-SOFR")
        .expect("a swap")
        .with_notional(100_000_000.0)
        .with_fixed_rate(0.048)
        .build()
        .expect("a complete swap");
    let book = Book::new().with(Trade::new("SWAP-001", swap, 1.0));
    let measures = [
        Measure::Npv,
        Measure::par_ladder(RiskAxis::Rate).per_basis_point(),
    ];
    let one = book.report_on(&market, &measures).expect("reports");
    let two = book
        .report_on(&hero_by_hand(valuation), &measures)
        .expect("reports");
    assert_eq!(one, two);
    assert_eq!(one.len(), 7);
    assert_eq!(one[1].label.to_string(), "1Y");
}

#[test]
fn the_quotes_you_have_are_the_pillars_you_get() {
    let valuation = date(2026, 10, 1);
    let quoted = [("1Y", 0.0400), ("2Y", 0.0410), ("5Y", 0.0430)];
    let market = MarketContext::new(valuation)
        .with_recipe_quotes(key("USD"), &sheet("USD-SOFR-OIS", &quoted))
        .expect("one statement");
    let (curve, _) = market
        .curve(&CurveId::Discount(key("USD")))
        .expect("pinned");
    assert_eq!(curve.parameter_count(), quoted.len());
}

#[test]
fn an_ois_sheet_pins_two_roles_and_an_empty_market_holds_nothing_else() {
    let valuation = date(2026, 10, 1);
    let market = MarketContext::new(valuation)
        .with_recipe_quotes(
            key("USD"),
            &sheet(
                "USD-SOFR-OIS",
                &[("1Y", 0.0400), ("2Y", 0.0410), ("5Y", 0.0430)],
            ),
        )
        .expect("one statement");
    let mut contents = market.contents();
    contents.sort();
    assert_eq!(
        contents,
        vec![
            ("discount", "USD".to_owned()),
            ("projection", "USD-SOFR".to_owned()),
        ]
    );
    let (disc, ladder) = market
        .curve(&CurveId::Discount(key("USD")))
        .expect("pinned");
    let (proj, _) = market
        .curve(&CurveId::Projection("USD-SOFR".into()))
        .expect("pinned");
    assert!(std::sync::Arc::ptr_eq(&disc, &proj), "one curve, two roles");
    assert!(ladder.is_some(), "the ladder came with it");
}

#[test]
fn the_eur_recipes_own_strip_projects_against_the_pinned_discount_or_is_refused() {
    let valuation = date(2026, 10, 1);
    let estr = sheet(
        "EUR-ESTR-OIS",
        &[
            ("1Y", 0.0205),
            ("2Y", 0.0218),
            ("5Y", 0.0238),
            ("10Y", 0.0252),
        ],
    );
    let ibor_quotes = [
        ("1Y", 0.0225),
        ("2Y", 0.0238),
        ("5Y", 0.0258),
        ("10Y", 0.0272),
    ];
    let euribor = sheet("EUR-EURIBOR-3M-IRS", &ibor_quotes);

    // Without the ESTR curve the Euribor strip has nothing to discount on.
    let empty = MarketContext::new(valuation);
    let err = empty
        .with_recipe_quotes(key("EUR"), &euribor)
        .expect_err("no discount curve");
    match &err {
        CalibrationError::Pricing(PricingError::MissingCurve { key, .. }) => {
            assert_eq!(key, "discount(EUR)");
        }
        other => panic!("wrong refusal: {other}"),
    }
    assert!(
        empty.contents().is_empty(),
        "the market passed in is untouched"
    );

    // With it, only the projection is pinned and the discount is unchanged.
    let with_estr = empty
        .with_recipe_quotes(key("EUR"), &estr)
        .expect("ESTR solves");
    let both = with_estr
        .with_recipe_quotes(key("EUR"), &euribor)
        .expect("Euribor solves against ESTR");
    let before = with_estr
        .curve(&CurveId::Discount(key("EUR")))
        .expect("pinned")
        .0;
    let after = both
        .curve(&CurveId::Discount(key("EUR")))
        .expect("still pinned")
        .0;
    assert!(
        std::sync::Arc::ptr_eq(&before, &after),
        "discount(EUR) unchanged"
    );
    let mut contents = both.contents();
    contents.sort();
    assert_eq!(
        contents,
        vec![
            ("discount", "EUR".to_owned()),
            ("projection", "EUR-ESTR".to_owned()),
            ("projection", "EUR-EURIBOR-3M".to_owned()),
        ]
    );
    // Each Euribor swap at its quote is worth nothing discounted on ESTR.
    let tenors: Vec<Period> = ibor_quotes
        .iter()
        .map(|(t, _)| t.parse().unwrap())
        .collect();
    let rates: Vec<f64> = ibor_quotes.iter().map(|(_, q)| *q).collect();
    let calibration_instruments = par_calibration_instruments(
        "EUR-EURIBOR-3M-IRS",
        valuation,
        &tenors,
        &rates,
        1_000_000.0,
    )
    .expect("calibration_instruments");
    for calibration_instrument in &calibration_instruments {
        let value = npv(
            &both,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .expect("prices");
        assert!(value.abs() < 1e-6, "{value}");
    }
}

#[test]
fn a_second_mark_replaces_the_curve_under_both_roles() {
    let valuation = date(2026, 10, 1);
    let sofr = registry::lookup("USD-SOFR-OIS").expect("registered");
    let one = MarketContext::new(valuation)
        .with_recipe_quotes(
            key("USD"),
            &sheet("USD-SOFR-OIS", &[("1Y", 0.0400), ("5Y", 0.0430)]),
        )
        .expect("first mark");
    let two = one
        .with_recipe_quotes(
            key("USD"),
            &sheet("USD-SOFR-OIS", &[("1Y", 0.0430), ("5Y", 0.0460)]),
        )
        .expect("re-mark");
    assert_eq!(two.contents().len(), 2, "the same two roles, no third");
    let swap = swap_builder_on_tenor(valuation, "5Y".parse().unwrap(), &sofr, "USD-SOFR")
        .expect("a swap")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.0430)
        .build()
        .expect("a complete swap");
    let at_first = npv(&one, std::slice::from_ref(&swap)).expect("prices");
    let at_second = npv(&two, std::slice::from_ref(&swap)).expect("prices");
    assert!(at_first.abs() < 1e-6, "struck at the first mark's 5Y quote");
    assert!(
        at_second.abs() > 1_000.0,
        "{at_second}: the re-mark moved it"
    );
}

#[test]
fn the_options_reach_the_solve() {
    let valuation = date(2026, 10, 1);
    let options = CalibrationOptions {
        notional: 1_000_000.0,
        scheme: Interpolation::MonotoneConvex,
        tolerance: Tolerance::default(),
    };
    let (market, solves) = calibrate_recipe(
        &MarketContext::new(valuation),
        &key("USD"),
        &sheet(
            "USD-SOFR-OIS",
            &[
                ("1Y", 0.0400),
                ("2Y", 0.0410),
                ("5Y", 0.0430),
                ("10Y", 0.0440),
            ],
        ),
        &options,
    )
    .expect("solves under monotone convex");
    let ladder = solves[0].ladder.as_ref().expect("a ladder of its own");
    assert_eq!(ladder.refit.scheme, Interpolation::MonotoneConvex);
    assert!(market.curve(&CurveId::Discount(key("USD"))).is_some());
}

// --- A future's convexity adjustment on the sheet --------------------------------

const SEP27_PRICE: f64 = 96.00;

/// A SEP27 3M SOFR future, with or without an adjustment, ahead of a 4Y swap.
fn futures_sheet(convexity: Option<f64>) -> QuoteSheet {
    let contract = Locator::Contract("SEP27".to_owned());
    let sheet = match convexity {
        Some(c) => QuoteSheet::new().with_convexity("USD-SOFR-3M-FUT", contract, SEP27_PRICE, c),
        None => QuoteSheet::new().with("USD-SOFR-3M-FUT", contract, SEP27_PRICE),
    };
    sheet.with(
        "USD-SOFR-OIS",
        Locator::Tenor("4Y".parse::<Period>().expect("a tenor")),
        0.0425,
    )
}

/// The simple forward the USD curve holds over SEP27's accrual period.
fn sep27_forward(market: &MarketContext) -> f64 {
    let (start, end) = (date(2027, 9, 15), date(2027, 12, 15));
    let (curve, _) = market
        .curve(&CurveId::Discount(key("USD")))
        .expect("pinned");
    let view = curve.view::<f64>();
    let tau = helixrs::DayCountFraction::Act360.year_fraction(start, end);
    let (a, b) = (
        helixrs::YieldCurve::discount(&view, start).expect("a factor"),
        helixrs::YieldCurve::discount(&view, end).expect("a factor"),
    );
    (a / b - 1.0) / tau
}

#[test]
fn a_futures_quote_with_an_adjustment_fits_the_rate_less_it() {
    let valuation = date(2026, 11, 18);
    let rate = (100.0 - SEP27_PRICE) / 100.0;
    let adjusted = MarketContext::new(valuation)
        .with_recipe_quotes(key("USD"), &futures_sheet(Some(0.000_05)))
        .expect("binds");
    assert!((sep27_forward(&adjusted) - (rate - 0.000_05)).abs() < 1e-9);
    // A price alone is an adjustment of zero.
    let plain = MarketContext::new(valuation)
        .with_recipe_quotes(key("USD"), &futures_sheet(None))
        .expect("binds");
    assert!((sep27_forward(&plain) - rate).abs() < 1e-9);
    let zero = MarketContext::new(valuation)
        .with_recipe_quotes(key("USD"), &futures_sheet(Some(0.0)))
        .expect("binds");
    assert_eq!(plain, zero);
}

#[test]
fn an_adjustment_on_a_swap_quote_is_refused_by_template() {
    let sheet = QuoteSheet::new().with_convexity(
        "USD-SOFR-OIS",
        Locator::Tenor("4Y".parse::<Period>().expect("a tenor")),
        0.0425,
        0.0001,
    );
    let err = MarketContext::new(date(2026, 11, 18))
        .with_recipe_quotes(key("USD"), &sheet)
        .expect_err("a swap takes no convexity adjustment");
    let CalibrationError::Recipe(refusal) = &err else {
        panic!("expected a recipe refusal, got {err}");
    };
    assert!(
        matches!(
            refusal.as_ref(),
            helixrs::RecipeQuoteError::Convexity { template, .. } if template == "USD-SOFR-OIS"
        ),
        "{err}"
    );
    assert!(err.to_string().contains("USD-SOFR-OIS"), "{err}");
    assert!(err.to_string().contains("rate-future"), "{err}");
}
