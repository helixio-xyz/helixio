"""Refresh a moved market: ask the source again for what was fetched, in seven steps.

What it is
    A market fetched from a data source is a copy of the source's marks at the
    moment of the fetch. When the source's marks move, the market does not:
    it has to be refreshed. A refresh asks the source again for exactly what
    the market fetched at its date, in one call, and solves the curves again
    from the new answer. A market can be refreshed directly, or through the
    book or the portfolio that carries it.

Convention
    The source holds the USD SOFR ladder: a one-day deposit, a Fed meeting
    date, three SOFR futures and five OIS swaps. Rates are decimals, so one
    basis point is 0.0001. A future is quoted as 100 minus its rate, so a rate
    one basis point higher is a price 0.01 lower. The book is a 5Y receiver
    and a 3Y payer; the receiver is the larger, so the book loses when rates
    rise.

What it shows
    1. a fetch copies the source's marks: four quote strips and six prints;
    2. the source moves and the market is refreshed: one more call, the same
       demand, and the same market as marking the moved sheet by hand;
    3. the market that was refreshed is itself unchanged;
    4. an input pinned after the fetch is not asked again and not replaced;
    5. a source that stops answering one strip: the refresh is refused and
       names the gap;
    6. a book refreshes the market it carries, and keeps it on a refusal;
    7. a portfolio refreshes one market for all its books, in one call.

Limitations
    The source here has no `refresh` of its own, so a refresh reaches it
    through `fetch`. Only the market's own date is refreshed.

Market
    `USD_SOFR_LADDER` and `USD_SOFR_PRINTS` from the shared `market` module.
    The moves of one and two basis points, the desk's own swap marks in step 4
    and the trade terms are made-up data for illustration, not a market
    record.

Run (from examples/python)
    python -m workflows.refresh_a_moved_market
    cargo run -p helixio-examples --example workflows-refresh_a_moved_market
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_LADDER, USD_SOFR_PRINTS

#: Made-up data for illustration, not a market record: the move of the
#: source's marks, one basis point, and the swap rates a desk pins over the
#: source's in step 4, each half a basis point above the ladder's.
MOVE = 0.0001
DESK_SWAPS = {tenor: rate + 0.00005 for tenor, rate in USD_SOFR_LADDER["USD-SOFR-OIS"].items()}


def moved(sheet, move):
    """`sheet` with every rate `move` higher; a futures price falls by 100 times that."""
    return {t: {k: q - 100 * move if t.endswith("FUT") else q + move for k, q in quotes.items()} for t, quotes in sheet.items()}


class MovingSheet:
    """The desk's sheet held in memory, with marks that can move: it answers
    each strip asked for that it still holds, and the SOFR prints."""

    def __init__(self):
        self.move, self.dropped, self.calls, self.asked = 0.0, None, 0, (0, 0)

    def fetch(self, demand, as_of):
        templates = demand.strips.to_dict()["template"]
        self.calls, self.asked = self.calls + 1, (len(templates), len(demand.fixings.to_dict()["date"]))
        sheet = moved(USD_SOFR_LADDER, self.move)
        strips = [(t, as_of, list(sheet[t].items())) for t in templates if t != self.dropped]
        return hlx.MarketData(strips=strips, fixings=list(USD_SOFR_PRINTS))


def marked(sheet):
    """The market marked by hand from `sheet` and the prints: no source."""
    return hlx.MarketContext(MARKET_DATE).with_fixings(USD_SOFR_PRINTS).with_recipe_quotes("USD", sheet)


sofr = hlx.templates.get("USD-SOFR-OIS")
# Traded Wednesday 21 October, so by the close it has accrued six SOFR prints.
receiver = sofr.swap(dt.date(2026, 10, 21)).with_maturity("5Y").with_notional(45e6).with_fixed_rate(0.0368).build()
payer = sofr.swap(MARKET_DATE).with_maturity("3Y").with_notional(30e6).with_side(hlx.products.Side.Payer).with_fixed_rate(0.0371).build()
trades = [("SOFR-5Y-RCV", receiver), ("SOFR-3Y-PAY", payer)]


def value(market):
    return sum(trade.npv(market) for _, trade in trades)


# --- 1. Fetch a market from a source -------------------------------------------
# The market works out what the book reads from outside (the quote strips the
# USD recipe names and the prints the receiver has accrued), asks the source
# once, and solves the curve from the answer. What it holds is a copy: the
# same market as one marked by hand from the same sheet.
desk = MovingSheet()
book = hlx.Book().add("SOFR-5Y-RCV", receiver, 1.0).add("SOFR-3Y-PAY", payer, 1.0)
market = hlx.MarketContext(MARKET_DATE).with_data_source(desk).fetch(book)
before = value(market)
print(f"call {desk.calls}: asked {desk.asked[0]} strips and {desk.asked[1]} prints; book {before:,.2f}")
assert (desk.calls, desk.asked) == (1, (4, 6))
assert before == value(marked(USD_SOFR_LADDER)), "a fetched market is the market its marks make"

# --- 2. The source moves, the market is refreshed ---------------------------------
# Every rate on the source rises one basis point. The market still holds the
# old marks until it is refreshed. The refresh asks the same four strips and
# six prints again, in one call, and solves again: the result is the market
# the moved sheet makes, to the last bit. The book is a net receiver of the
# fixed rate, so it loses when rates rise.
desk.move = MOVE
refreshed = market.refresh()
after = value(refreshed)
print(f"call {desk.calls}: asked {desk.asked[0]} strips and {desk.asked[1]} prints; book {after:,.2f}")
print(f"refresh moved the book by {after - before:,.2f}")
assert (desk.calls, desk.asked) == (2, (4, 6))
assert after == value(marked(moved(USD_SOFR_LADDER, MOVE))), "a refreshed market is the market the new marks make"
assert after < before and refreshed.dates() == [MARKET_DATE]
assert set(refreshed.last_fetch().to_dict()["status"]) == {"answered"}

# --- 3. The market that was refreshed is unchanged -------------------------------
# A refresh hands back a new market. The one it was called on still holds the
# marks it fetched, so a desk can value on both and see what the move did.
print(f"the market refreshed still values the book at {value(market):,.2f}")
assert value(market) == before and market != refreshed

# --- 4. A pinned input is the desk's own -----------------------------------------
# After the fetch the desk marks the USD curve itself: the source's deposit,
# meeting and futures quotes, with its own swap rates. That curve is now the
# desk's, so a refresh neither asks the source for the USD strips nor replaces
# the curve, however far the source has moved. The prints are still as
# fetched and are asked again. Pin the prints as well and nothing fetched is
# left: the refresh calls no source and hands the market back as it is.
pinned = market.with_recipe_quotes("USD", {**USD_SOFR_LADDER, "USD-SOFR-OIS": DESK_SWAPS})
kept = pinned.refresh()
print(f"call {desk.calls}: asked {desk.asked[0]} strips and {desk.asked[1]} prints; book {value(kept):,.2f}")
assert (desk.calls, desk.asked) == (3, (0, 6))
assert value(kept) == value(pinned) != before
all_pinned = pinned.with_fixings(USD_SOFR_PRINTS)
assert all_pinned.refresh() == all_pinned and desk.calls == 3
print(f"with the prints pinned too, the source has still had {desk.calls} calls")

# --- 5. The source stops answering one strip ---------------------------------------
# A refresh needs the whole answer. Here the source no longer holds the swap
# strip: the refresh is refused with an error that lists every input left
# unanswered, and no market is handed back. The market it was called on is
# the one to keep using.
desk.dropped = "USD-SOFR-OIS"
try:
    market.refresh()
except hlx.SnapshotError as refused:
    gaps = refused.gaps.to_dict()
    print(f"refused: {refused}")
    assert (gaps["family"], gaps["key"]) == (["strip"], ["USD USD-SOFR-OIS"])
else:
    raise AssertionError("a strip the source no longer answers must be refused")
assert value(market) == before
desk.dropped = None

# --- 6. A book refreshes the market it carries --------------------------------------
# A book is handed its market once and values by date. Attaching a market
# with a source fetches what the book needs; `refresh_market_data` then asks
# the source again and the book keeps the refreshed market, so its value
# moves to the value on the new marks. On a refusal the book keeps the market
# it had.
book_desk = MovingSheet()
book.attach_market(hlx.MarketContext(MARKET_DATE).with_data_source(book_desk))  # attaching fetches
fetched = book.npv(as_of=MARKET_DATE)
book_desk.move = MOVE
stale = book.npv(as_of=MARKET_DATE)
book.refresh_market_data(as_of=MARKET_DATE)
fresh = book.npv(as_of=MARKET_DATE)
answered = book.last_fetch().to_dict()["status"].count("answered")
print(f"book: fetched {fetched:,.2f}, refreshed {fresh:,.2f}; {answered} inputs answered in {book_desk.calls} calls")
assert stale == fetched, "the source moving does not move the book"
assert abs(fetched - before) < 1e-6 and abs(fresh - after) < 1e-6 and book_desk.calls == 2
book_desk.dropped = "USD-SOFR-3M-FUT"
try:
    book.refresh_market_data(as_of=MARKET_DATE)
except hlx.SnapshotError as refused:
    print(f"book refresh refused: {refused}")
else:
    raise AssertionError("a strip the source no longer answers must be refused")
assert book.npv(as_of=MARKET_DATE) == fresh

# --- 7. A portfolio refreshes one market for all its books ----------------------------
# A portfolio holds several books on one market. Its fetch is one call for
# everything its books read, and so is its refresh. Here the source moves two
# basis points: twice the move, so about twice the loss.
fund_desk = MovingSheet()
fund = hlx.Portfolio([hlx.Book().add(name, trade, 1.0) for name, trade in trades])
fund.attach_market(hlx.MarketContext(MARKET_DATE).with_data_source(fund_desk))  # attaching fetches
start = fund.consolidated().npv(as_of=MARKET_DATE)
fund_desk.move = 2 * MOVE
fund.refresh_market_data(as_of=MARKET_DATE)
end = fund.consolidated().npv(as_of=MARKET_DATE)
print(f"portfolio of {len(fund)} books: fetched {start:,.2f}, refreshed {end:,.2f}, in {fund_desk.calls} calls")
assert fund_desk.calls == 2 and abs(start - before) < 1e-6
assert abs(end - value(marked(moved(USD_SOFR_LADDER, 2 * MOVE)))) < 1e-6
assert abs((end - start) / (after - before) - 2.0) < 0.01, "twice the move, about twice the loss"
