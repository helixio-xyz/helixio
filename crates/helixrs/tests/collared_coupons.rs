//! Capped and floored IBOR coupons as coupons: a collar on a leg's rate,
//! valued off the cap vol surface through the leg's own curve source.
//!
//! These hold what needs no reference: a collar pinned at one strike pays that strike whatever the
//! vol, a collar out of reach is the plain leg, a printed reset pays its rate
//! clamped, and a valuation without cap vols is refused by name.

use crate::common::{d, eur, valuation};
use std::sync::Arc;

use helixrs::market::store::MarketContext;
use helixrs::{
    AnyCoupon, AnyInstrument, Book, Collar, CollateralSpec, Curve, DayCountFraction, FixingStore,
    IborCoupon, MarketInputId, PiecewiseDiscount, PricingError, RateVolSurface, RiskAxis, Trade,
    VolConvention, YieldCurve, swap_builder_on_index,
};
use jiff::civil::Date;

const IDX: &str = "EUR-EURIBOR-6M";

fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2031, 1, 6)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    ))
}
fn market(with_vols: bool) -> MarketContext {
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection(IDX, curve(0.027));
    if with_vols {
        m.with_cap_vols(
            eur(),
            RateVolSurface::new(
                vec![0.25, 5.0],
                vec![0.25, 1.0],
                &[vec![0.0080; 2], vec![0.0080; 2]],
                VolConvention::Normal,
            )
            .expect("a flat surface"),
        )
    } else {
        m
    }
}

/// A 3Y EURIBOR-6M swap from spot at 3%, its floating leg under `collar`.
fn swap(collar: Option<Collar>) -> AnyInstrument {
    let built = swap_builder_on_index(d(2026, 1, 6), d(2029, 1, 8), IDX)
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(0.03)
        .build()
        .expect("a swap");
    let AnyInstrument::Vanilla(mut swap) = built else {
        panic!("a vanilla swap");
    };
    if let Some(collar) = collar {
        swap.floating = swap.floating.clone().with_collar(collar);
    }
    AnyInstrument::Vanilla(swap)
}

fn npv(product: AnyInstrument, m: &MarketContext) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted)?;
    // The product's own refusal, not the book's report of which trade raised it.
    Book::new()
        .with(Trade::new("S", product, 1.0))
        .npv_with(&view)
        .map_err(|e| e.root().clone())
}

#[test]
fn a_collar_at_one_strike_pays_that_strike() {
    // cap = floor = K: forward − call(K) + put(K) = K, whatever the vol.
    let k = 0.031;
    let m = market(true);
    let collared = swap(Some(Collar {
        cap: Some(k),
        floor: Some(k),
    }));
    let AnyInstrument::Vanilla(s) = &collared else {
        unreachable!()
    };
    let disc = curve(0.024);
    let expected: f64 = s
        .floating
        .coupons()
        .iter()
        .filter(|c| c.payment_date() > valuation())
        .map(|c| {
            let df: f64 = YieldCurve::discount(&disc.view::<f64>(), c.payment_date()).expect("df");
            c.notional() * c.year_fraction() * k * df
        })
        .sum::<f64>()
        * s.floating.direction().sign();
    // The fixed leg alone: the swap with an empty floating leg.
    let fixed_only = npv(AnyInstrument::Vanilla(fixed_only(s)), &m).expect("a value");
    let got = npv(collared, &m).expect("a value") - fixed_only;
    assert!((got - expected).abs() < 1e-7, "{got} against {expected}");
}

#[test]
fn a_collar_out_of_reach_is_the_plain_leg() {
    let m = market(true);
    let wide = npv(
        swap(Some(Collar {
            cap: Some(0.50),
            floor: Some(-0.50),
        })),
        &m,
    )
    .expect("a value");
    let plain = npv(swap(None), &m).expect("a value");
    assert!((wide - plain).abs() < 1e-9, "{wide} against {plain}");
}

#[test]
fn a_collared_swap_carries_cap_vega_and_is_refused_without_the_surface() {
    let collar = Collar {
        cap: Some(0.03),
        floor: Some(0.02),
    };
    let book = Book::new().with(Trade::new("S", swap(Some(collar)), 1.0));
    let (_, risk) = book.risk_on(&market(true)).expect("values and risks");
    let vega = risk.on_axis(RiskAxis::RateVol);
    assert!(!vega.is_empty());
    assert!(
        vega.iter()
            .all(|e| matches!(e.id, MarketInputId::CapVolNode { .. })),
        "{vega:?}"
    );
    let err = npv(swap(Some(collar)), &market(false)).expect_err("no cap vols");
    assert!(
        matches!(err, PricingError::MissingCapVols { currency } if currency == eur()),
        "{err}"
    );
}

