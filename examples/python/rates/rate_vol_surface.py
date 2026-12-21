"""Loading a rates vol grid at the 2 November 2026 close, in seven steps.

What it is
    A rates desk marks its option market as grids of implied vols: an
    at-the-money swaption grid (option expiry down the side, swap tenor
    across the top), a cap smile (expiry by strike), and a swaption cube
    (expiry by tenor by strike offset from the at-the-money forward). This
    example loads each the way a desk's end-of-day file arrives, reads it the
    way the pricers read it, and pins it on the market.

Convention
    Rates vols are quoted as normal (Bachelier, basis-point) vols, because
    rates can be low or negative; lognormal (Black) vols survive in some
    legacy books. The convention is part of the data: the same numbers under
    the other convention are a different market. Expiries and tenors are in
    years. Between nodes a vol is read linearly in vol across the tenor (and
    strike) axis and linearly in total variance (vol^2 x expiry) across the
    expiry axis, so the variance to each date never decreases; beyond the
    grid's edges the edge vol is held flat.

What it shows
    1. an ATM swaption grid: a node reads back its quote;
    2. between nodes: linear in tenor, linear in total variance in expiry;
    3. beyond the edges: the edge vol, flat;
    4. normal or lognormal: equivalent quotes give the same ATM price;
    5. a cap smile: a strike reads linearly between quoted strikes;
    6. a swaption cube on spreads to the forward;
    7. both surfaces pinned on one market, each product reading its own.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module, to
    give the forwards. Every vol grid below is made-up data for illustration,
    not a market record.

Run (from examples/python)
    python -m rates.rate_vol_surface
    cargo run -p helixio-examples --example rates-rate_vol_surface
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record.
# The ATM swaption grid as the file arrives: one row per option expiry, one
# column per swap tenor, normal vols in decimal (0.0104 is 104bp a year).
EXPIRIES = [0.5, 1.0, 2.0, 5.0]
TENORS = [2.0, 5.0, 10.0]
ATM = [
    [0.0109, 0.0102, 0.0094],
    [0.0110, 0.0104, 0.0096],
    [0.0108, 0.0103, 0.0096],
    [0.0101, 0.0098, 0.0092],
]
# A cap smile on the quarterly index: one row per expiry, one column per
# absolute strike.
SMILE_EXPIRIES = [1.0, 3.0]
STRIKES = [0.0300, 0.0375, 0.0450]
SMILE = [[0.0112, 0.0103, 0.0107], [0.0109, 0.0101, 0.0104]]
# A swaption cube: per expiry, per tenor, a row over spreads to the forward.
CUBE_EXPIRIES = [1.0, 5.0]
CUBE_TENORS = [2.0, 10.0]
SPREADS = [-0.0100, 0.0, 0.0100]
CUBE = [
    [[0.0118, 0.0110, 0.0114], [0.0103, 0.0096, 0.0099]],
    [[0.0109, 0.0101, 0.0105], [0.0098, 0.0092, 0.0095]],
]


def linear(nodes, values, x):
    """Linear in x between nodes, flat beyond the outer ones."""
    if x <= nodes[0]:
        return values[0]
    if x >= nodes[-1]:
        return values[-1]
    hi = next(i for i, n in enumerate(nodes) if n > x)
    w = (x - nodes[hi - 1]) / (nodes[hi] - nodes[hi - 1])
    return values[hi - 1] + (values[hi] - values[hi - 1]) * w


def in_variance(t0, v0, t1, v1, t):
    """Linear in total variance between two expiries."""
    w = (t - t0) / (t1 - t0)
    return math.sqrt((v0 * v0 * t0 * (1.0 - w) + v1 * v1 * t1 * w) / t)


# --- 1. Load the ATM swaption grid -----------------------------------------------
# The surface takes the file's axes and rows as they stand and the convention
# they were quoted in. At a node it reads back the quote itself: nothing is
# smoothed or refitted on the way in.
atm = hlx.vols.RateVolSurface(EXPIRIES, TENORS, ATM, hlx.vols.VolConvention.Normal)
node = atm.vol(1.0, 5.0)
print(f"expiries {atm.expiries()}  tenors {atm.tenors()}")
print(f"1Y x 5Y node {node * 1e4:.1f}bp")
assert node == ATM[1][1]
assert list(atm.expiries()) == EXPIRIES and list(atm.tenors()) == TENORS

# --- 2. Between nodes ------------------------------------------------------------
# A 3Y option on a 7Y swap sits inside four nodes. Across tenor the read is
# linear in vol; across expiry it is linear in total variance, which keeps the
# variance to a later date at least the variance to an earlier one (a calendar
# arbitrage otherwise). Linear in vol across expiry would give another number.
between = atm.vol(3.0, 7.0)
column = [linear(TENORS, row, 7.0) for row in ATM]
print(f"3Y x 7Y {between * 1e4:.2f}bp")
assert abs(between - in_variance(EXPIRIES[2], column[2], EXPIRIES[3], column[3], 3.0)) < 1e-15
assert abs(between - linear(EXPIRIES, column, 3.0)) > 1e-8, "not linear in vol across expiry"

# --- 3. Beyond the edges ---------------------------------------------------------
# Short of the first expiry, past the last, and outside the tenor axis, the
# read is the edge node's vol: no slope is invented where nothing is quoted.
probes = [(0.25, 5.0), (10.0, 5.0), (1.0, 1.0), (1.0, 30.0), (0.25, 30.0)]
edges = [atm.vol(expiry, tenor) for expiry, tenor in probes]
for (expiry, tenor), vol in zip(probes, edges):
    print(f"  {expiry:5.2f}Y x {tenor:4.1f}Y  {vol * 1e4:6.1f}bp")
assert edges == [ATM[0][1], ATM[3][1], ATM[1][0], ATM[1][2], ATM[0][2]]

# --- 4. Normal or lognormal ------------------------------------------------------
# A lognormal vol is relative to the rate's level: sigma_N ~ sigma_LN x F at the
# money. Quote the 1Y5Y as a lognormal vol, divide the grid by the forward,
# and the at-the-money payer prices (with Black now, not Bachelier) to within
# a fraction of a percent of the normal price: the same market, two units.
curves = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
sofr = hlx.templates.get("USD-SOFR-OIS")
forward = sofr.swap(MARKET_DATE).with_maturity("1Y5Y").with_notional(1e6).with_fixed_rate(0.0).build().par_rate(curves)
underlying = sofr.swap(MARKET_DATE).with_maturity("1Y5Y").with_notional(25e6).with_fixed_rate(forward).build()
option = hlx.products.european_swaption(underlying, dt.date(2027, 11, 2), strike=forward, side=hlx.products.Side.Payer)
lognormal = hlx.vols.RateVolSurface(EXPIRIES, TENORS, [[v / forward for v in row] for row in ATM], hlx.vols.VolConvention.Lognormal)
as_normal = option.npv(curves.with_swaption_vols("USD", atm))
as_lognormal = option.npv(curves.with_swaption_vols("USD", lognormal))
print(f"ATM 1Y5Y payer: normal {as_normal:,.2f}  lognormal {as_lognormal:,.2f}")
assert abs(as_lognormal - as_normal) < 0.01 * as_normal

# --- 5. A cap smile ------------------------------------------------------------------
# Caps trade at many strikes, so their grid carries a strike axis: one row
# per expiry over absolute strikes, on one index tenor (a quarter). A strike
# reads linearly in vol between quoted strikes and flat beyond them; across
# expiry, linear in total variance as before.
smile = hlx.vols.RateVolSurface.smile(SMILE_EXPIRIES, 0.25, STRIKES, SMILE, "normal")
reads = {k: smile.vol(1.0, 0.25, k) for k in (0.0200, 0.0340, 0.0400, 0.0600)}
for k, vol in reads.items():
    print(f"  1Y caplet at {k:.2%}  {vol * 1e4:6.2f}bp")
for k, vol in reads.items():
    assert abs(vol - linear(STRIKES, SMILE[0], k)) < 1e-15
at_2y = smile.vol(2.0, 0.25, 0.0400)
expected = in_variance(1.0, linear(STRIKES, SMILE[0], 0.04), 3.0, linear(STRIKES, SMILE[1], 0.04), 2.0)
assert abs(at_2y - expected) < 1e-15

# --- 6. A swaption cube --------------------------------------------------------------
# A swaption cube is quoted at spreads to each swap's own at-the-money forward,
# not at absolute strikes: "+100bp" means a different rate for every expiry
# and tenor. The surface records which axis it carries, because the numbers
# alone cannot tell a 1% strike from a 100bp spread, and a read must name the
# offset: one without it is refused.
cube = hlx.vols.RateVolSurface.cube(
    CUBE_EXPIRIES, CUBE_TENORS, SPREADS, CUBE, hlx.vols.VolConvention.Normal, hlx.vols.StrikeAxis.SpreadToAtm
)
at_spread = cube.vol(1.0, 6.0, 0.0050)
per_tenor = [linear(SPREADS, cell, 0.0050) for cell in CUBE[0]]
print(f"cube axis {cube.strike_axis()}; 1Y x 6Y at +50bp {at_spread * 1e4:.2f}bp")
assert cube.strike_axis() == hlx.vols.StrikeAxis.SpreadToAtm
assert abs(at_spread - linear(CUBE_TENORS, per_tenor, 6.0)) < 1e-15
try:
    cube.vol(1.0, 6.0)
except ValueError as refused:
    print("a read with no offset:", refused)
else:
    raise AssertionError("a cube read must name its offset")

# --- 7. Pin both surfaces and price ---------------------------------------------
# A currency carries a swaption surface and a cap surface side by side; each
# product reads its own. A cap at 4.00% off the smile is the cap off the
# smile's 4.00% column: the smile is a surface per strike.
market = curves.with_swaption_vols("USD", atm).with_cap_vols("USD", smile)
assert market.swaption_vols("USD").vol(3.0, 7.0) == between
assert market.cap_vols("USD").vol(2.0, 0.25, 0.0400) == at_2y
column_4 = hlx.vols.RateVolSurface(
    SMILE_EXPIRIES, [0.25], [[linear(STRIKES, row, 0.04)] for row in SMILE], hlx.vols.VolConvention.Normal
)
cap = hlx.products.interest_rate_cap_floor(
    "USD-SOFR", dt.date(2026, 11, 4), dt.date(2029, 11, 5),
    notional=25e6, strike=0.0400, kind=hlx.products.CapFloorKind.Cap, frequency=hlx.dates.Frequency.Quarterly,
)
off_smile = cap.npv(market)
off_column = cap.npv(curves.with_cap_vols("USD", column_4))
print(f"ATM 1Y5Y payer {option.npv(market):,.2f}; 3Y cap at 4.00% {off_smile:,.2f}")
assert option.npv(market) == as_normal
assert abs(off_smile - off_column) < 1e-6, "the smile at 4.00% is its 4.00% column"
