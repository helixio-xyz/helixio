//! The zero-coupon bond: three numbers all called "the rate", and the ladder they
//! calibrate.
//!
//! Valuing a zero is one discount factor; what a zero *is* is
//! a quote problem. The discount yield is taken on the **face** and the simple
//! rate on the **price**, so they are different quantities carrying the same
//! word — and the bond-equivalent yield is a third, the compounded yield that
//! puts a zero beside a coupon note rather than beside another discount quote.
//!
//! Registered zero-coupon conventions include French BTF (108), Japanese
//! JTDB (127) and Norwegian government zeros (273). A calibration ladder
//! can combine zeros, coupon bonds and rate helpers.

use crate::common::{d, usd, valuation};
use std::sync::Arc;

use jiff::civil::Date;
// The security-master types and the quote-method enum are declared internal, so
// they keep their module paths; everything in the flat block is written flat.
use helixrs::statics::calc_methods::YieldQuoteMethod;
use helixrs::statics::securities::{BondMeasure, BondQuote, BondStatic, CouponType, QuoteUnits};
use helixrs::{
    AnyInstrument, CalibrationInstrument, CollateralSpec, Curve, DayCountFraction, FixingStore,
    Frequency, MarketContext, PiecewiseDiscount, Priceable, PricingError, PricingRiskFactors,
    Tolerance, YieldCurve, ZeroCouponBond, bond_calibration_instrument, calibrate_on,
};

const FACE: f64 = 10_000_000.0;

/// A French BTF: method 108, quoting simple interest, ACT/360.
fn btf(maturity: Date, discount_yield: f64) -> ZeroCouponBond {
    ZeroCouponBond::new(
        usd(),
        108,
        valuation(),
        maturity,
        FACE,
        discount_yield,
        DayCountFraction::Act360,
    )
    .expect("a registered discount-quoted method")
}

fn flat(zero: f64, dates: &[Date]) -> Curve {
    let pillars: Vec<(Date, f64)> = dates
        .iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), *date);
            (*date, (-zero * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("well ordered"),
    )
}

fn market(curve: &Curve) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve.clone()))
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("prices")
}

fn par_rate<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.par_rate(&resolved).expect("inverts")
}

// --- the three quotes ----------------------------------------------------------

/// The discount yield is on the face and the money-market yield on the price, so at any
/// price below par the money-market yield is the larger. This is the whole reason both
/// exist.
#[test]
fn the_simple_rate_exceeds_the_discount_rate_at_the_same_price() {
    for rate in [0.0025, 0.0100, 0.0300, 0.0500] {
        let zero = btf(d(2026, 7, 2), rate);
        let price = zero.price();
        assert!(price < 1.0, "a zero-coupon bond trades below par");
        assert!(
            zero.money_market_yield() > zero.discount_yield,
            "at {price} the money-market yield {} did not exceed the discount yield {rate}",
            zero.money_market_yield()
        );
        // And the arithmetic each is stated as, checked against the formulas
        // rather than against the implementation.
        let tau = zero.year_fraction();
        assert!((zero.discount_yield - (1.0 - price) / tau).abs() < 1e-15);
        assert!((zero.money_market_yield() - (1.0 - price) / (price * tau)).abs() < 1e-15);
    }
}

/// Every conversion inverts: a price becomes a quote and comes back.
#[test]
fn each_conversion_round_trips_to_the_price() {
    for (maturity, rate) in [
        (d(2026, 4, 2), 0.0300),
        (d(2026, 7, 2), 0.0300),
        (d(2027, 1, 4), 0.0450),
    ] {
        let zero = btf(maturity, rate);
        let price = zero.price();

        assert!(
            (zero.discount_yield_from_price(price) - rate).abs() < 1e-14,
            "the discount yield does not invert at {maturity}"
        );
        assert!(
            (zero.price_from_money_market_yield(zero.money_market_yield()) - price).abs() < 1e-14,
            "the money-market yield does not invert at {maturity}"
        );
        assert!(
            (zero.price_from_bond_equivalent_yield(zero.bond_equivalent_yield()) - price).abs()
                < 1e-14,
            "the bond-equivalent yield does not invert at {maturity}"
        );
        assert!(
            (zero.price_from_quoted_yield(zero.quoted_yield()) - price).abs() < 1e-14,
            "the quoted yield does not invert at {maturity}"
        );
    }
}

