"""How faster prepayment changes the life of a seasoned mortgage pool.

What it is
    A synthetic USD pool of 15-year fixed-rate loans, already 18 months old.
    Investors receive interest net of fees and two types of principal.

Convention
    Monthly payments arrive 12 calendar days after the due date. At 125 PSA
    the first projected month is loan month 19. Scenario speeds are fixed
    independently of market rates. Yield is annual, compounded monthly over
    ACT/365F to the payment dates. Price is dirty per 100 of unpaid principal.

What it shows
    Reconcile principal, compare three speeds, and recover the quoted yield.

Market
    Synthetic USD_SOFR_CLOSE on 2 November 2026. All pool terms are made up.

Run (from examples/python)
    python -m bonds.mortgage_pool
    cargo run -p helixio-examples --example bonds-mortgage_pool
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# --- 1. Reconcile the pool ---
pool = hlx.products.mortgage_pool(
    "USD", MARKET_DATE, original_months=180, remaining_months=162,
    original_balance=800_000.0, factor=0.875, wac=0.058,
    pass_through=0.052, delay_days=12, psa=125.0,
)
flows = hlx.bonds.mortgage_cashflows(pool)
scheduled = sum(flows["scheduled_principal"])
prepaid = sum(flows["prepayment"])
assert abs(scheduled + prepaid - 700_000.0) < 1e-7
assert flows["closing_balance"][-1] == 0
print(f"interest {sum(flows['interest']):.6f} scheduled {scheduled:.6f} prepaid {prepaid:.6f}")
print(f"first {flows['cashflow'][0]:.6f} last {flows['cashflow'][-1]:.6f}")

# --- 2. Compare principal timing ---
slow = hlx.products.mortgage_scenario(pool, cpr=0.0)
fast = hlx.products.mortgage_scenario(pool, cpr=0.20)
lives = [hlx.bonds.mortgage_wal(p, MARKET_DATE) for p in (slow, pool, fast)]
assert lives[0] > lives[1] > lives[2]
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
for p, life in zip((slow, pool, fast), lives):
    print(f"life {life:.6f} years, present value {p.npv(market):.4f}")

# --- 3. Recover the yield ---
price = hlx.bonds.mortgage_price(pool, MARKET_DATE, 0.049)
rate = hlx.bonds.mortgage_yield(pool, MARKET_DATE, price)
assert abs(rate - 0.049) < 1e-11
print(f"price {price:.6f} yield {rate:.6f}")

# --- 4. Recover a spread under rate-dependent prepayment ---
curve = hlx.curves.DiscountCurve.flat(MARKET_DATE, 0.035)
model = dict(volatility=0.01, margin=0.015, response=5.0)
target = hlx.bonds.mortgage_price_at_oas(pool, curve, 0.006, **model)
spread = hlx.bonds.mortgage_oas(pool, curve, target, **model)
assert abs(spread - 0.006) < 1e-10
print(f"model price {target:.6f} OAS {spread * 10000:.3f} bp")

# --- 5. Hold OAS fixed while rates change ---
risk = hlx.bonds.mortgage_oas_risk(pool, curve, spread, keys=[2.0, 5.0, 10.0], **model)
print(f"effective duration {risk['duration'][0]:.5f} convexity {risk['convexity'][0]:.4f}")

# --- 6. Observe refinancing burnout ---
mix = hlx.bonds.mortgage_burnout(
    pool, curve, slow_share=0.3, slow_response=0.5, spread=spread, **model
)
print(f"mixed price {mix['price'][0]:.6f} slow share after five years {mix['slow_share'][60]:.6f}")

# --- 7. Quote a clean price on the bond-equivalent basis ---
bey = hlx.bonds.mortgage_bond_equivalent_yield(rate)
clean = hlx.bonds.mortgage_sifma_price(pool, MARKET_DATE, bey)
recovered = hlx.bonds.mortgage_sifma_yield(pool, MARKET_DATE, clean)
assert abs(recovered - bey) < 1e-11
assert abs(hlx.bonds.mortgage_monthly_yield(recovered) - rate) < 1e-11
print(f"clean price {clean:.6f} bond-equivalent yield {recovered:.6f}")
