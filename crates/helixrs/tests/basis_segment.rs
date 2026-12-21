//! A basis segment is a declared pillar kind that
//! may follow an FX-forward segment, and its calibration instruments are built from the template
//! it names.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::statics::recipes::{CurveRecipe, CurveRecipes, Role};
use helixrs::statics::templates::xccy::eur_usd_estr_sofr_basis_q;
use helixrs::{
    AnyInstrument, CalibrationInstrument, CalibrationInstrumentBuildError, CollateralSpec,
    CrossCurrencySwap, CurrencyPair, Curve, DayCountFraction, FxRates, MarketContext, Period,
    PeriodUnit, PiecewiseDiscount, Priceable, PricingRiskFactors, calibrate_cross_currency_on,
    cross_currency_calibration_instruments,
};
use jiff::civil::Date;

const TEMPLATE: &str = "EUR-USD-ESTR-SOFR-BASIS";
const EUR_NOTIONAL: f64 = 90_000_000.0;
const FX_RATE: f64 = 1.0 / 0.9;
const EUR_UNDER_USD: &str = "EUR-CSA-USD";

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn years(n: i32) -> Period {
    Period::new(n, PeriodUnit::Year)
}
fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = (2027..=2034)
        .map(|y| {
            let date = d(y, 1, 1);
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
    )
}
fn fx() -> FxRates {
    FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), FX_RATE)]).expect("well formed")
}
fn market(eur_under_usd: Curve) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.04)))
        .with_discount(
            CollateralSpec::Named(EUR_UNDER_USD.to_owned()),
            Arc::new(eur_under_usd),
        )
        .with_projection("USD-SOFR", Arc::new(flat(0.04)))
        .with_projection("EUR-ESTR", Arc::new(flat(0.028)))
        .with_fx_rates(fx())
}
fn with_view<T>(
    product: &CrossCurrencySwap,
    market: &MarketContext,
    read: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    read(&resolved)
}
/// The hand-built ladder the collateral-curve test used, at the fair bases.
fn by_hand(quotes: &[f64]) -> Vec<CalibrationInstrument> {
    let t = eur_usd_estr_sofr_basis_q();
    let spot = helixrs::spot_effective_date(
        &t.leg1.calendar,
        valuation(),
        t.spot_lag,
        t.leg1.business_day_convention,
    );
    quotes
        .iter()
        .enumerate()
        .map(|(i, q)| {
            // Unadjusted: the schedule rolls the termination by the leg's own
            // convention and seeds its end-of-month roll from it.
            let termination = t.leg1.calendar.advance(
                spot,
                years(i32::try_from(i).expect("five") + 1),
                helixrs::BusinessDayConvention::Unadjusted,
                false,
            );
            let swap =
                CrossCurrencySwap::from_template(&t, spot, termination, EUR_NOTIONAL, FX_RATE, *q)
                    .expect("builds");
            let instrument = AnyInstrument::CrossCurrency(Box::new(swap));
            let pillar = instrument.final_payment_date().expect("dated");
            CalibrationInstrument::spread(pillar, instrument, *q)
        })
        .collect()
}
fn fair_bases() -> Vec<f64> {
    let known = market(flat(0.025));
    by_hand(&[0.0; 5])
        .into_iter()
        .map(|r| {
            let AnyInstrument::CrossCurrency(s) = &*r.instrument else {
                panic!("a cross-currency calibration instrument")
            };
            with_view(s, &known, |v| s.par_spread(v).expect("prices"))
        })
        .collect()
}