/// The bond-equivalent yield is a *compounded* yield on ACT/365F, which is what
/// makes it comparable with a coupon note's — so it is not the discount quote
/// and not, on a zero of more than half a year, the money-market yield either.
#[test]
fn the_bond_equivalent_yield_is_a_compounded_yield() {
    let zero = btf(d(2027, 1, 4), 0.0450);
    let bey = zero.bond_equivalent_yield();
    assert!(
        bey > zero.discount_yield,
        "{bey} vs {}",
        zero.discount_yield
    );
    // Distinct from the money-market yield, though not by much on a zero of about a
    // year: compounding twice over one year at ~4.7% is worth about a basis
    // point. The size is not the point — that they answer different questions
    // is, and a zero quoted on one and compared on the other is off by this.
    let gap = (bey - zero.money_market_yield()).abs();
    assert!(
        gap > 1e-5,
        "the compounded yield {bey} and the money-market yield {} are the same number",
        zero.money_market_yield()
    );
    // It reprices the zero: a face discounted at the bond-equivalent yield on
    // its own semi-annual ACT/365F basis returns the price.
    let tau = DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2027, 1, 4));
    let repriced = (1.0 + bey / 2.0).powf(-2.0 * tau);
    assert!(
        (repriced - zero.price()).abs() < 1e-12,
        "{repriced} vs {}",
        zero.price()
    );
}

// --- the convention is the security master's -----------------------------------

/// Each registered discount row prices under the convention already written for it,
/// read from the registry rather than restated here.
#[test]
fn the_three_registered_discount_methods_each_carry_their_own_convention() {
    let maturity = d(2026, 7, 2);
    for (code, expected) in [
        (108u16, YieldQuoteMethod::SimpleInterest), // French BTF
        (127, YieldQuoteMethod::SimpleInterest),    // Japanese JTDB
        (273, YieldQuoteMethod::Compound),          // Norwegian government zeros
    ] {
        let zero = ZeroCouponBond::new(
            usd(),
            code,
            valuation(),
            maturity,
            FACE,
            0.0300,
            DayCountFraction::Act360,
        )
        .expect("a registered discount-quoted method");
        assert_eq!(zero.quote_method, expected, "method {code}");
        assert_eq!(zero.calc_method, code);
        // The quoted yield follows the convention: simple interest gives the
        // money-market yield exactly; a compounded row gives something else.
        if expected == YieldQuoteMethod::SimpleInterest {
            assert!((zero.quoted_yield() - zero.money_market_yield()).abs() < 1e-15);
        } else {
            assert!((zero.quoted_yield() - zero.money_market_yield()).abs() > 1e-9);
        }
        // All three price on the same curve, and the convention is a *quote*
        // convention: it does not move the value.
        let curve = flat(0.030, &[maturity]);
        assert_eq!(
            npv(&zero, &market(&curve)),
            npv(&btf(maturity, 0.0300), &market(&curve))
        );
    }
}

/// A method that books a coupon basis is not a zero's method, and the refusal
/// names it rather than pricing a note's convention onto a discount security.
#[test]
fn a_coupon_bonds_method_is_refused_for_a_zero() {
    // Code 1 is "Notes and Bonds, Street Convention": it imposes ACT/ACT.ICMA
    // coupons, which a zero does not have.
    let err = ZeroCouponBond::new(
        usd(),
        1,
        valuation(),
        d(2026, 7, 2),
        FACE,
        0.0300,
        DayCountFraction::Act360,
    )
    .expect_err("a coupon method must be refused");
    let message = format!("{err}");
    assert!(
        message.contains("coupon"),
        "the refusal does not say why: {message}"
    );
    // And an unregistered code is refused by the registry, not here.
    assert!(
        ZeroCouponBond::new(
            usd(),
            9999,
            valuation(),
            d(2026, 7, 2),
            FACE,
            0.0300,
            DayCountFraction::Act360,
        )
        .is_err()
    );
}

