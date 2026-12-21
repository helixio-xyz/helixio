"""The dated market: quote sheets, recipes, dates, a data source, a book, in six steps.

What it is
    Everything a valuation reads from outside a trade lives in one
    `MarketContext`. It holds reference data with no date (the curve recipes,
    its data source), one history of fixings stamped with the day each became
    known, and a snapshot of solved curves for each date it has been marked on.
    This example builds that market from a quote sheet, takes the recipe apart,
    marks a second date, wires a data source that answers what a book asks
    for, and hands the market to a book that then values by date alone.

Convention
    A recipe is keyed by collateral: "USD" is USD cash collateralised in USD,
    which discounts on the SOFR curve and also projects SOFR from it. It builds
    the curve segment by segment, short end first: a one-week deposit, the
    next Fed meeting, SOFR futures (quoted as 100 minus the rate), then OIS
    swaps. A print is published the next business morning, so a close holds
    every print up to the previous business day, and tomorrow's market learns
    today's print.

What it shows
    1. a bare market already knows every recipe it can build;
    2. a quote sheet through a recipe: one pillar per quote, every quote reprices;
    3. the recipe by hand: calibration instruments, then a solve, is the same market;
    4. one market on several dates, with one history of prints;
    5. a data source answers exactly what a book demands, or names every gap;
    6. a book carries its market and values by date, summing its trades.

Market
    `USD_SOFR_LADDER`, `USD_SOFR_CLOSE`, `EUR_CLOSE`, `USD_SOFR_PRINTS` and
    `FX_SPOTS` from the shared `market` module. The 3 November sheet (the close
    moved up one basis point) and the 2 November SOFR print are made-up data
    for illustration, not a market record.

Run (from examples/python)
    python -m foundations.the_dated_market
    cargo run -p helixio-examples --example foundations-the_dated_market
"""

import datetime as dt

import helixio as hlx
from market import EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_LADDER, USD_SOFR_PRINTS

#: The next business day, Tuesday 3 November 2026.
NEXT_DAY = dt.date(2026, 11, 3)
#: Made-up data for illustration, not a market record: Monday 2 November's
#: SOFR print, published on the morning of the 3rd, and the 3 November close,
#: every par quote one basis point above Monday's.
MONDAY_PRINT = ("USD-SOFR", MARKET_DATE, 0.0396)
TUESDAY_CLOSE = {t: {k: v + 0.0001 for k, v in q.items()} for t, q in USD_SOFR_CLOSE.items()}

sofr = hlx.templates.get("USD-SOFR-OIS")
# Traded Wednesday 21 October, so it accrues from Friday 23 October: by the
# close it has accrued six SOFR prints, 23 to 30 October.
seasoned = sofr.swap(dt.date(2026, 10, 21)).with_maturity("5Y").with_notional(45e6).with_fixed_rate(0.0368).build()
fresh = sofr.swap(MARKET_DATE).with_maturity("3Y").with_notional(30e6).with_side(hlx.products.Side.Payer).with_fixed_rate(0.0371).build()

# --- 1. The recipes a bare market knows ----------------------------------------
# A market with nothing in it already knows how to build every curve the
# library ships a recipe for. Each row is one segment of one curve: the
# collateral key it is marked under, the curve it builds, the segment's role,
# and the template whose quotes solve it. A row with no template is derived
# from another curve rather than quoted: SOFR projection telescopes off the
# USD discount curve, since one OIS curve does both jobs.
base = hlx.MarketContext(MARKET_DATE)
recipes = base.recipes().to_dict()
keys = sorted(set(recipes["key"]))
print(f"{len(keys)} recipe keys: {', '.join(keys[:8])}, ...")
usd_rows = [row for row in zip(recipes["key"], recipes["curve"], recipes["role"], recipes["template"]) if row[0] == "USD"]
for _, curve, role, template in usd_rows:
    print(f"  USD  {curve:<17} {role:<12} {template or '(derived)'}")
assert {"USD", "EUR", "GBP"} <= set(keys)
assert [t for *_, t in usd_rows if t] == list(USD_SOFR_LADDER), "the ladder names every quoted USD segment"

# --- 2. A quote sheet through a recipe -----------------------------------------
# A sheet is what a desk writes down at the close: template, locator, quote.
# Locators are what each market quotes by: a tenor for a deposit or a swap, a
# meeting date for a policy-dated OIS, a contract code for a future. The
# recipe turns each quote into a calibration instrument, the instrument struck at that quote,
# and solves the curve so every calibration instrument is worth nothing on it: one pillar per
# quote. Pricing each calibration instrument back is the check that the market says what the
# sheet said. A template the recipe does not list is refused where it is
# written, naming the templates it does list.
market = base.with_recipe_quotes("USD", USD_SOFR_LADDER)
quotes = sum(len(segment) for segment in USD_SOFR_LADDER.values())
curve = market.curve("discount(USD)")
print(f"{quotes} quotes -> {curve.parameter_count()} pillars")
calibration_instruments = base.recipe_calibration_instruments("USD", USD_SOFR_LADDER)
worst = max(abs(calibration_instrument.instrument().npv(market)) for calibration_instrument in calibration_instruments)
for calibration_instrument in calibration_instruments:
    print(f"  {calibration_instrument.pillar()}  quote {calibration_instrument.quote():.5f}")
