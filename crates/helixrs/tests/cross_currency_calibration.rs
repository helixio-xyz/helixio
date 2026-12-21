//! A collateral discount curve calibrates from
//! cross-currency basis calibration instruments.
//!
//! The fixture is the cross-currency one: valuation 2026-01-01, flat USD
//! discount and projection at 4%, EUR projection at 2.8%, EUR per USD 0.90,
//! and the EUR/USD ESTR–SOFR basis template. A known flat 2.5% EUR-under-USD
//! curve is the answer; its own fair bases are the quotes; the ladder must find
//! it back — constant-notional and MtM-resetting alike.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::statics::templates::xccy::eur_usd_estr_sofr_basis_q;
use helixrs::{
    AnyInstrument, Calibrated, CalibrationError, CalibrationInstrument, CollateralSpec,
    CrossCurrencySwap, CurrencyPair, Curve, DayCountFraction, FxRates, MarketContext,
    PiecewiseDiscount, Priceable, PricingRiskFactors, calibrate_cross_currency_on,
};
use jiff::civil::Date;

const EUR_NOTIONAL: f64 = 90_000_000.0;
const FX_SPOT: f64 = 0.9; // EUR per USD
const FX_RATE: f64 = 1.0 / FX_SPOT; // USD per EUR, the template's convention
const EUR_UNDER_USD: &str = "EUR-CSA-USD";
const USD_DISC: f64 = 0.040;
const USD_PROJ: f64 = 0.040;
const EUR_PROJ: f64 = 0.028;
const EUR_UNDER_USD_ZERO: f64 = 0.025;

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn tau(date: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(valuation(), date)
}
/// A flat continuously-compounded curve on yearly pillars: log-linear in the
/// discount factor, so exactly the shape a log-linear ladder solves for.
fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = (2027..=2034)
        .map(|y| {
            let date = d(y, 1, 1);
            (date, (-z * tau(date)).exp())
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
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(USD_DISC)))
        .with_discount(
            CollateralSpec::Named(EUR_UNDER_USD.to_owned()),
            Arc::new(eur_under_usd),
        )
        .with_projection("USD-SOFR", Arc::new(flat(USD_PROJ)))
        .with_projection("EUR-ESTR", Arc::new(flat(EUR_PROJ)))
        .with_fx_rates(fx())
}
fn templated(years: i32, spread: f64, resetting: bool) -> CrossCurrencySwap {
    let mut s = CrossCurrencySwap::from_template(
        &eur_usd_estr_sofr_basis_q(),
        d(2026, 1, 6),
        d(2026 + years, 1, 6),
        EUR_NOTIONAL,
        FX_RATE,
        spread,
    )
    .expect("a floating-floating template");
    if !resetting {
        s.resetting_leg = None;
    }
    s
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
/// Five calibration instruments, 1Y to 5Y, each at its fair basis on the known curve.
fn ladder(resetting: bool) -> Vec<CalibrationInstrument> {
    let known = market(flat(EUR_UNDER_USD_ZERO));
    (1..=5)
        .map(|years| {
            let fair = with_view(&templated(years, 0.0, resetting), &known, |v| {
                templated(years, 0.0, resetting)
                    .par_spread(v)
                    .expect("prices")
            });
            let swap = templated(years, fair, resetting);
            let instrument = AnyInstrument::CrossCurrency(Box::new(swap));
            let pillar = instrument.final_payment_date().expect("two legs pay");
            CalibrationInstrument::spread(pillar, instrument, fair)
        })
        .collect()
}
fn solve(
    calibration_instruments: &[CalibrationInstrument],
    fx: &FxRates,
) -> Result<Calibrated, CalibrationError> {
    calibrate_cross_currency_on(
        &helixrs::MarketContext::new(valuation()).with_fx_rates(fx.clone()),
        calibration_instruments,
        &flat(USD_DISC),
        &flat(USD_PROJ),
        Some(helixrs::Upstream::from(&flat(EUR_PROJ))),
        &helixrs::CalibrationOptions::default(),
    )
}
fn assert_recovers(out: &Calibrated, calibration_instruments: &[CalibrationInstrument]) {
    for (calibration_instrument, log_df) in
        calibration_instruments.iter().zip(out.curve.parameters())
    {
        let expected = -EUR_UNDER_USD_ZERO * tau(calibration_instrument.pillar);
        assert!(
            (log_df - expected).abs() < 1e-9,
            "pillar {}: solved log DF {log_df} vs known {expected}",
            calibration_instrument.pillar
        );
    }
    let solved = market(Curve::Piecewise(out.curve.clone()));
    for calibration_instrument in calibration_instruments {
        let AnyInstrument::CrossCurrency(swap) = &*calibration_instrument.instrument else {
            panic!("a cross-currency calibration instrument")
        };
        let value = with_view(swap, &solved, |v| swap.npv(v).expect("prices"));
        assert!(
            value.abs() < 1e-4,
            "calibration instrument {} reprices to {value}",
            calibration_instrument.pillar
        );
    }
}

#[test]
fn the_ladder_recovers_the_collateral_curve_its_quotes_came_from() {
    let calibration_instruments = ladder(false);
    let out = solve(&calibration_instruments, &fx()).expect("solves");
    assert_eq!(out.solves.len(), 5);
    assert_recovers(&out, &calibration_instruments);
}

#[test]
fn a_resetting_calibration_instrument_solves_the_same_curve() {
    let calibration_instruments = ladder(true);
    let out = solve(&calibration_instruments, &fx()).expect("solves");
    assert_recovers(&out, &calibration_instruments);
}

#[test]
fn the_collateral_ladder_carries_provenance() {
    let calibration_instruments = ladder(false);
    let out = solve(&calibration_instruments, &fx()).expect("solves");
    let ladder = out
        .provenance
        .ladder()
        .expect("log-linear reports adjoints");
    assert_eq!(ladder.entries().len(), 5);
    assert_eq!(ladder.jacobian().len(), 5, "one row per pillar");
    assert!(ladder.jacobian().iter().all(|row| row.len() == 5), "square");
    for (entry, calibration_instrument) in ladder.entries().iter().zip(&calibration_instruments) {
        assert_eq!(entry.maturity, calibration_instrument.pillar);
        assert_eq!(entry.quote, calibration_instrument.quote);
    }
}

#[test]
fn a_missing_fx_pair_fails_by_name() {
    let calibration_instruments = ladder(false);
    let err = solve(&calibration_instruments, &FxRates::new()).expect_err("refuses");
    let text = err.to_string();
    assert!(
        text.contains("EUR") && text.contains("USD"),
        "the error names the pair: {text}"
    );
}

// --- a fixed-float ladder needs no domestic curve ------------------------------

mod fixed_float {
    use super::*;
    use helixrs::statics::templates::xccy::try_usd_ccs;

    const USDTRY: f64 = 41.0;
    const TRY_UNDER_USD_ZERO: f64 = 0.33;
    const TRY_UNDER_USD: &str = "TRY-CSA-USD";

    fn try_ccy() -> helixrs::Currency {
        "TRY".parse().expect("a currency")
    }

    fn try_fx() -> FxRates {
        FxRates::from_quotes(&[(CurrencyPair::new(try_ccy(), usd()), 1.0 / USDTRY)])
            .expect("well formed")
    }

    fn try_market(cross: Curve) -> MarketContext {
        MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(USD_DISC)))
            .with_discount(
                CollateralSpec::Named(TRY_UNDER_USD.to_owned()),
                Arc::new(cross),
            )
            .with_projection("USD-SOFR", Arc::new(flat(USD_PROJ)))
            .with_fx_rates(try_fx())
    }

    fn try_swap(years: i32, rate: f64) -> CrossCurrencySwap {
        CrossCurrencySwap::from_template(
            &try_usd_ccs(),
            d(2026, 1, 6),
            d(2026 + years, 1, 6),
            100_000_000.0,
            1.0 / USDTRY,
            rate,
        )
        .expect("the fixed-float template builds")
    }

    /// Four calibration instruments, 1Y to 4Y, each at its fair fixed rate on the known curve.
    fn ladder() -> Vec<CalibrationInstrument> {
        let known = try_market(flat(TRY_UNDER_USD_ZERO));
        (1..=4)
            .map(|years| {
                let fair = with_view(&try_swap(years, 0.0), &known, |v| {
                    try_swap(years, 0.0).par_rate(v).expect("a fair rate")
                });
                let swap = try_swap(years, fair);
                let instrument = AnyInstrument::CrossCurrency(Box::new(swap));
                let pillar = instrument.final_payment_date().expect("two legs pay");
                CalibrationInstrument::par(pillar, instrument, fair)
            })
            .collect()
    }

    #[test]
    fn the_ladder_recovers_the_curve_with_no_domestic_curve() {
        let calibration_instruments = ladder();
        let out = calibrate_cross_currency_on(
            &helixrs::MarketContext::new(valuation()).with_fx_rates(try_fx().clone()),
            &calibration_instruments,
            &flat(USD_DISC),
            &flat(USD_PROJ),
            None,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves");
        for (calibration_instrument, log_df) in
            calibration_instruments.iter().zip(out.curve.parameters())
        {
            let expected = -TRY_UNDER_USD_ZERO * tau(calibration_instrument.pillar);
            assert!(
                (log_df - expected).abs() < 1e-9,
                "pillar {}: solved log DF {log_df} vs known {expected}",
                calibration_instrument.pillar
            );
        }
        let solved = try_market(Curve::Piecewise(out.curve.clone()));
        for calibration_instrument in &calibration_instruments {
            let AnyInstrument::CrossCurrency(swap) = &*calibration_instrument.instrument else {
                panic!("a cross-currency calibration instrument")
            };
            let value = with_view(swap, &solved, |v| swap.npv(v).expect("prices"));
            assert!(
                value.abs() < 1e-4,
                "calibration instrument {} reprices to {value}",
                calibration_instrument.pillar
            );
        }
        // The provenance quotes are the fixed rates.
        let ladder = out.provenance.ladder().expect("a ladder");
        for (entry, calibration_instrument) in ladder.entries().iter().zip(&calibration_instruments)
        {
            assert_eq!(entry.quote, calibration_instrument.quote);
        }
    }

    #[test]
    fn a_floating_ladder_without_its_projection_is_refused() {
        let err = calibrate_cross_currency_on(
            &helixrs::MarketContext::new(valuation()).with_fx_rates(fx().clone()),
            &super::ladder(false),
            &flat(USD_DISC),
            &flat(USD_PROJ),
            None,
            &helixrs::CalibrationOptions::default(),
        )
        .expect_err("a floating receive leg needs its curve");
        assert!(matches!(err, CalibrationError::Malformed(_)), "{err}");
        assert!(err.to_string().contains("fixed receive leg"), "{err}");
    }

    #[test]
    fn the_calibration_instrument_builder_declares_a_par_calibration_instrument_and_the_helper_verb_pins_the_curve()
     {
        let tenors: Vec<helixrs::Period> = ["1Y", "2Y", "3Y"]
            .iter()
            .map(|t| t.parse().unwrap())
            .collect();
        let known = try_market(flat(TRY_UNDER_USD_ZERO));
        let fair: Vec<f64> = tenors
            .iter()
            .map(|t| {
                let probe = helixrs::cross_currency_calibration_instruments(
                    &try_usd_ccs(),
                    valuation(),
                    std::slice::from_ref(t),
                    &[0.0],
                    100_000_000.0,
                    1.0 / USDTRY,
                )
                .unwrap()
                .remove(0);
                let AnyInstrument::CrossCurrency(swap) = &*probe.instrument else {
                    panic!("a cross-currency calibration instrument")
                };
                with_view(swap, &known, |v| swap.par_rate(v).expect("a fair rate"))
            })
            .collect();
        let calibration_instruments = helixrs::cross_currency_calibration_instruments(
            &try_usd_ccs(),
            valuation(),
            &tenors,
            &fair,
            100_000_000.0,
            1.0 / USDTRY,
        )
        .expect("calibration_instruments");
        assert!(
            calibration_instruments
                .iter()
                .all(|r| r.kind == helixrs::QuoteKind::Par)
        );
        let held = MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(USD_DISC)))
            .with_projection("USD-SOFR", Arc::new(flat(USD_PROJ)))
            .with_fx_rates(try_fx());
        let (pinned, solves) = helixrs::calibrate_curve_helpers(
            &held,
            &calibration_instruments,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("pins");
        assert_eq!(
            solves[0].roles,
            vec![helixrs::CurveId::Discount(CollateralSpec::Named(
                TRY_UNDER_USD.to_owned()
            ))]
        );
        for calibration_instrument in &calibration_instruments {
            let value = helixrs::npv(
                &pinned,
                std::slice::from_ref(&calibration_instrument.instrument),
            )
            .unwrap();
            assert!(value.abs() < 1e-4, "{value}");
        }
    }
}

