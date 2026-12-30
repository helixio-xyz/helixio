//! One Act/365F year. Synthetic USD prices and zero rates.
use crate::common::{d, usd};
use helixrs::{
    AnyInstrument, BasketAsset, BasketOption, BasketPayoff as P, CollateralSpec, Curve,
    MarketContext, OptionKind, PiecewiseDiscount,
};
use std::sync::Arc;

fn asset(name: &str, weight: f64, volatility: f64) -> BasketAsset {
    BasketAsset {
        name: name.into(),
        currency: usd(),
        weight,
        volatility,
        yield_rate: 0.,
    }
}

fn market(b: f64) -> MarketContext {
    let today = d(2026, 1, 1);
    let curve = PiecewiseDiscount::from_discount_factors(today, &[(d(2027, 1, 1), 1.)]).unwrap();
    MarketContext::new(today)
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(Curve::Piecewise(curve)),
        )
        .with_equity_spot("A", 100.)
        .unwrap()
        .with_equity_spot("B", b)
        .unwrap()
}

fn option(
    p: P,
    k: f64,
    assets: Vec<BasketAsset>,
    rho: f64,
) -> Result<AnyInstrument, helixrs::BasketOptionError> {
    directional_option(p, k, assets, rho, OptionKind::Call)
}

fn directional_option(
    p: P,
    k: f64,
    assets: Vec<BasketAsset>,
    rho: f64,
    kind: OptionKind,
) -> Result<AnyInstrument, helixrs::BasketOptionError> {
    let c = if assets.len() == 1 {
        vec![vec![1.]]
    } else {
        vec![vec![1., rho], vec![rho, 1.]]
    };
    BasketOption::new(
        helixrs::BasketTerms {
            currency: usd(),
            expiry: d(2027, 1, 1),
            kind,
            strike: k,
            payoff: p,
        },
        assets,
        &c,
    )
    .map(Into::into)
}

fn pair(p: P, k: f64, v: f64, rho: f64, b: f64) -> f64 {
    option(p, k, vec![asset("A", 1., 0.2), asset("B", 1., v)], rho)
        .unwrap()
        .npv(&market(b))
        .unwrap()
}

#[test]
fn limits_and_zero_units() {
    let vanilla = 7.965567455405804;
    for (rho, expected) in [(1., 0.), (-1., 15.8519418878206)] {
        assert!((pair(P::Exchange, 0., 0.2, rho, 100.) - expected).abs() < 1e-11);
    }
    for p in [P::BestOf, P::WorstOf, P::Correlation(100.)] {
        assert!((pair(p, 100., 0.2, 1., 100.) - vanilla).abs() < 1e-11);
    }
    let one = vec![asset("A", 2., 0.2)];
    let mut padded = one.clone();
    padded.insert(0, asset("missing", 0., 0.4));
    for assets in [one, padded] {
        let pv = option(P::Basket, 200., assets, 0.5)
            .unwrap()
            .npv(&market(100.))
            .unwrap();
        assert!((pv - 2. * vanilla).abs() < 1e-11);
    }
}

#[test]
fn invalid_correlations_and_missing_spot() {
    let assets = vec![asset("A", 1., 0.2), asset("C", 1., 0.3)];
    for rho in [-1.01, 1.01, f64::NAN] {
        assert!(option(P::Basket, 100., assets.clone(), rho).is_err());
    }
    assert!(
        option(P::Basket, 100., assets.clone(), 0.)
            .unwrap()
            .npv(&market(100.))
            .is_err()
    );
    let mut three = assets;
    three.push(asset("B", 1., 0.1));
    assert!(
        BasketOption::new(
            helixrs::BasketTerms {
                currency: usd(),
                expiry: d(2027, 1, 1),
                kind: OptionKind::Call,
                strike: 100.,
                payoff: P::Basket
            },
            three,
            &[vec![1., 1., 0.], vec![1., 1., 1.], vec![0., 1., 1.]]
        )
        .is_err()
    );
}

