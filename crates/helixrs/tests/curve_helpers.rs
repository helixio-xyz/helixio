//! Curve helpers: template-dated calibration instruments for the pillar kinds the recipe layer
//! names, one market verb that solves a list of them, and a recipe that
//! resolves to calibration instruments. A helper is a `CalibrationInstrument` — a real instrument with its quote
//! declared — so the mixed ladder is the hand-built ladder, bit for bit.

use crate::common::d;
use helixrs::statics::templates::registry;
use helixrs::{
    AnyInstrument, Book, CalibrationError, CalibrationInstrument, CalibrationInstrumentBuildError,
    CalibrationOptions, CollateralSpec, CurveId, FutureContract, MarketContext, Measure, Period,
    RiskAxis, Trade, calibrate_curve_helpers, calibrate_on, deposit_calibration_instrument,
    fra_calibration_instrument, future_calibration_instrument, npv, par_calibration_instruments,
    tenor_basis_calibration_instrument,
};
use jiff::civil::Date;

fn valuation() -> Date {
    d(2026, 10, 1)
}

fn period(s: &str) -> Period {
    s.parse().expect("a period")
}

const SWAPS: [(&str, f64); 3] = [("2Y", 0.0410), ("5Y", 0.0430), ("10Y", 0.0440)];
const DEPOSIT: f64 = 0.0380;
const FUTURE_PRICE: f64 = 96.10;

/// Deposit, a December future, a FRA-shaped gap filled by the swaps: the
/// synthetic SOFR short end on 1 October 2026.
fn sofr_helpers(convexity: f64) -> Vec<CalibrationInstrument> {
    let depo = registry::lookup("USD-SOFR-DEPO").expect("registered");
    let fut = registry::lookup("USD-SOFR-3M-FUT").expect("registered");
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let mut calibration_instruments = vec![
        deposit_calibration_instrument(
            "USD-SOFR-DEPO",
            &depo,
            valuation(),
            period("1M"),
            DEPOSIT,
            1.0,
        )
        .expect("a deposit calibration instrument"),
        future_calibration_instrument(
            "USD-SOFR-3M-FUT",
            &fut,
            FutureContract::Month {
                year: 2026,
                month: 12,
            },
            FUTURE_PRICE,
            convexity,
            1.0,
        )
        .expect("a future calibration instrument"),
    ];
    let tenors: Vec<Period> = SWAPS.iter().map(|(t, _)| period(t)).collect();
    let rates: Vec<f64> = SWAPS.iter().map(|(_, r)| *r).collect();
    calibration_instruments.extend(
        par_calibration_instruments(("USD-SOFR-OIS", &ois), valuation(), &tenors, &rates, 1.0)
            .expect("swaps"),
    );
    calibration_instruments
}

fn reprices(market: &MarketContext, calibration_instrument: &CalibrationInstrument) {
    let value = npv(
        market,
        std::slice::from_ref(&calibration_instrument.instrument),
    )
    .expect("values");
    assert!(
        value.abs() < 1e-7,
        "{} does not reprice: {value}",
        calibration_instrument.column_label()
    );
}

// --- the builders --------------------------------------------------------------

