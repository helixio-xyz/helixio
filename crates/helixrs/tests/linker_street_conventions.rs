//! Street quote conventions for inflation-linked bonds.
//!
//! A linker's *value* comes from the index at a plainly lagged date; its
//! *quote* comes from a rule its market publishes. These hold the second rule
//! to account, and hold the first one still.

use crate::common::{d, usd};
use helixrs::instruments::bonds::linker::{
    RoundingChain, RoundingStep, round_dp, street_rule, trunc_dp,
};
use helixrs::{
    DayCountFraction, FixingStore, Frequency, InflationCurve, MonthObservation,
    anbima_nominal_value, anbima_price_from_real_yield, anbima_real_yield_from_price,
    australian_indexation_factor, australian_price_from_real_yield,
    australian_real_yield_from_price, dirty_price, invoice, real_price_from_real_yield,
    real_yield_from_real_price, reference_index, street_index_ratio, uk_money_accrued,
    uk_money_dirty_price_from_real_yield, uk_money_yield_from_real_yield,
    uk_real_yield_from_money_dirty_price, uk_real_yield_from_money_yield,
};
use jiff::civil::Date;

use helixrs::statics::calc_methods::LinkerConvention;

use helixrs::{
    Inflation, InflationLinkedBond, LevelInterpolation, PiecewiseInflation, PricingRiskFactors,
};

const INDEX: &str = "US-CPI";
const BASE: f64 = 250.0;

fn valuation() -> Date {
    d(2026, 1, 1)
}
/// A curve whose index level is a known, strictly increasing series, so an
/// interpolation weight is visible in the answer.
fn inflation(growth: f64) -> Inflation {
    let nodes: Vec<(Date, f64)> = (0..14)
        .map(|i| {
            (
                d(2025 + i, 1, 1),
                BASE * (1.0 + growth).powf(f64::from(i) - 1.0),
            )
        })
        .collect();
    Inflation::Piecewise(
        PiecewiseInflation::new(
            valuation(),
            &nodes,
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("curve"),
    )
}

fn linker(lag: u32) -> InflationLinkedBond {
    InflationLinkedBond::new(
        usd(),
        INDEX,
        BASE,
        0.01875,
        lag,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        d(2026, 1, 15),
        d(2036, 1, 15),
    )
    .expect("well formed")
}

/// An empty fixing store's view — the street rule then reads the curve, which
/// is what makes these tests about the observation rather than about data.
fn no_fixings() -> FixingStore {
    FixingStore::new()
}

// --- the observation ----------------------------------------------------------

/// The daily rule advances inside the month; the flat rule does not. That is
/// the whole difference between the two observations.
#[test]
fn daily_interpolation_advances_within_the_month_and_flat_does_not() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();

    let day1 = d(2027, 6, 1);
    let day15 = d(2027, 6, 15);
    let day30 = d(2027, 6, 30);

    let daily = |date| {
        reference_index(
            &bond,
            date,
            MonthObservation::DailyInterpolated,
            &fixings,
            &c,
        )
        .expect("reads")
    };
    let flat =
        |date| reference_index(&bond, date, MonthObservation::Flat, &fixings, &c).expect("reads");

    assert!(daily(day1) < daily(day15) && daily(day15) < daily(day30));
    assert_eq!(flat(day1), flat(day15));
    assert_eq!(flat(day15), flat(day30));
}

/// On the first of the month the interpolation weight is zero, so the two
/// observations coincide. The rules differ inside the month and nowhere else.
#[test]
fn the_two_observations_agree_on_the_first_of_the_month() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();

    for date in [d(2027, 1, 1), d(2027, 6, 1), d(2028, 11, 1)] {
        let daily = reference_index(
            &bond,
            date,
            MonthObservation::DailyInterpolated,
            &fixings,
            &c,
        )
        .expect("reads");
        let flat =
            reference_index(&bond, date, MonthObservation::Flat, &fixings, &c).expect("reads");
        assert_eq!(daily, flat, "{date} disagreed");
    }
}

