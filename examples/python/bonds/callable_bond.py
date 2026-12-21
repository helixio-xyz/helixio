"""A callable corporate bond at the 2 November 2026 close: the issuer's option.

What it is
    A fixed-coupon corporate bond the issuer may redeem early, at par, on set
    dates. The holder owns the plain bond and has sold the issuer a Bermudan
    option to buy it back. When rates fall the issuer calls and refinances
    cheaper, so the holder's upside is capped; the price of that cap is the
    option the holder is short.

Convention
    A USD corporate pays semiannually on 30/360 and settles T+1; prices are
    quoted clean per 100 of face. The call is an issuer right, exercised on
    the lattice whenever calling is worth more to the issuer than letting the
    bond run. The option is priced on a one-factor Hull-White lattice fitted to
    the SOFR discount curve. The street compares a callable by its
    option-adjusted spread (OAS), the flat spread over the curve that reprices
    the quote on that lattice, and by its yield to worst, the lowest yield over
    every redemption date the issuer could choose.

What it shows
    1. the call is the holder's loss: callable below the bullet;
    2. OAS from a quoted price and back, continuous and semiannual;
    3. yield to each call, and the yield to worst as their minimum;
    4. effective duration, convexity and DV01, against bumps of the OAS;
    5. a put is the holder's option: it adds value instead.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The bond, its quote and the Hull-White parameters are made-up data
    for illustration, not a market record: a fictional utility issuer.

Run (from examples/python)
    python -m bonds.callable_bond
    cargo run -p helixio-examples --example bonds-callable_bond
"""

import datetime as dt
import math

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a seven-year 5.40%
# semiannual bond of a fictional utility, "Northwind Power", callable at par
# on two coupon dates, quoted 102.40 clean; Hull-White mean reversion 3% and
# a normal short-rate vol of 95bp a year.
ISSUE = dt.date(2025, 8, 15)
MATURITY = dt.date(2032, 8, 15)
FIRST_CALL = dt.date(2028, 8, 15)
SECOND_CALL = dt.date(2030, 8, 15)
COUPON = 0.054
QUOTE = 102.40
MEAN_REVERSION, SIGMA = 0.03, 0.0095
SETTLEMENT = MARKET_DATE

BOND = hlx.products.fixed_rate_bond(
    "USD", ISSUE, MATURITY, coupon=COUPON, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360
)
STREET = hlx.bonds.YieldConvention.UsStreet

# --- 1. The call is the holder's loss -----------------------------------------
# The market is the SOFR curve plus the Hull-White parameters the lattice
# needs: the curve fixes today's discount factors, the model how rates may
# move from here. An empty schedule is the bullet on the same lattice, so the
# difference between the two values is the issuer's call option and nothing
# else. The holder is short it, so the callable is always worth less.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_hull_white("USD", MEAN_REVERSION, SIGMA)
)
callable_ = hlx.products.callable_bond(BOND, [{"date": FIRST_CALL, "price": 100.0, "kind": "call"}, {"date": SECOND_CALL, "price": 100.0, "kind": "call"}])
bullet = hlx.products.callable_bond(BOND, [])
bullet_value, callable_value = bullet.npv(market), callable_.npv(market)
print(f"bullet, dirty per 100    {bullet_value:.6f}")
print(f"callable, dirty per 100  {callable_value:.6f}")
print(f"issuer's call worth      {bullet_value - callable_value:.6f}")
assert callable_value < bullet_value, "the holder is short the call"

# --- 2. OAS from a quoted price and back --------------------------------------
# The quote prices in two things the curve does not: the issuer's credit and
# liquidity. The OAS is the flat continuously compounded spread added to the
# curve, on the same lattice and with the call still exercised optimally,
# that brings the model price to the quote. "Option-adjusted" because the
# option's value is already taken out: what is left is pay for credit. Desks
# quote it at the bond's own frequency, m (exp(s/m) - 1).
oas = hlx.bonds.callable_oas(callable_, market, QUOTE)
repriced = hlx.bonds.clean_price_at_oas(callable_, market, oas)
semiannual = hlx.models.compounded_oas(oas, hlx.dates.Frequency.SemiAnnual)
print(f"quoted clean             {QUOTE:.4f}")
print(f"OAS, continuous          {oas * 10_000:.3f} bp")
print(f"OAS, semiannual          {semiannual * 10_000:.3f} bp")
print(f"repriced clean           {repriced:.6f}")
assert abs(repriced - QUOTE) < 1e-6, "the OAS gives the quote back"
assert hlx.bonds.clean_price_at_oas(callable_, market, oas + 0.0001) < repriced, "price falls as spread rises"
assert abs(semiannual - 2.0 * (math.exp(oas / 2.0) - 1.0)) < 1e-15

