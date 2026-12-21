"""Two curves that are not interpolated through quotes: a parametric curve
fitted to a bond universe, and a step curve that moves on policy dates, in
six steps.

What it is
    A government-bond desk smooths its universe with a Nelson-Siegel curve (and
    its six-number Svensson cousin) to see which bonds look rich or cheap; a
    short-end desk writes the overnight rate it expects as a step path, flat
    between central-bank decisions and lifted over the year-end turn.

Convention
    The bonds are Treasury-style bullets: semiannual coupons on ACT/ACT ICMA,
    quoted clean per 100 face. Nelson-Siegel writes the zero rate at t as
    level + slope * L(x) + hump * (L(x) - exp(-x)), with x = t / scale and
    L(x) = (1 - exp(-x)) / x. A step curve holds one instantaneous forward
    between consecutive knots; each knot is tagged with what happens there: a
    policy decision taking effect (`meeting:FED`), a turn of the year
    (`turn`), or nothing named (`anon`).

What it shows
    1. a fit is a handful of numbers, not one pillar per bond;
    2. the fitted zero rate is the Nelson-Siegel formula at those numbers;
    3. a smoother leaves each bond a misfit, which is the desk's rich/cheap signal;
    4. Svensson adds a second hump and nests Nelson-Siegel;
    5. a step curve compounds a policy path, and its forward between knots is the path;
    6. inside a window the forward does not move, and the knots keep their tags.

Market
    Built here, made-up data for illustration, not a market record: the bond
    universe and the policy path. The close date is the shared
    `MARKET_DATE`.

Run (from examples/python)
    python -m curves.parametric_and_step_curves
    cargo run -p helixio-examples --example curves-parametric_and_step_curves
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE

# Made-up data for illustration, not a market record: eight Treasury-style
# bullets as (issue, maturity, coupon, clean price).
UNIVERSE = [
    (dt.date(2025, 11, 30), dt.date(2027, 11, 30), 0.03625, 99.55),
    (dt.date(2025, 10, 31), dt.date(2028, 10, 31), 0.03500, 99.05),
    (dt.date(2026, 1, 31), dt.date(2030, 1, 31), 0.03875, 100.20),
    (dt.date(2025, 12, 31), dt.date(2031, 12, 31), 0.03750, 99.30),
    (dt.date(2026, 2, 15), dt.date(2034, 2, 15), 0.04000, 99.85),
    (dt.date(2026, 8, 15), dt.date(2036, 8, 15), 0.04125, 99.40),
    (dt.date(2025, 11, 15), dt.date(2045, 11, 15), 0.04625, 101.10),
    (dt.date(2026, 8, 15), dt.date(2056, 8, 15), 0.04500, 97.80),
]

# Made-up data for illustration, not a market record: the overnight path the
# desk expects, as (knot date, what happens there, rate up to that knot). Held
# to the 9 December decision (effective the 10th), cut, a premium over the
# year end, held again to the late-January decision, then lower.
PATH = [
    (dt.date(2026, 12, 10), "meeting:FED", 0.0388),
    (dt.date(2026, 12, 31), "turn", 0.0364),
    (dt.date(2027, 1, 4), "anon", 0.0415),
    (dt.date(2027, 1, 28), "meeting:FED", 0.0364),
    (dt.date(2027, 11, 1), "anon", 0.0341),
]


def years(d: dt.date) -> float:
    """ACT/365F from the close: the clock both curves read rates on."""
    return (d - MARKET_DATE).days / 365.0


# --- 1. Fit a Nelson-Siegel curve to the universe ------------------------------
# Eight prices, four parameters: a long-run level, a slope (short minus long),
# a hump in the belly and the maturity scale the slope and hump decay over.
# The fit weights each bond by the inverse of its duration, so a price error
# counts as the yield error it implies rather than in raw points.
bonds = [
    hlx.products.fixed_rate_bond("USD", issue, maturity, coupon=coupon, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma)
    for issue, maturity, coupon, _ in UNIVERSE
]
quotes = [(bond, price) for bond, (*_, price) in zip(bonds, UNIVERSE)]
curve, rows = hlx.curves.fit_bond_curve(MARKET_DATE, quotes, form=hlx.curves.FittedFormKind.NelsonSiegel)
level, slope, hump, scale = curve.natural()
print(f"Nelson-Siegel: {curve.parameter_count()} parameters for {len(quotes)} bonds")
print(f"  level {level:.6%}  slope {slope:+.6%}  hump {hump:+.6%}  scale {scale:.4f}y")
assert curve.parameter_count() == 4

# --- 2. The curve is the formula -----------------------------------------------
# A parametric curve has no pillars to read between: its zero rate at any date
# is the formula at the fitted numbers. Far out, both loadings decay like
# scale / t, so the zero rate tends to the level, which is why the level reads
# as the market's long-run rate.
ten = dt.date(2036, 11, 3)
x = years(ten) / scale
loading = (1.0 - math.exp(-x)) / x
formula = level + slope * loading + hump * (loading - math.exp(-x))
print(f"10Y zero  curve {curve.zero_rate(ten):.10f}  formula {formula:.10f}")
assert abs(curve.zero_rate(ten) - formula) < 1e-14
far = dt.date(2126, 11, 2)
assert abs(curve.zero_rate(far) - level) <= (abs(slope) + abs(hump)) * scale / years(far) + 1e-15

# --- 3. The misfit is the signal -----------------------------------------------
# Four numbers cannot reprice eight bonds, and are not meant to: the curve is
# the universe's fair shape, and each bond's distance from it is the desk's
# relative-value read. The misfit is model yield less market yield: positive
# means the curve yields more than the bond does, so the bond's price sits
# above the curve's (rich); negative, below it (cheap). Price falls as yield
# rises, so the sign of the yield misfit and of the price gap agree.
for row in rows:
    side = "rich" if row.yield_misfit > 0 else "cheap"
    print(f"  {row.maturity}  market {row.market_clean:7.3f}  model {row.model_clean:7.3f}  "
          f"misfit {row.yield_misfit * 1e4:+6.2f}bp  {side}")
assert [row.maturity for row in rows] == [maturity for _, maturity, _, _ in UNIVERSE]
assert any(abs(row.yield_misfit) > 1e-6 for row in rows), "a smoother does not reprice every bond"
for row in rows:
    if abs(row.yield_misfit) > 1e-9:
        assert (row.yield_misfit > 0) == (row.market_clean > row.model_clean), "price falls as yield rises"

# --- 4. Svensson: a second hump -------------------------------------------------
# Svensson adds a second hump with its own scale, six numbers in all, and with
# the second hump at zero it is Nelson-Siegel again. Desks reach for it when
# the long end bends the other way from the belly. Six numbers on eight bonds
# leave the duration-weighted solve nearly undetermined here, so this fit
# weights every bond equally: the weighting is a choice that changes the answer,
# and a desk states it beside the curve.
svensson, nss_rows = hlx.curves.fit_bond_curve(MARKET_DATE, quotes, form=hlx.curves.FittedFormKind.Svensson, weights=hlx.curves.FitWeights.Equal)
params = svensson.natural()
rms = {
    name: math.sqrt(sum(r.yield_misfit**2 for r in fit) / len(fit)) * 1e4
    for name, fit in (("nelson_siegel", rows), ("svensson", nss_rows))
}
# The misfits come out of an iterative fit, so they are printed to the
# precision its tolerance supports, not to the last bit of a float.
print(
    f"Svensson: {svensson.parameter_count()} parameters, level {params[0]:.6%}; "
    f"rms misfit nelson_siegel {rms['nelson_siegel']:.4f}bp svensson {rms['svensson']:.4f}bp"
)
assert svensson.parameter_count() == 6 and len(params) == 6

# --- 5. A step curve from a policy path ----------------------------------------
# Compound the path window by window into discount factors, one per knot, and
# build a step curve on them. The forward between two knots is then exactly
# the path's rate for that window: the curve is the desk's policy view, stated
# as a discount curve any pricer can read. The turn window carries a premium
# because balance sheets are scarce over the year end.
factors, factor, start = [], 1.0, MARKET_DATE
for end, _, rate in PATH:
    factor *= math.exp(-rate * (end - start).days / 365.0)
    factors.append(factor)
    start = end
step = hlx.curves.DiscountCurve.step_forward(MARKET_DATE, [(d, tag) for d, tag, _ in PATH], factors)
start = MARKET_DATE
for end, tag, rate in PATH:
    forward = step.forward_rate(start, end)
    print(f"  {start} -> {end} ({tag:<11})  forward {forward:.6%}  path {rate:.4%}")
    assert abs(forward - rate) < 1e-12, "between knots the forward is the path"
    start = end
for (end, _, _), f in zip(PATH, factors):
    assert abs(step.discount(end) - f) < 1e-15

# --- 6. Flat inside a window, tagged at its knots -------------------------------
# Inside a window the forward is the same whichever part of it is read: the
# rate only changes when something happens. The tags travel with the curve, so
# risk on a step curve reads by meeting and by turn, the way the desk thinks.
first = step.forward_rate(dt.date(2026, 11, 3), dt.date(2026, 11, 10))
second = step.forward_rate(dt.date(2026, 11, 30), dt.date(2026, 12, 7))
tags = step.knot_tags()
print(f"two weeks inside one window: {first:.8f} {second:.8f}; knots {tags}")
assert abs(first - second) < 1e-12
assert tags == [tag for _, tag, _ in PATH]