// --- FX-swap calibration instruments and the mixed ladder ------------------------------------------

mod fx_swaps {
    use super::*;
    use helixrs::statics::templates::registry;
    use helixrs::{FxSwapQuote, fx_swap_calibration_instrument, npv};

    fn template() -> helixrs::statics::templates::AnyTemplate {
        registry::lookup("EUR-USD-FXSWAP").expect("a registered FX-swap template")
    }

    fn tenors(spellings: &[&str]) -> Vec<helixrs::Period> {
        spellings.iter().map(|t| t.parse().unwrap()).collect()
    }

    /// FX-swap calibration instruments at the fair outrights the known curve implies.
    fn fx_ladder(known: &MarketContext, spellings: &[&str]) -> Vec<CalibrationInstrument> {
        tenors(spellings)
            .into_iter()
            .map(|tenor| {
                let probe = fx_swap_calibration_instrument(
                    "EUR-USD-FXSWAP",
                    &template(),
                    valuation(),
                    tenor,
                    FxSwapQuote::Outright(FX_RATE),
                    EUR_NOTIONAL,
                    FX_RATE,
                )
                .expect("a calibration instrument");
                let AnyInstrument::FxSwap(swap) = &*probe.instrument else {
                    panic!("an FX swap")
                };
                let fair = with_fx_view(swap, known, |v| {
                    swap.fair_far_rate(v).expect("a fair outright")
                });
                fx_swap_calibration_instrument(
                    "EUR-USD-FXSWAP",
                    &template(),
                    valuation(),
                    tenor,
                    FxSwapQuote::Outright(fair),
                    EUR_NOTIONAL,
                    FX_RATE,
                )
                .expect("a calibration instrument")
            })
            .collect()
    }

