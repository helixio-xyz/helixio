"""An inflation curve: a price index's level by date, anchored on the last
published print, in six steps.

What it is
    The curve an inflation desk forecasts a consumer-price index with. Its
    first node is the last level the statistics office published; the nodes
    after it are forecasts, grown from that anchor at the breakeven rates the
    desk marks. A swap or a linker reads the index off it at lagged months,
    and reads the base it grows from off the published history.

Convention
    A price index is published monthly, about mid-month, for the month before:
    at the 2 November close the last US CPI-U print is September's. Inflation
    trades observe the index three months back (the lag), so a trade starting
    on 2 November grows from the August level. US CPI-U trades interpolate
    daily inside the month, blending the lagged month and the next by the day
    of the month, (d - 1) / days in month. Euro-area HICP excluding tobacco
    is the euro market's index. Breakevens are zero-coupon rates, compounded
    annually.

What it shows
    1. the published history is a fixing series, and its last print is the anchor;
    2. forecast nodes grow from the anchor at the breakevens and read back exactly;
    3. between nodes the level is linear, or linear in its logarithm;
    4. seasonality reshapes the months against the anchor's month, which reads unchanged;
    5. a swap's base index is a published print, interpolated inside the month;
    6. one market files a curve per index, US CPI-U and euro HICPxT side by side.

Market
    `US_CPI_U` and `EUR_HICPXT` (synthetic) and
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    breakevens, seasonality factors and the swap's terms are made up here.

Run (from examples/python)
    python -m curves.inflation_curves
    cargo run -p helixio-examples --example curves-inflation_curves
"""

import datetime as dt

import helixio as hlx
from market import EUR_HICPXT, MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: zero-coupon breakevens
# by whole years from the anchor month, for each index, and twelve monthly
# seasonality factors for US CPI-U, January first (prices rise faster in the
# first half of the year and soften towards the winter).
US_BREAKEVENS = [(1, 0.0262), (5, 0.0246), (10, 0.0241)]
EUR_BREAKEVENS = [(1, 0.0205), (5, 0.0198), (10, 0.0203)]
SEASONALITY = [0.9985, 1.0012, 1.0031, 1.0036, 1.0021, 1.0008, 0.9998, 0.9994, 0.9991, 0.9986, 0.9969, 0.9969]
# Made-up data for illustration, not a market record: a five-year
# zero-coupon swap on US CPI-U struck at the close.
SWAP_MATURITY, SWAP_RATE, SWAP_NOTIONAL = dt.date(2031, 11, 4), 0.0247, 20e6


def anniversary(month: dt.date, years: int) -> dt.date:
    return month.replace(year=month.year + years)


def nodes(history, breakevens):
    """The anchor (the last print) and one forecast node per breakeven."""
    anchor, level = history[-1]
    return [(anchor, level)] + [(anniversary(anchor, n), level * (1.0 + b) ** n) for n, b in breakevens]


# --- 1. The published history ---------------------------------------------------
# What the statistics office has published is not forecast: a trade observing
# a month already printed reads the print. The history goes into the market as
# fixings of the index, and its last entry is the anchor every forecast grows
# from. The year-on-year rate is the headline number the press reports.
cpi = [("US-CPI-U", month, level) for month, level in US_CPI_U]
anchor, anchor_level = US_CPI_U[-1]
year_ago = dict(US_CPI_U)[anniversary(anchor, -1)]
print(f"US CPI-U: {len(US_CPI_U)} prints to {anchor:%b %Y} at {anchor_level}; year on year {anchor_level / year_ago - 1:.2%}")
market = hlx.MarketContext(MARKET_DATE).with_fixings(cpi).with_recipe_quotes("USD", USD_SOFR_CLOSE)
assert anchor < MARKET_DATE, "the last print is for a month already past"

# --- 2. Forecast nodes from breakevens ------------------------------------------
# A breakeven is the fixed rate a zero-coupon inflation swap trades at: the
# inflation the market prices, compounded annually. Growing the anchor at each
# breakeven gives the forecast level at that anniversary. The curve returns
# every node exactly, the anchor included, and the growth between the anchor
# and a node is its breakeven again.
us_nodes = nodes(US_CPI_U, US_BREAKEVENS)
linear = hlx.curves.InflationCurve(MARKET_DATE, us_nodes)
for (month, level), (n, breakeven) in zip(us_nodes[1:], US_BREAKEVENS):
    grown = (linear.index_level(month) / anchor_level) ** (1.0 / n) - 1.0
    print(f"  {month:%b %Y}  level {linear.index_level(month):.4f}  growth from the anchor {grown:.4%}")
    assert linear.index_level(month) == level
    assert abs(grown - breakeven) < 1e-12
assert linear.index_level(anchor) == anchor_level

