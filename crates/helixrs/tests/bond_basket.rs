//! A total return swap returns a basket of bonds, replicated
//! from its constituents.
//!
//! The fixture is the financing one: valuation 2026-01-01, a 5% annual
//! 30/360 USD bullet to 2031, quarterly resets to 2029, the repo curve under
//! `UST-5Y`. A second, 3% bullet to 2030 joins it in the basket.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use helixrs::{
    BasketConstituent, BondBasket, BondTotalReturnSwap, BusinessDayConvention, CollateralSpec,
    Curve, DayCountFraction, FinancingError, FixedRateBond, Frequency, MarketContext, Period,
    PeriodUnit, PiecewiseDiscount, Priceable, PricingRiskFactors, Schedule, StubPeriodType,
    WeekendsOnly,
};
use helixrs::{FlatHazard, PricingError, Survival};
use jiff::civil::Date;

const NOTIONAL: f64 = 1_000_000.0;
const REPO_KEY: &str = "UST-5Y";
const OWN_REPO: &str = "UST-10Y";

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [
        valuation() + jiff::Span::new().days(365 * 2),
        valuation() + jiff::Span::new().days(365 * 12),
    ]
    .into_iter()
    .map(|date| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
        (date, (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}
fn market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.04)))
        .with_repo_curve(REPO_KEY, Arc::new(flat(0.035)))
}
fn bond(currency: helixrs::Currency, coupon: f64, maturity: Date) -> FixedRateBond {
    FixedRateBond::bullet(
        currency,
        valuation(),
        maturity,
        coupon,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}
fn resets() -> Vec<Date> {
    Schedule::builder(
        valuation(),
        d(2029, 1, 1),
        Period::new(3, PeriodUnit::Month),
        &WeekendsOnly,
    )
    .with_business_day_convention(BusinessDayConvention::Following)
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule")
    .dates
}
fn with_view<T>(
    swap: &BondTotalReturnSwap,
    read: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    read(&resolved)
}
fn npv(swap: &BondTotalReturnSwap) -> f64 {
    with_view(swap, |v| swap.npv(v).expect("prices"))
}
fn fair(swap: &BondTotalReturnSwap) -> f64 {
    with_view(swap, |v| swap.par_spread(v).expect("prices"))
}
fn single(b: FixedRateBond, initial_price: f64, margin: f64) -> BondTotalReturnSwap {
    BondTotalReturnSwap::new(b, NOTIONAL, initial_price, resets(), REPO_KEY)
        .expect("well formed")
        .with_funding_margin(margin)
}

#[test]
fn the_single_bond_is_the_basket_of_one() {
    let a = bond(usd(), 0.05, d(2031, 1, 1));
    let through_new = single(a.clone(), 100.0, 0.004);
    let through_basket = BondTotalReturnSwap::on_basket(
        BondBasket::new(vec![BasketConstituent {
            bond: a,
            weight: 1.0,
            initial_price: 100.0,
            repo_key: None,
            issuer: None,
        }])
        .expect("a basket"),
        NOTIONAL,
        resets(),
        REPO_KEY,
    )
    .expect("well formed")
    .with_funding_margin(0.004);
    assert_eq!(npv(&through_new), npv(&through_basket));
    assert_eq!(fair(&through_new), fair(&through_basket));
    assert_eq!(
        through_new.funded_notional(),
        through_basket.funded_notional()
    );
}

#[test]
fn a_basket_is_the_weighted_sum_of_its_constituents() {
    let a = bond(usd(), 0.05, d(2031, 1, 1));
    let b = bond(usd(), 0.03, d(2030, 1, 1));
    let basket = BondTotalReturnSwap::on_basket(
        BondBasket::new(vec![
            BasketConstituent {
                bond: a.clone(),
                weight: 0.6,
                initial_price: 101.0,
                repo_key: None,
                issuer: None,
            },
            BasketConstituent {
                bond: b.clone(),
                weight: 0.4,
                initial_price: 97.5,
                repo_key: None,
                issuer: None,
            },
        ])
        .expect("a basket"),
        NOTIONAL,
        resets(),
        REPO_KEY,
    )
    .expect("well formed")
    .with_funding_margin(0.004);
    // Weighted clean price per 100 at inception.
    assert!((basket.basket.funded_per_100() - 99.6).abs() < 1e-12);
    let alone_a = single(a, 101.0, 0.004);
    let alone_b = single(b, 97.5, 0.004);
    let expected = 0.6 * npv(&alone_a) + 0.4 * npv(&alone_b);
    let value = npv(&basket);
    assert!(
        (value - expected).abs() < 1e-6,
        "basket {value} vs weighted sum {expected}"
    );
    assert!(
        (basket.funded_notional() - NOTIONAL * (0.6 * 101.0 + 0.4 * 97.5) / 100.0).abs() < 1e-9
    );
    // The fair margin zeroes the basket swap: the closed form is unchanged.
    let margin = fair(&basket);
    let at_fair = basket.clone().with_funding_margin(margin);
    assert!(npv(&at_fair).abs() < 1e-6, "{}", npv(&at_fair));
}

#[test]
fn a_malformed_basket_is_refused() {
    let a = bond(usd(), 0.05, d(2031, 1, 1));
    assert!(matches!(
        BondBasket::new(Vec::new()),
        Err(FinancingError::EmptyBasket)
    ));
    let zero = BondBasket::new(vec![
        BasketConstituent {
            bond: a.clone(),
            weight: 1.0,
            initial_price: 100.0,
            repo_key: None,
            issuer: None,
        },
        BasketConstituent {
            bond: a.clone(),
            weight: 0.0,
            initial_price: 100.0,
            repo_key: None,
            issuer: None,
        },
    ]);
    assert!(matches!(
        zero,
        Err(FinancingError::NonPositiveWeight { constituent: 1 })
    ));
    let mixed = BondBasket::new(vec![
        BasketConstituent {
            bond: a,
            weight: 1.0,
            initial_price: 100.0,
            repo_key: None,
            issuer: None,
        },
        BasketConstituent {
            bond: bond(eur(), 0.03, d(2030, 1, 1)),
            weight: 1.0,
            initial_price: 100.0,
            repo_key: None,
            issuer: None,
        },
    ]);
    let err = mixed.expect_err("refuses");
    assert!(
        matches!(err, FinancingError::MixedCurrencies { .. }),
        "{err}"
    );
}

/// A constituent may be carried on its own repo curve: the basket is then the
/// weighted sum of the single-bond swaps each on its own curve, and where the
/// market does not hold the curve a constituent names, it is carried on the
/// package curve rather than on nothing.
#[test]
fn a_constituent_may_carry_its_own_repo() {
    let a = bond(usd(), 0.05, d(2031, 1, 1));
    let b = bond(usd(), 0.03, d(2030, 1, 1));
    let basket = BondTotalReturnSwap::on_basket(
        BondBasket::new(vec![
            BasketConstituent {
                bond: a.clone(),
                weight: 0.6,
                initial_price: 101.0,
                repo_key: None,
                issuer: None,
            },
            BasketConstituent {
                bond: b.clone(),
                weight: 0.4,
                initial_price: 97.5,
                repo_key: Some(OWN_REPO.to_string()),
                issuer: None,
            },
        ])
        .expect("a basket"),
        NOTIONAL,
        resets(),
        REPO_KEY,
    )
    .expect("well formed")
    .with_funding_margin(0.004);
    assert_eq!(
        basket.repo_keys,
        vec![REPO_KEY.to_string(), OWN_REPO.to_string()]
    );
    let factors = basket.risk_factors().expect("declares");
    assert_eq!(factors.repo, Some(REPO_KEY));
    assert_eq!(factors.repo_basket, Some(basket.repo_keys.as_slice()));

    let on = |m: &MarketContext, swap: &BondTotalReturnSwap| -> f64 {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        swap.npv(&resolved).expect("prices")
    };
    let two_curves = market().with_repo_curve(OWN_REPO, Arc::new(flat(0.05)));
    let alone_a = single(a, 101.0, 0.004);
    let alone_b_own = BondTotalReturnSwap::new(b.clone(), NOTIONAL, 97.5, resets(), OWN_REPO)
        .expect("well formed")
        .with_funding_margin(0.004);
    let expected = 0.6 * on(&two_curves, &alone_a) + 0.4 * on(&two_curves, &alone_b_own);
    let value = on(&two_curves, &basket);
    assert!(
        (value - expected).abs() < 1e-6,
        "basket {value} vs weighted sum on own curves {expected}"
    );
    // A different carry curve is a different number.
    let same_curve = BondTotalReturnSwap::new(b, NOTIONAL, 97.5, resets(), REPO_KEY)
        .expect("well formed")
        .with_funding_margin(0.004);
    assert!((on(&two_curves, &alone_b_own) - on(&two_curves, &same_curve)).abs() > 1e-3);
    // Without the named curve, the constituent cascades to the package curve.
    let one_curve = market();
    let cascaded = on(&one_curve, &basket);
    let all_on_package = 0.6 * on(&one_curve, &alone_a) + 0.4 * on(&one_curve, &same_curve);
    assert!(
        (cascaded - all_on_package).abs() < 1e-6,
        "{cascaded} vs {all_on_package}"
    );
}

/// A credit-tagged constituent's return is contingent on its issuer: with a
/// zero hazard the swap is the untagged one, with a positive hazard it is
/// worth less to the total-return receiver, and without the curve or the
/// recovery the seam refuses by name.
#[test]
fn a_tagged_constituent_survives_or_settles() {
    let a = bond(usd(), 0.05, d(2031, 1, 1));
    let b = bond(usd(), 0.03, d(2030, 1, 1));
    let swap = |issuer: Option<&str>| {
        BondTotalReturnSwap::on_basket(
            BondBasket::new(vec![
                BasketConstituent {
                    bond: a.clone(),
                    weight: 0.6,
                    initial_price: 101.0,
                    repo_key: None,
                    issuer: None,
                },
                BasketConstituent {
                    bond: b.clone(),
                    weight: 0.4,
                    initial_price: 97.5,
                    repo_key: None,
                    issuer: issuer.map(|i| i.parse().unwrap()),
                },
            ])
            .expect("a basket"),
            NOTIONAL,
            resets(),
            REPO_KEY,
        )
        .expect("well formed")
        .with_funding_margin(0.004)
    };
    let tagged = swap(Some("ACME/SeniorUnSec/XR14/USD"));
    let untagged = swap(None);
    assert_eq!(
        tagged.issuers,
        vec![
            "ACME/SeniorUnSec/XR14/USD"
                .parse::<helixrs::CreditCurveId>()
                .unwrap()
        ]
    );
    let factors = tagged.risk_factors().expect("declares");
    assert_eq!(factors.credit_basket, Some(tagged.issuers.as_slice()));
    assert!(factors.needs_market_recovery);
    assert!(
        untagged
            .risk_factors()
            .expect("declares")
            .credit_basket
            .is_none()
    );

    let on = |m: &MarketContext, swap: &BondTotalReturnSwap| -> Result<f64, PricingError> {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view.resolve(&swap.risk_factors()?)?;
        swap.npv(&resolved)
    };
    let survival = |hazard: f64| {
        Arc::new(Survival::FlatHazard(
            FlatHazard::new(valuation(), hazard, DayCountFraction::Act365Fixed)
                .expect("well formed"),
        ))
    };
    let certain = market().with_credit_curve(
        "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        survival(0.0),
        Some(0.4),
    );
    let risky = market().with_credit_curve(
        "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        survival(0.05),
        Some(0.4),
    );
    let base = on(&certain, &untagged).expect("prices");
    assert!((on(&certain, &tagged).expect("prices") - base).abs() < 1e-6);
    let contingent = on(&risky, &tagged).expect("prices");
    assert!(contingent < base - 1.0, "contingent {contingent} vs {base}");
    assert!((on(&risky, &untagged).expect("prices") - base).abs() < 1e-6);
    // No curve for the issuer, or no recovery: refused by name.
    assert!(on(&market(), &tagged).is_err());
    let no_recovery = market().with_credit_curve(
        "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        survival(0.05),
        None,
    );
    match on(&no_recovery, &tagged) {
        Err(PricingError::UnsupportedForProduct { entry_point, .. }) => {
            assert!(entry_point.contains("recovery"), "{entry_point}");
        }
        other => panic!("expected a recovery refusal, got {other:?}"),
    }
}
