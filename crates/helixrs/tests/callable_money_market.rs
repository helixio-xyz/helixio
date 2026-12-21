//! A loan its borrower may prepay or its lender demand back, on
//! the Hull-White lattice.

use crate::common::{d, usd, valuation};
use std::sync::Arc;

use helixrs::curves::survival::PiecewiseSurvival;
use helixrs::{
    Callability, CallableBond, CallableMoneyMarket, CollateralSpec, Curve, DayCountFraction,
    FixedRateBond, Frequency, MarketContext, MoneyMarket, MoneyMarketDirection, MoneyMarketKind,
    PiecewiseDiscount, Priceable, PricingRiskFactors, Schedule, Survival,
    hull_white_mean_reversion_label, hull_white_sigma_label,
};
use jiff::civil::Date;

const NOTIONAL: f64 = 1_000_000.0;
const ISSUER: &str = "ACME/SeniorUnSec/XR14/USD";

fn issuer() -> helixrs::CreditCurveId {
    ISSUER.parse().expect("an identity")
}
fn market(sigma: f64, hazard: f64) -> MarketContext {
    let t: f64 = DayCountFraction::Act365Fixed.year_fraction(valuation(), d(2033, 1, 1));
    let curve = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            valuation(),
            &[(d(2033, 1, 1), (-0.045 * t).exp())],
        )
        .expect("curve"),
    );
    let pillars: Vec<(Date, f64)> = (1..=8)
        .map(|i| (d(2026 + i, 1, 2), (-hazard * f64::from(i)).exp()))
        .collect();
    let survival = Survival::Piecewise(
        PiecewiseSurvival::new(valuation(), &pillars, DayCountFraction::Act365Fixed)
            .expect("survival"),
    );
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve.clone()))
        .with_projection("USD-SOFR", Arc::new(curve))
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), sigma)
        .with_credit_curve(issuer(), Arc::new(survival), Some(0.4))
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("prices")
}

/// The bullet bond the loans are measured against, and the loan on its own
/// payment dates.
fn bond() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        d(2026, 1, 1),
        d(2031, 1, 1),
        0.05,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        NOTIONAL,
    )
    .expect("well formed")
}
fn loan(borrower: bool) -> MoneyMarket {
    let mut dates = vec![d(2026, 1, 1)];
    dates.extend(
        bond()
            .dated_flows_per_100(valuation())
            .iter()
            .map(|(date, _)| *date),
    );
    dates.dedup();
    MoneyMarket::fixed(
        MoneyMarketKind::Loan,
        if borrower {
            MoneyMarketDirection::Borrow
        } else {
            MoneyMarketDirection::Lend
        },
        usd(),
        &Schedule::from_dates(dates).expect("a schedule"),
        DayCountFraction::Thirty360,
        NOTIONAL,
        0.05,
    )
}
fn yearly_calls(price: f64) -> Vec<Callability> {
    (2027..=2030)
        .map(|y| Callability::call(d(y, 1, 1), price))
        .collect()
}
fn callable(borrower: bool, price: f64) -> CallableMoneyMarket {
    CallableMoneyMarket::new(loan(borrower), yearly_calls(price)).expect("a fixed loan")
}

#[test]
fn a_prepayment_right_costs_the_lender() {
    let m = market(0.012, 0.0);
    let plain = npv(&loan(false), &m);
    let with_call = npv(&callable(false, 100.0), &m);
    assert!(with_call < plain, "{with_call} vs {plain}");
}

#[test]
fn far_out_of_the_money_calls_are_the_plain_money_market() {
    let m = market(0.012, 0.0);
    let (lattice, plain) = (npv(&callable(false, 1000.0), &m), npv(&loan(false), &m));
    assert!(
        ((lattice - plain) / plain).abs() < 1e-6,
        "{lattice} vs {plain}"
    );
}

#[test]
fn a_callable_money_market_is_the_callable_bond_on_its_flows() {
    let m = market(0.012, 0.02);
    for tagged in [false, true] {
        let (mut l, mut b) = (
            callable(false, 100.0),
            CallableBond::new(bond(), yearly_calls(100.0)),
        );
        if tagged {
            l = l.credit_linked(issuer());
            b = b.issued_by(issuer());
        }
        let (lv, bv) = (npv(&l, &m), npv(&b, &m));
        assert!(
            ((lv - bv) / bv).abs() < 1e-10,
            "tagged {tagged}: {lv} vs {bv}"
        );
    }
}

