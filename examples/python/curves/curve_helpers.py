"""Curve helpers at the 2 November 2026 close: three sets of calibration instruments a rates desk builds by hand.

What it is
    A curve is solved from instruments the desk can quote. A helper (a calibration instrument)
    is one such instrument with its quote declared: a deposit, a future, a
    swap, a policy-meeting swap, a year-end turn, an FX swap, a basis swap. A
    recipe binds a quote sheet to calibration instruments for you; building them yourself is how
    a desk adds a convexity adjustment, a turn, or a curve no recipe lists. One
    market verb solves any list of calibration instruments and pins every curve they determine,
    reading which curves those are off the instruments themselves.

Convention
    USD SOFR: spot is two New York business days out; a SOFR future is quoted
    as 100 minus its rate over the three-month IMM period; a policy-meeting
    swap covers the window from the day after one FOMC decision to the day
    after the next; the year-end turn is the jump in overnight funding over the
    first business days of January. EUR cash collateralised in USD discounts on
    its own curve, quoted by EUR/USD FX swaps (forward points, in USD per EUR)
    to a year and by EUR/USD cross-currency basis swaps beyond.

What it shows
    1. a mix of SOFR deposits, futures and swaps matches the recipe bit
       for bit, and a futures convexity adjustment lowers the forward;
    2. a policy path solves into a step curve whose pillars carry the deciding
       meeting, and its risk reads per decision;
    3. a collateral curve from FX swaps and a basis swap, for EUR under a USD
       CSA, sits beside the EUR curve by the basis.

Market
    `USD_SOFR_LADDER`, `USD_SOFR_CLOSE`, `EUR_CLOSE` and `FX_SPOTS` from the
    shared `market` module. The convexity, the policy path, the turn, the FX
    swap points and the basis are made up for illustration, not a market
    record.

Run (from examples/python)
    python -m curves.curve_helpers
    cargo run -p helixio-examples --example curves-curve_helpers
"""

import datetime as dt

import helixio as hlx
from helixio.calibration import helpers
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_LADDER

D = dt.date
base = hlx.MarketContext(MARKET_DATE)
LADDER = USD_SOFR_LADDER

# Made-up data for illustration, not a market record.
CONVEXITY = 0.0003  # futures-over-forward, in rate, on each contract
MEET = "USD-SOFR-MeetingOIS"
DECEMBER = (D(2026, 12, 10), D(2026, 12, 31))  # the window after the 9 December decision, to the turn
TURN = (D(2026, 12, 31), D(2027, 1, 4))
LEVELS = [0.0372, 0.0350, 0.0350, 0.0335, 0.0335]  # after the 2nd to 6th decisions from here
TURN_JUMP = 0.0035
FX_POINTS = {"3M": 0.0042, "6M": 0.0083}  # EUR/USD forward points, USD per EUR
BASIS_2Y = -0.0011  # EUR/USD €STR-SOFR basis, on the EUR leg


def sofr_ladder(convexity):
    """The deposit, futures and swaps as calibration instruments, the meeting left out."""
    return [
        helpers.deposit("USD-SOFR-DEPO", MARKET_DATE, "1D", LADDER["USD-SOFR-DEPO"]["1D"]),
        *[
            helpers.future("USD-SOFR-3M-FUT", contract, price, convexity=convexity)
            for contract, price in LADDER["USD-SOFR-3M-FUT"].items()
        ],
        *hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, LADDER["USD-SOFR-OIS"]),
    ]


# --- 1. SOFR calibration instruments ------------------------------------------------------
# Cash at the front, futures in the first year, swaps behind: three families,
# one curve. Built by hand with no convexity, the calibration instruments are exactly what the
# recipe binds the same sheet to, so the two curves agree to the last bit of
# rounding. A future's daily margining makes its rate sit above the forward
# rate for the same period (the convexity bias), so a desk subtracts an
# adjustment before solving: the curve's forward over the contract falls by it.
# An OIS discounts and projects on one curve, so the solve pins both roles.
calibration_instruments = sofr_ladder(convexity=None)
market = base.with_curve_helpers(calibration_instruments)
recipe = base.with_recipe_quotes("USD", {k: v for k, v in LADDER.items() if k != MEET})
print("the SOFR calibration instruments determine:", market.contents())
assert sorted(market.contents()) == [("discount", "USD"), ("projection", "USD-SOFR")]
for calibration_instrument in calibration_instruments:
    value = calibration_instrument.instrument().npv(market)
    print(f"  {calibration_instrument.label():>6}  reprices to {value:+.1e}")
    assert abs(value) < 1e-9, f"{calibration_instrument.label()} must reprice"
labels = [calibration_instrument.label() for calibration_instrument in calibration_instruments]
assert labels == ["1D", *LADDER["USD-SOFR-3M-FUT"], *LADDER["USD-SOFR-OIS"]], "labelled as the desk quotes"
by_hand, by_recipe = market.curve("discount(USD)"), recipe.curve("discount(USD)")
for day in (D(2027, 6, 1), D(2031, 11, 6), D(2056, 11, 8)):
    assert abs(by_hand.discount(day) - by_recipe.discount(day)) < 1e-14, "the recipe is these calibration instruments"
