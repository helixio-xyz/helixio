"""Mark a daily close: value a book, keep what failed, roll to the next day.

What it is
    The end-of-day job every desk runs: mark the market from the closing
    quotes and the prints held, value every trade in the book, and report the
    ones that could not be valued together with what they were missing,
    rather than stopping at the first. The next morning a new print arrives
    and a new close is marked beside the old one; once a date is no longer
    needed it is dropped.

Convention
    USD SOFR and EUR €STR overnight swaps, EUR EURIBOR 3M swaps, and a GBP
    SONIA swap, each on its template's conventions. Overnight prints are
    published the next business morning, so the 2 November close holds prints
    to 30 October and the 2 November SOFR print arrives on 3 November. A
    market keeps one snapshot of curves per date it was marked on, and one
    history of prints, each stamped with the day it became known.

What it shows
    1. one market at the 2 November close: USD and EUR curves and the prints;
    2. a book of five trades from five templates;
    3. each trade valued on its own; what cannot be valued becomes a row
       naming the missing input, and the rest add up to the book's value;
    4. the next morning's print: only it is new, known from 3 November;
    5. the 3 November close beside the 2 November one, each date pricing on
       its own curves;
    6. dropping the old date leaves the new one exactly as it was.

Market
    `USD_SOFR_CLOSE` and `EUR_CLOSE` (made-up par closes), `USD_SOFR_PRINTS`
    and `EUR_ESTR_PRINTS` (synthetic) from the shared
    `market` module. The 3 November quotes, the 2 November SOFR print and
    the trade terms below are made up for illustration, not a market record.

Run (from examples/python)
    python -m workflows.mark_a_daily_close
    cargo run -p helixio-examples --example workflows-mark_a_daily_close
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, EUR_ESTR_PRINTS, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

NEXT_DAY = dt.date(2026, 11, 3)
# Made-up data for illustration, not a market record: the 2 November SOFR
# print, published on the 3rd, and a 3 November close 1.5bp higher.
SOFR_2_NOV = ("USD-SOFR", MARKET_DATE, 0.0396)
USD_NEXT_CLOSE = {t: {k: q + 0.00015 for k, q in quotes.items()} for t, quotes in USD_SOFR_CLOSE.items()}

# --- 1. Mark the 2 November close --------------------------------------------------
# Two recipes, one per currency, and the overnight prints held at the close.
# The market knows the date it was marked on; everything it prices is as of
# that date.
market = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings([*USD_SOFR_PRINTS, *EUR_ESTR_PRINTS])
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .with_recipe_quotes("EUR", EUR_CLOSE)
)
print(f"marked {market.dates()}, as of {market.as_of()}")

# --- 2. The book ---------------------------------------------------------------
# Five trades, each drafted from its template and given its terms. Two of
# them will not value on this market: a EURIBOR swap that fixed in
# September needs a EURIBOR print the desk has not loaded, and a SONIA swap
# needs a GBP curve the close did not mark.
sofr, estr = hlx.templates.get("USD-SOFR-OIS"), hlx.templates.get("EUR-ESTR-OIS")
euribor, sonia = hlx.templates.get("EUR-EURIBOR-3M-IRS"), hlx.templates.get("GBP-SONIA-OIS")
trades = [
    ("SOFR-5Y-RCV", sofr.swap(dt.date(2026, 10, 21)).with_maturity("5Y").with_notional(30e6).with_fixed_rate(0.0371).build()),
    ("ESTR-3Y-PAY", estr.swap(MARKET_DATE).with_maturity("3Y").with_notional(20e6).with_fixed_rate(0.0240).with_side(hlx.products.Side.Payer).build()),
    ("EURIBOR-7Y-RCV", euribor.swap(MARKET_DATE).with_maturity("7Y").with_notional(10e6).with_fixed_rate(0.0270).build()),
    ("EURIBOR-4Y-OLD", euribor.swap(dt.date(2026, 9, 15)).with_maturity("4Y").with_notional(10e6).with_fixed_rate(0.0260).build()),
    ("SONIA-2Y-RCV", sonia.swap(MARKET_DATE).with_maturity("2Y").with_notional(10e6).with_fixed_rate(0.0340).build()),
]
for trade_id, _ in trades:
    print(f"  booked {trade_id}")

# --- 3. Value what can be valued, keep what cannot -------------------------------
# Each trade goes in its own book, so one missing input stops one trade, not
# the run. Only the error that names a missing input is caught: anything else
# means something is wrong beyond a gap in the data, and should still stop
# the job. The refusals are the morning's to-do list for market data.
valued, refused = [], []
for trade_id, instrument in trades:
    single = hlx.Book().add(trade_id, instrument, 1.0)
    single.attach_market(market)
    try:
        valued.append((trade_id, single.npv(as_of=MARKET_DATE)))
    except hlx.MissingMarketInputError as error:
        refused.append((trade_id, f"{error.kind}({error.key})"))
for trade_id, value in valued:
    print(f"  valued  {trade_id:<15} {value:14,.2f}")
for trade_id, missing in refused:
    print(f"  refused {trade_id:<15} missing {missing}")
assert [t for t, _ in refused] == ["EURIBOR-4Y-OLD", "SONIA-2Y-RCV"]
assert refused[0][1].startswith("fixing(EUR-EURIBOR-3M@2026-09") and refused[1][1] == "discount(GBP)"
# The valued trades in one book: it mixes USD and EUR, so it names the
# currency it reports in, and the market carries the spot to convert at.
good = hlx.Book().reporting_in("USD")
for trade_id, instrument in trades:
    if trade_id in dict(valued):
        good = good.add(trade_id, instrument, 1.0)
good.attach_market(market.with_fx_rates(FX_SPOTS))
eur_usd = next(rate for base, quote, rate in FX_SPOTS if (base, quote) == ("EUR", "USD"))
in_usd = sum(v * (eur_usd if t.startswith(("ESTR", "EURIBOR")) else 1.0) for t, v in valued)
book_usd = good.npv(as_of=MARKET_DATE)
print(f"  the valued book, in USD {book_usd:,.2f}; at the quoted spot by hand {in_usd:,.2f}")
# The quoted spot settles two days out; today's rate differs from it by two
# days of carry, so the two agree to a few parts in a hundred thousand.
assert abs(book_usd - in_usd) < 1e-4 * abs(in_usd)

# --- 4. The next morning's print --------------------------------------------------
# On 3 November the market moves on to the new date and the 2 November SOFR
# print is published. Loading the full set of prints again adds only the new
# one, known from the 3rd: the others are unchanged and keep the day they
# were first known, so a rerun of the 2 November close still sees exactly
# what it saw then.
market = market.on(NEXT_DAY).with_fixings([*USD_SOFR_PRINTS, SOFR_2_NOV])
history = market.fixing_history().to_dict()
sofr_rows = [(d, k) for i, d, k in zip(history["index"], history["date"], history["known_on"]) if i == "USD-SOFR"]
for day, known in sofr_rows[-2:]:
    print(f"  USD-SOFR {day} known from {known}")
assert len(sofr_rows) == len(USD_SOFR_PRINTS) + 1
assert all(known == (NEXT_DAY if day == MARKET_DATE else MARKET_DATE) for day, known in sofr_rows)

# --- 5. Mark the 3 November close -------------------------------------------------
# Marking the new date's sheets keeps the 2 November snapshot beside them.
# Each date prices on its own curves: the receiver loses on the 3rd, where
# every SOFR quote is 1.5bp higher.
market = market.with_recipe_quotes("USD", USD_NEXT_CLOSE).with_recipe_quotes("EUR", EUR_CLOSE)
receiver = trades[0][1]
first, second = receiver.npv(market.on(MARKET_DATE)), receiver.npv(market)
print(f"marked {market.dates()}, as of {market.as_of()}")
print(f"SOFR-5Y-RCV on {MARKET_DATE} {first:,.2f}; on {NEXT_DAY} {second:,.2f}")
assert market.dates() == [MARKET_DATE, NEXT_DAY] and market.as_of() == NEXT_DAY
assert second < first

# --- 6. Drop the old date ------------------------------------------------------
# A date no longer needed is dropped; the others are left exactly as they were.
trimmed = market.without(MARKET_DATE)
print(f"after dropping {MARKET_DATE}: {trimmed.dates()}, receiver {receiver.npv(trimmed):,.2f}")
assert trimmed.dates() == [NEXT_DAY]
assert receiver.npv(trimmed) == second
