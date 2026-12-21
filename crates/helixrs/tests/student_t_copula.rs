//! The double-t copula on a CDO tranche and an nth-to-default basket.
//!
//! Under `Copula::StudentT { factor_dof,
//! idiosyncratic_dof }` the
//! latent variable is `√ρ·M + √(1−ρ)·Zᵢ` with `M` and `Zᵢ` unit-variance
//! Student-t, the threshold the inverse of its convolution CDF. This file covers the
//! products: the Gaussian default is untouched, the whole structure keeps
//! the index's loss, the t moves spread up the structure, AD is the bumps',
//! a credit event keeps the copula, and bad degrees of freedom are refused.
//!
//! The index family is a public market name; the figures here are made up, not a
//! market record.

use crate::common::pricing::{npv, with_view};
use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::statics::templates::credit::{cds_standard, cdx_na_ig};
use jiff::civil::Date;

/// A single name's identity on the standard North American tier and clause.
fn cid(name: &str) -> helixrs::CreditCurveId {
    if let Ok(id) = name.parse::<helixrs::CreditCurveId>() {
        return id;
    }
    format!("{name}/SeniorUnSec/XR14/USD")
        .parse()
        .expect("a credit identity")
}
use helixrs::{
    BaseCorrelation, CdoTranche, CollateralSpec, Copula, CreditError, CreditEvent, Curve,
    DayCountFraction, FlatHazard, MarketContext, NthToDefaultSwap, PiecewiseDiscount, Priceable,
    PricingRiskFactors, Survival,
};

const POOL: f64 = 10_000_000.0;
const INDEX_ID: &str = "CDX.NA.IG.46v1";
const T4: Copula = Copula::StudentT {
    factor_dof: 4.0,
    idiosyncratic_dof: 4.0,
};

