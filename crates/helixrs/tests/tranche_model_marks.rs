//! A tranche's recovery floor and copula degrees of freedom as market inputs.
//!
//! `MarketContext::with_recovery_floor` and
//! `with_copula_dof` pin, per credit-index id, the Amraoui–Hitier floor (one
//! parameter on the recovery axis) and the double-t's degrees of freedom (two
//! on the correlation axis). A tranche on `TrancheRecovery::Market` or
//! `TrancheCopula::Market` reads them in the pricing mode. The checks here:
//! contract values keep their bits, market-held values equal contract-held
//! ones, the AD rows are the bumps' first order and SecondOrderForward is their second,
//! a scenario shift is a re-pin, and every
//! refusal names what it refuses.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::d;
use std::sync::Arc;

use helixrs::statics::templates::credit::cdx_na_ig;
use helixrs::{
    AnyInstrument, BaseCorrelation, Book, CdoTranche, CollateralSpec, Copula, CreditError, Curve,
    DayCountFraction, FlatHazard, MarketContext, MarketInputId, PiecewiseDiscount, Priceable,
    PricingError, PricingRiskFactors, RiskAxis, Scenario, ScenarioError, Selector, Shift,
    ShiftType, Survival, Trade, TrancheCopula, TrancheInput, TrancheMark, TrancheRecovery,
};
use jiff::civil::Date;

const POOL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";

fn trade() -> Date {
    d(2026, 5, 21)
}
fn base() -> MarketContext {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    let discount = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(trade(), &pillars).expect("curve"),
    );
    let survival = Survival::FlatHazard(
        FlatHazard::new(trade(), 0.012, DayCountFraction::Act365Fixed).expect("curve"),
    );
    MarketContext::new(trade())
        .with_discount(
            CollateralSpec::Currency("USD".parse().expect("a currency")),
            Arc::new(discount),
        )
        .with_credit_curve(INDEX_ID.parse().unwrap(), Arc::new(survival), Some(0.4))
        .with_base_correlation(
            INDEX_ID.parse().unwrap(),
            Arc::new(
                BaseCorrelation::new(&[(0.03, 0.28), (0.07, 0.42), (0.15, 0.55)]).expect("a curve"),
            ),
        )
}
/// The base market with a floor and a pair of degrees of freedom marked.
fn marked(floor: f64, factor: f64, idiosyncratic: f64) -> MarketContext {
    base()
        .with_recovery_floor(INDEX_ID.parse().unwrap(), floor)
        .expect("a floor")
        .with_copula_dof(INDEX_ID.parse().unwrap(), factor, idiosyncratic)
        .expect("dofs")
}
fn tranche(attach: f64, detach: f64) -> CdoTranche {
    CdoTranche::standard(
        &cdx_na_ig(),
        trade(),
        46,
        5,
        POOL,
        attach,
        detach,
        0.01,
        true,
    )
    .expect("well formed")
}
fn with_view<T>(
    product: &CdoTranche,
    market: &MarketContext,
    f: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    f(&resolved)
}
fn npv(product: &CdoTranche, market: &MarketContext) -> f64 {
    with_view(product, market, |v| product.npv(v).expect("prices"))
}
fn par(product: &CdoTranche, market: &MarketContext) -> f64 {
    with_view(product, market, |v| product.par_rate(v).expect("prices"))
}
/// The value in `SecondOrderForward` seeded on the market input labelled `label`.
fn forward_value(
    product: &CdoTranche,
    market: &MarketContext,
    label: &str,
) -> helixrs::qad::SecondOrderForward<f64> {
    let lifted = market.lift::<f64>();
    let ids: Vec<String> = market
        .view(&lifted)
        .expect("layout")
        .input_ids()
        .iter()
        .map(ToString::to_string)
        .collect();
    let index = ids
        .iter()
        .position(|id| id == label)
        .unwrap_or_else(|| panic!("{label} in {ids:?}"));
    let seeded = market
        .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
        .expect("its own length");
    let view = market.view(&seeded).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("a value")
}
fn book(t: &CdoTranche) -> Book {
    Book::new().with(Trade::new(
        "T",
        AnyInstrument::CdoTranche(Box::new(t.clone())),
        1.0,
    ))
}

