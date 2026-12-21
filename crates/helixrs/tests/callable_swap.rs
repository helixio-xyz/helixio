//! A swap cancellable on Bermudan dates — a `CallableSwap`: the swap plus
//! its cancellation right, bought by the holder or sold to the counterparty.

use crate::common::{d, valuation};
use std::sync::Arc;

use helixrs::instruments::swaptions::{
    BermudanSwaption, CallableBy, CallableSwap, SwaptionUnderlying,
};
use helixrs::statics::conventions::Side;
use helixrs::{
    AnyInstrument, CollateralSpec, Curve, Direction, MarketContext, PiecewiseDiscount,
    swap_builder_on_index,
};
use jiff::civil::Date;

fn market() -> MarketContext {
    market_at(0.035)
}

fn market_at(long_rate: f64) -> MarketContext {
    let pillars: Vec<(Date, f64)> = [(d(2027, 1, 4), 0.03), (d(2036, 1, 4), long_rate)]
        .into_iter()
        .map(|(date, z): (Date, f64)| {
            (
                date,
                (-z * helixrs::DayCountFraction::Act365Fixed.year_fraction(valuation(), date))
                    .exp(),
            )
        })
        .collect();
    let curve = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("well formed"),
    ));
    MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency("USD".parse().expect("a currency")),
            curve.clone(),
        )
        .with_projection("USD-SOFR", curve)
        .with_hull_white("USD".parse().expect("a currency"), 0.03, 0.009)
}

fn payer(rate: f64) -> SwaptionUnderlying {
    underlying(rate, helixrs::Side::Payer)
}

fn underlying(rate: f64, side: helixrs::Side) -> SwaptionUnderlying {
    let AnyInstrument::Ois(swap) = swap_builder_on_index(d(2027, 1, 4), d(2032, 1, 4), "USD-SOFR")
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()
        .expect("well specified")
    else {
        panic!("an OIS")
    };

    SwaptionUnderlying::Ois(swap)
}

fn exercises() -> Vec<Date> {
    vec![d(2028, 1, 4), d(2029, 1, 4), d(2030, 1, 4)]
}

fn npv(instrument: &AnyInstrument) -> f64 {
    instrument.npv(&market()).expect("prices")
}

#[test]
fn the_value_is_the_swap_and_its_cancellation_right() {
    let swap = payer(0.031);
    let bare = npv(&swap.as_instrument());
    let bermudan = |kind| {
        npv(&AnyInstrument::BermudanSwaption(Box::new(
            BermudanSwaption::new(swap.clone(), exercises(), 0.031, kind).expect("well formed"),
        )))
    };
    let held = npv(&AnyInstrument::CallableSwap(Box::new(
        CallableSwap::new(swap.clone(), exercises(), CallableBy::Holder).expect("well formed"),
    )));
    let sold = npv(&AnyInstrument::CallableSwap(Box::new(
        CallableSwap::new(swap.clone(), exercises(), CallableBy::Counterparty)
            .expect("well formed"),
    )));
    assert!((held - (bare + bermudan(Side::Receiver))).abs() < 1e-9);
    assert!((sold - (bare - bermudan(Side::Payer))).abs() < 1e-9);
    // A right is worth having and costs to grant.
    assert!(held > bare && bare > sold, "{held} {bare} {sold}");
}

#[test]
fn mixed_fixed_rates_are_refused() {
    let SwaptionUnderlying::Ois(mut swap) = payer(0.031) else {
        unreachable!()
    };
    let mut coupons = swap.fixed.coupons().to_vec();
    if let helixrs::AnyCoupon::Fixed(c) = &mut coupons[0] {
        c.fixed_rate = 0.02;
    }
    swap.fixed = helixrs::Leg::new(coupons, Direction::Pay);
    let refused = CallableSwap::new(
        SwaptionUnderlying::Ois(swap),
        exercises(),
        CallableBy::Holder,
    );
    assert_eq!(
        refused.err(),
        Some(helixrs::instruments::swaptions::SwaptionError::MixedFixedRates)
    );
}

fn cancellable(rate: f64, side: helixrs::Side, by: CallableBy) -> AnyInstrument {
    AnyInstrument::CallableSwap(Box::new(
        CallableSwap::new(underlying(rate, side), exercises(), by).unwrap(),
    ))
}

#[test]
fn repricing_moves_the_entire_contract_on_both_sides() {
    use helixrs::Side::{Payer, Receiver};
    let m = market();
    for side in [Payer, Receiver] {
        for by in [CallableBy::Holder, CallableBy::Counterparty] {
            let booked = cancellable(0.08, side, by);
            let rate = booked.par_rate(&m).unwrap();
            assert!(cancellable(rate, side, by).npv(&m).unwrap().abs() < 1e-4);
            assert!((rate - cancellable(0.01, side, by).par_rate(&m).unwrap()).abs() < 1e-11);
            let rows = booked.callable_fair_rate(&m).unwrap();
            assert!((rows["rate"].numbers().unwrap()[0] - rate).abs() < 1e-12);
            assert!(rows["residual"].numbers().unwrap()[0].abs() < 1e-4);
            assert!(matches!(
                booked.par_spread(&m),
                Err(helixrs::PricingError::UnsupportedForProduct { .. })
            ));
        }
    }
}

