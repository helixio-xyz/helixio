//! Par quotes on loans and deposits, risk-free or risky.

use crate::common::{d, usd, valuation};
use std::sync::Arc;

use helixrs::curves::survival::PiecewiseSurvival;
use helixrs::{
    CollateralSpec, Curve, DayCountFraction, MarketContext, MoneyMarket, MoneyMarketDirection,
    MoneyMarketKind, PiecewiseDiscount, Priceable, PricingError, PricingRiskFactors, Schedule,
    Survival,
};
use jiff::civil::Date;

const NOTIONAL: f64 = 1_000_000.0;
const ENTITY: &str = "ACME/SeniorUnSec/XR14/USD";

fn flat(zero: f64) -> Curve {
    let t: f64 = DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2033, 1, 1));
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            valuation(),
            &[(d(2033, 1, 1), (-zero * t).exp())],
        )
        .expect("curve"),
    )
}
fn market() -> MarketContext {
    let curve = flat(0.035);
    let pillars: Vec<(Date, f64)> = (1..=8)
        .map(|i| (d(2026 + i, 1, 2), (-0.02 * f64::from(i)).exp()))
        .collect();
    let survival = Survival::Piecewise(
        PiecewiseSurvival::new(valuation(), &pillars, DayCountFraction::Act365Fixed)
            .expect("survival"),
    );
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve.clone()))
        .with_projection("USD-SOFR", Arc::new(curve))
        .with_credit_curve(
            ENTITY.parse().expect("an identity"),
            Arc::new(survival),
            Some(0.4),
        )
}

fn quote<P: Priceable<f64> + PricingRiskFactors>(
    product: &P,
    read: impl Fn(&P, &helixrs::PricingView<'_, f64>) -> Result<f64, PricingError>,
) -> Result<f64, PricingError> {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&product.risk_factors()?)?;
    read(product, &resolved)
}
fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P) -> f64 {
    quote(product, Priceable::npv).expect("prices")
}

fn schedule() -> Schedule {
    Schedule::from_dates((0..=5).map(|i| d(2026 + i, 1, 6)).collect()).expect("a schedule")
}
fn fixed(rate: f64) -> MoneyMarket {
    MoneyMarket::fixed(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        usd(),
        &schedule(),
        DayCountFraction::Thirty360,
        NOTIONAL,
        rate,
    )
}

#[test]
fn a_money_market_restruck_at_its_par_rate_is_worth_nothing() {
    for loan in [fixed(0.05), fixed(0.05).amortising_straight_line()] {
        let par = quote(&loan, Priceable::par_rate).expect("a par rate");
        let at_par = npv(&loan.with_rate(par));
        assert!(at_par.abs() < 1e-8 * NOTIONAL, "{at_par} at {par}");
    }
    let linked = fixed(0.05)
        .credit_linked(ENTITY.parse().expect("an identity"))
        .expect("on the discount curve");
    let par = quote(&linked, Priceable::par_rate).expect("a par rate");
    let at_par = npv(&linked.with_rate(par));
    assert!(at_par.abs() < 1e-8 * NOTIONAL, "{at_par} at {par}");
}

#[test]
fn credit_raises_the_par_rate() {
    let riskless = quote(&fixed(0.05), Priceable::par_rate).expect("par");
    let tagged = fixed(0.05)
        .credit_linked(ENTITY.parse().expect("an identity"))
        .expect("on the discount curve");
    let risky = quote(&tagged, Priceable::par_rate).expect("par");
    assert!(risky > riskless, "{risky} vs {riskless}");
}

#[test]
fn a_riskless_floater_on_its_own_curve_is_at_par() {
    // Every period ends on a business day, so the compounded observation
    // spans exactly the accrual and the floater telescopes.
    let business_days = Schedule::from_dates(vec![
        d(2026, 1, 6),
        d(2027, 1, 6),
        d(2028, 1, 6),
        d(2029, 1, 8),
        d(2030, 1, 7),
        d(2031, 1, 6),
    ])
    .expect("a schedule");
    let loan = MoneyMarket::floating(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        usd(),
        &business_days,
        DayCountFraction::Act360,
        NOTIONAL,
        "USD-SOFR",
        0.01,
    )
    .expect("an overnight index");
    let margin = quote(&loan, Priceable::par_spread).expect("a par margin");
    assert!(margin.abs() < 1e-10, "{margin}");
    assert!(
        quote(&loan, Priceable::par_rate).is_err(),
        "a floater has no par rate"
    );
    // On a fixed trade the par spread is the par rate less the stated rate,
    // as a deposit has always quoted it.
    let (par, over) = (
        quote(&fixed(0.05), Priceable::par_rate).expect("par"),
        quote(&fixed(0.05), Priceable::par_spread).expect("a spread to par"),
    );
    assert!((over - (par - 0.05)).abs() < 1e-15, "{over} vs {par}");
}

#[test]
fn a_deposit_takes_every_feature_a_loan_does() {
    // Three uneven periods written out by hand, all after the valuation date.
    let written = Schedule::from_dates(vec![
        d(2026, 2, 2),
        d(2026, 5, 4),
        d(2026, 11, 2),
        d(2027, 2, 2),
    ])
    .expect("a schedule");
    let fixed = |kind| {
        MoneyMarket::fixed(
            kind,
            MoneyMarketDirection::Lend,
            usd(),
            &written,
            DayCountFraction::Act360,
            NOTIONAL,
            0.05,
        )
    };
    let (deposit, loan) = (
        fixed(MoneyMarketKind::Deposit),
        fixed(MoneyMarketKind::Loan),
    );
    assert_eq!(npv(&deposit), npv(&loan));
    assert_eq!(
        npv(&deposit.clone().amortising_straight_line()),
        npv(&loan.clone().amortising_straight_line())
    );
    assert_eq!(npv(&deposit.clone().reversed()), -npv(&deposit));
    // Many coupons, restruck at par, are worth nothing — as one coupon is.
    let par = quote(&deposit, Priceable::par_rate).expect("a par rate");
    assert!(npv(&deposit.with_rate(par)).abs() < 1e-8 * NOTIONAL);

    // On a credit, either kind.
    let linked = |kind| {
        fixed(kind)
            .credit_linked(ENTITY.parse().expect("an identity"))
            .expect("on the discount curve")
    };
    let risky = npv(&linked(MoneyMarketKind::Deposit));
    assert_eq!(risky, npv(&linked(MoneyMarketKind::Loan)));
    assert!(risky < npv(&deposit), "{risky}");

    // Floating on an index, either kind.
    let floating = |kind| {
        MoneyMarket::floating(
            kind,
            MoneyMarketDirection::Lend,
            usd(),
            &written,
            DayCountFraction::Act360,
            NOTIONAL,
            "USD-SOFR",
            0.01,
        )
        .expect("an overnight index")
    };
    assert_eq!(
        npv(&floating(MoneyMarketKind::Deposit)),
        npv(&floating(MoneyMarketKind::Loan))
    );
    assert!(npv(&floating(MoneyMarketKind::Deposit)) > 0.0);
}