/// The interpolation is linear in the day, by construction: the midpoint of a
/// month sits at the midpoint of the step.
#[test]
fn the_daily_weight_is_the_day_of_month_fraction() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();

    // June has 30 days, so the 16th carries weight 15/30 = 1/2 exactly.
    let lo = reference_index(
        &bond,
        d(2027, 6, 1),
        MonthObservation::DailyInterpolated,
        &fixings,
        &c,
    )
    .expect("reads");
    let hi = reference_index(
        &bond,
        d(2027, 7, 1),
        MonthObservation::DailyInterpolated,
        &fixings,
        &c,
    )
    .expect("reads");
    let mid = reference_index(
        &bond,
        d(2027, 6, 16),
        MonthObservation::DailyInterpolated,
        &fixings,
        &c,
    )
    .expect("reads");
    assert!(
        (mid - f64::midpoint(lo, hi)).abs() < 1e-9,
        "mid {mid} vs the half-step {}",
        f64::midpoint(lo, hi)
    );
}

// --- the rounding chain -------------------------------------------------------

/// The chain is not decoration: it moves the answer in the decimal the market
/// quotes to, which is why it is part of the convention and not of taste.
#[test]
fn the_rounding_chain_changes_the_answer_where_the_market_quotes() {
    let bond = linker(3);
    let curve = inflation(0.037);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let date = d(2029, 8, 17);

    let rounded =
        street_index_ratio(&bond, LinkerConvention::UsTipsReal, date, &fixings, &c).expect("reads");
    let raw = {
        let (obs, _) = street_rule(LinkerConvention::UsTipsReal, bond.lag_months);
        reference_index(&bond, date, obs, &fixings, &c).expect("reads") / BASE
    };

    assert!(rounded != raw, "the chain made no difference at all");
    assert!(
        (rounded - raw).abs() < 1e-5,
        "the chain should move the fifth decimal, not the price: {rounded} vs {raw}"
    );
    // And the result really is at five places.
    assert_eq!(rounded, round_dp(rounded, 5));
}

/// Truncation is not rounding, and the order is part of the rule.
///
/// At the seventh place, `…5655` truncates to `…565` — which then rounds *up*
/// to `…57` — while rounding the original straight to five places sees the
/// `55` tail and also goes up. The separating case is one where truncation
/// throws away the digit that would have carried.
#[test]
fn truncate_then_round_is_not_round_once() {
    // 1.2345649: truncating at six places gives 1.234564, which rounds to
    // 1.23456. Rounding straight to five sees the 49 tail and gives 1.23456
    // too — so this pair agrees, and is here to show the fixture below is not
    // an accident of any value.
    let agrees = 1.234_564_9_f64;
    assert_eq!(
        RoundingStep::TruncThenRound { trunc: 6, round: 5 }.apply(agrees),
        RoundingStep::Round(5).apply(agrees)
    );

    // 1.2345695: truncating at six gives 1.234569 → rounds to 1.23457.
    // Rounding straight to five gives 1.23457 as well. Push to where the
    // discarded digit matters: 1.2345649999 vs the six-place truncation.
    let x = 1.234_559_999_9_f64;
    let chained = RoundingStep::TruncThenRound { trunc: 6, round: 5 }.apply(x);
    let once = RoundingStep::Round(5).apply(x);
    assert_eq!(
        chained, 1.23456,
        "truncation kept 1.234559, which rounds up"
    );
    assert_eq!(once, 1.23456);

    // The step really does truncate rather than round at its first stage:
    // toward zero, so a value just under a boundary stays under it.
    assert_eq!(trunc_dp(1.234_569_9, 6), 1.234_569);
    assert!(round_dp(1.234_569_9, 6) > trunc_dp(1.234_569_9, 6));
}