    fn with_fx_view<T>(
        swap: &helixrs::FxSwap,
        market: &MarketContext,
        read: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
    ) -> T {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        read(&resolved)
    }

    #[test]
    fn the_calibration_instrument_is_dated_by_the_template_and_points_are_a_spelling_of_the_outright()
     {
        let by_outright = fx_swap_calibration_instrument(
            "EUR-USD-FXSWAP",
            &template(),
            valuation(),
            "6M".parse().unwrap(),
            FxSwapQuote::Outright(FX_RATE + 0.0025),
            EUR_NOTIONAL,
            FX_RATE,
        )
        .unwrap();
        let by_points = fx_swap_calibration_instrument(
            "EUR-USD-FXSWAP",
            &template(),
            valuation(),
            "6M".parse().unwrap(),
            FxSwapQuote::Points(0.0025),
            EUR_NOTIONAL,
            FX_RATE,
        )
        .unwrap();
        assert_eq!(by_outright.instrument, by_points.instrument);
        assert_eq!(by_outright.quote, by_points.quote);
        assert_eq!(by_outright.column_label(), "6M");
        let AnyInstrument::FxSwap(swap) = &*by_outright.instrument else {
            panic!("an FX swap")
        };
        // The near leg is today, the far leg six months from spot.
        assert_eq!(swap.near().value_date, valuation());
        assert_eq!(swap.far().value_date, by_outright.pillar);
        assert_eq!(swap.near().base, eur());
        assert_eq!(
            swap.near().base_collateral,
            CollateralSpec::Named(EUR_UNDER_USD.to_owned())
        );
        assert_eq!(
            swap.near().quote_collateral,
            CollateralSpec::Currency(usd())
        );
        assert!((swap.far().contract_rate() - (FX_RATE + 0.0025)).abs() < 1e-12);
        // The near leg is worth exactly nothing on any pair of curves.
        let m = market(flat(0.031));
        let near = npv(
            &m,
            std::slice::from_ref(&AnyInstrument::FxForward(swap.near().clone())),
        )
        .unwrap();
        assert_eq!(near, 0.0);
    }

