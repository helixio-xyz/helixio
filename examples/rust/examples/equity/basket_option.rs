//! European options on two synthetic USD prices, one Act/365F year.
//! All names fix and cash settle together at expiry. FX quotes use the same
//! named spot store in USD per foreign unit and the foreign rate as yield.
//! No implicit FX conversion. Settlement reads EQ-<name> prints after expiry.
//! Run with cargo run -p helixio-examples --example equity-basket_option.
use helixrs::{
    AnyInstrument, BasketAsset, BasketOption, BasketPayoff as P, CollateralSpec, Currency, Curve,
    MarketContext, OptionKind, PiecewiseDiscount,
};
use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- 1. Build the USD market ---
    let today = "2026-01-01".parse()?;
    let expiry = "2027-01-01".parse()?;
    let usd: Currency = "USD".parse()?;
    let curve = PiecewiseDiscount::from_discount_factors(today, &[(expiry, 1.)])?;
    let market = MarketContext::new(today)
        .with_discount(
            CollateralSpec::Currency(usd),
            Arc::new(Curve::Piecewise(curve)),
        )
        .with_equity_spot("A", 100.)?
        .with_equity_spot("B", 95.)?;
    let asset = |name: &str, volatility| BasketAsset {
        name: name.into(),
        currency: usd,
        weight: 1.,
        volatility,
        yield_rate: 0.,
    };

    // --- 2. Price the six calls in dollars ---
    // The correlation call pays (B - 97)+ if A > 100.
    for (label, payoff, strike) in [
        ("basket", P::Basket, 195.),
        ("best_of", P::BestOf, 100.),
        ("worst_of", P::WorstOf, 100.),
        ("spread", P::Spread, 5.),
        ("exchange", P::Exchange, 0.),
        ("correlation", P::Correlation(100.), 97.),
    ] {
        let option = BasketOption::new(
            helixrs::BasketTerms {
                currency: usd,
                expiry,
                kind: OptionKind::Call,
                strike,
                payoff,
            },
            vec![asset("A", 0.2), asset("B", 0.3)],
            &[vec![1., 0.4], vec![0.4, 1.]],
        )?;
        println!("{label} {:.6}", AnyInstrument::from(option).npv(&market)?);
    }
    Ok(())
}
