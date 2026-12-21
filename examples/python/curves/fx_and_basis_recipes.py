"""A market built from recipes: discount curves, an FX spot, FX swaps and the cross-currency basis, in five steps.

What it is
    A `MarketContext` builds its curves from recipes. A recipe is keyed by
    collateral and says, segment by segment, which quoted instruments solve
    which curve. "USD" and "EUR" are each currency's cash under its own
    collateral, discounted on its overnight curve. No market quotes a curve
    for one currency's cash under the other's collateral, so the EUR/USD
    collateral market is implied: one curve, EUR under USD, solved from
    EUR/USD FX swaps at the short end and the €STR/SOFR cross-currency basis
    beyond. USD under EUR is read off that curve through the collateral
    switch, D(USD under EUR) = D(EUR) · D(USD) / D(EUR under USD), so the two
    directions agree on every FX forward.

Convention
    An FX quote is `(base, quote, rate)`, `rate` units of `quote` per `base`,
    and settles on the pair's spot date (two business days for EUR/USD), so
    the rate for today is the spot carried back through the two curves. An
    FX swap is quoted as its far outright, in USD per EUR. A basis spread is
    paid on the EUR leg of a mark-to-market resetting €STR/SOFR swap. A
    negative basis puts the FX swap outrights above the forward the two
    own-collateral curves imply, EUR under USD collateral about the basis
    below EUR's own zero rates, and USD under EUR collateral as far above
    USD's.

What it shows
    1. the recipes for the four keys, read from a bare market: two solved
       from swaps, one from FX swaps and basis, one derived;
    2. the two own-collateral discount curves marked from sheets, every quote
       repricing;
    3. the FX spot: its settlement date, today's rate, and the forward the two
       curves alone imply;
    4. the cross sheet, refused without a spot, then one ladder of nine
       pillars, every quote repricing, and USD under EUR read off it exactly
       at every date;
    5. one USD swap discounted under each collateral.

Market
    `USD_SOFR_LADDER`, `EUR_CLOSE` and `FX_SPOTS` (made-up par closes and
    spots) from the shared `market` module. The FX swap outrights and the
    basis spreads below are made up for illustration, not a market record.

Run (from examples/python)
    python -m curves.fx_and_basis_recipes
    cargo run -p helixio-examples --example curves-fx_and_basis_recipes
"""

import datetime as dt
import math

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_LADDER

# Made-up data for illustration, not a market record: EUR/USD FX swaps as far
# outrights in USD per EUR, then €STR/SOFR basis spreads on the EUR leg.
CROSS = {
    "EUR-USD-FXSWAP": {"1M": 1.14519, "3M": 1.14821, "6M": 1.15264, "1Y": 1.16085},
    "EUR-USD-ESTR-SOFR-BASIS": {"2Y": -0.0011, "3Y": -0.0012, "5Y": -0.0014, "10Y": -0.0013, "30Y": -0.0008},
}
FX_SWAPS, BASIS = CROSS["EUR-USD-FXSWAP"], CROSS["EUR-USD-ESTR-SOFR-BASIS"]
EURUSD = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))
FIVE_YEARS = dt.date(2031, 11, 4)
KEYS = ["USD", "EUR", "EUR-CSA-USD", "USD-CSA-EUR"]


def segments(market, key):
    """The discount rows of `key`'s recipe, in order, as (role, template)."""
    rows = market.recipes().to_dict()
    table = zip(rows["key"], rows["curve"], rows["role"], rows["template"])
    return [(role, template) for k, curve, role, template in table if k == key and curve == "discount"]


def worst_calibration_instrument(market, key, sheet):
    """The largest value, per unit notional, of any quote's instrument on the
    market that sheet marked: zero when every quote reprices."""
    return max(abs(calibration_instrument.instrument().npv(market)) for calibration_instrument in market.recipe_calibration_instruments(key, sheet))


