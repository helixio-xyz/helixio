"""EUR/USD barrier options, a recorded exercise and a vanna-volga price in 7 steps.

What it is
    A barrier option is a vanilla FX option with a condition on the path spot
    takes before expiry. A knock-out dies, worth nothing, the first time spot
    touches the barrier; a knock-in only comes alive at that first touch. Both
    are cheaper than the vanilla, which is why hedgers buy them: an importer
    who thinks the euro will not fall far buys a EUR call that knocks out
    below the market and saves premium. The same booked option also carries
    two other states here: a recorded exercise decision once it has expired,
    and a vanna-volga smile price in place of the surface's own vol.

Convention
    Barriers are continuous (watched at every instant to expiry, not at a
    daily fixing), pay no rebate, and are stated like the strike, in dollars
    per euro. Supply a lower level, an upper level or both; a double barrier
    triggers at the first touch of either. A touch seen before today is trade
    history and is recorded with `already_touched=True`. The barrier is priced at one flat
    vol: the surface's vol at the strike, or the ATM vol with a vanna-volga
    correction when that is asked for. Vanna-volga prices off three quotes of
    the expiry (25-delta put, ATM, 25-delta call): the flat ATM price plus the
    cost of the three vanillas that hedge the trade's vega, vanna and volga.

What it shows
    1. one statement from the rate sheets, the spot and the smile to a market;
    2. the vanilla EUR call the barriers are cut from, rebuilt by hand;
    3. a knock-out and a knock-in on one barrier sum to the vanilla;
    4. a barrier far from spot: the knock-out is the vanilla, the knock-in is
       worth nothing;
    5. a barrier already touched: the knock-out is dead, the knock-in is the
       vanilla;
    6. a recorded exercise turns an expired option into the exchange at its
       strike, and a recorded lapse into nothing;
    7. the vanna-volga price against the surface price: equal at the quoted
       nodes, below between them, above beyond the wings.

Limitations
    `with_fx_exercise` records what happened to an expired option; it does not
    make the option American, and it is refused before expiry. Barriers and
    vanna-volga need a physically settled European option.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS` (made-up
    spots) from the shared `market` module. The EUR/USD vol quotes below are
    made-up data for illustration, not a market record; so are the trade
    terms and the barrier levels.

Run (from examples/python)
    python -m fx.fx_barrier_option
    cargo run -p helixio-examples --example fx-fx_barrier_option
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: the EUR/USD smile at
# one, three, six and twelve months, as (expiry, ATM vol, 25-delta risk
# reversal, 25-delta butterfly). Euro puts are bid over euro calls (RR < 0).
EURUSD_SMILE = [
    (dt.date(2026, 12, 2), 0.0705, -0.0045, 0.0016),
    (dt.date(2027, 2, 2), 0.0720, -0.0055, 0.0019),
    (dt.date(2027, 5, 3), 0.0745, -0.0065, 0.0022),
    (dt.date(2027, 11, 2), 0.0770, -0.0075, 0.0026),
]
# Made-up trade terms: a six-month EUR call on 20 million euros struck at
# 1.1500, expiring Monday 3 May 2027 and delivering two business days later.
NOTIONAL, STRIKE = 20_000_000.0, 1.1500
EXPIRY, DELIVERY = dt.date(2027, 5, 3), dt.date(2027, 5, 5)
# Made-up barrier levels, and a ladder of upper levels walking away from spot.
UPPER, LOWER = 1.2000, 1.1000
LADDER = [1.1800, 1.2000, 1.2500, 1.3000, 1.4000, 1.6000]
# A call that expired at today's cut, in and out of the money.
SPOT_DATE, EXPIRED_STRIKES = dt.date(2026, 11, 4), [1.1200, 1.1500]
CALL, PUT = hlx.products.OptionKind.Call, hlx.products.OptionKind.Put

# --- 1. Mark the market and the smile ------------------------------------------
# The rates and the spot give the forward, the surface gives the vol. Spot
# sits between the two barrier levels, so neither has been touched today.
surface = hlx.vols.FxVolSurface("EUR", "USD", MARKET_DATE, EURUSD_SMILE)
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
    .with_fx_vols(surface)
)
today = market.fx_rate_today("EUR", "USD")
print(f"EUR/USD today {today:.6f}; barriers at {LOWER:.4f} and {UPPER:.4f}")
assert LOWER < today < UPPER


def option(kind, expiry=EXPIRY, delivery=DELIVERY, **strike):
    """A EUR `kind` on the notional, struck by `strike`."""
    return hlx.products.fx_option("EUR", "USD", base_amount=NOTIONAL, kind=kind, expiry=expiry, value_date=delivery, **strike)


# --- 2. Book the vanilla call --------------------------------------------------
# The reference: the right to buy 20 million euros at 1.1500 in six months.
# Its premium is Black-76 on the forward to delivery at the smile's vol for
# the strike, discounted on the dollar curve. Every barrier below is a piece
# of this option.
call = option(CALL, strike=STRIKE)
d = call.diagnostics(market)
vanilla = call.npv(market)
p_usd = market.discount_factor("USD", DELIVERY)
by_hand = NOTIONAL * p_usd * hlx.models.black76(d.forward, STRIKE, d.vol, d.expiry_years, CALL)
print(f"vanilla call: forward {d.forward:.6f}  vol {d.vol:.4%}  premium {vanilla:,.2f} USD")
assert abs(vanilla - by_hand) < 1e-6

# --- 3. Knock-out plus knock-in is the vanilla ---------------------------------
# On any path spot either touches the barrier or it does not, so exactly one
# of the pair is alive at expiry: together they pay what the vanilla pays.
# The up-and-out call is very cheap, because the barrier kills it exactly
# where a call is worth most; the down-and-out keeps nearly all the value,
# because a call that has fallen to 1.1000 had little left to lose.
for label, levels in [
    ("up 1.2000", {"upper": UPPER}),
    ("down 1.1000", {"lower": LOWER}),
    ("double 1.1000/1.2000", {"lower": LOWER, "upper": UPPER}),
]:
    out = call.with_fx_barrier(action=hlx.products.BarrierAction.KnockOut, **levels).npv(market)
    into = call.with_fx_barrier(action=hlx.products.BarrierAction.KnockIn, **levels).npv(market)
    print(f"{label}: knock-out {out:,.2f} + knock-in {into:,.2f} = {out + into:,.2f}")
    assert 0.0 < out < vanilla and 0.0 < into < vanilla
    assert abs(out + into - vanilla) < 1e-6
up_out = call.with_fx_barrier(action=hlx.products.BarrierAction.KnockOut, upper=UPPER).npv(market)
assert up_out < call.with_fx_barrier(action=hlx.products.BarrierAction.KnockOut, lower=LOWER).npv(market)

# --- 4. A barrier far from spot ------------------------------------------------
# Move the upper barrier away and the chance of a touch fades: the knock-out
# climbs to the vanilla and the knock-in falls to nothing. At 1.6000, forty
# percent above spot at seven percent vol, the barrier no longer matters.
previous = 0.0
for level in LADDER:
    out = call.with_fx_barrier(action=hlx.products.BarrierAction.KnockOut, upper=level).npv(market)
    into = call.with_fx_barrier(action=hlx.products.BarrierAction.KnockIn, upper=level).npv(market)
    print(f"upper {level:.4f}: knock-out {out:,.2f}  knock-in {into:,.2f}")
    assert out > previous, "a further barrier is touched less often"
    previous = out
assert abs(out - vanilla) < 1.0 and into < 1.0

# --- 5. A barrier already touched ----------------------------------------------
# A touch is permanent. Once spot has traded at the barrier the knock-out is
# dead and the knock-in is the vanilla, wherever spot is today. The market
# cannot tell the pricer that: the touch is trade history, booked as `already_touched`.
dead = call.with_fx_barrier(action=hlx.products.BarrierAction.KnockOut, upper=UPPER, already_touched=True).npv(market)
alive = call.with_fx_barrier(action=hlx.products.BarrierAction.KnockIn, upper=UPPER, already_touched=True).npv(market)
print(f"after a touch of {UPPER:.4f}: knock-out {dead:,.2f}  knock-in {alive:,.2f}")
assert dead == 0.0 and abs(alive - vanilla) < 1e-6

# --- 6. Record the exercise ----------------------------------------------------
# From expiry to delivery an undecided option is marked at its intrinsic value
# on today's forward. But the holder decided at the cut, and spot has moved
# since. A recorded exercise is a commitment to exchange at the strike, a
# forward that can be worth less than nothing; a recorded lapse is nothing,
# however far in the money spot goes afterwards. Neither needs a vol any more.
for strike in EXPIRED_STRIKES:
    expired = option(CALL, expiry=MARKET_DATE, delivery=SPOT_DATE, strike=strike)
    exercised, lapsed = expired.with_exercise_decision(True), expired.with_exercise_decision(False)
    forward = hlx.products.fx_forward("EUR", "USD", base_amount=NOTIONAL, contract_rate=strike, value_date=SPOT_DATE).npv(market)
    print(f"expired at {strike:.4f}: undecided {expired.npv(market):,.2f}  exercised {exercised.npv(market):,.2f}  lapsed {lapsed.npv(market):,.2f}")
    assert abs(exercised.npv(market) - forward) < 1e-6
    assert abs(expired.npv(market) - max(forward, 0.0)) < 1e-6 and lapsed.npv(market) == 0.0
    assert ("fx_vol", "EURUSD") in expired.market_data_needs()
    assert ("fx_vol", "EURUSD") not in exercised.market_data_needs()
assert forward < 0.0, "exercising the 1.1500 call below the strike costs money"

# --- 7. Vanna-volga against the surface ----------------------------------------
# Vanna-volga starts from the flat ATM price and adds what the market charges,
# over ATM vol, for the three quoted vanillas that hedge the trade's vega,
# vanna and volga. At a quoted node it returns the market price. Elsewhere it
# draws a smooth curve through the three quotes, where this surface joins
# them with straight lines in log-moneyness and stays flat beyond the wings.
# A chord of a convex smile lies above the curve, so between nodes the
# vanna-volga price is lower; beyond a wing the curve keeps rising, so it is
# higher. The same correction is applied to a barrier, and the pair still
# sums to the vanilla.
for kind in (PUT, CALL):
    node = option(kind, delta=0.25)
    at_node = option(kind, strike=node.diagnostics(market).strike)
    gap = abs(at_node.with_vanna_volga().npv(market) - at_node.npv(market))
    print(f"25-delta {kind} at {at_node.diagnostics(market).strike:.6f}: vanna-volga within {gap:.2f} USD")
    assert gap < 0.005 and (1.1000 < at_node.diagnostics(market).strike < 1.2000)
for kind, strike in [(PUT, 1.1000), (CALL, 1.1500), (CALL, 1.2000)]:
    plain = option(kind, strike=strike)
    difference = plain.with_vanna_volga().npv(market) - plain.npv(market)
    print(f"{kind} at {strike:.4f}: surface {plain.npv(market):,.2f}  vanna-volga less surface {difference:,.2f}")
    assert (difference < 0.0) == (strike == STRIKE), "below between the nodes, above beyond them"
smile = call.with_vanna_volga()
out = smile.with_fx_barrier(action=hlx.products.BarrierAction.KnockOut, upper=UPPER).npv(market)
into = smile.with_fx_barrier(action=hlx.products.BarrierAction.KnockIn, upper=UPPER).npv(market)
print(f"vanna-volga up 1.2000: knock-out {out:,.2f} + knock-in {into:,.2f} = {out + into:,.2f}")
assert abs(out + into - smile.npv(market)) < 1e-6 and out != up_out
