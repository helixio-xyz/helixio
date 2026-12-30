"""Single-stock options on a fictional share, at the 2 November 2026 close.

What it is
    An equity option gives the right to buy (call) or sell (put) a number of
    shares at the strike. European options exercise only at expiry; American
    ones (most listed single-stock options) on any day up to it. A barrier
    option switches on (knock-in) or off (knock-out) if the share trades
    through a level before expiry: cheaper protection for a view on the path.

Convention
    Quoted per share and traded in contracts of so many shares; here the
    quantity is the number of shares and a negative quantity is short. The
    vol surface is lognormal Black vols over listed expiry x strike, read
    sticky-strike: linear in vol across strikes, linear in total variance
    across expiries, flat beyond the grid. The European premium is
    Black-Scholes on the forward S / P(T), discounted on the dollar curve;
    the American one is Barone-Adesi-Whaley on the same spot and forward.

What it shows
    1. one statement from the USD close, the share's spot and its vol grid to
       a market;
    2. the surface read at its nodes and between them;
    3. a call and a put: put-call parity on the forward;
    4. the premium by hand: Black-76 on the forward, discounted;
    5. American exercise: worth more on a put, nothing more on a call, and a
       deep put is worth exercising now;
    6. barriers: a knock-in and a knock-out on one level add up to the
       vanilla; a level the spot has already crossed is refused;
    7. a short is the long with the sign turned;
    8. delta and vega from one report, against a spot and a vol bump;
    9. a name the market has no spot for is refused.

Limitations
    The vanilla options are priced on the dividend-free forward, so for a
    dividend payer the forward, and with it parity and early exercise, would
    be overstated. A European barrier can carry a continuous dividend yield
    and a dated cash distribution. Barrier options are European only.

Market
    `USD_SOFR_CLOSE` (made-up par closes) from the shared `market` module. The
    share NWND (Northwind, a fictional company), its spot and its vol grid
    below are made-up data for illustration, not a market record; so are the
    trade terms.

Run (from examples/python)
    python -m equity.equity_option
    cargo run -p helixio-examples --example equity-equity_option
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE

# Made-up data for illustration, not a market record: NWND's spot, and its
# lognormal vol grid at three listed expiries (the third Fridays of February,
# May and November 2027) by strike. Vols fall with strike: the equity skew,
# downside protection is dearer.
SPOT = 84.50
EXPIRIES = [dt.date(2027, 2, 19), dt.date(2027, 5, 21), dt.date(2027, 11, 19)]
STRIKES = [70.0, 80.0, 90.0, 100.0]
VOLS = [
    [0.340, 0.300, 0.270, 0.255],
    [0.325, 0.290, 0.265, 0.250],
    [0.310, 0.280, 0.260, 0.248],
]
# Made-up trade terms: options on 500 shares struck at 85, expiring Friday
# 21 May 2027.
EXPIRY, STRIKE, SHARES = EXPIRIES[1], 85.0, 500.0


def marked(spot, vols=VOLS):
    """The USD close with NWND's spot and vol grid pinned beside it."""
    surface = hlx.vols.FutureOptionVolSurface(MARKET_DATE, EXPIRIES, STRIKES, vols, hlx.vols.VolConvention.Lognormal)
    return (
        hlx.MarketContext(MARKET_DATE)
        .with_recipe_quotes("USD", USD_SOFR_CLOSE)
        .with_equity_spot("NWND", spot)
        .with_equity_vols("NWND", surface)
    )


def option(kind, quantity=SHARES, **terms):
    """An NWND `kind` on `quantity` shares at the strike and expiry above."""
    return hlx.products.equity_option(
        "NWND", "USD", strike=STRIKE, expiry=EXPIRY, kind=kind, quantity=quantity, **terms
    )


