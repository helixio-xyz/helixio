"""Every curve helper a recipe builds from, one recipe role at a time, in seven steps.

What it is
    A recipe says how a market builds the curves under one collateral key:
    an ordered list of discount segments, each a role and the template whose
    quotes solve it, and for each projection index whether it telescopes onto
    the discount curve or has a strip of its own. A quote sheet is the grid:
    every quote on it becomes one helper (a calibration instrument), the instrument struck at
    that quote, and the market solves each curve so every calibration instrument is worth
    nothing on it, one pillar per quote. This example marks a market through
    every role a recipe can hold: the eleven the shipped recipes use, and the
    window, which a desk declares in a recipe of its own.

Convention
    A locator says where a quote sits: a tenor (`5Y`) for a deposit, swap,
    FX swap, NDF or cross-currency swap; a meeting date for a policy swap; a
    contract code (`DEC26`) for a future, quoted as 100 minus its rate; two
    dates joined by `..` for a window. Rates are decimals. An FX swap is an
    outright in USD per EUR, an NDF an outright in KRW per USD, a fixed-float
    cross-currency swap the fixed TRY rate against SOFR flat. A cross key
    `X-CSA-Y` is X's cash flows under collateral posted in Y.

What it shows
    1. the roles the shipped recipes build from, read from a bare market;
    2. one own curve from four segments (deposit, policy, futures, swaps),
       with SOFR projected off it by telescoping, and the quote it drops
       where two segments overlap;
    3. an index with its own strip: EURIBOR 3M solved over the €STR discount;
    4. FX swaps and basis solving EUR under USD, and USD under EUR derived
       from it through the collateral switch (triangulated);
    5. a fixed-float cross-currency swap solving TRY under USD with no TRY
       curve of its own;
    6. NDF outrights solving KRW under USD, and KRW under EUR triangulated
       through USD;
    7. a window the desk fixes, in a recipe its own data source supplies.

Market
    `USD_SOFR_LADDER`, `EUR_CLOSE` and `FX_SPOTS` (made-up closes and spots)
    from the shared `market` module. The USD/TRY and USD/KRW spots, the TRY
    fixed rates, the KRW NDF outrights, the EUR/USD FX swaps and basis, and
    the year-end window are made up for illustration, not a market record.

Run (from examples/python)
    python -m curves.recipe_helpers
    cargo run -p helixio-examples --example curves-recipe_helpers
"""

import datetime as dt
import math

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_LADDER

D = dt.date
# Made-up data for illustration, not a market record.
LOCAL_SPOTS = [("USD", "TRY", 42.15), ("USD", "KRW", 1392.5)]
CROSS = {
    "EUR-USD-FXSWAP": {"1M": 1.14519, "3M": 1.14821, "6M": 1.15264, "1Y": 1.16085},
    "EUR-USD-ESTR-SOFR-BASIS": {"2Y": -0.0011, "5Y": -0.0014, "10Y": -0.0013, "30Y": -0.0008},
}
TRY_FIXED = {"TRY-USD-CCS": {"1Y": 0.33, "2Y": 0.30, "3Y": 0.28, "5Y": 0.26}}
KRW_NDF = {"KRW-USD-NDF": {"1M": 1390.9, "3M": 1387.6, "6M": 1382.7, "1Y": 1373.0}}
TURN = (D(2026, 12, 31), D(2027, 1, 5))
DESK_SHEET = {
    "USD-SOFR-DEPO": {"1W": 0.03952},
    "USD-SOFR-MeetingOIS": {"2026-12-09": 0.03816, "2026-12-31..2027-01-05": 0.0405},
    "USD-SOFR-OIS": {"2Y": 0.03745, "5Y": 0.03768, "10Y": 0.03951},
}
#: The roles the shipped recipes use. `window` is not among them: only a
#: recipe a desk states for itself fixes one.
SHIPPED_ROLES = {
    "deposit", "policy", "futures", "swaps", "telescoping", "own_strip",
    "fx_swaps", "basis", "triangulated", "fixed_float_xccy", "ndf",
}


