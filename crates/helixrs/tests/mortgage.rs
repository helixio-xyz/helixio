//! Mortgage cashflow invariants and independent price and risk checks.
use crate::common::d;
use helixrs::instruments::mortgage::{
    MortgageError, MortgagePool, MortgageTerms,
    Prepayment::{Cpr, Psa},
};
use helixrs::trading::{Book, Trade};
use helixrs::{AnyInstrument, CollateralSpec, Curve, DayCountFraction, MarketContext};
use std::sync::Arc;

fn terms() -> MortgageTerms {
    MortgageTerms {
        currency: "USD".parse().unwrap(),
        start: d(2026, 1, 31),
        original_months: 180,
        remaining_months: 162,
        original_balance: 800_000.0,
        factor: 0.875,
        wac: 0.058,
        pass_through: 0.052,
        delay_days: 12,
    }
}

#[test]
fn principal_conservation_and_level_loan() {
    let t = terms();
    let r = t.wac / 12.0;
    let initial = t.factor * t.original_balance;
    let payment = initial * r / (1.0 - (1.0 + r).powi(-162));
    for speed in [Cpr(0.0), Cpr(0.17), Cpr(1.0), Psa(125.0), Psa(2000.0)] {
        let rows = MortgagePool::new(t, speed).unwrap().mortgage_cashflows();
        let column = |name: &str| rows[name].numbers().unwrap();
        let mut balance = initial;
        for i in 0..rows.len() {
            assert!((column("opening_balance")[i] - balance).abs() < 1e-7);
            let scheduled = column("scheduled_principal")[i];
            let prepaid = column("prepayment")[i];
            if speed == Cpr(0.0) {
                assert_eq!(prepaid, 0.0);
                assert!((scheduled + r * balance - payment).abs() < 1e-7);
            }
            assert!(scheduled >= 0.0 && prepaid >= 0.0 && column("closing_balance")[i] >= 0.0);
            balance -= scheduled + prepaid;
        }
        assert!(balance.abs() < 1e-7);
        assert_eq!(column("closing_balance").last(), Some(&0.0));
    }
}

#[test]
fn seasoned_psa_dates_and_full_prepayment() {
    let t = terms();
    let pool = MortgagePool::new(t, Psa(125.0)).unwrap();
    let rows = pool.mortgage_cashflows();
    assert_eq!(
        rows["payment_date"].dates().unwrap()[0],
        Some(d(2026, 3, 12))
    );
    assert_eq!(rows["due_date"].dates().unwrap()[1], Some(d(2026, 3, 31)));
    let cpr = rows["cpr"].numbers().unwrap();
    assert!((cpr[0] - 0.0475).abs() < 1e-14 && (cpr[13] - 0.075).abs() < 1e-14);
    let fast = pool.mortgage_scenario(Cpr(1.0)).unwrap();
    assert_eq!(fast.mortgage_cashflows().len(), 1);
    assert!((fast.mortgage_wal(d(2026, 3, 1)).unwrap() - 11.0 / 365.0).abs() < 1e-14);
    let end = d(2026, 3, 12);
    assert!(fast.mortgage_price(end, 0.05).is_err());
    assert!(fast.mortgage_yield(end, 100.0).is_err());
    assert!(fast.mortgage_wal(end).is_err());
    let zero = MortgagePool::new(
        MortgageTerms {
            wac: 0.0,
            pass_through: 0.0,
            ..t
        },
        Cpr(0.0),
    )
    .unwrap();
    assert!(
        (zero.mortgage_cashflows()["scheduled_principal"]
            .numbers()
            .unwrap()[0]
            - 700_000.0 / 162.0)
            .abs()
            < 1e-10
    );
}

