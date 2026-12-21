//! What an index forecasts, and what it deliberately is not.
//!
//! The load-bearing property is **reproduction**: the rate an index projects for
//! a date equals the rate the pricing engine already reports for the coupon
//! fixing on that date. The engine computes it through a path that never calls
//! `forecast`, so agreement is evidence rather than tautology.
//!
//! The second property is a **difference**. `YieldCurve::forward_rate` is
//! continuously compounded on the crate's ACT/365 anchor; an index fixing is
//! simple on the index's own day count over its own rolled tenor window. The
//! obvious wrong implementation of `forecast` is a forward to `forward_rate`,
//! and it would pass every presence check, so the difference is asserted here
//! rather than assumed.

use crate::common::{d, eur};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::qad::{FirstOrderForward, SecondOrderForward};
use helixrs::statics::indices::registry;
use helixrs::{
    AnyIndex, AnyInstrument, Column, IborIndex, OvernightIndex, ProjectionKey, Records,
    swap_builder_on_index,
};
use helixrs::{
    CollateralSpec, Curve, FixingStore, MarketContext, PiecewiseDiscount, Priceable,
    PricingRiskFactors, YieldCurve,
};

const ASOF: (i32, u32, u32) = (2026, 1, 30);
const NOTIONAL: f64 = 10_000_000.0;

fn asof() -> Date {
    d(ASOF.0, ASOF.1, ASOF.2)
}

/// A curve with genuine shape. A flat one would let a wrong window still land on
/// the right number, which is exactly the mistake these tests exist to catch.
fn sloped_curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [1i64, 30, 91, 182, 365, 730, 1825, 3650]
        .iter()
        .map(|days| {
            let date = asof() + jiff::Span::new().days(*days);
            let t = f64::from(i32::try_from(*days).expect("small")) / 365.0;
            // A rising short end: the zero rate climbs from 3% toward 5%.
            let zero = 0.03 + 0.02 * (1.0 - (-t / 3.0).exp());
            (date, (-zero * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(asof(), &pillars).expect("well ordered"),
    )
}

fn euribor() -> IborIndex {
    match registry::lookup("EUR-EURIBOR-3M").expect("a registered index") {
        AnyIndex::Ibor(i) => i,
        other => panic!("EUR-EURIBOR-3M resolved to {}", other.kind()),
    }
}

fn swap() -> AnyInstrument {
    swap_builder_on_index(asof(), d(2029, 1, 30), "EUR-EURIBOR-3M")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.035)
        .with_side(helixrs::Side::Payer)
        .build()
        .expect("well specified")
}

/// The swap is effective on spot, so its first coupon resets **on** the
/// valuation date and has therefore already fixed. That print must be published
/// or the swap cannot price — and the row it produces is read from the store,
/// not the curve, which is why the reproduction loop skips it.
fn published() -> FixingStore {
    // The first coupon accrues from the valuation date and fixes two business
    // days before it, on the index's own lag.
    FixingStore::from_observations(&[("EUR-EURIBOR-3M", euribor().fixing_date(asof()), 0.0325)])
        .expect("one observation")
}

fn market(curve: &Curve) -> MarketContext {
    MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(curve.clone()))
        .with_projection("EUR-EURIBOR-3M", Arc::new(curve.clone()))
        .with_fixings(published())
}

fn records_of(instrument: &AnyInstrument, m: &MarketContext) -> Records {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    helixrs::instrument_cashflow_records(instrument, &resolved).expect("prices")
}

fn column<'a>(records: &'a Records, name: &str) -> &'a Column {
    let Some((_, column)) = records.iter().find(|(n, _)| *n == name) else {
        panic!("no {name} column")
    };
    column
}

fn numbers<'a>(records: &'a Records, name: &str) -> &'a [f64] {
    match column(records, name) {
        Column::Number(v) => v,
        _ => panic!("{name} is not a number column"),
    }
}

fn dates<'a>(records: &'a Records, name: &str) -> &'a [Option<Date>] {
    match column(records, name) {
        Column::Date(v) => v,
        _ => panic!("{name} is not a date column"),
    }
}

fn texts<'a>(records: &'a Records, name: &str) -> &'a [String] {
    match column(records, name) {
        Column::Text(v) => v,
        _ => panic!("{name} is not a text column"),
    }
}