#[test]
fn the_template_calibration_instruments_are_the_hand_built_instruments() {
    let calibration_instruments = sofr_helpers(0.0);
    // The deposit: lent on the valuation date, maturing one month on, ACT/360.
    let AnyInstrument::MoneyMarket(depo) = &*calibration_instruments[0].instrument else {
        panic!("a deposit")
    };
    assert_eq!(depo.start(), valuation());
    assert_eq!(
        depo.maturity(),
        d(2026, 11, 2),
        "1 November 2026 is a Sunday; Following"
    );
    assert_eq!(calibration_instruments[0].pillar, depo.maturity());
    assert_eq!(calibration_instruments[0].column_label(), "1M");
    assert_eq!(calibration_instruments[0].quote, DEPOSIT);
    // The future: the December IMM contract, quoted at its price, carried as a rate.
    let AnyInstrument::RateFuture(fut) = &*calibration_instruments[1].instrument else {
        panic!("a future")
    };
    assert_eq!(
        fut.accrual_start,
        d(2026, 12, 16),
        "third Wednesday of December"
    );
    assert_eq!(fut.accrual_end, d(2027, 3, 17), "third Wednesday of March");
    assert_eq!(fut.traded_price, FUTURE_PRICE);
    assert_eq!(fut.convexity_adjustment, 0.0);
    assert_eq!(
        calibration_instruments[1].quote,
        (100.0 - FUTURE_PRICE) / 100.0
    );
    assert_eq!(calibration_instruments[1].column_label(), "DEC26");
    assert_eq!(calibration_instruments[1].pillar, fut.accrual_end);
    // The hand-built ladder is the same instruments, so the same curve.
    let by_template = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let hand: Vec<CalibrationInstrument> = calibration_instruments
        .iter()
        .map(|r| match &*r.instrument {
            AnyInstrument::MoneyMarket(x) => {
                CalibrationInstrument::par(r.pillar, AnyInstrument::MoneyMarket(x.clone()), r.quote)
            }
            AnyInstrument::RateFuture(x) => {
                CalibrationInstrument::par(r.pillar, AnyInstrument::RateFuture(x.clone()), r.quote)
            }
            other => CalibrationInstrument::par(r.pillar, other.clone(), r.quote),
        })
        .collect();
    let by_hand = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &hand,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    assert_eq!(by_template.curve, by_hand.curve);
}

#[test]
fn a_fra_calibration_instrument_dates_from_the_index_and_labels_its_months() {
    let fra_t = registry::lookup("EUR-EURIBOR-3M-FRA").expect("registered");
    let calibration_instrument = fra_calibration_instrument(
        "EUR-EURIBOR-3M-FRA",
        &fra_t,
        valuation(),
        period("3M"),
        0.021,
        1.0,
    )
    .expect("a FRA calibration instrument");
    let AnyInstrument::Fra(fra) = &*calibration_instrument.instrument else {
        panic!("a FRA")
    };
    assert_eq!(calibration_instrument.column_label(), "3x6");
    assert_eq!(calibration_instrument.pillar, fra.accrual_end);
    assert!(fra.fixing_date < fra.accrual_start);
    assert_eq!(fra.accrual_start.month(), 1, "spot 5 Oct plus three months");
}

#[test]
fn a_futures_contract_is_spelled_as_a_desk_spells_it() {
    assert_eq!(
        FutureContract::parse("DEC26").expect("an IMM code"),
        FutureContract::Month {
            year: 2026,
            month: 12
        }
    );
    assert_eq!(
        FutureContract::parse("2027-03").expect("a month"),
        FutureContract::Month {
            year: 2027,
            month: 3
        }
    );
    assert!(matches!(
        FutureContract::parse("Z6"),
        Err(CalibrationInstrumentBuildError::Contract(_))
    ));
    assert_eq!(
        FutureContract::Month {
            year: 2026,
            month: 12
        }
        .label(),
        "DEC26"
    );
    // A month off the quarterly cycle is refused by the template, by name.
    let fut = registry::lookup("USD-SOFR-3M-FUT").expect("registered");
    let err = future_calibration_instrument(
        "USD-SOFR-3M-FUT",
        &fut,
        FutureContract::Month {
            year: 2026,
            month: 11,
        },
        96.0,
        0.0,
        1.0,
    )
    .expect_err("off cycle");
    assert!(
        matches!(err, CalibrationInstrumentBuildError::Contract(_)),
        "{err}"
    );
    assert!(err.to_string().contains("11"), "{err}");
}

#[test]
fn the_wrong_family_is_refused_by_name() {
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let err =
        deposit_calibration_instrument("USD-SOFR-OIS", &ois, valuation(), period("1M"), 0.04, 1.0)
            .expect_err("not a deposit");
    match &err {
        CalibrationInstrumentBuildError::NotFamily {
            code,
            family,
            wanted,
        } => {
            assert_eq!(code, "USD-SOFR-OIS");
            assert_eq!(*family, ois.family());
            assert_eq!(*wanted, "deposit");
        }
        other => panic!("{other:?}"),
    }
    assert!(err.to_string().contains("deposit"));
    assert!(matches!(
        fra_calibration_instrument("USD-SOFR-OIS", &ois, valuation(), period("3M"), 0.04, 1.0),
        Err(CalibrationInstrumentBuildError::NotFamily { .. })
    ));
    assert!(matches!(
        tenor_basis_calibration_instrument(
            "USD-SOFR-OIS",
            &ois,
            valuation(),
            period("2Y"),
            0.001,
            1.0
        ),
        Err(CalibrationInstrumentBuildError::NotFamily { .. })
    ));
}