#[test]
fn an_amortised_money_market_strikes_on_its_balance() {
    let amortising = loan(false).amortising_straight_line();
    let second_repayment = d(2028, 1, 1);
    let entry = Callability::call(second_repayment, 100.0);
    let c = CallableMoneyMarket::new(amortising, vec![entry.clone()]).expect("a fixed loan");
    assert!((c.strike(&entry, second_repayment) - 600_000.0).abs() < 1e-9);
    // Mid-period, the accrued interest on the balance is added to a clean price.
    let mid = d(2028, 7, 1);
    let accrued = 600_000.0 * 0.05 * 0.5;
    assert!((c.strike(&entry, mid) - (600_000.0 + accrued)).abs() < 1e-6);
}

#[test]
fn credit_costs_the_lender_with_prepayment() {
    let tagged = CallableMoneyMarket::new(loan(false), yearly_calls(100.0))
        .expect("a fixed loan")
        .credit_linked(issuer());
    let (low, high) = (
        npv(&tagged, &market(0.012, 0.01)),
        npv(&tagged, &market(0.012, 0.03)),
    );
    assert!(high < low, "{high} vs {low}");
}

#[test]
fn both_sides_see_one_callable_money_market() {
    let m = market(0.012, 0.02);
    for (lender, borrower) in [
        (callable(false, 100.0), callable(true, 100.0)),
        (
            CallableMoneyMarket::new(loan(false), yearly_calls(100.0))
                .expect("fixed")
                .credit_linked(issuer()),
            CallableMoneyMarket::new(loan(true), yearly_calls(100.0))
                .expect("fixed")
                .credit_linked(issuer()),
        ),
    ] {
        let (l, b) = (npv(&lender, &m), npv(&borrower, &m));
        assert!((l + b).abs() < 1e-12 * NOTIONAL, "{l} + {b}");
    }
}

/// A SOFR loan at `margin` on yearly dates to `last`.
fn floating(last: i32, margin: f64) -> MoneyMarket {
    MoneyMarket::floating(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        usd(),
        &Schedule::from_dates((2026..=last).map(|y| d(y, 1, 6)).collect()).expect("dates"),
        DayCountFraction::Act360,
        NOTIONAL,
        "USD-SOFR",
        margin,
    )
    .expect("an overnight index")
}

#[test]
fn a_callable_money_market_refuses_what_it_cannot_price() {
    let err = CallableMoneyMarket::new(
        floating(2028, 0.01),
        vec![Callability::call(d(2027, 3, 6), 100.0)],
    )
    .expect_err("mid-period");
    assert!(
        matches!(err, helixrs::MoneyMarketError::ExerciseInsidePeriod(_)),
        "{err}"
    );
    assert!(
        CallableMoneyMarket::new(loan(false), vec![Callability::call(d(2026, 1, 1), 100.0)])
            .is_err()
    );
    assert!(
        CallableMoneyMarket::new(loan(false), vec![Callability::call(d(2032, 1, 1), 100.0)])
            .is_err()
    );
    let american = CallableMoneyMarket::new(
        floating(2028, 0.01),
        vec![Callability::call(d(2027, 1, 6), 100.0)],
    )
    .expect("on an interest date")
    .with_american_exercise();
    let m = market(0.012, 0.0);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&american.risk_factors().expect("declares"))
        .expect("resolves");
    assert!(american.npv(&resolved).is_err());
}

#[test]
fn a_floater_above_the_market_is_called_at_the_first_date() {
    // Worth more than par in every state, so the borrower prepays at the first
    // chance: the loan is the one maturing there, riskless or on a credit too
    // small to eat the margin. Exactly on one curve; on a credit, within the
    // lattice's step-end recovery against the loan's own default walk, the
    // gap a tagged fixed loan shows too.
    for (hazard, tagged, tolerance) in [(0.0, false, 1e-9), (0.002, true, 1e-6)] {
        let m = market(0.012, hazard);
        let callable = CallableMoneyMarket::new(
            floating(2031, 0.01),
            (2028..=2030)
                .map(|y| Callability::call(d(y, 1, 6), 100.0))
                .collect(),
        )
        .expect("on interest dates");
        let (callable, short) = if tagged {
            let linked = floating(2028, 0.01)
                .credit_linked(issuer())
                .expect("on the discount curve");
            (callable.credit_linked(issuer()), npv(&linked, &m))
        } else {
            (callable, npv(&floating(2028, 0.01), &m))
        };
        let lattice = npv(&callable, &m);
        assert!(
            (lattice - short).abs() < tolerance * NOTIONAL,
            "tagged {tagged}: {lattice} vs {short}"
        );
        let long = if tagged {
            npv(
                &floating(2031, 0.01)
                    .credit_linked(issuer())
                    .expect("on the discount curve"),
                &m,
            )
        } else {
            npv(&floating(2031, 0.01), &m)
        };
        assert!(lattice < long);
    }
}

