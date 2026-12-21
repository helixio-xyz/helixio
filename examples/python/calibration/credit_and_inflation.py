"""A credit curve from par spreads, and an inflation curve from breakevens.

What it is
    The two calibrations that sit on top of a rates curve. A credit desk marks
    a name's survival curve from the par spreads its credit default swaps
    quote: the curve is solved until each standard CDS struck at its quoted
    spread is worth nothing. An inflation desk marks an index curve from the
    breakevens zero-coupon inflation swaps quote: the curve of projected index
    levels is solved until each swap struck at its breakeven is worth nothing.
    Both discount on the rates curve marked from the close.

Convention
    CDS: the standard single-name contract, quarterly premium on Act/360,
    maturities rolling to the 20th of March, June, September or December,
    40% recovery for senior unsecured debt. A par spread is the premium that
    makes protection and premium legs equal. Survival is solved either as
    piecewise-flat hazard rates (the market standard) or as a default density
    linear between pillars. Zero-coupon inflation swap: at maturity one side
    pays (1 + K)^T - 1, the other I(T) / I(0) - 1, where each index level is
    read three months before the date it belongs to (the observation lag),
    so the base level is a published print and each pillar is a lagged date.

What it shows
    1. one standard CDS per par spread, struck at its spread;
    2. the survival curve in both forms, every CDS back to its spread;
    3. what the curve says: survival falls with time, near the credit triangle;
    4. a trade on the curve: off-par coupon, value signed by spread minus coupon;
    5. one zero-coupon inflation swap per breakeven, on the published CPI;
    6. the index curve: every swap back to nothing, levels rising, par on quote.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `US_CPI_U` (synthetic) from
    the shared `market` module. The name NORTHWIND, its par spreads and the CPI
    breakevens are made-up data for illustration, not a market record.

Run (from examples/python)
    python -m calibration.credit_and_inflation
    cargo run -p helixio-examples --example calibration-credit_and_inflation
"""

import datetime as dt
from math import log

import helixio as hlx
from market import MARKET_DATE, US_CPI_U, USD_SOFR_CLOSE

calibration = hlx.calibration
NORTHWIND = "NORTHWIND/SeniorUnSec/XR14/USD"
RECOVERY = 0.4
# Made-up data for illustration, not a market record: NORTHWIND's par spreads
# by maturity in years, and US CPI zero-coupon breakevens by maturity in years.
PAR_SPREADS = [(1, 0.0045), (3, 0.0070), (5, 0.0095), (7, 0.0110), (10, 0.0122)]
BREAKEVENS = [(1, 0.0255), (2, 0.0248), (3, 0.0244), (5, 0.0241), (7, 0.0240), (10, 0.0242)]

market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
discount = market.curve("discount(USD)")

# --- 1. One CDS per par spread ---------------------------------------------------
# Each calibration instrument is the standard contract on the name, struck at its quoted spread
# as its coupon, so at par it is worth nothing; its pillar is its maturity, the
# last date it protects. Single-name CDS today trade on fixed 100bp or 500bp
# coupons with an upfront, but the curve is still marked from par spreads.
ladder = []
for years, spread in PAR_SPREADS:
    cds = hlx.products.credit_default_swap(MARKET_DATE, "NORTHWIND", "USD", f"{years}Y", notional=1.0, coupon=spread)
    ladder.append((dict(cds.contract_dates())["maturity"], cds, spread))
    print(f"  {years:>2}Y  matures {ladder[-1][0]}  par spread {spread * 1e4:.0f}bp")

# --- 2. Solve, in both forms ------------------------------------------------------
# The solve moves one pillar per CDS, short end first, until each is worth
# nothing at its quoted spread. Flat hazards hold the default intensity flat
# between pillars; the density form holds the default density linear. Filed
# under the name's credit identity with the recovery the quotes assume, each
# form prices every CDS back to its spread.
hazards = calibration.survival(MARKET_DATE, ladder, discount=discount, recovery=RECOVERY)
settings = hlx.credit.IsdaCdsConfig.no_bias_flat()
alternative = calibration.survival(MARKET_DATE, ladder, discount=discount, recovery=RECOVERY, cds_config=settings)
assert alternative.cds_config == settings
configured = market.with_credit_curve(NORTHWIND, alternative.curve(), recovery=RECOVERY)
assert max(abs(cds.npv(configured, cds_config=alternative.cds_config)) for _, cds, _ in ladder) < 1e-12
print(f"Alternative refit uses {alternative.cds_config}")
density = calibration.survival_density(MARKET_DATE, ladder, discount=discount, recovery=RECOVERY)
print(f"solved {len(hazards.solves())} pillars from {len(ladder)} calibration instruments")
forms = {"flat hazards": hazards.curve(), "default density": density.curve()}
for name, curve in forms.items():
    credit = market.with_credit_curve(NORTHWIND, curve, recovery=RECOVERY)
    worst = max(abs(cds.par_spread(credit) - spread) for _, cds, spread in ladder)
    print(f"{name}: largest par-spread miss {worst * 1e4:.2e}bp")
    assert worst < 1e-10
    assert max(abs(cds.npv(credit)) for _, cds, _ in ladder) < 1e-12

