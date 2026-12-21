"""A EURIBOR floating-rate note at the 2 November 2026 close, in four steps.

What it is
    A bank's senior floating-rate note: it pays three-month EURIBOR plus a
    fixed quoted margin every quarter and redeems at par. Because the coupon
    resets every quarter, its interest-rate risk is small and short; what an
    FRN investor really holds is the issuer's spread, for five years. FRN
    desks therefore trade it on a margin, not on a yield.

Convention
    Each coupon fixes two TARGET business days before its period starts, at
    the EURIBOR 3M fixing plus the margin, and accrues ACT/360 on the
    modified-following quarterly schedule. The coupon running today is
    already known; later ones are projected off the EURIBOR 3M curve and
    discounted on the €STR curve (the two-curve world since 2008). Prices are
    quoted clean per 100, with accrued on top.

What it shows
    1. the running coupon is fixed: it needs exactly one published fixing;
    2. later coupons project forward plus margin, and the rows sum to the value;
    3. the discount margin reprices the quote, and the simple margin is closed form;
    4. spread duration against a one-basis-point bump of a security spread.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) from the shared
    `market` module. The note and its first EURIBOR fixing are made-up data
    for illustration, not a market record: a fictional five-year senior FRN
    issued on 15 September 2026.

Run (from examples/python)
    python -m bonds.floating_rate_note
    cargo run -p helixio-examples --example bonds-floating_rate_note
"""

import datetime as dt
import math

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE

# Made-up data for illustration, not a market record: a five-year FRN paying
# EURIBOR 3M + 65bp, and the EURIBOR 3M fixing of Friday 11 September 2026
# its first coupon fixed on. The note is quoted at 99.65 clean.
INDEX = "EUR-EURIBOR-3M"
ISSUE = dt.date(2026, 9, 15)
MATURITY = dt.date(2031, 9, 15)
MARGIN = 0.0065
FIXING = (INDEX, dt.date(2026, 9, 11), 0.0208)
QUOTED_CLEAN = 99.65
ACT360 = hlx.dates.DayCountFraction.Act360


def note(security_spread=None):
    """The note per 100 of face, optionally discounted with a security spread on top."""
    return hlx.products.floating_rate_note(
        INDEX, ISSUE, MATURITY, quoted_margin=MARGIN, face=100.0, security_spread=security_spread
    )


frn = note()

# --- 1. The running coupon is fixed -------------------------------------------
# The coupon from 15 September to 15 December fixed on 11 September, two TARGET
# days before it started: whatever the curve now says about EURIBOR, that
# period pays the published fixing plus the margin. A valuation therefore needs
# exactly that one print, and refuses without it rather than projecting a rate
# that is already known.
needed = frn.fixings_needed(MARKET_DATE)
print("fixings the note needs:", needed)
assert needed == [FIXING[:2]]
try:
    frn.npv(hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE))
except hlx.MissingMarketInputError as refused:
    print("without it:", refused)
else:
    raise AssertionError("a fixed coupon must refuse to value without its fixing")
market = hlx.MarketContext(MARKET_DATE).with_fixings([FIXING]).with_recipe_quotes("EUR", EUR_CLOSE)
table = frn.cashflow_records(market)
print(table)
rows = table.to_dict()
running = rows["rate"][0]
accrued = running * ACT360.year_fraction(rows["accrual_start"][0], MARKET_DATE) * 100.0
print(f"running coupon  {running:.4%} on {rows['accrual_start'][0]} to {rows['accrual_end'][0]}")
print(f"accrued per 100 {accrued:.6f}")
assert rows["fixing_date"][0] == FIXING[1]
assert running == FIXING[2] + MARGIN, "the fixing plus the margin"
assert abs(rows["amount"][0] - running * rows["year_fraction"][0] * 100.0) < 1e-12

# --- 2. Projected coupons and the value ---------------------------------------
# Every later coupon projects EURIBOR 3M over its own window off the EURIBOR
# curve and adds the margin; the face comes back at maturity. Each row is
# discounted on €STR, and the rows' present values add up to the note's value:
# the table is the valuation. The EURIBOR curve sits above €STR (the
# term-unsecured basis), so on top of the margin the coupons out-earn the
# discounting and the note is worth more than par plus accrued.
value = frn.npv(market)
projection = market.curve(f"projection({INDEX})")
euribor = hlx.Index(INDEX)
for k, kind in enumerate(rows["kind"]):
    if kind == "Ibor" and k > 0:
        forward = euribor.forecast(projection, rows["accrual_start"][k])
        assert abs(rows["rate"][k] - (forward + MARGIN)) < 1e-15, "forward plus margin"
print(f"coupons {rows['kind'].count('Ibor')}, then the face; value per 100 {value:.6f}")
assert abs(sum(rows["pv"]) - value) < 1e-10, "the rows are the valuation"
assert value > 100.0 + accrued

# --- 3. Discount margin and simple margin -------------------------------------
# The street quotes the note at 99.65 clean, below the risk-free value: the
# market wants more spread than the curves give. The discount margin is the
# flat continuously compounded spread over €STR that discounts the projected
# flows back to the dirty quote. The simple margin is the quick closed form a
# salesperson quotes: the coupon margin plus the pull to par spread evenly over
# the remaining ACT/360 years, no curve involved. A lower price means a wider
# margin, and the risk-free value itself has no margin over the curve.
dm = hlx.bonds.frn_discount_margin(frn, market, QUOTED_CLEAN)
sm = hlx.bonds.frn_simple_margin(frn, QUOTED_CLEAN, MARKET_DATE)
print(f"quoted clean     {QUOTED_CLEAN:.2f}")
print(f"discount margin  {dm * 10_000:.4f} bp")
print(f"simple margin    {sm * 10_000:.4f} bp")
discount = market.curve("discount(EUR)")
repriced = sum(
    amount * discount.discount(paid) * math.exp(-dm * (paid - MARKET_DATE).days / 365.0)
    for amount, paid in zip(rows["amount"], rows["payment_date"])
)
assert abs(repriced - (QUOTED_CLEAN + accrued)) < 1e-7, "the margin reprices the dirty quote"
assert dm > 0.0
assert abs(hlx.bonds.frn_discount_margin(frn, market, value - accrued)) < 1e-9, "fair price, no margin"
assert hlx.bonds.frn_discount_margin(frn, market, QUOTED_CLEAN - 0.5) > dm, "lower price, wider margin"
years = ACT360.year_fraction(MARKET_DATE, MATURITY)
assert abs(sm - ((100.0 - QUOTED_CLEAN) / years / 100.0 + MARGIN)) < 1e-15

# --- 4. Spread duration --------------------------------------------------------
# A floater's rate risk ends at the next reset, but its spread risk runs to
# maturity: a widening of the issuer's spread is never reset away. Spread
# duration is the percentage price change per unit of spread on the
# discounting. Booked with a real security spread, a one-basis-point bump
# either side gives it back by central difference: about four and a half
# years, close to the note's remaining life.
sd = hlx.bonds.frn_spread_duration(frn, market)
spread_note = note(security_spread="FRN-SPREAD")
h = 0.0001
up, centre, down = (
    spread_note.npv(market.with_security_spread("FRN-SPREAD", hlx.curves.SpreadCurve.flat(MARKET_DATE, bump)))
    for bump in (h, 0.0, -h)
)
bumped = (down - up) / (2.0 * h) / centre
print(f"spread duration  {sd:.6f}  by bump {bumped:.6f}")
assert abs(centre - value) < 1e-12, "a zero spread is the plain note"
assert abs(sd - bumped) < 1e-6
assert 0.0 < sd < years
