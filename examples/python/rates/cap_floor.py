"""Caps and floors on SOFR and EURIBOR at the 2 November 2026 close, in six steps.

What it is
    A cap is a strip of call options on a floating rate, one per coupon
    period (each a "caplet"): a borrower paying floating buys one so that no
    period costs more than the strike. A floor is the strip of puts (each a
    "floorlet"): an investor receiving floating buys one so that no period
    pays less. Each caplet pays N x tau x max(rate - K, 0) at its period end.

Convention
    USD caps today are written on compounded SOFR: each quarter compounds the
    daily prints, so a caplet is only known when its period ends (an option
    on a backward-looking rate). A term index such as EURIBOR 3M fixes two
    TARGET days before the period starts, so its caplet is known in advance.
    Cap vols are quoted as normal (basis-point) vols by option expiry and
    priced with the Bachelier formula on each caplet's forward.

What it shows
    1. a USD market marked from the close, carrying a normal cap vol surface;
    2. a five-year cap and floor on compounded SOFR, both worth something;
    3. cap less floor is the swap on the same quarters: linear in the strike,
       and the strike where cap = floor is that swap's par rate;
    4. a higher strike lowers the cap and raises the floor;
    5. more vol raises cap and floor by the same amount, leaving parity alone;
    6. a EURIBOR 3M cap and floor, on the term index's own quarters.

Market
    `USD_SOFR_CLOSE` and `EUR_CLOSE` (made-up par closes) from the shared
    `market` module. The cap vol grids below are made-up data for
    illustration, not a market record; so are the trade terms.

Run (from examples/python)
    python -m rates.cap_floor
    cargo run -p helixio-examples --example rates-cap_floor
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: normal cap vols by
# option expiry (years) on a quarterly index, one row per expiry.
CAP_EXPIRIES = [0.5, 1.0, 2.0, 5.0, 10.0]
USD_CAP_VOLS = [[0.0098], [0.0104], [0.0109], [0.0112], [0.0106]]
EUR_CAP_VOLS = [[0.0071], [0.0078], [0.0084], [0.0088], [0.0085]]

NOTIONAL = 50e6
START, END = dt.date(2026, 11, 4), dt.date(2031, 11, 4)  # spot to five years


def surface(rows):
    """A normal cap vol surface on the quarterly index tenor (0.25 years)."""
    return hlx.vols.RateVolSurface(CAP_EXPIRIES, [0.25], rows, hlx.vols.VolConvention.Normal)


def sofr_strip(strike, kind):
    """A five-year strip on compounded SOFR, one option per quarter."""
    return hlx.products.interest_rate_cap_floor(
        "USD-SOFR", START, END, notional=NOTIONAL, strike=strike, kind=kind, frequency=hlx.dates.Frequency.Quarterly
    )


# --- 1. Mark the market and pin the cap vols ----------------------------------
# The USD recipe builds the SOFR curve, which both projects each quarter's
# compounded rate and discounts the payoff. The cap surface is pinned under
# the currency; a cap or floor on any USD index reads it at each caplet's
# expiry. Swaption vols would sit beside it under the same currency: the two
# are different markets and a desk marks them separately.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_cap_vols("USD", surface(USD_CAP_VOLS))
)
print("2Y caplet vol:", f"{market.cap_vols('USD').vol(2.0, 0.25) * 1e4:.1f}bp")

# --- 2. A five-year cap and floor on SOFR ---------------------------------------
# Struck at 3.75%, around where the curve's quarterly forwards sit, so both
# carry intrinsic value in some quarters and time value in all. An option
# can only add to its holder's position, so both are worth more than nothing.
STRIKE = 0.0375
cap = sofr_strip(STRIKE, hlx.products.CapFloorKind.Cap).npv(market)
floor = sofr_strip(STRIKE, hlx.products.CapFloorKind.Floor).npv(market)
print(f"cap {STRIKE:.2%}   {cap:,.2f}")
print(f"floor {STRIKE:.2%} {floor:,.2f}")
assert cap > 0.0 and floor > 0.0


# --- 3. Cap less floor is a swap ---------------------------------------------------
# Long a caplet and short a floorlet at the same strike pays rate - K in every
# state: a receive-floating, pay-K swaplet. So cap - floor is linear in K,
# its slope the strip's annuity (N x sum tau x DF): equal steps in strike
# move it by equal amounts. The strike that zeros it is the par rate of the
# quarterly swap on those coupons: the at-the-money strike of the cap.
def gap(strike):
    return sofr_strip(strike, hlx.products.CapFloorKind.Cap).npv(market) - sofr_strip(strike, hlx.products.CapFloorKind.Floor).npv(market)


low, mid, high = gap(STRIKE - 0.0050), gap(STRIKE), gap(STRIKE + 0.0050)
annuity = (low - high) / 0.0100
atm = STRIKE + mid / annuity
print(f"cap - floor at -50bp/0/+50bp: {low:,.2f} / {mid:,.2f} / {high:,.2f}")
print(f"annuity per unit of rate {annuity:,.2f}; at-the-money strike {atm:.5%}")
assert abs((mid - low) - (high - mid)) < 1e-6, "linear in the strike"
assert abs(gap(atm)) < 1e-6, "cap = floor at the swap's par rate"

# --- 4. The strike ladder ----------------------------------------------------------
# Raising the strike takes payoff away from every caplet and gives it to every
# floorlet, so the cap's value falls and the floor's rises.
strikes = [0.0300, 0.0350, 0.0400, 0.0450]
caps = [sofr_strip(k, hlx.products.CapFloorKind.Cap).npv(market) for k in strikes]
floors = [sofr_strip(k, hlx.products.CapFloorKind.Floor).npv(market) for k in strikes]
for k, c, f in zip(strikes, caps, floors):
    print(f"  K {k:.2%}  cap {c:>14,.2f}  floor {f:>14,.2f}")
assert all(a > b for a, b in zip(caps, caps[1:])), "a higher strike lowers the cap"
assert all(a < b for a, b in zip(floors, floors[1:])), "a higher strike raises the floor"

# --- 5. Vega, and parity under it ------------------------------------------------
# One basis point more normal vol at every expiry makes every caplet and every
# floorlet worth more: vol is the only thing an option buyer is long. A
# caplet and floorlet at one strike have the same vega (their difference is a
# swaplet, which has none), so the cap and the floor gain the same amount and
# cap - floor does not move.
bumped = market.with_cap_vols("USD", surface([[v + 0.0001 for v in row] for row in USD_CAP_VOLS]))
cap_vega = sofr_strip(STRIKE, hlx.products.CapFloorKind.Cap).npv(bumped) - cap
floor_vega = sofr_strip(STRIKE, hlx.products.CapFloorKind.Floor).npv(bumped) - floor
print(f"+1bp vol: cap {cap_vega:,.2f}  floor {floor_vega:,.2f}")
assert cap_vega > 0.0 and floor_vega > 0.0
assert abs(cap_vega - floor_vega) < 1e-6, "same vega, so parity is vol-free"

# --- 6. A EURIBOR 3M cap and floor ----------------------------------------------
# A term index generates the strip on its own tenor, so no frequency is
# given: each quarter fixes two TARGET days before it starts and pays at its
# end. The first caplet fixes today and is projected off the curve until the
# fixing is published. The same parity holds on the EUR market and its own
# cap surface.
eur = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_cap_vols("EUR", surface(EUR_CAP_VOLS))
)


def euribor(strike, kind):
    # The whole strip, first caplet included, so that a cap less a floor is
    # the swap; left unstated, a term cap drops it, as the market quotes one.
    return hlx.products.interest_rate_cap_floor(
        "EUR-EURIBOR-3M", START, dt.date(2029, 11, 5), notional=NOTIONAL, strike=strike, kind=kind, first_caplet_excluded=False
    ).npv(eur)


e_cap, e_floor = euribor(0.0250, hlx.products.CapFloorKind.Cap), euribor(0.0250, hlx.products.CapFloorKind.Floor)
e_low, e_high = euribor(0.0200, hlx.products.CapFloorKind.Cap) - euribor(0.0200, hlx.products.CapFloorKind.Floor), euribor(0.0300, hlx.products.CapFloorKind.Cap) - euribor(0.0300, hlx.products.CapFloorKind.Floor)
print(f"EURIBOR 3M three-year at 2.50%: cap {e_cap:,.2f}  floor {e_floor:,.2f}")
assert e_cap > 0.0 and e_floor > 0.0
assert abs(((e_cap - e_floor) - e_low) - (e_high - (e_cap - e_floor))) < 1e-6, "linear in the strike"