/// A tranche on the market's marks prices as the contract tranche at the
/// same numbers, in every combination, and identically across modes.
#[test]
fn a_market_held_tranche_is_the_contract_tranche() {
    let m = marked(0.15, 3.5, 5.0);
    for (a, dt) in [(0.0, 0.03), (0.03, 0.07), (0.15, 0.30)] {
        let cases = [
            (
                tranche(a, dt).on_market_recovery_floor(),
                tranche(a, dt).with_recovery_floor(0.15).expect("a floor"),
            ),
            (
                tranche(a, dt).on_market_copula_dof(),
                tranche(a, dt).with_student_t(3.5, 5.0).expect("dofs"),
            ),
            (
                tranche(a, dt)
                    .on_market_recovery_floor()
                    .on_market_copula_dof(),
                tranche(a, dt)
                    .with_recovery_floor(0.15)
                    .expect("a floor")
                    .with_student_t(3.5, 5.0)
                    .expect("dofs"),
            ),
        ];
        for (on_market, contract) in cases {
            let (v, c) = (npv(&on_market, &m), npv(&contract, &m));
            assert!((v - c).abs() <= 1e-15 * c.abs(), "[{a}, {dt}]: {v} vs {c}");
            let (p, q) = (par(&on_market, &m), par(&contract, &m));
            assert!((p - q).abs() <= 1e-15 * q.abs(), "[{a}, {dt}]: {p} vs {q}");
            // Mode identity: the marks' zero-valued lifts move no value.
            let forward_value = forward_value(&on_market, &m, "factor dof CDX.NA.IG.46v1");
            assert_eq!(forward_value.value(), v, "[{a}, {dt}]");
        }
    }
}

/// A mark, its bumped value, and the first- and second-order bumps.
type Case<'a> = (&'a MarketInputId, &'a dyn Fn(f64) -> f64, f64, f64);

/// `(first, second)` central differences of `value` about zero.
fn bumps(value: &dyn Fn(f64) -> f64, h1: f64, h2: f64) -> (f64, f64) {
    let v = value(0.0);
    (
        (value(h1) - value(-h1)) / (2.0 * h1),
        (value(h2) - 2.0 * v + value(-h2)) / (h2 * h2),
    )
}

/// Each mark's reverse-mode row is the central bump's first order, and a
/// SecondOrderForward lift seeded on it gives the second difference; the rows land on the
/// declared axes and a contract tranche has none of them.
#[test]
fn the_marks_differentiate_as_they_bump() {
    let (floor, factor, idiosyncratic) = (0.15, 3.5, 5.0);
    let m = marked(floor, factor, idiosyncratic);
    for (a, dt) in [(0.0, 0.03), (0.07, 0.15), (0.15, 0.30)] {
        let t = tranche(a, dt)
            .on_market_recovery_floor()
            .on_market_copula_dof();
        let (_, risk) = book(&t).risk_on(&m).expect("risks");
        let row = |id: &MarketInputId| {
            risk.entries()
                .iter()
                .find(|e| &e.id == id)
                .unwrap_or_else(|| panic!("{id} in the risk"))
                .value
        };
        let index: helixrs::CreditIndexId = INDEX_ID.parse().expect("an index");
        let floor_id = MarketInputId::RecoveryFloor {
            index: index.clone(),
        };
        let factor_id = MarketInputId::FactorDof {
            index: index.clone(),
        };
        let idio_id = MarketInputId::IdiosyncraticDof { index };
        assert!(
            risk.on_axis(RiskAxis::Recovery)
                .iter()
                .any(|e| e.id == floor_id)
        );
        let correlation = risk.on_axis(RiskAxis::Correlation);
        assert!(correlation.iter().any(|e| e.id == factor_id));
        assert!(correlation.iter().any(|e| e.id == idio_id));

        let cases: [Case<'_>; 3] = [
            (
                &floor_id,
                &|x| npv(&t, &marked(floor + x, factor, idiosyncratic)),
                1e-6,
                1e-4,
            ),
            (
                &factor_id,
                &|x| npv(&t, &marked(floor, factor + x, idiosyncratic)),
                1e-5,
                1e-3,
            ),
            (
                &idio_id,
                &|x| npv(&t, &marked(floor, factor, idiosyncratic + x)),
                1e-5,
                1e-3,
            ),
        ];
        let value = npv(&t, &m);
        for (id, bumped, h1, h2) in cases {
            let (first, second) = bumps(bumped, h1, h2);
            let label = format!("[{a}, {dt}] {id}");
            assert!(
                first.abs() > 1.0,
                "{label}: the mark moves the value ({first})"
            );
            let ad = row(id);
            assert!(
                (ad - first).abs() <= 1e-6 * first.abs(),
                "{label}: AD {ad} vs bump {first}"
            );
            let j = forward_value(&t, &m, &id.to_string());
            assert_eq!(j.value(), value, "{label}");
            assert!(
                (j.first_derivative() - first).abs() <= 1e-6 * first.abs(),
                "{label}: SecondOrderForward {} vs bump {first}",
                j.first_derivative()
            );
            assert!(
                (j.second_derivative() - second).abs() <= 1e-3 * second.abs().max(10.0),
                "{label}: SecondOrderForward {} vs bump {second}",
                j.second_derivative()
            );
        }

        // The contract tranche on the same market reads none of the marks.
        let contract = tranche(a, dt)
            .with_recovery_floor(floor)
            .expect("a floor")
            .with_student_t(factor, idiosyncratic)
            .expect("dofs");
        let (_, contract_risk) = book(&contract).risk_on(&m).expect("risks");
        assert!(
            contract_risk
                .entries()
                .iter()
                .all(|e| e.id != floor_id && e.id != factor_id && e.id != idio_id),
            "a contract tranche carries no mark row"
        );
    }
}

