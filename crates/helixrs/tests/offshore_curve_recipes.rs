//! The offshore (NDF-implied) discount, marked from NDF outrights through the
//! ordinary recipe verb against the settlement currency's curve and the spot;
//! and an NDS strip marking its index's projection against that discount held.
//!
//! The tests cover the two calibration instruments, the two roles, the shipped recipes
//! (discount-only), why NDS quotes mark the projection, the basis between the
//! offshore and onshore curves, and an FX swap with a cash-settled far leg.

use crate::common::d;
use std::sync::Arc;

use helixrs::PricingRiskFactors;
use helixrs::calibration::{QuoteSheet, calibrate_curve_helpers};
use helixrs::instruments::fx::{FxForward, FxSwap};
use helixrs::statics::calendars::center;
use helixrs::statics::conventions::BusinessDayConvention;
use helixrs::statics::recipes::{CurveRecipe, CurveRecipes, Role, collaterals, recipe_for};
use helixrs::statics::templates::registry::lookup;
use helixrs::statics::templates::{AnyTemplate, FxSwapTemplate};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{
    AnyInstrument, CalibrationOptions, CollateralSpec, CurrencyPair, Curve, CurveId,
    DayCountFraction, FxRates, Locator, MarketContext, PiecewiseDiscount, YieldCurve,
};
use jiff::civil::Date;

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn valuation() -> Date {
    d(2026, 10, 6)
}
fn months(n: i32) -> Period {
    Period::new(n, PeriodUnit::Month)
}
fn offshore(local: &str) -> CollateralSpec {
    CollateralSpec::under_csa(ccy(local), ccy("USD"))
}

fn flat(z: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2040, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"),
    ))
}

fn df(z: f64, date: Date) -> f64 {
    flat(z).view::<f64>().discount(date).expect("df")
}

/// USD at 4.2%, the local index's projection, the USD/local spot — and, when
/// `offshore_z` is given, the local currency's discount under USD at it.
fn market(local: &str, index: &str, spot: f64, offshore_z: Option<f64>) -> MarketContext {
    let mut m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.042))
        .with_projection(index, flat(0.029))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("USD"), ccy(local)), spot)])
                .expect("quotes"),
        );
    if let Some(z) = offshore_z {
        m = m.with_discount(offshore(local), flat(z));
    }
    m
}

/// The NDF outright for `tenor` on `ndf`, local per USD, read off the truth:
/// the spot quote, settling on its spot date, carried back to today and out
/// to the forward's value date at the two discount curves.
fn ndf_outright(ndf: &str, tenor: Period, spot: f64, offshore_z: f64) -> f64 {
    let f = lookup(ndf)
        .expect("registered")
        .ndf(valuation(), tenor, 1.0, spot, false)
        .expect("drafts");
    let pair = CurrencyPair::new(f.base, f.quote);
    let settle = FxRates::from_quotes(&[(pair, spot)])
        .expect("quotes")
        .dated(valuation())
        .settlement(pair)
        .expect("dated");
    let today = spot * df(offshore_z, settle) / df(0.042, settle);
    today * df(0.042, f.value_date) / df(offshore_z, f.value_date)
}

/// The NDS par rate for `tenor` on `nds` on the truth market.
fn nds_par(nds: &str, tenor: Period, truth: &MarketContext) -> f64 {
    lookup(nds)
        .expect("registered")
        .nds(valuation(), tenor, 1.0e8, 0.03, false)
        .expect("drafts")
        .par_rate(truth)
        .expect("a par rate")
}

/// NDF outrights to 3Y on `ndf`, off a truth whose offshore curve is flat at
/// `offshore_z`.
fn ndf_sheet(ndf: &str, spot: f64, offshore_z: f64) -> QuoteSheet {
    [1, 3, 6, 12, 24, 36]
        .into_iter()
        .fold(QuoteSheet::new(), |sheet, m| {
            sheet.with(
                ndf,
                Locator::Tenor(months(m)),
                ndf_outright(ndf, months(m), spot, offshore_z),
            )
        })
}

/// NDS par rates at 2Y–10Y on `nds`, off `truth`.
fn nds_sheet(nds: &str, truth: &MarketContext) -> QuoteSheet {
    [2, 3, 5, 10]
        .into_iter()
        .fold(QuoteSheet::new(), |sheet, y| {
            sheet.with(
                nds,
                Locator::Tenor(months(12 * y)),
                nds_par(nds, months(12 * y), truth),
            )
        })
}

