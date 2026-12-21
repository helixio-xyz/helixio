//! The European equity option against the Black-Scholes closed form:
//! price, delta, vega and parity.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::market::risk::{MarketInputId, axis_of};
use helixrs::marketdata::rate_vol::VolConvention;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Curve, EquityOption, EquityOptionError,
    FutureOptionVolSurface, MarketContext, OptionKind, PiecewiseDiscount, Priceable, PricingError,
    PricingRiskFactors, RiskAxis, Trade,
};

const NAME: &str = "ACME";
const VALUATION: (i32, u32, u32) = (2014, 10, 8);
const RATE: f64 = 0.01;
const VOL: f64 = 0.20;

fn today() -> Date {
    d(VALUATION.0, VALUATION.1, VALUATION.2)
}

/// A flat 1% Act/360 curve, spot 100 and a flat 20% vol.
fn market(with_vols: bool) -> MarketContext {
    let pillar = d(2030, 1, 1);
    let days = f64::from((pillar - today()).get_days());
    let curve = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            today(),
            &[(pillar, (-RATE * days / 360.0).exp())],
        )
        .expect("flat"),
    );
    let m = MarketContext::new(today())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve))
        .with_equity_spot(NAME, 100.0)
        .expect("a spot");
    if with_vols {
        m.with_equity_vols(
            NAME,
            FutureOptionVolSurface::flat(today(), VOL, VolConvention::Lognormal).expect("flat"),
        )
    } else {
        m
    }
}

fn option(kind: OptionKind, quantity: f64) -> EquityOption {
    EquityOption::new(NAME, usd(), kind, 100.0, d(2015, 1, 8), quantity).expect("well formed")
}

fn npv(o: &EquityOption, m: &MarketContext) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    o.npv(&view.resolve(&o.risk_factors().expect("declares"))?)
}

/// `(value, delta, vega)` of one share by the closed form: 92 days, the
/// discount on Act/360 and the vol's time on ACT/365F.
fn closed_form() -> (f64, f64, f64) {
    let n = helixrs::qad::special::normal_cdf::<f64>;
    let p = (-RATE * 92.0 / 360.0).exp();
    let tau: f64 = 92.0 / 365.0;
    let (s, k) = (100.0, 100.0);
    let f = s / p;
    let sd = VOL * tau.sqrt();
    let d1 = (f / k).ln() / sd + 0.5 * sd;
    let d2 = d1 - sd;
    let pdf = (-0.5 * d1 * d1).exp() / (2.0 * std::f64::consts::PI).sqrt();
    (p * (f * n(d1) - k * n(d2)), n(d1), s * pdf * tau.sqrt())
}

#[test]
fn the_call_is_black_scholes_on_the_forward() {
    let (value, _, _) = closed_form();
    let got = npv(&option(OptionKind::Call, 1.0), &market(true)).unwrap();
    assert!((got - value).abs() < 1e-12, "{got} against {value}");
    let short = npv(&option(OptionKind::Call, -10.0), &market(true)).unwrap();
    assert!((short + 10.0 * value).abs() < 1e-11);
}

#[test]
fn call_less_put_is_the_forward_contract() {
    let m = market(true);
    let parity = npv(&option(OptionKind::Call, 1.0), &m).unwrap()
        - npv(&option(OptionKind::Put, 1.0), &m).unwrap();
    let p = (-RATE * 92.0 / 360.0).exp();
    assert!((parity - (100.0 - 100.0 * p)).abs() < 1e-12, "{parity}");
}

