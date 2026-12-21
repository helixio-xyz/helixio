"""Indices and fixings: what a floating rate is, and what a market must hold of it.

What it is
    A floating coupon pays an index: an overnight rate compounded over the
    period (SOFR, €STR, SONIA) or a term rate fixed once at its start (Term
    SOFR, EURIBOR). The index is reference data: a name, a currency, a day
    count, a fixing calendar and a lag. What it printed is market data, held by
    the market as fixings. This example resolves indices, reads their
    conventions, builds one the registry does not carry, projects their rates
    off the marked curve and then shows the one rule every product applies
    when it decides whether to read a fixing or project it.

Convention
    An overnight rate is published the next business morning for the day
    before, so at a close the desk holds every print except that day's own. A
    term rate fixes a set number of business days before its period starts, on
    its own calendar, and quotes over its own window: the value date advanced
    by the tenor under the index's convention. A reset before the valuation
    date must be published; one on it is read if printed and projected if not;
    one after it is projected.

What it shows
    1. a registry code resolves to an index carrying its conventions;
    2. a term index has a tenor, an overnight index refuses to invent one;
    3. a term index's fixing date and window, rebuilt from its calendar;
    4. an index of your own, built from its conventions, registers nothing;
    5. projecting each kind of rate off the marked curve, by hand alongside;
    6. publishing prints to a market, and the publications it refuses;
    7. the prints a seasoned trade needs, and its refusal without them;
    8. read or projected: the observation rule around the valuation date.

Market
    `MARKET_DATE` (the 2 November 2026 close), `USD_SOFR_CLOSE` (made-up par
    closes) and the published `USD_SOFR_PRINTS`, `EUR_ESTR_PRINTS` and
    `GBP_SONIA_PRINTS` from the shared `market` module. The trade terms, the
    in-house index and the 2 and 3 November prints in step 8 are made up for
    illustration, not a market record.

Run (from examples/python)
    python -m foundations.indices_and_fixings
    cargo run -p helixio-examples --example foundations-indices_and_fixings
"""

from datetime import date

import helixio as hlx
from market import EUR_ESTR_PRINTS, GBP_SONIA_PRINTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS

ALL_PRINTS = [*USD_SOFR_PRINTS, *EUR_ESTR_PRINTS, *GBP_SONIA_PRINTS]
#: The first IMM date after the close, Wednesday 16 December 2026: a period start
#: a futures-hedged desk lives on, and a business day on every calendar here.
ACCRUAL_START = date(2026, 12, 16)

# --- 1. Resolve an index from the registry -----------------------------------
# A code resolves to an index carrying its conventions; matching ignores case
# and the code written back is the registered one. The lag column is the
# index's own, in business days: a publication lag for an overnight rate, the
# spot lag a term rate fixes ahead of its value date. The fixing calendar is
# the publisher's, not a currency's: SOFR follows the New York Fed's own
# holidays, Term SOFR the bond-market calendar.
print(f"{'code':<17} {'kind':<10} {'day count':<14} {'fixing calendar':<16} {'lag':>3}")
for spelling in ("usd-sofr", "EUR-ESTR", "GBP-SONIA", "USD-SOFR-TERM-3M", "EUR-EURIBOR-3M"):
    index = hlx.Index(spelling)
    print(
        f"{index.code():<17} {index.kind():<10} {index.day_count():<14} "
        f"{index.fixing_calendar().name():<16} {index.fixing_lag_days():>3}"
    )
    assert index.code() == spelling.upper()
    assert index.day_count() in (hlx.dates.DayCountFraction.Act360, hlx.dates.DayCountFraction.Act365Fixed)
# The registry is enumerable as (kind, name, code), and every code resolves to
# an index of the kind it is listed under.
codes = hlx.Index.codes()
kinds = sorted({str(kind) for kind, _, _ in codes})
print(f"{len(codes)} registered indices of kinds {kinds}")
for kind, name, code in codes:
    assert hlx.Index(code).code() == code and hlx.Index(code).kind() == kind

# --- 2. Overnight and term: the tenor ----------------------------------------
# A term index quotes one rate for a fixed window, so it has a tenor. An
# overnight index quotes a one-day rate a coupon compounds over whatever period
# it has, so it has none, and asking for one is refused rather than guessed.
TERM_SOFR = hlx.Index("USD-SOFR-TERM-3M")
SOFR = hlx.Index("USD-SOFR")
assert str(TERM_SOFR.tenor()) == "3M"
try:
    SOFR.tenor()
except ValueError as refused:
    print("tenor of USD-SOFR:", refused)
else:
    raise AssertionError("an overnight index must refuse to invent a tenor")

# --- 3. A term index's fixing date and window --------------------------------
# A period starting on the IMM date fixes two business days earlier on the
# index's fixing calendar, and the rate it fixes covers the index's own window:
# the start advanced by the tenor under the index's business-day convention and
# end-of-month rule. That window need not match the coupon's accrual period;
# the index decides the rate, the coupon decides the accrual.
for index in (TERM_SOFR, hlx.Index("EUR-EURIBOR-3M")):
    fixing, window_end = index.fixing_date(ACCRUAL_START), index.maturity_date(ACCRUAL_START)
    print(f"{index.code():<17} fixes {fixing} for {ACCRUAL_START} to {window_end}")
    calendar = index.fixing_calendar()
    assert fixing == calendar.add_business_days(ACCRUAL_START, -index.fixing_lag_days())
    assert window_end == calendar.advance(
        ACCRUAL_START, index.tenor(), index.business_day_convention(), index.end_of_month()
    )

