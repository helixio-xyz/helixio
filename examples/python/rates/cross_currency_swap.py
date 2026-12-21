"""A EUR/USD cross-currency basis swap at the 2 November 2026 close, in six steps.

What it is
    A cross-currency basis swap exchanges floating rates in two currencies on
    notionals swapped at the start and back at the end: here €STR plus a
    spread against SOFR flat. It is how banks fund in one currency from the
    other, and the spread (the cross-currency basis) is the price of dollars:
    negative when they are scarce. Under a USD CSA the euro cashflows are
    discounted on a euro curve that this basis calibrates.

Convention
    EUR €STR against USD SOFR (the `EUR-USD-ESTR-SOFR-BASIS` template): both
    legs pay quarterly, Act/360, compounding their overnight rates; the EUR
    leg is quoted (it carries the spread) and its notional is fixed; the USD
    leg is mark-to-market: at each period start its notional resets to the
    EUR notional at the forward FX rate, and the change is paid. The
    notionals are exchanged at the start at the agreed FX rate. The swap
    values in its quoted leg's currency, EUR.

What it shows
    1. one market from two closes, the spot, and the basis that solves the
       EUR curve under USD collateral;
    2. the par spread reprices the 5Y basis quote, and the swap struck at it
       is worth nothing;
    3. the two sides of one trade sum to zero, both valued in EUR;
    4. the value leg by leg, in each leg's currency, in EUR and in USD;
    5. mark-to-market resets move only the USD leg;
    6. by hand: each leg's coupons discounted on its own curve.

Market
    `USD_SOFR_CLOSE`, `EUR_CLOSE`, `FX_SPOTS` (made-up closes) and the
    `USD_SOFR_PRINTS` and `EUR_ESTR_PRINTS` (synthetic) from the shared
    `market` module, plus EUR/USD basis quotes held in this file.

Run (from examples/python)
    python -m rates.cross_currency_swap
    cargo run -p helixio-examples --example rates-cross_currency_swap
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_ESTR_PRINTS, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

# Made-up data for illustration, not a market record: EUR/USD cross-currency
# basis, the spread on €STR against SOFR flat, by tenor. Negative: euro
# holders pay up to borrow dollars.
BASIS = {"EUR-USD-ESTR-SOFR-BASIS": {"1Y": -0.0009, "2Y": -0.0011, "3Y": -0.0012, "5Y": -0.0014, "7Y": -0.0015, "10Y": -0.0015}}

# Five years from spot on 40 million euros, exchanged at the close's spot.
START, END, NOTIONAL = dt.date(2026, 11, 4), dt.date(2031, 11, 4), 40e6
SPOT = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))

# --- 1. Mark the two-currency market ------------------------------------------
# Each currency's own close builds its curves. The spot links them. The basis
# quotes then solve the one curve no single-currency sheet can: euros
# discounted under a USD CSA ("EUR-CSA-USD"), the rate euro cashflows earn
# when the collateral posted against them is dollars.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS + EUR_ESTR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
    .with_fx_rates(FX_SPOTS)
    .with_recipe_quotes("USD-CSA-EUR", BASIS)
)
curves = [e for e in market.contents() if e[0] != "fixing"]
print("market:", curves)
assert ("discount", "EUR-CSA-USD") in curves

# --- 2. The par spread --------------------------------------------------------
# Drafted at zero spread, the swap's par spread is the margin on €STR that
# makes it worth nothing. The 5Y quote on the sheet is exactly this swap, so
# the curve gives it back. Struck there, the swap is worth nothing.
eurusd = hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS")
flat = eurusd.cross_currency_swap(START, END, notional=NOTIONAL, fx_rate=SPOT, spread=0.0)
spread = flat.par_spread(market)
at_par = eurusd.cross_currency_swap(START, END, notional=NOTIONAL, fx_rate=SPOT, spread=spread)
print(f"at zero spread {flat.npv(market):,.2f} EUR; par spread {spread * 1e4:.3f}bp; at par {at_par.npv(market):,.6f}")
assert abs(spread - BASIS["EUR-USD-ESTR-SOFR-BASIS"]["5Y"]) < 1e-10
assert abs(at_par.npv(market)) < 1e-6 * NOTIONAL

# --- 3. Both sides of one trade -----------------------------------------------
# By default the holder receives the quoted (EUR) leg. Paying it is the
# counterparty's side of the same swap. Both value in the quoted leg's
# currency, so the two numbers sum to zero with no conversion.
other = eurusd.cross_currency_swap(START, END, notional=NOTIONAL, fx_rate=SPOT, spread=0.0, direction=hlx.legs.Direction.Pay)
print(f"receive EUR leg {flat.npv(market):,.2f}; pay it {other.npv(market):,.2f}")
assert abs(flat.npv(market) + other.npv(market)) < 1e-10 * NOTIONAL

# --- 4. Value by leg ----------------------------------------------------------
# One row per leg: its value in its own currency, in the swap's (EUR), and in
# a P&L currency (USD here). Conversion is at today's rate: the spot carried
# back from its spot date through each currency's discount curve under the
# swap's USD collateral. Each column sums to the swap's value in that
# currency.
rows = flat.leg_npvs(market, reporting_currency="USD").to_dict()
for side, ccy, local, npv, pnl in zip(rows["side"], rows["ccy"], rows["npv_local"], rows["npv"], rows["npv_pnl"]):
    print(f"{side:<8} {ccy}  local {local:>14,.2f}  EUR {npv:>14,.2f}  USD {pnl:>14,.2f}")
today = market.fx_rate_today("EUR", "USD", collateral="USD")
print(f"EUR/USD today {today:.6f} against spot {SPOT}")
assert rows["side"] == ["pay", "receive"] and rows["ccy"] == ["USD", "EUR"]
assert rows["npv_ccy"] == ["EUR", "EUR"], "values in the quoted leg's currency"
assert abs(sum(rows["npv"]) - flat.npv(market)) < 1e-6
assert abs(sum(rows["npv_pnl"]) - flat.npv(market) * today) < 1e-6
assert abs(rows["npv"][0] * today - rows["npv_local"][0]) < 1e-6

# --- 5. Mark-to-market resets -------------------------------------------------
# A resetting swap keeps the FX exposure small: each quarter the USD notional
# is reset to 40 million euros at the forward rate, and the difference is
# paid then. Its USD notional moves period by period while the EUR one does
# not. Switching the resets off books the constant-notional swap: the EUR
# leg is untouched and only the USD leg's value changes.
resetting = flat.cashflow_records(market).to_dict()
usd_notionals = {n for k, c, n in zip(resetting["kind"], resetting["currency"], resetting["notional"]) if c == "USD" and k == "Overnight"}
eur_notionals = {n for k, c, n in zip(resetting["kind"], resetting["currency"], resetting["notional"]) if c == "EUR" and k == "Overnight"}
constant = eurusd.with_resetting_leg(None).cross_currency_swap(START, END, notional=NOTIONAL, fx_rate=SPOT, spread=0.0)
fixed_rows = constant.leg_npvs(market).to_dict()
print(f"USD notionals {min(usd_notionals):,.0f} .. {max(usd_notionals):,.0f}; resets add {rows['npv'][0] - fixed_rows['npv'][0]:,.2f} EUR")
assert len(usd_notionals) > 1 and len(eur_notionals) == 1
assert fixed_rows["npv"][1] == rows["npv"][1], "the EUR leg is the same"
assert abs(fixed_rows["npv"][0] - rows["npv"][0]) > 1.0, "the USD leg moves"
assert abs(sum(fixed_rows["npv"]) - constant.npv(market)) < 1e-6

# --- 6. Each leg by hand ------------------------------------------------------
# A leg is its coupons and exchanges; valuing one is discounting each on the
# curve its currency is collateralised on. The EUR leg is received and
# discounted on euros under USD collateral; the USD leg is paid and
# discounted on dollars. Each agrees with its row in the leg table.
# (The constant-notional swap is used: a resetting leg's resets are not
# among its coupons.)
local = dict(zip(fixed_rows["ccy"], fixed_rows["npv_local"]))
on_its_curve = {"EUR": ("receive", "EUR-CSA-USD"), "USD": ("pay", "USD")}
for leg in constant.legs():
    direction, curve = on_its_curve[leg.currency()]
    value = hlx.Leg(leg.coupons(), direction, curve).npv(market)
    print(f"{leg.currency()} leg on discount({curve}): {value:,.2f}")
    assert abs(value - local[leg.currency()]) < 1e-6