#[test]
fn delta_and_vega_land_on_their_axes() {
    let (_, delta, vega) = closed_form();
    let book = Book::new()
        .with(Trade::new(
            "OPT-1",
            AnyInstrument::EquityOption(Box::new(option(OptionKind::Call, 1.0))),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&market(true)).expect("risks");
    let on = |axis| -> Vec<(MarketInputId, f64)> {
        risk.entries()
            .iter()
            .filter(|e| axis_of(&e.id) == Some(axis))
            .map(|e| (e.id.clone(), e.value))
            .collect()
    };
    let spot = on(RiskAxis::Equity);
    assert_eq!(spot.len(), 1);
    assert!(
        (spot[0].1 - delta).abs() < 1e-12,
        "{spot:?} against {delta}"
    );
    let vol = on(RiskAxis::EquityVol);
    assert_eq!(vol.len(), 1);
    assert_eq!(
        vol[0].0,
        MarketInputId::EquityVolNode {
            name: NAME.to_owned(),
            expiry: None,
            strike_bp: None
        }
    );
    assert_eq!(vol[0].0.to_string(), "equity vol ACME");
    assert!((vol[0].1 - vega).abs() < 1e-10, "{vol:?} against {vega}");
}

#[test]
fn what_it_cannot_price_is_refused() {
    assert!(matches!(
        npv(&option(OptionKind::Call, 1.0), &market(false)),
        Err(PricingError::MissingEquityVols { name }) if name == NAME
    ));
    let normal = market(false).with_equity_vols(
        NAME,
        FutureOptionVolSurface::flat(today(), 5.0, VolConvention::Normal).expect("flat"),
    );
    assert!(npv(&option(OptionKind::Call, 1.0), &normal).is_err());
    // Expired: nothing.
    let mut expired = option(OptionKind::Call, 1.0);
    expired.expiry = today();
    assert_eq!(npv(&expired, &market(true)).unwrap(), 0.0);
    let expiry = d(2015, 1, 8);
    assert_eq!(
        EquityOption::new(NAME, usd(), OptionKind::Call, 0.0, expiry, 1.0),
        Err(EquityOptionError::NonPositiveStrike)
    );
    assert_eq!(
        EquityOption::new(NAME, usd(), OptionKind::Call, 1.0, expiry, 0.0),
        Err(EquityOptionError::ZeroQuantity)
    );
}

#[test]
fn an_american_put_is_worth_more_and_a_call_on_a_non_payer_is_not() {
    let m = market(true);
    let european = npv(&option(OptionKind::Put, 1.0), &m).unwrap();
    let american = option(OptionKind::Put, 1.0).american().expect("vanilla");
    let value = npv(&american, &m).unwrap();
    assert!(value > european, "{value} vs {european}");
    assert!(
        value - european < 0.05 * european,
        "a three-month premium is small"
    );
    let call = option(OptionKind::Call, 1.0);
    assert_eq!(
        npv(&call.clone().american().expect("vanilla"), &m).unwrap(),
        npv(&call, &m).unwrap(),
        "a share paying no dividend is never called early"
    );
    // A barrier option stays European.
    assert!(
        american
            .with_barrier(helixrs::BarrierKind::DownOut, 80.0, 0.0)
            .is_err()
    );
}

/// At a negative rate the strike costs more the later it is paid, so an
/// American call on a share paying no dividend is worth at least exercising
/// now, while its European twin is not. The put is then never exercised early.
/// The oracle is the exercise bound `max(S − K, 0)`.
#[test]
fn an_american_call_at_a_negative_rate_is_worth_at_least_exercising_now() {
    let pillar = d(2030, 1, 1);
    let days = f64::from((pillar - today()).get_days());
    for (rate, spot) in [(-0.03, 110.0), (-0.03, 160.0), (-0.001, 160.0)] {
        let curve = Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                today(),
                &[(pillar, (-rate * days / 360.0_f64).exp())],
            )
            .expect("flat"),
        );
        let m = MarketContext::new(today())
            .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve))
            .with_equity_spot(NAME, spot)
            .expect("a spot")
            .with_equity_vols(
                NAME,
                FutureOptionVolSurface::flat(today(), 0.05, VolConvention::Lognormal)
                    .expect("flat"),
            );
        let long_dated = |kind| {
            EquityOption::new(NAME, usd(), kind, 100.0, d(2019, 10, 8), 1.0).expect("well formed")
        };
        let european = npv(&long_dated(OptionKind::Call), &m).unwrap();
        let american = npv(
            &long_dated(OptionKind::Call).american().expect("vanilla"),
            &m,
        )
        .unwrap();
        assert!(
            european < spot - 100.0,
            "rate {rate} spot {spot}: {european}"
        );
        assert!(
            american >= spot - 100.0 && american >= european,
            "rate {rate} spot {spot}: {american} vs {european}"
        );
        assert_eq!(
            npv(
                &long_dated(OptionKind::Put).american().expect("vanilla"),
                &m
            )
            .unwrap(),
            npv(&long_dated(OptionKind::Put), &m).unwrap(),
        );
    }
}
