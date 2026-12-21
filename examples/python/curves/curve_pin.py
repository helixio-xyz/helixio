"""Pin a curve node past the last quote, where no swap reaches, in six steps.

What it is
    A USD SOFR curve solved from the closing swaps stops at the 30-year quote;
    past it the curve only extrapolates. A desk pricing a 40- or 50-year
    liability (a pension, an insurance book) needs a view out there, so it
    states one: a priced calibration instrument on the curve's own reading at a date, solved
    with the swaps. This example pins the 50-year zero rate and shows what
    changes and what does not.

Convention
    USD SOFR OIS par swaps, one calibration instrument per quote, solved log-linear in the
    discount factor. A `CurvePin` is an instrument whose "price" is the
    curve's own reading at its date (a zero rate, continuously compounded on
    ACT/365F, or a discount factor), so a calibration instrument on it holds the curve at that
    reading as a swap calibration instrument holds it at par.

What it shows
    1. one par calibration instrument per quote on the sheet;
    2. unpinned, the curve past its last quote holds its last forward;
    3. a pin is one more calibration instrument, solved with the swaps;
    4. the pinned curve reads the pin and still reprices every swap, unchanged inside the quotes;
    5. a pin on the discount factor at the same level is the same curve;
    6. a swap reaching past the quotes is valued on the pin's view of the long end.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    50-year view is made up here.

Run (from examples/python)
    python -m curves.curve_pin
    cargo run -p helixio-examples --example curves-curve_pin
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

calibration = hlx.calibration
SOFR = USD_SOFR_CLOSE["USD-SOFR-OIS"]
# Made-up data for illustration, not a market record: the desk's view of the
# 50-year zero rate, below the 30-year swap, as long-dated demand from pension
# funds holds the very long end down.
FAR, VIEW = dt.date(2076, 11, 2), 0.0372


def market_on(curve):
    """A market that discounts USD and projects SOFR on one solved curve."""
    return hlx.MarketContext(MARKET_DATE).with_discount("USD", curve).with_projection("USD-SOFR", curve)


# --- 1. One calibration instrument per quote ---------------------------------------------------------
# A calibration instrument pairs a pillar date with an instrument and the quote it must reprice
# to. For par swaps the pillar is the swap's maturity and the quote its par
# rate: the solve finds the factor at each pillar that makes that swap worth
# nothing. Twelve quotes, twelve calibration instruments, twelve pillars.
calibration_instruments = calibration.par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, list(SOFR.items()))
last = calibration_instruments[-1].pillar()
print(f"{len(calibration_instruments)} calibration instruments, last pillar {last}")
assert len(calibration_instruments) == len(SOFR)

# --- 2. Unpinned: the last forward, held -----------------------------------------
# Solved from the swaps alone, the curve past its last pillar holds its last
# segment's forward. That is an extrapolation rule, not a market view: whatever
# the 20-30 year forward happens to be is assumed to run for ever.
unpinned = calibration.curve(MARKET_DATE, list(calibration_instruments)).curve()
tail = unpinned.forward_rate(calibration_instruments[-2].pillar(), last)
beyond = unpinned.forward_rate(last, FAR)
print(f"unpinned: 20Y-30Y forward {tail:.6%}, 30Y-50Y forward {beyond:.6%}, 50Y zero {unpinned.zero_rate(FAR):.6%}")
assert abs(tail - beyond) < 1e-12

# --- 3. A pin is one more calibration instrument --------------------------------------------------
# The pin is a priced calibration instrument on the curve's own 50-year zero rate, quoted at the
# view. The solve treats it like any calibration instrument: one more pillar, at the pin's date,
# found so the pin "reprices". Solved together, the swaps and the pin share one
# Newton system, so the pin never fights a quote.
pin = calibration.CalibrationInstrument.priced(FAR, hlx.products.curve_pin("USD", FAR, hlx.products.CurveReading.ZeroRate), VIEW, 1.0)
pinned = calibration.curve(MARKET_DATE, list(calibration_instruments) + [pin]).curve()
print(f"pinned: {pinned.parameter_count()} pillars, 50Y zero {pinned.zero_rate(FAR):.6%}")
assert pinned.parameter_count() == len(calibration_instruments) + 1

# --- 4. What the pin changes and what it does not ------------------------------
# The pinned curve reads the view at the pin, and every swap on the sheet still
# prices to nothing on it. Inside the last quote the curve is the same curve:
# log-linear segments are local, so a pillar past the last quote moves only the
# segment it closes.
market = market_on(pinned)
worst = max(abs(calibration_instrument.instrument().npv(market)) for calibration_instrument in calibration_instruments)
ten = calibration_instruments[list(SOFR).index("10Y")].pillar()
print(f"largest swap value {worst:.2e}; 10Y factor unpinned {unpinned.discount(ten):.12f} pinned {pinned.discount(ten):.12f}")
assert abs(pinned.zero_rate(FAR) - VIEW) < 1e-12
assert worst < 1e-6
assert abs(pinned.discount(ten) - unpinned.discount(ten)) < 1e-12

# --- 5. The same pin, read as a factor --------------------------------------------
# A pin may state the discount factor instead of the zero rate. Stated at the
# factor the zero-rate pin produced, it holds the curve at the same point, so
# the two solves are the same curve: a zero rate and a factor are two readings
# of one number.
factor = pinned.discount(FAR)
as_factor = calibration.CalibrationInstrument.priced(FAR, hlx.products.curve_pin("USD", FAR, hlx.products.CurveReading.DiscountFactor), factor, 1.0)
by_factor = calibration.curve(MARKET_DATE, list(calibration_instruments) + [as_factor]).curve()
print(f"pinned by factor {factor:.10f}: 40Y zero {by_factor.zero_rate(dt.date(2066, 11, 2)):.8%} "
      f"vs {pinned.zero_rate(dt.date(2066, 11, 2)):.8%}")
assert abs(by_factor.zero_rate(dt.date(2066, 11, 2)) - pinned.zero_rate(dt.date(2066, 11, 2))) < 1e-12

# --- 6. A swap past the quotes ----------------------------------------------------
# A 40-year swap has no quote; it is valued entirely on the long end the desk
# chose. Struck at par on the unpinned curve, it is not at par on the pinned
# one: where the pin lowers the forwards past 30 years the receiver of fixed
# gains, where it raises them the receiver loses. The sign of its value follows
# the sign of the forward move.
draft = hlx.templates.get("USD-SOFR-OIS").swap(MARKET_DATE).with_maturity("40Y").with_notional(50e6)
receiver = draft.at_par(market_on(unpinned))
value = receiver.npv(market)
moved = pinned.forward_rate(last, dt.date(2066, 11, 2)) - unpinned.forward_rate(last, dt.date(2066, 11, 2))
print(f"40Y receiver struck unpinned: value on the pinned curve {value:,.2f}; 30Y-40Y forward moved {moved * 1e4:+.2f}bp")
assert abs(receiver.npv(market_on(unpinned))) < 1e-6
assert (value > 0) == (moved < 0), "a receiver gains when the forwards it receives against fall"