// --- valuation -----------------------------------------------------------------

/// The value is the net position — the face received against the price paid —
/// which is what makes a par discount yield exist at all.
#[test]
fn the_zero_coupon_bond_values_as_the_face_against_the_price() {
    let maturity = d(2026, 7, 2);
    let curve = flat(0.030, &[maturity]);
    let m = market(&curve);
    let zero = btf(maturity, 0.0300);

    let view = curve.view::<f64>();
    let df_maturity: f64 = view.discount(maturity).expect("a factor");
    let df_settle: f64 = view.discount(valuation()).expect("a factor");
    let expected = FACE * (df_maturity - zero.price() * df_settle);
    assert!(
        (npv(&zero, &m) - expected).abs() < 1e-9,
        "{} vs {expected}",
        npv(&zero, &m)
    );

    // At its own par rate it is worth nothing, and the short side is the
    // negation.
    let par = par_rate(&zero, &m);
    let at_par = btf(maturity, par);
    assert!(npv(&at_par, &m).abs() < 1e-6, "{}", npv(&at_par, &m));
    assert_eq!(
        npv(&at_par.clone().with_position(helixrs::Position::Short), &m),
        -npv(&at_par, &m)
    );
    // Cheaper than fair is worth having.
    assert!(npv(&btf(maturity, par + 0.005), &m) > 0.0);
    assert!(npv(&btf(maturity, par - 0.005), &m) < 0.0);
}

/// A zero names no index and reads no fixing, as the deposit does not — a
/// published rate on its own dates belongs to some other instrument.
#[test]
fn the_zero_coupon_bond_reads_no_fixing() {
    let maturity = d(2026, 7, 2);
    let curve = flat(0.030, &[maturity]);
    let zero = btf(maturity, 0.0300);

    let needs = zero.risk_factors().expect("declares");
    assert!(needs.projection.is_none(), "a zero projects no index");
    assert!(needs.inflation.is_none());
    assert!(needs.credit_entity.is_none());

    let bare = market(&curve);
    let printed = market(&curve).with_fixings(
        FixingStore::from_observations(&[
            ("USD-SOFR", valuation(), 0.0430),
            ("USD-SOFR", maturity, 0.0500),
        ])
        .expect("well formed"),
    );
    assert_eq!(
        npv(&zero, &printed),
        npv(&zero, &bare),
        "a published rate on the zero's own dates reached its value"
    );
}

/// A spread is refused by name, and nothing panics — the deposit's own rule.
#[test]
fn a_spread_is_refused_by_name() {
    let maturity = d(2026, 7, 2);
    let curve = flat(0.030, &[maturity]);
    let m = market(&curve);
    let zero = btf(maturity, 0.0300);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&zero.risk_factors().expect("declares"))
        .expect("resolves");
    match Priceable::<f64>::par_spread(&zero, &resolved) {
        Err(PricingError::UnsupportedForProduct {
            entry_point,
            product,
        }) => {
            assert_eq!(entry_point, "par_spread");
            assert_eq!(product, "ZeroCouponBond");
        }
        other => panic!("wrong outcome: {other:?}"),
    }
}

// --- the short-end ladder ------------------------------------------------------