// --- the verb ------------------------------------------------------------------

#[test]
fn one_verb_three_families_one_curve() {
    let calibration_instruments = sofr_helpers(0.0);
    let (market, solves) = calibrate_curve_helpers(
        &MarketContext::new(valuation()),
        &calibration_instruments,
        &CalibrationOptions::default(),
    )
    .expect("solves");
    let usd = CollateralSpec::Currency("USD".parse().unwrap());
    let mut contents = market.contents();
    contents.sort();
    assert_eq!(
        contents,
        vec![
            ("discount", "USD".to_owned()),
            ("projection", "USD-SOFR".to_owned())
        ]
    );
    assert_eq!(solves.len(), 1);
    assert_eq!(
        solves[0].roles,
        vec![
            CurveId::Discount(usd.clone()),
            CurveId::Projection("USD-SOFR".to_owned())
        ]
    );
    assert!(solves[0].ladder.is_some());
    for calibration_instrument in &calibration_instruments {
        reprices(&market, calibration_instrument);
    }
    // The ladder labels its rows by tenor and contract.
    let book = Book::new().with(Trade::new(
        "SWAP",
        calibration_instruments[3].instrument.as_ref().clone(),
        1.0,
    ));
    let rows = book
        .report_on(
            &market,
            &[Measure::par_ladder(RiskAxis::Rate).per_basis_point()],
        )
        .expect("reports");
    let labels: Vec<String> = rows.iter().map(|r| r.label.to_string()).collect();
    assert_eq!(labels, vec!["1M", "DEC26", "2Y", "5Y", "10Y"]);
}

#[test]
fn the_futures_convexity_is_an_input() {
    let flat = sofr_helpers(0.0);
    let adjusted = sofr_helpers(0.0005);
    let solve = |calibration_instruments: &[CalibrationInstrument]| {
        calibrate_curve_helpers(
            &MarketContext::new(valuation()),
            calibration_instruments,
            &CalibrationOptions::default(),
        )
        .expect("solves")
        .0
    };
    let forward = |market: &MarketContext| {
        let (curve, _) = market
            .curve(&CurveId::Discount(CollateralSpec::Currency(
                "USD".parse().unwrap(),
            )))
            .expect("pinned");
        let view = curve.view::<f64>();
        let tau = helixrs::DayCountFraction::Act360.year_fraction(d(2026, 12, 16), d(2027, 3, 17));
        let (a, b) = (
            helixrs::YieldCurve::discount(&view, d(2026, 12, 16)).unwrap(),
            helixrs::YieldCurve::discount(&view, d(2027, 3, 17)).unwrap(),
        );
        (a / b - 1.0) / tau
    };
    let rate = (100.0 - FUTURE_PRICE) / 100.0;
    assert!((forward(&solve(&flat)) - rate).abs() < 1e-9);
    assert!((forward(&solve(&adjusted)) - (rate - 0.0005)).abs() < 1e-9);
}

/// A swap-only ladder through the helper verb is the plain calibration on the
/// same calibration instruments, pinned by hand under both roles an overnight swap plays.
#[test]
fn a_swap_only_ladder_is_the_plain_calibration() {
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let tenors: Vec<Period> = SWAPS.iter().map(|(t, _)| period(t)).collect();
    let rates: Vec<f64> = SWAPS.iter().map(|(_, r)| *r).collect();
    let calibration_instruments =
        par_calibration_instruments(("USD-SOFR-OIS", &ois), valuation(), &tenors, &rates, 1.0)
            .unwrap();
    let base = MarketContext::new(valuation());
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation())
            .with_fixings(base.fixings().clone())
            .with_fx_rates(base.fx().clone()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .unwrap();
    let pinned = helixrs::market::store::PinnedCurve::from(solved);
    let by_hand = base
        .clone()
        .with_discount(
            CollateralSpec::Currency("USD".parse().unwrap()),
            pinned.clone(),
        )
        .with_projection("USD-SOFR", pinned);
    let (by_verb, _) = calibrate_curve_helpers(
        &base,
        &calibration_instruments,
        &CalibrationOptions::default(),
    )
    .unwrap();
    assert_eq!(by_verb, by_hand);
}

