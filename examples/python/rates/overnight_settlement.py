"""How a SOFR swap's floating coupon settles at the 2 November 2026 close: margin and rounding.

What it is
    An overnight indexed swap's floating coupon pays SOFR compounded daily over
    the period. Two contract terms change the rate that is finally paid. A
    margin (a spread over SOFR) can be added once to the compounded rate or
    added to every daily rate and compounded with it. And the final rate is
    often rounded to a stated number of decimal places before the amount is
    worked out. Both are small, both are in the confirmation, and a booking
    that gets either wrong pays the wrong cash.

Convention
    USD-SOFR-OIS: annual payments on Act/360, two business days after the
    period ends; an 18-month swap has a six-month first period. Rates are
    decimals: a margin of 0.0025 is 25bp, and a rounding precision of 5 keeps
    five decimal places of the decimal rate, a grid of 0.1bp. "Simple" margin
    (the default) settles at the compounded SOFR rate plus the margin;
    "daily" margin compounds SOFR plus the margin day by day. Rounding is
    applied last, to the rate including the margin.

What it shows
    1. a USD market marked from the close;
    2. the compounded rate with no margin: it is the rate that settles;
    3. a margin added after compounding: the rate moves by exactly the margin
       and the value by the margin times the leg's annuity;
    4. the same margin compounded daily: it earns interest on itself, so the
       effective margin is larger and grows with the period;
    5. rounding the settlement rate: it moves by at most half the grid, and
       the amount paid is the rounded rate on the notional.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The trade terms below are made up for illustration.

Run (from examples/python)
    python -m rates.overnight_settlement
    cargo run -p helixio-examples --example rates-overnight_settlement
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up terms: an 18-month payer swap on 40 million at 3.80% fixed, its
# floating leg carrying a 25bp margin.
NOTIONAL, FIXED_RATE, MARGIN = 40e6, 0.038, 0.0025

# --- 1. Mark the USD market ----------------------------------------------------
# One SOFR curve from the close both projects the overnight rates still to be
# published and discounts the dollar payments.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
print("market holds:", market.contents())
assert ("projection", "USD-SOFR") in market.contents()
draft = (
    hlx.templates.get("USD-SOFR-OIS")
    .swap(MARKET_DATE)
    .with_maturity("18M")
    .with_notional(NOTIONAL)
    .with_fixed_rate(FIXED_RATE)
    .with_side(hlx.products.Side.Payer)
)


def settled(swap):
    """The floating leg's rates and cash, one entry per coupon: the rate before
    rounding, the margin's effect on it, the rate that settles, the amount."""
    floating = swap.legs()[1]
    rates = floating.overnight_rates(market).to_dict()
    cash = floating.cashflow_records(market).to_dict()
    return rates["raw_rate"], rates["effective_spread"], rates["settlement_rate"], cash


# --- 2. The compounded rate with no margin -------------------------------------
# With no margin and no rounding, the rate that settles is SOFR compounded
# over the period, nothing else. The payer pays 3.80% fixed against it; the
# annuity is what one unit of rate on the floating leg is worth, the notional
# times each period's year fraction and discount factor.
plain = draft.build()
print(plain.legs()[1].overnight_rates(market))
flat, no_spread, flat_settled, cash = settled(plain)
annuity = sum(NOTIONAL * tau * df for tau, df in zip(cash["year_fraction"], cash["discount_factor"]))
print(f"plain swap {plain.npv(market):,.2f}; floating annuity {annuity:,.2f}")
assert no_spread == [0.0, 0.0] and flat_settled == flat, "no margin: the compounded rate settles"

# --- 3. A margin added after compounding ---------------------------------------
# The simple margin is added once to the compounded rate, so each coupon
# settles exactly 25bp higher. The floating receiver gains the margin on the
# annuity, to the cent.
simple = draft.with_spread(MARGIN).build()
raw, effective, simple_settled, _ = settled(simple)
gain = simple.npv(market) - plain.npv(market)
print(f"simple margin: settles at {[f'{r:.6%}' for r in simple_settled]}; worth {gain:,.2f} more")
assert all(abs(s - (f + MARGIN)) < 1e-12 for s, f in zip(simple_settled, flat))
assert all(abs(e - MARGIN) < 1e-12 for e in effective), "the effective margin is the stated one"
assert abs(gain - MARGIN * annuity) < 1e-6, "value moves by margin x annuity"

# --- 4. The same margin compounded daily ---------------------------------------
# Compounded daily, SOFR plus 25bp grows day on day, so the margin earns
# interest on itself and on SOFR's interest. The effective margin comes out
# above 25bp, more so over the one-year period than over the six-month one.
# The floating receiver is better off than under the simple rule.
daily = draft.with_spread(MARGIN).with_spread_compounding(hlx.legs.OvernightSpreadCompounding.Daily).build()
print(daily.legs()[1].overnight_rates(market))
_, daily_effective, daily_settled, _ = settled(daily)
extra = daily.npv(market) - simple.npv(market)
print(f"daily margin: effective {[f'{e * 1e4:.4f}bp' for e in daily_effective]}; worth {extra:,.2f} more than simple")
assert all(e > MARGIN for e in daily_effective), "the margin earns interest"
assert daily_effective[1] > daily_effective[0], "more so over the longer period"
assert all(abs(s - (f + e)) < 1e-12 for s, f, e in zip(daily_settled, flat, daily_effective))
assert extra > 0.0
assert draft.with_spread(MARGIN).with_spread_compounding(hlx.legs.OvernightSpreadCompounding.Simple).build().npv(market) == simple.npv(market)

# --- 5. Rounding the settlement rate -------------------------------------------
# Rounding to five decimal places snaps the rate to a 0.1bp grid, so it moves
# by at most half of that, 0.05bp; to four places, by at most 0.5bp. The
# amount paid is then the rounded rate on the notional for the period, and the
# value moves by no more than half the grid on the annuity.
for precision in (5, 4):
    rounded = draft.with_spread(MARGIN).with_rounding_precision(precision).build()
    before, _, after, paid = settled(rounded)
    half_grid = 0.5 * 10.0**-precision
    moved = rounded.npv(market) - simple.npv(market)
    print(f"{precision} places: {[f'{r:.8f}' for r in before]} settles at {[f'{r:.5f}' for r in after]}; value moves {moved:,.2f}")
    assert before == raw, "rounding leaves the rate before it alone"
    assert all(abs(a - b) <= half_grid + 1e-12 for a, b in zip(after, before))
    assert all(abs(a * 10.0**precision - round(a * 10.0**precision)) < 1e-6 for a in after), "on the grid"
    assert all(
        abs(amount - NOTIONAL * rate * tau) < 1e-6
        for amount, rate, tau in zip(paid["amount"], after, paid["year_fraction"])
    ), "the rounded rate is what is paid"
    assert abs(moved) <= half_grid * annuity + 1e-6
assert draft.with_spread(MARGIN).with_rounding_precision(None).build().npv(market) == simple.npv(market)