/// **The claim `bond_calibration_instrument`'s documentation already made.** Zeros at the short
/// end, coupon bonds beyond, in one ladder — and every calibration instrument reprices to its
/// quote.
#[test]
fn a_curve_fits_to_zeros_at_the_short_end_and_bonds_beyond() {
    let zeros = [
        (d(2026, 4, 2), 0.0290),
        (d(2026, 7, 2), 0.0300),
        (d(2027, 1, 4), 0.0310),
    ];
    let bonds = [
        ("BOND-3Y", 0.030, d(2029, 1, 2), 99.25),
        ("BOND-5Y", 0.035, d(2031, 1, 2), 98.50),
        ("BOND-10Y", 0.040, d(2036, 1, 2), 97.00),
    ];

    let mut calibration_instruments: Vec<CalibrationInstrument> = zeros
        .iter()
        .map(|(maturity, rate)| {
            CalibrationInstrument::par(
                *maturity,
                AnyInstrument::ZeroCouponBond(Box::new(btf(*maturity, *rate))),
                *rate,
            )
        })
        .collect();
    for (id, coupon, maturity, price) in bonds {
        let stat = BondStatic::new(helixrs::BondStaticTerms {
            instrument_id: id.into(),
            currency: helixrs::Currency::USD,
            coupon_rate: coupon,
            coupon_type: CouponType::Fixed,
            day_count: DayCountFraction::Thirty360,
            payment_frequency: Frequency::SemiAnnual,
            face_amount: 100.0,
            issue: valuation(),
            maturity,
        });
        calibration_instruments.push(
            bond_calibration_instrument(
                &stat,
                &BondQuote::new(price, BondMeasure::CleanPrice, QuoteUnits::PercentOfPar),
                valuation(),
            )
            .expect("a calibration instrument"),
        );
    }

    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("zeros and bonds solve in one ladder");
    assert_eq!(solved.solves.len(), calibration_instruments.len());
    for solve in &solved.solves {
        assert!(
            solve.residual.abs() <= Tolerance::default().residual,
            "pillar {} finished at {}",
            solve.pillar,
            solve.residual
        );
    }

    // The curve reprices its own zeros, through the ordinary market seam.
    let fitted = market(&Curve::Piecewise(solved.curve.clone()));
    for (maturity, rate) in zeros {
        let zero = btf(maturity, rate);
        assert!(
            npv(&zero, &fitted).abs() < 1e-6,
            "the {maturity} zero reprices to {}",
            npv(&zero, &fitted)
        );
        assert!(
            (par_rate(&zero, &fitted) - rate).abs() < 1e-12,
            "the {maturity} zero's par discount yield is not its quote"
        );
    }
}

/// A zero on its own is a legal one-calibration instrument ladder, and the pillar it solves is
/// the closed form its own price implies.
#[test]
fn one_zero_pins_the_factor_its_price_implies() {
    let maturity = d(2026, 7, 2);
    let rate = 0.0300;
    let zero = btf(maturity, rate);
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &[CalibrationInstrument::par(
            maturity,
            AnyInstrument::ZeroCouponBond(Box::new(zero.clone())),
            rate,
        )],
        &helixrs::CalibrationOptions::default(),
    )
    .expect("one zero solves");
    // Settlement is the reference date, so DF(settlement) = 1 and the solved
    // factor is the zero's price itself.
    let df: f64 = solved
        .curve
        .view::<f64>()
        .discount(maturity)
        .expect("a factor");
    assert!(
        (df - zero.price()).abs() < 1e-12,
        "{df} vs the price {}",
        zero.price()
    );
}

/// The zero's five quotes over an instrument are the zero's own readings.
#[test]
fn the_bare_quotes_verb_reads_the_bonds_own() {
    let zero = btf(d(2026, 7, 10), 0.03);
    let quotes =
        helixrs::zero_coupon_quotes(&AnyInstrument::ZeroCouponBond(Box::new(zero.clone())))
            .expect("a zero");
    assert_eq!(
        quotes,
        helixrs::ZeroCouponQuotes {
            unit_price: zero.price(),
            discount_yield: zero.discount_yield,
            money_market_yield: zero.money_market_yield(),
            bond_equivalent_yield: zero.bond_equivalent_yield(),
            quoted_yield: zero.quoted_yield(),
        }
    );
}