/// **The reproduction gate.** For every unfixed floating coupon a priced swap
/// reports, the index's own forecast against that swap's projection curve equals
/// the rate on that row.
#[test]
fn the_forecast_reproduces_the_rate_the_engine_reports() {
    let curve = sloped_curve();
    let m = market(&curve);
    let instrument = swap();
    let records = records_of(&instrument, &m);

    let kinds = texts(&records, "kind");
    let fixings = dates(&records, "fixing_date");
    let starts = dates(&records, "accrual_start");
    let rates = numbers(&records, "rate");

    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    let projection = resolved.projection() as &dyn YieldCurve<f64>;

    let index = euribor();
    let mut checked = 0;
    for row in 0..kinds.len() {
        if kinds[row] != "Ibor" {
            continue;
        }
        let Some(fixing_date) = fixings[row] else {
            continue;
        };
        // A reset on or before the valuation date is read from the fixing store,
        // so its row is a published print rather than a projection.
        if fixing_date <= asof() {
            continue;
        }
        // The forecast takes the window's start; the fixing precedes it by
        // the index's lag, and the row reports both.
        let start = starts[row].expect("a term coupon accrues");
        assert_eq!(
            index.fixing_date(start),
            fixing_date,
            "row {row} fixes on the lag"
        );
        let forecast = index
            .forecast(projection, start)
            .expect("the window is projectable");
        assert!(
            (forecast - rates[row]).abs() < 1e-12,
            "row {row} fixing {fixing_date}: forecast {forecast} against reported {}",
            rates[row]
        );
        checked += 1;
    }
    // Twelve quarterly periods over three years, less the one that has already
    // fixed. The floor guards against the loop silently checking nothing — a
    // filter that excluded every row would otherwise pass this test.
    assert!(
        checked >= 10,
        "a three-year quarterly leg must offer at least ten unfixed rows, saw {checked}"
    );
}

/// The forecast is **not** the curve's forward rate. EURIBOR is ACT/360 and the
/// curve's forward is continuously compounded on ACT/365, so the two must differ
/// over the same window — and by more than round-off.
///
/// Without this, `forecast` could be implemented as a call to `forward_rate` and
/// every other test here would still pass.
#[test]
fn the_forecast_is_not_the_curves_forward_rate() {
    let curve = sloped_curve();
    let index = euribor();
    let view = curve.view::<f64>();

    let mut compared = 0;
    for months in [3i64, 12, 24, 36] {
        let fixing_date = asof() + jiff::Span::new().days(months * 30);
        let maturity = index.maturity_date(fixing_date);

        let forecast = index.forecast(&view, fixing_date).expect("projectable");
        let curve_forward = view
            .forward_rate(fixing_date, maturity)
            .expect("projectable");

        assert!(
            (forecast - curve_forward).abs() > 1e-6,
            "at {fixing_date} the index forecast {forecast} and the curve's forward \
             {curve_forward} agree to 1e-6 — one of them is computing the other"
        );
        compared += 1;
    }
    assert_eq!(compared, 4);
}

/// An overnight index's forecast for a day is the per-day projection the
/// overnight coupon walk uses, so a strip built from it cannot drift from the
/// engine's.
#[test]
fn an_overnight_forecast_is_the_walks_own_per_day_projection() {
    let curve = sloped_curve();
    let view = curve.view::<f64>();
    let sofr = match registry::lookup("USD-SOFR").expect("registered") {
        AnyIndex::Overnight(i) => i,
        other => panic!("USD-SOFR resolved to {}", other.kind()),
    };

    for offset in [1i64, 40, 200, 900] {
        let day = asof() + jiff::Span::new().days(offset);
        let end = sofr.fixing_calendar.add_business_days(day, 1);
        let tau = sofr.day_count.year_fraction(day, end);
        // The walk's own expression: `DF(start)/DF(end) - 1`, divided by the day's
        // year fraction.
        let walk = (view.discount(day).expect("projectable")
            / view.discount(end).expect("projectable")
            - 1.0)
            / tau;
        let forecast = sofr.forecast(&view, day).expect("projectable");
        assert!((forecast - walk).abs() < 1e-15, "at {day}");
    }
}

/// A price index and an FX index are refused, naming the kind. A number computed
/// by a rate index's rule would be worse than no number.
#[test]
fn a_price_or_fx_index_refuses_to_forecast() {
    let curve = sloped_curve();
    let view = curve.view::<f64>();
    let day = asof() + jiff::Span::new().days(90);

    let mut refused = 0;
    for (kind, index) in registry::index_codes()
        .into_iter()
        .filter_map(|(kind, _, code)| registry::lookup(code).map(|i| (kind, i)))
        .filter(|(kind, _)| *kind == "Price" || *kind == "Fx")
    {
        let outcome = index.forecast(&view, day);
        let message = outcome
            .expect_err("a price or FX index must not answer a discount-curve forecast")
            .to_string();
        let expected = if kind == "Price" {
            "inflation curve"
        } else {
            "covered interest parity"
        };
        assert!(
            message.contains(expected),
            "{kind} refusal must name its own seam, said: {message}"
        );
        refused += 1;
    }
    assert!(
        refused > 0,
        "the registry carries no price or FX index to refuse"
    );
}

