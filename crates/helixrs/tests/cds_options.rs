//! Single-name CDS options, verified.
//!
//! Black's model on the forward CDS spread over the forward
//! risky annuity: the underlying is the CDS the option exercises into,
//! valued today, so its survival-weighted annuity knocks the option out on a
//! default before expiry. The model's own identities hold exactly: parity,
//! the zero-vol limit, monotonicity in vol, and the forward being the
//! underlying's par spread.

use crate::common::credit::cid;
use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::statics::conventions::Side;
use helixrs::statics::templates::credit::cds_standard;
use jiff::civil::Date;

use helixrs::{
    CollateralSpec, CreditDefaultSwap, Curve, DayCountFraction, FlatHazard, MarketContext,
    PiecewiseDiscount, Priceable, PricingRiskFactors, Survival, cds_option_value,
};

const ENTITY: &str = "ACME";

fn valuation() -> Date {
    d(2026, 5, 21)
}
fn expiry() -> Date {
    d(2026, 11, 20)
}

fn market(hazard: f64) -> MarketContext {
    let pillars: Vec<(Date, f64)> = [d(2032, 6, 20), d(2037, 6, 20)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-0.03 * t).exp())
        })
        .collect();
    let discount = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
    );
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount))
        .with_credit_curve(
            cid(ENTITY),
            Arc::new(Survival::FlatHazard(
                FlatHazard::new(valuation(), hazard, DayCountFraction::Act365Fixed).expect("curve"),
            )),
            Some(0.40),
        )
}

/// The 5Y CDS the option exercises into: a standard contract traded at expiry.
fn underlying() -> CreditDefaultSwap {
    CreditDefaultSwap::standard(&cds_standard(), expiry(), ENTITY, usd(), 5, 10_000_000.0)
        .with_coupon(0.01)
        .build()
        .expect("a standard contract")
}

#[test]
fn payer_less_receiver_is_the_forward_less_the_strike_on_the_annuity() {
    let m = market(0.02);
    let strike = 0.011;
    let payer = cds_option_value(
        &underlying(),
        expiry(),
        strike,
        0.45,
        Side::Payer,
        false,
        &m,
    )
    .expect("values");
    let receiver = cds_option_value(
        &underlying(),
        expiry(),
        strike,
        0.45,
        Side::Receiver,
        false,
        &m,
    )
    .expect("values");
    let parity = payer.annuity * (payer.forward - strike);
    assert!(
        ((payer.value - receiver.value) - parity).abs() < 1e-9 * parity.abs().max(1.0),
        "{} - {} vs {parity}",
        payer.value,
        receiver.value
    );
    assert_eq!(payer.forward, receiver.forward);
    assert!(payer.value > 0.0 && receiver.value > 0.0);
}

#[test]
fn no_vol_is_intrinsic_and_more_vol_is_worth_more() {
    let m = market(0.02);
    let tiny = 1e-9;
    for (strike, kind) in [(0.005, Side::Payer), (0.05, Side::Receiver)] {
        let v = cds_option_value(&underlying(), expiry(), strike, tiny, kind, false, &m)
            .expect("values");
        let intrinsic = match kind {
            Side::Payer => v.annuity * (v.forward - strike).max(0.0),
            Side::Receiver => v.annuity * (strike - v.forward).max(0.0),
        };
        assert!(
            (v.value - intrinsic).abs() < 1e-6 * intrinsic.max(1.0),
            "{} vs {intrinsic}",
            v.value
        );
    }
    for kind in [Side::Payer, Side::Receiver] {
        let low = cds_option_value(&underlying(), expiry(), 0.012, 0.30, kind, false, &m)
            .expect("values");
        let high = cds_option_value(&underlying(), expiry(), 0.012, 0.60, kind, false, &m)
            .expect("values");
        assert!(high.value > low.value, "{kind:?}");
    }
}

#[test]
fn the_forward_is_the_underlyings_par_spread() {
    let m = market(0.02);
    let v = cds_option_value(&underlying(), expiry(), 0.012, 0.4, Side::Payer, false, &m)
        .expect("values");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let cds = underlying();
    let resolved = view
        .resolve(&cds.risk_factors().expect("declares"))
        .expect("resolves");
    let par: f64 = cds.par_rate(&resolved).expect("par");
    assert_eq!(v.forward, par);
    // A riskier name has a wider forward and a smaller surviving annuity.
    let risky = cds_option_value(
        &underlying(),
        expiry(),
        0.012,
        0.4,
        Side::Payer,
        false,
        &market(0.05),
    )
    .expect("values");
    assert!(risky.forward > v.forward && risky.annuity < v.annuity);
}