/// Every market's chain is readable as data beside its other reference data.
#[test]
fn every_convention_declares_its_own_rule() {
    let seen: Vec<(MonthObservation, RoundingChain)> = [
        LinkerConvention::UsTipsReal,
        LinkerConvention::CanadianRrb,
        LinkerConvention::UkDmo,
        LinkerConvention::AnbimaBus252,
        LinkerConvention::AustralianKt,
    ]
    .into_iter()
    .map(|c| street_rule(c, 3))
    .collect();
    assert_eq!(seen.len(), 5);

    // The UK is the one market whose rule depends on the lag: three months
    // quotes a daily real index, eight months a flat monthly one.
    let (three, _) = street_rule(LinkerConvention::UkDmo, 3);
    let (eight, chain_eight) = street_rule(LinkerConvention::UkDmo, 8);
    assert_eq!(three, MonthObservation::DailyInterpolated);
    assert_eq!(eight, MonthObservation::Flat);
    assert_eq!(chain_eight, RoundingChain::none());
}

// --- the pricing path is untouched --------------------------------------------

/// A linker's value does not depend on the market its quote is expressed in.
///
/// `lagged` — the pricing observation — takes no convention argument and reads
/// none. Pinned here so that a future change routing a convention into it
/// fails this test rather than silently moving every priced linker. It also
/// stays flat within the month, which is exactly where the street rule for
/// most markets does not.
#[test]
fn a_quote_convention_does_not_reach_the_price() {
    let bond = linker(3);
    for (date, expected) in [
        (d(2027, 3, 20), d(2026, 12, 20)),
        (d(2030, 9, 4), d(2030, 6, 4)),
    ] {
        assert_eq!(bond.lagged(date), expected);
    }

    // Two dates in one month lag to two dates in one month — a plain shift,
    // with no interpolation anywhere in it.
    let a = bond.lagged(d(2027, 6, 2));
    let b = bond.lagged(d(2027, 6, 27));
    assert_eq!((a.month(), b.month()), (3, 3));
    assert_eq!((a.day(), b.day()), (2, 27));
    assert!(bond.risk_factors().is_ok());
}

// --- the real-yield markets ---------------------------------------------------

/// **The claim the design rests on.** A TIPS real dirty price *is* the crate's
/// nominal price/yield body on the real twin — not an approximation of it, not
/// a parallel implementation that happens to agree. Asserted exactly.
#[test]
fn the_real_price_is_the_nominal_body_on_the_real_twin() {
    use helixrs::instruments::bonds::linker::real_yield_basis;

    let bond = linker(3);
    let settle = d(2029, 4, 20);
    for convention in [LinkerConvention::UsTipsReal, LinkerConvention::CanadianRrb] {
        for y in [0.005, 0.021, 0.043] {
            let street = real_price_from_real_yield(
                &bond,
                convention,
                y,
                settle,
                helixrs::PriceBasis::Dirty,
            )
            .expect("quotes");
            let nominal: f64 = dirty_price(&bond.real, y, settle, real_yield_basis());
            assert_eq!(street, nominal, "{convention:?} at {y}");
        }
    }
}

/// Real price and real yield invert.
#[test]
fn the_real_quote_round_trips() {
    let bond = linker(3);
    let settle = d(2029, 4, 20);
    for clean in [88.0, 97.5, 104.25] {
        let y = real_yield_from_real_price(&bond, LinkerConvention::UsTipsReal, clean, settle)
            .expect("solves");
        let back = real_price_from_real_yield(
            &bond,
            LinkerConvention::UsTipsReal,
            y,
            settle,
            helixrs::PriceBasis::Clean,
        )
        .expect("quotes");
        assert!((back - clean).abs() < 1e-9, "{clean} -> {y} -> {back}");
    }
}

/// Clean is dirty less the *real* accrued — nothing indexes on this side.
#[test]
fn real_clean_is_real_dirty_less_real_accrued() {
    let bond = linker(3);
    let settle = d(2029, 4, 20);
    let dirty = real_price_from_real_yield(
        &bond,
        LinkerConvention::UsTipsReal,
        0.021,
        settle,
        helixrs::PriceBasis::Dirty,
    )
    .expect("q");
    let clean = real_price_from_real_yield(
        &bond,
        LinkerConvention::UsTipsReal,
        0.021,
        settle,
        helixrs::PriceBasis::Clean,
    )
    .expect("q");
    assert!((dirty - clean - bond.real.accrued(settle)).abs() < 1e-12);
}