#[test]
fn a_term_index_solves_against_the_held_discount_or_jointly() {
    let estr = registry::lookup("EUR-ESTR-OIS").expect("registered");
    let euribor = registry::lookup("EUR-EURIBOR-3M-IRS").expect("registered");
    let eur_quotes = [
        ("1Y", 0.0205),
        ("2Y", 0.0218),
        ("5Y", 0.0238),
        ("10Y", 0.0252),
    ];
    let ibor_quotes = [
        ("1Y", 0.0225),
        ("2Y", 0.0238),
        ("5Y", 0.0258),
        ("10Y", 0.0272),
    ];
    let calibration_instruments_of =
        |code: &str, t: &helixrs::statics::templates::AnyTemplate, q: &[(&str, f64)]| {
            let tenors: Vec<Period> = q.iter().map(|(t, _)| period(t)).collect();
            let rates: Vec<f64> = q.iter().map(|(_, r)| *r).collect();
            par_calibration_instruments((code, t), valuation(), &tenors, &rates, 1.0).unwrap()
        };
    let estr_calibration_instruments =
        calibration_instruments_of("EUR-ESTR-OIS", &estr, &eur_quotes);
    let ibor_calibration_instruments =
        calibration_instruments_of("EUR-EURIBOR-3M-IRS", &euribor, &ibor_quotes);
    let empty = MarketContext::new(valuation());

    // Without a discount, the term index has nothing to discount on.
    let err = calibrate_curve_helpers(
        &empty,
        &ibor_calibration_instruments,
        &CalibrationOptions::default(),
    )
    .expect_err("no discount");
    assert!(matches!(err, CalibrationError::Pricing(_)), "{err}");
    assert!(err.to_string().contains("discount(EUR)"), "{err}");

    // Against a held one, only the projection is pinned and the discount is untouched.
    let (with_estr, _) = calibrate_curve_helpers(
        &empty,
        &estr_calibration_instruments,
        &CalibrationOptions::default(),
    )
    .unwrap();
    let (both, solves) = calibrate_curve_helpers(
        &with_estr,
        &ibor_calibration_instruments,
        &CalibrationOptions::default(),
    )
    .unwrap();
    let eur = CollateralSpec::Currency("EUR".parse().unwrap());
    assert!(std::sync::Arc::ptr_eq(
        &with_estr.curve(&CurveId::Discount(eur.clone())).unwrap().0,
        &both.curve(&CurveId::Discount(eur.clone())).unwrap().0
    ));
    assert_eq!(solves.len(), 1);
    assert_eq!(
        solves[0].roles,
        vec![CurveId::Projection("EUR-EURIBOR-3M".to_owned())]
    );
    for calibration_instrument in &ibor_calibration_instruments {
        reprices(&both, calibration_instrument);
    }

    // Both at once: the term ladder reads a curve this call solves, and
    // nothing reads it back, so the overnight curve is solved and pinned
    // first and the term ladder solved over it. Each keeps its own ladder,
    // and the two curves are the ones the two calls above built.
    let mut all = estr_calibration_instruments.clone();
    all.extend(ibor_calibration_instruments.iter().cloned());
    let (together, solves) =
        calibrate_curve_helpers(&empty, &all, &CalibrationOptions::default()).unwrap();
    assert_eq!(solves.len(), 2);
    assert!(solves.iter().all(|solve| solve.ladder.is_some()));
    for id in [
        CurveId::Discount(eur),
        CurveId::Projection("EUR-EURIBOR-3M".to_owned()),
    ] {
        assert_eq!(
            together.curve(&id).expect("pinned").0,
            both.curve(&id).expect("pinned").0,
            "{id:?}"
        );
    }
    for calibration_instrument in &all {
        reprices(&together, calibration_instrument);
    }
}