    #[test]
    fn the_fair_far_rate_zeroes_the_swap_and_restrikes() {
        let m = market(flat(EUR_UNDER_USD_ZERO));
        let calibration_instrument = fx_swap_calibration_instrument(
            "EUR-USD-FXSWAP",
            &template(),
            valuation(),
            "1Y".parse().unwrap(),
            FxSwapQuote::Outright(FX_RATE),
            EUR_NOTIONAL,
            FX_RATE,
        )
        .unwrap();
        let AnyInstrument::FxSwap(swap) = &*calibration_instrument.instrument else {
            panic!("an FX swap")
        };
        let fair = with_fx_view(swap, &m, |v| swap.fair_far_rate(v).unwrap());
        let struck = calibration_instrument
            .instrument
            .restruck_at_rate(fair)
            .expect("restrikes at an outright");
        assert!(npv(&m, std::slice::from_ref(&struck)).unwrap().abs() < 1e-6);
        assert_eq!(
            with_fx_view(swap, &m, |v| helixrs::Priceable::par_rate(swap, v).unwrap()),
            fair
        );
        assert!(
            calibration_instrument
                .instrument
                .restruck_at_spread(0.001)
                .is_none()
        );
    }

    #[test]
    fn the_fx_ladder_recovers_its_curve_and_equals_the_implied_curve_at_the_pillars() {
        let known = market(flat(EUR_UNDER_USD_ZERO));
        let calibration_instruments = fx_ladder(&known, &["1M", "3M", "6M", "9M", "1Y"]);
        let out = calibrate_cross_currency_on(
            &helixrs::MarketContext::new(valuation()).with_fx_rates(fx().clone()),
            &calibration_instruments,
            &flat(USD_DISC),
            &flat(USD_DISC),
            None,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves from an empty prefix");
        for (calibration_instrument, log_df) in
            calibration_instruments.iter().zip(out.curve.parameters())
        {
            let expected = -EUR_UNDER_USD_ZERO * tau(calibration_instrument.pillar);
            assert!(
                (log_df - expected).abs() < 1e-9,
                "{}: {log_df} vs {expected}",
                calibration_instrument.pillar
            );
        }
        // The derived curve from the same spot and outrights, anchored at the
        // valuation date as the calibration instrument's near leg is, reads the same factors.
        // `FxImplied` derives the pair's *quote* currency from the base's
        // curve, so EUR under USD is read over the USD curve with the pair
        // inverted: EUR per USD, outrights likewise.
        let forwards: Vec<(Date, f64)> = calibration_instruments
            .iter()
            .map(|r| (r.pillar, 1.0 / r.quote))
            .collect();
        // The spot settles on its spot date, so the implied curve carries a
        // stub to it, as the ladder solved one.
        let settle = known
            .fx_settlement(CurrencyPair::new(eur(), usd()))
            .expect("a dated quote");
        let implied = helixrs::FxImplied::new(flat(USD_DISC), 1.0 / FX_RATE, settle, &forwards)
            .expect("well formed");
        let implied = Curve::FxImplied(implied);
        let view = implied.view::<f64>();
        for calibration_instrument in &calibration_instruments {
            let solved = out.curve.view::<f64>();
            let a = helixrs::YieldCurve::discount(&solved, calibration_instrument.pillar).unwrap();
            let b = helixrs::YieldCurve::discount(&view, calibration_instrument.pillar).unwrap();
            assert!(
                (a - b).abs() < 1e-9,
                "{}: solved {a} vs implied {b}",
                calibration_instrument.pillar
            );
        }
    }

    #[test]
    fn six_fx_swaps_and_four_basis_swaps_solve_one_curve() {
        let known = market(flat(EUR_UNDER_USD_ZERO));
        let mut calibration_instruments = fx_ladder(&known, &["1M", "2M", "3M", "6M", "9M", "1Y"]);
        calibration_instruments.extend(super::ladder(false).into_iter().skip(1)); // 2Y..5Y
        let out = calibrate_cross_currency_on(
            &helixrs::MarketContext::new(valuation()).with_fx_rates(fx().clone()),
            &calibration_instruments,
            &flat(USD_DISC),
            &flat(USD_PROJ),
            Some(helixrs::Upstream::from(&flat(EUR_PROJ))),
            &helixrs::CalibrationOptions::default(),
        )
        .expect("one ladder");
        for (calibration_instrument, log_df) in
            calibration_instruments.iter().zip(out.curve.parameters())
        {
            let expected = -EUR_UNDER_USD_ZERO * tau(calibration_instrument.pillar);
            assert!(
                (log_df - expected).abs() < 1e-9,
                "{}: {log_df} vs {expected}",
                calibration_instrument.pillar
            );
        }
        let solved = market(Curve::Piecewise(out.curve.clone()));
        for calibration_instrument in &calibration_instruments {
            let value = npv(
                &solved,
                std::slice::from_ref(&calibration_instrument.instrument),
            )
            .unwrap();
            assert!(
                value.abs() < 1e-4,
                "calibration instrument {} reprices to {value}",
                calibration_instrument.column_label()
            );
        }
        let ladder = out.provenance.ladder().expect("a ladder");
        assert_eq!(ladder.entries().len(), 10);
        let quotes: Vec<f64> = ladder.entries().iter().map(|e| e.quote).collect();
        assert!(
            quotes[..6].iter().all(|q| *q > 1.0),
            "outrights: {quotes:?}"
        );
        assert!(
            quotes[6..].iter().all(|q| q.abs() < 0.05),
            "bases: {quotes:?}"
        );

        // The helper verb pins the same curve from the same calibration instruments.
        let held = MarketContext::new(valuation())
            .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(USD_DISC)))
            .with_projection("USD-SOFR", Arc::new(flat(USD_PROJ)))
            .with_projection("EUR-ESTR", Arc::new(flat(EUR_PROJ)))
            .with_fx_rates(fx());
        let (pinned, solves) = helixrs::calibrate_curve_helpers(
            &held,
            &calibration_instruments,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("pins");
        assert_eq!(solves.len(), 1);
        assert_eq!(
            solves[0].roles,
            vec![helixrs::CurveId::Discount(CollateralSpec::Named(
                EUR_UNDER_USD.to_owned()
            ))]
        );
        for calibration_instrument in &calibration_instruments {
            assert!(
                npv(
                    &pinned,
                    std::slice::from_ref(&calibration_instrument.instrument)
                )
                .unwrap()
                .abs()
                    < 1e-4
            );
        }
    }