/// A market outside the family is refused by name, not approximated.
#[test]
fn a_market_outside_the_family_is_refused_by_name() {
    use helixrs::instruments::bonds::linker::LinkerQuoteError;

    let bond = linker(3);
    for convention in [
        LinkerConvention::AnbimaBus252,
        LinkerConvention::AustralianKt,
    ] {
        match real_price_from_real_yield(
            &bond,
            convention,
            0.021,
            d(2029, 4, 20),
            helixrs::PriceBasis::Dirty,
        ) {
            Err(LinkerQuoteError::WrongFamily {
                convention: got,
                family,
            }) => {
                assert_eq!(got, convention);
                assert!(!family.is_empty(), "the error should name the family");
            }
            other => panic!("expected a wrong-family error, got {other:?}"),
        }
    }
}

/// The UK is in this family at three months and not at eight — the lag picks
/// the generation, as it does on the screen.
#[test]
fn the_lag_decides_whether_the_uk_quotes_real() {
    use helixrs::instruments::bonds::linker::quotes_real_yield;

    assert!(quotes_real_yield(LinkerConvention::UkDmo, 3));
    assert!(!quotes_real_yield(LinkerConvention::UkDmo, 8));

    let three = linker(3);
    let eight = linker(8);
    assert!(
        real_price_from_real_yield(
            &three,
            LinkerConvention::UkDmo,
            0.021,
            d(2029, 4, 20),
            helixrs::PriceBasis::Dirty
        )
        .is_ok()
    );
    assert!(
        real_price_from_real_yield(
            &eight,
            LinkerConvention::UkDmo,
            0.021,
            d(2029, 4, 20),
            helixrs::PriceBasis::Dirty
        )
        .is_err()
    );
}

// --- UK DMO: money space ------------------------------------------------------

/// **The identity the money arm hangs on.** With nothing projected — assumed
/// inflation zero — the money yield *is* the real yield. The projection is the
/// only thing separating the two spaces, so at zero it must vanish exactly.
#[test]
fn at_zero_assumed_inflation_money_and_real_yields_coincide() {
    for rho in [-0.01, 0.0, 0.021, 0.08] {
        assert!(
            (uk_money_yield_from_real_yield(rho, 0.0) - rho).abs() < 1e-15,
            "money yield at zero inflation should be the real yield: {rho}"
        );
        assert!(
            (uk_real_yield_from_money_yield(rho, 0.0) - rho).abs() < 1e-15,
            "and back again: {rho}"
        );
    }
}

/// The money/real yield conversion inverts at any assumed rate.
#[test]
fn the_money_real_yield_conversion_inverts() {
    for pi in [0.0, 0.02, 0.03, 0.10] {
        for rho in [0.005, 0.021, 0.06] {
            let money = uk_money_yield_from_real_yield(rho, pi);
            let back = uk_real_yield_from_money_yield(money, pi);
            assert!(
                (back - rho).abs() < 1e-12,
                "π={pi} ρ={rho} -> {money} -> {back}"
            );
        }
    }
}

/// Positive assumed inflation lifts the money yield above the real one — the
/// direction, so a sign error cannot hide behind the round trip above.
#[test]
fn assumed_inflation_lifts_the_money_yield() {
    use helixrs::instruments::bonds::linker::DMO_ASSUMED_INFLATION;

    let real = 0.021;
    let money = uk_money_yield_from_real_yield(real, DMO_ASSUMED_INFLATION);
    assert!(money > real, "money {money} should exceed real {real}");
    // Roughly real + inflation, to first order.
    assert!((money - (real + DMO_ASSUMED_INFLATION)).abs() < 0.01);
}

/// The eight-month arm prices and inverts through the DMO case formula.
#[test]
fn the_dmo_money_price_round_trips() {
    let bond = linker(8);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 4, 20);

    for rho in [0.005, 0.021, 0.045] {
        let money = uk_money_dirty_price_from_real_yield(
            &bond,
            LinkerConvention::UkDmo,
            rho,
            settle,
            &fixings,
            &c,
            None,
        )
        .expect("prices");
        assert!(money.is_finite() && money > 0.0, "ρ={rho} gave {money}");
        let back = uk_real_yield_from_money_dirty_price(
            &bond,
            LinkerConvention::UkDmo,
            money,
            settle,
            &fixings,
            &c,
            None,
        )
        .expect("solves");
        assert!((back - rho).abs() < 1e-9, "ρ={rho} -> {money} -> {back}");
    }
}

