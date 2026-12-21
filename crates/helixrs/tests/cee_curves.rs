//! The Central European curves on their shipped recipes: PLN on POLSTR with
//! 3M WIBOR over it, HUF and CZK as one curve off their term-index swaps, and
//! RON under EUR collateral off the fixed-versus-EURIBOR cross.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::indices::{AnyIndex, registry as indices};
use helixrs::statics::recipes::recipe_for;
use helixrs::statics::templates::xccy::CsaSpec;
use helixrs::statics::templates::{AnyTemplate, registry};
use helixrs::{
    AnyInstrument, Book, CalibrationError, CalibrationInstrument, CollateralSpec, CurrencyPair,
    Curve, CurveId, DayCountFraction, FixingStore, Frequency, FxRates, Locator, MarketContext,
    Measure, Period, PiecewiseDiscount, PricingError, QuoteSheet, RiskAxis, Trade, npv,
    par_calibration_instruments, swap_builder_on_template,
};
use jiff::civil::Date;

fn valuation() -> Date {
    d(2026, 10, 1)
}

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}

fn key(code: &str) -> CollateralSpec {
    CollateralSpec::Currency(ccy(code))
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

fn calibration_instruments(template: &str, pairs: &[(&str, f64)]) -> Vec<CalibrationInstrument> {
    let tenors: Vec<Period> = pairs.iter().map(|(t, _)| t.parse().unwrap()).collect();
    let rates: Vec<f64> = pairs.iter().map(|(_, q)| *q).collect();
    par_calibration_instruments(template, valuation(), &tenors, &rates, 1_000_000.0)
        .expect("calibration_instruments")
}

fn reprices(market: &MarketContext, template: &str, pairs: &[(&str, f64)]) {
    for calibration_instrument in &calibration_instruments(template, pairs) {
        let value = npv(
            market,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .expect("prices");
        assert!(
            value.abs() < 1e-6,
            "{template} {:?}: {value}",
            calibration_instrument.tenor
        );
    }
}

fn contents(market: &MarketContext) -> Vec<(&'static str, String)> {
    let mut contents = market.contents();
    contents.sort();
    contents
}

// --- the statics -----------------------------------------------------------------

/// `(template, index, tenor, calendar, index day count, fixed day count, float
/// frequency)` for the three term-index swaps: annual fixed, T+2, no payment
/// lag, modified following.
const TERM_SWAPS: [(
    &str,
    &str,
    &str,
    &str,
    DayCountFraction,
    DayCountFraction,
    Frequency,
); 3] = [
    (
        "PLN-WIBOR-3M-IRS",
        "PLN-WIBOR-3M",
        "3M",
        "PLWA",
        DayCountFraction::Act365Fixed,
        DayCountFraction::Act365Fixed,
        Frequency::Quarterly,
    ),
    (
        "HUF-BUBOR-6M-IRS",
        "HUF-BUBOR-6M",
        "6M",
        "HUBU",
        DayCountFraction::Act360,
        DayCountFraction::Act360,
        Frequency::SemiAnnual,
    ),
    (
        "CZK-PRIBOR-6M-IRS",
        "CZK-PRIBOR-6M",
        "6M",
        "CZPR",
        DayCountFraction::Act360,
        DayCountFraction::Act360,
        Frequency::SemiAnnual,
    ),
];

#[test]
fn each_term_swap_has_its_index_and_its_legs() {
    for (code, index_code, tenor, calendar, index_dc, fixed_dc, float_frequency) in TERM_SWAPS {
        let Some(AnyIndex::Ibor(index)) = indices::lookup(index_code) else {
            panic!("{index_code} is a registered term index");
        };
        assert_eq!(
            index.tenor,
            tenor.parse::<Period>().unwrap(),
            "{index_code}"
        );
        assert_eq!(index.day_count, index_dc, "{index_code} day count");
        assert_eq!(index.fixing_calendar.name(), calendar, "{index_code}");
        assert_eq!(index.fixing_lag_days, 2, "{index_code} fixing lag");

        let Some(AnyTemplate::Vanilla(t)) = registry::lookup(code) else {
            panic!("{code} is a registered swap template");
        };
        assert_eq!(t.float_index.name, index.name, "{code} is on {index_code}");
        assert_eq!(
            t.float_index.tenor, index.tenor,
            "{code} is on {index_code}"
        );
        assert_eq!(t.fixed_frequency, Frequency::Annual, "{code} fixed leg");
        assert_eq!(t.fixed_day_count, fixed_dc, "{code} fixed day count");
        assert_eq!(t.float_frequency, float_frequency, "{code} float leg");
        assert_eq!(t.calendar.name(), calendar, "{code} calendar");
        assert_eq!(t.spot_lag, "2D".parse::<Period>().unwrap(), "{code} spot");
        assert_eq!(
            t.payment_lag,
            "0D".parse::<Period>().unwrap(),
            "{code} pays"
        );
    }
}

#[test]
fn polstr_is_a_registered_overnight_index() {
    let Some(AnyIndex::Overnight(index)) = indices::lookup("PLN-POLSTR") else {
        panic!("PLN-POLSTR is a registered overnight index");
    };
    assert_eq!(index.name, "POLSTR");
    assert_eq!(index.currency, "PLN");
    assert_eq!(index.day_count, DayCountFraction::Act365Fixed);
    assert_eq!(index.fixing_calendar.name(), "PLWA");
}

// --- PLN -------------------------------------------------------------------------

const POLSTR: [(&str, f64); 4] = [
    ("1M", 0.0405),
    ("1Y", 0.0398),
    ("5Y", 0.0421),
    ("10Y", 0.0452),
];
const WIBOR: [(&str, f64); 4] = [
    ("1Y", 0.0418),
    ("2Y", 0.0422),
    ("5Y", 0.0441),
    ("10Y", 0.0473),
];

fn pln_discount() -> MarketContext {
    MarketContext::new(valuation())
        .with_recipe_quotes(key("PLN"), &sheet("PLN-POLSTR-OIS", &POLSTR))
        .expect("the POLSTR strip builds the PLN curve")
}

fn pln_both() -> MarketContext {
    pln_discount()
        .with_recipe_quotes(key("PLN"), &sheet("PLN-WIBOR-3M-IRS", &WIBOR))
        .expect("WIBOR solves over POLSTR")
}

#[test]
fn the_polstr_strip_alone_builds_the_pln_curve_and_reprices() {
    let market = pln_discount();
    assert_eq!(
        contents(&market),
        vec![
            ("discount", "PLN".to_owned()),
            ("projection", "PLN-POLSTR".to_owned()),
        ],
        "a POLSTR book asks for no WIBOR quote and pins no WIBOR curve"
    );
    reprices(&market, "PLN-POLSTR-OIS", &POLSTR);
}

#[test]
fn pln_names_a_default_collateral_agreement_on_polstr() {
    let csa = CsaSpec::for_currency(ccy("PLN")).expect("a shipped own curve");
    assert_eq!(csa.currency, "PLN");
    assert_eq!(csa.overnight_index.name, "POLSTR");
}

#[test]
fn wibor_projects_off_its_own_strip_over_the_polstr_discount() {
    let before = pln_discount();
    let market = before
        .with_recipe_quotes(key("PLN"), &sheet("PLN-WIBOR-3M-IRS", &WIBOR))
        .expect("WIBOR solves over POLSTR");
    assert_eq!(
        contents(&market),
        vec![
            ("discount", "PLN".to_owned()),
            ("projection", "PLN-POLSTR".to_owned()),
            ("projection", "PLN-WIBOR-3M".to_owned()),
        ]
    );
    let (was, _) = before
        .curve(&CurveId::Discount(key("PLN")))
        .expect("pinned");
    let (is, _) = market
        .curve(&CurveId::Discount(key("PLN")))
        .expect("still pinned");
    assert!(Arc::ptr_eq(&was, &is), "discount(PLN) is unchanged");
    reprices(&market, "PLN-WIBOR-3M-IRS", &WIBOR);
    reprices(&market, "PLN-POLSTR-OIS", &POLSTR);
}

#[test]
fn the_wibor_strip_without_polstr_has_nothing_to_discount_on() {
    let err = MarketContext::new(valuation())
        .with_recipe_quotes(key("PLN"), &sheet("PLN-WIBOR-3M-IRS", &WIBOR))
        .expect_err("no discount curve");
    match &err {
        CalibrationError::Pricing(PricingError::MissingCurve { key, .. }) => {
            assert_eq!(key, "discount(PLN)");
        }
        other => panic!("wrong refusal: {other}"),
    }
}

#[test]
fn a_wibor_swap_risks_both_pln_strips() {
    let market = pln_both();
    let five = calibration_instruments("PLN-WIBOR-3M-IRS", &WIBOR).remove(2);
    let book = Book::new().with(Trade::new("WIBOR-5Y", five.instrument.clone(), 1.0));
    let rows = book
        .report_on(
            &market,
            &[Measure::par_ladder(RiskAxis::Rate).per_basis_point()],
        )
        .expect("reports");
    assert_eq!(
        rows.len(),
        POLSTR.len() + WIBOR.len(),
        "both strips' pillars"
    );
    let on = |role: &str| -> f64 {
        rows.iter()
            .filter(|r| format!("{:?}", r.label).contains(role))
            .map(|r| r.value.abs())
            .sum()
    };
    assert!(on("Projection") > 100.0, "{}", on("Projection"));
    assert!(on("Discount") > 0.0, "{}", on("Discount"));
    assert!(on("Projection") > on("Discount"));
}

/// The fixing a seasoned swap refuses without, as `(index, date)`.
fn fixing_refused(market: &MarketContext, swap: &AnyInstrument) -> (String, Date) {
    let err = npv(market, std::slice::from_ref(swap)).expect_err("a period already fixed");
    let (kind, wanted) = err
        .missing_input()
        .unwrap_or_else(|| panic!("a refusal that is not a missing input: {err}"));
    assert_eq!(kind, "fixing", "{wanted}");
    let (index, date) = wanted.split_once('@').expect("index@date");
    (index.to_owned(), date.parse().expect("an ISO date"))
}

/// A swap on `template` that started two months before the valuation, and
/// the value of one basis point of its current period's fixing.
fn started_swap_reads_its_fixing(market: &MarketContext, template: &str, index: &str) {
    let registered = registry::lookup(template).expect("registered");
    let swap = swap_builder_on_template(d(2026, 8, 3), d(2031, 8, 4), &registered, index)
        .expect("a swap")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.045)
        .build()
        .expect("a complete swap");
    let (wanted, date) = fixing_refused(market, &swap);
    assert_eq!(wanted, index);
    assert!(
        date < d(2026, 8, 3),
        "{date} fixes before the period starts"
    );
    let at = |rate: f64| {
        let store = FixingStore::from_observations(&[(index, date, rate)]).expect("a store");
        npv(
            &market.clone().with_fixings(store),
            std::slice::from_ref(&swap),
        )
        .expect("prices on the stored print")
    };
    let moved = (at(0.0510) - at(0.0500)).abs();
    assert!(moved > 100.0, "the stored print sets the coupon: {moved}");
}

#[test]
fn a_started_wibor_swap_reads_its_stored_fixing() {
    started_swap_reads_its_fixing(&pln_both(), "PLN-WIBOR-3M-IRS", "PLN-WIBOR-3M");
}

// --- HUF and CZK -----------------------------------------------------------------

const BUBOR: [(&str, f64); 4] = [
    ("2Y", 0.0561),
    ("5Y", 0.0540),
    ("10Y", 0.0572),
    ("20Y", 0.0601),
];
const PRIBOR: [(&str, f64); 4] = [
    ("2Y", 0.0460),
    ("5Y", 0.0470),
    ("10Y", 0.0488),
    ("30Y", 0.0495),
];

fn one_curve(currency: &str, template: &str, quotes: &[(&str, f64)]) -> MarketContext {
    MarketContext::new(valuation())
        .with_recipe_quotes(key(currency), &sheet(template, quotes))
        .expect("one swap strip builds the curve")
}

#[test]
fn the_huf_and_czk_swap_strips_each_build_one_curve_that_reprices() {
    for (currency, template, index, quotes) in [
        ("HUF", "HUF-BUBOR-6M-IRS", "HUF-BUBOR-6M", &BUBOR),
        ("CZK", "CZK-PRIBOR-6M-IRS", "CZK-PRIBOR-6M", &PRIBOR),
    ] {
        let market = one_curve(currency, template, quotes);
        assert_eq!(
            contents(&market),
            vec![
                ("discount", currency.to_owned()),
                ("projection", index.to_owned()),
            ],
            "{currency}"
        );
        let (disc, _) = market
            .curve(&CurveId::Discount(key(currency)))
            .expect("pinned");
        let (proj, _) = market
            .curve(&CurveId::Projection(index.into()))
            .expect("pinned");
        assert!(
            Arc::ptr_eq(&disc, &proj),
            "{currency}: one curve, two roles"
        );
        reprices(&market, template, quotes);
    }
}

#[test]
fn a_started_bubor_swap_reads_its_stored_fixing() {
    started_swap_reads_its_fixing(
        &one_curve("HUF", "HUF-BUBOR-6M-IRS", &BUBOR),
        "HUF-BUBOR-6M-IRS",
        "HUF-BUBOR-6M",
    );
}

#[test]
fn a_started_pribor_swap_reads_its_stored_fixing() {
    started_swap_reads_its_fixing(
        &one_curve("CZK", "CZK-PRIBOR-6M-IRS", &PRIBOR),
        "CZK-PRIBOR-6M-IRS",
        "CZK-PRIBOR-6M",
    );
}

#[test]
fn the_bare_name_pribor_is_still_the_three_month_index() {
    let Some(AnyIndex::Ibor(bare)) = indices::lookup_by_name("PRIBOR") else {
        panic!("PRIBOR is a registered term index");
    };
    assert_eq!(bare.tenor, "3M".parse::<Period>().unwrap());
    let Some(AnyTemplate::Xccy(basis)) = registry::lookup("CZK-EUR-PRIBOR-EURIBOR-BASIS") else {
        panic!("the CZK/EUR basis is registered");
    };
    assert_eq!(basis.leg1.index_code, "CZK-PRIBOR-3M");
    let Some(AnyIndex::Ibor(wibor)) = indices::lookup_by_name("WIBOR") else {
        panic!("WIBOR is a registered term index");
    };
    assert_eq!(wibor.tenor, "3M".parse::<Period>().unwrap());
}

#[test]
fn a_single_curve_currency_names_no_default_collateral_agreement() {
    // A CSA pays an overnight index, and these curves calibrate on none.
    for currency in ["HUF", "CZK"] {
        assert!(recipe_for(&key(currency)).is_some(), "{currency} ships");
        let Err(refused) = CsaSpec::for_currency(ccy(currency)) else {
            panic!("{currency} calibrates on no overnight index");
        };
        assert!(refused.to_string().contains(currency), "{refused}");
    }
}

// --- RON under EUR ---------------------------------------------------------------

const EURRON: f64 = 5.09;
const LEU: [(&str, f64); 4] = [
    ("1Y", 0.0655),
    ("3Y", 0.0636),
    ("5Y", 0.0641),
    ("10Y", 0.0662),
];

fn flat(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = (2027..=2040)
        .map(|y| {
            let date = d(y, 10, 1);
            let tau = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * tau).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
    ))
}

