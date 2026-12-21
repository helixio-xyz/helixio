"""Tenors, month arithmetic, and the dates a market names rather than counts.

What it is
    The date vocabulary every other example stands on. A desk never says "the
    swap ends on 4 November 2031"; it says "5Y", or "5y5y", or "the December
    contract", or "the June CDS roll", and the library turns each of those
    names into a calendar date by a rule the market agrees on. This example
    takes those rules one at a time, from the close of 2 November 2026.

Convention
    A tenor is a count and a unit (D, W, M, Y). Month and year tenors move the
    month index and keep the day of the month, clamping to the last day of a
    short month; day and week tenors count calendar days. A forward tenor is a
    term from spot ("10Y") or a forward start then a term ("5Y5Y"). An IMM date
    is the third Wednesday of March, June, September or December; a CDS date
    is the twentieth of those months, and the on-the-run CDS maturity rolls
    twice a year, on 20 March and 20 September. Business-day adjustment is a
    separate step that belongs to calendars (see foundations/calendars).

What it shows
    1. a tenor is a value: equal by duration, only partly ordered;
    2. month arithmetic clamps, so schedules measure from one anchor;
    3. the forward-tenor grammar a swap quote is spelled in;
    4. compound tenors read as their sum, and months never mix with days;
    5. IMM dates and the futures contract code that names them;
    6. CDS dates and the semi-annual roll of the standard maturity;
    7. dates named by position (nth weekday) and roll conventions.

Market
    `MARKET_DATE` (Monday 2 November 2026) from the shared `market` module. No
    prices are needed: dates are the whole subject.

Run (from examples/python)
    python -m foundations.dates_and_periods
    cargo run -p helixio-examples --example foundations-dates_and_periods
"""

import datetime as dt
from datetime import timedelta

import helixio as hlx
from market import MARKET_DATE

dates = hlx.dates
Period = dates.Period

# --- 1. A tenor is a value ---------------------------------------------------
# A tenor is spelled loosely ("3m", "18M") and written back canonically. A
# month or year tenor has a length in months and none in days; a day or week
# tenor the reverse. Equality is by duration, so 12M is 1Y and 7D is 1W. But
# the order is only partial: a month is 28 to 31 days, so "1M" against "30D"
# has no answer, and the library refuses to guess rather than pick one.
print(f"{'spelling':<9} {'canonical':<10} {'months':>6} {'days':>5}")
for spelling in ("3m", "1Y", "18M", "2w", "10D", "-6M"):
    period = Period(spelling)
    months, days = period.in_months(), period.in_days()
    print(f"{spelling:<9} {period!s:<10} {months!s:>6} {days!s:>5}")
    assert (months is None) != (days is None), "a tenor is months or days, never both"
assert Period("12M") == Period("1Y") and Period("7D") == Period("1W")
assert Period("6M") < Period("1Y")
assert Period("3M") + Period("9M") == Period("1Y"), "addition within one unit family"
try:
    Period("1M") < Period("30D")
except ValueError as refused:
    print("1M against 30D:", refused)
else:
    raise AssertionError("a month and thirty days must not be ordered")

# --- 2. Month arithmetic clamps ------------------------------------------------
# Adding months keeps the day of the month unless the target month is too
# short, when it clamps to the last day. That is why a schedule measures every
# date from one anchor instead of stepping from the previous date: two
# one-month steps from 30 November lose the 30th in February, and never get
# it back; one two-month step from the anchor does not lose it.
anchor = dt.date(2026, 11, 30)
for spelling in ("1M", "3M", "6M", "-1M"):
    print(f"{anchor} + {spelling:<3} = {dates.add_period(anchor, spelling)}")
chained = dates.add_period(dates.add_period(dt.date(2027, 1, 31), "1M"), "1M")
anchored = dates.add_period(dt.date(2027, 1, 31), "2M")
print(f"31 Jan 2027 + 1M + 1M = {chained}; + 2M = {anchored}")
assert chained < anchored