# --- 1. Mark the market --------------------------------------------------------
# An equity option reads three things: the share's spot, its vol surface, and
# the curve of the currency it pays in (here USD, discounting on SOFR). Spot
# and vols are pinned under the share's name.
market = marked(SPOT)
print(f"NWND spot {market.equity_spot('NWND')}; holds {market.contents()}")
assert market.equity_spot("NWND") == SPOT

# --- 2. Read the surface -------------------------------------------------------
# At a grid node the surface returns the node. Between nodes it interpolates,
# so a read inside a grid cell sits between the cell's corner vols.
vols = market.equity_vols("NWND")
node = vols.vol(EXPIRY, 90.0)
inside = vols.vol(dt.date(2027, 8, 20), STRIKE)
print(f"vol at May-27 / 90: {node:.4%}; at Aug-27 / 85: {inside:.4%}")
assert node == VOLS[1][2]
assert min(VOLS[1][1:3] + VOLS[2][1:3]) < inside < max(VOLS[1][1:3] + VOLS[2][1:3])

# --- 3. Call, put and parity ---------------------------------------------------
# Long a call and short a put at one strike is buying the shares forward at
# the strike: C - P = Q x (S - K x P(T)). With no dividends the forward is the
# spot carried at the dollar rate, S / P(T).
call, put = option(hlx.products.OptionKind.Call).npv(market), option(hlx.products.OptionKind.Put).npv(market)
df = market.discount_factor("USD", EXPIRY)
parity = SHARES * (SPOT - STRIKE * df)
print(f"call {call:,.2f}  put {put:,.2f}  call - put {call - put:,.2f}  Q(S - K P) {parity:,.2f}")
assert abs((call - put) - parity) < 1e-9

# --- 4. The premium by hand ----------------------------------------------------
# Black-76 on the forward F = S / P(T), at the surface's vol for the option's
# expiry and strike, over ACT/365F years, times the shares and the discount
# factor.
forward = SPOT / df
vol = vols.vol(EXPIRY, STRIKE)
years = (EXPIRY - MARKET_DATE).days / 365.0
by_hand = SHARES * df * hlx.models.black76(forward, STRIKE, vol, years, hlx.products.OptionKind.Call)
print(f"by hand {by_hand:,.2f} at vol {vol:.4%}")
assert abs(call - by_hand) < 1e-9

# --- 5. American exercise ------------------------------------------------------
# The right to exercise early is worth something on a put: a holder deep in
# the money would rather have the strike now and earn interest on it. On a
# call on a share that pays no dividend it is worth nothing: exercising early
# only pays the strike sooner. Far enough in the money, the American put is
# worth exactly its intrinsic value: exercise today.
american_put = option(hlx.products.OptionKind.Put, exercise="american").npv(market)
american_call = option(hlx.products.OptionKind.Call, exercise="american").npv(market)
deep = hlx.products.equity_option(
    "NWND", "USD", strike=120.0, expiry=EXPIRY, kind=hlx.products.OptionKind.Put, quantity=SHARES, exercise=hlx.products.ExerciseStyle.American
).npv(market)
print(f"American put {american_put:,.2f} (European {put:,.2f}); American call {american_call:,.2f}")
print(f"deep American put at 120: {deep:,.2f}, intrinsic {SHARES * (120.0 - SPOT):,.2f}")
# Explicit finite differences leave the default American approximation intact.
grid = option(hlx.products.OptionKind.Put, exercise="american").grid_prices(market, [64, 128, 256])
for row in grid:
    print(f"American grid {row['intervals']} price {row['price']:.4f}")
    assert row["price"] > put
assert american_put > put
assert american_call == call
assert abs(deep - SHARES * (120.0 - SPOT)) < 1e-6

# --- 6. Barriers ---------------------------------------------------------------
# A down-and-out call at 72 dies if NWND trades through 72 before expiry; the
# down-and-in at 72 only comes alive if it does. Between them they are the
# vanilla call, whatever the path. A down barrier above today's spot has
# already been crossed: the trade's state is not a valuation question, and it
# is refused.
paying = option(hlx.products.OptionKind.Call, barrier=72.0, barrier_kind="down_out", dividend_yield=.012,
                dividends=[("2027-01-21", .65)])
