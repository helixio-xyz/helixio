"""A European option on a Treasury-style note at the 2 November 2026 close.

What it is
    The right to buy (call) or sell (put) a fixed-rate note at a stated price
    on one expiry date. Dealers write these for asset managers who want to add
    or shed duration at a level, and they are the building block of callable
    bonds. The option is on the note's price, but the market quotes its
    volatility in yield terms, so the desk converts one into the other.

Convention
    Strikes are quoted per 100 clean, as the note trades; the cash paid at
    exercise is the strike plus the accrued on the exercise settlement date
    (the dirty strike). The yield-vol engine prices Black on the forward dirty
    price, with a price volatility of yield vol x forward duration x forward
    yield (lognormal surface) or yield vol x forward duration x forward price
    (normal surface), and discounts the payoff from expiry on the collateral
    curve. The Hull-White engine instead prices the note as a portfolio of
    zero-coupon options (Jamshidian's decomposition) on a fitted short-rate
    model. Expiry is measured on ACT/365 Fixed from the valuation date.

What it shows
    1. Black on the forward price, and the price volatility it uses;
    2. put-call parity: a call less a put is a forward purchase at the strike;
    3. three ways to state one strike: clean, dirty, or as a yield;
    4. the premium rebuilt from the Black-76 kernel;
    5. a normal (basis-point) yield vol surface;
    6. the Hull-White engine: parity holds there too, and vol adds value.

Market
    `USD_SOFR_CLOSE` (made-up SOFR OIS par closes) from the shared `market`
    module. The note, the yield vol surfaces and the Hull-White parameters are
    made-up data for illustration, not a market record.

Run (from examples/python)
    python -m bonds.bond_option
    cargo run -p helixio-examples --example bonds-bond_option
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: a fictional 3.75%
# semiannual note maturing in August 2033, six-month options on it struck at
# 99.50 clean, yield vol surfaces by expiry (rows) x underlying tenor
# (columns, years), and Hull-White mean reversion 3% with sigma 90bp.
EXPIRY = dt.date(2027, 5, 3)
STRIKE = 99.50
EXPIRIES = [0.25, 0.5, 1.0, 2.0]
TENORS = [2.0, 5.0, 10.0]
LOGNORMAL_VOLS = [[0.235, 0.215, 0.205], [0.230, 0.212, 0.202], [0.224, 0.208, 0.199], [0.218, 0.204, 0.196]]
NORMAL_VOLS = [[0.0094, 0.0089, 0.0084], [0.0093, 0.0088, 0.0083], [0.0091, 0.0087, 0.0082], [0.0089, 0.0085, 0.0081]]
MEAN_REVERSION, SIGMA = 0.03, 0.009
SEEN = ("forward_dirty", "forward_yield", "forward_duration", "yield_vol", "price_vol",
        "accrued_at_exercise", "dirty_strike", "expiry_years")


def diagnosed(seen):
    """The option's pricing diagnostics, as a dict of their readings."""
    return {
    "forward_dirty": seen.forward_dirty,
    "forward_yield": seen.forward_yield,
    "forward_duration": seen.forward_duration,
    "yield_vol": seen.yield_vol,
    "price_vol": seen.price_vol,
    "accrued_at_exercise": seen.accrued_at_exercise,
    "dirty_strike": seen.dirty_strike,
    "expiry_years": seen.expiry_years,
    }

note = hlx.products.fixed_rate_bond(
    "USD", dt.date(2023, 8, 15), dt.date(2033, 8, 15), coupon=0.0375, frequency=hlx.dates.Frequency.SemiAnnual, day_count=hlx.dates.DayCountFraction.ActActIcma
)
lognormal = hlx.vols.RateVolSurface(EXPIRIES, TENORS, LOGNORMAL_VOLS, hlx.vols.VolConvention.Lognormal)
normal = hlx.vols.RateVolSurface(EXPIRIES, TENORS, NORMAL_VOLS, hlx.vols.VolConvention.Normal)
curves = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
market = curves.with_bond_yield_vols("USD", lognormal).with_hull_white("USD", MEAN_REVERSION, SIGMA)
df = market.curve("discount(USD)").discount(EXPIRY)


def option(kind, strike=STRIKE, strike_kind=hlx.bonds.BondStrikeKind.Clean, engine=hlx.products.BondOptionEngine.YieldVol):
    return hlx.products.bond_option(note, EXPIRY, strike=strike, strike_kind=strike_kind, kind=kind, engine=engine)


# --- 1. Black on the forward price ---------------------------------------------
# The note's forward dirty price at exercise settlement is today's dirty price
# carried on the curve. The surface quotes a yield vol for a six-month expiry
# on a (roughly) seven-year note; the engine turns it into a price vol through
# the forward's duration and yield, because a 1% relative move in yield moves
# the price by duration x yield percent. A call is worth more than its
# discounted intrinsic value and less than the discounted forward itself.
call = option(hlx.products.OptionKind.Call)
premium = call.npv(market)
seen = diagnosed(call.diagnostics(market))
forward, strike = seen["forward_dirty"], seen["dirty_strike"]
for field in SEEN:
    print(f"{field:20s} {seen[field]:.6f}")