    #[test]
    fn a_calibration_instrument_on_another_collateral_key_is_refused_by_name() {
        let known = market(flat(EUR_UNDER_USD_ZERO));
        let mut calibration_instruments = fx_ladder(&known, &["6M"]);
        let gbp_t = registry::lookup("USD-EUR-FXSWAP").expect("the mirror template");
        calibration_instruments.push(
            fx_swap_calibration_instrument(
                "USD-EUR-FXSWAP",
                &gbp_t,
                valuation(),
                "1Y".parse().unwrap(),
                FxSwapQuote::Outright(1.0 / FX_RATE),
                1_000_000.0,
                1.0 / FX_RATE,
            )
            .unwrap(),
        );
        let err = calibrate_cross_currency_on(
            &helixrs::MarketContext::new(valuation()).with_fx_rates(fx().clone()),
            &calibration_instruments,
            &flat(USD_DISC),
            &flat(USD_DISC),
            None,
            &helixrs::CalibrationOptions::default(),
        )
        .expect_err("two keys");
        match &err {
            CalibrationError::MixedCollateral { first, second } => {
                assert_eq!(first, "EUR-CSA-USD");
                assert_eq!(second, "USD-CSA-EUR");
            }
            other => panic!("{other}"),
        }
    }
}

// --- an outright that cannot be one -----------------------------------------------