// --- an FX swap takes a cash-settled far leg ------------------------------------

#[test]
fn a_swap_takes_a_cash_settled_far_leg() {
    let near = FxForward::new(ccy("USD"), ccy("KRW"), -1.0e6, 1_385.0, valuation());
    let far_physical = FxForward::new(ccy("USD"), ccy("KRW"), 1.0e6, 1_370.0, d(2027, 1, 8));
    let far_cash = far_physical
        .clone()
        .cash_settled("FX-USDKRW", d(2027, 1, 6), ccy("USD"))
        .expect("cash-settled");
    let keys =
        |f: FxForward| f.with_collateral(CollateralSpec::Currency(ccy("USD")), offshore("KRW"));
    let cash = FxSwap::new(keys(near.clone()), keys(far_cash)).expect("builds");
    let physical = FxSwap::new(keys(near), keys(far_physical)).expect("builds");
    let m = market("KRW", "KRW-CD-3M", 1_385.0, Some(0.031));
    let a = AnyInstrument::FxSwap(cash).npv(&m).expect("prices");
    let b = AnyInstrument::FxSwap(physical).npv(&m).expect("prices");
    assert!((a - b).abs() < 1e-6, "{a} vs {b}");
}

// --- the calibration instruments ------------------------------------------------------------------

#[test]
fn the_ndf_calibration_instrument_solves_the_ndf_implied_discount() {
    let ndf = lookup("KRW-USD-NDF").expect("registered");
    let q = ndf_outright("KRW-USD-NDF", months(3), 1_385.0, 0.031);
    let calibration_instrument = helixrs::products::ndf_calibration_instrument(
        "KRW-USD-NDF",
        &ndf,
        valuation(),
        months(3),
        helixrs::products::FxSwapQuote::Outright(q),
        1.0,
        1_385.0,
    )
    .expect("a calibration instrument");
    assert_eq!(calibration_instrument.pillar, d(2027, 1, 8));
    let AnyInstrument::FxSwap(swap) = &*calibration_instrument.instrument else {
        panic!("an FX swap")
    };
    let helixrs::Settlement::Cash {
        index, fixing_date, ..
    } = &swap.far().settlement
    else {
        panic!("a cash-settled far leg")
    };
    assert_eq!(index, &"FX-USDKRW".into());
    assert_eq!(*fixing_date, d(2027, 1, 6));
    // Turned to quote KRW as base, as an FX-swap calibration instrument's foreign leg is: the
    // curve under solve is the foreign discount. Its quote is the swap's own
    // far rate, USD per KRW.
    let factors = calibration_instrument
        .instrument
        .risk_factors()
        .expect("declares");
    assert_eq!(factors.discount, &CollateralSpec::Currency(ccy("USD")));
    assert_eq!(factors.foreign_discount, Some(&offshore("KRW")));
    assert!((calibration_instrument.quote - 1.0 / q).abs() < 1e-15);
    // At its quote it is worth nothing on the truth.
    let truth = market("KRW", "KRW-CD-3M", 1_385.0, Some(0.031));
    let value = calibration_instrument
        .instrument
        .npv(&truth)
        .expect("prices");
    assert!(value.abs() < 1e-8, "{value}");
    // Points and outright are one quote.
    let by_points = helixrs::products::ndf_calibration_instrument(
        "KRW-USD-NDF",
        &ndf,
        valuation(),
        months(3),
        helixrs::products::FxSwapQuote::Points(q - 1_385.0),
        1.0,
        1_385.0,
    )
    .expect("a calibration instrument");
    assert_eq!(by_points.pillar, calibration_instrument.pillar);
    assert_eq!(by_points.quote, calibration_instrument.quote);
    assert_eq!(by_points.instrument, calibration_instrument.instrument);
}