/// A scenario leg on a mark is the market re-pinned at the moved mark, and
/// out of range it is refused by name.
#[test]
fn a_scenario_moves_a_mark_as_a_re_pin() {
    let m = marked(0.15, 3.5, 5.0);
    let t = tranche(0.03, 0.07)
        .on_market_recovery_floor()
        .on_market_copula_dof();
    let apply = |selector: &str, shift: f64, relative: bool| {
        let selector: Selector = selector.parse().expect("a selector");
        let scenario = if relative {
            Scenario::new("s").with_shift_type(
                selector,
                Shift::Parallel(shift),
                ShiftType::Relative,
            )
        } else {
            Scenario::new("s").with(selector, Shift::Parallel(shift))
        };
        m.under(&scenario)
    };
    for (selector, shift, relative, expected) in [
        (
            "factor_dof(CDX.NA.IG.46v1)",
            0.5,
            false,
            marked(0.15, 4.0, 5.0),
        ),
        (
            "idiosyncratic_dof(CDX.NA.IG.46v1)",
            -1.0,
            false,
            marked(0.15, 3.5, 4.0),
        ),
        (
            "recovery_floor(CDX.NA.IG.46v1)",
            0.05,
            false,
            marked(0.2, 3.5, 5.0),
        ),
        (
            "recovery_floor(CDX.NA.IG.46v1)",
            0.2,
            true,
            marked(0.15 * 1.2, 3.5, 5.0),
        ),
    ] {
        let shocked = apply(selector, shift, relative).expect("in range");
        assert_eq!(
            npv(&t, &shocked).to_bits(),
            npv(&t, &expected).to_bits(),
            "{selector}"
        );
        assert_eq!(shocked, expected, "{selector}");
    }
    assert_eq!(
        "factor_dof(CDX.NA.IG.46v1)"
            .parse::<Selector>()
            .expect("a selector"),
        Selector::tranche_model(INDEX_ID.parse().unwrap(), TrancheInput::FactorDof)
    );
    assert_eq!(
        Selector::tranche_model(INDEX_ID.parse().unwrap(), TrancheInput::IdiosyncraticDof)
            .to_string(),
        "idiosyncratic_dof(CDX.NA.IG.46v1)"
    );
    for (selector, shift) in [
        ("factor_dof(CDX.NA.IG.46v1)", -1.5),
        ("recovery_floor(CDX.NA.IG.46v1)", -0.2),
        ("recovery_floor(CDX.NA.IG.46v1)", 0.9),
    ] {
        let err = apply(selector, shift, false).expect_err("out of range");
        assert!(
            matches!(&err, ScenarioError::CreditModel { selector: s, .. } if s == selector),
            "{err}"
        );
    }
    let slope = Scenario::new("s").with(
        "factor_dof(CDX.NA.IG.46v1)"
            .parse::<helixrs::Selector>()
            .expect("a selector"),
        Shift::Slope {
            level: 0.1,
            per_year: 0.2,
            pivot_years: 1.0,
        },
    );
    assert!(matches!(
        m.under(&slope),
        Err(ScenarioError::UnsupportedShape { .. })
    ));
    // A market without the mark is carried through untouched.
    let bare = base();
    let carried = apply_on(&bare, "factor_dof(CDX.NA.IG.46v1)", 0.5);
    assert_eq!(carried, bare);
}

fn apply_on(m: &MarketContext, selector: &str, shift: f64) -> MarketContext {
    m.under(&Scenario::new("s").with(
        selector.parse::<helixrs::Selector>().expect("a selector"),
        Shift::Parallel(shift),
    ))
    .expect("applies")
}