mod outright_guard {
    use super::*;
    use helixrs::products::ndf_calibration_instrument;
    use helixrs::statics::templates::registry;
    use helixrs::{FxSwapQuote, fx_swap_calibration_instrument};

    fn swap_calibration_instrument(
        outright: f64,
        spot: f64,
    ) -> Result<helixrs::CalibrationInstrument, String> {
        fx_swap_calibration_instrument(
            "EUR-USD-FXSWAP",
            &registry::lookup("EUR-USD-FXSWAP").unwrap(),
            valuation(),
            "1Y".parse().unwrap(),
            FxSwapQuote::Outright(outright),
            EUR_NOTIONAL,
            spot,
        )
        .map_err(|e| e.to_string())
    }

    /// Forward points as an outright, and the pair the other way round, are
    /// refused before a solve; a high-yield forward is not.
    #[test]
    fn an_fx_swap_calibration_instrument_refuses_an_outright_that_cannot_be_one() {
        let points = swap_calibration_instrument(0.0042, 0.855).unwrap_err();
        assert!(
            points.contains("EUR-USD-FXSWAP")
                && points.contains("1Y")
                && points.contains("not an outright"),
            "{points}"
        );
        let turned = swap_calibration_instrument(1.17, 0.855).unwrap_err();
        assert!(turned.contains("other way round"), "{turned}");
        assert!(swap_calibration_instrument(45.0, 34.0).is_ok());
        assert!(swap_calibration_instrument(0.86, 0.855).is_ok());
    }

    #[test]
    fn an_ndf_calibration_instrument_refuses_an_outright_that_cannot_be_one() {
        let calibration_instrument = |outright: f64| {
            ndf_calibration_instrument(
                "KRW-USD-NDF",
                &registry::lookup("KRW-USD-NDF").unwrap(),
                d(2026, 10, 1),
                "6M".parse().unwrap(),
                FxSwapQuote::Outright(outright),
                1_000_000.0,
                1_390.0,
            )
            .map_err(|e| e.to_string())
        };
        assert!(
            calibration_instrument(4.2)
                .unwrap_err()
                .contains("not an outright")
        );
        assert!(calibration_instrument(1_385.0).is_ok());
    }
}

// --- one curve per currency pair --------------------------------------------------

