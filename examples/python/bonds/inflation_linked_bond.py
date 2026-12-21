"""A CPI-linked bond at the 2 November 2026 close, on the published US CPI-U.

What it is
    A TIPS-style inflation-linked bond: a small real coupon paid on a
    principal that is scaled by how far consumer prices have risen since the
    bond was issued. The holder is protected against inflation; the issuer
    borrows at a real rate. A linker desk quotes it in real terms (a real price
    at a real yield) and settles it in nominal dollars through the index ratio.

Convention
    The index ratio on a day is the reference CPI over the bond's base CPI.
    The reference CPI reads the index three months back, interpolated daily
    between the first of two consecutive months: a day in November reads
    August and September. Each flow is the real amount times the ratio on its
    payment date, discounted on the nominal (SOFR) curve; months not yet
    published come from an inflation curve. The redemption is floored at par:
    deflation cannot return less than the original face. The TIPS street
    convention rounds the ratio to five decimals for settlement.

What it shows
    1. the base index and today's ratio, from published CPI alone;
    2. past the last print the inflation curve supplies the index;
    3. the value is the inflated real flows on the nominal curve;
    4. the real quote: real price and real yield, and back;
    5. the settlement invoice inflates the real quote by the street ratio;
    6. the deflation floor is worth the shortfall at maturity.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS closes) and `US_CPI_U` (synthetic)
    from the shared `market` module. The bond and
    the CPI curve beyond September 2026 are made-up data for illustration, not
    a market record: a fictional ten-year linker issued 15 October 2025.

Run (from examples/python)
    python -m bonds.inflation_linked_bond
    cargo run -p helixio-examples --example bonds-inflation_linked_bond
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE

INDEX = "US-CPI-U"
CPI = dict(US_CPI_U)
# Made-up data for illustration, not a market record: a ten-year linker paying
# a 1.625% real coupon semiannually from 15 October 2025. Its base index is the
# reference CPI on its issue date: July and August 2025, 14 days of 31 in.
ISSUE = dt.date(2025, 10, 15)
MATURITY = dt.date(2035, 10, 15)
REAL_COUPON = 0.01625
JULY, AUGUST = CPI[dt.date(2025, 7, 1)], CPI[dt.date(2025, 8, 1)]
BASE = JULY + (AUGUST - JULY) * 14 / 31
# Made-up data for illustration, not a market record: two inflation curves
# from October 2026, the first unpublished month. One prices about 2.2% a year
# of inflation, the other a slow deflation below the base.
RISING = [(dt.date(2026, 10, 1), 337.6), (dt.date(2031, 10, 1), 375.0), (dt.date(2036, 10, 1), 417.0)]
FALLING = [(dt.date(2026, 10, 1), 337.6), (dt.date(2036, 10, 1), 300.0)]


def linker(floored=True):
    return hlx.products.inflation_linked_bond(
        "USD", INDEX, base_index=BASE, real_coupon=REAL_COUPON, lag_months=3, frequency=hlx.dates.Frequency.SemiAnnual,
        day_count=hlx.dates.DayCountFraction.ActActIcma, face=100.0, issue=ISSUE, maturity=MATURITY, redemption_floor=floored,
    )


def market_on(cpi):
    """The nominal SOFR market, the published CPI prints, and a CPI curve after them."""
    return (
        hlx.MarketContext(MARKET_DATE)
        .with_recipe_quotes("USD", USD_SOFR_CLOSE)
        .with_inflation_curve(INDEX, cpi)
        .with_fixings([(INDEX, month, level) for month, level in US_CPI_U])
    )


bond = linker()
cpi = hlx.curves.InflationCurve(MARKET_DATE, RISING)
market = market_on(cpi)

# --- 1. The base index and today's ratio -------------------------------------
# On its issue date the bond's ratio is one by construction: the base is that
# day's reference CPI. Today, 2 November, reads August and September 2026, one
# day of thirty into the month, and both are published: the inflation the
# holder has already earned is a fact, not a forecast.
ratio = hlx.linker.index_ratio(bond, market, MARKET_DATE)
aug, sep = CPI[dt.date(2026, 8, 1)], CPI[dt.date(2026, 9, 1)]
november = (dt.date(2026, 12, 1) - dt.date(2026, 11, 1)).days
reference = aug + (sep - aug) * (MARKET_DATE.day - 1) / november
print(f"base index           {BASE:.5f}")
print(f"reference CPI today  {reference:.5f}")
print(f"index ratio today    {ratio:.6f}")
assert abs(hlx.linker.index_ratio(bond, market, ISSUE) - 1.0) < 1e-15, "one at issue"
assert abs(ratio - reference / BASE) < 1e-15
assert ratio > 1.0, "prices have risen since issue"

# --- 2. Past the last print the curve supplies the index ----------------------
# The April 2027 coupon reads January and February 2027, which nobody has
# published yet, so the inflation curve supplies them. It is the same daily
# interpolation, on forecast levels instead of prints.
april = dt.date(2027, 4, 15)
jan, feb = cpi.index_level(dt.date(2027, 1, 1)), cpi.index_level(dt.date(2027, 2, 1))
forecast_ratio = hlx.linker.index_ratio(bond, market, april)
print(f"index ratio {april}  {forecast_ratio:.6f} (curve: Jan {jan:.3f}, Feb {feb:.3f})")
assert abs(forecast_ratio - (jan + (feb - jan) * 14 / 30) / BASE) < 1e-14
assert forecast_ratio > ratio, "a rising curve inflates later flows more"

# --- 3. The value: inflated real flows on the nominal curve -------------------
# Each real coupon (1.625% / 2 per 100) and the real redemption is scaled by
# the ratio on its payment date and discounted on SOFR. The cashflow table
# shows each inflated amount; the present values add up to the bond's value.
table = bond.cashflow_records(market)
print(table)
rows = table.to_dict()
value = bond.npv(market)
discount = market.curve("discount(USD)")
for kind, paid, amount in zip(rows["kind"], rows["payment_date"], rows["amount"]):
    real = 100.0 if kind == "Redemption" else 100.0 * REAL_COUPON / 2.0
    assert abs(amount - real * hlx.linker.index_ratio(bond, market, paid)) < 1e-10
by_hand = sum(a * discount.discount(p) for a, p in zip(rows["amount"], rows["payment_date"]))
print(f"value per 100        {value:.6f}")
assert abs(sum(rows["pv"]) - value) < 1e-10 and abs(by_hand - value) < 1e-10

# --- 4. The real quote --------------------------------------------------------
# The market quotes a linker on its uninflated flows: a real clean price at a
# real yield, semiannually compounded on the street convention. The index never
# enters it, which is why real yields compare across linkers of any base. A
# higher real yield is a lower real price, and the yield comes back from the
# price.
REAL_YIELD = 0.0165
real_clean = hlx.linker.real_price_from_real_yield(bond, "tips", REAL_YIELD, MARKET_DATE)
real_dirty = hlx.linker.real_price_from_real_yield(bond, "tips", REAL_YIELD, MARKET_DATE, hlx.bonds.PriceBasis.Dirty)
yield_back = hlx.linker.real_yield_from_real_price(bond, "tips", real_clean, MARKET_DATE)
print(f"real yield {REAL_YIELD:.4%}: clean {real_clean:.6f}, dirty {real_dirty:.6f}, back {yield_back:.10%}")
assert abs(yield_back - REAL_YIELD) < 1e-12
assert real_dirty > real_clean, "three weeks of real accrued"
assert hlx.linker.real_price_from_real_yield(bond, "tips", REAL_YIELD + 0.0010, MARKET_DATE) < real_clean
assert (REAL_YIELD > REAL_COUPON) == (real_clean < 100.0), "above the coupon, below par"

# --- 5. The settlement invoice -------------------------------------------------
# A buyer pays the real quote inflated by the street index ratio: the TIPS
# convention rounds it to five decimals. The invoice clean and accrued are the
# real clean and real accrued, each times that ratio, and the cash is their sum.
invoice = hlx.linker.invoice(bond, market, "tips", real_clean, MARKET_DATE)
street_ratio, clean, accrued, dirty = invoice.index_ratio, invoice.clean, invoice.accrued, invoice.dirty
print(f"street ratio {street_ratio:.5f}: clean {clean:.6f} + accrued {accrued:.6f} = {dirty:.6f}")
assert street_ratio == hlx.linker.street_index_ratio(bond, market, hlx.linker.LinkerConvention.UsTipsReal, MARKET_DATE)
assert abs(street_ratio - round(ratio, 5)) < 1e-12
assert abs(clean - real_clean * street_ratio) < 1e-12
assert abs(accrued - (real_dirty - real_clean) * street_ratio) < 1e-12
assert abs(dirty - (clean + accrued)) < 1e-12

# --- 6. The deflation floor ---------------------------------------------------
# If CPI ends below the base, the floored bond still repays 100; an unfloored
# one would repay 100 x ratio. Coupons are not floored. So the floor is worth
# exactly the shortfall at maturity, discounted, and nothing on a curve where
# prices keep rising.
deflating = market_on(hlx.curves.InflationCurve(MARKET_DATE, FALLING))
final_ratio = hlx.linker.index_ratio(bond, deflating, MATURITY)
floored, unfloored = linker(True).npv(deflating), linker(False).npv(deflating)
print(f"final ratio {final_ratio:.6f}: floored {floored:.6f}, unfloored {unfloored:.6f}")
assert final_ratio < 1.0
shortfall = (100.0 - 100.0 * final_ratio) * discount.discount(MATURITY)
assert abs((floored - unfloored) - shortfall) < 1e-10
assert linker(True).npv(market) == linker(False).npv(market), "out of the money on a rising curve"