#[test]
fn discounting_book_cashflows_and_risk_agree() {
    let t = terms();
    let p = MortgagePool::new(t, Psa(125.0)).unwrap();
    let settle = d(2027, 2, 12);
    for y in [-0.013, 0.0, 0.06, 0.22] {
        let price = p.mortgage_price(settle, y).unwrap();
        assert!((p.mortgage_yield(settle, price).unwrap() - y).abs() < 1e-11);
    }
    let horizon = d(2050, 1, 1);
    let years = |date| DayCountFraction::Act365Fixed.year_fraction(date, horizon);
    let market = |date, r: f64| {
        MarketContext::new(date).with_discount(
            CollateralSpec::Currency(t.currency),
            Arc::new(Curve::Piecewise(
                helixrs::PiecewiseDiscount::from_discount_factors(
                    date,
                    &[(horizon, (-r * years(date)).exp())],
                )
                .unwrap(),
            )),
        )
    };
    let m = market(settle, 0.04);
    let quote = p
        .mortgage_price(settle, 12.0 * (0.04_f64 / 12.0).exp_m1())
        .unwrap();
    let unpaid = p.mortgage_cashflows()["opening_balance"].numbers().unwrap()[12];
    let trade = AnyInstrument::MortgagePool(Box::new(p));
    let pv = trade.npv(&m).unwrap();
    assert!((pv - quote * unpaid / 100.0).abs() < 1e-7);
    let rows = trade.cashflow_records(&m).unwrap();
    assert!((pv - rows["pv"].numbers().unwrap().iter().sum::<f64>()).abs() < 1e-7);
    assert_eq!(trade.npv(&market(d(2045, 1, 1), 0.04)).unwrap(), 0.0);
    let book = Book::of(vec![Trade::new("pool", trade, 2.0)]);
    let (value, risk) = book.risk_on(&m).unwrap();
    assert!((value - 2.0 * pv).abs() < 1e-7);
    let bump = |r| book.npv_on(&market(settle, r)).unwrap();
    let fd = (bump(0.040001) - bump(0.039999)) / 2e-6;
    assert_eq!(risk.entries().len(), 1);
    assert!((-years(settle) * risk.entries()[0].value / fd - 1.0).abs() < 1e-8);
}

#[test]
fn new_and_seasoned_pools_match_the_remaining_annuity_each_month() {
    let t = MortgageTerms {
        start: d(2031, 8, 19),
        original_months: 144,
        remaining_months: 118,
        factor: 0.793,
        original_balance: 347_215.75,
        wac: 0.0474,
        pass_through: 0.0417,
        delay_days: 9,
        ..terms()
    };
    check_payment_stream(t);
    check_payment_stream(MortgageTerms {
        original_months: 360,
        remaining_months: 360,
        factor: 1.0,
        wac: 0.06125,
        pass_through: 0.055,
        ..t
    });
}

fn check_payment_stream(t: MortgageTerms) {
    let rows = MortgagePool::new(t, Psa(172.5))
        .unwrap()
        .mortgage_cashflows();
    let months = t.remaining_months;
    assert_eq!(rows.len(), months as usize);
    // Value the surviving borrowers' remaining level payments directly.
    let discount = (1.0 + t.wac / 12.0).recip();
    let annuity = |n: u32| (1..=n).map(|k| discount.powf(f64::from(k))).sum::<f64>();
    let payment = t.original_balance * t.factor / annuity(months);
    let mut survival = 1.0;
    for k in 0..months {
        let age = t.original_months - months + k + 1;
        let cpr = 0.1035 * f64::from(age.min(30)) / 30.0;
        let next = survival * (1.0 - cpr).powf(1.0 / 12.0);
        let before = payment * annuity(months - k);
        let after = payment * annuity(months - k - 1);
        let interest = before * survival * t.pass_through / 12.0;
        for (field, expected) in [
            ("opening_balance", before * survival),
            ("interest", interest),
            ("scheduled_principal", (before - after) * survival),
            ("prepayment", after * (survival - next)),
            ("closing_balance", after * next),
            ("cashflow", interest + before * survival - after * next),
        ] {
            let observed = rows[field].numbers().unwrap()[k as usize];
            assert!(
                (observed - expected).abs() < 1e-7,
                "age {age} {field}: {observed} vs {expected}"
            );
        }
        survival = next;
    }
}

