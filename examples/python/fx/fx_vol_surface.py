"""The EUR/USD vol surface at the 2 November 2026 close: smiles, deltas, strikes.

What it is
    An FX vol surface holds one smile per expiry for a currency pair. A desk
    marks it from the three quotes the interbank market makes per expiry and
    every FX option on the pair reads its vol from it: at its expiry, at its
    strike.

Convention
    FX smiles are quoted in delta, not strike: ATM (the delta-neutral
    straddle), the 25-delta risk reversal RR (25C vol less 25P vol) and the
    25-delta butterfly BF (here the simple "smile" butterfly: the wings'
    average over ATM). So 25P = ATM + BF - RR/2 and 25C = ATM + BF + RR/2.
    Which delta is meant is part of the convention: EUR/USD trades spot delta,
    premium unadjusted, so a 25-delta call is the call whose spot delta (the
    forward delta N(d1) times the euro discount factor to delivery) is 0.25.
    Time is ACT/365 fixed. Between expiries each quote's vol is interpolated
    in total variance (vol^2 x t); within an expiry the vol is linear in
    log-moneyness between the node strikes and flat beyond the wings.

What it shows
    1. one surface from four expiries' quotes, pinned on a market beside the
       rates and the spot;
    2. each smile read back as three node vols, and what RR and BF mean;
    3. each node placed on the strike axis from the market's own forward and
       euro discount factor, and the vols read back there;
    4. between node strikes the smile is linear in log-moneyness, beyond the
       wings it is flat;
    5. between expiries each quote is linear in total variance;
    6. the delta behind a strike: forward delta against spot delta;
    7. scenarios move the smile the way it is quoted: RR and BF in vol
       points, ATM left where it is.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS` (made-up
    spots) from the shared `market` module. The vol quotes below are made-up
    data for illustration, not a market record.

Run (from examples/python)
    python -m fx.fx_vol_surface
    cargo run -p helixio-examples --example fx-fx_vol_surface
"""

import datetime as dt
import math

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: (expiry, ATM vol,
# 25-delta risk reversal, 25-delta butterfly) at one, three, six and twelve
# months. Euro puts over calls (RR < 0), wings over ATM (BF > 0).
QUOTES = [
    (dt.date(2026, 12, 2), 0.0690, -0.0040, 0.0015),
    (dt.date(2027, 2, 2), 0.0715, -0.0050, 0.0018),
    (dt.date(2027, 5, 3), 0.0740, -0.0062, 0.0021),
    (dt.date(2027, 11, 2), 0.0765, -0.0072, 0.0025),
]
THREE_MONTH, DELIVERY = QUOTES[1][0], dt.date(2027, 2, 4)

# --- 1. Build the surface and pin it -------------------------------------------
# The surface takes the quotes as the market makes them, with the delta
# convention they were made in and the day count options count their life on.
# A market holds one surface per pair; an option on the pair reads it there.
surface = hlx.vols.FxVolSurface("EUR", "USD", MARKET_DATE, QUOTES, hlx.vols.DeltaConvention.Spot, hlx.dates.DayCountFraction.Act365Fixed)
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
    .with_fx_vols(surface)
)
pinned = market.fx_vols("EUR", "USD")
print(f"{len(pinned.expiries())} expiries on {pinned.day_count()}")
assert pinned.expiries() == [q[0] for q in QUOTES]

# --- 2. Each smile as three node vols ------------------------------------------
# The risk reversal is the call wing less the put wing; the butterfly lifts
# both wings above ATM. Here the put wing is the highest vol: the market pays
# more for protection against a falling euro.
for expiry, atm, rr, bf in QUOTES:
    smile = surface.smile(expiry)
    put, at_the_money, call = smile.vols()
    print(f"{expiry}  " + "  ".join(f"{q} {v:.4%}" for q, v in zip(smile.quotes(), smile.vols())))
    assert smile.quotes() == ["25P", "ATM", "25C"]
    assert abs(put - (atm + bf - rr / 2.0)) < 1e-15 and at_the_money == atm
    assert abs((call - put) - rr) < 1e-15

# --- 3. The nodes on the strike axis -------------------------------------------
# A quote names an option, not a strike. To place it, a desk needs the
# forward to delivery and the euro discount factor (what turns forward delta
# into spot delta), both off the market. The ATM node sits at the
# delta-neutral strike F x exp(vol^2 t / 2); each wing where an option of its
# kind has spot delta 0.25 at the wing's own vol. Read at those strikes the
# surface gives back the node vols, and a trade labelled 25-delta resolves on
# the smile to the same strike.
p_eur = market.discount_factor("EUR", DELIVERY)
forward = market.fx_rate_today("EUR", "USD") * p_eur / market.discount_factor("USD", DELIVERY)
tau = (THREE_MONTH - MARKET_DATE).days / 365.0
put_vol, atm_vol, call_vol = surface.smile(THREE_MONTH).vols()
strikes = [
    hlx.vols.strike_from_delta(-0.25, forward, put_vol, tau, p_eur, hlx.vols.DeltaConvention.Spot),
    hlx.vols.atm_delta_neutral_strike(forward, atm_vol, tau, hlx.vols.DeltaConvention.Spot),
    hlx.vols.strike_from_delta(0.25, forward, call_vol, tau, p_eur, hlx.vols.DeltaConvention.Spot),
]
for quote, strike, vol in zip(("25P", "ATM", "25C"), strikes, (put_vol, atm_vol, call_vol)):
    read = surface.vol_at_strike(THREE_MONTH, strike, forward, p_eur)
    print(f"3M {quote}: strike {strike:.6f}  vol {read:.4%}")
    assert abs(read - vol) < 1e-14