/// The EUR/USD collateral market is one
/// curve, EUR under USD, solved from FX swaps and basis swaps together; USD
/// under EUR is read off it through the collateral switch.
mod one_curve_per_pair {
    use helixrs::{
        CollateralSpec, Currency, CurrencyPair, CurveId, FxRates, MarketContext, QuoteSheet,
    };

    use crate::common::d;

    fn ccy(code: &str) -> Currency {
        code.parse().expect("a currency")
    }

    fn key(text: &str) -> CollateralSpec {
        text.parse().expect("a collateral key")
    }

    /// Made-up closes: USD and EUR own OIS, and the EUR/USD spot.
    fn own_curves() -> MarketContext {
        let usd = QuoteSheet::from_rows([
            ("USD-SOFR-OIS", "1Y", 0.0381),
            ("USD-SOFR-OIS", "2Y", 0.0375),
            ("USD-SOFR-OIS", "5Y", 0.0377),
            ("USD-SOFR-OIS", "10Y", 0.0395),
            ("USD-SOFR-OIS", "30Y", 0.0405),
        ])
        .expect("a sheet");
        let eur = QuoteSheet::from_rows([
            ("EUR-ESTR-OIS", "1Y", 0.0241),
            ("EUR-ESTR-OIS", "2Y", 0.0239),
            ("EUR-ESTR-OIS", "5Y", 0.0248),
            ("EUR-ESTR-OIS", "10Y", 0.0269),
            ("EUR-ESTR-OIS", "30Y", 0.0278),
        ])
        .expect("a sheet");
        MarketContext::new(d(2026, 11, 2))
            .with_recipe_quotes(key("USD"), &usd)
            .expect("USD marks")
            .with_recipe_quotes(key("EUR"), &eur)
            .expect("EUR marks")
            .with_fx_rates(
                FxRates::from_quotes(&[(CurrencyPair::new(ccy("EUR"), ccy("USD")), 1.1437)])
                    .expect("a spot"),
            )
    }