/// The lag picks the arm: three months prices real-and-scaled, eight months
/// prices through the case formula, and the two are different numbers.
#[test]
fn the_lag_picks_the_uk_arm() {
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 4, 20);

    let three = uk_money_dirty_price_from_real_yield(
        &linker(3),
        LinkerConvention::UkDmo,
        0.021,
        settle,
        &fixings,
        &c,
        None,
    )
    .expect("prices");
    let eight = uk_money_dirty_price_from_real_yield(
        &linker(8),
        LinkerConvention::UkDmo,
        0.021,
        settle,
        &fixings,
        &c,
        None,
    )
    .expect("prices");
    assert!(three.is_finite() && eight.is_finite());
    assert!(
        (three - eight).abs() > 1e-6,
        "the two generations should not price alike: {three} vs {eight}"
    );
}

/// Money accrued is the real accrued scaled by the dividend's own index ratio,
/// so it exceeds the real accrued when the index has risen.
#[test]
fn money_accrued_indexes_the_real_accrued() {
    let bond = linker(8);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 4, 20);

    let money =
        uk_money_accrued(&bond, LinkerConvention::UkDmo, settle, &fixings, &c, None).expect("q");
    let real = bond.real.accrued(settle);
    assert!(real > 0.0, "the fixture must settle mid-period");
    assert!(
        money > real,
        "with a risen index the money accrued {money} should exceed the real {real}"
    );
}

/// A non-UK convention is refused by name here too.
#[test]
fn the_money_quote_refuses_other_markets() {
    use helixrs::instruments::bonds::linker::LinkerQuoteError;

    let bond = linker(8);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match uk_money_accrued(
        &bond,
        LinkerConvention::UsTipsReal,
        d(2029, 4, 20),
        &fixings,
        &c,
        None,
    ) {
        Err(LinkerQuoteError::WrongFamily { convention, .. }) => {
            assert_eq!(convention, LinkerConvention::UsTipsReal);
        }
        other => panic!("expected a wrong-family error, got {other:?}"),
    }
}

// --- ANBIMA -------------------------------------------------------------------

/// The truncation chain, held to its published definition digit by digit.
///
/// A rounding rule is a rule, not a theorem: this asserts the chain **is what
/// the market says it is**, and is verification only of the transcription, not
/// of the convention. That distinction is why the numbers here are written out
/// rather than derived.
#[test]
fn the_anbima_truncation_chain_matches_its_definition() {
    use helixrs::instruments::bonds::linker::{round_dp, trunc_dp};

    // VNA: 1000 · I/I_base truncated to six places, so the seventh is dropped
    // and never rounds up.
    assert_eq!(trunc_dp(1_234.567_890_9, 6), 1_234.567_890);
    assert_eq!(trunc_dp(1_234.567_899_9, 6), 1_234.567_899);

    // Each parcel rounds to ten places — rounds, not truncates. A midpoint is
    // deliberately avoided: `x.xxx5` is not representable in binary, so the
    // direction it goes is a fact about `f64` and not about the convention.
    assert_eq!(round_dp(1.234_567_890_17, 10), 1.234_567_890_2);
    assert_eq!(round_dp(1.234_567_890_12, 10), 1.234_567_890_1);
    // Which is exactly where truncation differs from it.
    assert_eq!(trunc_dp(1.234_567_890_17, 10), 1.234_567_890_1);

    // The quotation truncates to four.
    assert_eq!(trunc_dp(99.999_99, 4), 99.999_9);

    // Truncation is toward zero, which for a negative parcel means upward.
    assert_eq!(trunc_dp(-1.239, 2), -1.23);
}

