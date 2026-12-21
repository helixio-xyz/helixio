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
