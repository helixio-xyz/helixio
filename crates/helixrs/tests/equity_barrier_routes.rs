//! The single-barrier equity option priced two ways: the closed form, and the
//! finite-difference grid the pricer switches to when a cash dividend falls
//! before expiry.
//!
//! A cash dividend of one billionth of the spot selects the grid and moves the
//! value by less than that, so both routes price the same contract: spot 100,
//! strike either side of it, a barrier at 90 or 115, one year, with a 4%
//! continuous yield so the carry terms are live.
//!
//! # Oracle
//!
//! The finite-difference grid, an independent numerical route in this library.
//! It converges on the contract's value as the grid refines, so the closed
//! form is held to it within the grid's own error: the gap at 512 intervals is
//! bounded, and is smaller than the gap at 128.

use crate::common::{d, usd};
use helixrs::core::finite_difference::{Line, Scheme, march};
use std::sync::Arc;

use helixrs::marketdata::rate_vol::VolConvention;
use helixrs::{
    BarrierKind, CollateralSpec, Curve, EquityOption, FutureOptionVolSurface, MarketContext,
    OptionKind, PiecewiseDiscount, Priceable, PricingRiskFactors,
};

const NAME: &str = "ACME";
const YIELD: f64 = 0.04;

fn market(rate: f64, vol: f64) -> MarketContext {
    let today = d(2014, 10, 8);
    let pillar = d(2030, 1, 1);
    let days = f64::from((pillar - today).get_days());
    let curve = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(today, &[(pillar, (-rate * days / 365.0).exp())])
            .expect("flat"),
    );
    MarketContext::new(today)
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve))
        .with_equity_spot(NAME, 100.0)
        .expect("a spot")
        .with_equity_vols(
            NAME,
            FutureOptionVolSurface::flat(today, vol, VolConvention::Lognormal).expect("flat"),
        )
}

fn npv(o: &EquityOption, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    o.npv(
        &view
            .resolve(&o.risk_factors().expect("declares"))
            .expect("resolves"),
    )
    .expect("prices")
}

/// The largest gap between the two routes over every barrier kind, call and
/// put, struck at 85, 100 and 120, on a grid of `intervals`.
fn largest_gap(m: &MarketContext, intervals: usize) -> f64 {
    let mut largest = 0.0_f64;
    for (barrier, level) in [
        (BarrierKind::DownOut, 90.0),
        (BarrierKind::DownIn, 90.0),
        (BarrierKind::UpOut, 115.0),
        (BarrierKind::UpIn, 115.0),
    ] {
        for strike in [85.0, 100.0, 120.0] {
            for kind in [OptionKind::Call, OptionKind::Put] {
                let option = EquityOption::new(NAME, usd(), kind, strike, d(2015, 10, 8), 1.0)
                    .expect("well formed")
                    .with_barrier(barrier, level, 0.0)
                    .expect("a barrier");
                let closed = npv(
                    &option
                        .clone()
                        .with_barrier_carry(YIELD, vec![], intervals)
                        .expect("a yield"),
                    m,
                );
                let grid = npv(
                    &option
                        .with_barrier_carry(YIELD, vec![(d(2015, 4, 8), 1e-9)], intervals)
                        .expect("a dividend"),
                    m,
                );
                largest = largest.max((grid - closed).abs());
            }
        }
    }
    largest
}

#[test]
fn the_closed_form_agrees_with_the_grid_as_it_refines() {
    for (rate, vol) in [(0.01, 0.20), (0.05, 0.10)] {
        let m = market(rate, vol);
        let coarse = largest_gap(&m, 128);
        let fine = largest_gap(&m, 512);
        println!("barrier {rate} {vol} errors {coarse} {fine}");
        assert!(
            fine < 0.02,
            "rate {rate} vol {vol}: {fine} at 512 intervals"
        );
        assert!(
            fine < 0.5 * coarse,
            "rate {rate} vol {vol}: {fine} at 512 against {coarse} at 128"
        );
    }
}

// Risk-neutral CRR recursion, independent of the PDE discretization.
fn american_put_tree(steps: i32) -> f64 {
    let dt = 1. / f64::from(steps);
    let up = (0.2 * dt.sqrt()).exp();
    let df = (-0.05 * dt).exp();
    let p = (1. / df - 1. / up) / (up - 1. / up);
    let mut values: Vec<_> = (0..=steps)
        .map(|i| (100. - 100. * up.powi(2 * i - steps)).max(0.))
        .collect();
    let mut bottom = 100. * up.powi(-steps);
    for j in (0..steps).rev() {
        bottom *= up;
        let mut s = bottom;
        for i in 0..=usize::try_from(j).unwrap() {
            values[i] = (df * (p * values[i + 1] + (1. - p) * values[i])).max(100. - s);
            s *= up * up;
        }
    }
    values[0]
}

