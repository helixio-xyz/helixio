// What the Python surface is, asserted.
//
// Four claims, and none of them is checked by reading the code:
//
// - **It is the `f64` instantiation of the core**, not a parallel library. The
//   test is bit-identity: what the binding returns must equal what the core
//   returns, exactly. Anything recomputed on this side would drift.
// - **There is no tape.** Nothing here names one, and the manifest lists no AD
//   backend among this crate's direct dependencies: differentiation is reached
//   only through the core.
// - **Risk selects the reverse mode internally**, and returns numbers.
// - **No calculation originates here.** Same bit-identity argument as the first.
//
// These drive the binding types directly rather than through an interpreter.
// What is being tested is that the marshalling layer computes nothing, and that
// is a property of these functions, not of Python.

use super::{PyBook, PyDiscountCurve, PyInstrument, PyMarket, vanilla_swap};

use helixrs::curves::discount::PiecewiseDiscount;
use helixrs::curves::family::Curve as CoreCurve;
use helixrs::market::context::CollateralSpec;
use helixrs::market::store::MarketContext as CoreMarket;
use helixrs::products::swap_builder_on_index;
use helixrs::trading::{Book as CoreBook, Trade as CoreTrade};

use jiff::civil::Date;
use std::sync::Arc;

const REFERENCE: (i32, u32, u32) = (2026, 1, 1);
const PILLARS: [(i32, u32, u32, f64); 4] = [
    (2027, 1, 1, 0.9700),
    (2029, 1, 1, 0.9000),
    (2031, 1, 1, 0.8400),
    (2036, 1, 1, 0.7000),
];
const IDX: &str = "USD-SOFR";

fn d(t: (i32, u32, u32)) -> Date {
    helixrs::dates::from_ymd(t.0, t.1, t.2).expect("valid date")
}

fn pillars() -> Vec<(Date, f64)> {
    PILLARS
        .iter()
        .map(|(y, m, day, df)| (d((*y, *m, *day)), *df))
        .collect()
}

// --- the binding's own objects ----------------------------------------------

fn py_curve() -> PyDiscountCurve {
    PyDiscountCurve::new(
        d(REFERENCE),
        pillars(),
        crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
        None,
        None,
        crate::calendars::DayCount::parsed("ACT/365.FIXED"),
    )
    .expect("well formed")
}

fn py_market() -> PyMarket {
    PyMarket::new(Some(d(REFERENCE)))
        .with_discount("USD", &py_curve(), None)
        .expect("a currency")
        .projecting(IDX, &py_curve())
        .expect("a registered index")
}

fn py_book() -> PyBook {
    let swap: PyInstrument = vanilla_swap(
        "USD",
        d(REFERENCE),
        d((2031, 1, 1)),
        0.0320,
        IDX,
        10_000_000.0,
        Some(crate::vocab::Named::parsed("receiver")),
        None,
    )
    .expect("well specified");
    PyBook::new().booked("RATES-001", &swap, 1.0).unwrap()
}

// --- the same thing, built straight through the core ------------------------

fn core_market() -> CoreMarket {
    let curve = Arc::new(CoreCurve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            d(REFERENCE),
            &PILLARS
                .iter()
                .map(|(y, m, day, df)| (d((*y, *m, *day)), *df))
                .collect::<Vec<_>>(),
        )
        .expect("well formed"),
    ));
    CoreMarket::new(d(REFERENCE))
        .with_discount(
            CollateralSpec::Currency("USD".parse().expect("a currency")),
            Arc::clone(&curve),
        )
        .with_projection(IDX, curve)
}

fn core_book() -> CoreBook {
    // The registry-resolved path — the same one the binding routes through,
    // which is exactly what parity means.
    let swap = swap_builder_on_index(d(REFERENCE), d((2031, 1, 1)), IDX)
        .expect("a registered index")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.0320)
        .build()
        .expect("well specified");
    CoreBook::new().with(CoreTrade::new("RATES-001", swap, 1.0))
}

/// The binding returns the core's number, bit for bit.
///
/// Not "close to" — exactly. A binding that recomputed anything, rounded
/// anything, or took a different path through the core would drift in the last
/// digits and this would catch it.
#[test]
fn the_binding_returns_the_cores_number_exactly() {
    let from_python = crate::gil(|py| py_book().on(&py_market()).npv(py, None)).expect("prices");

    let market = core_market();
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let from_core: f64 = core_book().npv_with(&view).expect("prices");

    assert_eq!(
        from_python, from_core,
        "the binding computed something the core did not"
    );
}

