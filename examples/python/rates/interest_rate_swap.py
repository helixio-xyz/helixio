"""A EURIBOR 3M interest rate swap at the 2 November 2026 close, in six steps.

What it is
    The plain-vanilla swap: one side pays a fixed rate, the other pays
    three-month EURIBOR, on the same notional, for a run of years. It is the
    instrument the euro curve is quoted in, so a desk books it, strikes it at
    par, reads its cashflows and hedges its delta every day.

Convention
    EUR EURIBOR 3M IRS (the `EUR-EURIBOR-3M-IRS` template): spot is two TARGET
    business days after the trade date; the fixed leg pays annually on 30/360,
    the floating leg pays quarterly on Act/360; each EURIBOR coupon fixes two
    TARGET days before its period starts. Since EURIBOR became a forward-
    looking term rate on a curve of its own, the market discounts at €STR
    (the collateral rate) and projects EURIBOR off a separate curve: two
    curves, one swap.

What it shows
    1. one statement from the EUR close to a market holding both curves;
    2. a new swap struck at par is worth nothing, and its par rate is the
       quote on the sheet;
    3. off market, payer is minus receiver and value is linear in the fixed
       rate: the slope is the annuity;
    4. the cashflows behind the value, which sum to it;
    5. a seasoned swap needs exactly its current EURIBOR fixing;
    6. delta by curve sums to DV01, and DV01 matches a 1bp bump.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and
    `EUR_ESTR_PRINTS` (synthetic) from the shared `market` module, plus
    one EURIBOR 3M fixing held in this file.

Run (from examples/python)
    python -m rates.interest_rate_swap
    cargo run -p helixio-examples --example rates-interest_rate_swap
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE

# Made-up data for illustration, not a market record: the EURIBOR 3M fixing
# of Thursday 20 August 2026, which the seasoned swap in step 5 has accrued on.
EURIBOR_FIXING = ("EUR-EURIBOR-3M", dt.date(2026, 8, 20), 0.02478)

EURIBOR = EUR_CLOSE["EUR-EURIBOR-3M-IRS"]
NOTIONAL = 50e6

# --- 1. Mark the EUR curves ----------------------------------------------------
# The EUR recipe reads the sheet in two layers. €STR OIS quotes solve the
# discount curve: a collateralised swap's cash earns €STR, so €STR is the rate
# its cashflows are discounted at. EURIBOR 3M swap quotes then solve the
# EURIBOR projection curve on top of that discount curve. EURIBOR carries bank
# credit and term premium over €STR, which is why its quotes sit some 15bp
# above the €STR ones at every tenor.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(EUR_ESTR_PRINTS + [EURIBOR_FIXING])
    .with_recipe_quotes("EUR", EUR_CLOSE)
)
curves = [entry for entry in market.contents() if entry[0] != "fixing"]
print("curves:", curves)
assert ("discount", "EUR") in curves and ("projection", "EUR-EURIBOR-3M") in curves

# --- 2. A new swap struck at par -----------------------------------------------
# The template fixes the dates and legs; the desk picks tenor, notional and
# side; the one term the market decides, the fixed rate, is struck with
# `at_par`. A 7Y swap from spot is exactly the instrument behind the 7Y quote,
# so the curve built to reprice that quote gives it back as the par rate. On
# the market it was struck on, a par swap is worth nothing: that is the
# definition of par.
irs = hlx.templates.get("EUR-EURIBOR-3M-IRS")
draft = irs.swap(MARKET_DATE).with_maturity("7Y").with_notional(NOTIONAL)
new = draft.with_side(hlx.products.Side.Payer).at_par(market)
par = new.par_rate(market)
print("dates:", new.contract_dates())
print(f"7Y payer struck at {par:.5%} (sheet: {EURIBOR['7Y']:.5%}), worth {new.npv(market):,.2f}")
assert dict(new.contract_dates())["effective"] == dt.date(2026, 11, 4), "spot is T+2 TARGET"
assert abs(par - EURIBOR["7Y"]) < 1e-10, "the curve reprices its own quote"
assert abs(new.npv(market)) < 1e-6


# --- 3. Off market: the mirror and the annuity --------------------------------
# A swap struck at any other rate is worth the gap to par times the annuity:
# the present value of 1 unit of fixed rate paid on the fixed schedule. The
# receiver of fixed gains when the struck rate is above par; the payer is the
# same two legs the other way round, so exactly the negative. Because the
# floating leg does not depend on the struck rate, value is linear in it: one
# basis point is worth the same at any strike.
def struck(rate, side):
    return draft.with_fixed_rate(rate).with_side(side).build()


receiver = struck(0.0250, hlx.products.Side.Receiver)
payer = struck(0.0250, hlx.products.Side.Payer)
annuity = (struck(0.0251, hlx.products.Side.Receiver).npv(market) - receiver.npv(market)) / 1e-4
slope_high = (struck(0.0301, hlx.products.Side.Receiver).npv(market) - struck(0.0300, hlx.products.Side.Receiver).npv(market)) / 1e-4
print(f"receive 2.50%: {receiver.npv(market):,.2f}; pay 2.50%: {payer.npv(market):,.2f}")
print(f"annuity {annuity:,.0f} per unit of rate ({annuity * 1e-4:,.2f} per bp)")
assert payer.npv(market) == -receiver.npv(market)
assert receiver.npv(market) < 0.0, "receiving below par gives value away"
assert abs(annuity - slope_high) < 1e-3, "value is linear in the fixed rate"
assert abs(receiver.npv(market) - (0.0250 - par) * annuity) < 1e-3

# --- 4. The cashflows behind the value ----------------------------------------
# One row per coupon. A fixed coupon is notional x rate x year fraction; a
# EURIBOR coupon is notional x projected fixing x Act/360 fraction. Each row's
# pv is its amount, signed by direction, times the discount factor to its
# payment date, and the rows add up to the swap's value. The first EURIBOR
# coupon fixes today, two TARGET days before spot; the market holds no
# EURIBOR print for today, so that one is projected off the curve too.
table = new.cashflow_records(market)
print(table)
flows = table.to_dict()
rows = list(zip(flows["kind"], flows["direction"], flows["rate"], flows["year_fraction"], flows["amount"], flows["discount_factor"], flows["pv"]))
for kind, direction, rate, tau, amount, df, pv in rows:
    assert abs(amount - NOTIONAL * rate * tau) < 1e-6, "coupon = N x rate x tau"
    assert abs(pv - (1 if direction == "receive" else -1) * amount * df) < 1e-6
assert flows["fixing_date"][flows["kind"].index("Ibor")] == MARKET_DATE
assert abs(sum(flows["pv"]) - new.npv(market)) < 1e-6

# --- 5. A seasoned swap needs its current fixing ------------------------------
# Traded on 20 August, the swap started on 24 August and its current EURIBOR
# coupon fixed on the trade date itself. That print is history, not a forecast,
# so the valuation asks for it, and for no other: earlier fixings belong to no
# live coupon and later ones are still projected.
seasoned = (
    irs.swap(dt.date(2026, 8, 20))
    .with_maturity("5Y")
    .with_notional(30e6)
    .with_fixed_rate(0.0249)
    .with_side(hlx.products.Side.Receiver)
    .build()
)
needed = seasoned.fixings_needed(MARKET_DATE)
print("the seasoned swap needs:", needed)
assert needed == [EURIBOR_FIXING[:2]]
try:
    seasoned.npv(hlx.MarketContext(MARKET_DATE).with_recipe_quotes("EUR", EUR_CLOSE))
except hlx.MissingMarketInputError as refused:
    print("without it:", refused)
else:
    raise AssertionError("a seasoned swap must refuse to value without its fixing")
current = seasoned.cashflow_records(market).to_dict()
fixed_by_print = [r for k, f, r in zip(current["kind"], current["fixing_date"], current["rate"]) if k == "Ibor" and f == EURIBOR_FIXING[1]]
print(f"seasoned receiver worth {seasoned.npv(market):,.2f}; current coupon at {fixed_by_print[0]:.5%}")
assert fixed_by_print == [EURIBOR_FIXING[2]], "the live coupon pays the print"

# --- 6. Delta by curve, and DV01 against a bump -------------------------------
# DV01 is the value change for a 1bp parallel rise in zero rates. Split by
# curve, a par payer's risk sits almost wholly on the EURIBOR projection: a
# higher forward raises every floating coupon it receives. The discount
# curve's share is small because at par the two legs' present values are equal
# and discounting moves them nearly together. The pieces add up to the total,
# and the total is what bumping every curve 1bp and repricing gives, to first
# order.
book = hlx.Book().add("EUR-7Y-PAY", new, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.rates.DV01, hlx.risk.rates.DV01_BY_CURVE])
print(report)
risk = report.to_dict()
dv01 = next(v for m, v in zip(risk["measure"], risk["value"]) if m == "DV01")
by_curve = {c: v for m, c, v in zip(risk["measure"], risk["curve"], risk["value"]) if m == "DV01_BY_CURVE"}
bumped = book.under(hlx.Scenario("+1bp").shift("rate", 0.0001)).npv() - book.npv()
print(f"DV01 {dv01:,.2f}; +1bp on every curve {bumped:,.2f}")
assert dv01 > 0.0, "a payer gains when rates rise"
assert abs(sum(by_curve.values()) - dv01) < 1e-6 * abs(dv01)
assert abs(by_curve["projection(EUR-EURIBOR-3M)"]) > 10 * abs(by_curve["discount(EUR)"])
assert abs(bumped - dv01) < 0.01 * abs(dv01), "first order within convexity"