/// Each way a pool's terms can be wrong is its own variant, with its own
/// message naming what was given.
#[test]
fn each_invalid_term_is_refused_by_its_own_cause() {
    let t = terms();
    let refused = |terms: MortgageTerms, speed| MortgagePool::new(terms, speed).unwrap_err();
    let cases = [
        (
            refused(
                MortgageTerms {
                    remaining_months: 0,
                    ..t
                },
                Cpr(0.05),
            ),
            MortgageError::Months {
                original: t.original_months,
                remaining: 0,
            },
            "remaining_months",
        ),
        (
            refused(MortgageTerms { factor: 1.5, ..t }, Cpr(0.05)),
            MortgageError::Balance {
                original_balance: t.original_balance,
                factor: 1.5,
            },
            "factor in (0,1]",
        ),
        (
            refused(
                MortgageTerms {
                    pass_through: t.wac + 0.01,
                    ..t
                },
                Cpr(0.05),
            ),
            MortgageError::Coupons {
                wac: t.wac,
                pass_through: t.wac + 0.01,
            },
            "pass_through",
        ),
        (
            refused(t, Cpr(1.5)),
            MortgageError::Cpr(1.5),
            "CPR must be in [0,1], got 1.5",
        ),
        (
            refused(t, Psa(-1.0)),
            MortgageError::Psa(-1.0),
            "PSA must be finite",
        ),
        (
            refused(
                MortgageTerms {
                    delay_days: u32::MAX,
                    ..t
                },
                Cpr(0.05),
            ),
            MortgageError::PaymentDate,
            "payment date out of range",
        ),
    ];
    for (error, expected, message) in cases {
        assert_eq!(error, expected);
        assert!(error.to_string().contains(message), "{error}");
    }
    // The same refusal from a scenario on a pool that was built.
    let pool = MortgagePool::new(t, Psa(125.0)).unwrap();
    assert_eq!(
        pool.mortgage_scenario(Cpr(-0.1)).unwrap_err(),
        MortgageError::Cpr(-0.1)
    );
}
#[test]
fn life_cache_matches_each_remaining_principal_schedule() {
    let pool = MortgagePool::new(terms(), Psa(140.)).unwrap();
    let rows = pool.mortgage_cashflows();
    let pay = rows["payment_date"].dates().unwrap();
    let opening = rows["opening_balance"].numbers().unwrap();
    let principal = rows["scheduled_principal"].numbers().unwrap();
    let extra = rows["prepayment"].numbers().unwrap();
    for i in 0..pay.len() {
        let settlement = if i == 0 {
            terms().start
        } else {
            pay[i - 1].unwrap()
        };
        let direct: f64 = (i..pay.len())
            .map(|j| {
                (principal[j] + extra[j])
                    * DayCountFraction::Act365Fixed.year_fraction(settlement, pay[j].unwrap())
                    / opening[i]
            })
            .sum();
        assert!((pool.mortgage_wal(settlement).unwrap() - direct).abs() < 1e-11);
    }
    assert!(pool.mortgage_wal(pay.last().unwrap().unwrap()).is_err());
}

#[test]
fn refinancing_limits_and_spread_recovery() {
    let t = terms();
    let pool = MortgagePool::new(t, Cpr(0.04)).unwrap();
    let curve = Curve::flat(t.start, 0.032, DayCountFraction::Act365Fixed).unwrap();
    let disc = curve.view::<f64>();
    let flat = helixrs::Refinancing::default();
    let deterministic = helixrs::Refinancing {
        volatility: 0.,
        margin: 0.012,
        response: 5.,
    };
    let bumped = MortgagePool::new(t, Cpr(0.04 + 5. * (t.wac - 0.032 - 0.012))).unwrap();
    let price = pool
        .mortgage_price_at_oas(&disc, deterministic, 0.)
        .unwrap();
    assert!((price - bumped.mortgage_price_at_oas(&disc, flat, 0.).unwrap()).abs() < 1e-10);
    let stochastic = helixrs::Refinancing {
        volatility: 0.012,
        ..deterministic
    };
    let no_incentive = helixrs::Refinancing {
        margin: 5.,
        ..stochastic
    };
    let base = pool.mortgage_price_at_oas(&disc, flat, 0.).unwrap();
    assert!((pool.mortgage_price_at_oas(&disc, no_incentive, 0.).unwrap() - base).abs() < 1e-9);
    assert!(price < base);
    assert!((pool.mortgage_price_at_oas(&disc, stochastic, 0.).unwrap() - price).abs() > 1e-4);
    for spread in [-0.014, 0., 0.021, 0.12] {
        let quote = pool
            .mortgage_price_at_oas(&disc, stochastic, spread)
            .unwrap();
        assert!((pool.mortgage_oas(&disc, stochastic, quote).unwrap() - spread).abs() < 1e-11);
    }
    assert!(pool.mortgage_oas(&disc, flat, 0.).is_err());
    assert!(
        pool.mortgage_price_at_oas(
            &disc,
            helixrs::Refinancing {
                response: -1.,
                ..flat
            },
            0.
        )
        .is_err()
    );
}