#[test]
fn grid_put_convergence() {
    let m = market(0.05, 0.2);
    let put = EquityOption::new(NAME, usd(), OptionKind::Put, 100., d(2015, 10, 8), 1.).unwrap();
    let eur = helixrs::AnyInstrument::from(put.clone());
    let am = helixrs::AnyInstrument::from(put.american().unwrap());
    for (o, reference, min_order) in [
        (&eur, eur.npv(&m).unwrap(), 1.9),
        (&am, american_put_tree(8192), 1.0),
    ] {
        let rows = o
            .grid_prices(&m, &[64, 128, 256, 512], &[], &[], Some(reference))
            .unwrap();
        println!("put reference {reference} {rows:?}");
        assert!(rows[1..].iter().all(|r| r.order.unwrap() > min_order));
        assert!(rows[3].error.unwrap().abs() < 0.003);
    }
}

#[test]
fn grid_events_and_diagnostics() {
    let m = market(0.05, 0.2);
    let day = d(2015, 3, 17);
    let put = EquityOption::new(NAME, usd(), OptionKind::Put, 100., d(2015, 10, 8), 1.).unwrap();
    let vanilla = helixrs::AnyInstrument::from(put.clone());
    let rows = vanilla
        .grid_prices(&m, &[4, 128], &[day], &[], None)
        .unwrap();
    assert!(rows[0].warning && rows[0].price.is_finite());
    assert!(rows[1].price > vanilla.npv(&m).unwrap());
    assert!(
        vanilla
            .grid_prices(&m, &[32], &[d(2016, 1, 1)], &[], None)
            .is_err()
    );
    let out = helixrs::AnyInstrument::from(
        put.with_barrier(BarrierKind::DownOut, 85., 0.)
            .unwrap()
            .with_barrier_carry(0., vec![(day, 2.)], 128)
            .unwrap(),
    );
    let continuous = out.grid_prices(&m, &[128], &[], &[], None).unwrap()[0].price;
    let discrete = out
        .grid_prices(&m, &[128], &[], &[day, d(2015, 10, 8)], None)
        .unwrap()[0]
        .price;
    assert!(discrete > continuous);
    let mut seen = vec![];
    let times = [17. / 365., 205. / 365.];
    march(1., 8, Scheme::Damped, &times, |end, _, _, event| {
        if let Some(i) = event {
            seen.push((i, end));
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, [(0, times[0]), (1, times[1])]);
}

#[test]
fn grid_off_step_dates_match_discounted_cash_flows() {
    // Deep ITM with negligible volatility. A one-day error costs over 0.001
    // on the cash dividend and over 0.02 on the early strike payment.
    let m = market(0.05, 0.0001);
    let day = d(2015, 3, 17);
    let years = f64::from((day - d(2014, 10, 8)).get_days()) / 365.;
    let df = (-0.05 * years).exp();
    let put = EquityOption::new(NAME, usd(), OptionKind::Put, 180., d(2015, 10, 8), 1.).unwrap();
    let bermudan = helixrs::AnyInstrument::from(put);
    let pv = bermudan.grid_prices(&m, &[128], &[day], &[], None).unwrap()[0].price;
    assert!((pv - (180. * df - 100.)).abs() < 0.0005, "{pv}");
    let call = EquityOption::new(NAME, usd(), OptionKind::Call, 20., d(2015, 10, 8), 1.)
        .unwrap()
        .with_barrier(BarrierKind::DownOut, 5., 0.)
        .unwrap()
        .with_barrier_carry(0., vec![(day, 10.)], 128)
        .unwrap();
    let pv = npv(&call, &m);
    assert!(
        (pv - (100. - 10. * df - 20. * (-0.05_f64).exp())).abs() < 0.0005,
        "{pv}"
    );
}

#[test]
fn grid_implicit_local_coefficients_and_instability() {
    // u(s,t) = s + t is exact with unit drift and arbitrary local variance.
    let x = [0., 0.1, 0.5, 1.];
    let mut v = x;
    let mut line = Line::new();
    march(1., 8, Scheme::Implicit, &[], |t, h, theta, _| {
        assert_eq!(theta, 1.);
        let warning = line.advance(&x, &mut v, h, theta, [t, 1. + t], |s| (s + t, 1., 0.))?;
        assert!(!warning);
        Ok(())
    })
    .unwrap();
    for (value, s) in v.iter().zip(x) {
        assert!((value - s - 1.).abs() < 1e-12);
    }
    assert!(
        line.advance(&x, &mut v, 1., 1., [0., 1.], |_| (0., 0., -2.))
            .is_err()
    );
    assert!(march(1., 8, Scheme::Damped, &[0.7, 0.2], |_, _, _, _| Ok(())).is_err());
}
