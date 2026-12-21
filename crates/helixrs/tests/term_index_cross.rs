//! A fixed-versus-float cross-currency ladder whose floating leg is a term
//! index under EUR collateral: fixed RON against 3M EURIBOR.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::indices::registry as indices;
use helixrs::statics::templates::xccy::{CsaSpec, XccyLegTemplate, XccySwapTemplate};
use helixrs::{
    AnyInstrument, CalibrationOptions, CollateralSpec, CrossCurrencySwap, CurrencyPair, Curve,
    CurveId, DayCountFraction, FxRates, MarketContext, Period, PiecewiseDiscount, Priceable,
    PricingRiskFactors, calibrate_curve_helpers, cross_currency_calibration_instruments, npv,
};
use jiff::civil::Date;

const EURRON: f64 = 5.09;
const EUR_DISC: f64 = 0.021;
const EURIBOR: f64 = 0.024;
const RON_UNDER_EUR: f64 = 0.062;

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = (2027..=2037)
        .map(|y| {
            let date = d(y, 1, 1);
            let tau = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * tau).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
    )
}
fn template() -> XccySwapTemplate {
    let euribor = indices::lookup("EUR-EURIBOR-3M").expect("registered");
    XccySwapTemplate::custom(
        "RON-EUR-CUSTOM",
        XccyLegTemplate::fixed("RON").expect("a currency"),
        XccyLegTemplate::on(euribor, "EUR-EURIBOR-3M").expect("a rate index"),
        CsaSpec::on("EUR-ESTR").expect("overnight"),
    )
    .expect("two currencies")
}
fn held() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency(ccy("EUR")),
            Arc::new(flat(EUR_DISC)),
        )
        .with_projection("EUR-EURIBOR-3M", Arc::new(flat(EURIBOR)))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(ccy("RON"), ccy("EUR")), 1.0 / EURRON)])
                .expect("well formed"),
        )
}
fn calibration_instruments(
    rates: &[f64],
    tenors: &[Period],
) -> Vec<helixrs::CalibrationInstrument> {
    cross_currency_calibration_instruments(
        &template(),
        valuation(),
        tenors,
        rates,
        100_000_000.0,
        1.0 / EURRON,
    )
    .expect("calibration_instruments")
}
fn swap_of(calibration_instrument: &helixrs::CalibrationInstrument) -> &CrossCurrencySwap {
    let AnyInstrument::CrossCurrency(swap) = &*calibration_instrument.instrument else {
        panic!("a cross-currency calibration instrument")
    };
    swap
}

#[test]
fn a_term_index_floating_leg_pins_the_cross_discount() {
    let tenors: Vec<Period> = ["1Y", "2Y", "3Y", "5Y", "10Y"]
        .iter()
        .map(|t| t.parse().unwrap())
        .collect();
    let probes = calibration_instruments(&vec![0.0; tenors.len()], &tenors);
    let factors = swap_of(&probes[0]).risk_factors().expect("declares");
    let cross = factors.foreign_discount.expect("a cross discount").clone();
    let known = held().with_discount(cross.clone(), Arc::new(flat(RON_UNDER_EUR)));
    let lifted = known.lift::<f64>();
    let view = known.view(&lifted).expect("layout");
    let fair: Vec<f64> = probes
        .iter()
        .map(|calibration_instrument| {
            let swap = swap_of(calibration_instrument);
            let resolved = view
                .resolve(&swap.risk_factors().expect("declares"))
                .expect("resolves");
            swap.par_rate(&resolved).expect("a fair rate")
        })
        .collect();
    let ladder = calibration_instruments(&fair, &tenors);
    let (pinned, solves) =
        calibrate_curve_helpers(&held(), &ladder, &CalibrationOptions::default()).expect("pins");
    assert_eq!(solves[0].roles, vec![CurveId::Discount(cross)]);
    for calibration_instrument in &ladder {
        let value = npv(
            &pinned,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .expect("prices");
        assert!(value.abs() < 1e-4, "{value}");
    }
}