# --- 3. Between nodes -------------------------------------------------------------
# Between nodes the curve reads linearly in the level by default; log-linear
# grows geometrically instead, a constant inflation rate within the segment.
# Both agree at the nodes. With the index rising, the straight line sits above
# the geometric path inside the segment (a chord above a convex curve).
geometric = hlx.curves.InflationCurve(MARKET_DATE, us_nodes, level_interpolation=hlx.curves.LevelInterpolation.LogLinear)
feb = dt.date(2029, 2, 1)
(t1, l1), (t2, l2) = us_nodes[1], us_nodes[2]
weight = (feb - t1).days / (t2 - t1).days
print(f"Feb 2029: linear {linear.index_level(feb):.6f}  log-linear {geometric.index_level(feb):.6f}")
assert abs(linear.index_level(feb) - (l1 + weight * (l2 - l1))) < 1e-10
assert abs(geometric.index_level(feb) - l1 * (l2 / l1) ** weight) < 1e-10
assert geometric.index_level(feb) < linear.index_level(feb)

# --- 4. Seasonality ---------------------------------------------------------------
# An unadjusted CPI runs faster in spring than in winter, every year. Breakevens
# price annual growth, so the nodes are anniversaries of the anchor and carry
# no seasonal shape; the factors put it back between them. They read against
# the anchor's month (September), so every September reads unchanged and a
# February is scaled by February's factor over September's. Only the shape
# matters: scaling all twelve factors by one constant changes nothing.
seasonal = hlx.curves.InflationCurve(MARKET_DATE, us_nodes, seasonality=SEASONALITY)
rescaled = hlx.curves.InflationCurve(MARKET_DATE, us_nodes, seasonality=[2.0 * f for f in SEASONALITY])
september = anniversary(anchor, 3)
print(f"seasonal: Feb 2029 {seasonal.index_level(feb):.6f} (flat {linear.index_level(feb):.6f}); "
      f"{september:%b %Y} {seasonal.index_level(september):.6f} (flat {linear.index_level(september):.6f})")
assert seasonal.index_level(september) == linear.index_level(september)
ratio = SEASONALITY[feb.month - 1] / SEASONALITY[anchor.month - 1]
assert abs(seasonal.index_level(feb) - linear.index_level(feb) * ratio) < 1e-10
assert abs(rescaled.index_level(feb) - seasonal.index_level(feb)) < 1e-10

# --- 5. The base index is a published print ----------------------------------------
# A zero-coupon inflation swap pays notional x (I(end) / I(base) - 1) against
# notional x ((1 + K)^n - 1). Struck on 2 November with a three-month lag, its
# base observes August and September, both published: the daily-interpolated
# reference level is CPI(Aug) + (2 - 1) / 30 x (CPI(Sep) - CPI(Aug)). Typing
# that level in as the swap's agreed base changes nothing, because it is the
# base the swap reads. A higher agreed base means less indexed growth, so the
# side receiving inflation is worth less.
market = market.with_inflation_curve("US-CPI-U", linear)
levels = dict(US_CPI_U)
august, september_print = levels[dt.date(2026, 8, 1)], levels[dt.date(2026, 9, 1)]
reference = august + (MARKET_DATE.day - 1) / 30 * (september_print - august)


def zc_swap(**base):
    return hlx.products.zero_coupon_inflation_swap(
        "USD", "US-CPI-U", MARKET_DATE, SWAP_MATURITY, notional=SWAP_NOTIONAL, fixed_rate=SWAP_RATE, **base
    )


observed, agreed, higher = zc_swap(), zc_swap(base_index=reference), zc_swap(base_index=reference + 1.0)
print(f"lagged observation {hlx.dates.lagged_observation(MARKET_DATE, 3)}; reference base {reference:.6f}")
print(f"5Y ZC receiving inflation: base observed {observed.npv(market):,.2f}  agreed {agreed.npv(market):,.2f}  "
      f"one point higher {higher.npv(market):,.2f}")
assert abs(observed.npv(market) - agreed.npv(market)) < 1e-6
assert higher.npv(market) < observed.npv(market)

# --- 6. One curve per index -------------------------------------------------------
# A market holds one inflation curve per index, beside the fixings of each.
# Euro HICPxT is built by the same rules from its own history and breakevens;
# its last print is September too, and its growth from the anchor is its own
# breakeven. Each curve reads back from the market under its index.
hicp = [("EUR-HICPXT", month, level) for month, level in EUR_HICPXT]
euro = hlx.curves.InflationCurve(MARKET_DATE, nodes(EUR_HICPXT, EUR_BREAKEVENS))
market = market.with_fixings(hicp).with_inflation_curve("EUR-HICPXT", euro)
for role, key in market.contents():
    if role.startswith("inflation"):
        print(f"  {role:<11} {key}")
five_years = anniversary(EUR_HICPXT[-1][0], 5)
eur_growth = (market.inflation_curve("EUR-HICPXT").index_level(five_years) / EUR_HICPXT[-1][1]) ** 0.2 - 1.0
print(f"HICPxT growth to {five_years:%b %Y}: {eur_growth:.4%}")
assert abs(eur_growth - EUR_BREAKEVENS[1][1]) < 1e-12
assert market.inflation_curve("US-CPI-U").index_level(feb) == linear.index_level(feb)