print(f"{'call premium':20s} {premium:.6f}")
assert forward == hlx.bonds.forward_price(note, market, EXPIRY, hlx.bonds.PriceBasis.Dirty), "spot carried to exercise"
assert abs(strike - (STRIKE + seen["accrued_at_exercise"])) < 1e-12, "a clean strike pays the accrued on top"
assert abs(seen["price_vol"] - seen["yield_vol"] * seen["forward_duration"] * seen["forward_yield"]) < 1e-15
assert df * max(forward - strike, 0.0) < premium < df * forward

# --- 2. Put-call parity ------------------------------------------------------
# Long a call and short a put at the same strike is buying the note forward
# at the strike, whatever the volatility: C - P = DF(T) (F - K). A dealer uses
# it to check a vol quote is consistent across the two sides.
put = option(hlx.products.OptionKind.Put)
put_premium = put.npv(market)
print(f"call - put           {premium - put_premium:.6f}")
print(f"DF (F - K)           {df * (forward - strike):.6f}")
assert abs((premium - put_premium) - df * (forward - strike)) < 1e-10

# --- 3. Three ways to state one strike ---------------------------------------
# A client may write the strike clean (99.50), dirty (99.50 plus the accrued
# at exercise), or as the yield at which the note prices 99.50 clean on the
# exercise date. All three are the same economic option, and price the same.
strike_yield = note.yield_(STRIKE, EXPIRY, hlx.bonds.PriceBasis.Clean, hlx.bonds.YieldConvention.Default)
by_dirty = option(hlx.products.OptionKind.Call, STRIKE + seen["accrued_at_exercise"], hlx.bonds.BondStrikeKind.Dirty).npv(market)
by_yield = option(hlx.products.OptionKind.Call, strike_yield, hlx.bonds.BondStrikeKind.Yield).npv(market)
print(f"strike yield         {strike_yield:.6%}")
print(f"struck dirty         {by_dirty:.6f}")
print(f"struck at yield      {by_yield:.6f}")
assert abs(by_dirty - premium) < 1e-12
assert abs(by_yield - premium) < 1e-9

# --- 4. The premium rebuilt from the Black-76 kernel -------------------------
# Nothing hidden: the engine's resolved inputs through Black-76 (undiscounted,
# on the forward), discounted from expiry, land on the booked premium to the
# bit. Face is 100, so the per-100 premium is the value.
undiscounted = hlx.models.black76(forward, strike, seen["price_vol"], seen["expiry_years"], hlx.products.OptionKind.Call)
print(f"Black-76 x DF        {undiscounted * df:.6f}")
assert undiscounted * df == premium
assert seen["expiry_years"] == (EXPIRY - MARKET_DATE).days / 365.0

# --- 5. A normal yield vol surface -------------------------------------------
# Quoted in basis points of yield, a normal vol converts with the forward
# price instead of the forward yield, and the premium is Bachelier's on the
# price. The forward and the parity relation do not depend on the surface.
on_normal = curves.with_bond_yield_vols("USD", normal)
normal_premium = call.npv(on_normal)
normal_seen = diagnosed(call.diagnostics(on_normal))
print(f"normal yield vol     {normal_seen['yield_vol'] * 10_000:.2f} bp")
print(f"normal price vol     {normal_seen['price_vol']:.6f} per 100")
print(f"normal premium       {normal_premium:.6f}")
assert abs(normal_seen["price_vol"] - normal_seen["yield_vol"] * normal_seen["forward_duration"] * forward) < 1e-12
assert normal_seen["forward_dirty"] == forward
assert abs((normal_premium - put.npv(on_normal)) - df * (forward - strike)) < 1e-10

# --- 6. The Hull-White engine ------------------------------------------------
# Under a one-factor short-rate model the note's price at expiry is
# decreasing in the short rate, so the call splits into calls on each
# remaining cash flow, each struck at that flow's value at the critical rate
# (Jamshidian). The model is fitted to today's curve, so the forward is the
# same and parity holds as before; more short-rate volatility means a more
# valuable option.
hw_call, hw_put = option(hlx.products.OptionKind.Call, engine=hlx.products.BondOptionEngine.HullWhite), option(hlx.products.OptionKind.Put, engine=hlx.products.BondOptionEngine.HullWhite)
hw_premium = hw_call.npv(market)
calmer = market.with_hull_white("USD", MEAN_REVERSION, SIGMA / 2.0)
print(f"Hull-White call      {hw_premium:.6f}")
print(f"  at half the sigma  {hw_call.npv(calmer):.6f}")
assert abs((hw_premium - hw_put.npv(market)) - df * (forward - strike)) < 1e-9
assert hw_call.npv(calmer) < hw_premium, "vol adds value"
