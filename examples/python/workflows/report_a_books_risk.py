"""Report a book's risk: value, DV01, par DV01 and the par ladder in one call.

What it is
    The risk report a rates desk reads every evening: what the book is worth,
    how much it makes or loses for a basis point, and where on the curve that
    basis point bites. The par ladder answers the last question in the units
    a trader hedges in: one row per quote the curve was marked from, each the
    P&L for that quote alone moving up a basis point.

Convention
    USD SOFR OIS, one curve that both discounts and projects, marked from par
    swap quotes. DV01 is the P&L for the curve's zero rates moving up 1bp;
    par DV01 is the P&L for every par quote moving up 1bp and the curve being
    rebuilt; the par ladder is par DV01 split by quote. A receiver of fixed
    loses when rates rise, so its risk is negative.

What it shows
    1. one market from the SOFR close and its prints;
    2. a book of three swaps, with the market attached;
    3. the measures this book can answer on this market;
    4. one report: value, DV01, par DV01 and the par ladder;
    5. the ladder has one row per quote and sums to par DV01, and each
       trade's risk sits on its own tenor;
    6. risk is additive: the book's par DV01 is the sum of its trades';
    7. risk against a bump: moving every quote up 1bp and rebuilding makes
       par DV01, up to convexity.

Market
    `USD_SOFR_CLOSE` (made-up par closes) and `USD_SOFR_PRINTS` (synthetic)
    from the shared `market` module. The trade terms
    below are made up for illustration.

Run (from examples/python)
    python -m workflows.report_a_books_risk
    cargo run -p helixio-examples --example workflows-report_a_books_risk
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

TENORS = list(USD_SOFR_CLOSE["USD-SOFR-OIS"])
MEASURES = [hlx.risk.NPV, hlx.risk.rates.DV01, hlx.risk.rates.PAR_DV01, hlx.risk.rates.PAR_LADDER]

# --- 1. Mark the market --------------------------------------------------------
# The ladder's rows are the quotes the curve is built from, so the sheet sets
# the buckets the desk sees: twelve tenors from one month to thirty years.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
)

# --- 2. The book ---------------------------------------------------------------
# Made-up terms: receive 3.75% for five years on 25 million, traded last
# week; pay 3.70% for two years on 40 million; receive 3.95% for ten years on
# 15 million. A book carries its market once attached, so every later call
# needs only the date.
sofr = hlx.templates.get("USD-SOFR-OIS")
trades = {
    "RCV-5Y": sofr.swap(dt.date(2026, 10, 27)).with_maturity("5Y").with_notional(25e6).with_fixed_rate(0.0375).build(),
    "PAY-2Y": sofr.swap(MARKET_DATE).with_maturity("2Y").with_notional(40e6).with_fixed_rate(0.0370).with_side(hlx.products.Side.Payer).build(),
    "RCV-10Y": sofr.swap(MARKET_DATE).with_maturity("10Y").with_notional(15e6).with_fixed_rate(0.0395).build(),
}
book = hlx.Book()
for trade_id, instrument in trades.items():
    book = book.add(trade_id, instrument, 1.0)
book.attach_market(market)

# --- 3. What the book can answer ----------------------------------------------
# The measures come from what the trades declare: swaps answer the rates
# measures, and would answer vol measures only if they held options.
names = book.available_measures(as_of=MARKET_DATE).to_dict()["name"]
print(f"measures  {', '.join(names)}")
assert {"NPV", "DV01", "PAR_DV01", "PAR_LADDER"} <= set(names)

# --- 4. One report -------------------------------------------------------------
# One call, one pass over the book: a row per measure, and a row per bucket
# for the ladder, each labelled with the quote it moved.


def report(of):
    rows = of.report(MEASURES, as_of=MARKET_DATE).to_dict()
    return list(zip(rows["measure"], rows["label"], rows["value"]))


rows = report(book)
for measure, label, value in rows:
    print(f"  {measure:<10} {label:<4} {value:>14,.2f}")
scalar = {measure: value for measure, label, value in rows if measure != "PAR_LADDER"}
ladder = {label: value for measure, label, value in rows if measure == "PAR_LADDER"}
assert scalar["NPV"] == book.npv(as_of=MARKET_DATE)

# --- 5. Reading the ladder ------------------------------------------------------
# One row per quote on the sheet, in sheet order, summing to par DV01. The
# two-year bucket is the payer's, so it gains when rates rise; the ten-year
# bucket is the ten-year receiver's, so it loses; nothing past ten years
# carries risk, because no trade reaches past it.
assert list(ladder) == TENORS
assert abs(sum(ladder.values()) - scalar["PAR_DV01"]) < 1e-6
assert ladder["10Y"] < 0.0 < ladder["2Y"]
assert all(ladder[t] == 0.0 for t in TENORS[TENORS.index("10Y") + 1:])
print(f"2Y bucket {ladder['2Y']:,.2f}  10Y bucket {ladder['10Y']:,.2f}  sum {sum(ladder.values()):,.2f}")

# --- 6. Risk adds up -------------------------------------------------------------
# A trade's risk does not depend on what else is in the book, so each
# measure of the book is the sum of the same measure on each trade alone.
by_trade = 0.0
for trade_id, instrument in trades.items():
    alone = hlx.Book().add(trade_id, instrument, 1.0)
    alone.attach_market(market)
    value = next(v for m, _, v in report(alone) if m == "PAR_DV01")
    print(f"  {trade_id:<8} par DV01 {value:12,.2f}")
    by_trade += value
assert abs(by_trade - scalar["PAR_DV01"]) < 1e-6

# --- 7. Risk against a bump --------------------------------------------------------
# Move every par quote up 1bp and rebuild the curve: the book's P&L is its par
# DV01 to first order. What is left is convexity, tiny at one basis point.
up = book.under(hlx.Scenario("+1bp").shift("rate_quotes(discount(USD))", 0.0001))
pnl = up.npv(as_of=MARKET_DATE) - book.npv(as_of=MARKET_DATE)
print(f"+1bp on every quote: P&L {pnl:,.2f}  par DV01 {scalar['PAR_DV01']:,.2f}")
assert abs(pnl - scalar["PAR_DV01"]) < 0.01 * abs(scalar["PAR_DV01"])
