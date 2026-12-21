"""A sinking-fund bond beside its bullet twin at the 2 November 2026 close, in six steps.

What it is
    An amortising (sinking) fixed-rate bond repays its face in instalments
    before maturity instead of all at once. Project-finance, utility and
    municipal issuers use it so that no single date carries the whole
    redemption. The holder is repaid sooner than on a bullet of the same
    maturity, so the bond is shorter: less life, less rate risk.

Convention
    The outstanding fraction is the share of the original face still alive.
    Each coupon is the rate on the face alive during its period, and a sink is
    paid on a coupon date, from which the fraction is the lower one. Pricing
    works per 100 of the original face; the market quotes per 100 of the face
    alive at settlement, and the two differ by the outstanding fraction. The
    bond pays semi-annually on 30/360, so every period is half a year.

What it shows
    1. the USD SOFR market the bonds are valued on;
    2. a bullet and its sinking twin, and the face alive date by date;
    3. the cashflows: each coupon on the face alive, the sinks adding to the face;
    4. both valued: the sinker has the shorter average life and the smaller DV01;
    5. one price per original face and per current face, after two sinks;
    6. the yield from the screen price, and why a premium sinker yields less.

Limitations
    The profile is a schedule, not an option: the issuer may not sink more or
    less than stated, and no sinking-fund call or purchase in the market is
    modelled.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    bond's terms, its sinking schedule, the yield and the clean quote are made
    up for illustration, not a market record.

Run (from examples/python)
    python -m bonds.amortising_bond
    cargo run -p helixio-examples --example bonds-amortising_bond
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: ten million of a 4.5%
# bond of 15 August 2036, issued 15 August 2026. The sinker repays a fifth of
# the face on each of its last five coupon dates, the last being maturity.
ISSUE = dt.date(2026, 8, 15)
MATURITY = dt.date(2036, 8, 15)
COUPON = 0.045
FACE = 10_000_000.0
PROFILE = [1.0] * 16 + [0.8, 0.6, 0.4, 0.2]  # the fraction alive in each of the 20 coupon periods
SETTLEMENT = dt.date(2026, 11, 3)  # T+1
YIELD = 0.046  # the one yield both bonds are measured at in step 4
CLEAN_QUOTE = 101.25  # the one clean price both bonds are bought at in step 6
SEASONED = dt.date(2035, 5, 15)  # a settlement date after two sinks
UST = hlx.bonds.YieldConvention.UsStreet  # the street convention every yield below is quoted under

# --- 1. The USD market -----------------------------------------------------------
# One discount curve, bootstrapped from the SOFR par closes. A bond's value off
# the curve is each flow times the discount factor to its payment date, so the
# factors to the first sink and to maturity bracket where the principal lands.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
first_sink = dt.date(2034, 8, 15)
df_sink, df_maturity = (market.discount_factor("USD", d) for d in (first_sink, MATURITY))
print(f"discount factor to {first_sink} {df_sink:.6f}, to {MATURITY} {df_maturity:.6f}")
assert df_maturity < df_sink < 1.0, "a later dollar is worth less"

# --- 2. The bullet and its sinking twin ------------------------------------------
# The sinker is the bullet with a notional profile: one outstanding fraction
# per coupon period, starting at 1 and never rising. A sink has happened on its
# own date, so the fraction steps down on the coupon date itself, and nothing
# is alive at maturity. The bullet stays whole to the end.
bullet = hlx.products.fixed_rate_bond(
    "USD", ISSUE, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360, face=FACE
)
sinker = bullet.with_amortisation(PROFILE)
assert sinker.is_amortising() and not bullet.is_amortising()
probes = [SETTLEMENT, dt.date(2034, 8, 14), first_sink, SEASONED, dt.date(2036, 2, 15), MATURITY]
for at in probes:
    fraction = sinker.outstanding_fraction(at)
    print(f"alive on {at}  {fraction:.2f}  face {sinker.current_face(at):,.0f}  bullet {bullet.current_face(at):,.0f}")
    assert sinker.current_face(at) == FACE * fraction
fractions = [sinker.outstanding_fraction(at) for at in probes]
assert fractions == [1.0, 1.0, 0.8, 0.6, 0.2, 0.0], "each sink takes a fifth, on its own date"
assert bullet.outstanding_fraction(dt.date(2036, 2, 15)) == 1.0

# --- 3. The cashflows ------------------------------------------------------------
# One row per coupon and one per repayment. A coupon is the rate times half a
# year times the face alive in its period, so it shrinks after each sink; the
# repayments are five equal fifths and add up to the whole face. Nothing is
# created or lost: the sinker pays less interest only because it owes less.
rows = sinker.cashflow_records(market).to_dict()
flows = list(zip(rows["kind"], rows["payment_date"], rows["notional"], rows["amount"]))
coupons = [(paid, alive, amount) for kind, paid, alive, amount in flows if kind == "Fixed"]
sinks = [(paid, amount) for kind, paid, _, amount in flows if kind == "Redemption"]
for paid, alive, amount in coupons[14:]:
    repaid = sum(principal for date, principal in sinks if date == paid)
    print(f"{paid}  alive {alive:,.0f}  coupon {amount:,.2f}  principal {repaid:,.2f}")
assert len(coupons) == 20 and len(sinks) == 5
for (paid, alive, amount), fraction in zip(coupons, PROFILE):
    assert abs(alive - FACE * fraction) < 1e-6, "the coupon's notional is the face alive"
    assert abs(amount - alive * COUPON / 2) < 1e-6, "the coupon is the rate on the face alive"
assert all(abs(amount - FACE / 5) < 1e-6 for _, amount in sinks), "five equal sinks"
assert abs(sum(amount for _, amount in sinks) - FACE) < 1e-6, "the principal adds up to the face"
interest = sum(amount for _, _, amount in coupons)
print(f"interest paid over the life: sinker {interest:,.2f}, bullet {FACE * COUPON * 10:,.2f}")
assert interest < FACE * COUPON * 10

# --- 4. Both bonds valued --------------------------------------------------------
# Off the curve each bond is its flows discounted; a bond books itself as a
# callable with no calls. The weighted-average life is the mean time to a
# dollar of principal: the bullet's is its maturity, the sinker's one year
# short of it on this schedule. At one yield, DV01 (the price change per 100 of
# original face for one basis point) follows the life down. Macaulay duration,
# which also counts the coupons and discounts them, sits below the life.
def average_life(principal):
    return sum((paid - SETTLEMENT).days / 365.25 * amount for paid, amount in principal) / FACE


assert sinker.instrument().product() == hlx.products.ProductKind.CallableBond
values = [bond.instrument().npv(market) for bond in (bullet, sinker)]
lives = [average_life([(MATURITY, FACE)]), average_life(sinks)]
print(f"off the SOFR curve: bullet {values[0]:,.2f}, sinker {values[1]:,.2f}")
measures = []
for name, bond, life in zip(("bullet", "sinker"), (bullet, sinker), lives):
    price = bond.price(YIELD, SETTLEMENT, hlx.bonds.PriceBasis.Clean, UST)
    macaulay = bond.macaulay_duration(YIELD, SETTLEMENT, UST)
    dv01 = bond.dv01(YIELD, SETTLEMENT, UST)
    print(f"{name} at {YIELD:.2%}: clean {price:.4f}, life {life:.3f}y, Macaulay {macaulay:.4f}, DV01 {dv01:.5f}")
    assert macaulay < life, "coupons arrive before the principal they are paid on"
    measures.append((price, macaulay, dv01))
assert abs(lives[0] - lives[1] - 1.0) < 0.01, "sinks at 8, 8.5, 9, 9.5 and 10 years average 9"
assert measures[1][1] < measures[0][1] and measures[1][2] < measures[0][2], "the sinker is the shorter bond"
h = 0.0001
bumped = [sinker.price(YIELD + s, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, UST) for s in (-h, h)]
assert abs(measures[1][2] - (bumped[0] - bumped[1]) / 2) < 1e-7, "DV01 is the one-basis-point bump"

# --- 5. Per original face and per current face -----------------------------------
# By May 2035 two sinks have been paid and 60% of the face is alive. The
# pricing methods still answer per 100 of the original face, so the number is
# near 60; the screen quotes per 100 of what the buyer actually gets, near 100.
# The two differ by exactly the outstanding fraction, accrued included, and a
# bullet's two prices are one. At maturity nothing is alive to quote against.
alive = sinker.outstanding_fraction(SEASONED)
original = sinker.price(YIELD, SEASONED, hlx.bonds.PriceBasis.Clean, UST)
screen = sinker.per_current_face(original, SEASONED)
accrued = sinker.accrued(SEASONED)
print(f"on {SEASONED}: clean {original:.6f} per original face, {screen:.6f} per current face, {alive:.2f} alive")
print(f"accrued {accrued:.6f} per original face, {sinker.per_current_face(accrued, SEASONED):.6f} per current face")
assert abs(original - screen * alive) < 1e-12, "the two prices differ by the outstanding fraction"
assert abs(sinker.per_original_face(screen, SEASONED) - original) < 1e-12, "and convert back"
assert abs(sinker.per_current_face(accrued, SEASONED) - 100 * COUPON * 90 / 360) < 1e-12, "three months on the face alive"
assert bullet.per_current_face(original, SEASONED) == original, "a bullet's screen price is its price"
at_par = sinker.price(COUPON, first_sink, hlx.bonds.PriceBasis.Dirty, UST)
assert abs(sinker.per_current_face(at_par, first_sink) - 100.0) < 1e-9, "at its coupon the remaining face is par"
assert sinker.per_original_face(100.0, MATURITY) == 0.0

# --- 6. The yield from the screen price ------------------------------------------
# A quote per current face goes back to the original-face basis before the
# yield is solved, and the yield that priced it comes back. Then both bonds at
# one clean price above par today: the premium is written off against par, and
# the sinker returns par sooner, so the same premium costs it more yield.
solved = sinker.yield_(sinker.per_original_face(screen, SEASONED), SEASONED, hlx.bonds.PriceBasis.Clean, UST)
print(f"yield of {screen:.6f} per current face on {SEASONED}: {solved:.5%}")
assert abs(solved - YIELD) < 1e-10, "the yield round-trips through the screen price"
bought = [bond.yield_(CLEAN_QUOTE, SETTLEMENT, hlx.bonds.PriceBasis.Clean, UST) for bond in (bullet, sinker)]
print(f"at {CLEAN_QUOTE:.2f} clean today: bullet {bought[0]:.5%}, sinker {bought[1]:.5%}")
assert bought[1] < bought[0] < COUPON, "a premium sinker yields less than its bullet"
for bond, y in zip((bullet, sinker), bought):
    assert abs(bond.price(y, SETTLEMENT, hlx.bonds.PriceBasis.Clean, UST) - CLEAN_QUOTE) < 1e-9, "the quote inverts"
