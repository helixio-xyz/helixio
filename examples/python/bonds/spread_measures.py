"""A corporate bond quote at the 2 November 2026 close, read as cash, yield and spreads.

What it is
    A credit trader's screen for one fixed-coupon corporate bond: turn the
    clean quote into the cash that changes hands, into a yield and back, size
    its rate risk, then say how much the bond pays over the risk-free curves.
    The spreads are how credit is compared across issuers: a z-spread over
    the swap curve, and yield spreads over a government curve (G-spread) and
    over swaps (I-spread).

Convention
    A USD corporate pays semiannually on 30/360 and is quoted clean per 100;
    the buyer also pays the coupon accrued since the last payment date. The
    street yield compounds semiannually. The z-spread is one continuously
    compounded spread added to every zero rate of the curve so that the
    discounted flows equal the dirty price. G- and I-spreads are differences
    of yields at the bond's maturity, read on the street convention. Settlement
    is taken on the close itself, so the bond and the curves share one date.

What it shows
    1. the swap curve from the close, and a government curve from zero rates;
    2. a clean quote to cash, and a yield to price and back;
    3. DV01 from the yield, against a one-basis-point bump;
    4. the z-spread, the same from the clean or the dirty price;
    5. pinning the z-spread as a security spread gives the quote back;
    6. G- and I-spread, which differ by exactly the swap spread;
    7. spread duration, against bumps of the pinned spread.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The bond, its quote and the government zero rates are made-up data
    for illustration, not a market record: a fictional logistics issuer.

Run (from examples/python)
    python -m bonds.spread_measures
    cargo run -p helixio-examples --example bonds-spread_measures
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a 4.85% semiannual
# bond of a fictional issuer, "Harborline Logistics", maturing 1 March 2032,
# quoted 99.60 clean on 12 million of face; a Treasury curve stated from
# continuously compounded zero rates, a little above the SOFR swaps.
ISSUE = dt.date(2026, 3, 1)
MATURITY = dt.date(2032, 3, 1)
COUPON = 0.0485
QUOTE = 99.60
FACE = 12_000_000.0
GOVERNMENT_ZEROS = [(1, 0.0386), (2, 0.0380), (3, 0.0380), (5, 0.0386), (7, 0.0395), (10, 0.0408)]
KEY = "HARBORLINE-2032"
SETTLEMENT = MARKET_DATE
STREET = hlx.bonds.YieldConvention.UsStreet

BOND = hlx.products.fixed_rate_bond(
    "USD", ISSUE, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360
)
# The remaining payment dates: 1 March and 1 September, to maturity.
PAYMENTS = [dt.date(2027 + k // 2, 3 if k % 2 == 0 else 9, 1) for k in range(11)]


def amount(k):
    """The k-th remaining flow per 100 face: a coupon, and the face at the end."""
    return 100.0 * COUPON / 2.0 + (100.0 if k == len(PAYMENTS) - 1 else 0.0)


# --- 1. The swap curve and a government curve --------------------------------
# The swap curve is the SOFR OIS curve the USD recipe marks from the close: it
# is what a bond swapped to floating is funded against. No recipe builds a
# Treasury curve from these quotes, so the government curve is stated
# directly from its zero rates, read linearly between nodes.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
swap = market.curve("discount(USD)")
government = hlx.curves.DiscountCurve.from_zero_rates(
    MARKET_DATE,
    [(dt.date(MARKET_DATE.year + years, MARKET_DATE.month, MARKET_DATE.day), rate) for years, rate in GOVERNMENT_ZEROS],
)
print(f"discount to maturity: swaps {swap.discount(MATURITY):.6f}, government {government.discount(MATURITY):.6f}")
assert government.discount(MATURITY) < swap.discount(MATURITY), "Treasuries yield above swaps here"

# --- 2. A clean quote to cash, and a yield to price and back -----------------
# Bonds are quoted clean so the price does not jump on every coupon date; the
# cash is the clean price plus the accrued coupon, the seller's share of the
# coupon the buyer will collect in full. The yield is the one street rate that
# discounts the flows to that price; turning a round yield back into a price
# is the trader's other everyday question, and the two are inverses.
accrued = BOND.accrued(SETTLEMENT)
dirty = QUOTE + accrued
y = BOND.yield_(QUOTE, SETTLEMENT, hlx.bonds.PriceBasis.Clean, STREET)
at_five = BOND.price(0.05, SETTLEMENT, hlx.bonds.PriceBasis.Clean, STREET)
print(f"accrued per 100      {accrued:.6f}")
print(f"cash per 100         {dirty:.6f}")
print(f"cash on the face     {dirty * FACE / 100.0:,.2f}")
print(f"yield of {QUOTE:.2f}      {y:.6%}")
print(f"clean at 5.00%       {at_five:.6f}")
assert abs(BOND.price(y, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, STREET) - BOND.price(y, SETTLEMENT, hlx.bonds.PriceBasis.Clean, STREET) - accrued) < 1e-12
assert abs(BOND.price(y, SETTLEMENT, hlx.bonds.PriceBasis.Clean, STREET) - QUOTE) < 1e-10, "the yield reprices the quote"
assert abs(BOND.yield_(at_five, SETTLEMENT, hlx.bonds.PriceBasis.Clean, STREET) - 0.05) < 1e-12
# Below par means a yield above the coupon; a higher yield means a lower price.
assert y > COUPON and at_five < QUOTE

# --- 3. DV01 from the yield ----------------------------------------------------
# DV01 is the cash a one-basis-point fall in yield makes, per 100 of face: the
# number a trader multiplies by a yield move to read P&L, and divides into
# another bond's DV01 to size a hedge. It is checked against central
# differences of the dirty price one basis point either side.
dv01 = BOND.dv01(y, SETTLEMENT, STREET)
h = 0.0001
up, down = BOND.price(y + h, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, STREET), BOND.price(y - h, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, STREET)
print(f"DV01 per 100         {dv01:.6f}")
print(f"DV01 on the face     {dv01 * FACE / 100.0:,.2f}")
assert abs(dv01 - (down - up) / 2.0) < 1e-7

# --- 4. The z-spread over the swap curve ---------------------------------------
# A yield spread compares two single numbers; the z-spread uses the whole
# curve. It is the one continuous spread that, added to every zero rate of the
# swap curve, discounts each flow to the dirty price. A clean quote and its
# dirty price are the same trade, so they give the same spread.
z = hlx.bonds.z_spread(BOND, market, QUOTE, "clean")
z_from_dirty = hlx.bonds.z_spread(BOND, market, dirty, "dirty")
print(f"z-spread             {z * 10_000:.4f} bp")
print(f"from the dirty       {z_from_dirty * 10_000:.4f} bp")
by_hand = sum(
    amount(k) * swap.discount(paid) * math.exp(-z * (paid - SETTLEMENT).days / 365.0)
    for k, paid in enumerate(PAYMENTS)
)
assert abs(by_hand - dirty) < 1e-8, "the spread discounts the flows to the dirty price"
assert abs(z_from_dirty - z) < 1e-12
assert z > 0.0, "the issuer pays over the risk-free curve"

# --- 5. Pinning the z-spread reprices the quote -----------------------------
# Pin the z-spread under the bond's own key and value the bond on it: the
# quote comes back, and a second z-spread on top finds nothing left. This is
# how a desk marks an illiquid bond: hold its spread, let the curve move.
pinned = market.with_security_spread(KEY, hlx.curves.SpreadCurve.flat(MARKET_DATE, z))
on_spread = hlx.products.callable_bond(BOND, [], security_spread=KEY)
repriced = on_spread.npv(pinned)
residual = hlx.bonds.z_spread(BOND, pinned, QUOTE, "clean", security_spread=KEY)
print(f"value on the spread  {repriced:.6f}")
print(f"residual spread      {abs(residual) * 10_000:.8f} bp")
assert abs(repriced - dirty) < 1e-8
assert abs(residual) < 1e-10

# --- 6. G-spread and I-spread -------------------------------------------------
# The G-spread is the bond's yield over the government curve's yield at the
# bond's maturity; the I-spread is the same over the swap curve. Both curve
# yields are read on the street convention so the subtraction is like for
# like. Their difference is therefore exactly the swap spread at maturity.
g_spread = hlx.bonds.spread_over_curve(BOND, government, dirty, SETTLEMENT, STREET)
i_spread = hlx.bonds.spread_over_curve(BOND, swap, dirty, SETTLEMENT, STREET)
government_yield = hlx.curves.yield_at(government, MATURITY, STREET)
swap_yield = hlx.curves.yield_at(swap, MATURITY, STREET)
print(f"bond yield           {y:.6%}")
print(f"government at mat.   {government_yield:.6%}")
print(f"swaps at mat.        {swap_yield:.6%}")
print(f"G-spread             {g_spread * 10_000:.4f} bp")
print(f"I-spread             {i_spread * 10_000:.4f} bp")
assert abs(g_spread - (y - government_yield)) < 1e-12
assert abs(i_spread - (y - swap_yield)) < 1e-12
assert abs((g_spread - i_spread) - (swap_yield - government_yield)) < 1e-15
# The government curve sits above the swap curve here, so the G-spread is tighter.
assert g_spread < i_spread

# --- 7. Spread duration --------------------------------------------------------
# Spread duration is the price sensitivity to the spread alone, the curve held
# still: the PV-weighted mean time of the flows discounted at the curve plus
# the spread. It is what a credit desk hedges with CDS rather than with
# swaps. The flows go in as (time, value on the curve) pairs, and the result
# is checked against bumping the pinned spread one basis point either side.
flows = [((paid - SETTLEMENT).days / 365.0, amount(k) * swap.discount(paid)) for k, paid in enumerate(PAYMENTS)]
duration = hlx.bonds.pv_weighted_time(flows, z, hlx.bonds.YieldConvention.Continuous)
bumped = [
    on_spread.npv(market.with_security_spread(KEY, hlx.curves.SpreadCurve.flat(MARKET_DATE, z + s)))
    for s in (h, -h)
]
print(f"spread duration      {duration:.6f}")
print(f"by bumping           {(bumped[1] - bumped[0]) / (2.0 * h) / repriced:.6f}")
assert abs(duration - (bumped[1] - bumped[0]) / (2.0 * h) / repriced) < 1e-5
