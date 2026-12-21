//! A curve pin is a calibration instrument: the curve itself asked to take a stated reading.

use crate::common::{d, usd};
use helixrs::{
    AnyInstrument, CalibrationInstrument, CurvePin, CurveReading, Tolerance, calibrate_on,
};
use jiff::civil::Date;

/// Pinning discount factors and a zero rate by name, the ladder reproduces
/// them exactly, and the reading is what the instrument reports.
#[test]
fn a_curve_value_pins_the_node_it_names() {
    let reference = d(2026, 3, 2);
    let df = |date: Date, value: f64| {
        CalibrationInstrument::priced(
            date,
            AnyInstrument::CurvePin(CurvePin::new(usd(), date, CurveReading::DiscountFactor)),
            value,
            1.0,
        )
    };
    let zero = CalibrationInstrument::priced(
        d(2028, 3, 2),
        AnyInstrument::CurvePin(CurvePin::new(usd(), d(2028, 3, 2), CurveReading::ZeroRate)),
        0.034,
        1.0,
    );
    let calibration_instruments = vec![df(d(2026, 11, 16), 0.968), df(d(2027, 3, 2), 0.955), zero];
    let solved = calibrate_on(
        &helixrs::MarketContext::new(reference),
        &calibration_instruments,
        &helixrs::CalibrationOptions { tolerance: // A reading is an affine objective in its own pillar, so the pin is

        // exact when asked for: the default residual stops at 1e-8.

        Tolerance {
            residual: 1e-14,
            ..Tolerance::default()
        }, ..Default::default() },
    )
    .expect("solves");
    let curve = solved.curve.view::<f64>();
    let read = |date: Date| -> f64 { helixrs::YieldCurve::discount(&curve, date).expect("reads") };
    assert!((read(d(2026, 11, 16)) - 0.968).abs() < 1e-12);
    assert!((read(d(2027, 3, 2)) - 0.955).abs() < 1e-12);
    let tau = helixrs::curves::discount::year_fraction(reference, d(2028, 3, 2)).expect("after");
    assert!((-read(d(2028, 3, 2)).ln() / tau - 0.034).abs() < 1e-12);
    assert_eq!(
        calibration_instruments[0].instrument.product_name(),
        "CurvePin"
    );
    assert!(calibration_instruments[0].instrument.legs().is_none());
}