#[test]
fn an_overlap_is_refused_by_name() {
    let depo = registry::lookup("USD-SOFR-DEPO").expect("registered");
    let fut = registry::lookup("USD-SOFR-3M-FUT").expect("registered");
    // A deposit maturing on the contract's accrual end: two calibration instruments, one pillar.
    let deposit = deposit_calibration_instrument(
        "USD-SOFR-DEPO",
        &depo,
        valuation(),
        period("6M"),
        0.04,
        1.0,
    )
    .unwrap();
    let future = future_calibration_instrument(
        "USD-SOFR-3M-FUT",
        &fut,
        FutureContract::Window {
            start: d(2027, 1, 4),
            end: deposit.pillar,
        },
        96.0,
        0.0,
        1.0,
    )
    .unwrap();
    assert_eq!(deposit.pillar, future.pillar, "the fixture needs one date");
    let err = calibrate_curve_helpers(
        &MarketContext::new(valuation()),
        &[deposit.clone(), future.clone()],
        &CalibrationOptions::default(),
    )
    .expect_err("overlap");
    match &err {
        CalibrationError::OverlappingPillars {
            first,
            second,
            date,
        } => {
            assert_eq!(first, &deposit.column_label());
            assert_eq!(second, &future.column_label());
            assert_eq!(*date, future.pillar);
        }
        other => panic!("{other}"),
    }
    let text = err.to_string();
    assert!(
        text.contains("6M") && text.contains(&future.pillar.to_string()),
        "{text}"
    );
    // `calibrate` itself refuses the same way.
    assert!(matches!(
        calibrate_on(
            &helixrs::MarketContext::new(valuation()),
            &[deposit, future],
            &helixrs::CalibrationOptions::default()
        ),
        Err(CalibrationError::OverlappingPillars { .. })
    ));
}

#[test]
fn a_tenor_basis_calibration_instrument_solves_the_spread_leg_over_the_held_base() {
    // The ESTR-vs-EURIBOR template quotes its spread on the ESTR leg, so the
    // calibration instrument pins an ESTR projection of its own over the held EUR discount and
    // the held EURIBOR projection.
    let basis_t = registry::lookup("EUR-ESTR-EURIBOR-BASIS").expect("registered");
    let estr = registry::lookup("EUR-ESTR-OIS").expect("registered");
    let euribor = registry::lookup("EUR-EURIBOR-3M-IRS").expect("registered");
    let calibration_instruments_of =
        |code: &str, t: &helixrs::statics::templates::AnyTemplate, q: &[(&str, f64)]| {
            let tenors: Vec<Period> = q.iter().map(|(t, _)| period(t)).collect();
            let rates: Vec<f64> = q.iter().map(|(_, r)| *r).collect();
            par_calibration_instruments((code, t), valuation(), &tenors, &rates, 1.0).unwrap()
        };
    let mut held = calibration_instruments_of(
        "EUR-ESTR-OIS",
        &estr,
        &[
            ("1Y", 0.0205),
            ("2Y", 0.0218),
            ("5Y", 0.0238),
            ("10Y", 0.0252),
        ],
    );
    held.extend(calibration_instruments_of(
        "EUR-EURIBOR-3M-IRS",
        &euribor,
        &[
            ("1Y", 0.0225),
            ("2Y", 0.0238),
            ("5Y", 0.0258),
            ("10Y", 0.0272),
        ],
    ));
    let (market, _) = calibrate_curve_helpers(
        &MarketContext::new(valuation()),
        &held,
        &CalibrationOptions::default(),
    )
    .expect("two curves");
    let basis: Vec<CalibrationInstrument> = [("2Y", 0.0012), ("5Y", 0.0015), ("10Y", 0.0018)]
        .iter()
        .map(|(t, s)| {
            tenor_basis_calibration_instrument(
                "EUR-ESTR-EURIBOR-BASIS",
                &basis_t,
                valuation(),
                period(t),
                *s,
                1.0,
            )
            .expect("a basis calibration instrument")
        })
        .collect();
    assert_eq!(basis[0].column_label(), "2Y");
    let AnyInstrument::TenorBasis(swap) = &*basis[0].instrument else {
        panic!("a basis swap")
    };
    let (solved, solves) =
        calibrate_curve_helpers(&market, &basis, &CalibrationOptions::default()).expect("solves");
    assert_eq!(solves.len(), 1);
    assert_eq!(
        solves[0].roles,
        vec![CurveId::Projection(swap.spread_index.clone())]
    );
    assert!(
        solves[0].ladder.is_none(),
        "a two-curve ladder solves jointly"
    );
    for calibration_instrument in &basis {
        reprices(&solved, calibration_instrument);
    }
    // Without the base index held, the calibration instrument is refused naming it.
    let (only_estr, _) = calibrate_curve_helpers(
        &MarketContext::new(valuation()),
        &held[..4],
        &CalibrationOptions::default(),
    )
    .unwrap();
    let err = calibrate_curve_helpers(&only_estr, &basis, &CalibrationOptions::default())
        .expect_err("no base curve");
    assert!(err.to_string().contains(&swap.base_index), "{err}");
}