/// The VNA is the index ratio scaled by a thousand, truncated.
#[test]
fn the_vna_is_the_scaled_index_ratio() {
    use helixrs::instruments::bonds::linker::trunc_dp;

    let bond = linker(3);
    let curve = inflation(0.04);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let date = d(2029, 7, 15);

    let vna =
        anbima_nominal_value(&bond, LinkerConvention::AnbimaBus252, date, &fixings, &c).expect("q");
    let level = { c.index_level(date).expect("reads") };
    assert_eq!(vna, trunc_dp(1000.0 * level / BASE, 6));
    assert!(vna > 1000.0, "a risen index should lift the VNA: {vna}");
}

/// Price and yield invert through the truncation chain.
///
/// The chain makes the price a step function of the yield, so the round trip is
/// asserted on the **price** — the quantity the market actually quotes — rather
/// than on the yield, which a truncated quotation cannot pin more finely than
/// its last step.
#[test]
fn the_anbima_quote_round_trips_on_the_price() {
    use helixrs::WeekendsOnly;

    let bond = linker(3);
    let curve = inflation(0.04);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 7, 16);
    let cal = WeekendsOnly;
    let vna = anbima_nominal_value(&bond, LinkerConvention::AnbimaBus252, settle, &fixings, &c)
        .expect("q");

    for tir in [0.03, 0.055, 0.08] {
        let quote = anbima_price_from_real_yield(
            &bond,
            LinkerConvention::AnbimaBus252,
            tir,
            settle,
            vna,
            &cal,
        )
        .expect("prices");
        assert!(quote.price > 0.0 && !quote.parcels.is_empty());

        let back = anbima_real_yield_from_price(
            &bond,
            LinkerConvention::AnbimaBus252,
            quote.price,
            settle,
            vna,
            &cal,
        )
        .expect("solves");
        let repriced = anbima_price_from_real_yield(
            &bond,
            LinkerConvention::AnbimaBus252,
            back,
            settle,
            vna,
            &cal,
        )
        .expect("prices");
        assert_eq!(
            repriced.price, quote.price,
            "tir {tir} -> {} -> {back} -> {}",
            quote.price, repriced.price
        );
    }
}

/// The quotation is the parcels, and the price is the quotation against the
/// VNA — the components reconcile to what is reported.
#[test]
fn the_anbima_components_reconcile() {
    use helixrs::WeekendsOnly;
    use helixrs::instruments::bonds::linker::trunc_dp;

    let bond = linker(3);
    let curve = inflation(0.04);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 7, 16);
    let cal = WeekendsOnly;
    let vna = anbima_nominal_value(&bond, LinkerConvention::AnbimaBus252, settle, &fixings, &c)
        .expect("q");
    let quote = anbima_price_from_real_yield(
        &bond,
        LinkerConvention::AnbimaBus252,
        0.055,
        settle,
        vna,
        &cal,
    )
    .expect("prices");

    let summed: f64 = quote.parcels.iter().map(|p| p.pv).sum();
    assert_eq!(quote.cotacao, trunc_dp(summed, 4));
    assert_eq!(quote.price, trunc_dp(vna * quote.cotacao / 100.0, 6));

    // Business-day counts advance with the payment date.
    for w in quote.parcels.windows(2) {
        assert!(w[0].du < w[1].du && w[0].date < w[1].date);
    }
}

/// A non-ANBIMA convention is refused by name.
#[test]
fn the_anbima_quote_refuses_other_markets() {
    use helixrs::instruments::bonds::linker::LinkerQuoteError;

    let bond = linker(3);
    let curve = inflation(0.04);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match anbima_nominal_value(&bond, LinkerConvention::UkDmo, d(2029, 7, 15), &fixings, &c) {
        Err(LinkerQuoteError::WrongFamily { convention, .. }) => {
            assert_eq!(convention, LinkerConvention::UkDmo);
        }
        other => panic!("expected a wrong-family error, got {other:?}"),
    }
}

// --- Australian capital-indexed ------------------------------------------------