/// The curve accessor is the same passive instantiation a pricer uses.
#[test]
fn the_curve_accessor_is_the_passive_instantiation() {
    use helixrs::curves::discount::YieldCurve;
    let at = d((2029, 6, 1));
    let from_python = py_curve().discount(at).expect("prices");

    let curve = CoreCurve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            d(REFERENCE),
            &PILLARS
                .iter()
                .map(|(y, m, day, df)| (d((*y, *m, *day)), *df))
                .collect::<Vec<_>>(),
        )
        .expect("well formed"),
    );
    let from_core: f64 = curve.view::<f64>().discount(at).expect("prices");
    assert_eq!(from_python, from_core);
}

/// Risk works, and the caller never supplies or names a tape.
///
/// The signature is the assertion: `risk(market)` takes a market and nothing
/// else. There is no context manager to enter, no handle to pass, and no order
/// of operations to get wrong.
#[test]
fn risk_selects_the_mode_internally() {
    let frame =
        crate::gil(|py| py_book().on(&py_market()).risk(py, None)).expect("values and risks");
    let (npv, entries) = (frame.npv(), frame.risk());

    assert!(npv.is_finite());
    assert!(entries.rows() > 0, "a swap reported no risk at all");
    // The `input` column names market inputs and `value` carries numbers.
    // Nothing in the returned shape refers to a mode, a tape or a sweep.
    for (key, value) in entries.text("input").iter().zip(entries.numbers("value")) {
        assert!(!key.is_empty(), "an unnamed risk row");
        assert!(value.is_finite(), "{key} reported a non-finite sensitivity");
    }

    // And the value it reports alongside the risk is the same value the
    // value-only path gives — one library, two entry points.
    let value_only = crate::gil(|py| py_book().on(&py_market()).npv(py, None)).expect("prices");
    assert_eq!(npv, value_only);
}

/// Risk agrees with the core's own risk pass, exactly.
#[test]
fn the_bindings_risk_is_the_cores_risk() {
    let frame =
        crate::gil(|py| py_book().on(&py_market()).risk(py, None)).expect("values and risks");
    let (py_npv, py_entries) = (frame.npv(), frame.risk());
    let (core_npv, core_vector) = core_book()
        .risk_on(&core_market())
        .expect("values and risks");

    assert_eq!(py_npv, core_npv);
    assert_eq!(py_entries.rows(), core_vector.len());
    let (keys, values) = (py_entries.text("input"), py_entries.numbers("value"));
    for ((key, value), entry) in keys.iter().zip(values).zip(core_vector.entries()) {
        assert_eq!(
            *key,
            entry.id.to_string(),
            "the rows are in a different order"
        );
        assert_eq!(value, entry.value, "{key} disagreed with the core");
    }
}

/// A declaration crossing the boundary carries identifiers and no numbers.
#[test]
fn market_data_needs_cross_the_boundary_as_identifiers() {
    let swap = vanilla_swap(
        "USD",
        d(REFERENCE),
        d((2031, 1, 1)),
        0.0320,
        IDX,
        10_000_000.0,
        Some(crate::vocab::Named::parsed("receiver")),
        None,
    )
    .expect("well specified");
    let needs = swap.market_data_needs().expect("declares");
    assert!(needs.iter().any(|(k, v)| k == "projection" && v == IDX));
    for (_, value) in &needs {
        assert!(
            value.parse::<f64>().is_err(),
            "a declaration carried a number: {value}"
        );
    }
}

/// Every emitted market-data need is the canonical identifier
/// spelling: the discount key parses back to the identifier that produced
/// it, and no value is debug formatting.
#[test]
fn market_data_needs_round_trip_through_the_vocabulary() {
    let swap = vanilla_swap(
        "USD",
        d(REFERENCE),
        d((2031, 1, 1)),
        0.0320,
        IDX,
        10_000_000.0,
        Some(crate::vocab::Named::parsed("receiver")),
        None,
    )
    .expect("well specified");
    let needs = swap.market_data_needs().expect("declares");
    let discount = &needs
        .iter()
        .find(|(k, _)| k == "discount")
        .expect("declares discounting")
        .1;
    let parsed: CollateralSpec = discount.parse().expect("total");
    assert_eq!(
        parsed,
        CollateralSpec::Currency("USD".parse().expect("a currency")),
        "the emitted key {discount} did not parse back"
    );
    for (_, value) in &needs {
        assert!(
            !value.contains('(') && !value.contains('"'),
            "a value looks like debug formatting: {value}"
        );
    }
}

