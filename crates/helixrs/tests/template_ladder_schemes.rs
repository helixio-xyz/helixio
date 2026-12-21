//! A par ladder drafted on a registered template, calibrated under every
//! interpolation scheme.
//!
//! The synthetic ladder in the calibration module solves under all of them.
//! A template ladder does not: its calibration instruments start on the market's spot date and
//! pay on the market's lag, and one scheme cannot move a pillar from flows
//! that fall before it. That refusal is the right answer and is held here.

use crate::common::d;
use helixrs::products::swap_builder_on_index;
use helixrs::statics::templates::{AnyTemplate, registry, spot_effective_date};
use helixrs::statics::time::period::{Period, PeriodUnit};
use helixrs::{CalibrationError, CalibrationInstrument, Interpolation, calibrate_on};

const NOTIONAL: f64 = 10_000_000.0;
const TENORS: [i32; 4] = [1, 2, 5, 10];
const SOFR: [f64; 4] = [0.0412, 0.0425, 0.0448, 0.0471];

fn valuation() -> jiff::civil::Date {
    d(2026, 1, 2)
}

/// The USD SOFR par ladder on its template's own conventions, each calibration instrument
/// noded at its swap's final payment date.
fn sofr_ladder() -> Vec<CalibrationInstrument> {
    let AnyTemplate::Ois(template) = registry::lookup("USD-SOFR-OIS").expect("registered") else {
        panic!("an overnight template")
    };
    let (calendar, bdc) = (template.calendar, template.business_day_convention);
    let spot = spot_effective_date(&calendar, valuation(), template.spot_lag, bdc);
    TENORS
        .iter()
        .zip(SOFR)
        .map(|(years, quote)| {
            let termination =
                calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
            let swap = swap_builder_on_index(spot, termination, "USD-SOFR")
                .expect("registered")
                .with_notional(NOTIONAL)
                .with_fixed_rate(quote)
                .build()
                .expect("well specified");
            let pillar = swap.final_payment_date().expect("a swap pays");
            CalibrationInstrument::par(pillar, swap, quote)
        })
        .collect()
}

/// Every scheme that can carry the template ladder does, `MonotoneConvex`
/// included.
///
/// `ForwardFlat` is the one exception and stays one: it holds the **left**
/// pillar's ordinate, so a calibration instrument whose flows fall wholly before its own pillar
/// cannot move it. `Insensitive` is the right answer and no slope rule
/// changes that.
#[test]
fn the_template_ladder_is_carried_by_every_scheme_that_can_carry_one() {
    let calibration_instruments = sofr_ladder();
    for scheme in Interpolation::ALL {
        let solved = calibrate_on(
            &helixrs::MarketContext::new(valuation()),
            &calibration_instruments,
            &helixrs::CalibrationOptions {
                scheme,
                ..Default::default()
            },
        );
        if matches!(scheme, Interpolation::ForwardFlat) {
            assert!(
                matches!(solved, Err(CalibrationError::Insensitive { .. })),
                "forwardflat should report an insensitive pillar"
            );
            continue;
        }
        let solved = solved.unwrap_or_else(|e| panic!("{scheme} did not carry the ladder: {e}"));
        assert_eq!(solved.curve.interpolation(), scheme);
        for s in &solved.solves {
            // The calibration instruments carry a real notional, whose money has a last
            // representable digit well above the default residual tolerance:
            // the solve runs to that floor, and the honest bound is the floor
            // with headroom rather than the tolerance.
            assert!(
                s.residual.abs() <= 1e-8,
                "{scheme} pillar {} left residual {}",
                s.pillar,
                s.residual
            );
        }
    }
}