june = (D(2027, 6, 16), D(2027, 9, 15))  # the JUN27 contract's period
adjusted = base.with_curve_helpers(sofr_ladder(convexity=CONVEXITY)).curve("discount(USD)")
raw_fwd, adj_fwd = by_hand.forward_rate(*june), adjusted.forward_rate(*june)
print(f"JUN27 forward {raw_fwd:.5%} raw, {adj_fwd:.5%} after {CONVEXITY * 1e4:.0f}bp convexity")
assert adj_fwd < raw_fwd, "the adjustment lowers the forward under the future"

# --- 2. The policy path ----------------------------------------------------------
# A policy rate sits at a level and moves on the day the committee decides, so
# a desk quotes the front of the curve as a path: one meeting-dated swap per
# FOMC window. An ordinal counts decisions from today (2 is the second); a
# pair of dates is an explicit window. The December window here stops at year
# end, where a turn calibration instrument takes over for the first business days of January:
# balance sheets shrink over the turn, so overnight funding jumps for those
# days, and the desk quotes the level plus the jump. A swap behind anchors the
# rest. The calibration instruments determine a step curve, flat between knots, whose knots
# carry what set them: the meeting, the turn, or nothing in particular.
path = [
    helpers.meeting(MEET, MARKET_DATE, DECEMBER, LEVELS[0]),
    helpers.turn(MEET, *TURN, LEVELS[0] + TURN_JUMP),
    *[helpers.meeting(MEET, MARKET_DATE, n, level) for n, level in enumerate(LEVELS, start=2)],
    *hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, {"2Y": 0.0345}),
]
step = base.with_curve_helpers(path)
curve = step.curve("discount(USD)")
print("\nthe step curve's knots:", curve.knot_tags())
print("the path's labels:", [calibration_instrument.label() for calibration_instrument in path])
assert curve.knot_tags() == ["meeting:FED", "turn"] + ["meeting:FED"] * len(LEVELS) + ["anon"]
before, across, after = (
    curve.forward_rate(D(2026, 12, 24), TURN[0]),
    curve.forward_rate(*TURN),
    curve.forward_rate(TURN[1], D(2027, 1, 11)),
)
print(f"forward into, across and out of the turn: {before:.4%}, {across:.4%}, {after:.4%}")
assert across > before and across > after, "the turn reads above both neighbours"
# Any window's swap prices at its level on the path: the third decision's is
# the second level quoted.
third = hlx.products.meeting_ois(MEET, MARKET_DATE, 3, fixed_rate=0.04)
dates = dict(third.contract_dates())
print(f"the third decision's window: {dates['effective']} to {dates['termination']}, par {third.par_rate(step):.4%}")
assert abs(third.par_rate(step) - LEVELS[1]) < 1e-9
# Risk reads per decision: a one-year swap's par ladder has one row per calibration instrument,
# the meetings, the turn and the swap, labelled as the path is.
one_year = hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, {"1Y": 0.036})[0].instrument()
ladder_book = hlx.Book().add("SOFR-1Y", one_year, 1e6)
ladder_book.attach_market(step)
ladder = ladder_book.report([hlx.risk.rates.PAR_LADDER])
print(ladder)
assert ladder.to_dict()["label"] == [calibration_instrument.label() for calibration_instrument in path]
try:
    base.with_curve_helpers(path, interpolation=hlx.curves.Interpolation.MonotoneConvex)
except ValueError as refused:
    print("another scheme:", refused)
    assert "log-linear" in str(refused)
else:
    raise AssertionError("a step curve cannot be log-linear")

# --- 3. A collateral curve from FX swaps and a basis swap ---------------------------
# EUR cash flows under a USD CSA earn the rate the USD collateral is
# remunerated at, translated into EUR, so they discount on their own curve:
# EUR-CSA-USD, not the €STR curve. The market that quotes it is the FX market.
# An FX swap's forward points are where covered interest parity puts the EUR
# discount factor given the USD one; past a year, cross-currency basis swaps
# take over, and the basis is the spread on the €STR leg that makes the swap
# fair. Both kinds solve the same key, so one set of calibration instruments determines it, on top of the
# USD and EUR curves the shared close already marks.
spot = next(rate for b, q, rate in FX_SPOTS if (b, q) == ("EUR", "USD"))
both = (
    base.with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
)
csa = [helpers.fx_swap("EUR-USD-FXSWAP", MARKET_DATE, t, spot=spot, points=p) for t, p in FX_POINTS.items()]
csa += [
    hlx.calibration.CalibrationInstrument.spread(pillar, instrument, basis)
    for pillar, instrument, basis in hlx.calibration.cross_currency_calibration_instruments(
        "EUR-USD-ESTR-SOFR-BASIS", MARKET_DATE, ["2Y"], [BASIS_2Y], 1.0, spot
    )
]
eur = both.with_curve_helpers(csa)
added = sorted(set(eur.contents()) - set(both.contents()))
print("\nthe collateral calibration instruments add:", added)
assert added == [("discount", "EUR-CSA-USD")]
for calibration_instrument in csa:
    assert abs(calibration_instrument.instrument().npv(eur)) < 1e-6, f"{calibration_instrument.label()} must reprice"
two_years = D(2028, 11, 6)
under_usd, own = eur.curve("discount(EUR-CSA-USD)").zero_rate(two_years), eur.curve("discount(EUR)").zero_rate(two_years)
print(f"2Y zero: EUR under a USD CSA {under_usd:.4%}, EUR on €STR {own:.4%}")
assert (under_usd < own) == (BASIS_2Y < 0), "the collateral curve sits off €STR by the basis"
print("every helper reprices on the curve it solved")
