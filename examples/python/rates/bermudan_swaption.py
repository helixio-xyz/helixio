"""A SOFR Bermudan swaption on the Hull-White lattice, in six steps.

What it is
    A Bermudan swaption may be exercised on any one of several dates, each time
    into the swap's remaining life. The classic desk trade is a "1Y-into-5Y
    no-call-1": no exercise for a year, then on each anniversary the holder
    may enter whatever is left of the swap that ends six years from today. It
    is what an issuer of a callable bond owns, and what a desk hedges when it
    sells one; the right is worth more than any one European inside it.

Convention
    The underlying is the USD-SOFR-OIS swap: annual fixed on Act/360 against
    compounded SOFR, spot two New York business days after the trade date.
    Exercise is on notice: each exercise date falls two business days before
    the coupon period it enters. There is no quoted market for Bermudan vol,
    so the option is priced under a model calibrated elsewhere: here the
    one-factor Hull-White short rate, rolled back on a trinomial lattice.

What it shows
    1. a USD market marked from the close, with Hull-White pinned; and the
       refusal to price without it;
    2. each added exercise date adds value, for a payer and a receiver;
    3. the Bermudan is worth at least the dearest co-terminal European in it;
    4. with one exercise date it is the European: the lattice agrees with the
       closed form, and payer - receiver is the forward swap;
    5. a strike ladder: a higher strike cheapens the payer;
    6. more short-rate vol makes the right worth more.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    Hull-White parameters below are made-up data for illustration, not a
    market record or a calibration; so are the trade terms.

Run (from examples/python)
    python -m rates.bermudan_swaption
    cargo run -p helixio-examples --example rates-bermudan_swaption
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: Hull-White one-factor
# parameters (mean reversion, short-rate vol).
HW_MEAN_REVERSION, HW_SIGMA = 0.03, 0.0095

NOTIONAL = 30e6
STRIKE = 0.0390
# Notice dates: two business days before each annual period of the 1Y5Y swap
# starts (the swap runs 4 November 2027 to 4 November 2032).
EXERCISES = [
    dt.date(2027, 11, 2),
    dt.date(2028, 11, 2),
    dt.date(2029, 11, 1),
    dt.date(2030, 10, 31),
    dt.date(2031, 10, 31),
]
# The European on each exercise date enters what is left of the swap.
CO_TERMINAL = ["1Y5Y", "2Y4Y", "3Y3Y", "4Y2Y", "5Y1Y"]


def swap(maturity, side, rate=STRIKE):
    """A forward-starting SOFR swap, e.g. "1Y5Y": starting in a year, five long."""
    return (
        hlx.templates.get("USD-SOFR-OIS")
        .swap(MARKET_DATE)
        .with_maturity(maturity)
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()
    )


def bermudan(dates, side=hlx.products.Side.Payer, strike=STRIKE):
    return hlx.products.bermudan_swaption(swap("1Y5Y", side, strike), dates, strike=strike, side=side)


# --- 1. Mark the market and pin the model --------------------------------------
# The SOFR curve sets the forwards; Hull-White sets how they may move. The
# model's mean reversion pulls the short rate back toward the curve, so later
# exercise dates see less extra variance than a random walk would give; its
# sigma is the short rate's normal vol. A Bermudan has no closed form, so
# without the model the market has nothing to price it with and says so.
curve_only = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
market = curve_only.with_hull_white("USD", HW_MEAN_REVERSION, HW_SIGMA)
try:
    bermudan(EXERCISES).npv(curve_only)
except hlx.PricingError as refused:
    print("without the model:", refused)
else:
    raise AssertionError("a Bermudan needs its model pinned")

# --- 2. Each exercise date adds value -------------------------------------------
# A holder with more dates to choose from can always ignore the extra ones, so
# the right can only grow with them, for the right to pay fixed and the right
# to receive it alike. No right is worth less than nothing.
payers = [bermudan(EXERCISES[:n]).npv(market) for n in range(1, len(EXERCISES) + 1)]
receivers = [bermudan(EXERCISES[:n], hlx.products.Side.Receiver).npv(market) for n in range(1, len(EXERCISES) + 1)]
for n, (p, r) in enumerate(zip(payers, receivers), start=1):
    print(f"  {n} exercise date(s): payer {p:>12,.2f}  receiver {r:>12,.2f}")
assert all(a <= b for a, b in zip(payers, payers[1:])), "more dates, more value (payer)"
assert all(a <= b for a, b in zip(receivers, receivers[1:])), "more dates, more value (receiver)"
assert payers[0] >= 0.0 and receivers[0] >= 0.0

# --- 3. At least the dearest European inside it ---------------------------------
# On each exercise date the holder could have bought instead the European into
# the swap left from that date: the 1Y5Y, the 2Y4Y, and so on, all ending
# together ("co-terminal"). The Bermudan holds every one of those choices at
# once, so it is worth at least the dearest. The excess is the switch option:
# waiting to see which date is best. A desk calibrating Hull-White to a
# Bermudan's hedges fits exactly these co-terminal Europeans.
europeans = [
    hlx.products.european_swaption(
        swap(maturity, hlx.products.Side.Payer), expiry, strike=STRIKE, side=hlx.products.Side.Payer, engine=hlx.products.SwaptionEngine.HullWhite
    ).npv(market)
    for maturity, expiry in zip(CO_TERMINAL, EXERCISES)
]
for maturity, value in zip(CO_TERMINAL, europeans):
    print(f"  European {maturity}: {value:>12,.2f}")
print(f"Bermudan {payers[-1]:,.2f} against the dearest European {max(europeans):,.2f}")
assert payers[-1] >= max(europeans), "a Bermudan is worth at least each European in it"

# --- 4. With one date, the European --------------------------------------------
# A one-date Bermudan is a European. Under Hull-White the European has an exact
# price (Jamshidian), and the lattice is a discretisation of the same model,
# so the two agree to within the grid. With one date the right to pay less
# the right to receive is the forward swap itself: parity, again to the grid.
forward = swap("1Y5Y", hlx.products.Side.Payer).npv(market)
lattice_parity = payers[0] - receivers[0]
print(f"one date: lattice {payers[0]:,.2f}  closed form {europeans[0]:,.2f}")
print(f"payer - receiver {lattice_parity:,.2f}  forward swap {forward:,.2f}")
assert abs(payers[0] - europeans[0]) < 1e-4 * NOTIONAL, "the lattice is the model's European"
assert abs(lattice_parity - forward) < 1e-5 * NOTIONAL, "parity to the lattice's grid"

# --- 5. The strike ladder --------------------------------------------------------
# A higher strike means paying more fixed on exercise, on every date at once:
# the payer Bermudan cheapens.
ladder = [bermudan(EXERCISES, strike=k).npv(market) for k in (0.0340, 0.0390, 0.0440)]
print("payer Bermudan at 3.40% / 3.90% / 4.40%:", [f"{v:,.0f}" for v in ladder])
assert ladder[0] > ladder[1] > ladder[2]

# --- 6. Short-rate vol is the option's vega -------------------------------------
# More short-rate vol spreads the rates the lattice reaches on each exercise
# date, and an option holder is long that spread. Here the Hull-White sigma is
# raised by 15bp; the desk's real exposure is to the European vols the sigma
# was calibrated to, which this move stands in for.
wider = curve_only.with_hull_white("USD", HW_MEAN_REVERSION, HW_SIGMA + 0.0015)
more = bermudan(EXERCISES).npv(wider)
print(f"sigma {HW_SIGMA:.4f} -> {HW_SIGMA + 0.0015:.4f}: Bermudan {payers[-1]:,.2f} -> {more:,.2f}")
assert more > payers[-1], "more vol, more option"


options = [bermudan(EXERCISES, kind) for kind in ("payer", "receiver")]
tree = hlx.models.BermudanPortfolio(market, options, steps=300)
pay, receive = tree.prices()
gaussian = hlx.models.bermudan_gaussian(market, options[0], 256)
print(f"Shared tree {pay:.2f} {receive:.2f}, Gaussian {gaussian:.2f}")
for date, intervals in tree.exercise_regions(0):
    for low, high in intervals:
        print(f"{date} payer exercise from {low:.6f} to {high:.6f}")
# When is the payer first exercised? Probabilities are undiscounted, under the
# model's risk-neutral measure: not a forecast. Each date takes its share of
# what is still unexercised, and what no date takes is never exercised.
when = options[0].exercise_probabilities(market, steps=300)
for row in when.to_records():
    print(f"{row['exercise_date']} first {row['first_exercise_probability']:.6f} "
          f"given alive {row['conditional_probability']:.6f} digital {row['digital_value']:.6f}")
never = when["never_exercised_probability"][0]
print(f"never exercised {never:.6f}")
assert abs(sum(when["first_exercise_probability"]) + never - 1.0) < 1e-10
# A payer exercises above one critical short rate on each date.
for row in options[0].exercise_boundaries(market, steps=300).to_records():
    print(f"{row['exercise_date']} {row['region']} {row['lower_rate']:.6f}")
print("Paid resets", hlx.models.ratchet_rates(0.03, 0.005, 0.003, [0.09, -0.02, 0.033]))

model = hlx.models.Gaussian2(0.03, 0.20, 0.010, 0.006, -0.4)
value, se = model.bermudan_lsm(market, options[0], paths=16384, seed=42)
print(f"Two-factor payer {value:.2f}, standard error {se:.2f}")
curve = hlx.curves.DiscountCurve.flat(MARKET_DATE, 0.03)
periods = [(1., 1_000_000., 0.03, None), (1., 800_000., 0.035, 0.), (1., 600_000., 0.035, None)]
value, se = model.ratchet_swap(curve, EXERCISES[:4], periods, (0.03, 0.005, 0.004), paths=16384, seed=42)
print(f"Cancellable ratchet {value:.2f}, standard error {se:.2f}")