// --- recipes bind a sheet ---------------------------------------------------------

mod recipes {
    use super::*;
    use helixrs::statics::recipes::recipe_for;
    use helixrs::{
        Locator, QuoteSheet, RecipeQuoteError, calibrate_recipe, calibration_instruments_for,
    };

    fn usd() -> CollateralSpec {
        CollateralSpec::Currency("USD".parse().unwrap())
    }

    /// The shipped USD recipe binds a par-swap sheet to the hand-built calibration instruments,
    /// and a bare market pins it: the base is carried by default.
    #[test]
    fn the_shipped_usd_recipe_binds_a_sheet() {
        let market = MarketContext::new(valuation());
        let recipe = recipe_for(&usd()).expect("a shipped recipe");
        assert_eq!(
            market.try_recipe(&usd()),
            Some(recipe.clone()),
            "a bare market carries the base"
        );
        let sheet = QuoteSheet::new()
            .with_spelled("USD-SOFR-OIS", "2Y", 0.0410)
            .unwrap()
            .with_spelled("usd-sofr-ois", "5Y", 0.0430)
            .unwrap();
        let calibration_instruments =
            calibration_instruments_for(&recipe, &sheet, &market, 1.0).expect("binds");
        let ois = registry::lookup("USD-SOFR-OIS").unwrap();
        let expected = par_calibration_instruments(
            ("USD-SOFR-OIS", &ois),
            valuation(),
            &[period("2Y"), period("5Y")],
            &[0.0410, 0.0430],
            1.0,
        )
        .unwrap();
        assert_eq!(calibration_instruments.len(), expected.len());
        for (a, b) in calibration_instruments.iter().zip(&expected) {
            assert_eq!(a.pillar, b.pillar);
            assert_eq!(a.quote, b.quote);
            assert_eq!(a.tenor, b.tenor);
            assert_eq!(a.instrument, b.instrument);
        }
        let (pinned, solves) =
            calibrate_recipe(&market, &usd(), &sheet, &CalibrationOptions::default())
                .expect("pins");
        assert_eq!(solves.len(), 1);
        let mut contents = pinned.contents();
        contents.sort();
        assert_eq!(
            contents,
            vec![
                ("discount", "USD".to_owned()),
                ("projection", "USD-SOFR".to_owned())
            ]
        );
        for calibration_instrument in &calibration_instruments {
            reprices(&pinned, calibration_instrument);
        }
    }

    /// A template the recipe does not list is refused naming the listed ones;
    /// a shape the template cannot take is refused naming the shape it takes.
    #[test]
    fn an_unlisted_template_and_a_wrong_shape_are_refused() {
        let market = MarketContext::new(valuation());
        let recipe = recipe_for(&usd()).expect("a shipped recipe");
        let foreign = QuoteSheet::new()
            .with_spelled("GBP-SONIA-OIS", "2Y", 0.04)
            .unwrap();
        let err =
            calibration_instruments_for(&recipe, &foreign, &market, 1.0).expect_err("unlisted");
        match &err {
            RecipeQuoteError::UnlistedTemplate {
                template, listed, ..
            } => {
                assert_eq!(template, "GBP-SONIA-OIS");
                assert!(listed.contains(&"USD-SOFR-DEPO".to_owned()), "{listed:?}");
            }
            other => panic!("{other}"),
        }
        let tenor_on_a_future = QuoteSheet::new()
            .with_spelled("USD-SOFR-3M-FUT", "3M", 96.0)
            .unwrap();
        let err = calibration_instruments_for(&recipe, &tenor_on_a_future, &market, 1.0)
            .expect_err("shape");
        assert!(
            matches!(&err, RecipeQuoteError::Shape { shape, takes, .. } if *shape == "tenor" && takes.contains("contract")),
            "{err}"
        );
        assert!(err.to_string().contains("contract code"), "{err}");
        let window_on_a_deposit = QuoteSheet::new().with(
            "USD-SOFR-DEPO",
            Locator::parse("2026-10-29 - 2026-12-10").unwrap(),
            0.04,
        );
        let err = calibration_instruments_for(&recipe, &window_on_a_deposit, &market, 1.0)
            .expect_err("shape");
        assert!(
            matches!(&err, RecipeQuoteError::Shape { shape, .. } if *shape == "window"),
            "{err}"
        );
    }

