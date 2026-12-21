"""Bootstrapping curves from par quotes and custom calibration instruments.

What it is
    Each closing quote defines a swap at its quoted rate. Its final payment
    date determines the curve pillar. Starting at the shortest maturity,
    the solver adjusts each pillar until the swap has zero present value.
    Here we repeat the recipe by hand, add custom instruments, then use
    the fitted discount curve to calibrate a projection curve.

Convention
    USD SOFR OIS: spot two New York business days after the trade date, annual
    fixed Act/360 against compounded SOFR; the curve that discounts USD cash
    collateralised in USD is the same curve that projects SOFR. Pillars are
    interpolated log-linearly in the discount factor, so the forward is flat
    between two pillars. EUR: the €STR curve discounts, and EURIBOR 3M swaps
    are solved for a projection curve on top of it.

What it shows
    1. one par calibration instrument per quote, noded at its final payment;
    2. the solve: one pillar per calibration instrument, the same curve the recipe builds;
    3. every quote reprices: a swap struck at its quote is worth nothing;
    4. a looser tolerance stops sooner and leaves the curve where it was;
    5. your own calibration instruments: a deposit, dated windows, a year-end turn, futures;
    6. a chained solve: EURIBOR 3M on top of a €STR curve solved first.

Market
    `USD_SOFR_CLOSE` and `EUR_CLOSE` (made-up par closes) from the shared
    `market` module. The short-end quotes in step 5 are made-up data for
    illustration, not a market record.

Run (from examples/python)
    python -m calibration.bootstrapping
    cargo run -p helixio-examples --example calibration-bootstrapping
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, MARKET_DATE, USD_SOFR_CLOSE

calibration = hlx.calibration
helpers = calibration.helpers
SOFR = USD_SOFR_CLOSE["USD-SOFR-OIS"]
TEN_YEARS = dt.date(2036, 11, 3)

# --- 1. One calibration instrument per quote -----------------------------------------------------
# A par calibration instrument is the template's swap from spot to the quoted tenor, struck at the
# quote. Its pillar is the swap's final payment date: that is the last discount
# factor the swap reads, so it is the one the calibration instrument can pin. Twelve quotes, twelve
# calibration instruments, pillars from one month out to thirty years.
calibration_instruments = calibration.par_calibration_instruments("USD-SOFR-OIS", MARKET_DATE, SOFR)


def show(calibration_instrument):
    return f"{calibration_instrument.pillar()}  {calibration_instrument.instrument().product()}  quote {calibration_instrument.quote()}"


print("first calibration instrument:", show(calibration_instruments[0]))
print("last calibration instrument: ", show(calibration_instruments[-1]))
assert len(calibration_instruments) == len(SOFR), "one calibration instrument per quote"

# --- 2. The solve ---------------------------------------------------------------
# The bootstrap is sequential: the 1M calibration instrument only reads discount factors up to its
# own pillar, so it fixes the first pillar alone; the 3M calibration instrument then reads the
# first pillar (already solved) and its own, and so on out the curve. A calibration instrument
# whose payments run past its pillar (a payment lag) would need a correction
# sweep; the result says how many it took. Filed as both the USD discount curve
# and the SOFR projection, it is the very curve the recipe builds from the sheet.
solved = calibration.curve(MARKET_DATE, calibration_instruments)
print(f"solved: {solved.curve().parameter_count()} pillars after {solved.sweeps()} sweeps")
curve = solved.curve()
assert curve.parameter_count() == len(calibration_instruments), "one pillar per calibration instrument"
market = hlx.MarketContext(MARKET_DATE).with_discount("USD", curve).with_projection("USD-SOFR", curve)
recipe = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
by_hand, by_recipe = curve.discount(TEN_YEARS), recipe.curve("discount(USD)").discount(TEN_YEARS)
print(f"10Y discount factor: by hand {by_hand:.12f}, by recipe {by_recipe:.12f}")
assert by_hand == by_recipe, "the recipe is this bootstrap"

# --- 3. Every quote reprices ------------------------------------------------------
# The definition of a par curve: a swap struck at its quoted rate is worth
# nothing, and its par rate is its quote. Build each swap afresh from the
# template, independent of the calibration instrument objects, and price it on the solved market.
sofr = hlx.templates.get("USD-SOFR-OIS")
worst = 0.0
for tenor, quote in SOFR.items():
    swap = sofr.swap(MARKET_DATE).with_maturity(tenor).with_notional(1e6).with_fixed_rate(quote).build()
    worst = max(worst, abs(swap.npv(market)))
    assert abs(swap.par_rate(market) - quote) < 1e-12, f"{tenor} reprices to its quote"
print(f"largest value of a swap struck at its quote, per 1mm: {worst:.2e}")
assert worst < 1e-6

# --- 4. Tolerance -----------------------------------------------------------------
# The solver stops a pillar once its calibration instrument's residual (value per unit notional)
# is inside the tolerance, 1e-12 by default. A looser residual stops each pillar
# a Newton step sooner, but Newton converges quadratically: the step before the
# last is already far inside a desk's needs, so the curve barely moves. Loosen it
# for speed in a scenario loop; keep the default for the close.
loose = calibration.curve(MARKET_DATE, calibration_instruments, tolerance=calibration.Tolerance(residual=1e-6))
print(f"loose: {loose.curve().parameter_count()} pillars after {loose.sweeps()} sweeps")
moved = abs(loose.curve().discount(TEN_YEARS) - by_hand)
print(f"10Y discount factor moved by the loose tolerance: {moved:.2e}")
assert moved < 1e-9

# --- 5. Your own calibration instruments ------------------------------------------------------------
# A recipe binds a sheet to the calibration instruments it knows. When a desk quotes something no
# recipe lists, it builds the calibration instruments itself, each on the template that dates its
# instrument: a one-week deposit, a swap from spot to the 10 December policy
# date, a swap over the December window that stops where the year-end turn
# starts, the turn itself (overnight funding is dear over 31 December, as banks
# dress their balance sheets), two SOFR futures (quoted as 100 minus the rate)
# and three swaps. Made-up quotes for illustration, not a market record.
own = [
    helpers.deposit("USD-SOFR-DEPO", MARKET_DATE, "1W", 0.03955),
    helpers.swap("USD-SOFR-OIS", MARKET_DATE, "2026-11-04 - 2026-12-10", 0.03930),
    helpers.swap("USD-SOFR-OIS", MARKET_DATE, "2026-12-10 - 2026-12-31", 0.03790),
    helpers.turn("USD-SOFR-MeetingOIS", dt.date(2026, 12, 31), dt.date(2027, 1, 4), 0.04650),
    helpers.future("USD-SOFR-3M-FUT", "MAR27", 96.240),
    helpers.future("USD-SOFR-3M-FUT", "JUN27", 96.330),
    helpers.swap("USD-SOFR-OIS", MARKET_DATE, "2Y", 0.03740),
    helpers.swap("USD-SOFR-OIS", MARKET_DATE, "5Y", 0.03770),
    helpers.swap("USD-SOFR-OIS", MARKET_DATE, "10Y", 0.03950),
]
for calibration_instrument in own:
    print(" ", show(calibration_instrument))
# Every calibration instrument is on SOFR, so they solve one curve that discounts USD and projects
# SOFR, filed under both roles.
hand_built = hlx.MarketContext(MARKET_DATE).with_curve_helpers(own)
print("market holds:", hand_built.contents())
turn_curve = hand_built.curve("discount(USD)")
assert turn_curve.parameter_count() == len(own), "one pillar per calibration instrument"
# Across the turn the forward steps up and comes back down after it. A forward
# reads continuously compounded on Act/365 while the turn is quoted simple on
# Act/360, so it reads a little above 4.65%.
before = turn_curve.forward_rate(dt.date(2026, 12, 24), dt.date(2026, 12, 31))
across = turn_curve.forward_rate(dt.date(2026, 12, 31), dt.date(2027, 1, 4))
after = turn_curve.forward_rate(dt.date(2027, 1, 4), dt.date(2027, 1, 11))
print(f"forward before the turn {before:.6f}, across it {across:.6f}, after it {after:.6f}")
assert across > before and across > after, "the turn reads above both neighbours"
five = sofr.swap(MARKET_DATE).with_maturity("5Y").with_notional(1e6).with_fixed_rate(0.03770).build()
assert abs(five.npv(hand_built)) < 1e-6, "the 5Y swap calibration instrument reprices"

# --- 6. A chained solve ------------------------------------------------------------
# A EURIBOR 3M swap projects EURIBOR but discounts on €STR, the rate euro cash
# collateral earns. So the €STR curve is solved first, and the EURIBOR curve is
# solved with it held as its discount curve: the second solve reads the first,
# never the reverse. The recipe does this chain for EUR; by hand it is the same.
estr = calibration.curve(
    MARKET_DATE, calibration.par_calibration_instruments("EUR-ESTR-OIS", MARKET_DATE, EUR_CLOSE["EUR-ESTR-OIS"])
).curve()
euribor = calibration.curve(
    MARKET_DATE,
    calibration.par_calibration_instruments("EUR-EURIBOR-3M-IRS", MARKET_DATE, EUR_CLOSE["EUR-EURIBOR-3M-IRS"]),
    discount=estr,
).curve()
eur = (
    hlx.MarketContext(MARKET_DATE)
    .with_discount("EUR", estr)
    .with_projection("EUR-ESTR", estr)
    .with_projection("EUR-EURIBOR-3M", euribor)
)
eur_recipe = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
chained = eur.curve("projection(EUR-EURIBOR-3M)").discount(TEN_YEARS)
recipe_chained = eur_recipe.curve("projection(EUR-EURIBOR-3M)").discount(TEN_YEARS)
print(f"EURIBOR 3M 10Y projection factor: chained {chained:.12f}, recipe {recipe_chained:.12f}")
assert abs(chained - recipe_chained) < 1e-12
# The EURIBOR curve sits above €STR (EURIBOR carries bank credit, €STR does not),
# so its projection factor is the smaller of the two.
assert chained < eur.curve("discount(EUR)").discount(TEN_YEARS)
irs = hlx.templates.get("EUR-EURIBOR-3M-IRS")
for tenor, quote in EUR_CLOSE["EUR-EURIBOR-3M-IRS"].items():
    swap = irs.swap(MARKET_DATE).with_maturity(tenor).with_notional(1e6).with_fixed_rate(quote).build()
    assert abs(swap.npv(eur)) < 1e-6, f"EURIBOR {tenor} reprices on the chained curves"
print("every EURIBOR 3M quote reprices on the chained curves")
