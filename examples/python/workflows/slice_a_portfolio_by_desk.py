"""Slice a portfolio by desk: books with metadata, risk and P&L by group.

What it is
    A rates business runs several books. Each belongs to a desk, is traded
    from a location and is accounted for in some way, and the risk manager
    wants the same numbers cut each of those ways, and once more for the
    whole. A book carries that description as six optional text fields; a
    portfolio holds the books on one shared market, slices and groups them by
    those fields, and consolidates them into one book.

Convention
    USD SOFR OIS swaps, each on the template's conventions. DV01 is the P&L
    for the curve's zero rates moving up 1bp, so a receiver of fixed has a
    negative DV01. The fields are free text: `desk`, `trading_location` and
    `accounting_treatment` here hold whatever the business calls them, and
    none changes a number. `accounting_treatment` is a label to slice by; the
    library computes no P&L differently for it.

What it shows
    1. three books, each described by its name, desk, location and treatment;
    2. a portfolio of the three on one market, fetched once for all of them;
    3. DV01 by desk and by trading location, each summing to the same total;
    4. a slice of the portfolio, and a group handed back as an ordinary book;
    5. the consolidated book: one netted risk pass over every trade;
    6. the next close, and the P&L between the two explained by desk, the
       desks' legs summing to the portfolio's.

Market
    `USD_SOFR_LADDER` (made-up closes for every segment the USD recipe builds
    from) and `USD_SOFR_PRINTS` (synthetic) from the shared
    `market` module, served by a data source held in memory. The 3 November
    close, 1.5bp higher, and the trade terms below are made up for
    illustration, not a market record.

Run (from examples/python)
    python -m workflows.slice_a_portfolio_by_desk
    cargo run -p helixio-examples --example workflows-slice_a_portfolio_by_desk
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS

NEXT_DAY = dt.date(2026, 11, 3)
MOVE = 0.00015  # the next close, 1.5bp higher: made up for illustration


def next_close(template, quote):
    """A quote 1.5bp higher: a future is quoted as a price, so it falls."""
    return quote - 100.0 * MOVE if template.endswith("-FUT") else quote + MOVE


class Closes:
    """The desk's closes held in memory, one sheet per date: a data source is
    anything with `fetch(demand, as_of)`."""

    def __init__(self, sheets):
        self.sheets = sheets
        self.calls = 0

    def fetch(self, demand, as_of):
        self.calls += 1
        sheet = self.sheets[as_of]
        asked = demand.strips.to_dict()["template"]
        strips = [(t, as_of, list(sheet[t].items())) for t in asked if t in sheet]
        return hlx.MarketData(strips=strips, fixings=list(USD_SOFR_PRINTS))


closes = Closes(
    {
        MARKET_DATE: USD_SOFR_LADDER,
        NEXT_DAY: {t: {k: next_close(t, q) for k, q in quotes.items()} for t, quotes in USD_SOFR_LADDER.items()},
    }
)

# --- 1. Three described books ---------------------------------------------------
# A book says what it is when it is built: a name, and any of portfolio, desk,
# business, trading_location and accounting_treatment. Each is free text, read
# back with `label`, and unset unless stated. Nothing here needs a market.
sofr = hlx.templates.get("USD-SOFR-OIS")


def swap(tenor, notional, rate, side=hlx.products.Side.Receiver):
    return sofr.swap(MARKET_DATE).with_maturity(tenor).with_notional(notional).with_fixed_rate(rate).with_side(side).build()


books = [
    hlx.Book(
        [("NY-5Y-RCV", swap("5Y", 30e6, 0.0371), 1.0), ("NY-10Y-PAY", swap("10Y", 15e6, 0.0390, hlx.products.Side.Payer), 1.0)],
        name="NY-SWAPS", desk="RATES", trading_location="NYC", accounting_treatment="FVTPL",
    ),
    hlx.Book(
        [("LDN-2Y-RCV", swap("2Y", 50e6, 0.0370), 1.0), ("LDN-30Y-PAY", swap("30Y", 5e6, 0.0400, hlx.products.Side.Payer), 1.0)],
        name="LDN-SWAPS", desk="RATES", trading_location="LDN", accounting_treatment="FVTPL",
    ),
    hlx.Book(
        [("HEDGE-10Y-PAY", swap("10Y", 20e6, 0.0395, hlx.products.Side.Payer), 1.0)],
        name="TSY-HEDGES", desk="TREASURY", trading_location="LDN", accounting_treatment="HEDGE",
    ),
]
for book in books:
    print(f"  {book.label('name'):<11} desk {book.label('desk'):<9} in {book.label('trading_location')}, {len(book)} trades")
assert books[0].label("business") is None, "a field never stated is unset"

# --- 2. One portfolio on one market ---------------------------------------------
# The portfolio owns the market and the reporting currency; a market a book
# carries itself is not read. Attaching fetches what all the books need for
# the market's date, once.
portfolio = hlx.Portfolio(books, market=hlx.MarketContext(MARKET_DATE).with_data_source(closes), reporting_currency="USD")
print(f"{len(portfolio)} books fetched in {closes.calls} call")
assert closes.calls == 1 and len(portfolio) == 3

# --- 3. Risk by desk and by trading location ------------------------------------
# One call per cut. Each group is a risk pass over its own trades, under a
# leading column named for the field. DV01 is first order, so however the
# books are cut the groups sum to the consolidated figure.
by_desk = portfolio.report([hlx.risk.NPV, hlx.risk.rates.DV01], by="desk")
by_location = portfolio.report([hlx.risk.rates.DV01], by="trading_location")
print(by_desk)
print(by_location)
whole = portfolio.report([hlx.risk.rates.DV01]).one("value")
desks = dict(zip(by_desk.where(measure="DV01")["desk"], by_desk.where(measure="DV01")["value"]))
locations = dict(zip(by_location["trading_location"], by_location["value"]))
assert list(desks) == ["RATES", "TREASURY"] and list(locations) == ["NYC", "LDN"]
assert abs(sum(desks.values()) - whole) < 1e-6 and abs(sum(locations.values()) - whole) < 1e-6

# --- 4. A slice, and a group as a book ------------------------------------------
# `matching` keeps the books that hold every value given, as a portfolio.
# `by` hands back one ordinary book per group, on the portfolio's market, so
# every book verb applies to it: here the par ladder of the London books.
london = portfolio.matching(trading_location="LDN")
print("London books:", [book.label("name") for book in london.books()])
assert [book.label("name") for book in london.books()] == ["LDN-SWAPS", "TSY-HEDGES"]
groups = dict(portfolio.by("desk", "trading_location"))
print("groups:", list(groups))
assert list(groups) == [("RATES", "NYC"), ("RATES", "LDN"), ("TREASURY", "LDN")]
rates_london = groups[("RATES", "LDN")]
calibration_instruments = rates_london.report([hlx.risk.rates.PAR_LADDER])
ladder = dict(zip(calibration_instruments["label"], calibration_instruments["value"]))
print(f"RATES in LDN, par ladder: 2Y {ladder['2Y']:,.2f}, 30Y {ladder['30Y']:,.2f}")
assert ladder["2Y"] < 0.0 < ladder["30Y"], "it receives 2Y and pays 30Y"
assert rates_london.label("desk") == "RATES" and rates_london.label("name") == "LDN-SWAPS"

# --- 5. The consolidated book ---------------------------------------------------
# Every trade in one book, in portfolio order, sharing the instruments rather
# than copying them. Its risk is one pass over all of them, netted across
# books, and is what the ungrouped report returns. It carries only the fields
# every book shares: here none.
consolidated = portfolio.consolidated()
print(f"consolidated: {len(consolidated)} trades, value {consolidated.npv():,.2f}, DV01 {whole:,.2f}")
assert len(consolidated) == 5
assert consolidated.report([hlx.risk.rates.DV01]).one("value") == whole
assert consolidated.label("desk") is None and consolidated.label("accounting_treatment") is None

# --- 6. The next close, and P&L by desk -----------------------------------------
# The portfolio fetches the next close once for every book, then explains the
# whole and each desk between the same two markets. Each desk therefore lists
# the same legs, and each leg summed over the desks is the portfolio's. The
# quotes rose 1.5bp, so the payers gained and the receivers lost.
explained = portfolio.explain_pnl(MARKET_DATE, NEXT_DAY, by="desk")
total = explained.total()
legs = explained.records()
print(legs.where(axis="carry"))
print(legs.where(axis="rate"))
print(f"portfolio P&L {total.actual():,.2f}, explained {total.explained():,.2f}, in {closes.calls} calls")
assert closes.calls == 2, "the next close is one fetch, whatever the grouping"
portfolio_legs = dict(zip(total.records()["axis"], total.records()["value"]))
for axis in ("carry", "rate"):
    assert abs(sum(legs.where(axis=axis)["value"]) - portfolio_legs[axis]) < 1e-6
assert abs(total.explained() - total.actual()) < 1e-6
assert legs.where(axis="rate", desk="TREASURY").one("value") > 0.0, "the hedge pays fixed"