assert strikes[0] < forward < strikes[1] < strikes[2]
assert abs(strikes[1] - forward * math.exp(0.5 * atm_vol**2 * tau)) < 1e-12
assert abs(surface.strike_at_delta(THREE_MONTH, 0.25, forward, p_eur) - strikes[2]) < 1e-9

# --- 4. Between the nodes and beyond the wings ---------------------------------
# Between two node strikes the vol is linear in log(K / F); past the outer
# nodes it is held at the wing's vol, so a deep out-of-the-money option is
# not priced off an extrapolated smile.
mid = math.sqrt(strikes[0] * strikes[1])  # halfway in log-moneyness
between = surface.vol_at_strike(THREE_MONTH, mid, forward, p_eur)
far_put = surface.vol_at_strike(THREE_MONTH, 0.95 * strikes[0], forward, p_eur)
far_call = surface.vol_at_strike(THREE_MONTH, 1.05 * strikes[2], forward, p_eur)
print(f"halfway 25P-ATM {between:.4%}; beyond the wings {far_put:.4%} / {far_call:.4%}")
weight = math.log(mid / strikes[0]) / math.log(strikes[1] / strikes[0])
assert abs(between - (put_vol + (atm_vol - put_vol) * weight)) < 1e-14
assert far_put == put_vol and far_call == call_vol

# --- 5. Between expiries -------------------------------------------------------
# An option expiring between two quoted expiries reads each quote's vol
# linear in total variance sigma^2 t, the quantity that adds up over time;
# interpolating the vol itself would give another number.
on = dt.date(2027, 4, 1)
t0, t1, t = ((d - MARKET_DATE).days / 365.0 for d in (THREE_MONTH, QUOTES[2][0], on))
w = (t - t0) / (t1 - t0)
for quote in surface.quotes():
    v0, v1 = surface.vol_at_quote(THREE_MONTH, quote), surface.vol_at_quote(QUOTES[2][0], quote)
    vol = surface.vol_at_quote(on, quote)
    print(f"{on} {quote}: {vol:.4%} in total variance, {v0 + (v1 - v0) * w:.4%} linear in vol")
    assert abs(vol - math.sqrt((v0**2 * t0 * (1.0 - w) + v1**2 * t1 * w) / t)) < 1e-14

# --- 6. Forward delta against spot delta ---------------------------------------
# Forward delta is N(d1): the forward hedge. Spot delta discounts it by the
# euro discount factor to delivery: the spot hedge, which is what EUR/USD
# quotes in. At the delta-neutral strike the call's forward delta is one half
# and its spot delta half the discount factor; at the 25C strike the spot
# delta is 0.25, as the quote said.
forward_delta = hlx.vols.fx_delta(forward, strikes[1], atm_vol, tau, p_eur, hlx.vols.DeltaConvention.Fwd, hlx.products.OptionKind.Call)
spot_delta = hlx.vols.fx_delta(forward, strikes[1], atm_vol, tau, p_eur, hlx.vols.DeltaConvention.Spot, hlx.products.OptionKind.Call)
wing_delta = hlx.vols.fx_delta(forward, strikes[2], call_vol, tau, p_eur, hlx.vols.DeltaConvention.Spot, hlx.products.OptionKind.Call)
print(f"ATM call: forward delta {forward_delta:.6f}, spot delta {spot_delta:.6f}; 25C spot delta {wing_delta:.6f}")
assert abs(forward_delta - 0.5) < 1e-12
assert abs(spot_delta - p_eur * forward_delta) < 1e-15
assert abs(wing_delta - 0.25) < 1e-10

# --- 7. Scenarios move the smile as it is quoted -------------------------------
# A trader's skew view is a risk reversal move, a tails view a butterfly
# move, both in vol points. A risk reversal move adds half to the call wing
# and takes half off the put wing; a butterfly move lifts both. ATM stays put.
steeper = market.under(hlx.Scenario("skew").shift("fx_rr(EUR/USD)", 0.0020)).fx_vols("EUR", "USD")
fatter = market.under(hlx.Scenario("tails").shift("fx_bf(EUR/USD)", 0.0010)).fx_vols("EUR", "USD")
moved_rr, moved_bf = steeper.smile(THREE_MONTH).vols(), fatter.smile(THREE_MONTH).vols()
print(f"RR +0.20: {[f'{v:.4%}' for v in moved_rr]}; BF +0.10: {[f'{v:.4%}' for v in moved_bf]}")
assert abs((moved_rr[2] - moved_rr[0]) - (call_vol - put_vol + 0.0020)) < 1e-15
assert all(abs(a - b - 0.0010) < 1e-15 for a, b in zip(moved_bf[::2], (put_vol, call_vol)))
assert moved_rr[1] == atm_vol and moved_bf[1] == atm_vol
