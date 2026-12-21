"""A discount curve at the 2 November 2026 close: what it answers, what it is
made of, and what it remembers, in nine steps.

What it is
    The USD SOFR curve a desk marks from its closing par swaps, read the way
    every pricer reads it, then rebuilt from bare discount factors to show the
    choices a curve makes between and beyond its pillars, and what a solved
    curve keeps that a rebuilt one cannot.

Convention
    A discount factor P(t) is the value today of one unit of currency paid at
    t. It is the primitive: a zero rate and a forward are readings of it,
    continuously compounded on the curve's rate day count (ACT/365F unless
    told otherwise). The USD SOFR OIS curve both discounts USD cash
    collateralised in USD and projects SOFR, so one curve prices a SOFR swap.

What it shows
    1. one statement from the closing sheet to a curve, read at three dates;
    2. a zero rate and a forward are arithmetic on the factors;
    3. a curve built from dated factors returns them exactly at its pillars;
    4. the interpolation scheme decides only what is read between pillars;
    5. past its last pillar a curve holds its last forward;
    6. a flat curve is one continuously compounded rate;
    7. a swap struck at the curve's par rate is worth nothing on it;
    8. a solved curve carries the quotes it was solved from; a rebuilt one does not.
    9. a long zero-coupon bond separates base risk from terminal assumptions.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    rebuilt curves take their factors from the solved curve, so no data is
    invented here.

Run (from examples/python)
    python -m curves.discount_curves
    cargo run -p helixio-examples --example curves-discount_curves
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

#: The dates the curve is read at: one, three, five and ten years out.
DATES = [dt.date(2027, 11, 2), dt.date(2029, 11, 2), dt.date(2031, 11, 3), dt.date(2036, 11, 3)]


def years(start: dt.date, end: dt.date) -> float:
    """ACT/365F: the curve's own clock for rates."""
    return (end - start).days / 365.0


# --- 1. Mark the curve and read it ---------------------------------------------
# The USD recipe knows that a SOFR OIS discounts and projects on one curve, so
# the solved curve sits in the market under `discount(USD)`. Reading it at a
# date gives the factor, the zero rate to that date and, between two dates, the
# forward the curve implies for that window. A factor sits between zero and one
# and falls with time whenever rates are positive: money later is worth less.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
solved = market.curve("discount(USD)")
print(f"rate day count  {solved.rate_day_count()}  pillars {solved.parameter_count()}")
factors = [solved.discount(d) for d in DATES]
for d, factor in zip(DATES, factors):
    print(f"{d}  discount {factor:.10f}  zero {solved.zero_rate(d):.6%}")
forward_5y5y = solved.forward_rate(DATES[2], DATES[3])
print(f"5y5y forward    {forward_5y5y:.6%}")
assert solved.discount(MARKET_DATE) == 1.0, "a unit paid today is worth one"
assert all(0.0 < f < 1.0 for f in factors)
assert factors == sorted(factors, reverse=True), "factors fall with time"

# --- 2. Rates are readings of the factor ---------------------------------------
# A zero rate is minus the log factor over the year fraction; a forward is the
# fall in log factor between two dates over the time between them. Rebuilding
# both from `discount` is the same arithmetic the curve does, so they agree to
# round-off. A desk quotes rates, but a pricer only ever multiplies factors.
zero_5y = -math.log(solved.discount(DATES[2])) / years(MARKET_DATE, DATES[2])
by_hand = (math.log(factors[2]) - math.log(factors[3])) / years(DATES[2], DATES[3])
print(f"zero 5Y  curve {solved.zero_rate(DATES[2]):.10f}  by hand {zero_5y:.10f}")
print(f"5y5y     curve {forward_5y5y:.10f}  by hand {by_hand:.10f}")
assert abs(zero_5y - solved.zero_rate(DATES[2])) < 1e-14
assert abs(by_hand - forward_5y5y) < 1e-12