def zero_gap(market, currency, collateral, day):
    """How far `currency` under `collateral` sits above `currency`'s own zero
    rate at `day`, continuously compounded."""
    own = market.discount_factor(currency, day)
    under = market.discount_factor(currency, day, collateral=collateral)
    return math.log(own / under) / ((day - MARKET_DATE).days / 365)


# --- 1. The recipes for four keys -------------------------------------------------
# A bare market already knows how it would build each curve. USD and EUR are
# discount curves of their own, each also projecting its overnight index. EUR
# under USD is discounting only, its short end FX swaps and its long end the
# basis. USD under EUR quotes nothing: it is triangulated through USD, the
# switch, so it is read off EUR under USD and the two own curves. A trade
# under the other currency's collateral still projects its index off its own
# currency's curves: the collateral changes the discounting only.
base = hlx.MarketContext(MARKET_DATE)
recipes = {key: base.recipe(key) for key in KEYS}
for key, recipe in recipes.items():
    print(f"{key:<12} {recipe.currency()}  projects {recipe.projection_indices()}")
    for role, template in segments(base, key):
        print(f"    {role:<12} {template}")
assert [role for role, _ in segments(base, "EUR-CSA-USD")] == ["fx_swaps", "basis"], "FX swaps, then basis"
assert list(CROSS) == [template for _, template in segments(base, "EUR-CSA-USD")], "the sheet follows the recipe"
assert recipes["EUR-CSA-USD"].projection_indices() == [], "discounting only"
assert recipes["USD-CSA-EUR"].discount_via() == "USD", "USD under EUR is the switch"
assert segments(base, "USD-CSA-EUR") == [("triangulated", "USD")], "it quotes nothing"
assert recipes["USD"].telescopes("SOFR"), "one OIS curve discounts and projects"

# --- 2. The discount curves under own collateral ----------------------------------
# Each own-collateral sheet goes through its recipe: one pillar per quote, and
# every quote's instrument is worth nothing on the curve it solved. These two
# curves come first because the cross sheet is solved against them.
market = base.with_recipe_quotes("USD", USD_SOFR_LADDER).with_recipe_quotes("EUR", EUR_CLOSE)
for key, sheet in [("USD", USD_SOFR_LADDER), ("EUR", EUR_CLOSE)]:
    curve = market.curve(f"discount({key})")
    worst = worst_calibration_instrument(market, key, sheet)
    print(f"discount({key}): {curve.parameter_count()} pillars, 5Y factor {curve.discount(FIVE_YEARS):.8f}")
    assert worst < 1e-10, f"every {key} quote reprices"
assert market.discount_factor("USD", FIVE_YEARS) < market.discount_factor("EUR", FIVE_YEARS), "USD rates are higher"

# --- 3. The FX spot -----------------------------------------------------------------
# The spot links the two currencies. It settles on the spot date, so today's
# rate is the spot carried back two days through the two curves. The two
# curves alone also imply a forward to any date, by covered interest parity:
# the forward that would hold if there were no basis between them.
market = market.with_fx_rates(FX_SPOTS)
spot_date = market.fx_settlement("EUR", "USD")
today = market.fx_rate_today("EUR", "USD")
print(f"\nEUR/USD {market.fx_rate('EUR', 'USD')} settles {spot_date}; today {today:.6f}")
assert spot_date > MARKET_DATE and market.fx_rate("EUR", "USD") == EURUSD
assert today != EURUSD and abs(today / EURUSD - 1) < 1e-3, "two days of carry, no more"


def parity_outright(day):
    """USD per EUR for delivery on `day`, from the own-collateral curves alone."""
    return today * market.discount_factor("EUR", day) / market.discount_factor("USD", day)


