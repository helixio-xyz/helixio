"""A US CPI year-on-year inflation swap.

What it is
    A strip of annual inflation payments: each year one side pays that year's
    CPI growth, I(end) / I(start) - 1, and the other a fixed rate. Where a
    zero-coupon swap settles all of the life's inflation at maturity, a
    year-on-year (YoY) swap settles it as it happens, which is why pension
    schemes with annually indexed liabilities trade it.

Convention
    US CPI-U, observed three months back, the reference level for a day
    interpolated between the monthly prints around it, so a date on the first
    of a month reads that earlier month's print exactly. Periods run annually
    from the start date, unadjusted; each pays on its own end date. The fixed
    coupon is K x tau on ACT/365F, and the indexed coupon is the year's growth
    on the same fraction. Everything is discounted on SOFR.

What it shows
    1. one USD market: the SOFR close, the CPI history, and a CPI curve;
    2. the par rate, and a swap struck at it worth nothing;
    3. year by year, the growth against the fixed coupon, discounted and
       added up, is the swap's value; the first year fixes off a published
       print;
    4. the par rate is an average of the years' forward growths;
    5. over one year a YoY swap is a zero-coupon swap;
    6. payer and receiver mirror each other.

Limitations
    A YoY swap does not yet write cashflow records (`cashflow_records` refuses
    it), so step 3 builds its rows by hand from the curve.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic)
    from the shared `market` module. The forward
    CPI levels and the trade terms below are made up for illustration, not a
    market record.

Run (from examples/python)
    python -m inflation.yoy_inflation_swap
    cargo run -p helixio-examples --example inflation-yoy_inflation_swap
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE

INDEX, LAG_MONTHS = "US-CPI-U", 3
# Made-up data for illustration, not a market record: CPI-U levels the curve
# passes through after the last print, on 1 September each year, inflation
# running a little under 3% and easing.
FORWARD_LEVELS = [
    (dt.date(2027, 9, 1), 346.55),
    (dt.date(2028, 9, 1), 355.60),
    (dt.date(2029, 9, 1), 364.35),
    (dt.date(2030, 9, 1), 373.10),
    (dt.date(2031, 9, 1), 381.95),
    (dt.date(2036, 9, 1), 428.10),
]
# Made-up trade terms: 40 million for five years from Tuesday 1 December 2026;
# each period end observes a 1 September.
NOTIONAL, START, MATURITY = 40_000_000.0, dt.date(2026, 12, 1), dt.date(2031, 12, 1)


def year_on_year(rate, maturity=MATURITY, receiver=False):
    return hlx.products.yoy_inflation_swap(
        "USD", INDEX, START, maturity, notional=NOTIONAL, fixed_rate=rate,
        receives="fixed" if receiver else "inflation",
    )


# --- 1. Mark the market --------------------------------------------------------
# SOFR discounts; the CPI history goes in as prints; the CPI curve, which no
# recipe builds here, starts at the last print (September 2026) and runs
# through the forward levels. A YoY swap's first period starts on a month
# whose level is already published, so it fixes off history.
last_month, last_level = US_CPI_U[-1]
cpi = hlx.curves.InflationCurve(MARKET_DATE, [(last_month, last_level), *FORWARD_LEVELS])
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings([(INDEX, month, level) for month, level in US_CPI_U])
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_inflation_curve(INDEX, cpi)
)
print(f"CPI curve from {last_month} at {last_level} to {FORWARD_LEVELS[-1][0]}")

# --- 2. The par rate -----------------------------------------------------------
# The par rate is the fixed coupon that makes the expected indexed payments
# and the fixed payments worth the same. Struck there, the swap is worth
# nothing; struck lower, the side paying fixed and receiving inflation is in
# the money.
par = year_on_year(0.0).par_rate(market)
at_par = year_on_year(par)
print(f"5Y YoY par {par:.6%}")
assert abs(at_par.npv(market)) < 1e-6
assert year_on_year(par - 0.001).npv(market) > 0.0

# --- 3. The swap by hand, year by year -------------------------------------------
# Each period pays N x (I(end) / I(start) - 1) x tau against N x K x tau, both
# on the period's end date, tau the period's ACT/365F fraction (366/365 for a
# year that holds 29 February). The first year starts on September 2026, a
# published print; the later years read the curve. Valuing each year's two
# amounts on the SOFR discount factor and adding them up is the swap's value.
# (A YoY swap does not yet write cashflow records, so the rows are built
# here.)
discount = market.curve("discount(USD)")
ends = [dt.date(START.year + k, 12, 1) for k in range(1, 6)]
off_market = year_on_year(0.0250)
growth, by_hand = [], 0.0
for begin, end in zip([START, *ends], ends):
    first = hlx.dates.lagged_observation(begin, LAG_MONTHS)
    last = hlx.dates.lagged_observation(end, LAG_MONTHS)
    base = last_level if first == last_month else cpi.index_level(first)
    growth.append(cpi.index_level(last) / base - 1.0)
    tau = (end - begin).days / 365.0
    by_hand += NOTIONAL * (growth[-1] - 0.0250) * tau * discount.discount(end)
    print(f"  {begin} {end}  tau {tau:.6f}  CPI growth {growth[-1]:.4%}  against 2.50%")
print(f"paying 2.50% fixed: by hand {by_hand:,.2f}  npv {off_market.npv(market):,.2f}")
assert abs(by_hand - off_market.npv(market)) < 1e-6

# --- 4. The par rate is an average ----------------------------------------------
# Setting the two legs equal, the par rate is the years' forward growths
# averaged with weights tau x discount factor. An average sits between its
# smallest and largest term.
print(f"forward YoY growth {min(growth):.4%} .. {max(growth):.4%}, par {par:.4%}")
assert min(growth) < par < max(growth)

# --- 5. One year: YoY is zero-coupon ---------------------------------------------
# Over a single year both swaps pay one amount of the same growth against one
# fixed amount, (1 + K)^1 - 1 = K x 1. They are the same trade.
one_year = dt.date(2027, 12, 1)
yoy_1y = year_on_year(0.0280, one_year).npv(market)
zc_1y = hlx.products.zero_coupon_inflation_swap(
    "USD", INDEX, START, one_year, notional=NOTIONAL, fixed_rate=0.0280
).npv(market)
print(f"1Y YoY {yoy_1y:,.2f}  1Y zero-coupon {zc_1y:,.2f}")
assert abs(yoy_1y - zc_1y) < 1e-6

# --- 6. Payer and receiver --------------------------------------------------------
# The receiver of fixed holds the other side of every row.
assert year_on_year(0.0250, receiver=True).npv(market) == -off_market.npv(market)
print(f"paying 2.50% fixed {off_market.npv(market):,.2f}; receiving it {-off_market.npv(market):,.2f}")