# --- 3. A curve from dated factors ---------------------------------------------
# The curve a desk receives from elsewhere, or keeps in a file, is a list of
# dated discount factors. Built from them, a curve returns each one exactly at
# its pillar and one at its reference date. Told to form rates on ACT/360, as
# money markets quote, it holds the same factors and rescales every rate by
# 360/365: the day count is how a rate is spoken, not what the curve is.
pillars = list(zip(DATES, factors))
rebuilt = hlx.curves.DiscountCurve(MARKET_DATE, pillars)
act360 = hlx.curves.DiscountCurve(MARKET_DATE, pillars, rate_day_count=hlx.dates.DayCountFraction.Act360)
print(f"rebuilt: {rebuilt.parameter_count()} pillars, {rebuilt.interpolation()}, rates {act360.rate_day_count()}")
for pillar, factor in pillars:
    assert rebuilt.discount(pillar) == factor, "a pillar returns its factor exactly"
    assert act360.discount(pillar) == factor
ratio = act360.zero_rate(DATES[1]) / rebuilt.zero_rate(DATES[1])
print(f"ACT/360 zero over ACT/365F zero  {ratio:.10f}")
assert abs(ratio - 360.0 / 365.0) < 1e-12

# --- 4. Interpolation decides what is read between pillars ---------------------
# The scheme is a value the curve is built with. Every scheme passes through
# the pillars, so they agree there and differ only between them. Log-linear
# draws the log factor on a straight line in time: the forward is flat within
# a segment, which is what a desk wants for hedging (a quote moves only its own
# segment). A cubic spline smooths the forward instead, so it moves within a
# segment. `read_log_df` asks a scheme the same question the curve asks, on
# year fractions and log factors.
Interpolation = hlx.curves.Interpolation
schemes = [
    Interpolation.LogLinear,
    Interpolation.MonotoneConvex,
    Interpolation.NaturalCubic,
    Interpolation.tension_spline(3.0),
    Interpolation.Kruger,
]
between = dt.date(2030, 11, 4)
curves = {s.code(): hlx.curves.DiscountCurve(MARKET_DATE, pillars, interpolation=s) for s in schemes}
for code, curve in curves.items():
    print(f"{code:<15} reads {between}: {curve.discount(between):.10f}")
    for pillar, factor in pillars:
        assert abs(curve.discount(pillar) - factor) < 1e-15, "every scheme reproduces every pillar"
readings = [curve.discount(between) for curve in curves.values()]
assert max(readings) - min(readings) > 1e-7, "the schemes differ between pillars"
(t1, f1), (t2, f2) = pillars[1], pillars[2]
w = (between - t1).days / (t2 - t1).days
assert abs(curves["loglinear"].discount(between) - f1 ** (1.0 - w) * f2**w) < 1e-14
early, late = (dt.date(2030, 1, 2), dt.date(2030, 7, 1)), (dt.date(2031, 1, 2), dt.date(2031, 7, 1))
flat_fwd = [curves["loglinear"].forward_rate(*window) for window in (early, late)]
cubic_fwd = [curves["naturalcubic"].forward_rate(*window) for window in (early, late)]
print(f"forwards in one segment  loglinear {flat_fwd}  naturalcubic {cubic_fwd}")
assert abs(flat_fwd[0] - flat_fwd[1]) < 1e-12, "log-linear: one forward per segment"
assert abs(cubic_fwd[0] - cubic_fwd[1]) > 1e-7, "a spline lets the forward move"
taus = [years(MARKET_DATE, d) for d, _ in pillars]
logs = [math.log(f) for _, f in pillars]
knots = math.exp(Interpolation.NaturalCubic.read_log_df(taus, logs, years(MARKET_DATE, between)))
assert abs(knots - curves["naturalcubic"].discount(between)) < 1e-14

# --- 5. Past the last pillar ---------------------------------------------------
# Beyond its last pillar a curve has nothing to interpolate towards, so it
# holds the forward of its last segment and the factor decays at that one
# rate. That is a choice, not a market view: the curve_pin example shows how a
# desk states a view out there instead.
last, previous = pillars[-1][0], pillars[-2][0]
tail = rebuilt.forward_rate(previous, last)
beyond = dt.date(2046, 11, 2)
expected = pillars[-1][1] * math.exp(-tail * years(last, beyond))
print(f"held forward {tail:.6%}: factor at {beyond} {rebuilt.discount(beyond):.10f}, by the forward {expected:.10f}")
assert abs(rebuilt.discount(beyond) - expected) < 1e-14