#[test]
fn a_floater_at_the_market_carries_no_option() {
    // On one curve a SOFR loan at no margin is worth par in every state, so a
    // call at par is worth nothing.
    let m = market(0.012, 0.0);
    let callable = CallableMoneyMarket::new(
        floating(2031, 0.0),
        (2027..=2030)
            .map(|y| Callability::call(d(y, 1, 6), 100.0))
            .collect(),
    )
    .expect("on interest dates");
    let (lattice, plain) = (npv(&callable, &m), npv(&floating(2031, 0.0), &m));
    assert!(
        (lattice - plain).abs() < 1e-6 * NOTIONAL,
        "{lattice} vs {plain}"
    );
}

#[test]
fn rights_already_past_leave_the_money_market() {
    let past = CallableMoneyMarket::new(loan(false), vec![Callability::call(d(2026, 1, 2), 100.0)])
        .expect("inside the loan's life");
    let m = market(0.012, 0.0);
    assert_eq!(npv(&past, &m), npv(&loan(false), &m));
}

#[test]
fn a_callable_money_market_quotes_an_option_adjusted_spread() {
    use helixrs::{AnyInstrument, callable_oas, clean_price_at_oas};
    let m = market(0.012, 0.0);
    let fixed = callable(false, 100.0);
    // Clean: the day accrued since the drawdown comes off the value.
    let at_zero = (npv(&fixed, &m) - fixed.money_market.accrued(valuation())) / NOTIONAL * 100.0;
    let instrument = AnyInstrument::CallableMoneyMarket(Box::new(fixed));
    assert!((clean_price_at_oas(&instrument, &m, 0.0).expect("a quote") - at_zero).abs() < 1e-10);
    let quote = at_zero - 1.0;
    let spread = callable_oas(&instrument, &m, quote).expect("brackets");
    assert!(spread > 0.0, "{spread}");
    assert!((clean_price_at_oas(&instrument, &m, spread).expect("a quote") - quote).abs() < 1e-8);
    // A floater at a spread: its index rate still floats on the unshifted
    // curve while its cash is discounted at the spread.
    let schedule =
        Schedule::from_dates((2026..=2031).map(|y| d(y, 1, 2)).collect()).expect("dates");
    let margin = 0.01;
    let floater = MoneyMarket::floating(
        MoneyMarketKind::Loan,
        MoneyMarketDirection::Lend,
        usd(),
        &schedule,
        DayCountFraction::Act360,
        NOTIONAL,
        "USD-SOFR",
        margin,
    )
    .expect("an overnight index");
    let never = CallableMoneyMarket::new(floater, vec![Callability::call(d(2028, 1, 2), 1000.0)])
        .expect("on an interest date");
    let floating = AnyInstrument::CallableMoneyMarket(Box::new(never));
    // Each period worth e^{−(r+s)Δ}(e^{rΔ} − 1 + m·τ + the rest) on the flat
    // curve, Δ on ACT/365F, τ on ACT/360; within what daily SOFR observed to
    // a weekend period end compounds short of the curve. Without the spread's
    // carry on the index rate it would be points away.
    let expected = (2026..2031).rev().fold(1.0, |rest, y| {
        let days = f64::from((d(y + 1, 1, 2) - d(y, 1, 2)).get_days());
        let (delta, tau) = (days / 365.0, days / 360.0);
        (-(0.045 + margin) * delta).exp() * ((0.045 * delta).exp() - 1.0 + margin * tau + rest)
    }) * 100.0;
    let quoted = clean_price_at_oas(&floating, &m, margin).expect("a quote");
    assert!((quoted - expected).abs() < 1e-3, "{quoted} vs {expected}");
    // Nothing to quote on a loan not yet drawn, or one carrying credit.
    let undrawn = AnyInstrument::CallableMoneyMarket(Box::new(
        CallableMoneyMarket::new(
            floating_loan_after_valuation(),
            vec![Callability::call(d(2027, 1, 6), 100.0)],
        )
        .expect("on an interest date"),
    ));
    assert!(clean_price_at_oas(&undrawn, &m, 0.0).is_err());
}

fn floating_loan_after_valuation() -> MoneyMarket {
    floating(2028, 0.01)
}
