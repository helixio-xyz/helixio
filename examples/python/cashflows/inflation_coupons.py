"""Inflation coupons: year-on-year, CPI-indexed, and an indexed redemption.

What it is
    The three ways a cash flow is linked to a price index. A year-on-year
    (YoY) coupon pays the index's growth over its period, the floating leg of
    a YoY inflation swap. A CPI coupon pays a fixed real rate on a notional
    indexed from a base level, the coupon of an inflation-linked bond. A CPI
    redemption pays the notional's indexed growth at maturity, the principal
    uplift of the same bond.

Convention
    Euro-area HICP excluding tobacco (HICPxT), the index EUR linkers and
    inflation swaps reference. An index level is published weeks after the
    month it measures, so every coupon observes the index three months before
    its dates: a period ending 1 October reads July's level. A level already
    published is read from the prints; a level still to come is read off an
    index curve. The amounts accrue 30/360 and are discounted on €STR.

What it shows
    1. one market: the EUR close, an HICPxT curve and the published prints;
    2. the observation lag: which month each date reads;
    3. a seasoned YoY coupon reads its base from the published print;
    4. a forward YoY coupon reads both levels off the curve, and is worth its
       amount discounted;
    5. a CPI coupon pays the real rate on the indexed notional;
    6. a CPI redemption pays the notional's indexed growth.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and `EUR_HICPXT`
    (synthetic) from the shared `market` module. The forward
    index levels and the coupon terms below are made up for illustration, not
    a market record.

Run (from examples/python)
    python -m cashflows.inflation_coupons
    cargo run -p helixio-examples --example cashflows-inflation_coupons
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_HICPXT, MARKET_DATE

INDEX, LAG_MONTHS, NOTIONAL = "EUR-HICPXT", 3, 10_000_000.0
# Made-up data for illustration, not a market record: HICPxT levels the index
# curve passes through after the last print, about 2% a year, on each 1 July.
FORWARD_LEVELS = [
    (dt.date(2027, 7, 1), 106.10),
    (dt.date(2028, 7, 1), 108.20),
    (dt.date(2029, 7, 1), 110.35),
    (dt.date(2031, 7, 1), 114.80),
    (dt.date(2032, 7, 1), 117.10),
]
# Made-up terms of a linker issued on 1 December 2026: a 0.75% real coupon,
# its base the September 2026 level, maturing on 1 December 2031.
REAL_COUPON, ISSUE, MATURITY = 0.0075, dt.date(2026, 12, 1), dt.date(2031, 12, 1)

# --- 1. Mark the market --------------------------------------------------------
# The EUR recipe builds the €STR discount curve. No recipe builds the index
# curve from swap quotes here, so it is joined with the market's own verb:
# it starts at the last published level (September 2026) and runs through the
# forward levels above. The prints go in as fixings, so an observation already
# published is read as it was published, never off the curve.
last_month, last_level = EUR_HICPXT[-1]
hicp = hlx.curves.InflationCurve(MARKET_DATE, [(last_month, last_level), *FORWARD_LEVELS])
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_inflation_curve(INDEX, hicp)
    .with_fixings([(INDEX, month, level) for month, level in EUR_HICPXT])
)
print(f"HICPxT: last print {last_month:%B %Y} at {last_level}; curve to {FORWARD_LEVELS[-1][0]:%B %Y}")
discount = market.curve("discount(EUR)")


def row(coupon):
    """The coupon's one cashflow row, and what the coupon is worth."""
    leg = hlx.Leg([coupon], hlx.legs.Direction.Receive, "EUR")
    table = leg.cashflow_records(market).to_dict()
    return {name: values[0] for name, values in table.items()}, leg.npv(market)


# --- 2. The observation lag ---------------------------------------------------
# A date reads the index for the first of the month three months earlier.
# The lag exists because the index is published in the middle of the next
# month: three months back is always known by the time the coupon is paid.
for when in (dt.date(2026, 10, 1), dt.date(2027, 10, 1), MATURITY):
    print(f"  {when} observes {hlx.dates.lagged_observation(when, LAG_MONTHS)}")
assert hlx.dates.lagged_observation(dt.date(2027, 10, 1), LAG_MONTHS) == dt.date(2027, 7, 1)

