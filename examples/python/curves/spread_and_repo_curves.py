"""Spread curves: what an issuer's discounting adds over its currency's curve,
and what a repo trade's financing adds over the overnight curve, in six steps.

What it is
    Two curves that never stand alone. A security spread curve marks how much
    more an issuer's bonds discount than the curve their currency is priced
    on. A repo spread curve marks general collateral (GC) financing as a
    spread to SOFR, and a bond trading special as a further spread to GC.

Convention
    A security spread is continuously compounded on ACT/365F: its factor to a
    date is exp(-s t), multiplying the base curve's factor. Repo is a money-
    market rate: simple, on ACT/360, so a repo spread adds in simple-rate
    space, 1/P = 1/P_base + s * tau. Both are dated marks, linear in time
    between their pillars and flat outside them.

What it shows
    1. a flat spread is one number and no risk parameter;
    2. a dated spread interpolates linearly in time and holds flat outside;
    3. filed under a security, the spread multiplies the base curve's factor;
    4. GC and a special are marked as spreads, each over its own base;
    5. the market records which base each repo curve sits over;
    6. along the chain the spreads add to the base in 1/P, and a special finances cheaper.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module for
    the base curve. The issuer spreads and repo marks are made up here.

Run (from examples/python)
    python -m curves.spread_and_repo_curves
    cargo run -p helixio-examples --example curves-spread_and_repo_curves
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

ONE, THREE, FIVE = dt.date(2027, 11, 2), dt.date(2029, 11, 2), dt.date(2031, 11, 3)
SIX_MONTHS = dt.date(2027, 5, 3)

# Made-up data for illustration, not a market record: a fictional issuer's
# spread (85bp at one year, 140bp at five), its flat 120bp read, and the repo
# marks: GC 4bp under SOFR at one week and 8bp under at one year, and one
# Treasury issue special, 45bp under GC.
ISSUER = "NORTHWIND-2031"
ISSUER_SPREADS = [(ONE, 0.0085), (FIVE, 0.0140)]
FLAT_SPREAD = 0.0120
GC_MARKS = [(dt.date(2026, 11, 9), -0.0004), (ONE, -0.0008)]
SPECIAL_MARKS = [(ONE, -0.0045)]


def years(d: dt.date) -> float:
    """ACT/365F from the close, the clock a security spread compounds on."""
    return (d - MARKET_DATE).days / 365.0


def accrual(d: dt.date) -> float:
    """ACT/360 from the close, the money-market clock repo accrues on."""
    return (d - MARKET_DATE).days / 360.0


# --- 1. A flat spread --------------------------------------------------------
# One spread for every date: the issuer's bonds discount 120bp over the base
# whatever their maturity. It has no pillars, so it carries no risk of its own:
# a book on it shows no spread risk until the spread is dated.
flat = hlx.curves.SpreadCurve.flat(MARKET_DATE, FLAT_SPREAD)
print(f"flat 120bp: factor 5Y {flat.discount(FIVE):.10f}  exp(-s t) {math.exp(-FLAT_SPREAD * years(FIVE)):.10f}")
assert abs(flat.discount(FIVE) - math.exp(-FLAT_SPREAD * years(FIVE))) < 1e-15
assert flat.discount(MARKET_DATE) == 1.0

# --- 2. A dated spread ---------------------------------------------------------
# A credit desk marks an issuer's spread by tenor, usually rising with
# maturity: more time, more chance of trouble. Between pillars the spread is a
# straight line in time; before the first and after the last it is flat, so a
# 20-year bond of a five-year-marked issuer discounts at the five-year spread.
dated = hlx.curves.SpreadCurve(MARKET_DATE, ISSUER_SPREADS)
weight = (years(THREE) - years(ONE)) / (years(FIVE) - years(ONE))
by_line = ISSUER_SPREADS[0][1] + weight * (ISSUER_SPREADS[1][1] - ISSUER_SPREADS[0][1])
print(f"dated: spread 3Y {dated.spread(THREE):.8f}  by the line {by_line:.8f}  factor 3Y {dated.discount(THREE):.10f}")
assert abs(dated.spread(THREE) - by_line) < 1e-15
assert dated.spread(dt.date(2046, 11, 2)) == ISSUER_SPREADS[-1][1], "flat after the last pillar"
assert dated.spread(dt.date(2027, 1, 4)) == ISSUER_SPREADS[0][1], "flat before the first"
assert abs(dated.discount(THREE) - math.exp(-dated.spread(THREE) * years(THREE))) < 1e-15

# --- 3. Over a base ------------------------------------------------------------
# Filed under the security's key, the spread does not replace the USD curve; a
# bond naming the security discounts on the USD curve's factor times the
# spread's. So a positive spread always discounts more: the issuer's dollar
# later is worth less than a collateralised dollar later.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_security_spread(ISSUER, dated)
)
for role, key in market.contents():
    print(f"  {role:<16} {key}")
base_3y = market.curve("discount(USD)").discount(THREE)
risky_3y = base_3y * dated.discount(THREE)
print(f"3Y factor: SOFR {base_3y:.10f}  {ISSUER} {risky_3y:.10f}")
assert risky_3y < base_3y
assert any(ISSUER in key for _, key in market.contents()), "the spread is filed under the security"

# --- 4. Repo marks --------------------------------------------------------------
# A repo desk lends cash against bonds. General collateral, any Treasury, trades
# a few basis points under SOFR. A bond in demand (to deliver into a short, or
# cheapest to deliver into a future) trades special: lenders of that bond accept
# a lower rate on the cash, so its repo sits well under GC.
gc = hlx.curves.RepoSpreadCurve(MARKET_DATE, GC_MARKS)
special = hlx.curves.RepoSpreadCurve(MARKET_DATE, SPECIAL_MARKS)
print(f"repo day count {gc.day_count()}; GC at 6M {gc.spread(SIX_MONTHS):+.6f}; special {special.spread(SIX_MONTHS):+.6f}")
assert gc.spread(dt.date(2026, 11, 3)) == GC_MARKS[0][1] and gc.spread(dt.date(2028, 11, 2)) == GC_MARKS[-1][1]
assert GC_MARKS[-1][1] < gc.spread(SIX_MONTHS) < GC_MARKS[0][1], "between two marks, between their values"

# --- 5. The chain of bases ------------------------------------------------------
# GC is marked over the SOFR discount curve, and the special over GC: when GC
# moves, the special moves with it, which is how the desk marks it. The market
# records each curve's base so a pricer resolves the whole chain.
market = (
    market
    .with_repo_spread("USGC", gc, "discount(USD)")
    .with_repo_spread("UST-2036", special, "repo(USGC)")
)
print(f"repo(USGC) over {market.repo_base('USGC')}; repo(UST-2036) over {market.repo_base('UST-2036')}")
assert market.repo_base("USGC") == "discount(USD)"
assert market.repo_base("UST-2036") == "repo(USGC)"

# --- 6. Compose the chain -------------------------------------------------------
# Each key stores only its own spread: its factor alone is 1/(1 + s tau). The
# factor a trade financed on the special reads, `repo_discount`, resolves the
# chain: the spreads add to the base in 1/P, as simple rates do. A negative
# spread lowers 1/P, so a special's factor sits above the base's: cash lent
# against a special bond costs less, which is what "special" means.
base_6m = market.curve("discount(USD)").discount(SIX_MONTHS)
stored = market.curve("repo(USGC)").discount(SIX_MONTHS)
special_6m = market.repo_discount("UST-2036", SIX_MONTHS)
gc_6m = market.repo_discount("USGC", SIX_MONTHS)
composed = 1.0 / (1.0 / base_6m + (gc.spread(SIX_MONTHS) + special.spread(SIX_MONTHS)) * accrual(SIX_MONTHS))
print(f"6M factor: SOFR {base_6m:.10f}  GC {gc_6m:.10f}  special {special_6m:.10f}  by hand {composed:.10f}")
assert abs(1.0 / stored - (1.0 + gc.spread(SIX_MONTHS) * accrual(SIX_MONTHS))) < 1e-15
assert abs(special_6m - composed) < 1e-15
assert base_6m < gc_6m < special_6m, "each step down the chain finances more cheaply"