def entries(sheet):
    """The sheet's quotes in order, as (template, locator, quote)."""
    return [(template, locator, quote) for template, row in sheet.items() for locator, quote in row.items()]


def worst_calibration_instrument(market, key, sheet):
    """The largest value, per unit notional, of any quote's instrument on the
    market that sheet marked: zero when every quote reprices."""
    return max(abs(calibration_instrument.instrument().npv(market)) for calibration_instrument in market.recipe_calibration_instruments(key, sheet))


def roles_of(market, key):
    rows = market.recipes().to_dict()
    return [role for k, role in zip(rows["key"], rows["role"]) if k == key]


def zero(market, currency, collateral, day):
    t = (day - MARKET_DATE).days / 365
    return -math.log(market.discount_factor(currency, day, collateral=collateral)) / t


class DeskRecipes:
    """A desk's data source for recipes: its own USD curve, with the year-end
    turn fixed as a window whatever the sheet's grid."""

    def recipes(self, ask):
        return [
            hlx.curves.RecipeSpec(
                "USD",
                "USD",
                [("deposit", "USD-SOFR-DEPO"), ("policy", "USD-SOFR-MeetingOIS"), ("swaps", "USD-SOFR-OIS")],
                {"SOFR": "telescoping"},
                windows=[("USD-SOFR-MeetingOIS", *TURN)],
            )
        ]


# --- 1. The roles a recipe builds from ----------------------------------------------
# A bare market lists every shipped recipe, one row per segment and one per
# projection source. The role says what kind of helper a quote becomes: a
# deposit, a meeting-dated policy swap, a future, a par swap, an FX swap, a
# basis swap, a fixed-float cross-currency swap or an NDF. Two roles quote
# nothing: a telescoping projection reads its discount curve, and a
# triangulated key is the ratio of three others.
base = hlx.MarketContext(MARKET_DATE)
rows = base.recipes().to_dict()
first = {}
for key, curve, role, template in zip(rows["key"], rows["curve"], rows["role"], rows["template"]):
    first.setdefault(role, (key, curve, template))
for role in sorted(first):
    key, curve, template = first[role]
    print(f"{role:<17} e.g. {key:<12} {curve:<20} {template or '(derived)'}")
assert set(first) == SHIPPED_ROLES, f"shipped roles {sorted(first)}"

# --- 2. One own curve from four segments --------------------------------------------
# The USD recipe reads its sheet short end first: an overnight deposit, the
# 9 December policy meeting, three SOFR futures, then par OIS swaps. Each
# quote becomes one calibration instrument whose pillar is the date it fixes, so the curve has
# one pillar per quote and every calibration instrument reprices. SOFR telescopes: one OIS curve
# both discounts and projects, so the projection is the discount curve.
#
# The segments' order is also their precedence. Quote DEC26 as well and it
# starts on 16 December, inside the window the 9 December meeting opens, which
# runs to 28 January: the two would price the same weeks, so the recipe keeps
# the meeting, drops the future and reports it beside the curve.
market = base.with_recipe_quotes("USD", USD_SOFR_LADDER)
calibration_instruments = base.recipe_calibration_instruments("USD", USD_SOFR_LADDER)
for calibration_instrument in calibration_instruments:
    print(f"  {calibration_instrument.label():<16} {calibration_instrument.quote():>9.5f} -> pillar {calibration_instrument.pillar()}")
usd = market.curve("discount(USD)")
assert usd.parameter_count() == len(calibration_instruments) == len(entries(USD_SOFR_LADDER)), "one pillar per quote"
assert len(market.dropped_quotes()) == 0, "the ladder's segments meet cleanly"
overlapping = {**USD_SOFR_LADDER, "USD-SOFR-3M-FUT": {"DEC26": 96.105, **USD_SOFR_LADDER["USD-SOFR-3M-FUT"]}}
dropped = base.with_recipe_quotes("USD", overlapping).dropped_quotes()
print(dropped)
assert dropped.to_dict()["locator"] == ["DEC26"], "DEC26 overlaps the December meeting"
assert worst_calibration_instrument(market, "USD", USD_SOFR_LADDER) < 1e-10, "every quote reprices"
assert base.recipe("USD").telescopes("SOFR"), "SOFR telescopes"
assert market.curve("projection(USD-SOFR)").discount(D(2030, 1, 4)) == usd.discount(D(2030, 1, 4))

