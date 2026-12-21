"""Differentiate a discounted cash flow with respect to its rate and amount.

What it is
    A custom formula for one fixed payment discounted continuously.
Convention
    Inputs are the decimal annual rate followed by the USD cash amount.
    The rate slope is per unit rate. Multiply by 0.0001 for a first-order
    estimate of the price move for one basis point.
What it shows
    1. Price and first derivatives.
    2. Rate curvature and mixed rate and amount sensitivity.
Market
    Synthetic inputs only. The payment is two years away at a 3% rate.

Run from examples/python with python -m workflows.qad_cash_flow
Rust twin runs with cargo run -p helixio-examples --example workflows-qad_cash_flow
"""

import math

import helixio as hlx


def price(inputs):
    rate, cash = inputs
    return cash * hlx.qad.exponential(-2 * rate)


# --- 1. Price and first derivatives ---
x = [0.03, 100.0]
value, slope = hlx.qad.value_and_gradient(price, x)
discount = math.exp(-2 * x[0])
assert abs(value - 100 * discount) < 1e-12
assert abs(slope[0] + 2 * value) < 1e-12
assert abs(slope[1] - discount) < 1e-12
print(f"USD {value:.8f} rate slope {slope[0]:.8f} amount slope {slope[1]:.8f}")

# --- 2. Rate curvature and mixed rate and amount sensitivity ---
h = hlx.qad.hessian(price, x)
assert abs(h[0][0] - 4 * value) < 1e-12
assert abs(h[0][1] + 2 * discount) < 1e-12
assert h[0][1] == h[1][0] and h[1][1] == 0
print(f"rate curvature {h[0][0]:.8f} mixed {h[0][1]:.8f}")
