"""A EURIBOR 3M forward rate agreement at the 2 November 2026 close, in six steps.

What it is
    A forward rate agreement (FRA) locks in a borrowing rate for one future
    period. The buyer pays a struck rate and receives the EURIBOR fixing for
    that period, on a notional that is never exchanged: only the difference
    changes hands. A "3x6" starts three months after spot and runs one index
    tenor, to six months. FRAs are how a desk trades and hedges the front of
    the EURIBOR curve one quarter at a time.

Convention
    EUR EURIBOR 3M FRA (the `EUR-EURIBOR-3M-FRA` template): the period starts
    the stated tenor after spot (two TARGET days after the trade date) and
    runs three months, Modified Following; EURIBOR fixes two TARGET days
    before it starts; Act/360. The difference is settled at the start of the
    period, discounted by the fixing itself: N x tau x (F - K) / (1 + tau x F).

What it shows
    1. the EUR close builds the EURIBOR projection a FRA reads;
    2. the contract: its period, its fixing date, and no fixing needed yet;
    3. its forward, its value, the buyer as the seller's mirror, and zero
       value at the forward;
    4. the settlement amount by hand from its one cashflow row;
    5. the FRA forward is the coupon a swap projects for the same quarter;
    6. its risk sits on the projection curve and matches a 1bp bump.

Market
    `EUR_CLOSE` (made-up €STR and EURIBOR 3M par closes) and
    `EUR_ESTR_PRINTS` (synthetic) from the shared `market` module.

Run (from examples/python)
    python -m rates.fra
    cargo run -p helixio-examples --example rates-fra
"""

import helixio as hlx
from market import EUR_CLOSE, EUR_ESTR_PRINTS, MARKET_DATE

NOTIONAL, STRUCK = 25e6, 0.0240

# --- 1. Mark the EUR curves ----------------------------------------------------
# A FRA reads two curves: the EURIBOR 3M projection for the forward fixing,
# and the €STR discount curve for the settlement it pays at the period's
# start. The EUR recipe solves both from the close.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(EUR_ESTR_PRINTS)
    .with_recipe_quotes("EUR", EUR_CLOSE)
)
fras = hlx.templates.get("EUR-EURIBOR-3M-FRA")
buyer = fras.forward_rate_agreement(MARKET_DATE, "3M", notional=NOTIONAL, struck_rate=STRUCK, side=hlx.products.Side.Payer)
print("the FRA reads:", buyer.market_data_needs())
assert ("projection", "EUR-EURIBOR-3M") in buyer.market_data_needs()

# --- 2. The contract ----------------------------------------------------------
# Three months after spot (4 November) the period starts on 4 February 2027
# and runs to 4 May; EURIBOR for it fixes two TARGET days earlier. Until that
# day the fixing is a forecast, so a FRA traded today needs no print.
dates = dict(buyer.contract_dates())
print("3x6:", dates)
assert dates["fixing_date"] < dates["accrual_start"] < dates["accrual_end"]
assert buyer.fixings_needed(MARKET_DATE) == []

# --- 3. Forward, value, mirror ------------------------------------------------
# The forward is the EURIBOR fixing the curve projects for the period: the
# rate that makes the FRA worth nothing, so it is its par rate. Buying at a
# struck rate below the forward gains; the seller holds the same contract the
# other way round and is worth exactly the opposite.
forward = buyer.par_rate(market)
npv = buyer.npv(market)
seller = fras.forward_rate_agreement(MARKET_DATE, "3M", notional=NOTIONAL, struck_rate=STRUCK, side=hlx.products.Side.Receiver)
fair = fras.forward_rate_agreement(MARKET_DATE, "3M", notional=NOTIONAL, struck_rate=forward, side=hlx.products.Side.Payer)
print(f"forward {forward:.5%}; buyer at {STRUCK:.2%} worth {npv:,.2f}; seller {seller.npv(market):,.2f}")
assert (forward - STRUCK) * npv > 0.0, "the buyer gains when the forward is above the strike"
assert seller.npv(market) == -npv
assert abs(fair.npv(market)) < 1e-6

# --- 4. The settlement by hand ------------------------------------------------
# A FRA has one cashflow: the difference, paid when the period starts, so it
# is discounted over the period at the fixing itself (the "discounted
# settlement" of the FRA market). Then it is discounted to today on the €STR
# curve like any other payment.
row = buyer.cashflow_records(market).to_dict()
print(buyer.cashflow_records(market))
tau, df = row["year_fraction"][0], row["discount_factor"][0]
by_hand = NOTIONAL * tau * (forward - STRUCK) / (1 + tau * forward)
print(f"settlement {row['amount'][0]:,.2f}; by hand {by_hand:,.2f}; paid {row['payment_date'][0]}")
assert row["payment_date"][0] == dates["accrual_start"], "settled at the start of the period"
assert abs(row["amount"][0] - by_hand) < 1e-6
assert abs(row["pv"][0] - by_hand * df) < 1e-6 and abs(row["pv"][0] - npv) < 1e-6

# --- 5. One curve projects FRAs and swaps alike -------------------------------
# A one-year EURIBOR swap's second floating coupon covers the very same
# quarter as the 3x6. Both read the same projection curve, so the swap's
# projected coupon rate is the FRA forward: a FRA strip and a swap's floating
# leg are the same forwards, packaged differently.
swap = hlx.templates.get("EUR-EURIBOR-3M-IRS").swap(MARKET_DATE).with_maturity("1Y").with_notional(NOTIONAL).at_par(market)
coupons = swap.cashflow_records(market).to_dict()
same_quarter = [r for k, s, r in zip(coupons["kind"], coupons["accrual_start"], coupons["rate"]) if k == "Ibor" and s == dates["accrual_start"]]
print(f"the 1Y swap projects {same_quarter[0]:.5%} for the same quarter")
assert abs(same_quarter[0] - forward) < 1e-12

# --- 6. Risk ------------------------------------------------------------------
# The buyer is long the forward rate: a 1bp rise in the EURIBOR curve is worth
# about notional x tau x 1bp, discounted. Almost all of it is projection risk;
# the discount curve moves only the small settlement. DV01 agrees with
# bumping every curve 1bp and repricing.
book = hlx.Book().add("FRA-3X6", buyer, 1.0)
book.attach_market(market)
report = book.report([hlx.risk.rates.DV01, hlx.risk.rates.DV01_BY_CURVE])
print(report)
dv01 = report.where(measure="DV01").one("value")
per_curve = report.where(measure="DV01_BY_CURVE")
by_curve = dict(zip(per_curve["curve"], per_curve["value"]))
bumped = book.under(hlx.Scenario("+1bp").shift("rate", 0.0001)).npv() - book.npv()
print(f"DV01 {dv01:,.2f}; N x tau x 1bp x df = {NOTIONAL * tau * 1e-4 * df:,.2f}; +1bp bump {bumped:,.2f}")
assert dv01 > 0.0
assert abs(by_curve["projection(EUR-EURIBOR-3M)"]) > 100 * abs(by_curve["discount(EUR)"])
assert abs(dv01 - NOTIONAL * tau * 1e-4 * df) < 0.05 * dv01
assert abs(bumped - dv01) < 0.01 * dv01