#[test]
fn an_ill_posed_option_is_refused() {
    let m = market(0.02);
    assert!(
        cds_option_value(
            &underlying(),
            valuation(),
            0.01,
            0.4,
            Side::Payer,
            false,
            &m
        )
        .is_err()
    );
    let early = d(2027, 6, 1);
    let err = cds_option_value(&underlying(), early, 0.01, 0.4, Side::Payer, false, &m)
        .expect_err("starts before expiry");
    assert!(err.to_string().contains("after the expiry"), "{err}");
    assert!(cds_option_value(&underlying(), expiry(), 0.0, 0.4, Side::Payer, false, &m).is_err());
    assert!(cds_option_value(&underlying(), expiry(), 0.01, -0.1, Side::Payer, false, &m).is_err());
}

/// The seller of an option holds its negation: a short payer is worth minus
/// a long payer, on the same forward and annuity.
#[test]
fn a_short_option_is_the_long_one_negated() {
    let m = market(0.02);
    let long = cds_option_value(&underlying(), expiry(), 0.012, 0.4, Side::Payer, false, &m)
        .expect("values");
    let short = cds_option_value(&underlying(), expiry(), 0.012, 0.4, Side::Payer, true, &m)
        .expect("values");
    assert_eq!(short.value, -long.value);
    assert_eq!((short.forward, short.annuity), (long.forward, long.annuity));
}

// --- the bookable option, off the name's credit vol surface --------------------

use helixrs::{
    AnyInstrument, Book, CdsOptionStyle, CreditDefaultSwapOption, CreditDefaultSwapOptionError,
    CreditVolSurface, MarketInputId, RiskAxis, Trade,
};

/// `market(hazard)` with `surface` as the name's credit vols.
fn with_vols(hazard: f64, surface: CreditVolSurface) -> MarketContext {
    market(hazard).with_credit_vols(cid(ENTITY), surface)
}

fn option(kind: Side, knocks_out: bool) -> CreditDefaultSwapOption {
    let style = if knocks_out {
        CdsOptionStyle::SingleName
    } else {
        CdsOptionStyle::FrontEndProtection
    };
    CreditDefaultSwapOption::new(underlying(), expiry(), 0.011, kind, false, style)
        .expect("an option")
}

fn value(option: &CreditDefaultSwapOption, m: &MarketContext) -> f64 {
    let book = Book::new().with(Trade::new(
        "O",
        AnyInstrument::CdsOption(Box::new(option.clone())),
        1.0,
    ));
    book.risk_on(m).expect("a value").0
}

#[test]
fn the_booked_option_is_the_kernel_at_the_surfaces_vol() {
    let m = with_vols(0.02, CreditVolSurface::flat(0.45).expect("a surface"));
    for kind in [Side::Payer, Side::Receiver] {
        let kernel = cds_option_value(&underlying(), expiry(), 0.011, 0.45, kind, false, &m)
            .expect("values")
            .value;
        let booked = value(&option(kind, true), &m);
        assert!(
            (booked - kernel).abs() < 1e-9 * kernel.abs(),
            "{kind:?}: {booked} vs {kernel}"
        );
    }
}

#[test]
fn without_knockout_a_payer_carries_its_front_end_protection() {
    let m = with_vols(0.02, CreditVolSurface::flat(0.45).expect("a surface"));
    let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), expiry());
    let df = (-0.03_f64 * t).exp();
    let fep = 10_000_000.0 * (1.0 - 0.40) * (1.0 - (-0.02 * t).exp()) * df;
    let knocked = value(&option(Side::Payer, true), &m);
    let index_style = value(&option(Side::Payer, false), &m);
    assert!(
        (index_style - knocked - fep).abs() < 1e-6,
        "{index_style} - {knocked} vs {fep}"
    );
    // A receiver sells protection and carries none: the same put.
    assert_eq!(
        value(&option(Side::Receiver, false), &m),
        value(&option(Side::Receiver, true), &m)
    );
    // Short is the long negated.
    let mut short = option(Side::Payer, false);
    short.short = true;
    assert_eq!(value(&short, &m), -index_style);
}