    /// A key with no recipe refuses by name; a bare market still carries the
    /// base for the keys it has.
    #[test]
    fn a_key_with_no_recipe_refuses_by_name() {
        let ron = CollateralSpec::Currency("RON".parse().unwrap());
        let err = calibrate_recipe(
            &MarketContext::new(valuation()),
            &ron,
            &QuoteSheet::new(),
            &CalibrationOptions::default(),
        )
        .expect_err("no recipe");
        assert!(matches!(err, CalibrationError::Recipe(_)), "{err}");
        assert!(err.to_string().contains("RON"), "{err}");
    }
}

mod fx_recipes {
    use super::*;
    use helixrs::QuoteSheet;
    use helixrs::calibration_instruments_for;
    use helixrs::statics::recipes::CurveRecipe;

    /// A blended EUR-under-USD recipe — FX swaps to one year, basis swaps
    /// beyond — binds its sheet to one ladder in sheet order.
    #[test]
    fn the_blended_recipe_executes_through_one_ladder() {
        let recipe = CurveRecipe::new("EUR")
            .with_fx_swaps("EUR-USD-FXSWAP")
            .unwrap()
            .with_basis("EUR-USD-ESTR-SOFR-BASIS")
            .unwrap();
        assert!(!recipe.is_fx_implied(), "a blend is not an all-FX recipe");
        let fx = helixrs::FxRates::from_quotes(&[(
            helixrs::CurrencyPair::new("EUR".parse().unwrap(), "USD".parse().unwrap()),
            1.08,
        )])
        .unwrap();
        let market = MarketContext::new(valuation()).with_fx_rates(fx);
        let sheet = QuoteSheet::new()
            .with_spelled("EUR-USD-FXSWAP", "3M", 1.0855)
            .unwrap()
            .with_spelled("EUR-USD-FXSWAP", "6M", 1.0910)
            .unwrap()
            .with_spelled("EUR-USD-FXSWAP", "1Y", 1.1010)
            .unwrap()
            .with_spelled("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0012)
            .unwrap()
            .with_spelled("EUR-USD-ESTR-SOFR-BASIS", "3Y", -0.0015)
            .unwrap();
        let calibration_instruments =
            calibration_instruments_for(&recipe, &sheet, &market, 1_000_000.0).expect("binds");
        assert_eq!(calibration_instruments.len(), 5);
        assert!(matches!(
            *calibration_instruments[0].instrument,
            AnyInstrument::FxSwap(_)
        ));
        assert!(matches!(
            *calibration_instruments[3].instrument,
            AnyInstrument::CrossCurrency(_)
        ));
        assert!(
            calibration_instruments
                .windows(2)
                .all(|w| w[0].pillar < w[1].pillar)
        );
        // The FX calibration instruments carry the outright as quoted in the template's pair.
        assert_eq!(calibration_instruments[0].quote, 1.0855);
    }
}

/// A sheet built from rows is the sheet the fold builds, and a spelling that
/// is no locator is refused as the fold refuses it.
#[test]
fn a_sheet_builds_from_rows() {
    use helixrs::calibration::QuoteSheet;
    let rows = [
        ("USD-SOFR-OIS", "2Y", 0.0410),
        ("USD-SOFR-OIS", "5Y", 0.0430),
        ("USD-SOFR-OIS", "10Y", 0.0480),
    ];
    let folded = rows
        .iter()
        .try_fold(QuoteSheet::new(), |s, (t, l, q)| s.with_spelled(t, l, *q))
        .expect("spelled");
    assert_eq!(QuoteSheet::from_rows(rows).expect("spelled"), folded);
    let bad = QuoteSheet::from_rows([("USD-SOFR-OIS", "5 years", 0.047)]).unwrap_err();
    assert_eq!(
        bad.to_string(),
        QuoteSheet::new()
            .with_spelled("USD-SOFR-OIS", "5 years", 0.047)
            .unwrap_err()
            .to_string()
    );
}