/// The nominally identical trade books the identical instrument
/// from either surface, for a non-USD index: schedules, day counts, and
/// cashflow amounts all compare equal because the value itself does.
#[test]
fn the_binding_books_the_cores_trade_for_a_non_usd_index() {
    let from_python = vanilla_swap(
        "EUR",
        d(REFERENCE),
        d((2031, 1, 1)),
        0.025,
        "EUR-ESTR",
        10_000_000.0,
        Some(crate::vocab::Named::parsed("receiver")),
        None,
    )
    .expect("well specified");
    let from_core = swap_builder_on_index(d(REFERENCE), d((2031, 1, 1)), "EUR-ESTR")
        .expect("a registered index")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.025)
        .build()
        .expect("well specified");
    assert_eq!(
        *from_python.inner, from_core,
        "the two surfaces booked different trades"
    );
}

/// An index the registry does not know is refused, and so is a currency
/// that contradicts the index's own.
#[test]
fn a_wrong_or_unknown_index_is_refused() {
    assert!(
        vanilla_swap(
            "USD",
            d(REFERENCE),
            d((2031, 1, 1)),
            0.03,
            "XXX-NOPE",
            1.0,
            Some(crate::vocab::Named::parsed("receiver")),
            None,
        )
        .is_err(),
        "an unknown index must not book"
    );
    assert!(
        vanilla_swap(
            "USD",
            d(REFERENCE),
            d((2031, 1, 1)),
            0.03,
            "EUR-ESTR",
            1.0,
            Some(crate::vocab::Named::parsed("receiver")),
            None,
        )
        .is_err(),
        "an EUR index must not book as USD"
    );
}

/// Swapped effective/termination dates are an error, not a booked trade.
/// (That the error names both dates is pinned at the core level, in
/// `products::tests`; rendering a `PyErr` needs a live interpreter.)
#[test]
fn swapped_dates_are_reported_rather_than_booked() {
    assert!(
        vanilla_swap(
            "USD",
            d((2031, 1, 1)),
            d(REFERENCE),
            0.0320,
            IDX,
            10_000_000.0,
            Some(crate::vocab::Named::parsed("receiver")),
            None,
        )
        .is_err(),
        "a descending schedule must not build"
    );
}

// --- the exception taxonomy, observed from a live interpreter ---------------

use super::exceptions::{
    CalibrationError, ConvergenceError, CurveError, HelixError, MarketDataError,
    MissingFixingError, MissingFxRateError, MissingMarketInputError, NoLadderError, PricingError,
    RiskError, SnapshotError, SolveError, SourceError,
};

use pyo3::types::{PyAnyMethods, PyTypeMethods};

/// A valuation against a market missing its projection curve raises the
/// pricing-layer exception — catchable as `PricingError` and as
/// `HelixError`, and not a bare `RuntimeError`.
#[test]
fn a_missing_projection_is_a_pricing_error() {
    crate::gil(|py| {
        let market = PyMarket::new(Some(d(REFERENCE)))
            .with_discount("USD", &py_curve(), None)
            .expect("a currency");
        let e = py_book()
            .on(&market)
            .npv(py, None)
            .expect_err("cannot price");
        assert!(
            e.is_instance_of::<PricingError>(py),
            "not the pricing layer: {e}"
        );
        assert!(
            e.is_instance_of::<HelixError>(py),
            "not under the base: {e}"
        );
    });
}

/// A curve that cannot be built raises the curve-layer exception.
#[test]
fn a_malformed_curve_is_the_callers_value_error() {
    crate::gil(|py| {
        let inverted = PyDiscountCurve::new(
            d((2030, 1, 1)),
            vec![(d((2027, 1, 1)), 0.97)], // pillar before the reference date
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
            None,
            crate::calendars::DayCount::parsed("ACT/365.FIXED"),
        )
        .err()
        .expect("cannot build");
        // The caller's input, so Python's ValueError rather than a layer's class.
        assert!(
            inverted.is_instance_of::<pyo3::exceptions::PyValueError>(py),
            "{inverted}"
        );
        assert!(!inverted.is_instance_of::<HelixError>(py), "{inverted}");
        let nonfinite = PyDiscountCurve::new(
            d(REFERENCE),
            vec![(d((2027, 1, 1)), -1.0)],
            crate::vocab::Named::<helixrs::curves::interp::Interpolation>::parsed("loglinear"),
            None,
            None,
            crate::calendars::DayCount::parsed("ACT/365.FIXED"),
        )
        .err()
        .expect("cannot build");
        assert!(
            nonfinite.is_instance_of::<pyo3::exceptions::PyValueError>(py),
            "{nonfinite}"
        );
    });
}