/// A constructed index forecasts under **its own** conventions, not the
/// registry's. Two indices differing only in day count give different rates over
/// the same window; if they agreed, the day count would be decorative.
#[test]
fn a_constructed_index_forecasts_under_its_own_day_count() {
    let curve = sloped_curve();
    let view = curve.view::<f64>();
    let base = euribor();

    let act360 = IborIndex::new(helixrs::IborIndexTerms {
        name: "BESPOKE".into(),
        currency: helixrs::Currency::EUR,
        tenor: base.tenor,
        day_count: helixrs::DayCountFraction::Act360,
        fixing_calendar: Arc::clone(&base.fixing_calendar),
        fixing_lag_days: base.fixing_lag_days,
        business_day_convention: base.business_day_convention,
        end_of_month: base.end_of_month,
    });
    let act365 = IborIndex::new(helixrs::IborIndexTerms {
        name: "BESPOKE".into(),
        currency: helixrs::Currency::EUR,
        tenor: base.tenor,
        day_count: helixrs::DayCountFraction::Act365Fixed,
        fixing_calendar: Arc::clone(&base.fixing_calendar),
        fixing_lag_days: base.fixing_lag_days,
        business_day_convention: base.business_day_convention,
        end_of_month: base.end_of_month,
    });

    let fixing_date = asof() + jiff::Span::new().days(180);
    let a = act360.forecast(&view, fixing_date).expect("projectable");
    let b = act365.forecast(&view, fixing_date).expect("projectable");
    assert!(
        (a - b).abs() > 1e-6,
        "two day counts gave the same forecast ({a} vs {b}) — the convention is not being read"
    );
    // Over the same days ACT/360 yields the larger year fraction (`days/360 >
    // days/365`), and the rate is the growth divided by it — so the ACT/360
    // quote is the lower of the two. This is the familiar "5% ACT/360 is 5.07%
    // ACT/365" relation, read in the direction the arithmetic actually runs.
    assert!(a < b, "ACT/360 quoted {a}, ACT/365 quoted {b}");
}

/// An overnight index built from conventions dates and forecasts like the
/// registry one it copies.
#[test]
fn a_constructed_overnight_index_matches_the_registry_one() {
    let curve = sloped_curve();
    let view = curve.view::<f64>();
    let resolved = match registry::lookup("USD-SOFR").expect("registered") {
        AnyIndex::Overnight(i) => i,
        other => panic!("USD-SOFR resolved to {}", other.kind()),
    };
    let built = OvernightIndex::new(
        resolved.name.clone(),
        resolved.currency.clone(),
        resolved.day_count,
        Arc::clone(&resolved.fixing_calendar),
        resolved.publication_lag_days,
        resolved.business_day_convention,
        resolved.end_of_month,
    );
    let day = asof() + jiff::Span::new().days(120);
    assert_eq!(
        built.forecast(&view, day).expect("projectable"),
        resolved.forecast(&view, day).expect("projectable")
    );
}