# The rule rebuilt by hand: move the month index, then clamp the day to the
# target month's length. Checked against the library for every day of the
# coming year under five tenors.
checked = 0
day = MARKET_DATE
while day < dates.add_period(MARKET_DATE, "1Y"):
    for spelling in ("1M", "3M", "6M", "1Y", "-1M"):
        index = day.year * 12 + day.month - 1 + Period(spelling).in_months()
        first = dt.date(index // 12, index % 12 + 1, 1)
        by_hand = first.replace(day=min(day.day, dates.last_day_of_month(first).day))
        assert dates.add_period(day, spelling) == by_hand
        checked += 1
    day += timedelta(days=1)
print(f"month arithmetic rebuilt by hand on {checked} dates")

# --- 3. Forward tenors -------------------------------------------------------
# Swaps are quoted by a forward tenor: "10Y" runs ten years from spot, "5Y5Y"
# runs five years starting five years after spot (the classic "five-year,
# five-year forward"), "3M2Y" a two-year swap starting in three months. Both
# segments are ordinary tenors; three segments, or one that is not a tenor, is
# refused rather than guessed.
print(f"{'spelling':<9} {'forward start':<14} term")
for spelling in ("10Y", "5y5y", "3M2Y", "1Y1Y"):
    start, term = dates.parse_forward_tenor(spelling)
    print(f"{spelling:<9} {str(start or 'spot'):<14} {term}")
    assert term == dates.Period.parse(str(term))
    assert str(start or "") + str(term) == spelling.upper(), "the segments, written back, are the spelling"
refused = 0
for bad in ("1Y2Y3Y", "2Y X", "5"):
    try:
        dates.parse_forward_tenor(bad)
    except ValueError:
        refused += 1
print(f"refused forward tenors: {refused} of 3")
assert refused == 3

# --- 4. Compound tenors ------------------------------------------------------
# Descending segments of one family read as their sum: an eighteen-month
# tenor can be written "1Y6M", a ten-day one "1W3D". Months and days never
# mix, because the sum would have no fixed length: "1M10D" is refused.
eighteen = Period("1Y6M")
print(f"1Y6M is {eighteen.in_months()} months; 1W3D is {Period('1W3D').in_days()} days")
assert eighteen == Period("18M")
assert dates.add_period(MARKET_DATE, "1Y6M") == dates.add_period(MARKET_DATE, "18M")
try:
    Period("1M10D")
except ValueError as refused_mix:
    print("1M10D:", refused_mix)
else:
    raise AssertionError("months and days must not mix in one tenor")

# --- 5. IMM dates and futures codes ------------------------------------------
# Listed rate futures and IMM-dated swaps roll on the third Wednesday of the
# quarterly months. A contract is named by its month and year ("DEC26"), and
# the code names a reference quarter: from that IMM date to the next one. A
# three-month SOFR future's template reads its quarter the same way. The
# monthly cycle admits every month's third Wednesday; the quarterly one does
# not, so November's third Wednesday is an IMM date only on the monthly cycle.
next_imm = dates.next_imm_date(MARKET_DATE)
code = dates.imm_code_of(next_imm)
start, end = dates.imm_code_to_dates(code)
november = dates.nth_weekday(3, hlx.dates.DayOfWeek.Wednesday, 2026, 11)
print(f"next IMM date after {MARKET_DATE}: {next_imm}, code {code}, quarter {start} to {end}")
print(f"third Wednesday of November {november}: monthly IMM {dates.is_imm_date(november, hlx.dates.ImmCycle.Monthly)}, "
      f"quarterly IMM {dates.is_imm_date(november)}")
assert next_imm > MARKET_DATE and next_imm.month in (3, 6, 9, 12)
assert next_imm == dates.nth_weekday(3, hlx.dates.DayOfWeek.Wednesday, next_imm.year, next_imm.month)
assert next_imm == dates.imm_date(next_imm.year, next_imm.month, hlx.dates.ImmCycle.Quarterly)
assert start == next_imm and end == dates.next_imm_date(next_imm)
future = hlx.templates.get("USD-SOFR-3M-FUT")
assert (start, end) == future.reference_period(next_imm.year, next_imm.month)
assert dates.is_imm_date(november, hlx.dates.ImmCycle.Monthly) and not dates.is_imm_date(november)

# --- 6. CDS dates and the standard maturity ----------------------------------
# Single-name and index CDS pay on the twentieth of the IMM months. The
# on-the-run maturity does not move every quarter: it rolls twice a year, on
# 20 March and 20 September, to a 20 June or 20 December. Two trade dates
# either side of the September roll show the six-month step. The next CDS date
# is strictly after the trade date, and the prior one at or before it.
print(f"{'trade date':<12} {'next CDS':<12} {'prior CDS':<12} 5Y maturity")
maturities = []
for traded in (dt.date(2026, 9, 18), dt.date(2026, 9, 21), MARKET_DATE):
    next_cds = dates.next_cds_imm_date(traded)
    prior_cds = dates.prior_cds_imm_date(next_cds)
    maturity = dates.cds_standard_maturity(traded, "5Y")
    maturities.append(maturity)
    print(f"{traded!s:<12} {next_cds!s:<12} {prior_cds!s:<12} {maturity}")
    assert next_cds.day == 20 and next_cds.month in (3, 6, 9, 12) and next_cds > traded
    assert prior_cds <= traded and dates.add_period(prior_cds, "3M") == next_cds
    assert maturity.day == 20 and maturity.month in (6, 12)
    assert maturity == dates.cds_standard_maturity(traded, "60M")
assert dates.add_period(maturities[0], "6M") == maturities[1], "crossing the roll adds six months"
assert maturities[2] == maturities[1], "no roll between 21 September and the close"

# --- 7. Weekdays and roll conventions ----------------------------------------
# Some dates are named by position: equity and FX options expire on the third
# Friday, a weekly reset happens on the next Monday (on or after the date, so
# a Monday is its own next Monday). A roll convention snaps a date to the day
# of its own month a schedule's dates fall on: month end, the IMM Wednesday,
# the CDS twentieth, or a fixed day such as the 15th. Rolling twice is rolling
# once, and the typed member is the same rule as its spelling.
third_friday = dates.nth_weekday(3, hlx.dates.DayOfWeek.Friday, 2026, 12)
next_monday = dates.next_weekday(MARKET_DATE, hlx.dates.DayOfWeek.Monday)
print(f"third Friday of December 2026: {third_friday}; next Monday from the close: {next_monday}")
assert third_friday.weekday() == 4 and 15 <= third_friday.day <= 21
assert next_monday.weekday() == 0 and 0 <= (next_monday - MARKET_DATE).days < 7
for label, convention in (
    ("EOM", dates.RollConvention.Eom),
    ("IMM", dates.RollConvention.Imm),
    ("IMM twentieth", dates.RollConvention.ImmTwentieth),
    ("day 15", dates.RollConvention.day(15)),
):
    rolled = dates.roll(MARKET_DATE, convention)
    print(f"  roll {MARKET_DATE} by {label:<14} {rolled}")
    assert (rolled.year, rolled.month) == (MARKET_DATE.year, MARKET_DATE.month), "a roll stays in its month"
    assert dates.roll(rolled, convention) == rolled
    assert dates.roll(MARKET_DATE, convention.code()) == rolled
