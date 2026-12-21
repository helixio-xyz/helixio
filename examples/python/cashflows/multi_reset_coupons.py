"""A multi-reset coupon: several EURIBOR fixings, one payment.

What it is
    A coupon that pays every six months but resets every three: EURIBOR 3M
    fixes twice inside each payment period, and the two fixings combine into
    the one rate the coupon pays. Corporate loans and some structured legs pay
    this way, so the borrower pays semiannually while the rate follows the
    three-month market.

Convention
    The four combination methods are the ISDA 2006 ones (section 6.3 and
    6.4): straight compounding compounds the rate plus the spread; flat
    compounding compounds the rate and the spread on the notional, but not
    interest on the spread; spread-exclusive compounding compounds the rate
    alone and adds the spread simply; averaging takes the accrual-weighted
    mean of the fixings plus the spread, with nothing compounded. Each sub
    period accrues ACT/360. A final sub-period the reset tenor leaves short
    reads EURIBOR by a stub rule the confirmation elects.

What it shows
    1. one statement from the EUR close to a market that projects EURIBOR 3M;
    2. four methods on one coupon with a spread, in the order they must pay;
    3. with no spread the three compounding methods are one;
    4. written out for two resets, the four rates are tied together by the
       sub-period accruals, whatever the two fixings are;
    5. a short final sub-period reads EURIBOR by its stub rule.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The coupon terms below are made up for illustration.

Run (from examples/python)
    python -m cashflows.multi_reset_coupons
    cargo run -p helixio-examples --example cashflows-multi_reset_coupons
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up coupon terms for illustration: 8 million, accruing from Friday 15
# January 2027, EURIBOR 3M plus 75 basis points.
NOTIONAL, SPREAD = 8_000_000.0, 0.0075
START = dt.date(2027, 1, 15)
SIX_MONTHS = dt.date(2027, 7, 15)  # two whole quarters: 15 Jan - 15 Apr - 15 Jul
FIVE_MONTHS = dt.date(2027, 6, 15)  # a quarter, then two months left over
METHODS = ("straight", "flat", "spread_exclusive", "averaged")

# --- 1. Mark the EUR market ----------------------------------------------------
# EURIBOR 3M is projected off the curve the EUR recipe builds from the
# EURIBOR 3M swaps, and the coupon is discounted on €STR. Both fixings are in
# 2027, so neither is printed yet: both are forwards off the curve.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)


def rate(end, compounding=hlx.legs.ResetCompounding.Straight, spread=0.0, stub=hlx.legs.StubRule.OwnAccrual):
    """The rate the coupon from START to `end` pays, read off its own row."""
    coupon = hlx.legs.multi_reset_coupon(
        "EUR", START, end, end, notional=NOTIONAL, index="EUR-EURIBOR-3M", day_count=hlx.dates.DayCountFraction.Act360,
        reset_tenor="3M", compounding=compounding, spread=spread, stub_rate=stub,
    )
    return hlx.Leg([coupon], hlx.legs.Direction.Receive, "EUR").cashflow_records(market).to_dict()["rate"][0]


# --- 2. Four ways to combine two fixings ---------------------------------------
# With a positive spread the order is fixed by what each method compounds:
# straight compounds interest on the spread too, so it pays most; flat drops
# the interest on the spread's interest; spread-exclusive compounds only the
# rate; averaging compounds nothing, so it pays least. A loan document that
# says only "compounded" is ambiguous by exactly these differences.
with_spread = {m: rate(SIX_MONTHS, compounding=m, spread=SPREAD) for m in METHODS}
for method, value in with_spread.items():
    print(f"{method:<17} {value:.8%}")
values = list(with_spread.values())
assert values == sorted(values, reverse=True) and len(set(values)) == len(values)

# --- 3. No spread, nothing to tell apart ---------------------------------------
# The three compounding methods differ only in how they treat the spread, so
# with no spread they all compound the bare fixings and agree to round-off.
# Averaging still differs: it never compounds.
bare = {m: rate(SIX_MONTHS, compounding=m) for m in METHODS}
for method, value in bare.items():
    print(f"spread 0, {method:<17} {value:.8%}")
compounded = [bare["straight"], bare["flat"], bare["spread_exclusive"]]
assert max(compounded) - min(compounded) < 1e-12
assert bare["averaged"] < bare["straight"], "compounding positive rates pays interest on interest"

# --- 4. The four rates by hand -------------------------------------------------
# Two resets, 15 January to 15 April (90 days) and 15 April to 15 July (91
# days) on ACT/360, so t1 = 90/360, t2 = 91/360 and t = t1 + t2. Write X =
# r1 t1 and Y = r2 t2 for the two fixings' accrued interest and s for the
# spread. Expanding the ISDA formulas, each step down the order loses one
# product term:
#   (straight - flat) t           = (X + s t1) s t2
#   (flat - spread_exclusive) t   = s t1 Y
#   (spread_exclusive - averaged) t = X Y
# The first two give X and Y back from the rates; the third must then hold.
t1, t2 = 90 / 360, 91 / 360
t = t1 + t2
r = with_spread
y = (r["flat"] - r["spread_exclusive"]) * t / (SPREAD * t1)
x = (r["straight"] - r["flat"]) * t / (SPREAD * t2) - SPREAD * t1
print(f"implied fixings  r1 {x / t1:.6%}  r2 {y / t2:.6%}")
assert abs(x * y - (r["spread_exclusive"] - r["averaged"]) * t) < 1e-12
# The averaged rate is the accrual-weighted mean of the fixings plus spread.
assert abs(r["averaged"] - ((x + y) / t + SPREAD)) < 1e-12

# --- 5. A short final sub-period ----------------------------------------------
# Five months of quarterly resets leave a two-month sub-period at the end.
# Read over its own accrual, it projects a two-month forward; read at the
# index tenor, it projects EURIBOR's full three months from its start. The
# two differ by the slope of the curve between two and three months.
own = rate(FIVE_MONTHS, stub=hlx.legs.StubRule.OwnAccrual)
tenor = rate(FIVE_MONTHS, stub=hlx.legs.StubRule.IndexTenor)
print(f"short final, own accrual  {own:.8%}")
print(f"short final, index tenor  {tenor:.8%}")
assert own != tenor and abs(own - tenor) < 0.001
