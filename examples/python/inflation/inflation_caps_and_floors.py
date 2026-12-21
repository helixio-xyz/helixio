"""US CPI inflation caps and floors, zero-coupon and year-on-year.

What it is
    Options on inflation. A zero-coupon cap pays at maturity if cumulative
    CPI growth over the life beats a strike compounded over the same life; a
    zero-coupon floor pays if it falls short, the deflation protection
    embedded in every TIPS principal. A year-on-year cap is a strip of
    options, one on each year's growth; the matching floor is what a pension
    fund with indexation floored at zero buys to hedge it.

Convention
    US CPI-U observed three months back, as the swaps on the same index. A
    zero-coupon option pays N x max(w (I(T) / I(T0) - (1 + K)^tau), 0) with
    tau on ACT/365F; a year-on-year optionlet pays N x tau x max(w (growth -
    K), 0) for its year. Both are valued under the normal (Bachelier) model:
    the zero-coupon one off a CPI vol surface by maturity and strike, the
    year-on-year ones off a YoY vol surface, each optionlet at its own
    expiry. Everything is discounted on SOFR.

What it shows
    1. one USD market: SOFR close, CPI history, a CPI curve and two vol grids;
    2. zero-coupon parity: a cap less a floor is the zero-coupon swap at the
       strike;
    3. year-on-year parity: a cap strip less a floor strip is the YoY swap;
    4. a cap is worth less at a higher strike, a floor more;
    5. more vol makes both caps and floors dearer, and parity still holds.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic)
    from the shared `market` module. The forward
    CPI levels, both vol grids and the trade terms below are made up for
    illustration, not a market record.

Run (from examples/python)
    python -m inflation.inflation_caps_and_floors
    cargo run -p helixio-examples --example inflation-inflation_caps_and_floors
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE

INDEX = "US-CPI-U"
# Made-up data for illustration, not a market record: CPI-U levels after the
# last print, and normal vols by expiry (rows, years) and strike (columns).
FORWARD_LEVELS = [
    (dt.date(2027, 9, 1), 345.90),
    (dt.date(2028, 9, 1), 354.40),
    (dt.date(2030, 9, 1), 371.75),
    (dt.date(2033, 9, 1), 398.60),
    (dt.date(2036, 9, 1), 427.30),
]
EXPIRIES, STRIKES = [1.0, 2.0, 5.0, 7.0, 10.0], [0.0, 0.02, 0.03, 0.04]
CPI_VOLS = [
    [0.0092, 0.0088, 0.0090, 0.0095],
    [0.0098, 0.0094, 0.0096, 0.0101],
    [0.0110, 0.0105, 0.0107, 0.0113],
    [0.0116, 0.0111, 0.0113, 0.0119],
    [0.0121, 0.0116, 0.0118, 0.0124],
]
YOY_VOLS = [
    [0.0078, 0.0071, 0.0073, 0.0079],
    [0.0082, 0.0075, 0.0077, 0.0083],
    [0.0088, 0.0081, 0.0083, 0.0089],
    [0.0090, 0.0083, 0.0085, 0.0091],
    [0.0092, 0.0085, 0.0087, 0.0093],
]
# Made-up trade terms: 30 million, seven years from 1 December 2026, struck at
# 2.75%.
NOTIONAL, START, MATURITY, STRIKE = 30_000_000.0, dt.date(2026, 12, 1), dt.date(2033, 12, 1), 0.0275

# --- 1. Mark the market --------------------------------------------------------
# SOFR discounts, the CPI prints fix what is already published, the CPI curve
# gives each forward index level, and the two vol grids say how uncertain
# those levels are: one for cumulative growth to a date, one for a single
# year's growth. Neither grid is built by a recipe, so both are joined with
# the market's own verbs, filed under the index.
last_month, last_level = US_CPI_U[-1]


def scaled(grid, scale):
    return [[v * scale for v in row] for row in grid]


def marked(scale=1.0):
    return (
        hlx.MarketContext(MARKET_DATE)
        .with_fixings([(INDEX, month, level) for month, level in US_CPI_U])
        .with_recipe_quotes("USD", USD_SOFR_CLOSE)
        .with_inflation_curve(INDEX, hlx.curves.InflationCurve(MARKET_DATE, [(last_month, last_level), *FORWARD_LEVELS]))
        .with_cpi_vols(INDEX, hlx.vols.CpiVolSurface(EXPIRIES, STRIKES, scaled(CPI_VOLS, scale), hlx.vols.VolConvention.Normal))
        .with_yoy_vols(INDEX, hlx.vols.YoyVolSurface(EXPIRIES, STRIKES, scaled(YOY_VOLS, scale), hlx.vols.VolConvention.Normal))
    )


market = marked()
print([entry for entry in market.contents() if entry[0] != "fixing"], "+ the CPI prints")


def zc(kind, strike=STRIKE):
    return hlx.products.zero_coupon_inflation_cap_floor(
        "USD", INDEX, START, MATURITY, notional=NOTIONAL, strike=strike, kind=kind
    )


def yoy(kind, strike=STRIKE):
    return hlx.products.yoy_inflation_cap_floor(
        "USD", INDEX, START, MATURITY, notional=NOTIONAL, strike=strike, kind=kind
    )


# --- 2. Zero-coupon parity -------------------------------------------------------
# max(x, 0) - max(-x, 0) = x for any x, so a zero-coupon cap less a floor at
# the same strike pays N x (I(T) / I(T0) - (1 + K)^tau): exactly a zero-coupon
# swap paying K and receiving inflation. Vol drops out of the difference.
cap, floor = zc(hlx.products.CapFloorKind.Cap).npv(market), zc(hlx.products.CapFloorKind.Floor).npv(market)
swap = hlx.products.zero_coupon_inflation_swap(
    "USD", INDEX, START, MATURITY, notional=NOTIONAL, fixed_rate=STRIKE
).npv(market)
print(f"ZC cap {cap:,.2f}  floor {floor:,.2f}  cap - floor {cap - floor:,.2f}  ZC swap {swap:,.2f}")
assert cap > 0.0 and floor > 0.0
assert abs((cap - floor) - swap) < 1e-6

# --- 3. Year-on-year parity -----------------------------------------------------
# The same identity, year by year: each caplet less its floorlet is that
# year's YoY swap payment, so the strips' difference is the YoY swap.
ycap, yfloor = yoy(hlx.products.CapFloorKind.Cap).npv(market), yoy(hlx.products.CapFloorKind.Floor).npv(market)
yswap = hlx.products.yoy_inflation_swap(
    "USD", INDEX, START, MATURITY, notional=NOTIONAL, fixed_rate=STRIKE
).npv(market)
print(f"YoY cap {ycap:,.2f}  floor {yfloor:,.2f}  cap - floor {ycap - yfloor:,.2f}  YoY swap {yswap:,.2f}")
assert abs((ycap - yfloor) - yswap) < 1e-6

# --- 4. Strikes ------------------------------------------------------------------
# Raising the strike takes payoff away from a cap and gives it to a floor.
# A zero floor on year-on-year growth, deflation protection, costs least of
# all the floors.
higher = STRIKE + 0.01
print(f"strike {higher:.2%}: ZC cap {zc(hlx.products.CapFloorKind.Cap, higher).npv(market):,.2f}, YoY floor {yoy(hlx.products.CapFloorKind.Floor, higher).npv(market):,.2f}")
assert zc(hlx.products.CapFloorKind.Cap, higher).npv(market) < cap and zc(hlx.products.CapFloorKind.Floor, higher).npv(market) > floor
assert yoy(hlx.products.CapFloorKind.Cap, higher).npv(market) < ycap and yoy(hlx.products.CapFloorKind.Floor, higher).npv(market) > yfloor
zero_floor = yoy(hlx.products.CapFloorKind.Floor, 0.0).npv(market)
print(f"YoY floor at 0%: {zero_floor:,.2f}")
assert 0.0 < zero_floor < yfloor

# --- 5. More vol ---------------------------------------------------------------
# An option's holder is long vol: scaling both grids up raises every cap and
# floor, while the swaps, which see no vol, stay put, so parity holds again.
stressed = marked(scale=1.3)
cap_up, floor_up = zc(hlx.products.CapFloorKind.Cap).npv(stressed), zc(hlx.products.CapFloorKind.Floor).npv(stressed)
ycap_up, yfloor_up = yoy(hlx.products.CapFloorKind.Cap).npv(stressed), yoy(hlx.products.CapFloorKind.Floor).npv(stressed)
print(f"vols x1.3: ZC cap {cap_up:,.2f} ({cap_up - cap:+,.2f}), YoY floor {yfloor_up:,.2f} ({yfloor_up - yfloor:+,.2f})")
assert cap_up > cap and floor_up > floor and ycap_up > ycap and yfloor_up > yfloor
assert abs((cap_up - floor_up) - swap) < 1e-6 and abs((ycap_up - yfloor_up) - yswap) < 1e-6