#[test]
fn a_printed_reset_pays_its_rate_clamped() {
    // No curve and no vols: a reset already published needs neither.
    let reset = d(2025, 12, 30);
    let coupon = |collar| {
        AnyCoupon::Ibor(IborCoupon {
            accrual_start: d(2026, 1, 2),
            accrual_end: d(2026, 7, 2),
            payment_date: d(2026, 7, 2),
            notional: 1.0,
            gearing: 1.0,
            spread: 0.001,
            index: IDX.into(),
            fixing_date: Some(reset),
            day_count: DayCountFraction::Act360,
            accrual: 0.5,
            accrual_start_ordinal: helixrs::dates::ordinal(d(2026, 1, 2)),
            accrual_end_ordinal: helixrs::dates::ordinal(d(2026, 7, 2)),
            payment_ordinal: helixrs::dates::ordinal(d(2026, 7, 2)),
            currency: eur(),
            fixing_window: None,
            interpolation: None,
            payoff: Some(helixrs::RatePayoff::Collar(collar)),
        })
    };
    let store = FixingStore::from_observations(&[(IDX, reset, 0.035)]).expect("a print");
    let fixings = store.view::<f64>();
    let rate = |collar| {
        coupon(collar)
            .rate::<f64>(None, &fixings, valuation())
            .expect("a printed rate")
    };
    let capped = Collar {
        cap: Some(0.03),
        floor: None,
    };
    let floored = Collar {
        cap: None,
        floor: Some(0.04),
    };
    let inside = Collar {
        cap: Some(0.05),
        floor: Some(0.01),
    };
    assert_eq!(rate(capped), 0.03);
    assert_eq!(rate(floored), 0.04);
    assert!((rate(inside) - 0.036).abs() < 1e-15);
}

// --- digitals -------------------------------------------------------------------

use helixrs::{Digital, DigitalStrike, RatePayoff};

fn cash(strike: f64, payoff: f64, long: bool) -> DigitalStrike {
    DigitalStrike {
        strike,
        payoff: Some(payoff),
        long,
    }
}

/// The swap's floating leg under `digital`, as the value of the swap less its
/// fixed leg.
fn floating_value(digital: Digital, m: &MarketContext) -> f64 {
    let AnyInstrument::Vanilla(mut s) = swap(None) else {
        unreachable!()
    };
    s.floating = s.floating.clone().with_digital(digital);
    let fixed_only = fixed_only(&s);
    npv(AnyInstrument::Vanilla(s), m).expect("a value")
        - npv(AnyInstrument::Vanilla(fixed_only), m).expect("a value")
}

/// `s` with an empty floating leg: the fixed leg alone.
fn fixed_only(s: &helixrs::VanillaSwap) -> helixrs::VanillaSwap {
    helixrs::VanillaSwap::new(
        s.fixed.clone(),
        helixrs::Leg::new(Vec::new(), s.floating.direction()),
        s.currency,
        s.index.clone(),
        s.collateral.clone(),
    )
}

#[test]
fn a_digital_call_and_put_at_one_strike_pay_the_cash_rate() {
    // The call spread and the put spread at one strike sum to one, by put-call
    // parity at each end: naked, a cash call and a cash put pay their rate.
    let m = market(true);
    let k = 0.029;
    let paid = floating_value(
        Digital {
            call: Some(cash(k, 0.01, true)),
            put: Some(cash(k, 0.01, true)),
            naked: true,
            gap: Digital::DEFAULT_GAP,
        },
        &m,
    );
    let pinned = floating_value(
        Digital {
            call: Some(cash(-1.0, 0.01, true)),
            put: None,
            naked: true,
            gap: Digital::DEFAULT_GAP,
        },
        &m,
    );
    // A call struck far below the forward pays its cash rate too.
    assert!((paid - pinned).abs() < 1e-6, "{paid} against {pinned}");
    // Three years of 1% on 1,000,000, paid or received by the leg's side.
    assert!(paid.abs() > 25_000.0, "{paid}");
}