/// Every refusal names what it refuses: out-of-range marks where they are
/// pinned, a missing mark where it is read, a market floor above the mean
/// recovery, and spellings the core cannot read.
#[test]
fn the_marks_are_refused_by_name() {
    for bad in [1.0, -0.1, f64::NAN] {
        assert!(matches!(
            base().with_recovery_floor(INDEX_ID.parse().unwrap(), bad),
            Err(CreditError::RecoveryFloor(_))
        ));
    }
    for (factor, idiosyncratic) in [(2.0, 4.0), (4.0, 1.5), (f64::INFINITY, 4.0)] {
        assert!(matches!(
            base().with_copula_dof(INDEX_ID.parse().unwrap(), factor, idiosyncratic),
            Err(CreditError::DegreesOfFreedom(_))
        ));
    }

    let lifted = base().lift::<f64>();
    let bare = base();
    let view = bare.view(&lifted).expect("layout");
    let floor = tranche(0.0, 0.03).on_market_recovery_floor();
    let err = view
        .resolve(&floor.risk_factors().expect("declares"))
        .expect_err("refused");
    assert!(
        matches!(&err, PricingError::MissingRecoveryFloor { index } if index.to_string() == INDEX_ID),
        "{err}"
    );
    assert_eq!(
        err.missing_input(),
        Some(("recovery_floor", INDEX_ID.to_owned()))
    );
    let dof = tranche(0.0, 0.03).on_market_copula_dof();
    let err = view
        .resolve(&dof.risk_factors().expect("declares"))
        .expect_err("refused");
    assert!(
        matches!(&err, PricingError::MissingCopulaDof { index } if index.to_string() == INDEX_ID),
        "{err}"
    );
    assert_eq!(
        err.missing_input(),
        Some(("copula_dof", INDEX_ID.to_owned()))
    );

    // The mean recovery is 40%: a market floor above it is refused as the
    // contract one is.
    let m = marked(0.45, 4.0, 4.0);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&floor.risk_factors().expect("declares"))
        .expect("resolves");
    assert!(matches!(
        floor.npv(&resolved),
        Err(PricingError::UnsupportedForProduct { .. })
    ));

    assert_eq!("Market".parse(), Ok(TrancheMark::Market));
    assert_eq!("0.25".parse(), Ok(TrancheMark::Contract(0.25)));
    // The word is read in any case; a different word is refused.
    assert_eq!("market".parse(), Ok(TrancheMark::Market));
    assert!(matches!(
        "mkt".parse::<TrancheMark>(),
        Err(CreditError::Mark(_))
    ));
    assert_eq!(
        TrancheRecovery::from_floor(Some(TrancheMark::Market)),
        Ok(TrancheRecovery::Market)
    );
    assert!(matches!(
        TrancheRecovery::from_floor(Some(TrancheMark::Contract(1.0))),
        Err(CreditError::RecoveryFloor(_))
    ));
    assert_eq!(
        TrancheCopula::from_degrees_of_freedom(
            Some(TrancheMark::Market),
            Some(TrancheMark::Market)
        ),
        Ok(TrancheCopula::Market)
    );
    assert_eq!(
        TrancheCopula::from_degrees_of_freedom(None, None),
        Ok(TrancheCopula::Contract(Copula::Gaussian))
    );
    assert_eq!(
        TrancheCopula::from_degrees_of_freedom(
            Some(TrancheMark::Market),
            Some(TrancheMark::Contract(4.0))
        ),
        Err(CreditError::DegreesOfFreedomSource)
    );
    assert_eq!(
        TrancheCopula::from_degrees_of_freedom(Some(TrancheMark::Market), None),
        Err(CreditError::DegreesOfFreedomPair)
    );
}

/// The market lists each mark under the builder that fills it.
#[test]
fn the_marks_are_listed_and_read_back() {
    let m = marked(0.15, 3.5, 5.0);
    let contents = m.contents();
    assert!(contents.contains(&("recovery_floor", INDEX_ID.to_owned())));
    assert!(contents.contains(&("copula_dof", INDEX_ID.to_owned())));
    assert_eq!(m.recovery_floor(&INDEX_ID.parse().unwrap()), Some(0.15));
    assert_eq!(m.copula_dof(&INDEX_ID.parse().unwrap()), Some((3.5, 5.0)));
    assert_eq!(m.recovery_floor(&"ITRAXX.46v1".parse().unwrap()), None);
    let ids: Vec<String> = m
        .view(&m.lift::<f64>())
        .expect("layout")
        .input_ids()
        .iter()
        .map(ToString::to_string)
        .collect();
    for label in [
        "recovery floor CDX.NA.IG.46v1",
        "factor dof CDX.NA.IG.46v1",
        "idiosyncratic dof CDX.NA.IG.46v1",
    ] {
        assert!(ids.iter().any(|id| id == label), "{label} in {ids:?}");
    }
}