/// The kernel is generic over the pricing mode, and its derivative is real.
///
/// A kernel written at `f64` and only ever exercised there is not covered: the
/// zero-vol lattice returned `NaN` for every derivative while every passive test
/// passed. So this seeds each curve parameter in turn, reads the derivative out of
/// `FirstOrderForward` and `SecondOrderForward`, and holds the one that moves against a bumped passive
/// forecast.
#[test]
fn the_forecast_carries_a_derivative_in_every_mode() {
    let curve = sloped_curve();
    let m = market(&curve);
    let index = euribor();
    let instrument = swap();
    let rf = instrument.risk_factors().expect("declares");
    let value_date = asof() + jiff::Span::new().days(365);

    // A macro rather than a closure: this has to run at three different scalar
    // modes, and a closure would monomorphise to the first one it saw.
    macro_rules! forecast_at {
        ($lifted:expr) => {{
            let view = m.view(&$lifted).expect("layout");
            let resolved = view.resolve(&rf).expect("resolves");
            index
                .forecast(resolved.projection() as &dyn YieldCurve<_>, value_date)
                .expect("projectable")
        }};
    }

    let base = m.lift::<f64>();
    let count = base.parameters().len();
    let passive: f64 = forecast_at!(base);

    let mut moved = 0;
    for axis in 0..count {
        let l1 = m
            .lift_seeded::<FirstOrderForward<f64>>(axis)
            .expect("a seedable parameter");
        let f1: FirstOrderForward<f64> = forecast_at!(l1);
        assert!(
            (f1.value() - passive).abs() < 1e-14,
            "axis {axis}: FirstOrderForward value drifted from the passive one"
        );
        let d1 = f1.first_derivative();
        if d1.abs() <= 1e-12 {
            continue;
        }
        moved += 1;

        // SecondOrderForward must agree with FirstOrderForward on the first derivative.
        let l2 = m
            .lift_seeded::<SecondOrderForward<f64>>(axis)
            .expect("a seedable parameter");
        let f2: SecondOrderForward<f64> = forecast_at!(l2);
        assert!(
            (f2.value() - passive).abs() < 1e-14,
            "axis {axis}: SecondOrderForward value"
        );
        assert!(
            (f2.first_derivative() - d1).abs() < 1e-12,
            "axis {axis}: FirstOrderForward and SecondOrderForward disagree on the first derivative"
        );

        // And the derivative is the real one: bump the same parameter.
        let bump = 1e-7;
        let mut bumped = m.lift::<f64>();
        bumped.parameters_mut()[axis] += bump;
        let finite: f64 = (forecast_at!(bumped) - passive) / bump;
        assert!(
            (finite - d1).abs() < 1e-4 * d1.abs().max(1.0),
            "axis {axis}: seeded {d1} against bumped {finite}"
        );
    }
    assert!(
        moved >= 2,
        "no curve parameter moved the forecast — the kernel is not reading the curve"
    );
}

// --- the projection seam ------------------------------------------------------

/// A **typed string** is checked. This is the refusal the seam is built
/// around, and the key type accepting an index value does not weaken it.
#[test]
fn an_unregistered_code_string_is_still_refused() {
    let curve = sloped_curve();
    let outcome = MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(curve.clone()))
        .with_projection_checked("EUR-NOTANINDEX-3M", Arc::new(curve));
    let message = outcome
        .expect_err("an unregistered code must be refused")
        .to_string();
    assert!(message.contains("EUR-NOTANINDEX-3M"), "said: {message}");
    // And it names the registered set rather than refusing blankly.
    assert!(message.contains("EUR-EURIBOR-3M"), "said: {message}");
}

/// An **index value** is taken at its word: no registry lookup, no registration,
/// and the registry is untouched afterwards.
#[test]
fn a_constructed_index_is_accepted_without_registration() {
    let curve = sloped_curve();
    let base = euribor();
    let bespoke = IborIndex::new(helixrs::IborIndexTerms {
        name: "NOTANINDEX".into(),
        currency: helixrs::Currency::EUR,
        tenor: base.tenor,
        day_count: base.day_count,
        fixing_calendar: Arc::clone(&base.fixing_calendar),
        fixing_lag_days: base.fixing_lag_days,
        business_day_convention: base.business_day_convention,
        end_of_month: base.end_of_month,
    });
    assert!(registry::lookup(&bespoke.code()).is_none());
    let before = registry::index_codes();

    let m = MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(curve.clone()))
        .with_projection_checked(&bespoke, Arc::new(curve))
        .expect("an index in hand needs no registry entry");

    // Keyed under the name a leg on that index would carry.
    assert_eq!(ProjectionKey::from(&bespoke).as_str(), bespoke.code());
    assert!(
        !m.lift::<f64>().parameters().is_empty(),
        "the market holds the pinned curve"
    );
    // Pinning registered nothing.
    assert!(registry::lookup(&bespoke.code()).is_none());
    assert_eq!(registry::index_codes(), before);
}

/// The two arms of the key are distinguishable, and a resolved index takes the
/// same route a constructed one does — being in hand is the property that
/// matters, not where it came from.
#[test]
fn a_resolved_index_keys_the_same_way_a_constructed_one_does() {
    let resolved = euribor();
    assert_eq!(
        ProjectionKey::from(&resolved),
        ProjectionKey::Resolved(resolved.code())
    );
    assert_eq!(
        ProjectionKey::from("EUR-EURIBOR-3M"),
        ProjectionKey::Typed("EUR-EURIBOR-3M".to_owned())
    );
}