# --- 6. A flat curve ------------------------------------------------------------
# One continuously compounded zero rate and no pillars: the factor to t is
# exp(-r t). It carries no risk parameter of its own, which is why it is the
# first curve a notebook builds and never the one a desk risk-manages on.
flat = hlx.curves.DiscountCurve.flat(MARKET_DATE, 0.0385)
print(f"flat 3.85%: factor 5Y {flat.discount(DATES[2]):.10f}, parameters {flat.parameter_count()}")
assert abs(flat.discount(DATES[2]) - math.exp(-0.0385 * years(MARKET_DATE, DATES[2]))) < 1e-15
assert abs(flat.zero_rate(DATES[2]) - 0.0385) < 1e-15
assert flat.parameter_count() == 0

# --- 7. Price on the rebuilt curve ---------------------------------------------
# A curve filed as both the USD discount curve and the SOFR projection curve
# prices a SOFR swap. The par rate is the fixed rate that makes the swap worth
# nothing; a swap struck at it is worth nothing, and so is a swap built with
# that number typed in as its fixed rate.
on_rebuilt = hlx.MarketContext(MARKET_DATE).with_discount("USD", rebuilt).with_projection("USD-SOFR", rebuilt)
draft = hlx.templates.get("USD-SOFR-OIS").swap(MARKET_DATE).with_maturity("7Y").with_notional(25e6)
fair = draft.at_par(on_rebuilt)
par = fair.par_rate(on_rebuilt)
print(f"7Y par on the rebuilt curve {par:.6%}, value {fair.npv(on_rebuilt):.6f}")
assert abs(fair.npv(on_rebuilt)) < 1e-6
assert abs(draft.with_fixed_rate(par).build().npv(on_rebuilt)) < 1e-6

# --- 8. Provenance: what a solved curve remembers ------------------------------
# The solved curve carries its ladder: the quotes it reprices. That ladder is
# what turns pillar risk into risk per quote on the sheet. A curve rebuilt from
# the same factors has the same values at its pillars and no ladder, so a book
# on it can report DV01 (a parallel move) but refuses a par ladder: nothing
# records which quote each pillar came from.
swap = draft.with_fixed_rate(0.0390).build()


def book_on(curve):
    on = hlx.MarketContext(MARKET_DATE).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    book = hlx.Book().add("SOFR-7Y-RCV", swap, 1.0)
    book.attach_market(on)
    return book


ladder = book_on(solved).report([hlx.risk.rates.PAR_LADDER], as_of=MARKET_DATE).to_dict()
print("ladder on the solved curve:", dict(zip(ladder["label"], (round(v, 2) for v in ladder["value"]))))
assert ladder["label"] == list(USD_SOFR_CLOSE["USD-SOFR-OIS"]), "one row per quote on the sheet"
assert ladder["value"][ladder["label"].index("7Y")] < 0.0, "a receiver loses when its own quote rises"
try:
    book_on(rebuilt).report([hlx.risk.rates.PAR_LADDER], as_of=MARKET_DATE)
except hlx.NoLadderError as refused:
    print("rebuilt curve:", refused)
else:
    raise AssertionError("a rebuilt curve has no ladder")
dv01 = sum(book_on(rebuilt).report([hlx.risk.rates.DV01], as_of=MARKET_DATE).to_dict()["value"])
print(f"rebuilt curve DV01 {dv01:,.2f}")
assert dv01 < 0.0, "a receiver loses when rates rise"

# --- 9. A long zero-coupon bond --------------------------------------------
# Only redemption remains. Move one input at a time by 0.0001.
def redemption(base, last, ultimate, alpha):
    curve = hlx.curves.DiscountCurve.flat(MARKET_DATE, base).with_ultimate_forward(
        "2046-11-02", last, ultimate, alpha
    )
    return 100.0 * curve.discount("2086-11-02")


pv = redemption(0.03, 0.03, 0.04, 0.1)
print(f"60Y redemption {pv:.8f}")
for moved in [
    redemption(0.0301, 0.03, 0.04, 0.1),
    redemption(0.03, 0.0301, 0.04, 0.1),
    redemption(0.03, 0.03, 0.0401, 0.1),
    redemption(0.03, 0.03, 0.04, 0.1001),
]:
    assert moved < pv
    print(f"change {moved - pv:.8f}")