#[test]
fn the_fx_swap_calibration_instrument_and_the_ndf_calibration_instrument_solve_one_curve() {
    // An FX-swap template on KRW against USD, on the NDF's joint calendar.
    let fx_swap = AnyTemplate::FxSwap(FxSwapTemplate {
        name: "KRW-USD-FXSWAP-TEST".to_owned(),
        foreign_ccy: "KRW".to_owned(),
        collateral_ccy: "USD".to_owned(),
        calendar: center("KRSE,USNY"),
        business_day_convention: BusinessDayConvention::ModifiedFollowing,
    });
    let q = ndf_outright("KRW-USD-NDF", months(3), 1_385.0, 0.031);
    let ndf_calibration_instrument = helixrs::products::ndf_calibration_instrument(
        "KRW-USD-NDF",
        &lookup("KRW-USD-NDF").expect("registered"),
        valuation(),
        months(3),
        helixrs::products::FxSwapQuote::Outright(q),
        1.0,
        1_385.0,
    )
    .expect("a calibration instrument");
    let swap_calibration_instrument = helixrs::products::fx_swap_calibration_instrument(
        "KRW-USD-FXSWAP-TEST",
        &fx_swap,
        valuation(),
        months(3),
        helixrs::products::FxSwapQuote::Outright(1.0 / q),
        1.0,
        1.0 / 1_385.0,
    )
    .expect("a calibration instrument");
    assert_eq!(
        ndf_calibration_instrument.pillar,
        swap_calibration_instrument.pillar
    );
    let base = market("KRW", "KRW-CD-3M", 1_385.0, None);
    let solve = |calibration_instrument| {
        let (m, _) = calibrate_curve_helpers(
            &base,
            &[calibration_instrument],
            &CalibrationOptions::default(),
        )
        .expect("solves");
        let (curve, _) = m
            .curve(&CurveId::Discount(offshore("KRW")))
            .expect("pinned");
        curve
            .view::<f64>()
            .discount(ndf_calibration_instrument.pillar)
            .expect("df")
    };
    let (a, b) = (
        solve(ndf_calibration_instrument.clone()),
        solve(swap_calibration_instrument),
    );
    assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    assert!((a - df(0.031, ndf_calibration_instrument.pillar)).abs() < 1e-10);
}