    /// Four FX swap outrights in USD per EUR, then five basis spreads.
    fn cross_sheet() -> QuoteSheet {
        QuoteSheet::from_rows([
            ("EUR-USD-FXSWAP", "1M", 1.14519),
            ("EUR-USD-FXSWAP", "3M", 1.14821),
            ("EUR-USD-FXSWAP", "6M", 1.15264),
            ("EUR-USD-FXSWAP", "1Y", 1.16085),
            ("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0011),
            ("EUR-USD-ESTR-SOFR-BASIS", "3Y", -0.0012),
            ("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0014),
            ("EUR-USD-ESTR-SOFR-BASIS", "10Y", -0.0013),
            ("EUR-USD-ESTR-SOFR-BASIS", "30Y", -0.0008),
        ])
        .expect("a sheet")
    }

    #[test]
    fn fx_swaps_and_basis_solve_one_eur_under_usd_curve() {
        let base = own_curves();
        let market = base
            .with_recipe_quotes(key("EUR-CSA-USD"), &cross_sheet())
            .expect("one ladder");
        let (curve, _) = market
            .curve(&CurveId::Discount(key("EUR-CSA-USD")))
            .expect("EUR under USD is pinned");
        assert_eq!(curve.parameter_count(), 9, "one pillar per quote");
        assert!(
            market
                .curve(&CurveId::Discount(key("USD-CSA-EUR")))
                .is_none(),
            "marking the peer alone solves nothing else"
        );
        for calibration_instrument in market
            .recipe_calibration_instruments(&key("EUR-CSA-USD"), &cross_sheet())
            .expect("calibration_instruments")
        {
            let value = calibration_instrument
                .instrument
                .npv(&market)
                .expect("prices");
            assert!(
                value.abs() < 1e-10,
                "{}: {value:e}",
                calibration_instrument.column_label()
            );
        }

        // The forward is one number whichever collateral reads it.
        let market = market
            .with_discount_via(ccy("USD"), ccy("USD"), ccy("EUR"))
            .expect("the switch");
        let today = market
            .fx_rate_today(
                CurrencyPair::new(ccy("EUR"), ccy("USD")),
                ccy("EUR"),
                ccy("USD"),
            )
            .expect("a rate");
        let df = |c: &str, k: &str, day| {
            market
                .discount_factor(ccy(c), ccy(k), day)
                .expect("a discount factor")
        };
        for day in [
            d(2026, 12, 4),
            d(2027, 11, 4),
            d(2028, 5, 4),
            d(2031, 11, 4),
            d(2036, 11, 4),
            d(2056, 11, 4),
        ] {
            let under_usd = today * df("EUR", "USD", day) / df("USD", "USD", day);
            let under_eur = today * df("EUR", "EUR", day) / df("USD", "EUR", day);
            assert!(
                (under_usd / under_eur - 1.0).abs() < 1e-12,
                "{day}: {under_usd} vs {under_eur}"
            );
        }
    }

    #[test]
    fn marking_the_mirror_key_solves_its_peer_and_declares_the_switch() {
        let base = own_curves();
        let by_mirror = base
            .with_recipe_quotes(key("USD-CSA-EUR"), &cross_sheet())
            .expect("the mirror key marks its peer");
        let by_peer = base
            .with_recipe_quotes(key("EUR-CSA-USD"), &cross_sheet())
            .expect("the peer marks")
            .with_discount_via(ccy("USD"), ccy("USD"), ccy("EUR"))
            .expect("the switch");
        assert_eq!(
            by_mirror.discount_via(ccy("USD"), ccy("EUR")),
            Some(ccy("USD"))
        );
        let peer = |m: &MarketContext| {
            m.curve(&CurveId::Discount(key("EUR-CSA-USD")))
                .expect("pinned")
                .0
                .parameters()
                .to_vec()
        };
        assert_eq!(peer(&by_mirror), peer(&by_peer));
        for day in [
            d(2026, 12, 4),
            d(2029, 3, 1),
            d(2041, 6, 30),
            d(2056, 11, 4),
        ] {
            let read = |m: &MarketContext| m.discount_factor(ccy("USD"), ccy("EUR"), day).unwrap();
            assert_eq!(read(&by_mirror), read(&by_peer), "{day}");
        }
        assert_eq!(
            base.recipe_calibration_instruments(&key("USD-CSA-EUR"), &cross_sheet())
                .expect("the peer's calibration instruments")
                .len(),
            9
        );
    }

    #[test]
    fn a_basis_only_sheet_prices_a_usd_swap_under_a_eur_csa() {
        use helixrs::Termination;
        let basis = QuoteSheet::from_rows([
            ("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0011),
            ("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0014),
            ("EUR-USD-ESTR-SOFR-BASIS", "10Y", -0.0013),
        ])
        .expect("a sheet");
        let market = own_curves()
            .with_recipe_quotes(key("USD-CSA-EUR"), &basis)
            .expect("basis alone marks the pair");
        let swap = helixrs::template("USD-SOFR-OIS")
            .expect("registered")
            .swap(d(2026, 11, 2))
            .expect("a draft")
            .with_maturity("10Y".parse::<Termination>().expect("a tenor"))
            .expect("a maturity")
            .with_notional(1e8)
            .with_fixed_rate(0.04)
            .with_csa(ccy("EUR"))
            .build()
            .expect("builds");
        let value = swap.npv(&market).expect("USD under EUR is derived");
        assert!(value.is_finite());
    }

    #[test]
    fn helper_calibration_instruments_that_would_solve_a_key_and_its_mirror_apart_are_refused() {
        use helixrs::statics::templates::registry;
        use helixrs::{
            CalibrationError, CalibrationOptions, FxSwapQuote, calibrate_curve_helpers,
            fx_swap_calibration_instrument,
        };
        let base = own_curves();
        let mut calibration_instruments = vec![
            fx_swap_calibration_instrument(
                "USD-EUR-FXSWAP",
                &registry::lookup("USD-EUR-FXSWAP").expect("registered"),
                d(2026, 11, 2),
                "6M".parse().expect("a tenor"),
                FxSwapQuote::Outright(0.8676),
                1.0,
                1.0 / 1.1437,
            )
            .expect("an FX swap calibration instrument"),
        ];
        let basis =
            QuoteSheet::from_rows([("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0014)]).expect("a sheet");
        calibration_instruments.extend(
            base.recipe_calibration_instruments(&key("EUR-CSA-USD"), &basis)
                .expect("a basis calibration instrument"),
        );
        let refused = calibrate_curve_helpers(
            &base,
            &calibration_instruments,
            &CalibrationOptions::default(),
        )
        .expect_err("two directions of one pair");
        match &refused {
            CalibrationError::MixedCollateral { first, second } => {
                let mut pair = [first.as_str(), second.as_str()];
                pair.sort_unstable();
                assert_eq!(pair, ["EUR-CSA-USD", "USD-CSA-EUR"]);
            }
            other => panic!("{other}"),
        }
    }
}