# --- 4. FX swaps and basis: one ladder ----------------------------------------------
# The cross sheet is solved against the two own curves and the spot, so a
# market without the spot refuses it, naming what it lacks. With the spot it
# builds one curve, EUR under USD, one pillar per quote: FX swaps and basis
# swaps are one ladder. The FX swaps sit above the parity outright, which is
# the negative basis at the short end. Marking the sheet under USD-CSA-EUR
# solves the same curve and declares USD under EUR derived from it, so the
# switch holds exactly, inside, between and beyond the pillars.
try:
    base.with_recipe_quotes("USD", USD_SOFR_LADDER).with_recipe_quotes("EUR", EUR_CLOSE).with_recipe_quotes("USD-CSA-EUR", CROSS)
except ValueError as refused:
    print("\nwithout the spot:", str(refused)[:90])
else:
    raise AssertionError("the cross sheet needs the spot")
market = market.with_recipe_quotes("USD-CSA-EUR", CROSS)
eur_u = market.curve("discount(EUR-CSA-USD)")
print(f"EUR-CSA-USD {eur_u.parameter_count()} pillars; USD-CSA-EUR via {market.discount_via('USD', collateral='EUR')}")
assert eur_u.parameter_count() == len(FX_SWAPS) + len(BASIS), "one pillar per quote, one ladder"
assert worst_calibration_instrument(market, "USD-CSA-EUR", CROSS) < 1e-10, "every FX swap and basis quote reprices"
for calibration_instrument in market.recipe_calibration_instruments("USD-CSA-EUR", CROSS)[: len(FX_SWAPS)]:
    day = calibration_instrument.pillar()
    print(f"  {day}  FX swap {calibration_instrument.quote():.5f}  parity {parity_outright(day):.5f}")
    assert calibration_instrument.quote() > parity_outright(day), "the negative basis at the short end"
print(f"\n{'date':<12} {'EUR|USD gap':>12} {'USD|EUR gap':>12} {'switch error':>13}")
for day in [dt.date(2026, 12, 4), dt.date(2027, 8, 4), dt.date(2028, 11, 4), dt.date(2036, 11, 4), dt.date(2056, 11, 4)]:
    switch = market.discount_factor("EUR", day) * market.discount_factor("USD", day) / eur_u.discount(day)
    error = market.discount_factor("USD", day, collateral="EUR") - switch
    eur_gap, usd_gap = zero_gap(market, "EUR", "USD", day), zero_gap(market, "USD", "EUR", day)
    print(f"{day}  {eur_gap * 1e4:>9.2f} bp  {usd_gap * 1e4:>9.2f} bp  {error:>13.1e}")
    assert abs(error) < 1e-14, "USD under EUR is the switch, exactly"
    assert eur_gap < 0 < usd_gap and abs(eur_gap + usd_gap) < 1e-12, "one basis, seen from either side"
for tenor, spread in BASIS.items():
    day = dt.date(2026 + int(tenor[:-1]), 11, 4)
    assert abs(zero_gap(market, "EUR", "USD", day) - spread) < 0.0005, f"{tenor}: about the basis, in zero rate"

# --- 5. One swap, two discount curves -----------------------------------------------
# A USD swap names its discount curve through its CSA. Under its own
# collateral it reads discount(USD); under EUR collateral it reads USD under
# EUR, the switch just declared. Both project SOFR off the USD curve, so the
# par rate barely moves; a receiver struck above par is worth less under EUR
# collateral, where its coupons discount more.
sofr = hlx.templates.get("USD-SOFR-OIS")
draft = sofr.swap(MARKET_DATE).with_maturity("10Y").with_notional(50e6).with_fixed_rate(0.0420)
own, under_eur = draft.with_csa("USD").build(), draft.with_csa("EUR").build()
for csa, swap in [("USD", own), ("EUR", under_eur)]:
    print(f"10Y receiver at 4.20% under a {csa} CSA: npv {swap.npv(market):>14,.2f}, par {swap.par_rate(market):.5%}")
assert 0 < under_eur.npv(market) < own.npv(market), "more discounting, less value"
assert abs(own.par_rate(market) - under_eur.par_rate(market)) < 0.0001, "the projection is the same"
print("\nthe market holds:", ", ".join(key for role, key in market.contents() if role == "discount"))