/// GBP, JPY and ZAR under USD each solve from FX-swap outrights on their own
/// registered template, quoted in USD per one foreign unit whichever way the
/// market quotes the pair, and every outright reprices.
#[test]
fn the_registered_fx_swap_templates_solve_their_currency_under_usd() {
    // (currency, template, the market's USD-per-foreign spot, the rate gap).
    for (local, code, spot, gap) in [
        ("GBP", "GBP-USD-FXSWAP", 1.3406, 0.001),
        ("JPY", "JPY-USD-FXSWAP", 1.0 / 157.94, 0.030),
        ("ZAR", "ZAR-USD-FXSWAP", 1.0 / 16.6031, -0.027),
    ] {
        let template = lookup(code).unwrap_or_else(|| panic!("{code} is registered"));
        CurveRecipe::new(local)
            .with_fx_swaps(code)
            .unwrap_or_else(|e| panic!("{code} is an FX-swap segment: {e}"));
        let calibration_instruments: Vec<_> = [1, 3, 6, 12, 24, 60]
            .into_iter()
            .map(|m| {
                let outright = spot * (gap * f64::from(m) / 12.0).exp();
                helixrs::products::fx_swap_calibration_instrument(
                    code,
                    &template,
                    valuation(),
                    months(m),
                    helixrs::products::FxSwapQuote::Outright(outright),
                    1.0e6,
                    spot,
                )
                .unwrap_or_else(|e| panic!("{code} {m}M: {e}"))
            })
            .collect();
        // The store holds the pair the market's way round: local per USD.
        let base = market(local, "USD-SOFR", 1.0 / spot, None);
        let (solved, _) = calibrate_curve_helpers(
            &base,
            &calibration_instruments,
            &CalibrationOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{code} solves: {e}"));
        solved
            .curve(&CurveId::Discount(offshore(local)))
            .unwrap_or_else(|| panic!("{local} under USD is pinned"));
        for calibration_instrument in &calibration_instruments {
            let value = calibration_instrument
                .instrument
                .npv(&solved)
                .expect("prices");
            assert!(
                value.abs() < 1e-6,
                "{code} {}: {value}",
                calibration_instrument.pillar
            );
        }
    }
    // The market's own direction, JPY per USD, is not this template's unit.
    let turned = helixrs::products::fx_swap_calibration_instrument(
        "JPY-USD-FXSWAP",
        &lookup("JPY-USD-FXSWAP").expect("registered"),
        valuation(),
        months(3),
        helixrs::products::FxSwapQuote::Outright(156.76),
        1.0e6,
        1.0 / 157.94,
    )
    .expect_err("JPY per USD is refused");
    assert!(turned.to_string().contains("not an outright"), "{turned}");
    assert!(lookup("CHF-USD-FXSWAP").is_none());
}

/// A pillar's far date counts from the pair's own spot date: USD/TRY settles
/// the next business day, EUR/USD two days on.
#[test]
fn an_fx_swap_pillar_is_dated_from_the_pairs_spot_date() {
    let wednesday = d(2026, 11, 18);
    let far = |code: &str, spot: f64| {
        helixrs::products::fx_swap_calibration_instrument(
            code,
            &lookup(code).expect("registered"),
            wednesday,
            months(3),
            helixrs::products::FxSwapQuote::Outright(spot),
            1.0,
            spot,
        )
        .expect("a calibration instrument")
        .pillar
    };
    // Spot Thursday 19 November, three months on.
    assert_eq!(far("TRY-USD-FXSWAP", 1.0 / 50.44), d(2027, 2, 19));
    // Spot Friday 20 November; 20 February is a Saturday.
    assert_eq!(far("EUR-USD-FXSWAP", 1.12), d(2027, 2, 22));
    // The market's spot store dates the pair the same way.
    for (base, quote, settles) in [
        ("USD", "TRY", d(2026, 11, 19)),
        ("EUR", "USD", d(2026, 11, 20)),
    ] {
        let pair = CurrencyPair::new(ccy(base), ccy(quote));
        let dated = FxRates::from_quotes(&[(pair, 1.0)])
            .expect("quotes")
            .dated(wednesday);
        assert_eq!(dated.settlement(pair), Some(settles), "{base}/{quote}");
    }
}

#[test]
fn the_nds_calibration_instrument_reprices_its_swap() {
    let truth = market("KRW", "KRW-CD-3M", 1_385.0, Some(0.031));
    let quote = nds_par("KRW-CD-NDS", months(24), &truth);
    let nds = lookup("KRW-CD-NDS").expect("registered");
    let calibration_instrument = helixrs::products::nds_calibration_instrument(
        "KRW-CD-NDS",
        &nds,
        valuation(),
        months(24),
        quote,
        1.0,
    )
    .expect("a calibration instrument");
    assert_eq!(
        Some(calibration_instrument.pillar),
        calibration_instrument.instrument.final_payment_date()
    );
    let par = calibration_instrument
        .instrument
        .par_rate(&truth)
        .expect("a par rate");
    assert!((par - quote).abs() < 1e-12, "{par} vs {quote}");
    // A template of another family is refused by name.
    let err = helixrs::products::nds_calibration_instrument(
        "KRW-USD-NDF",
        &lookup("KRW-USD-NDF").expect("registered"),
        valuation(),
        months(24),
        quote,
        1.0,
    )
    .expect_err("an NDF builds no NDS calibration instrument");
    assert!(err.to_string().contains("NDS"), "{err}");
}

// --- the roles and the shipped recipes ------------------------------------------

#[test]
fn the_roles_check_their_families() {
    let nds_as_ndf = CurveRecipe::new("KRW")
        .with_ndf("KRW-CD-NDS")
        .expect_err("refused");
    assert!(nds_as_ndf.to_string().contains("NDF"), "{nds_as_ndf}");
    let ndf_as_strip = CurveRecipe::new("KRW")
        .with_nds_strip("KRW-CD-3M", "KRW-USD-NDF")
        .expect_err("refused");
    assert!(ndf_as_strip.to_string().contains("NDS"), "{ndf_as_strip}");
}

const OFFSHORE: [(&str, &str); 10] = [
    ("KRW", "KRW-USD-NDF"),
    ("INR", "INR-USD-NDF"),
    ("CNY", "CNY-USD-NDF"),
    ("TWD", "TWD-USD-NDF"),
    ("CLP", "CLP-USD-NDF"),
    ("COP", "COP-USD-NDF"),
    ("BRL", "BRL-USD-NDF"),
    ("MYR", "MYR-USD-NDF"),
    ("IDR", "IDR-USD-NDF"),
    ("PHP", "PHP-USD-NDF"),
];

#[test]
fn the_offshore_table_is_pinned_and_projection_free() {
    for (local, ndf) in OFFSHORE {
        let recipe = recipe_for(&offshore(local)).expect("shipped");
        let segments: Vec<(Role, &str)> = recipe
            .discount()
            .iter()
            .map(|s| (s.role, s.template.as_str()))
            .collect();
        assert_eq!(segments, vec![(Role::Ndf, ndf)], "{local}");
        assert_eq!(recipe.projection_indices().count(), 0, "{local}");
    }
    // THB has no EMTA NDF template, so no offshore recipe.
    assert!(recipe_for(&offshore("THB")).is_none());
}

#[test]
fn exactly_ten_recipes_were_added() {
    // The rows other than the offshore ones (EUR under USD among them, as
    // the one curve the EUR/USD collateral market is solved as), and the ten
    // offshore keys.
    let before = [
        ("USD", "USD"),
        ("EUR", "EUR"),
        ("GBP", "GBP"),
        ("EUR", "USD"),
        ("USD", "EUR"),
        ("TRY", "USD"),
        ("RON", "EUR"),
        ("JPY", "JPY"),
        ("CHF", "CHF"),
        ("CAD", "CAD"),
        ("AUD", "AUD"),
        ("NZD", "NZD"),
        ("TRY", "TRY"),
        ("ZAR", "ZAR"),
        ("ILS", "ILS"),
        ("INR", "INR"),
        ("NOK", "NOK"),
        ("SEK", "SEK"),
        ("MXN", "MXN"),
        ("HKD", "HKD"),
        ("SGD", "SGD"),
        ("DKK", "DKK"),
        ("THB", "THB"),
        ("KRW", "KRW"),
        ("PLN", "PLN"),
        ("HUF", "HUF"),
        ("CZK", "CZK"),
    ];
    let mut expected: Vec<CollateralSpec> = before
        .iter()
        .map(|(cf, col)| CollateralSpec::under_csa(ccy(cf), ccy(col)))
        .collect();
    expected.extend(OFFSHORE.iter().map(|(local, _)| offshore(local)));
    assert_eq!(collaterals(), expected);
    for key in collaterals().iter().take(before.len()) {
        let recipe = recipe_for(key).expect("shipped");
        assert!(
            recipe
                .discount()
                .iter()
                .all(|s| !matches!(s.role, Role::Ndf | Role::Nds)),
            "{key}"
        );
    }
}

#[test]
fn a_projection_on_an_offshore_recipe_is_refused() {
    let with_projection = recipe_for(&offshore("KRW"))
        .expect("shipped")
        .with_telescoping("KRW-CD-3M");
    let mut recipes = CurveRecipes::with_defaults();
    assert!(recipes.insert(offshore("KRW"), with_projection).is_err());
}

// --- binding the sheets ---------------------------------------------------------

#[test]
fn an_ndf_sheet_marks_the_offshore_discount() {
    let sheet = ndf_sheet("KRW-USD-NDF", 1_385.0, 0.031);
    let base = market("KRW", "KRW-CD-3M", 1_385.0, None);
    let calibration_instruments = base
        .recipe_calibration_instruments(&offshore("KRW"), &sheet)
        .expect("binds");
    assert!(
        calibration_instruments
            .iter()
            .all(|r| matches!(*r.instrument, AnyInstrument::FxSwap(_)))
    );
    let marked = base
        .with_recipe_quotes(offshore("KRW"), &sheet)
        .expect("marks");
    let (curve, _) = marked
        .curve(&CurveId::Discount(offshore("KRW")))
        .expect("pinned");
    for calibration_instrument in &calibration_instruments {
        let value = calibration_instrument
            .instrument
            .npv(&marked)
            .expect("prices");
        assert!(
            value.abs() < 1e-9,
            "{}: {value}",
            calibration_instrument.pillar
        );
        let solved = curve
            .view::<f64>()
            .discount(calibration_instrument.pillar)
            .expect("df");
        assert!(
            (solved - df(0.031, calibration_instrument.pillar)).abs() < 1e-10,
            "{}",
            calibration_instrument.pillar
        );
    }
    // A date locator is refused by shape.
    let dated = QuoteSheet::new()
        .with_spelled("KRW-USD-NDF", "2027-01-08", 1_370.0)
        .expect("a locator");
    let err = base
        .recipe_calibration_instruments(&offshore("KRW"), &dated)
        .expect_err("a tenor only");
    assert!(err.to_string().contains("tenor"), "{err}");
}

#[test]
fn an_nds_strip_marks_the_projection_against_the_held_discount() {
    // The truth: KRW CD at 2.9%, the offshore curve at 3.1%.
    let truth = market("KRW", "KRW-CD-3M", 1_385.0, Some(0.031));
    let sheet = nds_sheet("KRW-CD-NDS", &truth);
    // The KRW recipe overlaid with the strip; the offshore discount held.
    let strip = CurveRecipe::new("KRW")
        .with_nds_strip("KRW-CD-3M", "KRW-CD-NDS")
        .expect("an NDS strip");
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert(CollateralSpec::Currency(ccy("KRW")), strip)
        .expect("an own-currency recipe");
    let peers = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.042))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("USD"), ccy("KRW")), 1_385.0)])
                .expect("quotes"),
        )
        .with_recipes(recipes);
    let held = peers.clone().with_discount(offshore("KRW"), flat(0.031));
    let marked = held
        .with_recipe_quotes(CollateralSpec::Currency(ccy("KRW")), &sheet)
        .expect("marks");
    let (projection, _) = marked
        .curve(&CurveId::Projection("KRW-CD-3M".to_owned()))
        .expect("pinned");
    let calibration_instruments = marked
        .recipe_calibration_instruments(&CollateralSpec::Currency(ccy("KRW")), &sheet)
        .expect("binds");
    for calibration_instrument in &calibration_instruments {
        assert!(calibration_instrument.solves_projection);
        let par = calibration_instrument
            .instrument
            .par_rate(&marked)
            .expect("par");
        // Every calibration instrument to the same tolerance: the one valued in dollars per won
        // of notional included.
        assert!(
            (par - calibration_instrument.quote).abs() < 1e-12,
            "{}: {par} vs {}",
            calibration_instrument.pillar,
            calibration_instrument.quote
        );
        let solved = projection
            .view::<f64>()
            .discount(calibration_instrument.pillar)
            .expect("df");
        assert!(
            (solved - df(0.029, calibration_instrument.pillar)).abs() < 1e-12,
            "{}: {solved} vs {}",
            calibration_instrument.pillar,
            df(0.029, calibration_instrument.pillar)
        );
    }
    // The offshore discount is a peer the strip needs, named when absent.
    let err = peers
        .with_recipe_quotes(CollateralSpec::Currency(ccy("KRW")), &sheet)
        .expect_err("a missing peer");
    assert!(err.to_string().contains("KRW-CSA-USD"), "{err}");
}

