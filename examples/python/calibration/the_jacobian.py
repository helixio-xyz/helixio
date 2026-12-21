"""The Jacobian of a calibration: how each pillar moves with each quote.

What it is
    A solved curve's pillars are functions of the quotes it was solved from.
    The Jacobian holds their derivatives: row i is pillar i's log discount
    factor, column j is quote j. It is what turns risk to the curve (how a
    trade moves when one pillar's zero rate moves) into risk to the quotes the
    desk can actually trade and hedge with (how it moves when one par swap
    rate moves). Desks call this mapping "zero to par".

Convention
    USD SOFR OIS, one curve that discounts USD and projects SOFR, log-linear
    in the discount factor. Zero rates are continuously compounded on
    Act/365F from the close. A bucketed pillar risk (`DV01_LADDER`) is the
    value change for a one basis point rise in that pillar's zero rate, split
    by the role the curve plays (discount, projection); a par ladder
    (`PAR_LADDER`) is the value change for a one basis point rise in one
    quote, the curve re-solved.

What it shows
    1. one row per pillar and one column per quote;
    2. the bootstrap's shape: lower triangular, negative on the diagonal;
    3. a column is what re-solving after a small bump of its quote moves;
    4. zero risk mapped through the Jacobian is the par ladder, exactly;
    5. the par ladder agrees with bumping the quote and re-marking.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    7Y receiver's terms are made up for illustration.

Run (from examples/python)
    python -m calibration.the_jacobian
    cargo run -p helixio-examples --example calibration-the_jacobian
"""

from math import log

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

calibration = hlx.calibration
QUOTES = USD_SOFR_CLOSE["USD-SOFR-OIS"]
TENORS = list(QUOTES)


def solve(quotes):
    """The SOFR curve solved from `quotes`, and the market it is filed in."""
    calibration_instruments = calibration.par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, quotes)
    # Filed through the helpers, the one curve sits under both its roles and
    # keeps the ladder it was solved from, so risk can be read per quote.
    return calibration.curve(MARKET_DATE, calibration_instruments), hlx.MarketContext(MARKET_DATE).with_curve_helpers(calibration_instruments)


# --- 1. Rows are pillars, columns are quotes -----------------------------------
# Twelve quotes solve twelve pillars, so the matrix is square. The trade whose
# risk we map is a made-up 7Y receiver of 50mm at 3.90%, the desk's position.
solved, market = solve(QUOTES)
jacobian = solved.jacobian()
size = len(jacobian)
print(f"Jacobian: {size} rows (pillars) x {len(jacobian[0])} columns (quotes)")
assert size == len(TENORS) and all(len(row) == size for row in jacobian)
sofr = hlx.templates.get("USD-SOFR-OIS")
receiver = sofr.swap(MARKET_DATE).with_maturity("7Y").with_notional(50e6).with_fixed_rate(0.0390).build()
book = hlx.Book().add("SOFR-7Y-RCV", receiver, 1.0)
book.attach_market(market)
rows = book.report([hlx.risk.rates.DV01_LADDER, hlx.risk.rates.PAR_LADDER]).to_dict()
par = [i for i, m in enumerate(rows["measure"]) if m == "PAR_LADDER"]
# The par ladder dates each row at the pillar its quote solves.
pillars = [rows["date"][i] for i in par]
assert [rows["label"][i] for i in par] == TENORS

# --- 2. The shape of a bootstrap -----------------------------------------------
# A pillar depends only on its own quote and the ones before it (the 2Y swap
# never reads past two years), so nothing sits above the diagonal. A higher par
# rate means a lower discount factor at its own pillar, so the diagonal is
# negative. Below the diagonal the entries are small and of either sign: raising
# an earlier quote lowers the early factors, and a later pillar compensates.
above = sum(1 for i in range(size) for j in range(i + 1, size) if jacobian[i][j] != 0.0)
negative = sum(1 for i in range(size) if jacobian[i][i] < 0.0)
print(f"entries above the diagonal: {above}; negative diagonal entries: {negative} of {size}")
assert above == 0, "lower triangular"
assert negative == size, "a higher quote lowers its own pillar"

# --- 3. A column is a bump ------------------------------------------------------
# Raise the 5Y quote by a hundredth of a basis point and solve again. Every
# pillar's log discount factor moves by its entry in the 5Y column times the
# bump, to first order; the pillars before 5Y do not move at all.
five = TENORS.index("5Y")
step = 1e-6
_, bumped = solve({**QUOTES, "5Y": QUOTES["5Y"] + step})
for i, pillar in enumerate(pillars):
    base = log(market.curve("discount(USD)").discount(pillar))
    moved = (log(bumped.curve("discount(USD)").discount(pillar)) - base) / step
    if i == five:
        print(f"d ln D(5Y) / d q(5Y): Jacobian {jacobian[i][five]:.6f}, re-solved {moved:.6f}")
    assert abs(moved - jacobian[i][five]) < 1e-4, f"column 5Y at pillar {TENORS[i]}"
    if i < five:
        assert moved == 0.0, "a bump never moves an earlier pillar"

# --- 4. From zero risk to par risk ---------------------------------------------
# The pillar risk is per basis point of a pillar's zero rate z_i, and
# ln D_i = -z_i t_i, so a quote bump dq moves z_i by -J[i][j] dq / t_i. Sum
# that over the pillars (both roles: the curve discounts and projects) and the
# zero ladder becomes the par ladder. This is the chain rule the risk engine
# runs; done by hand it agrees to round-off.
zero = {pillar: 0.0 for pillar in pillars}
for i, measure in enumerate(rows["measure"]):
    if measure == "DV01_LADDER":
        zero[rows["date"][i]] += rows["value"][i]
years = [(p - MARKET_DATE).days / 365.0 for p in pillars]
for j, i_par in enumerate(par):
    mapped = sum(zero[pillars[i]] * -jacobian[i][j] / years[i] for i in range(size))
    ladder = rows["value"][i_par]
    assert abs(mapped - ladder) <= 1e-9 * max(1.0, abs(ladder)), f"{TENORS[j]} maps to its ladder row"
    print(f"{TENORS[j]:>4}  par ladder {ladder:12.2f}  zero risk through the Jacobian {mapped:12.2f}")

# --- 5. The ladder is a re-mark ----------------------------------------------------
# What the ladder promises: raise the 7Y quote one basis point, re-solve the
# curve, revalue. The receiver loses about its 7Y row; the rest is convexity.
seven = TENORS.index("7Y")
_, up = solve({**QUOTES, "7Y": QUOTES["7Y"] + 1e-4})
pnl = receiver.npv(up) - receiver.npv(market)
ladder_7y = rows["value"][par[seven]]
print(f"7Y quote +1bp: P&L {pnl:,.2f} against the 7Y ladder row {ladder_7y:,.2f}")
assert pnl < 0.0, "a receiver loses when its own tenor's quote rises"
assert abs(pnl - ladder_7y) <= 0.01 * abs(ladder_7y), "first order within convexity"