#[test]
fn a_printed_digital_pays_what_it_triggered() {
    let rate = 0.036;
    let settle = |d: Digital| RatePayoff::Digital(d).settle(rate);
    let call = |long| Digital {
        call: Some(cash(0.03, 0.01, long)),
        put: None,
        naked: false,
        gap: Digital::DEFAULT_GAP,
    };
    // In the money: the rate plus (long) or less (short) the cash.
    assert!((settle(call(true)) - 0.046).abs() < 1e-15);
    assert!((settle(call(false)) - 0.026).abs() < 1e-15);
    // A put below the rate does not trigger; asset-or-nothing pays the rate.
    let put = Digital {
        call: None,
        put: Some(DigitalStrike {
            strike: 0.03,
            payoff: None,
            long: true,
        }),
        naked: true,
        gap: Digital::DEFAULT_GAP,
    };
    assert_eq!(settle(put), 0.0);
    let asset = Digital {
        call: Some(DigitalStrike {
            strike: 0.03,
            payoff: None,
            long: true,
        }),
        put: None,
        naked: true,
        gap: Digital::DEFAULT_GAP,
    };
    assert_eq!(settle(asset), rate);
}

// --- overnight coupons ----------------------------------------------------------

#[test]
fn an_overnight_swap_collared_at_one_strike_pays_it() {
    // An OIS declares the cap vols its collared overnight leg reads, and a
    // collar pinned at K pays K on every compounded coupon.
    let m = market(true).with_projection("EUR-ESTR", curve(0.025));
    let built = swap_builder_on_index(d(2026, 1, 6), d(2028, 1, 6), "EUR-ESTR")
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(0.03)
        .build()
        .expect("a swap");
    let AnyInstrument::Ois(mut s) = built else {
        panic!("an overnight swap");
    };
    let k = 0.0275;
    s.floating = s.floating.clone().with_collar(Collar {
        cap: Some(k),
        floor: Some(k),
    });
    let disc = curve(0.024);
    let expected: f64 = s
        .floating
        .coupons()
        .iter()
        .filter(|c| c.payment_date() > valuation())
        .map(|c| {
            let df: f64 = YieldCurve::discount(&disc.view::<f64>(), c.payment_date()).expect("df");
            c.notional() * c.year_fraction() * k * df
        })
        .sum::<f64>()
        * s.floating.direction().sign();
    let fixed_only = helixrs::OvernightIndexedSwap {
        floating: helixrs::Leg::new(Vec::new(), s.floating.direction()),
        ..s.clone()
    };
    let got = npv(AnyInstrument::Ois(s), &m).expect("a value")
        - npv(AnyInstrument::Ois(fixed_only), &m).expect("a value");
    assert!((got - expected).abs() < 1e-7, "{got} against {expected}");
    // Without the surface, refused by name.
    let AnyInstrument::Ois(mut again) =
        swap_builder_on_index(d(2026, 1, 6), d(2028, 1, 6), "EUR-ESTR")
            .expect("a registered index")
            .with_fixed_rate(0.0)
            .build()
            .expect("a swap")
    else {
        unreachable!()
    };
    again.floating = again.floating.clone().with_collar(Collar {
        cap: Some(k),
        floor: None,
    });
    let no_vols = market(false).with_projection("EUR-ESTR", curve(0.025));
    assert!(matches!(
        npv(AnyInstrument::Ois(again), &no_vols),
        Err(PricingError::MissingCapVols { .. })
    ));
}

// --- the payoff is checked -------------------------------------------------------

#[test]
fn a_payoff_that_is_no_payoff_is_refused() {
    use helixrs::PayoffError;
    assert_eq!(Collar::new(None, None), Err(PayoffError::EmptyCollar));
    assert_eq!(
        Collar::new(Some(0.02), Some(0.03)),
        Err(PayoffError::FloorAboveCap {
            floor: 0.03,
            cap: 0.02
        })
    );
    assert_eq!(
        Digital::new(None, None, false, Digital::DEFAULT_GAP),
        Err(PayoffError::EmptyDigital)
    );
    assert_eq!(
        Digital::new(Some(cash(0.03, 0.01, true)), None, false, 0.0),
        Err(PayoffError::NonPositiveGap(0.0))
    );
    assert!(Collar::new(Some(0.03), Some(f64::NAN)).is_err());
    // Built around the constructor, a floor above the cap is refused when
    // the swap is valued, not priced into a number.
    let inverted = swap(Some(Collar {
        cap: Some(0.02),
        floor: Some(0.03),
    }));
    let err = npv(inverted, &market(true)).expect_err("no rate lies in the collar");
    assert!(err.to_string().contains("above its cap"), "{err}");
}