#[test]
fn vega_lands_on_the_expiry_nodes_it_read() {
    let surface =
        |bump: f64| CreditVolSurface::new(&[(0.25, 0.40), (1.0, 0.50 + bump)]).expect("a surface");
    let book = Book::new().with(Trade::new(
        "O",
        AnyInstrument::CdsOption(Box::new(option(Side::Payer, false))),
        1.0,
    ));
    let (_, risk) = book.risk_on(&with_vols(0.02, surface(0.0))).expect("risks");
    let nodes = risk.on_axis(RiskAxis::CreditVol);
    assert_eq!(nodes.len(), 2, "one per quoted expiry");
    let node = MarketInputId::CreditVolNode {
        credit: cid(ENTITY),
        expiry_bp: 10_000,
    };
    let adjoint = nodes
        .iter()
        .find(|e| e.id == node)
        .map(|e| e.value)
        .expect("the 1y node");
    let h = 1e-6;
    let at = |bump: f64| {
        book.risk_on(&with_vols(0.02, surface(bump)))
            .expect("a value")
            .0
    };
    let central = (at(h) - at(-h)) / (2.0 * h);
    assert!(adjoint > 0.0, "a long option gains with vol: {adjoint}");
    assert!(
        (adjoint - central).abs() < 1e-6 * adjoint.abs(),
        "{adjoint} vs {central}"
    );
    assert_eq!(node.to_string(), "credit vol ACME/SeniorUnSec/XR14/USD 1y");
}

#[test]
fn a_missing_surface_or_an_ill_posed_option_is_refused() {
    let book = Book::new().with(Trade::new(
        "O",
        AnyInstrument::CdsOption(Box::new(option(Side::Payer, true))),
        1.0,
    ));
    let err = book.risk_on(&market(0.02)).unwrap_err();
    assert!(
        err.to_string()
            .contains("no credit vol surface carried for ACME"),
        "{err}"
    );
    assert_eq!(
        CreditDefaultSwapOption::new(
            underlying(),
            d(2027, 1, 1),
            0.011,
            Side::Payer,
            false,
            CdsOptionStyle::SingleName
        )
        .unwrap_err(),
        CreditDefaultSwapOptionError::UnderlyingNotForward
    );
    assert_eq!(
        CreditDefaultSwapOption::new(
            underlying(),
            expiry(),
            0.0,
            Side::Payer,
            false,
            CdsOptionStyle::SingleName
        )
        .unwrap_err(),
        CreditDefaultSwapOptionError::Strike
    );
}

// --- the index option ------------------------------------------------------------

/// An index-style option at `strike` on the underlying, whose coupon is 1%.
fn index_option(kind: Side, strike: f64) -> CreditDefaultSwapOption {
    CreditDefaultSwapOption::new(
        underlying(),
        expiry(),
        strike,
        kind,
        false,
        CdsOptionStyle::Index,
    )
    .expect("an option")
}

/// The forward index value to the protection buyer and the front-end
/// protection, from the underlying valued today.
fn forward_and_losses(m: &MarketContext) -> (f64, f64) {
    let u = underlying();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&u.risk_factors().expect("declares"))
        .expect("resolves");
    let forward: f64 = u.npv(&resolved).expect("a value");
    let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), expiry());
    let losses = 10_000_000.0 * 0.6 * (1.0 - (-0.02_f64 * t).exp()) * (-0.03 * t).exp();
    (forward, losses)
}

#[test]
fn an_index_option_at_the_coupon_keeps_parity_with_the_forward_and_the_losses() {
    let m = with_vols(0.02, CreditVolSurface::flat(0.45).expect("a surface"));
    let (forward, losses) = forward_and_losses(&m);
    // Struck at the coupon the exercise price is nothing, so payer less
    // receiver is the forward index value plus the losses to expiry.
    let payer = value(&index_option(Side::Payer, 0.01), &m);
    let receiver = value(&index_option(Side::Receiver, 0.01), &m);
    let parity = forward + losses;
    assert!(
        ((payer - receiver) - parity).abs() < 1e-6 * parity.abs().max(1.0),
        "{payer} - {receiver} vs {parity}"
    );
    assert!(payer > 0.0 && receiver > 0.0);
    // With next to no vol the payer is its intrinsic value.
    let still = with_vols(0.02, CreditVolSurface::flat(1e-6).expect("a surface"));
    let intrinsic = value(&index_option(Side::Payer, 0.01), &still);
    let (forward, losses) = forward_and_losses(&still);
    assert!(
        (intrinsic - (forward + losses).max(0.0)).abs() < 1e-3,
        "{intrinsic} vs {}",
        forward + losses
    );
    // A higher strike is worth less to the payer, more to the receiver.
    assert!(value(&index_option(Side::Payer, 0.015), &m) < payer);
    assert!(value(&index_option(Side::Receiver, 0.015), &m) > receiver);
}

