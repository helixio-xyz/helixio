//! How faster prepayment changes the life of a seasoned mortgage pool — the
//! Rust twin of `examples/python/bonds/mortgage_pool.py`, step for step on the
//! same verbs.
//!
//! What it is: a synthetic USD pool of 15-year fixed-rate loans, already 18
//! months old. Investors receive interest net of fees and two types of
//! principal.
//!
//! Convention: monthly payments arrive 12 calendar days after the due date. At
//! 125 PSA the first projected month is loan month 19. Scenario speeds are
//! fixed independently of market rates. Yield is annual, compounded monthly
//! over ACT/365F to the payment dates. Price is dirty per 100 of unpaid
//! principal.
//!
//! What it shows: reconcile principal, compare three speeds, and recover the
//! quoted yield.
//!
//! Market: synthetic `USD_SOFR_CLOSE` on 2 November 2026 from the shared
//! market in `src/lib.rs`. All pool terms are made up.
//!
//! Run:  cargo run -p helixio-examples --example bonds-mortgage_pool

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Currency;
use helixrs::Result;
use helixrs::instruments::mortgage::{
    MortgagePool, MortgageTerms, Prepayment, mortgage_bond_equivalent_yield, mortgage_monthly_yield,
};
use helixrs::{AnyInstrument, MarketContext};

fn main() -> Result<()> {
    // --- 1. Reconcile the pool ---
    let start = MARKET_DATE;
    let terms = MortgageTerms {
        currency: Currency::USD,
        start,
        original_months: 180,
        remaining_months: 162,
        original_balance: 800_000.0,
        factor: 0.875,
        wac: 0.058,
        pass_through: 0.052,
        delay_days: 12,
    };
    let pool = MortgagePool::new(terms, Prepayment::Psa(125.0))?;
    let flows = pool.mortgage_cashflows();
    let total = |key: &str| flows[key].numbers().unwrap().iter().sum::<f64>();
    let scheduled = total("scheduled_principal");
    let prepaid = total("prepayment");
    assert!((scheduled + prepaid - 700_000.0).abs() < 1e-7);
    assert_eq!(
        flows["closing_balance"].numbers().unwrap().last(),
        Some(&0.0)
    );
    println!(
        "interest {:.6} scheduled {scheduled:.6} prepaid {prepaid:.6}",
        total("interest")
    );
    let payments = flows["cashflow"].numbers().unwrap();
    println!(
        "first {:.6} last {:.6}",
        payments[0],
        payments.last().unwrap()
    );

    // --- 2. Compare principal timing ---
    let slow = pool.mortgage_scenario(Prepayment::Cpr(0.0))?;
    let fast = pool.mortgage_scenario(Prepayment::Cpr(0.20))?;
    let market = MarketContext::new(start)
        .with_recipe_quotes(terms.currency, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let mut previous = f64::INFINITY;
    for p in [&slow, &pool, &fast] {
        let life = p.mortgage_wal(start)?;
        assert!(life < previous);
        previous = life;
        let pv = AnyInstrument::from(p.clone()).npv(&market)?;
        println!("life {life:.6} years, present value {pv:.4}");
    }

    // --- 3. Recover the yield ---
    let price = pool.mortgage_price(start, 0.049)?;
    let rate = pool.mortgage_yield(start, price)?;
    assert!((rate - 0.049).abs() < 1e-11);
    println!("price {price:.6} yield {rate:.6}");

    // --- 4. Recover a spread under rate-dependent prepayment ---
    let curve = helixrs::Curve::flat(start, 0.035, helixrs::DayCountFraction::Act365Fixed)?;
    let model = helixrs::Refinancing {
        volatility: 0.01,
        margin: 0.015,
        response: 5.,
    };
    let target = pool.mortgage_price_at_oas(&curve.view(), model, 0.006)?;
    let spread = pool.mortgage_oas(&curve.view(), model, target)?;
    assert!((spread - 0.006).abs() < 1e-10);
    println!("model price {target:.6} OAS {:.3} bp", spread * 10000.);

    // --- 5. Hold OAS fixed while rates change ---
    let risk = pool.mortgage_oas_risk(&curve.view(), model, spread, &[2., 5., 10.], 0.0001)?;
    let duration = risk["duration"].numbers().unwrap()[0];
    let convexity = risk["convexity"].numbers().unwrap()[0];
    println!("effective duration {duration:.5} convexity {convexity:.4}");

    // --- 6. Observe refinancing burnout ---
    let mix = pool.mortgage_burnout(&curve.view(), model, 0.3, 0.5, Some(spread), None)?;
    println!(
        "mixed price {:.6} slow share after five years {:.6}",
        mix["price"].numbers().unwrap()[0],
        mix["slow_share"].numbers().unwrap()[60]
    );

    // --- 7. Quote a clean price on the bond-equivalent basis ---
    let bey = mortgage_bond_equivalent_yield(rate)?;
    let clean = pool.mortgage_sifma_price(start, bey)?;
    let recovered = pool.mortgage_sifma_yield(start, clean)?;
    assert!((recovered - bey).abs() < 1e-11);
    assert!((mortgage_monthly_yield(recovered)? - rate).abs() < 1e-11);
    println!("clean price {clean:.6} bond-equivalent yield {recovered:.6}");
    Ok(())
}
