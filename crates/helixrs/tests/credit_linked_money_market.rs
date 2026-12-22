//! A loan or deposit valued on its borrower's credit: the servicing
//! survival-weighted with recovery on the outstanding principal, the
//! drawdown risk-free.

use crate::common::pricing::try_npv;
use crate::common::{d, usd, valuation};
use std::sync::Arc;

use helixrs::curves::survival::{PiecewiseSurvival, SurvivalProbability};
use helixrs::{
    CollateralSpec, Curve, DayCountFraction, FixedRateBond, Frequency, MarketContext, MoneyMarket,
    MoneyMarketDirection, MoneyMarketKind, PiecewiseDiscount, Priceable, PricingRiskFactors,
    Schedule, Survival, YieldCurve,
};
use jiff::civil::Date;

const ENTITY: &str = "ACME/SeniorUnSec/XR14/USD";
const NOTIONAL: f64 = 1_000_000.0;

fn cid() -> helixrs::CreditCurveId {
    ENTITY.parse().expect("a credit identity")
}
fn usd_curve() -> Curve {
    let dfs: Vec<(Date, f64)> = [(d(2031, 1, 1), 0.030), (d(2037, 1, 1), 0.032)]
        .iter()
        .map(|(date, z): &(Date, f64)| {
            let t: f64 = DayCountFraction::Act365Fixed.year_fraction(valuation(), *date);
            (*date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &dfs).expect("curve"))
}

fn survival(hazard: f64) -> Survival {
    let pillars: Vec<(Date, f64)> = (1..=12)
        .map(|i| (d(2026 + i, 1, 2), (-hazard * f64::from(i)).exp()))
        .collect();
    Survival::Piecewise(
        PiecewiseSurvival::new(valuation(), &pillars, DayCountFraction::Act365Fixed)
            .expect("survival"),
    )
}

fn market(hazard: f64, recovery: Option<f64>) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(usd_curve()))
        .with_credit_curve(cid(), Arc::new(survival(hazard)), recovery)
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &MarketContext) -> f64 {
    try_npv(product, market).expect("prices")
}

/// Annual dates from 2026-01-01 to 2031-01-01: drawn the day before valuation.
fn schedule() -> Schedule {
    Schedule::from_dates((0..=5).map(|i| d(2026 + i, 1, 1)).collect()).expect("a schedule")
}
fn loan(borrower: bool) -> MoneyMarket {
    MoneyMarket::fixed(
        MoneyMarketKind::Loan,
        if borrower {
            MoneyMarketDirection::Borrow
        } else {
            MoneyMarketDirection::Lend
        },
        usd(),
        &schedule(),
        DayCountFraction::Thirty360,
        NOTIONAL,
        0.05,
    )
}

#[test]
fn a_credit_linked_money_market_is_below_the_riskless_one() {
    let riskless = npv(&loan(false), &market(0.02, Some(0.40)));
    let tagged = npv(
        &loan(false)
            .credit_linked(cid())
            .expect("on the discount curve"),
        &market(0.02, Some(0.40)),
    );
    assert!(tagged < riskless, "{tagged} vs {riskless}");
    let at_zero = npv(
        &loan(false)
            .credit_linked(cid())
            .expect("on the discount curve"),
        &market(0.0, Some(0.40)),
    );
    assert!(
        (at_zero - riskless).abs() < 1e-9 * NOTIONAL,
        "{at_zero} vs {riskless}"
    );
}

#[test]
fn a_credit_linked_money_market_is_the_issued_bullet_bond() {
    let bond = FixedRateBond::bullet(
        usd(),
        d(2026, 1, 1),
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        NOTIONAL,
    )
    .expect("well formed");
    // The loan pays on the bond's own payment dates.
    let mut dates = vec![d(2026, 1, 1)];
    dates.extend(
        bond.dated_flows_per_100(valuation())
            .iter()
            .map(|(date, _)| *date),
    );
    dates.dedup();
    let schedule = Schedule::from_dates(dates).expect("a schedule");
    let loan = MoneyMarket::fixed(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        usd(),
        &schedule,
        DayCountFraction::Thirty360,
        NOTIONAL,
        0.05,
    )
    .credit_linked(cid())
    .expect("on the discount curve");
    let m = market(0.02, Some(0.40));
    let loan_value = npv(&loan, &m);
    let bond_value = npv(
        &helixrs::CallableBond::new(bond, Vec::new()).issued_by(cid()),
        &m,
    );
    assert!(
        ((loan_value - bond_value) / bond_value).abs() < 1e-10,
        "{loan_value} vs {bond_value}"
    );
}