# --- 3. What the curve says --------------------------------------------------------
# Survival falls with time: a name cannot un-default. The credit triangle says
# the average hazard to a maturity is about the par spread over the loss given
# default, spread / (1 - R); here it holds to within ten percent or so. The two
# forms agree on the spreads, not on every date: between pillars they differ.
curve = forms["flat hazards"]
survivals = [curve.survival(pillar) for pillar, _, _ in ladder]
assert all(a > b for a, b in zip(survivals, survivals[1:])), "survival falls with time"
for (pillar, _, spread), alive in zip(ladder, survivals):
    hazard = -log(alive) / ((pillar - MARKET_DATE).days / 365.0)
    print(f"  {pillar}  survival {alive:.6f}  average hazard {hazard:.4%}  spread/(1-R) {spread / (1 - RECOVERY):.4%}")
    assert abs(hazard - spread / (1 - RECOVERY)) < 0.15 * spread / (1 - RECOVERY), "the credit triangle"
between = dt.date(2030, 5, 1)
flat, linear = curve.survival(between), forms["default density"].survival(between)
print(f"survival to {between}: flat hazards {flat:.6f}, default density {linear:.6f}")
assert flat != linear and abs(flat - linear) < 0.01

# --- 4. A trade on the curve --------------------------------------------------------
# The desk buys 5Y protection on 10mm at the standard 100bp coupon. Its par
# spread is the 5Y quote, as it shares the 5Y calibration instrument's dates. Paying a coupon above
# the par spread, the protection buyer overpays, so the trade is worth less than
# nothing to them; the difference is the upfront the market settles it with.
credit = market.with_credit_curve(NORTHWIND, curve, recovery=RECOVERY)
trade = hlx.products.credit_default_swap(MARKET_DATE, "NORTHWIND", "USD", "5Y", notional=10e6, coupon=0.0100)
value, par = trade.npv(credit), trade.par_spread(credit)
print(f"5Y protection at 100bp: par spread {par * 1e4:.2f}bp, value {value:,.2f}")
assert abs(par - dict(PAR_SPREADS)[5]) < 1e-10
assert (value < 0.0) == (par < 0.0100), "an above-par coupon costs the protection buyer"

# --- 5. One inflation swap per breakeven -------------------------------------------
# The published CPI goes in as fixings: it fixes each swap's base level, the
# print three months before the start. Each calibration instrument is a zero-coupon swap from
# today, struck at its breakeven, its pillar the maturity read three months back.
prints = [("US-CPI-U", month, level) for month, level in US_CPI_U]
priced = market.with_fixings(prints)
calibration_instruments = []
for years, breakeven in BREAKEVENS:
    maturity = dt.date(MARKET_DATE.year + years, MARKET_DATE.month, MARKET_DATE.day)
    swap = hlx.products.zero_coupon_inflation_swap(
        "USD", "US-CPI-U", MARKET_DATE, maturity, notional=1.0, fixed_rate=breakeven
    )
    calibration_instruments.append((hlx.dates.lagged_observation(maturity, 3), swap, breakeven))

# --- 6. The index curve ------------------------------------------------------------
# The solve moves one index level per swap until each is worth nothing, on the
# SOFR discount curve. With positive breakevens every projected level sits above
# the last print and rises with time. A new swap struck at a quoted breakeven has
# that breakeven as its par rate; one between two quoted tenors lands between
# their breakevens.
inflation = calibration.inflation(MARKET_DATE, calibration_instruments, discount=discount, market=priced)
print(f"solved {len(inflation.solves())} index levels from {len(calibration_instruments)} calibration instruments")
priced = priced.with_inflation_curve("US-CPI-U", inflation.curve())
levels = [inflation.curve().index_level(pillar) for pillar, _, _ in calibration_instruments]
for (pillar, swap, breakeven), level in zip(calibration_instruments, levels):
    print(f"  {pillar}  breakeven {breakeven:.2%}  CPI {level:.3f}  value {abs(swap.npv(priced)):.1e}")
    assert abs(swap.npv(priced)) < 1e-12
assert levels[0] > US_CPI_U[-1][1] and all(a < b for a, b in zip(levels, levels[1:]))
for years, breakeven in BREAKEVENS + [(4, 0.0240)]:
    maturity = dt.date(MARKET_DATE.year + years, MARKET_DATE.month, MARKET_DATE.day)
    struck = hlx.products.zero_coupon_inflation_swap(
        "USD", "US-CPI-U", MARKET_DATE, maturity, notional=5e6, fixed_rate=breakeven
    )
    par_rate = struck.par_rate(priced)
    if years in dict(BREAKEVENS):
        assert abs(par_rate - breakeven) < 1e-10, f"{years}Y par on its quote"
    else:
        low, high = sorted((dict(BREAKEVENS)[3], dict(BREAKEVENS)[5]))
        print(f"4Y breakeven, between the 3Y and 5Y quotes: {par_rate:.4%}")
        assert low <= par_rate <= high