// --- the overnight half of the projection key ---------------------------------

/// Prices `instrument` against `m`, resolving the curves it declares — the same
/// route `records_of` takes, so a missing projection curve surfaces as a
/// resolution failure rather than a silent zero.
fn price(instrument: &AnyInstrument, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("the pinned curve is the one the instrument projects off");
    Priceable::npv(instrument, &resolved).expect("prices")
}

fn sofr() -> OvernightIndex {
    match registry::lookup("USD-SOFR").expect("a registered index") {
        AnyIndex::Overnight(i) => i,
        other => panic!("USD-SOFR resolved to {}", other.kind()),
    }
}

/// Every registered overnight index's `code()` is the code it is registered
/// under.
///
/// `OvernightIndex::code` rebuilds the code from the index's own parts rather
/// than matching the registry, because an index a caller *built* has nothing to
/// match against and its curve still has to be pinnable. That is only safe while
/// the rule holds for every registered index, so it is swept rather than
/// assumed: an index registered tomorrow under a spelling the rule does not
/// produce fails here, at the derivation, instead of silently pinning a curve
/// nothing resolves.
#[test]
fn every_overnight_index_code_is_its_registry_code() {
    let mut checked = 0;
    for (_, _, code) in registry::index_codes() {
        if let Some(AnyIndex::Overnight(index)) = registry::lookup(code) {
            assert_eq!(
                index.code(),
                code,
                "{code} is registered under a spelling `code()` does not produce"
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 15,
        "only {checked} overnight indices were swept — too narrow to be evidence"
    );
}

/// An overnight index keys on its registry code, not its bare name.
///
/// The two index kinds key the same way. They did not: `IborIndex` mapped to
/// `code()` while `OvernightIndex` mapped to `name`, so `USD-SOFR` keyed as
/// `"SOFR"` — a key no product on that index ever reads.
#[test]
fn an_overnight_index_keys_on_its_code_not_its_name() {
    let index = sofr();
    assert_eq!(index.code(), "USD-SOFR");
    assert_eq!(index.name, "SOFR");
    assert_ne!(
        index.code(),
        index.name,
        "the two spellings must differ, or this test proves nothing"
    );
    assert_eq!(
        ProjectionKey::from(&index),
        ProjectionKey::Resolved("USD-SOFR".to_owned())
    );
    // And through the enum, which is the form a caller usually holds.
    assert_eq!(
        ProjectionKey::from(&registry::lookup("USD-SOFR").expect("registered")),
        ProjectionKey::Resolved("USD-SOFR".to_owned())
    );
}

/// The reproduction gate for the key: a curve pinned **by index value** is the
/// curve a product on that index actually projects off.
///
/// Asserting that
/// `ProjectionKey::from(&index)` equals some string is a restatement of the
/// implementation; pricing a real overnight swap against a market pinned that
/// way is not — the swap resolves its own projection key through a path that
/// never touches `ProjectionKey`, so agreement is evidence.
#[test]
fn a_curve_pinned_by_an_overnight_index_is_the_one_its_swap_projects_off() {
    let curve = sloped_curve();
    let usd: helixrs::Currency = "USD".parse().expect("a currency");
    let swap = swap_builder_on_index(asof(), d(2031, 1, 30), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.035)
        .with_side(helixrs::Side::Payer)
        .build()
        .expect("well specified");

    // Pinned by the index *value*, which is the crossing under test.
    // An overnight swap starting today reads today's fixing.
    let sofr_fixing = || {
        FixingStore::from_observations(&[("USD-SOFR", asof(), 0.0430)]).expect("one observation")
    };
    let by_index = MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(usd), Arc::new(curve.clone()))
        .with_projection_checked(&sofr(), Arc::new(curve.clone()))
        .expect("an index in hand needs no registry entry")
        .with_fixings(sofr_fixing());

    let priced = price(&swap, &by_index);

    // Pinning by the code string must give the identical number: the two ways
    // of naming the same index cannot disagree about which curve was pinned.
    let by_code = MarketContext::new(asof())
        .with_discount(CollateralSpec::Currency(usd), Arc::new(curve.clone()))
        .with_projection_checked("USD-SOFR", Arc::new(curve))
        .expect("a registered code")
        .with_fixings(sofr_fixing());
    let expected = price(&swap, &by_code);

    assert_eq!(
        priced, expected,
        "pinning by index value and by code gave different curves"
    );
    assert!(
        priced.is_finite() && priced != 0.0,
        "the swap priced at {priced}"
    );
}