#[test]
fn a_price_strike_is_the_upfront_the_holder_pays() {
    let m = with_vols(0.02, CreditVolSurface::flat(0.45).expect("a surface"));
    // Struck at the coupon a spread strike's upfront is nothing: the price
    // strike at par is the same option.
    let at_coupon = value(&index_option(Side::Payer, 0.01), &m);
    let at_par = index_option(Side::Payer, 1.0)
        .with_price_strike()
        .expect("index style");
    let par = value(&at_par, &m);
    assert!(
        (par - at_coupon).abs() < 1e-9 * at_coupon.abs(),
        "{par} vs {at_coupon}"
    );
    // Entering at a lower price costs the payer less, so the right is worth more.
    let cheaper = index_option(Side::Payer, 0.98)
        .with_price_strike()
        .expect("index style");
    assert!(value(&cheaper, &m) < par);
    let dearer = index_option(Side::Payer, 1.02)
        .with_price_strike()
        .expect("index style");
    assert!(value(&dearer, &m) > par);
    // A single name has no price to strike on.
    let err = option(Side::Payer, true)
        .with_price_strike()
        .expect_err("refused");
    assert_eq!(
        err.to_string(),
        "a CDS option's price strike needs the index style"
    );
}

#[test]
fn a_forward_start_keeps_the_coupon_its_protection_starts_in() {
    // Traded today, protecting from the day after the expiry: the coupons
    // ending before that go, the one spanning it stays, and the option takes
    // the contract where it refused the same one protecting from trade.
    let spot =
        CreditDefaultSwap::standard(&cds_standard(), valuation(), ENTITY, usd(), 5, 10_000_000.0)
            .with_coupon(0.01)
            .build()
            .expect("a standard contract");
    let forward = spot
        .clone()
        .with_protection_start(expiry() + jiff::Span::new().days(1))
        .expect("before maturity");
    assert_eq!(forward.effective, expiry() + jiff::Span::new().days(1));
    let first = forward.premium.coupons()[0].clone();
    assert!(first.accrual_start().expect("accrues") <= expiry());
    assert!(first.accrual_end().expect("accrues") > expiry());
    assert_eq!(
        forward.protection_grid[0],
        first.accrual_start().expect("accrues")
    );
    assert!(forward.premium.coupons().len() < spot.premium.coupons().len());
    assert_eq!(forward.cash_settlement, spot.cash_settlement);
    let maturity = spot
        .premium
        .coupons()
        .last()
        .expect("coupons")
        .accrual_end()
        .expect("accrues");
    assert!(spot.clone().with_protection_start(maturity).is_err());
    assert!(
        CreditDefaultSwapOption::new(
            spot,
            expiry(),
            0.01,
            Side::Payer,
            false,
            CdsOptionStyle::Index
        )
        .is_err()
    );
    CreditDefaultSwapOption::new(
        forward,
        expiry(),
        0.01,
        Side::Payer,
        false,
        CdsOptionStyle::Index,
    )
    .expect("starts after expiry");
}

#[test]
fn knockout_iv_round_trips_both_sides_and_checks_price_bounds() {
    use helixrs::cds_option_implied_vol;
    let market = market(0.02);
    let swap = underlying();
    for side in [Side::Payer, Side::Receiver] {
        for strike in [0.008, 0.012, 0.016] {
            let price =
                cds_option_value(&swap, expiry(), strike, 0.45, side, false, &market).unwrap();
            let invert =
                |premium| cds_option_implied_vol(&swap, expiry(), strike, premium, side, &market);
            assert!((invert(price.value).unwrap() - 0.45).abs() < 1e-8);
            let intrinsic = match side {
                Side::Payer => price.forward - strike,
                Side::Receiver => strike - price.forward,
            }
            .max(0.)
                * price.annuity;
            assert_eq!(invert(intrinsic).unwrap(), 0.);
            for bad in [-1., f64::NAN, f64::INFINITY, price.annuity] {
                assert!(invert(bad).is_err());
            }
        }
    }
    assert!(cds_option_implied_vol(&swap, valuation(), 0.01, 100., Side::Payer, &market).is_err());
}

#[test]
fn immediate_default_respects_side_fixed_recovery_and_coverage() {
    use helixrs::{AnyInstrument, cds_jump_to_default};
    let m = market(0.02);
    let jump = |swap: &CreditDefaultSwap| cds_jump_to_default(swap, &m);
    assert!(jump(&underlying()).is_err());
    for buy in [true, false] {
        let trade =
            CreditDefaultSwap::standard(&cds_standard(), valuation(), ENTITY, usd(), 5, 1_000_000.)
                .with_coupon(0.01)
                .with_side(if buy {
                    helixrs::ProtectionSide::Buyer
                } else {
                    helixrs::ProtectionSide::Seller
                })
                .build()
                .unwrap();
        let side = if buy { 1. } else { -1. };
        for (cds, lgd) in [
            (trade.clone(), 0.6),
            (trade.with_fixed_recovery(0.25), 0.75),
        ] {
            let pv = AnyInstrument::Cds(cds.clone()).npv(&m).unwrap();
            assert!((jump(&cds).unwrap() + pv - side * lgd * 1_000_000.).abs() < 1e-8);
        }
    }
}