# --- 4. An index of your own ---------------------------------------------------
# A rate the registry does not carry (an in-house funding index, a new
# benchmark) is built from its conventions. Building one registers nothing:
# the value is passed where it is used, and its code still does not resolve,
# so no other book can pick it up by name.
desk = hlx.Index.ibor("DESKIBOR", "USD", "6M", hlx.dates.DayCountFraction.Act360, hlx.Calendar("USNY"), 2, hlx.dates.BusinessDayConvention.ModifiedFollowing, True)
print(f"built {desk.code()} ({desk.kind()}): fixes {desk.fixing_date(ACCRUAL_START)} for {ACCRUAL_START}")
assert desk.code() == "USD-DESKIBOR-6M" and desk.kind() == hlx.IndexKind.Ibor
assert hlx.Calendar("USNY").add_business_days(desk.fixing_date(ACCRUAL_START), 2) == ACCRUAL_START
try:
    hlx.Index(desk.code())
except ValueError as refused:
    assert desk.code() in str(refused)
else:
    raise AssertionError("a built index must not register itself")

# --- 5. Projecting a rate off the curve --------------------------------------
# An index projects its rate off a discount curve as simple interest over its
# own window on its own day count: (P(start) / P(end) - 1) / tau. A term rate
# spans its tenor; an overnight rate spans one business day of its publisher's
# calendar. Both are read off the same SOFR curve the shared close marks.
market = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE)
curve = market.curve("discount(USD)")
act360 = hlx.dates.DayCountFraction.Act360
for index, window_end in (
    (TERM_SOFR, TERM_SOFR.maturity_date(ACCRUAL_START)),
    (desk, desk.maturity_date(ACCRUAL_START)),
    (SOFR, SOFR.fixing_calendar().add_business_days(ACCRUAL_START, 1)),
):
    projected = index.forecast(curve, ACCRUAL_START)
    by_hand = (curve.discount(ACCRUAL_START) / curve.discount(window_end) - 1.0) / act360.year_fraction(
        ACCRUAL_START, window_end
    )
    print(f"{index.code():<17} projects {projected:.6%} over {ACCRUAL_START} to {window_end}")
    assert index.day_count() == hlx.dates.DayCountFraction.Act360
    assert abs(projected - by_hand) < 1e-12

# --- 6. Publishing prints to a market ----------------------------------------
# A market holds what each index printed, keyed by index and date. Reading a
# date the store holds returns the print; `try_fixing` answers None for a date
# nothing was published on, such as the close itself. A mistyped index (a zero
# for an O) is refused when published, and so is one date printed twice at two
# different rates: a fixing is a fact, and a store does not pick between two.
market = market.with_fixings(ALL_PRINTS)
table = market.fixings()
for code, day, rate in table.to_rows()[:3]:
    print(f"{code:<10} {day}  {rate:.5f}")
assert len(table) == len(ALL_PRINTS)
for code, day, rate in ALL_PRINTS:
    assert market.fixing(code, day) == rate
assert market.try_fixing("USD-SOFR", MARKET_DATE) is None
for bad in (
    [("USD-S0FR", date(2026, 10, 30), 0.0395)],
    [("USD-SOFR", date(2026, 10, 30), 0.0395), ("USD-SOFR", date(2026, 10, 30), 0.0396)],
):
    try:
        hlx.MarketContext(MARKET_DATE).with_fixings(bad)
    except hlx.MarketDataError as refused:
        print("refused:", str(refused).split(";")[0])
    else:
        raise AssertionError("a mistyped index or a conflicting print must be refused")

# --- 7. The prints a seasoned trade needs ---------------------------------------
# A two-year SOFR receiver traded Tuesday 20 October 2026 started accruing at
# spot, Thursday 22 October. At the close it has accrued 22 to 30 October, so
# its valuation needs exactly those prints: not the earlier ones the market
# also holds, and not the close's own, which is projected until tomorrow.
# Without them the valuation is refused, naming the first missing date.
seasoned = (
    hlx.templates.get("USD-SOFR-OIS")
    .swap(date(2026, 10, 20))
    .with_maturity("2Y")
    .with_notional(25e6)
    .with_fixed_rate(0.0381)
    .build()
)
needed = seasoned.fixings_needed(MARKET_DATE)
print("prints needed:", ", ".join(day.isoformat() for _, day in needed))
assert needed == [(code, day) for code, day, _ in USD_SOFR_PRINTS if day >= date(2026, 10, 22)]
try:
    seasoned.npv(hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_CLOSE))
except hlx.MissingMarketInputError as refused:
    print("without them:", refused)
    assert "2026-10-22" in str(refused)
else:
    raise AssertionError("a seasoned trade must refuse to value without its prints")
projected_value = seasoned.npv(market)
print(f"value with the prints, today's reset projected: {projected_value:,.2f}")

# --- 8. Read or projected: the observation rule ------------------------------
# Suppose the close's own print is already in hand (published early, for the
# illustration): the reset on the valuation date is then read instead of
# projected, and the value moves. A print dated after the valuation date is
# not seen at all, so a stored value cannot leak tomorrow into today; the same
# market moved past that date reads it.
CLOSE_PRINT = ("USD-SOFR", MARKET_DATE, 0.0399)
NEXT_PRINT = ("USD-SOFR", date(2026, 11, 3), 0.0397)
printed = market.with_fixings([*ALL_PRINTS, CLOSE_PRINT, NEXT_PRINT])
printed_value = seasoned.npv(printed)
print(f"value with today's reset printed:             {printed_value:,.2f}")
assert printed_value != projected_value
assert printed.try_fixing("USD-SOFR", MARKET_DATE) == CLOSE_PRINT[2]
assert printed.try_fixing("USD-SOFR", NEXT_PRINT[1]) is None
assert printed.on(date(2026, 11, 4)).try_fixing("USD-SOFR", NEXT_PRINT[1]) == NEXT_PRINT[2]