#[test]
fn a_blended_declaration_reads_back_both_segments() {
    let recipe = CurveRecipe::new("EUR")
        .with_fx_swaps("EUR-USD-FXSWAP")
        .unwrap()
        .with_basis(TEMPLATE)
        .unwrap();
    assert_eq!(recipe.discount().len(), 2);
    assert_eq!(recipe.fx_swaps_segment(), Some("EUR-USD-FXSWAP"));
    assert_eq!(recipe.segment(Role::Basis), Some(TEMPLATE));
    assert!(!recipe.is_fx_implied(), "a blended curve is not FX-implied");
    let mut book = CurveRecipes::with_defaults();
    book.insert(
        CollateralSpec::Named(EUR_UNDER_USD.to_owned()),
        recipe.clone(),
    )
    .expect("a cross key with no projection and no policy path");
    assert_eq!(
        book.resolve(&CollateralSpec::Named(EUR_UNDER_USD.to_owned())),
        Some(recipe)
    );
    // An FX-swap-only recipe has no basis segment; a basis-only one has.
    assert!(
        CurveRecipe::new("EUR")
            .with_fx_swaps("EUR-USD-FXSWAP")
            .unwrap()
            .segment(Role::Basis)
            .is_none()
    );
    assert!(
        CurveRecipe::new("EUR")
            .with_basis(TEMPLATE)
            .unwrap()
            .segment(Role::Basis)
            .is_some()
    );
}

#[test]
fn the_builder_reproduces_the_hand_built_ladder() {
    let quotes = fair_bases();
    let tenors: Vec<Period> = (1..=5).map(years).collect();
    let built = cross_currency_calibration_instruments(
        TEMPLATE,
        valuation(),
        &tenors,
        &quotes,
        EUR_NOTIONAL,
        FX_RATE,
    )
    .expect("builds");
    let hand = by_hand(&quotes);
    assert_eq!(built.len(), hand.len());
    let known = market(flat(0.025));
    for (b, h) in built.iter().zip(&hand) {
        assert_eq!(b.pillar, h.pillar);
        assert_eq!(b.quote, h.quote);
        let (AnyInstrument::CrossCurrency(bs), AnyInstrument::CrossCurrency(hs)) =
            (&*b.instrument, &*h.instrument)
        else {
            panic!("cross-currency calibration instruments")
        };
        assert_eq!(bs, hs, "the same swap, term for term");
        assert_eq!(
            with_view(bs, &known, |v| bs.npv(v).expect("prices")),
            with_view(hs, &known, |v| hs.npv(v).expect("prices"))
        );
    }
    let out = calibrate_cross_currency_on(
        &helixrs::MarketContext::new(valuation()).with_fx_rates(fx().clone()),
        &built,
        &flat(0.04),
        &flat(0.04),
        Some(helixrs::Upstream::from(&flat(0.028))),
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    for (calibration_instrument, log_df) in built.iter().zip(out.curve.parameters()) {
        let t =
            DayCountFraction::Act365Fixed.year_fraction(valuation(), calibration_instrument.pillar);
        assert!(
            (log_df + 0.025 * t).abs() < 1e-9,
            "{}: {log_df}",
            calibration_instrument.pillar
        );
    }
}

#[test]
fn a_mismatch_or_a_wrong_template_is_refused() {
    let err = cross_currency_calibration_instruments(
        TEMPLATE,
        valuation(),
        &[years(1)],
        &[0.0, 0.0],
        1.0,
        1.0,
    )
    .expect_err("refuses");
    assert!(matches!(
        err,
        CalibrationInstrumentBuildError::CountMismatch {
            tenors: 1,
            quotes: 2
        }
    ));
    let err = cross_currency_calibration_instruments(
        "EUR-ESTR-OIS",
        valuation(),
        &[years(1)],
        &[0.0],
        1.0,
        1.0,
    )
    .expect_err("refuses");
    assert!(
        matches!(
            err,
            CalibrationInstrumentBuildError::NotCrossCurrency { .. }
        ),
        "{err}"
    );
    assert!(err.to_string().contains("EUR-ESTR-OIS"), "{err}");
    let err = cross_currency_calibration_instruments(
        "NO-SUCH-TEMPLATE",
        valuation(),
        &[years(1)],
        &[0.0],
        1.0,
        1.0,
    )
    .expect_err("refuses");
    assert!(
        matches!(err, CalibrationInstrumentBuildError::UnknownTemplate { .. }),
        "{err}"
    );
}