#[test]
fn simulated_payoffs_match_quadrature() {
    // Integrate over independent standard normals x,y with terminal prices
    // 100 exp(0.2 x - 0.02), 95 exp(0.3 (rho x + sqrt(1-rho²) y) - 0.045).
    // Condition on x, price the remaining lognormal calls analytically,
    // then use 100,000 midpoint intervals over [-10, 10] for x.
    // Relative tolerances allow for fixed-stream sampling error. The small
    // spread put has a larger relative error despite a smaller dollar miss.
    use OptionKind::{Call, Put};
    for (payoff, kind, strike, rho, reference, tolerance) in [
        (P::Basket, Call, 195., 0.4, 16.279127, 0.012),
        (P::BestOf, Call, 100., 0.4, 14.004620, 0.012),
        (P::WorstOf, Call, 100., 0.9, 6.103532, 0.012),
        (P::Spread, Call, 5., 0.4, 10.933359, 0.012),
        (P::Spread, Put, -5., 0.999, 1.061105, 0.035),
    ] {
        let assets = vec![asset("A", 1., 0.2), asset("B", 1., 0.3)];
        let pv = directional_option(payoff, strike, assets, rho, kind)
            .unwrap()
            .npv(&market(95.))
            .unwrap();
        assert!(
            (pv - reference).abs() <= tolerance * reference,
            "{payoff:?} {kind:?}: got {pv}, expected {reference}"
        );
    }
}

#[test]
fn signed_sum_matches_spread_and_extrema_partition_calls() {
    let spread = pair(P::Spread, 5., 0.3, 0.4, 95.);
    let sum = option(
        P::Basket,
        5.,
        vec![asset("A", 1., 0.2), asset("B", -1., 0.3)],
        0.4,
    )
    .unwrap();
    assert_eq!(spread, sum.npv(&market(95.)).unwrap());
    let total = pair(P::BestOf, 100., 0.2, 0.4, 100.) + pair(P::WorstOf, 100., 0.2, 0.4, 100.);
    assert!((total - 2. * 7.965567455405804).abs() < 0.25);
}

#[test]
fn margrabe_against_independent_box_muller() {
    let analytic = pair(P::Exchange, 0., 0.3, 0.4, 95.);
    let mut seed = 130_u32;
    let mut uniform = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (f64::from(seed) + 0.5) / 4294967296.
    };
    let (mut sum, mut squares) = (0., 0.);
    let paths = 200_000;
    for _ in 0..paths {
        let r = (-2. * uniform().ln()).sqrt();
        let angle = std::f64::consts::TAU * uniform();
        let x = r * angle.cos();
        let y = 0.4 * x + 0.84_f64.sqrt() * r * angle.sin();
        let payoff = (100. * (0.2 * x - 0.02).exp() - 95. * (0.3 * y - 0.045).exp()).max(0.);
        sum += payoff;
        squares += payoff * payoff;
    }
    let n = f64::from(paths);
    let mean = sum / n;
    let se = ((squares / n - mean * mean) / (n - 1.)).sqrt();
    println!("Margrabe {analytic}, MC {mean}, SE {se}");
    assert!((mean - analytic).abs() < se);
}

#[test]
fn grid_exchange_convergence() {
    for rho in [0., 0.5, 0.9] {
        let o = option(
            P::Exchange,
            0.,
            vec![asset("A", 1., 0.2), asset("B", 1., 0.25)],
            rho,
        )
        .unwrap();
        let m = market(100.);
        let reference = o.npv(&m).unwrap();
        if rho == 0.9 {
            assert!(o.grid_prices(&m, &[32], &[], &[], None).unwrap()[0].warning);
            continue;
        }
        let rows = o
            .grid_prices(&m, &[32, 64, 128], &[], &[], Some(reference))
            .unwrap();
        println!("rho {rho} reference {reference} {rows:?}");
        assert!(rows[1..].iter().all(|r| r.order.unwrap() > 1.7));
        assert!(rows.iter().all(|r| !r.warning));
        assert!(rows[2].error.unwrap().abs() < if rho == 0. { 0.008 } else { 0.0015 });
    }
}