#[test]
fn an_amortising_money_market_recovers_on_its_balance() {
    let (hazard, recovery) = (0.03, 0.40);
    let loan = loan(false)
        .amortising_straight_line()
        .credit_linked(cid())
        .expect("on the discount curve");
    let m = market(hazard, Some(recovery));
    let value = npv(&loan, &m);

    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&loan.risk_factors().expect("declares"))
        .expect("resolves");
    let credit = resolved.credit.as_ref().expect("a credit");
    let df = |t: Date| -> f64 { resolved.disc.discount(t).expect("df") };
    let sp = |t: Date| -> f64 { credit.survival_probability(t).expect("sp") };
    let mut hand = 0.0;
    for c in loan.money_market.servicing.coupons() {
        let date = c.payment_date();
        let amount = match c {
            helixrs::AnyCoupon::Fixed(f) => f.notional * f.fixed_rate * f.accrual,
            helixrs::AnyCoupon::Redemption(r) => r.amount,
            _ => unreachable!("a fixed loan"),
        };
        hand += amount * df(date) * sp(date);
    }
    let maturity = d(2031, 1, 1);
    let mut prev = valuation();
    while prev < maturity {
        let next = (prev + jiff::Span::new().days(helixrs::instruments::bonds::RECOVERY_GRID_DAYS))
            .min(maturity);
        let mid = prev + jiff::Span::new().days((next - prev).get_days() / 2);
        hand += recovery * loan.money_market.outstanding(mid) * df(mid) * (sp(prev) - sp(next));
        prev = next;
    }
    assert!(
        ((value - hand) / hand).abs() < 1e-10,
        "{value} vs hand {hand}"
    );
}

#[test]
fn both_sides_see_one_credit() {
    let m = market(0.02, Some(0.40));
    let lender = npv(
        &loan(false)
            .credit_linked(cid())
            .expect("on the discount curve"),
        &m,
    );
    let borrower = npv(
        &loan(true)
            .credit_linked(cid())
            .expect("on the discount curve"),
        &m,
    );
    assert!(
        (lender + borrower).abs() < 1e-12 * NOTIONAL,
        "{lender} + {borrower}"
    );
}

#[test]
fn a_credit_linked_deposit_is_the_one_period_credit_linked_loan() {
    // Forward-starting, so the initial principal is still owed.
    let (start, end) = (d(2026, 3, 2), d(2026, 9, 2));
    let deposit = MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        start,
        end,
        DayCountFraction::Act360,
        NOTIONAL,
        0.04,
    )
    .credit_linked(cid())
    .expect("on the discount curve");
    let one_period = MoneyMarket::fixed(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        usd(),
        &Schedule::from_dates(vec![start, end]).expect("a schedule"),
        DayCountFraction::Act360,
        NOTIONAL,
        0.04,
    )
    .credit_linked(cid())
    .expect("on the discount curve");
    let m = market(0.02, Some(0.40));
    let (dep, ln) = (npv(&deposit, &m), npv(&one_period, &m));
    assert!((dep - ln).abs() < 1e-12 * NOTIONAL, "{dep} vs {ln}");
    let riskless = npv(
        &MoneyMarket::over(
            MoneyMarketKind::Deposit,
            MoneyMarketDirection::Lend,
            usd(),
            start,
            end,
            DayCountFraction::Act360,
            NOTIONAL,
            0.04,
        ),
        &m,
    );
    assert!(dep < riskless);
}

#[test]
fn a_money_market_valued_on_an_index_carries_no_credit() {
    let deposit = MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        usd(),
        valuation(),
        d(2026, 7, 2),
        DayCountFraction::Act360,
        NOTIONAL,
        0.04,
    )
    .valued_on_index("USD-SOFR");
    assert!(deposit.credit_linked(cid()).is_err());
}

#[test]
fn a_credit_linked_money_market_names_its_missing_inputs() {
    let err = try_npv(
        &loan(false)
            .credit_linked(cid())
            .expect("on the discount curve"),
        &market(0.02, None),
    )
    .expect_err("no recovery");
    assert_eq!(
        err.missing_input(),
        Some(("recovery", cid().to_string())),
        "{err}"
    );

    let bare = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(usd_curve()));
    let err = try_npv(
        &loan(false)
            .credit_linked(cid())
            .expect("on the discount curve"),
        &bare,
    )
    .expect_err("no curve");
    assert!(err.to_string().contains("ACME"), "{err}");
}
