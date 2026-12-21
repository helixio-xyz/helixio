"""Curves solved together, and a currency's curve under another's collateral.

What it is
    Two calibrations a bootstrap one curve at a time cannot do. A joint solve
    stacks several curves' pillars into one Newton system, for ladders that
    read each other: a euro desk that quotes €STR only through its basis to
    EURIBOR, and EURIBOR through swaps that discount on €STR, has no curve to
    solve first. A cross-currency solve finds the curve that discounts euro
    cashflows collateralised in dollars, from EUR/USD basis swaps priced
    against the dollar and €STR curves already marked.

Convention
    EUR: €STR discounts euro cash collateralised in euros; EURIBOR 3M swaps
    project EURIBOR and discount on €STR. A €STR/EURIBOR tenor basis swap
    pays €STR compounded plus a spread against EURIBOR 3M. A EUR/USD cross-
    currency basis swap exchanges notionals at the spot and pays €STR plus the
    quoted basis against SOFR flat; the basis is negative when dollars are
    dear to borrow against euros. A euro curve under dollar collateral is
    filed under the key `EUR-CSA-USD`.

What it shows
    1. an ordered pair solved jointly is the sequential answer, with no iteration;
    2. a coupled pair (€STR through its basis) has no order, so the solve iterates;
    3. both coupled curves reprice the swaps they were solved from;
    4. cross-currency calibration instruments: basis swaps struck at their quotes at the spot;
    5. the euro curve under dollar collateral, filed and repricing every calibration instrument;
    6. the basis moves euro discounting by about the basis.

Market
    `EUR_CLOSE`, `USD_SOFR_CLOSE` and `FX_SPOTS` (made-up closes) from the
    shared `market` module. The €STR/EURIBOR basis and EUR/USD basis quotes
    are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m calibration.joint_and_cross_currency
    cargo run -p helixio-examples --example calibration-joint_and_cross_currency
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE

calibration = hlx.calibration
helpers = calibration.helpers
TEN_YEARS = dt.date(2036, 11, 3)
ESTR_ROLES = ["discount(EUR)", "projection(EUR-ESTR)"]

# Made-up data for illustration, not a market record: €STR + spread against
# EURIBOR 3M, by tenor, and the EUR/USD cross-currency basis, by tenor.
ESTR_EURIBOR_BASIS = {"1Y": 0.00150, "2Y": 0.00153, "5Y": 0.00158, "10Y": 0.00163, "30Y": 0.00155}
EURUSD_BASIS = {"1Y": -0.00085, "2Y": -0.00102, "3Y": -0.00113, "5Y": -0.00124, "7Y": -0.00129, "10Y": -0.00131}

# --- 1. An ordered pair, solved jointly ------------------------------------------
# €STR swaps, then EURIBOR 3M swaps that discount on €STR: the second ladder
# reads the first, never the reverse. Stacked into one system anyway, the joint
# solve lands on the sequential answer in its first pass and takes no iteration
# beyond it, so it agrees with the recipe, which solves the two in order.
# A curve that is both the discount and the projection is named under both roles.
estr = calibration.par_calibration_instruments("EUR-ESTR-OIS", MARKET_DATE, EUR_CLOSE["EUR-ESTR-OIS"])
euribor = calibration.par_calibration_instruments("EUR-EURIBOR-3M-IRS", MARKET_DATE, EUR_CLOSE["EUR-EURIBOR-3M-IRS"])
ordered = calibration.joint_curves(MARKET_DATE, [(ESTR_ROLES, estr), ("projection(EUR-EURIBOR-3M)", euribor)])


def show(name, solved):
    roles = [role for role, _ in solved.curves()]
    print(f"{name}: {roles}, {solved.iterations()} iterations, residual {solved.residual()!r}")


show("ordered", ordered)
recipe = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE)
for role in ("discount(EUR)", "projection(EUR-EURIBOR-3M)"):
    joint, sequential = ordered.curve(role).discount(TEN_YEARS), recipe.curve(role).discount(TEN_YEARS)
    print(f"  {role:<27} 10Y factor: joint {joint:.12f}, sequential {sequential:.12f}")
    assert abs(joint - sequential) < 1e-12, "where an order exists, the joint solve is the sequential one"

# --- 2. A coupled pair --------------------------------------------------------------
# Now €STR is quoted only through its basis to EURIBOR 3M. A basis calibration instrument reads
# both curves (€STR on one leg, EURIBOR on the other, both discounted on €STR),
# and every EURIBOR swap discounts on €STR: there is no curve to solve first, so
# Newton iterates on all the pillars at once until every calibration instrument is worth nothing.
basis = [helpers.tenor_basis("EUR-ESTR-EURIBOR-BASIS", MARKET_DATE, t, s) for t, s in ESTR_EURIBOR_BASIS.items()]
print(f"first basis calibration instrument: {basis[0].pillar()}  {basis[0].instrument().product()}  quote {basis[0].quote()}")
coupled = calibration.joint_curves(MARKET_DATE, [(ESTR_ROLES, basis), ("projection(EUR-EURIBOR-3M)", euribor)])
show("coupled", coupled)
estr_curve = coupled.curve("discount(EUR)")
assert estr_curve.parameter_count() == len(basis), "one €STR pillar per basis quote"

# --- 3. Both curves reprice -----------------------------------------------------------
# Filed under their roles, the two curves price each EURIBOR swap struck at its
# quote back to nothing: its projection reads one solved curve and its
# discounting the other. €STR solved this way sits below EURIBOR by about the
# basis, so its factor is the larger.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_discount("EUR", estr_curve)
    .with_projection("EUR-ESTR", estr_curve)
    .with_projection("EUR-EURIBOR-3M", coupled.curve("projection(EUR-EURIBOR-3M)"))
)
irs = hlx.templates.get("EUR-EURIBOR-3M-IRS")
for tenor, quote in EUR_CLOSE["EUR-EURIBOR-3M-IRS"].items():
    swap = irs.swap(MARKET_DATE).with_maturity(tenor).with_notional(1e6).with_fixed_rate(quote).build()
    assert abs(swap.npv(market)) < 1e-6, f"EURIBOR {tenor} reprices on the coupled curves"
print("every EURIBOR 3M swap reprices on the coupled curves")
assert estr_curve.discount(TEN_YEARS) > market.curve("projection(EUR-EURIBOR-3M)").discount(TEN_YEARS)

# --- 4. Cross-currency calibration instruments -------------------------------------------------------------
# Both currencies marked from their sheets, and the spot. Each calibration instrument is a EUR/USD
# basis swap from spot to its tenor at its quoted basis, its euro notional set at
# the spot so the initial exchange is worth nothing; the pillar is its last
# payment. The calibration instrument is a (pillar, swap, quote) triple.
both = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
)
eurusd = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))
calibration_instruments = calibration.cross_currency_calibration_instruments(
    "EUR-USD-ESTR-SOFR-BASIS", MARKET_DATE, list(EURUSD_BASIS), list(EURUSD_BASIS.values()), 1.0, eurusd
)
for pillar, swap, quote in calibration_instruments:
    print(f"  {pillar}  basis {quote * 1e4:+.1f}bp  {swap.product()}")
assert ("fx", "EUR/USD") in both.contents()

# --- 5. The euro curve under dollar collateral -----------------------------------------
# A euro cashflow collateralised in dollars is discounted at what dollar
# collateral earns, carried into euros through the basis. The solve holds the
# dollar discount and SOFR projection (the USD leg) and the €STR projection (the
# EUR leg) and moves one euro discount pillar per calibration instrument. Filed under the key a
# euro leg of a dollar-collateralised trade asks for, every basis swap reprices.
usd = both.curve("discount(USD)")
solved = calibration.cross_currency(
    MARKET_DATE, calibration_instruments, pay_discount=usd, pay_projection=usd, recv_projection=both.curve("projection(EUR-ESTR)"), market=both)
print(f"solved: {len(calibration_instruments)} calibration instruments, {solved.sweeps()} sweeps, {solved.curve().parameter_count()} pillars")
collateralised = both.with_discount("EUR", solved.curve(), collateral="USD")
assert ("discount", "EUR-CSA-USD") in collateralised.contents()
worst = max(abs(swap.npv(collateralised)) for _, swap, _ in calibration_instruments)
print(f"largest basis swap value per unit notional: {worst:.2e}")
assert worst < 1e-12
assert solved.curve().parameter_count() == len(calibration_instruments)

# --- 6. The basis moves the discounting --------------------------------------------------
# The euro curve under dollar collateral earns €STR plus a negative basis, so its
# zero rate sits below €STR's own by about the basis: a euro receivable is worth
# more when it is collateralised in dollars.
own = both.curve("discount(EUR)").zero_rate(TEN_YEARS)
under_usd = solved.curve().zero_rate(TEN_YEARS)
gap = own - under_usd
print(f"10Y EUR zero: EUR collateral {own:.6f}, USD collateral {under_usd:.6f}, gap {gap * 1e4:.1f}bp")
assert 0.0 < gap < 2.0 * abs(EURUSD_BASIS["10Y"]), "the gap is of the order of the basis"
