"""A US CPI zero-coupon inflation swap, priced from breakeven quotes.

What it is
    The simplest inflation trade: at maturity one side pays the growth of the
    consumer price index over the life, the other pays a fixed rate
    compounded over the same life. The fixed rate that makes the swap worth
    nothing is the market's breakeven inflation for that maturity, which is
    how the market is quoted: a strip of breakevens by maturity, from which a
    desk solves the index curve it prices everything else on.

Convention
    US CPI-U, non-seasonally adjusted, the index TIPS and USD inflation swaps
    reference. Both index dates are observed three months back, with the
    reference level for a day interpolated linearly between the two monthly
    prints around it (the TIPS convention). The fixed side accrues
    (1 + K)^tau - 1 with tau on ACT/365F. Both amounts settle at maturity and
    are discounted on the SOFR curve, the USD collateral curve.

What it shows
    1. one USD market from the SOFR close and the published CPI history;
    2. one zero-coupon swap per breakeven quote, each paired with the month
       its maturity observes;
    3. the CPI curve solved from them, every quote repricing to nothing;
    4. a trade off the quotes: its par rate is the breakeven, and struck at par
       it is worth nothing;
    5. its two rows: the fixed amount is the compounded rate, the indexed
       amount the CPI growth from a base the published prints fix;
    6. payer and receiver mirror each other, and a higher breakeven is worth
       more to the side receiving inflation.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic)
    from the shared `market` module. The
    breakeven quotes and trade terms below are made up for illustration, not a
    market record.

Run (from examples/python)
    python -m inflation.zero_coupon_inflation_swap
    cargo run -p helixio-examples --example inflation-zero_coupon_inflation_swap
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE

INDEX, LAG_MONTHS = "US-CPI-U", 3
# Made-up data for illustration, not a market record: zero-coupon breakevens
# by maturity in years, each swap starting at the close.
BREAKEVENS = [(1, 0.0262), (2, 0.0255), (3, 0.0249), (5, 0.0244), (7, 0.0243), (10, 0.0245)]
# Made-up trade terms: 50 million for five years, paying 2.50% fixed against
# CPI growth, maturing Monday 3 November 2031.
NOTIONAL, TRADE_RATE, TRADE_MATURITY = 50_000_000.0, 0.0250, dt.date(2031, 11, 3)


def zero_coupon(maturity, rate, notional=1.0, receiver=False):
    return hlx.products.zero_coupon_inflation_swap(
        "USD", INDEX, MARKET_DATE, maturity, notional=notional, fixed_rate=rate,
        receives="fixed" if receiver else "inflation",
    )


# --- 1. Mark the USD market and its CPI history --------------------------------
# The SOFR curve discounts. The published CPI prints go in as fixings: a swap
# starting today observes August and September 2026, both already published,
# so its base level is history, not a forecast.
base_market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings([(INDEX, month, level) for month, level in US_CPI_U])
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print(f"CPI-U history {US_CPI_U[0][0]:%b %Y} .. {US_CPI_U[-1][0]:%b %Y}, last {US_CPI_U[-1][1]}")

# --- 2. One swap per quote ------------------------------------------------------
# Each breakeven becomes the instrument it quotes, on a unit notional, paired
# with the date its maturity observes: the curve's pillar sits where the
# index is read, three months before the swap pays, not on the payment date.


def calibration_instruments(shift=0.0):
    out = []
    for years, breakeven in BREAKEVENS:
        maturity = dt.date(2026 + years, 11, 2)
        pillar = hlx.dates.lagged_observation(maturity, LAG_MONTHS)
        out.append((pillar, zero_coupon(maturity, breakeven + shift), breakeven + shift))
    return out


quoted = calibration_instruments()
for pillar, _, breakeven in quoted:
    print(f"  pillar {pillar}  breakeven {breakeven:.4%}")

# --- 3. Solve the CPI curve ----------------------------------------------------
# The solver finds the index level at each pillar that prices its swap to
# zero on the SOFR discount curve, and the curve is filed under the index.
# A calibration is only as good as this: every quote reprices to nothing on
# the market it marked.


def calibrated(shift=0.0):
    strip = calibration_instruments(shift)
    solved = hlx.calibration.inflation(MARKET_DATE, strip, discount=base_market.curve("discount(USD)"), market=base_market)
    return base_market.with_inflation_curve(INDEX, solved.curve()), solved.curve()


market, cpi = calibrated()
for pillar, swap, breakeven in quoted:
    print(f"  {pillar}  level {cpi.index_level(pillar):9.4f}  repriced npv {swap.npv(market):.1e}")
    assert abs(swap.npv(market)) < 1e-10
levels = [cpi.index_level(pillar) for pillar, _, _ in quoted]
assert levels == sorted(levels), "positive breakevens, a rising index"

# --- 4. A trade off the quotes -------------------------------------------------
# Five years from today is a Sunday, so the trade matures on the Monday; one
# day past the quoted five-year swap, its par rate is the five-year breakeven
# to a fraction of a basis point. Paying 2.50% fixed is paying more than the
# market's expected inflation, so receiving CPI against it is worth less than
# nothing; struck at its par rate it is worth nothing.
trade = zero_coupon(TRADE_MATURITY, TRADE_RATE, NOTIONAL)
par = trade.par_rate(market)
npv = trade.npv(market)
print(f"5Y par {par:.6%}  npv paying {TRADE_RATE:.2%}: {npv:,.2f}")
assert abs(par - dict(BREAKEVENS)[5]) < 1e-4
assert npv < 0.0, "paying above the breakeven costs the payer"
assert abs(zero_coupon(TRADE_MATURITY, par, NOTIONAL).npv(market)) < 1e-6

# --- 5. The two rows -----------------------------------------------------------
# Both sides pay once, at maturity. The fixed amount is notional x ((1 + K)^tau
# - 1); the indexed amount is notional x (I(end) / I(base) - 1). The base is
# 2 November 2026 observed three months back, a day into August, so it falls
# between the published August and September prints.
rows = trade.cashflow_records(market).to_dict()
for kind, side, amount, pv in zip(rows["kind"], rows["direction"], rows["amount"], rows["pv"]):
    print(f"  {kind:<8} {side:<8} {amount:14,.2f}  {pv:14,.2f}")
fixed_row, indexed_row = rows["kind"].index("Fixed"), rows["kind"].index("Indexed")
tau = rows["year_fraction"][fixed_row]
assert abs(rows["amount"][fixed_row] - NOTIONAL * ((1 + TRADE_RATE) ** tau - 1)) < 1e-6
growth = rows["rate"][indexed_row]
end_level = cpi.index_level(hlx.dates.lagged_observation(TRADE_MATURITY, LAG_MONTHS))
published = dict(US_CPI_U)
august, september = published[dt.date(2026, 8, 1)], published[dt.date(2026, 9, 1)]
print(f"CPI growth {growth:.4%}; base about {end_level / (1 + growth):.3f}, between {august} and {september}")
assert august < end_level / (1 + growth) < september
assert abs(sum(rows["pv"]) - npv) < 1e-6

# --- 6. Sides and a move in breakevens -------------------------------------------
# The receiver of fixed holds the other side of the same two flows. And if
# every breakeven rises 5bp, the solved index rises with it: the side that
# receives inflation gains, by about the change in the five-year breakeven
# times the trade's inflation annuity.
receiver = zero_coupon(TRADE_MATURITY, TRADE_RATE, NOTIONAL, receiver=True)
assert receiver.npv(market) == -npv
up_market, _ = calibrated(shift=0.0005)
up = trade.npv(up_market)
print(f"breakevens +5bp: payer {npv:,.2f} -> {up:,.2f}  ({up - npv:+,.2f})")
assert up > npv
