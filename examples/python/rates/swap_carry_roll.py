"""A 10k DV01 USD SOFR 5Y5Y receiver, and its carry and roll for the next
three months, on the 2 November 2026 close, in four steps.

What it is
    The desk request "price 10k usd sofr 5y5y, calculate roll and carry for the
    next 3mths". "10k" is the risk, not the notional: 10,000 dollars per basis
    point of DV01. The 5Y5Y is a five-year SOFR swap starting five years after
    spot, struck at par and received.

Convention
    USD SOFR OIS, as in `rates.forward_starting_swap`. Carry and roll are read
    on two markets three months on: forwards realised (today's curves read
    forward, so every forward is the one today implies) and a static curve
    (today's quotes rebuilt at the horizon). Carry is the first less today,
    roll the second less the first, and cash is what is paid in between.

What it shows
    1. one ladder of quotes marks the curve, and the sheet stays on the market;
    2. the 5Y5Y is struck at par and sized to 10k of DV01 by the book;
    3. carry and roll to 3M, in dollars and in basis points of that DV01:
       a forward starter at par carries nothing and pays nothing;
    4. a flat curve rolls nothing, so the roll is the curve's slope.

Market
    `USD_SOFR_LADDER` (made-up closes) from the shared `market` module. The flat
    sheet in step 4 is made up for the comparison.

Run (from examples/python)
    python -m rates.swap_carry_roll
    cargo run -p helixio-examples --example rates-swap_carry_roll
"""

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_LADDER

TARGET_DV01 = 10_000.0  # "10k": dollars per basis point

# --- 1. Mark the curve from the ladder -----------------------------------------
# The ladder marks the USD curve as in `rates.forward_starting_swap`. The sheet
# is kept on the market as its quotes, which is what lets a carry and roll
# rebuild it at the horizon with no data source.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_LADDER)
assert sorted(market.contents()) == [("discount", "USD"), ("projection", "USD-SOFR")]

# --- 2. Strike the 5Y5Y at par and size it to 10k of DV01 -----------------------
# A 5Y5Y struck at par is worth nothing today. The book solves its quantity so
# the position's DV01 is 10,000 per basis point; a receiver's DV01 is negative.
sofr = hlx.templates.get("USD-SOFR-OIS")
fwd = sofr.swap(MARKET_DATE).with_maturity("5Y5Y").with_side(hlx.products.Side.Receiver).at_par(market)
book = hlx.Book(market=market).add("REC-5Y5Y", fwd, dv01=TARGET_DV01)
dv01 = book.report([hlx.risk.rates.DV01]).where(measure="DV01").one("value")
print(f"5Y5Y par {fwd.par_rate(market):.5%}, DV01 {dv01:,.2f} per bp")
assert abs(abs(dv01) - TARGET_DV01) < 0.01, "sized to 10k"
assert dv01 < 0, "a receiver gains when rates fall"

# --- 3. Carry and roll to three months --------------------------------------------
# Each leg is in dollars and in basis points of the DV01. The swap starts five
# years out, so nothing is paid in three months and, with forwards realised,
# its par rate does not move: carry is nil. What it earns is the roll down the
# curve: in three months it is a 4Y9M-into-5Y swap, read off the same quotes.
report = book.carry_roll("3M")
print(report.records())
assert report.horizon().isoformat() == "2027-02-02"
assert report.amount("cash") == 0.0, "a forward starter pays nothing in the window"
assert abs(report.bp(hlx.risk.CarryRollLeg.Carry)) < 0.01, "forwards realised move no par rate"
summed = report.amount("cash") + report.amount("carry") + report.amount("roll")
assert abs(report.amount("total") - summed) < 1e-6
print(f"roll {report.amount('roll'):,.0f} USD = {report.bp(hlx.risk.CarryRollLeg.Roll):+.2f}bp over 3M")

# --- 4. A flat curve rolls nothing -------------------------------------------------
# On a flat curve the 4Y9M-into-5Y and the 5Y5Y have one par rate, so the same
# position rolls nothing. The roll in step 3 is the slope of the curve between
# five and ten years.
flat = hlx.MarketContext(MARKET_DATE).with_recipe_quotes(
    "USD", {"USD-SOFR-OIS": {t: 0.038 for t in ("1Y", "2Y", "5Y", "10Y", "30Y")}}
)
on_flat = sofr.swap(MARKET_DATE).with_maturity("5Y5Y").with_side(hlx.products.Side.Receiver).at_par(flat)
flat_report = hlx.Book(market=flat).add("REC-5Y5Y", on_flat, dv01=TARGET_DV01).carry_roll("3M")
print(f"on a flat curve: roll {flat_report.bp(hlx.risk.CarryRollLeg.Roll):+.4f}bp")
assert abs(flat_report.bp(hlx.risk.CarryRollLeg.Roll)) < 0.01, "a flat curve rolls nothing"
