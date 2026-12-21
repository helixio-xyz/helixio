"""A USD SOFR desk's day at the 2 November 2026 close, in seven steps.

What it is
    A rates desk running USD overnight-indexed swaps: it marks its curve from
    the closing par quotes, values the book it already holds, strikes a new
    trade at par, reads its risk by quoted tenor, stresses the quotes and, the
    next morning, attributes what the newly published SOFR print made.

Convention
    USD SOFR OIS: spot is two New York business days after the trade date,
    both legs pay annually, the fixed leg accrues Act/360, and the floating
    leg compounds each day's SOFR print over its period. A print is published
    the following business morning, so at a close the desk holds every print
    except that day's own.

What it shows
    1. one statement from a quote sheet to a market that prices;
    2. a seasoned trade needs exactly the prints it has accrued, and no more;
    3. a new trade struck at par is worth nothing;
    4. risk by the tenors on the sheet, in one pass;
    5. the cashflows behind the value;
    6. a stress of the quotes, against DV01 to first order;
    7. what the morning's print made, read per print.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS` (synthetic)
    from the shared `market` module.

Run (from examples/python)
    python -m workflows.sofr_desk_day
    cargo run -p helixio-examples --example workflows-sofr_desk_day
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

SOFR = USD_SOFR_CLOSE["USD-SOFR-OIS"]

# --- 1. Mark the curve ---------------------------------------------------------
# One statement from the quote sheet to a market that prices. The USD recipe
# knows that a SOFR OIS discounts and projects on one curve; the template knows
# how to date each swap; the market knows the day. The sheet is the swaps the
# desk has quotes for, one curve pillar per quote.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
print("market holds:", market.contents()[:2], "+", len(USD_SOFR_PRINTS), "prints")
assert market.curve("discount(USD)").parameter_count() == len(SOFR), "one pillar per quote"

# --- 2. A seasoned trade needs exactly the prints it has accrued ---------------
# Traded Thursday 22 October, so spot (the first accrual day) is Monday 26
# October. By the 2 November close it has accrued 26 to 30 October, and the
# valuation asks for exactly those prints: not the earlier ones the market also
# holds, and not 2 November's, which is projected off the curve until it is
# published tomorrow morning.
sofr = hlx.templates.get("USD-SOFR-OIS")
seasoned = (
    sofr.swap(dt.date(2026, 10, 22))
    .with_maturity("5Y")
    .with_notional(40e6)
    .with_fixed_rate(0.0372)
    .build()
)
assert dict(seasoned.contract_dates())["effective"] == dt.date(2026, 10, 26)
needed = seasoned.fixings_needed(MARKET_DATE)
print("prints the seasoned trade needs:", [d.isoformat() for _, d in needed])
accrued = [(index, day) for index, day, _ in USD_SOFR_PRINTS if day >= dt.date(2026, 10, 26)]
assert needed == accrued
try:
    seasoned.npv(hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE))
except hlx.MissingMarketInputError as refused:
    print("without them:", refused)
    assert "2026-10-26" in str(refused)
else:
    raise AssertionError("a seasoned trade must refuse to value without its prints")

# --- 3. A new trade struck at par ---------------------------------------------
# The draft takes everything the template and the desk decide (dates, legs,
# notional, side); the one term the market decides, the fixed rate, is struck
# against it. A trade struck at par is worth nothing on the market it was
# struck on. "2Y2Y" is a two-year swap starting two years forward.
new = sofr.swap(MARKET_DATE).with_maturity("2Y2Y").with_notional(75e6).with_side(hlx.products.Side.Payer).at_par(market)
print(f"2Y2Y payer struck at {new.par_rate(market):.5%}")
assert abs(new.npv(market)) < 1e-6

# --- 4. Risk by the tenors the desk quotes ------------------------------------
# One pass, three measures. Each ladder row is a quote on the sheet, with the
# curve it moved beside it. Nothing past the 5Y quote carries risk, because
# neither trade reaches past it: the curve beyond its last cashflow does not
# touch it.
book = hlx.Book().add("SOFR-5Y-RCV", seasoned, 1.0).add("SOFR-2Y2Y-PAY", new, 1.0)
book.attach_market(market)  # the book carries its market from here on
report = book.report([hlx.risk.NPV, hlx.risk.rates.DV01, hlx.risk.rates.PAR_LADDER])
print(report)
rows = report.to_dict()
ladder = [i for i, m in enumerate(rows["measure"]) if m == "PAR_LADDER"]
assert all(rows["label"][i] in SOFR for i in ladder), "every ladder row is a quoted tenor"
assert all(rows["curve"][i] == "discount(USD)" for i in ladder)
tenors = list(SOFR)
past_5y = [i for i in ladder if tenors.index(rows["label"][i]) > tenors.index("5Y")]
assert past_5y and all(rows["value"][i] == 0.0 for i in past_5y), "no risk past the 5Y quote"

# --- 5. The cashflows behind the value -----------------------------------------
# One row per coupon. A fixed coupon is notional x rate x year fraction, and
# the present values of all the rows add up to the trade's value: the records
# are the valuation, not a report beside it.
table = seasoned.cashflow_records(market)
print(table)
flows = table.to_dict()
for kind, rate, tau, amount in zip(flows["kind"], flows["rate"], flows["year_fraction"], flows["amount"]):
    if kind == "Fixed":
        assert abs(amount - 40e6 * rate * tau) < 1e-6
assert abs(sum(flows["pv"]) - seasoned.npv(market)) < 1e-6

# --- 6. A stress in the quotes the desk trades --------------------------------
# Move every par quote up 25bp and bootstrap again. To first order the book's
# P&L is DV01 times the move; the rest is convexity. The scenario hands back a
# new book on the shocked market and leaves the base book as it was.
up = book.under(hlx.Scenario("+25bp").shift("rate_quotes(discount(USD))", 0.0025))
pnl = up.npv() - book.npv()
dv01 = report.where(measure="DV01").one("value")
print(f"+25bp in the quotes: P&L {pnl:,.2f} against DV01 x 25 = {dv01 * 25:,.2f}")
assert abs(pnl - dv01 * 25) <= 0.05 * abs(dv01 * 25), "first order within convexity"
assert book.npv() == sum(t.npv(market) * q for _, t, q in book.trades())

# --- 7. What the morning's print made ---------------------------------------
# Friday 30 October's print came out on the morning of 2 November. Last night
# the seasoned trade projected that day off the curve; now it is known. The
# reset P&L reads that one step per print: the forecast the print replaced,
# the print, the move, the trade's sensitivity to that day, and the P&L. The
# P&L explain walks the same step first, before any curve move.
last_night = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS[:-1])
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)
reset = hlx.risk.reset_pnl(book, last_night, market)
print(reset.records())
row = reset.records().to_dict()
assert row["date"] == [USD_SOFR_PRINTS[-1][1]] and row["print"] == [USD_SOFR_PRINTS[-1][2]]
assert abs(row["move_bp"][0] * row["risk_bp"][0] - row["pnl"][0]) <= 1e-3 * max(abs(row["pnl"][0]), 1.0)
legs = hlx.risk.explain_pnl(book, last_night, market).records()
assert legs["axis"][0] == "resets" and legs["value"][0] == reset.total()
print(f"the 30 October print made {reset.total():,.2f}; the explain's first leg carries it")
