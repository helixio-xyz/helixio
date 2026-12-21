//! The recipe verb, its binder and the helper verb as members of the market:
//! each method is its free function under default options, the recipe verb is
//! the helper verb on the calibration instruments the binder returns, and the binder refuses
//! what the verb refuses.

use crate::common::d;

use helixrs::{
    CalibrationError, CalibrationOptions, CollateralSpec, Locator, MarketContext, Period,
    QuoteSheet, RecipeQuoteError, WindowEnd, calibrate_curve_helpers, calibrate_recipe,
};

fn usd() -> CollateralSpec {
    CollateralSpec::Currency("USD".parse().expect("a currency"))
}

fn tenor(s: &str) -> Locator {
    Locator::Tenor(s.parse::<Period>().expect("a tenor"))
}

fn base() -> MarketContext {
    MarketContext::new(d(2026, 10, 5))
}

/// The synthetic 2y2y sheet for 5 October 2026: a 1D deposit, seven
/// FOMC windows meeting to meeting, nine 3M futures and eighteen par OIS.
fn sheet() -> QuoteSheet {
    let windows = [
        ((2026, 10, 29), (2026, 12, 10), 0.037200),
        ((2026, 12, 10), (2027, 1, 28), 0.039100),
        ((2027, 1, 28), (2027, 3, 18), 0.040300),
        ((2027, 3, 18), (2027, 4, 29), 0.041700),
        ((2027, 4, 29), (2027, 6, 10), 0.042800),
        ((2027, 6, 10), (2027, 7, 29), 0.043600),
        ((2027, 7, 29), (2027, 9, 16), 0.044400),
    ];
    let futures = [
        ("SEP27", 95.5200),
        ("DEC27", 95.5000),
        ("MAR28", 95.4850),
        ("JUN28", 95.4800),
        ("SEP28", 95.4810),
        ("DEC28", 95.4900),
        ("MAR29", 95.5000),
        ("JUN29", 95.5100),
        ("SEP29", 95.5150),
    ];
    let swaps = [
        ("4Y", 0.044750),
        ("5Y", 0.045000),
        ("6Y", 0.045300),
        ("7Y", 0.045600),
        ("8Y", 0.045900),
        ("9Y", 0.046200),
        ("10Y", 0.046500),
        ("11Y", 0.046750),
        ("12Y", 0.047000),
        ("15Y", 0.047600),
        ("20Y", 0.048000),
        ("25Y", 0.047800),
        ("30Y", 0.047300),
        ("35Y", 0.046700),
        ("40Y", 0.046100),
        ("45Y", 0.045400),
        ("50Y", 0.044700),
        ("60Y", 0.043200),
    ];
    let mut sheet = QuoteSheet::new().with("USD-SOFR-DEPO", tenor("1D"), 0.036500);
    for ((sy, sm, sd), (ey, em, ed), rate) in windows {
        sheet.push(
            "USD-SOFR-MeetingOIS",
            Locator::Window(
                WindowEnd::Date(d(sy, sm, sd)),
                WindowEnd::Date(d(ey, em, ed)),
            ),
            rate,
        );
    }
    for (contract, price) in futures {
        sheet.push(
            "USD-SOFR-3M-FUT",
            Locator::Contract(contract.to_owned()),
            price,
        );
    }
    for (t, rate) in swaps {
        sheet.push("USD-SOFR-OIS", tenor(t), rate);
    }
    sheet
}

#[test]
fn the_recipe_method_is_the_function_under_default_options() {
    let by_method = base().with_recipe_quotes(usd(), &sheet()).expect("binds");
    let (by_function, _) =
        calibrate_recipe(&base(), &usd(), &sheet(), &CalibrationOptions::default()).expect("binds");
    assert_eq!(by_method, by_function);
}

#[test]
fn the_helper_method_is_the_function_under_default_options() {
    let calibration_instruments = base()
        .recipe_calibration_instruments(&usd(), &sheet())
        .expect("binds");
    let by_method = base()
        .with_curve_helpers(&calibration_instruments)
        .expect("solves");
    let (by_function, _) = calibrate_curve_helpers(
        &base(),
        &calibration_instruments,
        &CalibrationOptions::default(),
    )
    .expect("solves");
    assert_eq!(by_method, by_function);
}