#[test]
fn an_ndf_recipe_needs_its_peers() {
    let sheet = ndf_sheet("KRW-USD-NDF", 1_385.0, 0.031);
    let no_usd = MarketContext::new(valuation()).with_fx_rates(
        FxRates::from_quotes(&[(CurrencyPair::new(ccy("USD"), ccy("KRW")), 1_385.0)])
            .expect("quotes"),
    );
    let no_spot = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(ccy("USD")), flat(0.042));
    for (m, names) in [(no_usd, "USD"), (no_spot, "KRW-USD-NDF")] {
        let err = m
            .with_recipe_quotes(offshore("KRW"), &sheet)
            .expect_err("a missing peer");
        assert!(err.to_string().contains(names), "{names}: {err}");
    }
}

#[test]
fn binding_offshore_leaves_the_onshore_projection_alone() {
    let sheet = ndf_sheet("INR-USD-NDF", 88.25, 0.052);
    let base = market("INR", "INR-MIBOR", 88.25, None);
    let (onshore, _) = base
        .curve(&CurveId::Projection("INR-MIBOR".to_owned()))
        .expect("held");
    let marked = base
        .with_recipe_quotes(offshore("INR"), &sheet)
        .expect("marks");
    let (after, _) = marked
        .curve(&CurveId::Projection("INR-MIBOR".to_owned()))
        .expect("still held");
    assert!(
        Arc::ptr_eq(&onshore, &after),
        "the onshore pin was replaced"
    );
    assert!(marked.curve(&CurveId::Discount(offshore("INR"))).is_some());
}

#[test]
fn nds_quotes_identify_the_projection_not_the_discount() {
    // The onshore curve, here the index's projection at 2.9%; the offshore
    // curve equal to it, and 50 bp below it.
    let equal = market("KRW", "KRW-CD-3M", 1_385.0, Some(0.029));
    let below = market("KRW", "KRW-CD-3M", 1_385.0, Some(0.024));
    let swap = lookup("KRW-CD-NDS")
        .expect("registered")
        .nds(valuation(), months(60), 1.0e10, 0.035, false)
        .expect("drafts");
    let (a, b) = (
        swap.npv(&below).expect("prices"),
        swap.npv(&equal).expect("prices"),
    );
    assert!((a - b).abs() > 1.0, "{a} vs {b}");
    // Every payment of both legs converts by one factor, so the discount only
    // reweights the periods: the par rate barely moves.
    let (pa, pb) = (
        swap.par_rate(&below).expect("par"),
        swap.par_rate(&equal).expect("par"),
    );
    assert!((pa - pb).abs() < 1e-5, "{pa} vs {pb}");
}
