"""Caps, floors, collars and digitals on a leg's EURIBOR coupons.

What it is
    Options written on each coupon's rate rather than on the trade as a
    whole. A capped floating leg is what a borrower with a rate cap pays; a
    floored one is what a lender with a floor receives; a collar is both; a
    digital pays a fixed amount when the rate ends past a strike. Each option
    is valued caplet by caplet off a vol surface the market holds.

Convention
    EUR quarterly EURIBOR 3M on ACT/360 over TARGET, every coupon carrying the
    same option. Caplets are valued under the normal (Bachelier) model on a
    vol grid by expiry, the way EUR caps are quoted since rates went negative.
    A digital still to fix is replicated as a tight call spread, so its value
    follows the smile's slope as well as its level.

What it shows
    1. one market from the EUR close and a cap vol grid;
    2. the plain leg, and what a capped leg needs beyond it;
    3. cap-floor parity: capped plus floored is plain plus fixed, whatever
       the vol;
    4. a collar is the cap and the floor, each against the plain leg;
    5. a digital call plus a digital put at one strike is a fixed leg;
    6. raising the vols cheapens the capped leg and enriches the floored leg,
       and parity still holds.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The cap vol grid and the trade terms below are made up
    for illustration, not a market record.

Run (from examples/python)
    python -m cashflows.coupon_options
    cargo run -p helixio-examples --example cashflows-coupon_options
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: normal caplet vols for
# EURIBOR 3M, by expiry in years, one column for the index's 0.25Y tenor.
CAP_EXPIRIES, CAP_TENORS = [0.5, 1.0, 2.0, 3.0, 5.0], [0.25]
CAP_VOLS = [[0.0068], [0.0074], [0.0079], [0.0081], [0.0083]]
# Made-up trade terms: 12 million receiving EURIBOR 3M for three years.
NOTIONAL, STRIKE = 12_000_000.0, 0.0240
EFFECTIVE, TERMINATION = dt.date(2026, 12, 7), dt.date(2029, 12, 7)

# --- 1. Mark the market with its cap vols --------------------------------------
# The recipe builds the curves from the sheet. No recipe builds a vol surface
# from swap quotes, so the cap vols are joined with the market's own verb,
# filed under the currency whose caps they price.


def marked(scale=1.0):
    surface = hlx.vols.RateVolSurface(
        CAP_EXPIRIES, CAP_TENORS, [[v * scale for v in row] for row in CAP_VOLS], vol_convention=hlx.vols.VolConvention.Normal
    )
    return hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE).with_cap_vols("EUR", surface)


market = marked()
print(market.contents())

# --- 2. The plain leg and what an option adds -----------------------------------
# The plain leg needs a discount curve and the EURIBOR 3M projection. Capping
# its coupons adds one input: the cap vol surface. The leg declares it, so a
# market without it refuses by name rather than pricing the option at zero.
target = hlx.Calendar("EUTA")
quarterly = hlx.dates.schedule(EFFECTIVE, TERMINATION, hlx.dates.Frequency.Quarterly, target)
pays = quarterly.payment_dates(2, target)
plain = hlx.legs.ibor_leg(
    quarterly, pays, "EUR", notional=NOTIONAL, index="EUR-EURIBOR-3M", day_count=hlx.dates.DayCountFraction.Act360,
    direction=hlx.legs.Direction.Receive, discount="EUR",
)
fixed_at_strike = hlx.legs.fixed_rate_leg(
    quarterly, pays, "EUR", notional=NOTIONAL, fixed_rate=STRIKE, day_count=hlx.dates.DayCountFraction.Act360,
    direction=hlx.legs.Direction.Receive, discount="EUR",
)
plain_needs, capped_needs = plain.market_data_needs(), plain.with_collar(cap=STRIKE).market_data_needs()
print("plain leg needs  ", plain_needs)
print("capped leg needs ", capped_needs)
assert set(plain_needs) < set(capped_needs), "an option only adds inputs"

# --- 3. Cap-floor parity -----------------------------------------------------------
# A capped coupon pays min(r, K), a floored one max(r, K), and min + max is r +
# K whatever r turns out to be. So a capped leg plus a floored leg is the
# plain leg plus a fixed leg at K, exactly, at any vol: the options cancel.
# The capped leg is the plain leg less the caplets the holder sold; the
# floored leg is the plain leg plus the floorlets it bought.
capped = plain.with_collar(cap=STRIKE).npv(market)
floored = plain.with_collar(floor=STRIKE).npv(market)
base, fixed = plain.npv(market), fixed_at_strike.npv(market)
print(f"capped {capped:,.2f}  plain {base:,.2f}  floored {floored:,.2f}  fixed at K {fixed:,.2f}")
print(f"capped + floored {capped + floored:,.2f}  plain + fixed {base + fixed:,.2f}")
assert capped < base < floored
assert abs(capped + floored - base - fixed) < 1e-6

# --- 4. A collar is a cap and a floor ----------------------------------------------
# A 2.10% floor and a 2.80% cap on every coupon: the receiver gives up rates
# above 2.80% in exchange for protection below 2.10%. Its value is the plain
# leg, less the caplets, plus the floorlets, each read against the plain leg.
CAP, FLOOR = 0.0280, 0.0210
collared = plain.with_collar(cap=CAP, floor=FLOOR).npv(market)
pieces = plain.with_collar(cap=CAP).npv(market) + plain.with_collar(floor=FLOOR).npv(market) - base
print(f"collared {collared:,.2f}  cap + floor - plain {pieces:,.2f}")
assert abs(collared - pieces) < 1e-6

# --- 5. Digitals ---------------------------------------------------------------
# A cash-or-nothing digital call pays a fixed rate when EURIBOR fixes above
# the strike; the put pays it when it fixes below. One of them always pays,
# so a call and a put at one strike, both bought and both "naked" (the coupon
# pays the digital only, not its own rate), are a fixed leg at the payout
# rate, whatever the smile.
PAYOUT = 0.0050
call = plain.with_digital(call=(STRIKE, PAYOUT, True), naked=True).npv(market)
put = plain.with_digital(put=(STRIKE, PAYOUT, True), naked=True).npv(market)
fixed_payout = hlx.legs.fixed_rate_leg(
    quarterly, pays, "EUR", notional=NOTIONAL, fixed_rate=PAYOUT, day_count=hlx.dates.DayCountFraction.Act360,
    direction=hlx.legs.Direction.Receive, discount="EUR",
).npv(market)
print(f"digital call {call:,.2f}  put {put:,.2f}  sum {call + put:,.2f}  fixed at payout {fixed_payout:,.2f}")
assert call > 0.0 and put > 0.0
assert abs(call + put - fixed_payout) < 1e-6

# --- 6. More vol ---------------------------------------------------------------
# Both caplets and floorlets gain value with vol. The capped leg's holder is
# short the caplets, so it loses; the floored leg's holder is long the
# floorlets, so it gains. The plain leg does not see the vols at all, and
# parity holds on the new surface as it did on the old.
stressed = marked(scale=1.25)
capped_up = plain.with_collar(cap=STRIKE).npv(stressed)
floored_up = plain.with_collar(floor=STRIKE).npv(stressed)
print(f"vols x1.25: capped {capped_up:,.2f} ({capped_up - capped:+,.2f}), floored {floored_up:,.2f} ({floored_up - floored:+,.2f})")
assert capped_up < capped and floored_up > floored
assert plain.npv(stressed) == base
assert abs(capped_up + floored_up - base - fixed) < 1e-6