#[test]
fn the_recipe_verb_is_the_helper_verb_on_the_bound_calibration_instruments() {
    let calibration_instruments = base()
        .recipe_calibration_instruments(&usd(), &sheet())
        .expect("binds");
    // One helper per sheet entry but SEP27, which starts on 15 September, a
    // day before the last FOMC window's pillar: the policy path wins.
    assert_eq!(
        calibration_instruments.len(),
        34,
        "one helper per kept sheet entry"
    );
    assert!(
        calibration_instruments
            .iter()
            .all(|r| r.column_label() != "SEP27")
    );
    let marked = base().with_recipe_quotes(usd(), &sheet()).expect("binds");
    assert_eq!(
        marked,
        base()
            .with_curve_helpers(&calibration_instruments)
            .expect("solves")
    );
    for calibration_instrument in &calibration_instruments {
        let npv = calibration_instrument
            .instrument
            .npv(&marked)
            .expect("prices");
        assert!(
            npv.abs() < 1e-6,
            "{:?} reprices to {npv}",
            calibration_instrument.label
        );
    }
}

#[test]
fn the_binder_refuses_what_the_verb_refuses() {
    let foreign = QuoteSheet::new().with("USD-EFFR-OIS", tenor("5Y"), 0.04);
    let tenor_on_a_future = QuoteSheet::new().with("USD-SOFR-3M-FUT", tenor("3M"), 95.0);
    for bad in [foreign, tenor_on_a_future] {
        let by_binder = base()
            .recipe_calibration_instruments(&usd(), &bad)
            .expect_err("refused");
        match base().with_recipe_quotes(usd(), &bad) {
            Err(CalibrationError::Recipe(by_verb)) => assert_eq!(*by_verb, by_binder),
            other => panic!("the verb must refuse as the binder does, got {other:?}"),
        }
    }
    let no_recipe: CollateralSpec = "CSA-NOBODY".parse().expect("a named CSA");
    assert!(matches!(
        base().recipe_calibration_instruments(&no_recipe, &sheet()),
        Err(RecipeQuoteError::NoRecipe { .. })
    ));
}

#[test]
fn a_swaps_only_sheet_marks_a_currency_with_an_ois_only_recipe() {
    let chf = CollateralSpec::Currency("CHF".parse().expect("a currency"));
    let sheet = QuoteSheet::new()
        .with("CHF-SARON-OIS", tenor("1Y"), 0.0045)
        .with("CHF-SARON-OIS", tenor("5Y"), 0.0062)
        .with("CHF-SARON-OIS", tenor("10Y"), 0.0081);
    let marked = base().with_recipe_quotes(&chf, &sheet).expect("binds");
    let mut contents = marked.contents();
    contents.sort();
    assert_eq!(
        contents,
        vec![
            ("discount", "CHF".to_owned()),
            ("projection", "CHF-SARON".to_owned())
        ]
    );
    let (curve, _) = marked
        .curve(&helixrs::CurveId::Discount(chf.clone()))
        .expect("pinned");
    assert_eq!(curve.parameter_count(), 3, "one pillar per quote");
    for calibration_instrument in base()
        .recipe_calibration_instruments(&chf, &sheet)
        .expect("binds")
    {
        let npv = calibration_instrument
            .instrument
            .npv(&marked)
            .expect("prices");
        assert!(
            npv.abs() < 1e-9,
            "{:?} reprices to {npv}",
            calibration_instrument.label
        );
    }
}

#[test]
fn a_curve_outside_the_recipes_takes_the_helper_route() {
    let effr = QuoteSheet::new().with("USD-EFFR-OIS", tenor("5Y"), 0.04);
    match base().recipe_calibration_instruments(&usd(), &effr) {
        Err(RecipeQuoteError::UnlistedTemplate {
            currency,
            template,
            listed,
        }) => {
            assert_eq!(
                (currency.as_str(), template.as_str()),
                ("USD", "USD-EFFR-OIS")
            );
            assert_eq!(
                listed,
                [
                    "USD-SOFR-DEPO",
                    "USD-SOFR-MeetingOIS",
                    "USD-SOFR-3M-FUT",
                    "USD-SOFR-OIS"
                ]
            );
        }
        other => panic!("the USD recipe lists no EFFR template, got {other:?}"),
    }
    let calibration_instruments = helixrs::par_calibration_instruments(
        "USD-EFFR-OIS",
        d(2026, 10, 5),
        &[
            "2Y".parse().expect("a tenor"),
            "5Y".parse().expect("a tenor"),
        ],
        &[0.041, 0.04],
        1.0,
    )
    .expect("an EFFR ladder");
    let marked = base()
        .with_curve_helpers(&calibration_instruments)
        .expect("solves");
    assert!(
        marked
            .contents()
            .contains(&("projection", "USD-EFFR".to_owned()))
    );
}