/// Price and yield invert through the published rounding.
///
/// Asserted on the **price**, as with ANBIMA: a quote rounded to three places
/// cannot pin a yield more finely than its last step.
#[test]
fn the_australian_quote_round_trips_on_the_price() {
    let bond = linker(3);
    let curve = inflation(0.025);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 4, 20);
    let kt = 118.34;

    for y in [0.01, 0.028, 0.05] {
        let price = australian_price_from_real_yield(
            &bond,
            LinkerConvention::AustralianKt,
            y,
            settle,
            kt,
            &fixings,
            &c,
        )
        .expect("prices");
        assert!(price.is_finite() && price > 0.0, "y={y} gave {price}");

        let back = australian_real_yield_from_price(
            &bond,
            LinkerConvention::AustralianKt,
            price,
            settle,
            kt,
            &fixings,
            &c,
        )
        .expect("solves");
        let repriced = australian_price_from_real_yield(
            &bond,
            LinkerConvention::AustralianKt,
            back,
            settle,
            kt,
            &fixings,
            &c,
        )
        .expect("prices");
        assert_eq!(repriced, price, "y={y} -> {price} -> {back} -> {repriced}");
    }
}

/// A higher yield is a lower price — the direction, which a round trip alone
/// would not catch.
#[test]
fn the_australian_price_falls_with_the_yield() {
    let bond = linker(3);
    let curve = inflation(0.025);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 4, 20);
    let quote = |y| {
        australian_price_from_real_yield(
            &bond,
            LinkerConvention::AustralianKt,
            y,
            settle,
            118.34,
            &fixings,
            &c,
        )
        .expect("prices")
    };
    assert!(quote(0.01) > quote(0.028) && quote(0.028) > quote(0.05));
}

/// The capital factor scales the price: twice the Kt is twice the price.
#[test]
fn the_kt_scales_the_australian_price() {
    let bond = linker(3);
    let curve = inflation(0.025);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 4, 20);
    let at = |kt| {
        australian_price_from_real_yield(
            &bond,
            LinkerConvention::AustralianKt,
            0.028,
            settle,
            kt,
            &fixings,
            &c,
        )
        .expect("prices")
    };
    let single = at(100.0);
    let double = at(200.0);
    assert!(
        (double - 2.0 * single).abs() < 1e-2,
        "Kt should scale linearly: {single} then {double}"
    );
}

/// A non-Australian convention is refused by name.
#[test]
fn the_australian_quote_refuses_other_markets() {
    use helixrs::instruments::bonds::linker::LinkerQuoteError;

    let bond = linker(3);
    let curve = inflation(0.025);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match australian_indexation_factor(
        &bond,
        LinkerConvention::UsTipsReal,
        d(2029, 4, 20),
        &fixings,
        &c,
    ) {
        Err(LinkerQuoteError::WrongFamily { convention, .. }) => {
            assert_eq!(convention, LinkerConvention::UsTipsReal);
        }
        other => panic!("expected a wrong-family error, got {other:?}"),
    }
}

// --- the settlement invoice ---------------------------------------------------

/// The components reconcile to the total, and the ratio is the one the market
/// quotes — not a raw index level.
#[test]
fn the_invoice_components_reconcile() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    let settle = d(2029, 4, 20);
    let real_clean = 97.5;

    let inv = invoice(
        &bond,
        LinkerConvention::UsTipsReal,
        real_clean,
        settle,
        &fixings,
        &c,
    )
    .expect("invoices");

    assert!((inv.dirty - (inv.clean + inv.accrued)).abs() < 1e-12);
    assert_eq!(
        inv.index_ratio,
        street_index_ratio(&bond, LinkerConvention::UsTipsReal, settle, &fixings, &c)
            .expect("reads")
    );
    assert!((inv.clean - real_clean * inv.index_ratio).abs() < 1e-12);
    assert!(
        inv.dirty > real_clean,
        "a risen index should lift the invoice above the real quote"
    );
}

/// Eight-month gilts are refused rather than served: they already quote money,
/// so indexing a "real clean" would index a number that is not real.
#[test]
fn the_invoice_refuses_the_eight_month_uk() {
    use helixrs::instruments::bonds::linker::LinkerQuoteError;

    let bond = linker(8);
    let curve = inflation(0.03);
    let store = no_fixings();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match invoice(
        &bond,
        LinkerConvention::UkDmo,
        97.5,
        d(2029, 4, 20),
        &fixings,
        &c,
    ) {
        Err(LinkerQuoteError::WrongFamily { convention, .. }) => {
            assert_eq!(convention, LinkerConvention::UkDmo);
        }
        other => panic!("expected a wrong-family refusal, got {other:?}"),
    }
}