#[test]
fn expired_right_recovers_par_and_maturity_has_no_annuity() {
    let plain = payer(0.04);
    let book = AnyInstrument::CallableSwap(Box::new(
        CallableSwap::new(plain.clone(), vec![valuation()], CallableBy::Holder).unwrap(),
    ));
    assert!(
        (book.par_rate(&market()).unwrap() - plain.as_instrument().par_rate(&market()).unwrap())
            .abs()
            < 1e-12
    );
    let end = d(2034, 1, 2);
    let curve = Arc::new(Curve::flat(end, 0.03, helixrs::DayCountFraction::Act365Fixed).unwrap());
    let expired = MarketContext::new(end)
        .with_discount(
            CollateralSpec::Currency("USD".parse().unwrap()),
            curve.clone(),
        )
        .with_projection("USD-SOFR", curve)
        .with_hull_white("USD".parse().unwrap(), 0.03, 0.009);
    assert!(matches!(
        book.par_rate(&expired),
        Err(helixrs::PricingError::DegenerateAnnuity { .. })
    ));
}

#[test]
fn callable_implicit_delta_matches_rebooking_both_curve_roles() {
    use helixrs::{Priceable, PricingRiskFactors, qad::FirstOrderForward};
    let m = market();
    let instrument = cancellable(0.04, helixrs::Side::Payer, CallableBy::Holder);
    let params = m.lift::<f64>();
    let t = helixrs::DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2036, 1, 4));
    let direction: Vec<_> = params
        .parameters()
        .iter()
        .map(|&v| {
            if (v + 0.035 * t).abs() < 1e-10 {
                -t
            } else {
                0.0
            }
        })
        .collect();
    let active = m
        .lift_directional::<FirstOrderForward<f64>>(&direction)
        .unwrap();
    let view = m.view(&active).unwrap();
    let factors = instrument.risk_factors().unwrap();
    let pv = view.resolve(&factors).unwrap();
    let rate = Priceable::par_rate(&instrument, &pv).unwrap();
    let f = |z| instrument.par_rate(&market_at(z)).unwrap();
    let delta = (f(0.035001) - f(0.034999)) / 2e-6;
    assert!(delta.abs() > 0.1);
    assert!(
        (rate.first_derivative() - delta).abs() < 1e-5,
        "{rate:?} vs {delta}"
    );
}

#[test]
fn single_exercise_matches_independent_rebooking_sweep() {
    let m = market();
    let book = |rate| {
        AnyInstrument::CallableSwap(Box::new(
            CallableSwap::new(payer(rate), vec![d(2028, 1, 4)], CallableBy::Holder).unwrap(),
        ))
    };
    let mut lo = 0.0;
    let mut hi = 0.1;
    assert!(book(lo).npv(&m).unwrap() > 0.0 && book(hi).npv(&m).unwrap() < 0.0);
    for _ in 0..30 {
        let mid = f64::midpoint(lo, hi);
        if book(mid).npv(&m).unwrap() > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    assert!((book(0.09).par_rate(&m).unwrap() - f64::midpoint(lo, hi)).abs() < 1e-9);
}

#[test]
fn directional_curve_greeks_and_tiled_rollback() {
    use helixrs::{BermudanPortfolio, Priceable, PricingRiskFactors};
    let m = market();
    let mut trades = Vec::new();
    for i in 0..13 {
        let dates = if i % 3 == 0 {
            vec![d(2027, 1, 4)]
        } else {
            vec![d(2027, 1, 4), d(2028, 1, 4)]
        };
        let strike = 0.030 + f64::from(i) * 0.0005;
        let kind = if i % 2 == 0 {
            Side::Payer
        } else {
            Side::Receiver
        };
        trades.push(BermudanSwaption::new(payer(strike), dates, strike, kind).expect("trade"));
    }
    let refs: Vec<_> = trades.iter().collect();
    let tree = BermudanPortfolio::new(&m, &refs, None).expect("tree");
    for (i, pv) in tree.prices().iter().enumerate() {
        assert!((pv - tree.npv(i).expect("position")).abs() < 1e-8);
    }
    let trade = &trades[1];
    let lift = m.lift::<f64>();
    let ids = m.view(&lift).expect("view").input_ids();
    let direction = |prefix: &str| {
        ids.iter()
            .map(|id| f64::from(u8::from(id.to_string().starts_with(prefix))))
            .collect::<Vec<_>>()
    };
    let x = direction("discount(USD) pillar 2036");
    let y = direction("projection(USD-SOFR) pillar 2036");
    assert!(x.contains(&1.) && y.contains(&1.), "{ids:?}");
    let [pv, dx, dy, xx, yy, xy] = trade.cross_risk(&m, &x, &y).expect("greeks");
    assert!(xy.abs() > 1.);
    let value = |a: f64, b: f64| {
        let mut lifted = m.lift::<f64>();
        for ((v, x), y) in lifted.parameters_mut().iter_mut().zip(&x).zip(&y) {
            *v += a * x + b * y;
        }
        let view = m.view(&lifted).expect("view");
        trade
            .npv(
                &view
                    .resolve(&trade.risk_factors().expect("keys"))
                    .expect("resolve"),
            )
            .expect("npv")
    };
    assert!((pv - value(0., 0.)).abs() < 1e-7);
    for h in [1e-5, 5e-6] {
        let first = |up, dn| (up - dn) / (2. * h);
        let second = |up, dn| (up + dn - 2. * pv) / (h * h);
        let cross = (value(h, h) - value(-h, h) - value(h, -h) + value(-h, -h)) / (4. * h * h);
        for (ad, fd) in [
            (dx, first(value(h, 0.), value(-h, 0.))),
            (dy, first(value(0., h), value(0., -h))),
            (xx, second(value(h, 0.), value(-h, 0.))),
            (yy, second(value(0., h), value(0., -h))),
            (xy, cross),
        ] {
            assert!((ad - fd).abs() < 20. + ad.abs() * 1e-5, "{ad} vs {fd}");
        }
    }
    assert!(trade.cross_risk(&m, &[], &y).is_err());
}