# --- 3. Yield to each call, and the yield to worst ----------------------------
# A yield needs one set of cash flows, and a callable has several: one for
# each date the issuer might redeem. Each call date is a scenario in which the
# bond pays its coupons to that date and then the call price. The yield to
# worst is the lowest of these yields and the yield to maturity: the return a
# buyer is sure of whatever the issuer does. A par call on a coupon date is
# exactly a shorter bond maturing that day.
dirty = QUOTE + BOND.accrued(SETTLEMENT)
to_maturity = BOND.yield_(dirty, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, STREET)
to_first = hlx.bonds.yield_to_call(callable_, dirty, FIRST_CALL, SETTLEMENT, STREET)
to_second = hlx.bonds.yield_to_call(callable_, dirty, SECOND_CALL, SETTLEMENT, STREET)
worst_date, worst = hlx.bonds.yield_to_worst(callable_, dirty, SETTLEMENT, STREET)
print(f"yield to maturity        {to_maturity:.6%}")
print(f"yield to {FIRST_CALL}    {to_first:.6%}")
print(f"yield to {SECOND_CALL}    {to_second:.6%}")
print(f"yield to worst           {worst:.6%} on {worst_date}")
assert worst == min(to_maturity, to_first, to_second)
assert hlx.bonds.yield_to_maturity_scenario(callable_, dirty, SETTLEMENT, STREET) == to_maturity
shorter = hlx.products.fixed_rate_bond(
    "USD", ISSUE, FIRST_CALL, coupon=COUPON, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.Thirty360
)
assert abs(to_first - shorter.yield_(dirty, SETTLEMENT, hlx.bonds.PriceBasis.Dirty, STREET)) < 1e-12
# Bought above par, an early par call returns less of the premium paid, so
# the first call is worse than running to maturity.
assert to_first < to_maturity

# --- 4. Effective duration, convexity and DV01 --------------------------------
# A bullet's yield duration assumes the flows are fixed, but the callable's
# flows depend on rates: as rates fall the call comes into the money and the
# bond stops gaining. Effective measures shift the whole curve on the lattice
# (the OAS is exactly such a parallel shift) and let the exercise respond.
# They are read here against central differences of one basis point.
risk = hlx.bonds.effective_risk(callable_, market, oas)
duration, convexity, dv01 = risk.effective_duration(), risk.effective_convexity(), risk.effective_dv01()
h = 0.0001
up = hlx.bonds.clean_price_at_oas(callable_, market, oas + h)
down = hlx.bonds.clean_price_at_oas(callable_, market, oas - h)
print(f"effective duration       {duration:.6f}")
print(f"effective convexity      {convexity:.6f}")
print(f"effective DV01 per 100   {dv01:.6f}")
print(f"bumped DV01 per 100      {(down - up) / 2.0:.6f}")
assert abs(dv01 - (down - up) / 2.0) < 1e-6, "DV01 is the one-basis-point bump"
assert abs(duration - (down - up) / (2.0 * h) / repriced) < 1e-4
assert abs(convexity - (up - 2.0 * repriced + down) / (h * h) / repriced) < 0.5
assert dv01 > 0.0

# --- 5. A put is the holder's option -----------------------------------------
# Swap the issuer's call for a holder's put at par on one date: if rates have
# risen (or the issuer's credit has weakened) the holder hands the bond back
# at par. The holder is now long an option, so the bond is worth more than the
# bullet, and its value lies between the bullet and the bullet plus a sure
# par redemption.
putable = hlx.products.callable_bond(BOND, [{"date": dt.date(2029, 8, 15), "price": 100.0, "kind": "put"}])
putable_value = putable.npv(market)
print(f"putable, dirty per 100   {putable_value:.6f}")
print(f"holder's put worth       {putable_value - bullet_value:.6f}")
assert putable_value > bullet_value > callable_value