print(f"largest calibration instrument value per unit notional: {worst:.1e}")
assert curve.parameter_count() == quotes, "one pillar per quote"
assert worst < 1e-12, "every quote reprices on the market it marked"
try:
    base.with_recipe_quotes("USD", {"EUR-ESTR-OIS": {"5Y": 0.0247}})
except ValueError as refused:
    print("unlisted template refused:", str(refused)[:80], "...")
    assert "USD-SOFR-OIS" in str(refused)
else:
    raise AssertionError("a template the recipe does not list must be refused")

# --- 3. The recipe by hand -----------------------------------------------------
# `with_recipe_quotes` is the recipe's calibration instruments followed by one solve. Taking the
# two steps apart lets a desk inspect, drop or add a calibration instrument before it solves;
# since the two routes are one computation, they give the same market, to the
# last bit.
by_hand = base.with_curve_helpers(calibration_instruments)
five_years = dt.date(2031, 11, 4)
print(f"5Y discount factor {by_hand.curve('discount(USD)').discount(five_years):.10f}")
assert by_hand == market, "one computation, two spellings"
assert 0.0 < by_hand.curve("discount(USD)").discount(five_years) < 1.0

# --- 4. One market, several dates ----------------------------------------------
# `on(date)` moves the market to another date and keeps the snapshots it has;
# `without(date)` drops one. Fixings are not per date: they are one history,
# each print stamped with the day it became known. Pinning the history again
# on the 3rd with Monday's print added stores one new version, known from the
# 3rd; the older prints keep the close as the day they were known, so the
# close still values exactly as it did. A receiver struck before both closes
# loses when the second sheet is a basis point higher.
dated = (
    hlx.MarketContext(MARKET_DATE)
    .with_fixings(USD_SOFR_PRINTS)
    .with_recipe_quotes("USD", USD_SOFR_CLOSE)
    .on(NEXT_DAY)
    .with_recipe_quotes("USD", TUESDAY_CLOSE)
    .with_fixings([*USD_SOFR_PRINTS, MONDAY_PRINT])
)
print(f"dates {[d.isoformat() for d in dated.dates()]}, as of {dated.as_of()}")
history = dated.fixing_history().to_dict()
for day, known in list(zip(history["date"], history["known_on"]))[-3:]:
    print(f"  print for {day} known on {known}")
assert dated.dates() == [MARKET_DATE, NEXT_DAY] and dated.as_of() == NEXT_DAY
assert len(history["date"]) == len(USD_SOFR_PRINTS) + 1
assert all(known == (MARKET_DATE if day < MARKET_DATE else NEXT_DAY) for day, known in zip(history["date"], history["known_on"]))
monday, tuesday = seasoned.npv(dated.on(MARKET_DATE)), seasoned.npv(dated)
before = hlx.MarketContext(MARKET_DATE).with_fixings(USD_SOFR_PRINTS).with_recipe_quotes("USD", USD_SOFR_CLOSE)
print(f"seasoned receiver: {MARKET_DATE} {monday:,.2f}, {NEXT_DAY} {tuesday:,.2f}")
assert monday == seasoned.npv(before), "a print pinned later does not change what the close knew"
assert tuesday < monday, "a receiver loses when rates rise"
trimmed = dated.without(MARKET_DATE)
assert trimmed.dates() == [NEXT_DAY] and seasoned.npv(trimmed) == tuesday


# --- 5. A data source ----------------------------------------------------------
# A source is anything with `fetch(demand, as_of)`. The market works out what a
# book needs from outside (the quote strips its curves' recipes name, the
# prints its resets read), asks the source once, and builds the snapshot from
# the answer. This source is the desk's sheet held in memory, so the run is
# offline. The demand names exactly what the book reads: four USD strips and
# the six prints the seasoned swap has accrued. A complete answer prices; a
# valuation on the 3rd needs Monday's print, which the source does not hold,
# so that fetch is refused and the book stays on the close; a source holding
# only the swaps leaves three strips unanswered, and the refusal names every
# gap at once rather than the first.
class DeskSheet:
    def __init__(self, sheet):
        self.sheet = sheet

    def fetch(self, demand, as_of):
        asked = demand.strips.to_dict()["template"]
        strips = [(t, as_of, list(self.sheet[t].items())) for t in asked if t in self.sheet]
        return hlx.MarketData(strips=strips, fixings=list(USD_SOFR_PRINTS))


