"""An €STR against EURIBOR 3M tenor basis swap at the 2 November 2026 close.

What it is
    A tenor basis swap exchanges two floating rates in one currency: here
    compounded €STR against three-month EURIBOR, one leg carrying a fixed
    spread. EURIBOR is an unsecured term rate and fixes above the overnight
    rate, so the €STR leg needs a positive spread to be worth the same. Desks
    use the swap to move risk between the two curves, and the spread it
    trades at is the market's price of that gap.

Convention
    EUR €STR against EURIBOR 3M (the `EUR-ESTR-EURIBOR-BASIS` template): both
    legs pay quarterly on Act/360 over the same accrual dates; the €STR leg
    compounds the daily prints, the EURIBOR leg fixes two TARGET days before
    each period. By default the holder receives €STR plus the spread and pays
    EURIBOR flat; `spread_leg=` moves the spread onto the other index.

What it shows
    1. the EUR close builds two projection curves on one discount curve;
    2. the par spread is the spread at which the swap is worth nothing;
    3. value is linear in the spread: the slope is the spread leg's annuity;
    4. moving the spread to the EURIBOR leg flips its sign;
    5. the cashflows: two legs on their own indices, summing to the value;
    6. the risk sits on the two projection curves and nearly cancels.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and
    `EUR_ESTR_PRINTS` (synthetic) from the shared `market` module.

Run (from examples/python)
    python -m rates.tenor_basis_swap
    cargo run -p helixio-examples --example rates-tenor_basis_swap
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE

# Five years from spot (two TARGET days after the close) on 60 million euros.
START, END, NOTIONAL = dt.date(2026, 11, 4), dt.date(2031, 11, 4), 60e6

# --- 1. Mark the EUR curves ----------------------------------------------------
# €STR OIS quotes solve the €STR curve, which both discounts collateralised
# euros and projects €STR. EURIBOR 3M swap quotes solve the EURIBOR curve on
# top of it. The basis swap reads both projections: their difference is the
# basis it prices.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(EUR_ESTR_PRINTS)
    .with_recipe_quotes("EUR", EUR_CLOSE)
)
basis = hlx.templates.get("EUR-ESTR-EURIBOR-BASIS")
flat = basis.tenor_basis_swap(START, END, notional=NOTIONAL, spread=0.0)
needs = flat.market_data_needs()
print("the swap reads:", needs)
assert ("projection", "EUR-ESTR") in needs and ("second_projection", "EUR-EURIBOR-3M") in needs

# --- 2. The par spread --------------------------------------------------------
# With no spread, receiving €STR and paying EURIBOR loses money: EURIBOR fixes
# higher. The par spread is the margin on the €STR leg that makes the swap
# worth nothing; it is positive, and it is the number a basis trader quotes.
spread = flat.par_spread(market)
at_par = basis.tenor_basis_swap(START, END, notional=NOTIONAL, spread=spread)
print(f"at zero spread {flat.npv(market):,.2f}; par spread {spread * 1e4:.3f}bp; at par {at_par.npv(market):,.6f}")
assert flat.npv(market) < 0.0 < spread
assert abs(at_par.npv(market)) < 1e-6


# --- 3. Linear in the spread --------------------------------------------------
# The spread is a fixed margin paid on the €STR leg's schedule, so every basis
# point of it is worth that leg's annuity, at any spread. The value of a swap
# struck at any spread is the gap to par times that annuity.
def at(s):
    return basis.tenor_basis_swap(START, END, notional=NOTIONAL, spread=s).npv(market)


annuity = (at(0.0001) - at(0.0)) / 1e-4
print(f"one basis point of spread is worth {annuity * 1e-4:,.2f}")
assert abs((at(0.0021) - at(0.0020)) / 1e-4 - annuity) < 1e-3
assert abs(at(0.0015) - (0.0015 - spread) * annuity) < 1e-3

# --- 4. The spread on the other leg -------------------------------------------
# Some desks quote the basis as EURIBOR plus a (negative) spread against €STR
# flat. Naming the EURIBOR index with `spread_leg=` books it that way: the
# holder now receives EURIBOR plus the spread. The two legs share their dates
# and day count, so the annuity is the same and the par spread is the same
# size with the opposite sign.
on_euribor = basis.tenor_basis_swap(START, END, notional=NOTIONAL, spread=0.0, spread_leg="EUR-EURIBOR-3M")
other = on_euribor.par_spread(market)
print(f"par spread on EURIBOR {other * 1e4:.3f}bp")
assert other < 0.0 < spread
assert abs(other + spread) < 1e-8

# --- 5. The cashflows ---------------------------------------------------------
# One row per quarterly coupon on each leg, each tagged with the index it
# pays. The €STR leg is received and the EURIBOR leg paid; the legs have the
# same number of coupons, and every row's pv adds up to the swap's value.
table = at_par.cashflow_records(market)
print(table)
flows = table.to_dict()
legs = {}
for index, direction in zip(flows["index"], flows["direction"]):
    legs.setdefault((index, direction), 0)
    legs[(index, direction)] += 1
print("coupons per leg:", legs)
assert set(legs) == {("EUR-ESTR", "receive"), ("EUR-EURIBOR-3M", "pay")}
assert len(set(legs.values())) == 1, "both legs pay on the same quarterly dates"
assert abs(sum(flows["pv"]) - at_par.npv(market)) < 1e-6

# --- 6. Risk on two curves ----------------------------------------------------
# A parallel move in all rates barely touches a basis swap: what it gains on
# the €STR projection it loses on the EURIBOR one. Its real exposure is to
# the gap between the two curves, which DV01 by curve shows as two large,
# opposite numbers whose sum is the small total.
book = hlx.Book().add("ESTR-EURIBOR-5Y", at_par, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.rates.DV01, hlx.risk.rates.DV01_BY_CURVE])
print(report)
dv01 = report.where(measure="DV01").one("value")
per_curve = report.where(measure="DV01_BY_CURVE")
by_curve = dict(zip(per_curve["curve"], per_curve["value"]))
estr, euribor = by_curve["projection(EUR-ESTR)"], by_curve["projection(EUR-EURIBOR-3M)"]
assert estr > 0.0 > euribor, "receive €STR, pay EURIBOR"
assert abs(dv01) < 0.01 * min(abs(estr), abs(euribor)), "the two projections nearly cancel"
assert abs(sum(by_curve.values()) - dv01) < 1e-6 * max(abs(estr), 1.0)