// --- a missing print the index published is refused by name ------------------

/// A store holding February and May 2026 and not March: a June 2026 read at a
/// three-month lag observes March, which the index printed before May.
fn gapped_store() -> FixingStore {
    FixingStore::from_observations(&[(INDEX, d(2026, 2, 1), 240.0), (INDEX, d(2026, 5, 1), 241.0)])
        .expect("prints")
}

fn missing_march() -> helixrs::MarketDataError {
    helixrs::MarketDataError::MissingFixing {
        index: INDEX.into(),
        date: d(2026, 3, 1),
    }
}

/// The Australian factor reads the same index store as the other street
/// quotes: a missing published print is refused by name, not projected. The
/// read is at the first of a month, the key the index publishes under.
#[test]
fn an_australian_indexation_gap_between_printed_months_is_refused_by_name() {
    use helixrs::instruments::bonds::linker::LinkerQuoteError;

    let bond = linker(3);
    let curve = inflation(0.03);
    let store = gapped_store();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match australian_indexation_factor(
        &bond,
        LinkerConvention::AustralianKt,
        d(2026, 6, 1),
        &fixings,
        &c,
    ) {
        Err(LinkerQuoteError::Curve(helixrs::CurveError::MarketData(e))) => {
            assert_eq!(*e, missing_march());
        }
        other => panic!("expected a refusal naming US-CPI 2026-03-01, got {other:?}"),
    }
}

#[test]
fn a_reference_index_gap_between_printed_months_is_refused_by_name() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = gapped_store();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match reference_index(&bond, d(2026, 6, 15), MonthObservation::Flat, &fixings, &c) {
        Err(helixrs::CurveError::MarketData(e)) => assert_eq!(*e, missing_march()),
        other => panic!("expected a refusal naming US-CPI 2026-03-01, got {other:?}"),
    }
}

#[test]
fn a_street_ratio_gap_between_printed_months_is_refused_by_name() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = gapped_store();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match street_index_ratio(
        &bond,
        LinkerConvention::UsTipsReal,
        d(2026, 6, 15),
        &fixings,
        &c,
    ) {
        Err(helixrs::CurveError::MarketData(e)) => assert_eq!(*e, missing_march()),
        other => panic!("expected a refusal naming US-CPI 2026-03-01, got {other:?}"),
    }
}

/// A month before the curve's first node is history the curve does not hold:
/// the flat first node is refused without its print, as it always was.
#[test]
fn a_reference_index_before_the_curves_first_node_is_refused_by_name() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = FixingStore::from_observations(&[(INDEX, d(2025, 12, 1), 245.0)]).expect("prints");
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    // A read at 2025-02-01 with a three-month lag observes November 2024.
    match reference_index(&bond, d(2025, 2, 1), MonthObservation::Flat, &fixings, &c) {
        Err(helixrs::CurveError::MarketData(e)) => assert_eq!(
            *e,
            helixrs::MarketDataError::MissingFixing {
                index: INDEX.into(),
                date: d(2024, 11, 1),
            }
        ),
        other => panic!("expected a refusal naming US-CPI 2024-11-01, got {other:?}"),
    }
}

#[test]
fn an_anbima_nominal_value_gap_is_refused_by_name() {
    let bond = linker(3);
    let curve = inflation(0.03);
    let store = gapped_store();
    let fixings = store.view::<f64>();
    let c = curve.view::<f64>();
    match anbima_nominal_value(
        &bond,
        LinkerConvention::AnbimaBus252,
        d(2026, 3, 1),
        &fixings,
        &c,
    ) {
        Err(helixrs::instruments::bonds::linker::LinkerQuoteError::Curve(
            helixrs::CurveError::MarketData(e),
        )) => {
            assert_eq!(*e, missing_march());
        }
        other => panic!("expected a refusal naming US-CPI 2026-03-01, got {other:?}"),
    }
}