book = hlx.Book().add("SOFR-5Y-RCV", seasoned, 1.0)
sourced = hlx.MarketContext(MARKET_DATE).with_data_source(DeskSheet(USD_SOFR_LADDER))
demand = sourced.demand(book)
print("strips demanded:", demand.strips.to_dict()["template"])
print("prints demanded:", [d.isoformat() for d in demand.fixings.to_dict()["date"]])
assert sorted(demand.strips.to_dict()["template"]) == sorted(USD_SOFR_LADDER)
assert demand.fixings.to_dict()["date"] == [day for _, day, _ in USD_SOFR_PRINTS if day >= dt.date(2026, 10, 23)]
book.attach_market(sourced)  # attaching fetches the market's own date
report = book.last_fetch().to_dict()
npv = book.npv(as_of=MARKET_DATE)
print(f"answered {report['status'].count('answered')} of {len(report['status'])}; npv {npv:,.2f}")
assert set(report["status"]) == {"answered"}
assert npv == seasoned.npv(market.with_fixings(USD_SOFR_PRINTS)), "a fetched market is the same market"
try:
    book.fetch_market_data(as_of=NEXT_DAY)
except hlx.SnapshotError as refused:
    print("3 November refused:", str(refused)[:80], "...")
    assert "2026-11-02" in str(refused)
else:
    raise AssertionError("the 2 November print is not on the source")
assert book.market_context().dates() == [MARKET_DATE] and book.npv() == npv
partial = hlx.MarketContext(MARKET_DATE).with_data_source(DeskSheet({"USD-SOFR-OIS": USD_SOFR_LADDER["USD-SOFR-OIS"]}))
try:
    hlx.Book().add("SOFR-5Y-RCV", seasoned, 1.0).attach_market(partial)
except hlx.SnapshotError as refused:
    print("swaps-only source refused:", str(refused)[:60], "...")
    assert "3 gap(s)" in str(refused)
else:
    raise AssertionError("an incomplete answer must be refused")

# --- 6. A book carries its market ----------------------------------------------
# A book is handed its market once; from then on every verb takes only the
# date, and reads that date's snapshot. Its value is the sum of its trades'
# values on that snapshot, each times its quantity. A date the market holds
# no snapshot for is refused by name, and the book keeps the market it had. A
# book in two currencies reports in the one it is told: each trade in its own
# currency and converted at today's rate (spot carried back from its spot
# date), and the converted column sums to the book's value.
desk = hlx.Book().add("SOFR-5Y-RCV", seasoned, 1.0).add("SOFR-3Y-PAY", fresh, 1.0)
desk.attach_market(dated)
first, second = desk.npv(as_of=MARKET_DATE), desk.npv(as_of=NEXT_DAY)
print(f"book: {MARKET_DATE} {first:,.2f}, {NEXT_DAY} {second:,.2f}")
assert abs(first - sum(t.npv(dated.on(MARKET_DATE)) * q for _, t, q in desk.trades())) < 1e-6
try:
    desk.npv(as_of=dt.date(2026, 11, 4))
except hlx.PricingError as refused:
    print("4 November refused:", str(refused)[:70], "...")
    assert "2026-11-04" in str(refused)
else:
    raise AssertionError("a date the market does not hold must be refused")
assert desk.npv(as_of=MARKET_DATE) == first
euro = hlx.templates.get("EUR-ESTR-OIS").swap(MARKET_DATE).with_maturity("5Y").with_notional(25e6).with_fixed_rate(0.0240).build()
two = market.with_recipe_quotes("EUR", EUR_CLOSE).with_fx_rates(FX_SPOTS)
mixed = hlx.Book().add("SOFR-3Y-PAY", fresh, 1.0).add("ESTR-5Y-RCV", euro, 1.0).reporting_in("USD")
mixed.attach_market(two)
rows = mixed.npv_by_trade().to_dict()
for trade, ccy, local, usd in zip(rows["trade"], rows["npv_ccy"], rows["npv_local"], rows["npv_pnl"]):
    print(f"  {trade:<12} {ccy} {local:>14,.2f}  in USD {usd:>14,.2f}")
print(f"  {'book':<12} USD {'':>14}  in USD {mixed.npv():>14,.2f}")
assert rows["npv_ccy"] == ["USD", "EUR"] and rows["pnl_ccy"] == ["USD", "USD"]
assert abs(rows["npv_pnl"][1] - rows["npv_local"][1] * two.fx_rate_today("EUR", "USD")) < 1e-6
assert abs(sum(rows["npv_pnl"]) - mixed.npv()) < 1e-6
