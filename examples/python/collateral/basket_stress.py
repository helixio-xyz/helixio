"""Measure how a haircut shock and a fall in bond prices change CVA.

One USD netting set has a constant pre-margin value of 100. Compare two
equally weighted paths on a six-month grid. The first path pairs a bond
sell-off with deteriorating counterparty survival. Inputs are synthetic.

Run from examples/python
    python -m collateral.basket_stress
    cargo run -p helixio-examples --example collateral-basket_stress
"""

import helixio as hlx

# --- 1. Define eligible assets and path order ---
times = [0.5, 1.0]
values = [[100, 100], [100, 100]]
cash = hlx.CollateralAsset("cash", hlx.CollateralPath([1] * 3), [0.02] * 3)
baskets = []
for price, haircut in [(8, 0.25), (10, 0.20)]:
    security = hlx.CollateralPath([10, 10, price], haircuts=[0.2, 0.2, haircut])
    bond = hlx.CollateralAsset(
        "bond", security, [0.01] * 3, limit=0.8, inventory=10,
        lot_size=2, switching_fee=0.001,
    )
    baskets.append(hlx.CollateralBasket([bond, cash], holding_years=0.5))

# --- 2. Audit the stressed ledger ---
# The first five lots cover 80. At closeout those same lots cover 60.
# The extra cash called at the last date falls inside the freeze.
agreement = hlx.MarginAgreement(margin_period=1)
rows = agreement.basket_schedule(times, values[0], baskets[0]).to_dict()
assert rows["call_units"] == [10, 20, 0, 20]
assert rows["portfolio_net"] == [100, 100, 20, 20]
print(f'Opening transfer fee USD {rows["switching_cost"][0]:.2f}')
print(f'Final stressed residual USD {rows["portfolio_net"][-1]:.2f}')

# --- 3. Compare conditional loss with the matched independent loss ---
# No defaults occur before the first observation. In the second interval,
# the stressed path contributes 0.5 × 20 × 0.20 × 0.60 = 1.20 dollars.
profile = agreement.basket_profile(times, values, baskets)
risk = profile.wrong_way_adjustments(
    [1, 1], [[1, 0.8], [1, 1]], [1, 1], [0, 0],
    counterparty_recovery=0.4, own_recovery=0.4,
)
assert abs(risk.cva_change - 0.6) < 1e-12
print(f'Conditional CVA USD {risk.conditional["cva"]:.2f}')
print(f'Independent CVA USD {risk.independent["cva"]:.2f}')
print(f"Additional CVA USD {risk.cva_change:.2f}")