fn eur_side() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(key("EUR"), flat(0.021))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("RON"), ccy("EUR")), 1.0 / EURRON)])
                .expect("well formed"),
        )
}

fn ron_under_eur() -> CollateralSpec {
    CollateralSpec::Named("RON-CSA-EUR".to_owned())
}

#[test]
fn the_leu_discount_under_eur_builds_from_the_eur_curves_and_spot() {
    let held = eur_side().with_projection("EUR-EURIBOR-3M", flat(0.024));
    let market = held
        .with_recipe_quotes(ron_under_eur(), &sheet("RON-EUR-CCS", &LEU))
        .expect("the fixed-float cross pins the leu discount");
    assert!(
        market.curve(&CurveId::Discount(ron_under_eur())).is_some(),
        "{:?}",
        contents(&market)
    );
    assert!(
        market.curve(&CurveId::Discount(key("RON"))).is_none(),
        "no leu curve on its own collateral"
    );
    let bound = helixrs::recipe_calibration_instruments_at(
        &held,
        &ron_under_eur(),
        &sheet("RON-EUR-CCS", &LEU),
        100_000_000.0,
    )
    .expect("binds");
    assert_eq!(bound.len(), LEU.len());
    for calibration_instrument in &bound {
        let value = npv(
            &market,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .expect("prices");
        assert!(
            value.abs() < 1e-3,
            "{:?}: {value}",
            calibration_instrument.tenor
        );
    }
}

#[test]
fn the_leu_build_without_a_euribor_projection_names_it() {
    let err = eur_side()
        .with_recipe_quotes(ron_under_eur(), &sheet("RON-EUR-CCS", &LEU))
        .expect_err("the floating leg has no curve");
    assert!(err.to_string().contains("EUR-EURIBOR-3M"), "{err}");
}

#[test]
fn ron_ships_no_curve_on_its_own_collateral() {
    assert!(recipe_for(&key("RON")).is_none());
    assert!(recipe_for(&ron_under_eur()).is_some());
    assert!(CsaSpec::for_currency(ccy("RON")).is_err());
}