fn trade() -> Date {
    d(2026, 5, 21)
}
fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(trade(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(trade(), &pillars).expect("curve"))
}
fn survival(hazard: f64) -> Survival {
    Survival::FlatHazard(
        FlatHazard::new(trade(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
    )
}
fn skew(shift: f64) -> BaseCorrelation {
    BaseCorrelation::new(&[(0.03, 0.28 + shift), (0.07, 0.42), (0.15, 0.55)]).expect("a curve")
}
fn market_on(hazard: f64, recovery: f64, correlation: BaseCorrelation) -> MarketContext {
    MarketContext::new(trade())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(
            INDEX_ID.parse().unwrap(),
            Arc::new(survival(hazard)),
            Some(recovery),
        )
        .with_base_correlation(INDEX_ID.parse().unwrap(), Arc::new(correlation))
}
fn market(hazard: f64, recovery: f64, shift: f64) -> MarketContext {
    market_on(hazard, recovery, skew(shift))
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
fn t_tranche(attach: f64, detach: f64) -> CdoTranche {
    tranche(attach, detach)
        .with_student_t(4.0, 4.0)
        .expect("dofs above 2")
}
fn basket_market(hazard_a: f64, recovery_b: f64, rho: f64) -> MarketContext {
    let mut m = MarketContext::new(trade())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()));
    for (name, hazard, recovery) in [
        ("A", hazard_a, 0.40),
        ("B", 0.012, recovery_b),
        ("C", 0.020, 0.40),
    ] {
        m = m.with_credit_curve(cid(name), Arc::new(survival(hazard)), Some(recovery));
    }
    m.with_basket_correlation("ABC", rho).expect("in range")
}
fn basket(n: usize) -> NthToDefaultSwap {
    NthToDefaultSwap::standard(
        &cds_standard(),
        trade(),
        vec![cid("A"), cid("B"), cid("C")],
        n,
        usd(),
        5,
        POOL,
        0.01,
        0.0,
        true,
    )
    .expect("well formed")
    .on_market_correlation("ABC")
}

fn par<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &MarketContext) -> f64 {
    with_view(product, market, |v| product.par_rate(v).expect("prices"))
}
/// The value in `SecondOrderForward` seeded on the market input whose id contains `label`.
fn forward_value<P: Priceable<helixrs::qad::SecondOrderForward<f64>> + PricingRiskFactors>(
    product: &P,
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
        .position(|id| id.contains(label))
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
/// `(first, second)` central differences of `value` about zero.
fn bumps(value: &dyn Fn(f64) -> f64, h1: f64, h2: f64) -> (f64, f64) {
    let v = value(0.0);
    (
        (value(h1) - value(-h1)) / (2.0 * h1),
        (value(h2) - 2.0 * v + value(-h2)) / (h2 * h2),
    )
}
fn assert_matches(
    label: &str,
    j: helixrs::qad::SecondOrderForward<f64>,
    value: f64,
    first: f64,
    second: f64,
) {
    assert!(
        (j.value() - value).abs() <= 1e-9 * value.abs().max(1.0),
        "{label}"
    );
    assert!(
        (j.first_derivative() - first).abs() < 1e-6 * first.abs().max(1.0),
        "{label}: {} vs {first}",
        j.first_derivative()
    );
    assert!(
        (j.second_derivative() - second).abs() < 1e-3 * second.abs().max(10.0),
        "{label}: {} vs {second}",
        j.second_derivative()
    );
}

/// The Gaussian is every product's default, and the double-t with a million
/// degrees of freedom is the Gaussian to the model's O(1/ν).
#[test]
fn the_gaussian_is_the_default_and_the_limit() {
    assert_eq!(tranche(0.0, 0.03).copula, Copula::Gaussian.into());
    assert_eq!(basket(1).copula, Copula::Gaussian);
    let m = market(0.012, 0.40, 0.0);
    let limit = |t: CdoTranche| t.with_student_t(1e6, 1e6).expect("dofs");
    for (a, dt) in [(0.0, 0.03), (0.07, 0.15), (0.15, 0.30)] {
        let (g, t) = (npv(&tranche(a, dt), &m), npv(&limit(tranche(a, dt)), &m));
        assert!((g - t).abs() < 1e-6 * POOL, "[{a}, {dt}]: {g} vs {t}");
    }
    let bm = basket_market(0.008, 0.40, 0.3);
    for n in 1..=3 {
        let t = basket(n).with_student_t(1e6, 1e6).expect("dofs");
        let (g, t) = (npv(&basket(n), &bm), npv(&t, &bm));
        assert!((g - t).abs() < 1e-6 * POOL, "n={n}: {g} vs {t}");
    }
}

/// The whole structure is copula-free — with a recovery floor too.
#[test]
fn the_whole_structure_keeps_the_index_loss() {
    let m = market(0.012, 0.40, 0.0);
    let gaussian = npv(&tranche(0.0, 1.0), &m);
    for t in [
        t_tranche(0.0, 1.0),
        t_tranche(0.0, 1.0)
            .with_recovery_floor(0.1)
            .expect("a floor"),
        tranche(0.0, 1.0).with_student_t(3.0, 12.0).expect("dofs"),
    ] {
        let value = npv(&t, &m);
        assert!(
            (value - gaussian).abs() <= 1e-9 * gaussian.abs(),
            "{value} vs {gaussian}"
        );
    }
}

/// At one flat correlation the t's fat tails move spread to the senior
/// tranches and out of the mezzanine; a basket's first default is less
/// likely and its last likelier. (Under a skew a tranche differences two
/// base tranches at different correlations, and no ordering is promised.)
#[test]
fn the_t_moves_loss_up_the_structure() {
    let m = market_on(
        0.012,
        0.40,
        BaseCorrelation::new(&[(0.03, 0.3), (0.15, 0.3)]).expect("a curve"),
    );
    for (a, dt) in [(0.03, 0.07), (0.07, 0.15)] {
        assert!(
            par(&t_tranche(a, dt), &m) < par(&tranche(a, dt), &m),
            "[{a}, {dt}]"
        );
    }
    for (a, dt) in [(0.15, 0.30), (0.30, 1.0)] {
        assert!(
            par(&t_tranche(a, dt), &m) > par(&tranche(a, dt), &m),
            "[{a}, {dt}]"
        );
    }
    let bm = basket_market(0.008, 0.40, 0.3);
    let t = |n| basket(n).with_student_t(4.0, 4.0).expect("dofs");
    assert!(par(&t(1), &bm) < par(&basket(1), &bm));
    assert!(par(&t(3), &bm) > par(&basket(3), &bm));
}

/// A t tranche — alone and under a floor — in each lifted input: the
/// hazard, the market recovery and the base correlation at its detachment.
#[test]
fn a_t_tranche_differentiates_as_it_bumps() {
    let (hazard, recovery) = (0.012, 0.40);
    let base = market(hazard, recovery, 0.0);
    for t in [
        t_tranche(0.0, 0.03),
        t_tranche(0.03, 0.07),
        t_tranche(0.15, 0.30)
            .with_recovery_floor(0.1)
            .expect("a floor"),
    ] {
        let label = format!("[{}, {}]", t.attach, t.detach);
        let value = npv(&t, &base);
        let (first, second) = bumps(&|x| npv(&t, &market(hazard, recovery + x, 0.0)), 1e-6, 1e-4);
        assert_matches(
            &format!("{label} recovery"),
            forward_value(&t, &base, "recovery"),
            value,
            first,
            second,
        );
        let (first, second) = bumps(&|x| npv(&t, &market(hazard + x, recovery, 0.0)), 1e-7, 1e-5);
        assert_matches(
            &format!("{label} hazard"),
            forward_value(&t, &base, "credit(CDX.NA.IG.46v1) level 0"),
            value,
            first,
            second,
        );
        if t.attach == 0.0 {
            let (first, second) = bumps(&|x| npv(&t, &market(hazard, recovery, x)), 1e-6, 1e-4);
            assert_matches(
                &format!("{label} correlation"),
                forward_value(&t, &base, "base correlation CDX.NA.IG.46v1 3%"),
                value,
                first,
                second,
            );
        }
    }
}

/// A t basket in a constituent's hazard and recovery and the market basket
/// correlation.
#[test]
fn a_t_basket_differentiates_as_it_bumps() {
    let (hazard, recovery, rho) = (0.008, 0.40, 0.30);
    let base = basket_market(hazard, recovery, rho);
    for n in [1, 2] {
        let b = basket(n).with_student_t(5.0, 3.5).expect("dofs");
        let value = npv(&b, &base);
        for (label, bumped, h1, h2) in [
            (
                "credit(A/SeniorUnSec/XR14/USD) level 0",
                &(|x: f64| npv(&b, &basket_market(hazard + x, recovery, rho)))
                    as &dyn Fn(f64) -> f64,
                1e-7,
                1e-5,
            ),
            (
                "recovery B/SeniorUnSec/XR14/USD",
                // The basket's recovery scales its protection: linear, so a
                // wide second-order step reads its zero curvature above
                // rounding.
                &|x: f64| npv(&b, &basket_market(hazard, recovery + x, rho)),
                1e-6,
                1e-2,
            ),
            (
                "ABC",
                &|x: f64| npv(&b, &basket_market(hazard, recovery, rho + x)),
                1e-6,
                1e-4,
            ),
        ] {
            let (first, second) = bumps(bumped, h1, h2);
            assert_matches(
                &format!("{n}: {label}"),
                forward_value(&b, &base, label),
                value,
                first,
                second,
            );
        }
    }
}

/// A basket on the market's degrees of freedom is the contract t basket on
/// the same values, and differentiates in each as its bumps do.
#[test]
fn a_basket_on_market_degrees_of_freedom_differentiates_as_it_bumps() {
    let index: helixrs::CreditIndexId = "CDX.NA.IG.46v1".parse().expect("an index id");
    let (hazard, recovery, rho) = (0.008, 0.40, 0.30);
    let dofs = |factor: f64, idiosyncratic: f64| {
        basket_market(hazard, recovery, rho)
            .with_copula_dof(index.clone(), factor, idiosyncratic)
            .expect("above 2")
    };
    let base = dofs(5.0, 3.5);
    for n in [1, 2] {
        let marked = basket(n).on_market_copula_dof(index.clone());
        let contract = basket(n).with_student_t(5.0, 3.5).expect("dofs");
        let value = npv(&marked, &base);
        assert_eq!(value, npv(&contract, &base), "{n}");
        for (label, bumped) in [
            (
                "factor dof",
                &(|x: f64| npv(&marked, &dofs(5.0 + x, 3.5))) as &dyn Fn(f64) -> f64,
            ),
            ("idiosyncratic dof", &|x: f64| {
                npv(&marked, &dofs(5.0, 3.5 + x))
            }),
        ] {
            let (first, second) = bumps(bumped, 1e-5, 1e-3);
            assert_matches(
                &format!("{n}: {label}"),
                forward_value(&marked, &base, label),
                value,
                first,
                second,
            );
        }
    }
    // Without the marks the basket is refused by name.
    let unmarked = basket(1).on_market_copula_dof(index);
    let lifted = basket_market(hazard, recovery, rho).lift::<f64>();
    let m = basket_market(hazard, recovery, rho);
    let view = m.view(&lifted).expect("layout");
    assert!(
        view.resolve(&unmarked.risk_factors().expect("declares"))
            .is_err()
    );
}

/// A credit event settles as it would under any copula and the eroded
/// tranche keeps the t.
#[test]
fn an_eroded_tranche_keeps_its_copula() {
    let event = CreditEvent {
        entity: "ACME".to_owned(),
        weight: 1.0 / 125.0,
        auction_recovery: 0.40,
        event_date: d(2026, 7, 10),
    };
    let (after, settled) = t_tranche(0.03, 0.07)
        .after_credit_event(&event)
        .expect("an event");
    let (_, gaussian) = tranche(0.03, 0.07)
        .after_credit_event(&event)
        .expect("an event");
    assert_eq!(settled, gaussian);
    assert_eq!(after.copula, T4.into());
}

/// Degrees of freedom at or below 2 have no variance to scale to one, and
/// a non-finite one is the Gaussian by another name: both refused, as is
/// half a pair.
#[test]
fn degrees_of_freedom_are_refused_below_the_variance_bound() {
    for bad in [2.0, 1.5, -3.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            tranche(0.0, 0.03).with_student_t(bad, 4.0),
            Err(CreditError::DegreesOfFreedom(_))
        ));
        assert!(matches!(
            basket(1).with_student_t(4.0, bad),
            Err(CreditError::DegreesOfFreedom(_))
        ));
    }
    assert_eq!(
        Copula::from_degrees_of_freedom(None, None),
        Ok(Copula::Gaussian)
    );
    assert_eq!(
        Copula::from_degrees_of_freedom(Some(4.0), Some(4.0)),
        Ok(T4)
    );
    assert!(matches!(
        Copula::from_degrees_of_freedom(Some(4.0), None),
        Err(CreditError::DegreesOfFreedomPair)
    ));
}