premium = paying.npv(market)
iv = paying.implied_vol(market, premium, min_vol=.09, max_vol=.45)
assert abs(paying.implied_vol(market, premium) - iv) < 1e-7
print(f"Barrier premium {premium:.4f} implied volatility {iv:.6f}")
knock_out = option(hlx.products.OptionKind.Call, barrier=72.0, barrier_kind="down_out").npv(market)
knock_in = option(hlx.products.OptionKind.Call, barrier=72.0, barrier_kind="down_in").npv(market)
print(f"down-and-out {knock_out:,.2f} + down-and-in {knock_in:,.2f} = {knock_out + knock_in:,.2f}")
assert 0.0 < knock_in < knock_out < call
assert abs((knock_out + knock_in) - call) < 1e-9
try:
    option(hlx.products.OptionKind.Call, barrier=90.0, barrier_kind="down_out").npv(market)
except hlx.PricingError as refused:
    print("a down barrier above the spot:", refused)
else:
    raise AssertionError("a barrier the spot has crossed must be refused")

# --- 7. The short --------------------------------------------------------------
# Writing the call is the long with the sign turned.
short = option(hlx.products.OptionKind.Call, quantity=-SHARES).npv(market)
print(f"short call {short:,.2f}")
assert short == -call

# --- 8. Delta and vega against bumps -------------------------------------------
# The report's delta is dollars per dollar of NWND (shares-equivalent), its
# vega dollars per vol point. A central bump of the spot, and of every vol on
# the grid by a tenth of a point, gives the same numbers to second order:
# sticky strike, so nothing else moves.
book = hlx.Book().add("NWND-C85", option(hlx.products.OptionKind.Call), 1.0)
book.attach_market(market)
report = book.report([hlx.risk.NPV, hlx.risk.equity.EQUITY_DELTA, hlx.risk.equity.EQUITY_VEGA])
print(report)
rows = dict(zip(report.to_dict()["measure"], report.to_dict()["value"]))
h = 0.01
spot_bumped = (option(hlx.products.OptionKind.Call).npv(marked(SPOT + h)) - option(hlx.products.OptionKind.Call).npv(marked(SPOT - h))) / (2.0 * h)
up = [[v + 0.001 for v in row] for row in VOLS]
down = [[v - 0.001 for v in row] for row in VOLS]
vol_bumped = (option(hlx.products.OptionKind.Call).npv(marked(SPOT, up)) - option(hlx.products.OptionKind.Call).npv(marked(SPOT, down))) / 0.2
print(f"spot bump {spot_bumped:,.4f} against {rows['EQUITY_DELTA']:,.4f}; vol bump {vol_bumped:,.4f} against {rows['EQUITY_VEGA']:,.4f}")
assert abs(spot_bumped - rows["EQUITY_DELTA"]) < 1e-4 * abs(rows["EQUITY_DELTA"])
assert abs(vol_bumped - rows["EQUITY_VEGA"]) < 1e-3 * abs(rows["EQUITY_VEGA"])

# --- 9. A name the market does not hold ----------------------------------------
# An option on a share the market has no spot for cannot be valued, and says
# which input it lacks rather than pricing on a guess.
other = hlx.products.equity_option("OTHR", "USD", strike=50.0, expiry=EXPIRY, kind=hlx.products.OptionKind.Call)
try:
    other.npv(market)
except hlx.MissingMarketInputError as refused:
    print("an unknown name:", refused)
else:
    raise AssertionError("an option on a name with no spot must be refused")
try:
    market.equity_spot("OTHR")
except hlx.MissingMarketInputError:
    pass
else:
    raise AssertionError("a spot the market does not hold must be refused")