# --- 3. An index with its own strip -------------------------------------------------
# EUR discounts on €STR, which telescopes, while EURIBOR 3M carries credit and
# term premium over the overnight rate, so it has a strip of its own: par
# EURIBOR swaps solved for the EURIBOR forward curve over the €STR discount
# curve already built. A forward on it sits above the €STR forward.
market = market.with_recipe_quotes("EUR", EUR_CLOSE)
eur = base.recipe("EUR")
print(f"\nEUR projects {eur.projection_indices()}: EURIBOR on {eur.own_strip('EURIBOR')}")
euribor, estr = market.curve("projection(EUR-EURIBOR-3M)"), market.curve("projection(EUR-ESTR)")
start, end = D(2027, 11, 4), D(2028, 2, 4)
print(f"3M forward from {start}: EURIBOR {euribor.forward_rate(start, end):.4%}, €STR {estr.forward_rate(start, end):.4%}")
assert eur.own_strip("EURIBOR") == "EUR-EURIBOR-3M-IRS" and eur.telescopes("ESTR")
assert euribor.parameter_count() == len(EUR_CLOSE["EUR-EURIBOR-3M-IRS"]), "one pillar per EURIBOR quote"
assert worst_calibration_instrument(market, "EUR", EUR_CLOSE) < 1e-10, "every €STR and EURIBOR quote reprices"
assert euribor.forward_rate(start, end) > estr.forward_rate(start, end), "the term premium"

# --- 4. FX swaps and basis, and the triangulated mirror -----------------------------
# EUR under USD collateral is one curve: FX swaps at the short end, basis swaps
# beyond, one ladder. Marked under USD-CSA-EUR, the market also declares USD
# under EUR as the collateral switch, D(EUR) · D(USD) / D(EUR-CSA-USD), the
# triangulated role, which quotes nothing.
market = market.with_fx_rates(FX_SPOTS + LOCAL_SPOTS).with_recipe_quotes("USD-CSA-EUR", CROSS)
eur_u = market.curve("discount(EUR-CSA-USD)")
print(f"\nEUR-CSA-USD {roles_of(base, 'EUR-CSA-USD')}: {eur_u.parameter_count()} pillars")
print(f"USD-CSA-EUR {roles_of(base, 'USD-CSA-EUR')} via {market.discount_via('USD', collateral='EUR')}")
assert eur_u.parameter_count() == len(entries(CROSS)), "FX swaps and basis are one ladder"
assert worst_calibration_instrument(market, "USD-CSA-EUR", CROSS) < 1e-10, "every FX swap and basis quote reprices"
day = D(2036, 11, 4)
switch = market.discount_factor("EUR", day) * market.discount_factor("USD", day) / eur_u.discount(day)
assert abs(market.discount_factor("USD", day, collateral="EUR") - switch) < 1e-14, "the switch, exactly"

# --- 5. A fixed-float cross-currency swap ------------------------------------------
# For a currency whose own rates market is thin, the market quotes the fixed
# rate on a TRY leg against SOFR flat on a USD leg. Those calibration instruments solve TRY under
# USD collateral straight from the USD curves and the spot, so no TRY curve of
# its own is needed. A lira rate in the high twenties shows in the zero rate.
market = market.with_recipe_quotes("TRY-CSA-USD", TRY_FIXED)
try_u = market.curve("discount(TRY-CSA-USD)")
print(f"\nTRY-CSA-USD {roles_of(base, 'TRY-CSA-USD')}: {try_u.parameter_count()} pillars, 3Y zero {zero(market, 'TRY', 'USD', D(2029, 11, 2)):.2%}")
assert try_u.parameter_count() == len(entries(TRY_FIXED)), "one pillar per quote"
assert worst_calibration_instrument(market, "TRY-CSA-USD", TRY_FIXED) < 1e-10, "every fixed rate reprices"
assert ("discount", "TRY") not in market.contents(), "no TRY own curve"
assert zero(market, "TRY", "USD", D(2029, 11, 2)) > 0.20

