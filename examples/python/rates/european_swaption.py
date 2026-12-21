"""A 1Y5Y SOFR European swaption at the 2 November 2026 close, in six steps.

What it is
    A European swaption is the right, on one expiry date, to enter a swap at a
    fixed rate agreed today. A payer swaption is the right to pay fixed (a
    call on the swap rate: worth most when rates rise); a receiver swaption
    is the right to receive fixed (a put on the swap rate). A "1Y5Y" expires
    in one year into a swap that then runs five years.

Convention
    USD swaptions are now written on SOFR OIS: at expiry the holder enters
    the USD-SOFR-OIS swap (annual fixed on Act/360 against compounded SOFR)
    starting two New York business days later. The market quotes normal
    (basis-point) vols on an expiry x tenor grid and prices with Bachelier
    on the forward swap rate, times the forward annuity. Settlement is
    physical unless the trade says cash (par-yield annuity).

What it shows
    1. a USD market marked from the close, carrying a normal swaption grid;
    2. the forward swap rate, and at the money a payer and a receiver cost
       the same;
    3. put-call parity: payer - receiver is the forward swap, at any strike;
    4. a higher strike cheapens the payer; more vol raises both sides by the
       same amount;
    5. the implied vol of the option's own premium reprices it on a flat
       surface;
    6. the same option under Hull-White, and cash-settled.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    swaption vol grid and the Hull-White parameters below are made-up data
    for illustration, not a market record; so are the trade terms.

Run (from examples/python)
    python -m rates.european_swaption
    cargo run -p helixio-examples --example rates-european_swaption
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: normal swaption vols,
# one row per option expiry (years), one column per swap tenor (years).
EXPIRIES = [0.5, 1.0, 2.0, 5.0]
TENORS = [2.0, 5.0, 10.0]
VOLS = [
    [0.0102, 0.0098, 0.0093],
    [0.0106, 0.0101, 0.0095],
    [0.0108, 0.0103, 0.0097],
    [0.0104, 0.0100, 0.0094],
]
# Hull-White one-factor parameters: mean reversion and short-rate vol.
HW_MEAN_REVERSION, HW_SIGMA = 0.03, 0.0095

NOTIONAL = 30e6
EXPIRY = dt.date(2027, 11, 2)  # one year from the close


def grid(rows):
    return hlx.vols.RateVolSurface(EXPIRIES, TENORS, rows, hlx.vols.VolConvention.Normal)


def forward_swap(rate, side):
    """The 1Y5Y SOFR swap the option delivers, at `rate`."""
    return (
        hlx.templates.get("USD-SOFR-OIS")
        .swap(MARKET_DATE)
        .with_maturity("1Y5Y")
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()
    )


def swaption(strike, kind, engine=hlx.products.SwaptionEngine.Surface, settlement=hlx.products.SwaptionSettlement.Physical):
    """A European `kind` swaption into the 1Y5Y swap struck at `strike`."""
    return hlx.products.european_swaption(
        forward_swap(strike, kind), EXPIRY, strike=strike, side=kind,
        engine=engine, settlement=settlement,
    )


# --- 1. Mark the market and pin the swaption vols ------------------------------
# The SOFR curve both projects and discounts. The vol grid is pinned under the
# currency; a swaption reads it at its own expiry and its underlying's tenor.
# Normal vols are in rate units: 0.0101 is 101bp a year, the standard deviation
# of the swap rate's annual move. The Hull-White model sits beside it for the
# step that prices under a model rather than off the grid.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_swaption_vols("USD", grid(VOLS))
    .with_hull_white("USD", HW_MEAN_REVERSION, HW_SIGMA)
)
print(f"1Y x 5Y grid vol {market.swaption_vols('USD').vol(1.0, 5.0) * 1e4:.1f}bp")

# --- 2. The forward, and the at-the-money straddle ------------------------------
# The forward swap rate is the par rate of the swap the option delivers. Struck
# there, the payer and the receiver are the same distance from the money, and
# under the Bachelier formula (symmetric in the rate) they cost the same: the
# pair is the ATM straddle a desk quotes in premium.
forward = forward_swap(0.0, hlx.products.Side.Payer).par_rate(market)
payer = swaption(forward, hlx.products.Side.Payer).npv(market)
receiver = swaption(forward, hlx.products.Side.Receiver).npv(market)
dates = dict(forward_swap(forward, hlx.products.Side.Payer).contract_dates())
print(f"forward {forward:.5%}; swap {dates['effective']} to {dates['termination']}")
print(f"ATM payer {payer:,.2f}   ATM receiver {receiver:,.2f}")
assert abs(forward_swap(forward, hlx.products.Side.Payer).npv(market)) < 1e-6, "the forward swap at par is worth nothing"
assert abs(payer - receiver) < 1e-6 and payer > 0.0


# --- 3. Put-call parity -----------------------------------------------------------
# Long a payer and short a receiver at one strike exercises one way or the
# other in every state, so together they are the forward payer swap at that
# strike. That holds whatever the vol: it is a statement about payoffs.
def parity(strike):
    gap = swaption(strike, hlx.products.Side.Payer).npv(market) - swaption(strike, hlx.products.Side.Receiver).npv(market)
    return gap, forward_swap(strike, hlx.products.Side.Payer).npv(market)


for strike in (0.0325, 0.0425):
    gap, swap = parity(strike)
    print(f"K {strike:.2%}: payer - receiver {gap:,.2f}   forward swap {swap:,.2f}")
    assert abs(gap - swap) < 1e-6, "payer - receiver = forward swap"

# --- 4. Strike and vol ------------------------------------------------------------
# A higher strike means paying more fixed on exercise: the payer cheapens and
# the receiver gains. One basis point more vol everywhere makes both rights
# worth more, by the same amount (the difference is a swap, which has no vega).
ladder = [swaption(forward + s, hlx.products.Side.Payer).npv(market) for s in (-0.0050, 0.0, 0.0050)]
bumped = market.with_swaption_vols("USD", grid([[v + 0.0001 for v in row] for row in VOLS]))
payer_vega = swaption(forward, hlx.products.Side.Payer).npv(bumped) - payer
receiver_vega = swaption(forward, hlx.products.Side.Receiver).npv(bumped) - receiver
print("payer at ATM -50bp / ATM / +50bp:", [f"{v:,.0f}" for v in ladder])
print(f"+1bp vol: payer {payer_vega:,.2f}  receiver {receiver_vega:,.2f}")
assert ladder[0] > ladder[1] > ladder[2], "a higher strike cheapens the payer"
assert payer_vega > 0.0 and abs(payer_vega - receiver_vega) < 1e-6

# --- 5. The implied vol of a premium ---------------------------------------------
# Brokers quote premium; desks think in vol. The implied vol is the one flat
# normal vol at which the formula gives back the premium. Pin a flat grid at
# that vol and the option reprices to the same premium: the round trip a
# desk uses to read any quoted premium as a vol.
implied = swaption(forward, hlx.products.Side.Payer).implied_vol(market, payer)
flat = market.with_swaption_vols("USD", grid([[implied] * len(TENORS) for _ in EXPIRIES]))
print(f"implied normal vol {implied * 1e4:.2f}bp")
assert abs(swaption(forward, hlx.products.Side.Payer).npv(flat) - payer) < 1e-4, "the implied vol reprices"

# --- 6. Under Hull-White, and cash-settled --------------------------------------
# Hull-White prices the same contract from a short-rate model (exactly, by
# Jamshidian's decomposition) instead of off the quoted grid; the number moves
# with the model's parameters, but parity, a statement about payoffs, holds
# under the model too. A cash-settled swaption pays the swap's value at a
# par-yield annuity instead of delivering the swap: a different payoff, so a
# different (here close) price.
hw_gap = swaption(0.0425, hlx.products.Side.Payer, engine=hlx.products.SwaptionEngine.HullWhite).npv(market) - swaption(
    0.0425, hlx.products.Side.Receiver, engine=hlx.products.SwaptionEngine.HullWhite
).npv(market)
cash = swaption(forward, hlx.products.Side.Payer, settlement=hlx.products.SwaptionSettlement.Cash).npv(market)
print(f"Hull-White ATM payer {swaption(forward, hlx.products.Side.Payer, engine=hlx.products.SwaptionEngine.HullWhite).npv(market):,.2f}")
print(f"cash-settled ATM payer {cash:,.2f}")
assert abs(hw_gap - forward_swap(0.0425, hlx.products.Side.Payer).npv(market)) < 1e-6, "parity under the model"
assert cash > 0.0