# --- 3. A seasoned year-on-year coupon --------------------------------------------
# Accruing 1 October 2026 to 1 October 2027, it pays I(Jul 2027) / I(Jul 2026)
# - 1. July 2026 is already published, so the base is the print, not the
# curve; only the end level is still a forecast. A trade's base locks in as
# soon as its month is published.
published = dict(EUR_HICPXT)
seasoned, _ = row(
    hlx.legs.yoy_inflation_coupon(
        "EUR", dt.date(2026, 10, 1), dt.date(2027, 10, 1), dt.date(2027, 10, 1),
        notional=NOTIONAL, day_count=hlx.dates.DayCountFraction.Thirty360, index=INDEX,
    )
)
by_hand = hicp.index_level(dt.date(2027, 7, 1)) / published[dt.date(2026, 7, 1)] - 1.0
print(f"seasoned YoY rate {seasoned['rate']:.6%}  by hand {by_hand:.6%}")
assert abs(seasoned["rate"] - by_hand) < 1e-12
assert abs(seasoned["amount"] - NOTIONAL * seasoned["rate"] * seasoned["year_fraction"]) < 1e-6

# --- 4. A forward year-on-year coupon ---------------------------------------------
# Accruing 1 October 2027 to 1 October 2028, both levels are forecasts off the
# curve. One amount on one date, so its value is the amount discounted.
forward, forward_npv = row(
    hlx.legs.yoy_inflation_coupon(
        "EUR", dt.date(2027, 10, 1), dt.date(2028, 10, 1), dt.date(2028, 10, 1),
        notional=NOTIONAL, day_count=hlx.dates.DayCountFraction.Thirty360, index=INDEX,
    )
)
growth = hicp.index_level(dt.date(2028, 7, 1)) / hicp.index_level(dt.date(2027, 7, 1)) - 1.0
print(f"forward YoY rate {forward['rate']:.6%}  amount {forward['amount']:,.2f}  npv {forward_npv:,.2f}")
assert abs(forward["rate"] - growth) < 1e-12
assert abs(forward_npv - forward["amount"] * discount.discount(dt.date(2028, 10, 1))) < 1e-6

# --- 5. A CPI coupon -----------------------------------------------------------
# A linker's coupon is a real rate paid on an inflated notional: notional x
# real rate x accrual x I(observation) / I(base). The base is fixed at issue,
# here September 2026, the month 1 December 2026 observes. The coupon for 1
# December 2027 to 1 December 2028 observes September 2028.
base = published[hlx.dates.lagged_observation(ISSUE, LAG_MONTHS)]
start, end = dt.date(2027, 12, 1), dt.date(2028, 12, 1)
cpi, cpi_npv = row(
    hlx.legs.cpi_coupon(
        "EUR", start, end, end, notional=NOTIONAL, fixed_rate=REAL_COUPON, day_count=hlx.dates.DayCountFraction.Thirty360,
        index=INDEX, base_index=base,
    )
)
level = hicp.index_level(hlx.dates.lagged_observation(end, LAG_MONTHS))
print(f"base {base}  level {level:.4f}  CPI coupon {cpi['amount']:,.2f}  npv {cpi_npv:,.2f}")
assert abs(cpi["amount"] - NOTIONAL * REAL_COUPON * 1.0 * level / base) < 1e-6
assert cpi["amount"] > NOTIONAL * REAL_COUPON, "an indexed coupon beats its real rate while prices rise"

# --- 6. A CPI redemption -------------------------------------------------------
# At maturity a linker repays the notional uplifted by the index. Paid as
# growth only, the flow is notional x (I(observation) / I(base) - 1): the part
# of the repayment that is inflation, which on a five-year linker dwarfs any
# single coupon.
uplift, uplift_npv = row(
    hlx.legs.cpi_redemption("EUR", MATURITY, notional=NOTIONAL, index=INDEX, base_index=base)
)
final = hicp.index_level(hlx.dates.lagged_observation(MATURITY, LAG_MONTHS))
print(f"final level {final:.4f}  redemption uplift {uplift['amount']:,.2f}  npv {uplift_npv:,.2f}")
assert abs(uplift["amount"] - NOTIONAL * (final / base - 1.0)) < 1e-6
assert abs(uplift_npv - uplift["amount"] * discount.discount(MATURITY)) < 1e-6
assert uplift["amount"] > cpi["amount"]