# --- 6. NDF outrights, and a third-currency triangle --------------------------------
# A non-deliverable currency's offshore curve comes from its NDF outrights:
# each settles in dollars on the fixing, so it pins KRW under USD collateral.
# The sheet quotes KRW per USD as the market does; the calibration instrument reads its quote in
# the template's own direction, USD per KRW. KRW under EUR collateral is not
# quoted at all: it is triangulated through USD, D(EUR) · D(KRW-CSA-USD) /
# D(EUR-CSA-USD), from three curves the market now holds.
market = market.with_recipe_quotes("KRW-CSA-USD", KRW_NDF).with_discount_via("KRW", "USD", collateral="EUR")
krw_u = market.curve("discount(KRW-CSA-USD)")
print(f"\nKRW-CSA-USD {roles_of(base, 'KRW-CSA-USD')}: {krw_u.parameter_count()} pillars")
for (_, tenor, outright), calibration_instrument in zip(entries(KRW_NDF), market.recipe_calibration_instruments("KRW-CSA-USD", KRW_NDF)):
    print(f"  {tenor:>3} {outright:>8} KRW per USD -> calibration instrument quote {calibration_instrument.quote():.8f} USD per KRW")
    assert abs(calibration_instrument.quote() * outright - 1) < 1e-12, "the same outright, turned"
assert worst_calibration_instrument(market, "KRW-CSA-USD", KRW_NDF) < 1e-10, "every NDF reprices"
day = D(2027, 5, 4)
triangle = market.discount_factor("EUR", day) * krw_u.discount(day) / eur_u.discount(day)
print(f"KRW under EUR via {market.discount_via('KRW', collateral='EUR')}: DF {market.discount_factor('KRW', day, collateral='EUR'):.8f} on {day}")
assert abs(market.discount_factor("KRW", day, collateral="EUR") - triangle) < 1e-14, "the ratio of its three sources"

# --- 7. A window the desk fixes -----------------------------------------------------
# A recipe a desk states for itself can fix a window: a policy swap over the
# year-end turn, quoted whatever else the sheet's grid holds. The desk's data
# source supplies the recipe for the keys a book discounts on; the window row
# then sits in the recipe, the sheet quotes it as `start..end`, and it is one
# more pillar, at the window's end. A log-linear curve holds one forward
# between two pillars, so the turn's level reaches back to the deposit's
# pillar and the forward into the turn reads as the one across it. Past it,
# the 9 December meeting swap pins a lower rate. A step curve with a pillar at
# the window's start, the policy path `curves/curve_helpers` builds, confines
# the turn to its days.
book = hlx.Book().add("USD-5Y", hlx.templates.get("USD-SOFR-OIS").swap(MARKET_DATE).with_maturity("5Y").with_fixed_rate(0.038).build(), 1.0)
desk = hlx.MarketContext(MARKET_DATE).with_recipes_from(book, DeskRecipes())
window = desk.recipe("USD").windows().to_dict()
print(f"\ndesk USD {roles_of(desk, 'USD')}: window on {window['template'][0]} {window['start'][0]}..{window['end'][0]}")
desk = desk.with_recipe_quotes("USD", DESK_SHEET)
curve = desk.curve("discount(USD)")
into, across = curve.forward_rate(D(2026, 12, 10), TURN[0]), curve.forward_rate(*TURN)
after = curve.forward_rate(TURN[1], D(2027, 1, 28))
print(f"{curve.parameter_count()} pillars; forward into the turn {into:.4%}, across it {across:.4%}, after it {after:.4%}")
assert "window" in roles_of(desk, "USD") and window["start"] == [TURN[0]]
assert curve.parameter_count() == len(entries(DESK_SHEET)), "the window is one more pillar"
assert worst_calibration_instrument(desk, "USD", DESK_SHEET) < 1e-10, "every quote reprices, the window's too"
assert abs(into - across) < 1e-12, "one forward between two pillars"
assert across > after, "the turn's level ends with the window"
print("\nthe market holds:", ", ".join(key for role, key in market.contents() if role == "discount"))