#[test]
fn fixed_oas_risk_matches_discounted_cashflow_moments() {
    let t = terms();
    let pool = MortgagePool::new(t, Psa(125.)).unwrap();
    let curve = Curve::flat(t.start, 0.032, DayCountFraction::Act365Fixed).unwrap();
    let model = helixrs::Refinancing::default();
    let keys = [1., 5., 10.];
    let risk = pool
        .mortgage_oas_risk(&curve.view(), model, 0.006, &keys, 1e-5)
        .unwrap();
    let cf = pool.mortgage_cashflows();
    let mut pv = 0.;
    let mut first = 0.;
    let mut second = 0.;
    for (date, cash) in cf["payment_date"]
        .dates()
        .unwrap()
        .iter()
        .zip(cf["cashflow"].numbers().unwrap())
    {
        let time = DayCountFraction::Act365Fixed.year_fraction(t.start, date.unwrap());
        let value = cash * (-0.038 * time).exp();
        pv += value;
        first += time * value;
        second += time * time * value;
    }
    let duration = risk["duration"].numbers().unwrap();
    let convexity = risk["convexity"].numbers().unwrap();
    assert!((duration[0] - first / pv).abs() < 1e-7);
    assert!((convexity[0] - second / pv).abs() < 1e-4);
    assert!((duration[1..4].iter().sum::<f64>() - duration[0]).abs() < 1e-7);
    assert_eq!(duration[4], 0.);
    assert_eq!(convexity[4], 0.);
}

#[test]
fn clean_quote_on_last_period_uses_due_entitlement_and_february_start() {
    let t = MortgageTerms {
        remaining_months: 2,
        delay_days: 17,
        ..terms()
    };
    let p = MortgagePool::new(t, Cpr(0.)).unwrap();
    // February's cash is still in transit. Only the March instalment belongs
    // to the new holder. March 8 to March 31 counts 23 days plus 17 delayed.
    let settle = d(2026, 3, 8);
    for y in [-0.031_f64, 0., 0.087] {
        let clean = 100. * (1. + t.pass_through / 12.) / (1. + y / 2.).powf(40. / 180.)
            - 100. * t.pass_through * 8. / 360.;
        assert!((p.mortgage_sifma_price(settle, y).unwrap() - clean).abs() < 1e-11);
        assert!((p.mortgage_sifma_yield(settle, clean).unwrap() - y).abs() < 1e-11);
    }
    assert!(p.mortgage_sifma_price(d(2026, 3, 31), 0.).is_err());
    assert!(p.mortgage_price(d(2026, 3, 31), 0.).is_ok());
    assert!(p.mortgage_sifma_price(d(2026, 1, 30), 0.).is_err());
    assert!(p.mortgage_sifma_price(settle, -2.).is_err());
}

#[test]
fn nominal_yields_give_the_same_one_year_growth() {
    use helixrs::instruments::mortgage::{mortgage_bond_equivalent_yield, mortgage_monthly_yield};
    for m in [-0.08, 0., 1e-12, 0.16] {
        let y = mortgage_bond_equivalent_yield(m).unwrap();
        assert!(((1. + m / 12.).powi(12) - (1. + y / 2.).powi(2)).abs() < 1e-14);
        assert!((mortgage_monthly_yield(y).unwrap() - m).abs() < 1e-15);
    }
    assert!(mortgage_monthly_yield(-2.).is_err());
    assert!(mortgage_bond_equivalent_yield(-12.).is_err());
}

#[test]
fn quarterly_psa_compounds_all_three_months() {
    use helixrs::instruments::mortgage::MortgageConventions;
    let t = MortgageTerms {
        remaining_months: 6,
        original_months: 6,
        ..terms()
    };
    let rules = MortgageConventions {
        frequency: helixrs::Frequency::Quarterly,
        ..Default::default()
    };
    let pool = MortgagePool::with_conventions(t, Psa(100.), rules).unwrap();
    let rows = pool.mortgage_cashflows();
    let column = |key: &str| rows[key].numbers().unwrap();
    assert_eq!(rows.len(), 2);
    let scheduled = t.original_balance * t.factor / (2. + t.wac / 4.);
    assert!((column("scheduled_principal")[0] - scheduled).abs() < 1e-8);
    let survive = (0.998_f64 * 0.996 * 0.994).powf(1. / 12.);
    assert!(
        (column("closing_balance")[0] - (t.original_balance * t.factor - scheduled) * survive)
            .abs()
            < 1e-8
    );
    assert_eq!(column("closing_balance")[1], 0.);
}
