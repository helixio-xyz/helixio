//! Differentiate a discounted cash flow with respect to its rate and amount.
//!
//! What it is
//!     A custom formula for one fixed payment discounted continuously.
//! Convention
//!     Inputs are the decimal annual rate followed by the USD cash amount.
//!     The rate slope is per unit rate. Multiply by 0.0001 for a first-order
//!     estimate of the price move for one basis point.
//! What it shows
//!     1. Price and first derivatives.
//!     2. Rate curvature and mixed rate and amount sensitivity.
//! Market
//!     Synthetic inputs only. The payment is two years away at a 3% rate.
//!
//! Run from examples/python with python -m workflows.qad_cash_flow
//! Rust twin runs with cargo run -p helixio-examples --example workflows-qad_cash_flow
use helixrs::qad::{DerivativeError, Real, hessian, pullback};

fn price<R: Real<Value = f64> + Copy>(x: &[R]) -> R {
    x[1] * (x[0] * -2.).exponential()
}

fn value_and_gradient(x: &[f64]) -> Result<(f64, Vec<f64>), DerivativeError> {
    let (values, gradient) = pullback(x, 1, &[1.], |a| vec![price(a)])?;
    Ok((values[0], gradient))
}

fn main() -> Result<(), DerivativeError> {
    // --- 1. Price and first derivatives ---
    let x = [0.03, 100.0];
    let (value, slope) = value_and_gradient(&x)?;
    let discount = (-2. * x[0]).exp();
    assert!((value - 100. * discount).abs() < 1e-12);
    assert!((slope[0] + 2. * value).abs() < 1e-12);
    assert!((slope[1] - discount).abs() < 1e-12);
    println!(
        "USD {value:.8} rate slope {:.8} amount slope {:.8}",
        slope[0], slope[1]
    );

    // --- 2. Rate curvature and mixed rate and amount sensitivity ---
    let result = hessian(&x, price)?;
    let h = result.second.entries();
    assert!((h[0] - 4. * value).abs() < 1e-12);
    assert!((h[1] + 2. * discount).abs() < 1e-12);
    assert_eq!(h[1], h[2]);
    assert_eq!(h[3], 0.);
    println!("rate curvature {:.8} mixed {:.8}", h[0], h[1]);
    Ok(())
}