/// A malformed caller input is `ValueError`, not a core failure.
#[test]
fn a_parse_level_input_is_a_value_error() {
    crate::gil(|py| {
        let e = PyMarket::new(Some(d(REFERENCE)))
            .with_discount("NOTACCY", &py_curve(), None)
            .err()
            .expect("not a currency");
        assert!(
            e.is_instance_of::<pyo3::exceptions::PyValueError>(py),
            "{e}"
        );
        assert!(
            !e.is_instance_of::<HelixError>(py),
            "a parse failure must not wear the core's base class"
        );
    });
}

/// The unknown-index message is the core's own rendering, verbatim.
#[test]
fn the_unknown_index_message_is_the_cores() {
    crate::gil(|py| {
        let from_python = vanilla_swap(
            "USD",
            d(REFERENCE),
            d((2031, 1, 1)),
            0.03,
            "XXX-NOPE",
            1.0,
            Some(crate::vocab::Named::parsed("receiver")),
            None,
        )
        .err()
        .expect("unknown index");
        let from_core = swap_builder_on_index(d(REFERENCE), d((2031, 1, 1)), "XXX-NOPE")
            .expect_err("unknown index");
        assert_eq!(
            from_python.value(py).to_string(),
            from_core.to_string(),
            "the binding restated the core's message"
        );
    });
}

/// The module registers exactly the base, the five layer exceptions and
/// the named refusals under them — each under the layer it refines, no
/// statics-layer sprawl, and nothing missing.
#[test]
fn the_registered_exception_set_is_the_taxonomy() {
    let src = super::structural_tests::binding_source();
    crate::gil(|py| {
        let base = py.get_type::<HelixError>();
        let pricing = py.get_type::<PricingError>();
        let calibration = py.get_type::<CalibrationError>();
        let risk = py.get_type::<RiskError>();
        let market_data = py.get_type::<MarketDataError>();
        let taxonomy = [
            ("CurveError", py.get_type::<CurveError>(), &base),
            ("PricingError", pricing.clone(), &base),
            ("RiskError", risk.clone(), &base),
            ("CalibrationError", calibration.clone(), &base),
            ("MarketDataError", market_data.clone(), &base),
            (
                "MissingMarketInputError",
                py.get_type::<MissingMarketInputError>(),
                &pricing,
            ),
            ("SolveError", py.get_type::<SolveError>(), &pricing),
            (
                "ConvergenceError",
                py.get_type::<ConvergenceError>(),
                &calibration,
            ),
            ("NoLadderError", py.get_type::<NoLadderError>(), &risk),
            (
                "MissingFixingError",
                py.get_type::<MissingFixingError>(),
                &market_data,
            ),
            (
                "MissingFxRateError",
                py.get_type::<MissingFxRateError>(),
                &market_data,
            ),
            ("SourceError", py.get_type::<SourceError>(), &market_data),
            (
                "SnapshotError",
                py.get_type::<SnapshotError>(),
                &market_data,
            ),
        ];
        assert_eq!(base.name().expect("a name").to_string(), "HelixError");
        for (name, ty, parent) in &taxonomy {
            assert_eq!(ty.name().expect("a name").to_string(), *name);
            // The direct parent, not merely an ancestor.
            let bases = ty.getattr("__bases__").expect("bases");
            assert!(
                bases.get_item(0).expect("a base").is(*parent),
                "{name} is not directly under {}",
                parent.name().expect("a name")
            );
            assert!(ty.is_subclass(&base).expect("comparable"));
        }
        // The registration list is source, so the completeness half is a
        // source sweep: every `create_exception!` is one of the above.
        let declared = src
            .lines()
            .filter(|l| l.trim_start().starts_with("create_exception!("))
            .count();
        assert_eq!(
            declared,
            taxonomy.len() + 1,
            "an exception class was added outside the taxonomy"
        );
    });
}

#[test]
fn every_core_risk_axis_has_a_python_member() {
    for axis in helixrs::market::risk::RiskAxis::ALL {
        let member = super::PyRiskAxis::from(axis);
        assert_eq!(helixrs::market::risk::RiskAxis::from(member), axis);
    }
}
