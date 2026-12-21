"""Business-day calendars around the 2 November 2026 close, in eight steps.

What it is
    Every date a trade carries (spot, a coupon payment, a fixing, a value date)
    is first worked out in calendar days and then moved onto a day the market
    is open. A calendar is the one question "is this day a business day here?"
    answered from published holiday lists; everything else (rolling, stepping,
    counting, joining two centres) is arithmetic on top of that question.

Convention
    Calendars are named by business-centre codes, the way trade confirmations
    name them: USNY is New York, GBLO is London. A comma joins centres, and a
    joined calendar is open only when every centre in it is open. A
    business-day convention (Following, Modified Following, ...) says which
    open day replaces a closed one. A settlement lag is counted on one centre
    and must land on a day cash can move in the settlement currency's centre.

What it shows
    1. one centre's closure is another centre's working day;
    2. each business-day convention is a rule for picking between the open
       days either side of a closed one;
    3. stepping T+2 business days is not advancing two calendar days and rolling;
    4. a business-day count is half-open, so adjacent intervals add up;
    5. two centres join under either rule, and inclusion-exclusion holds;
    6. a value date is counted on one centre and settled on two;
    7. the business month end, and the end-of-month rule when advancing;
    8. a calendar of your own: amend a shipped one, build one, ingest one.

Market
    No prices: this example reads the shipped holiday data only, over the
    weeks after the `MARKET_DATE` close (US Thanksgiving, the London Boxing Day
    substitute, the 2027 year) from the shared `market` module.

Run (from examples/python)
    python -m foundations.calendars
    cargo run -p helixio-examples --example foundations-calendars
"""

import datetime as dt
from datetime import timedelta

import helixio as hlx
from market import MARKET_DATE

BusinessDayConvention = hlx.dates.BusinessDayConvention
NEW_YORK = hlx.Calendar("USNY")
LONDON = hlx.Calendar("GBLO")
ONE_DAY = timedelta(days=1)
YEAR_START, YEAR_END = dt.date(2027, 1, 1), dt.date(2028, 1, 1)


def state(calendar: hlx.Calendar, day: dt.date) -> str:
    if calendar.is_business_day(day):
        return "open"
    return "holiday" if calendar.is_holiday(day) else "weekend"


# --- 1. One centre's closure is another's working day ----------------------------
# Thursday 26 November 2026 is Thanksgiving: New York is shut, London works.
# Monday 28 December is the London substitute for Boxing Day (26 December falls
# on a Saturday), and New York works. A calendar answers for its own market
# only, which is why a USD/GBP trade has to name both. A weekend and a listed
# holiday are different reasons to be closed, and the two never overlap.
THANKSGIVING, BOXING_SUBSTITUTE, SATURDAY = dt.date(2026, 11, 26), dt.date(2026, 12, 28), dt.date(2026, 11, 28)
assert NEW_YORK.is_business_day(MARKET_DATE) and LONDON.is_business_day(MARKET_DATE)
print(f"{'date':<12} {'day':<4} {'USNY':<8} {'GBLO':<8}")
for day in (MARKET_DATE, THANKSGIVING, SATURDAY, BOXING_SUBSTITUTE):
    print(f"{day!s:<12} {day:%a}  {state(NEW_YORK, day):<8} {state(LONDON, day):<8}")
assert NEW_YORK.is_holiday(THANKSGIVING) and LONDON.is_business_day(THANKSGIVING)
assert LONDON.is_holiday(BOXING_SUBSTITUTE) and NEW_YORK.is_business_day(BOXING_SUBSTITUTE)
assert NEW_YORK.is_weekend(SATURDAY) and not NEW_YORK.is_holiday(SATURDAY)

# --- 2. Rolling a closed day -----------------------------------------------------
# Sunday 31 January 2027. The open days either side are Friday 29 January and
# Monday 1 February, and each convention is a rule for choosing between them.
# Following takes the next open day; Modified Following does too unless that
# crosses into the next month, when it goes back instead (the swap-market
# default, so a month-end coupon never slips into the following month);
# Preceding and Modified Preceding mirror them; Nearest takes the closer;
# Unadjusted keeps the date as it stands (bond coupons often accrue this way).
SUNDAY = dt.date(2027, 1, 31)
after, before = NEW_YORK.next_business_day(SUNDAY), NEW_YORK.previous_business_day(SUNDAY)
expected = {
    BusinessDayConvention.Following: after,
    BusinessDayConvention.ModifiedFollowing: after if after.month == SUNDAY.month else before,
    BusinessDayConvention.Preceding: before,
    BusinessDayConvention.ModifiedPreceding: before if before.month == SUNDAY.month else after,
    BusinessDayConvention.Nearest: after if after - SUNDAY <= SUNDAY - before else before,
    BusinessDayConvention.Unadjusted: SUNDAY,
}
print(f"\nrolling {SUNDAY} ({SUNDAY:%a}) on USNY:")
for convention, want in expected.items():
    adjusted = NEW_YORK.adjust(SUNDAY, convention)
    print(f"  {convention.code():<14} {adjusted} ({adjusted:%a})")
    assert adjusted == want, "each convention is its definition"
    assert NEW_YORK.adjust(SUNDAY, convention.code()) == adjusted, "the code names the same rule"

# --- 3. Stepping is not advancing --------------------------------------------------
# Wednesday 25 November 2026, the day before Thanksgiving. A T+2 spot lag
# steps two open days: Friday 27th is the first, Monday 30th the second. A
# "2D" tenor instead adds two calendar days (Friday 27th) and rolls once, which
# here needs no roll. Spot lags are business-day steps; tenors are calendar
# arithmetic followed by one adjustment. Confusing the two moves a value date.
WEDNESDAY = dt.date(2026, 11, 25)
stepped = NEW_YORK.add_business_days(WEDNESDAY, 2)
advanced = NEW_YORK.advance(WEDNESDAY, "2D", BusinessDayConvention.Following)
print(f"\n{WEDNESDAY} T+2 business days  {stepped} ({stepped:%a})")
print(f"{WEDNESDAY} + 2D, Following   {advanced} ({advanced:%a})")
assert NEW_YORK.business_days_between(WEDNESDAY, stepped) == 2
assert advanced == NEW_YORK.adjust(WEDNESDAY + 2 * ONE_DAY, "Following")
assert advanced < stepped
assert NEW_YORK.add_business_days(stepped, -2) == WEDNESDAY, "a backward step undoes a forward one"

# --- 4. Counting business days ------------------------------------------------------
# The count is half-open: it counts the start when open and never the end, so
# January-June plus July-December is the whole year with nothing counted twice.
# This is the count a BUS/252 accrual and a business-day-weighted average use.
# Every weekday that is not a business day is a listed holiday.
MID_YEAR = dt.date(2027, 7, 1)
ny_days = NEW_YORK.business_days_between(YEAR_START, YEAR_END)
first_half = NEW_YORK.business_days_between(YEAR_START, MID_YEAR)
second_half = NEW_YORK.business_days_between(MID_YEAR, YEAR_END)
holidays = NEW_YORK.holidays(YEAR_START, YEAR_END - ONE_DAY)
weekdays = sum(1 for n in range((YEAR_END - YEAR_START).days) if (YEAR_START + n * ONE_DAY).weekday() < 5)
print(f"\nUSNY 2027: {ny_days} business days = {first_half} + {second_half}; {len(holidays)} holidays:")
print("  " + ", ".join(f"{h:%d %b}" for h in holidays))
assert first_half + second_half == ny_days
assert len(NEW_YORK.business_days(YEAR_START, YEAR_END - ONE_DAY)) == ny_days
assert NEW_YORK.business_days_between(YEAR_END, YEAR_START) == 0, "an empty interval counts nothing"
assert len(holidays) == weekdays - ny_days
assert all(h.weekday() < 5 and NEW_YORK.is_holiday(h) for h in holidays)

# --- 5. Joining two centres ---------------------------------------------------------
# A trade that pays in New York and fixes in London needs both open. The
# expression "USNY,GBLO" joins holidays: closed when either centre is closed.
# The other rule, joining business days, is open when either is open (used for
# a "notify in either centre" clause). Days open in both plus days open in
# either count each centre's open days exactly once: inclusion-exclusion.
JointCalendarRule = hlx.dates.JointCalendarRule
both = hlx.Calendar("USNY,GBLO")
either = hlx.Calendar.join([NEW_YORK, LONDON], JointCalendarRule.JoinBusinessDays)
union = hlx.Calendar.join([NEW_YORK, LONDON], JointCalendarRule.JoinHolidays)
ldn_days = LONDON.business_days_between(YEAR_START, YEAR_END)
both_days = both.business_days_between(YEAR_START, YEAR_END)
either_days = either.business_days_between(YEAR_START, YEAR_END)
print(f"\n2027 open days: USNY {ny_days}, GBLO {ldn_days}, both {both_days}, either {either_days}")
assert union.business_days_between(YEAR_START, YEAR_END) == both_days, "the comma is the join-holidays rule"
assert both_days + either_days == ny_days + ldn_days
assert both_days <= min(ny_days, ldn_days) <= max(ny_days, ldn_days) <= either_days
assert not both.is_business_day(THANKSGIVING) and either.is_business_day(THANKSGIVING)

# --- 6. A value date on two axes ------------------------------------------------------
# Settlement has two calendars. A GBP/USD trade on Tuesday 24 November counts
# its T+2 on London (Thursday 26th), but dollars cannot move on Thanksgiving,
# so the value date rolls to the next day both centres are open.
TUESDAY = dt.date(2026, 11, 24)
on_london = LONDON.add_business_days(TUESDAY, 2)
value_date = LONDON.settle(TUESDAY, 2, settlement=NEW_YORK)
rolled = on_london
while not (LONDON.is_business_day(rolled) and NEW_YORK.is_business_day(rolled)):
    rolled += ONE_DAY
print(f"\ntrade {TUESDAY}: T+2 on GBLO {on_london}, value date settling USD {value_date}")
assert value_date == rolled and value_date > on_london

# --- 7. The business month end ------------------------------------------------------------
# January 2027 ends on a Sunday, so the business month end is Friday 29th.
# Swaps rolling on month end keep to month ends: advancing one month with the
# end-of-month flag lands on February's business month end. Without the flag
# the day of the month is kept, clamped and then rolled.
calendar_end = hlx.dates.last_day_of_month(SUNDAY)
business_end = NEW_YORK.last_business_day_of_month(SUNDAY)
with_flag = NEW_YORK.advance(business_end, "1M", BusinessDayConvention.Following, True)
without_flag = NEW_YORK.advance(business_end, "1M", BusinessDayConvention.Following, False)
print(f"\nJanuary 2027 ends {calendar_end} ({calendar_end:%a}); business month end {business_end}")
print(f"+1M with end-of-month flag {with_flag}, without {without_flag}")
assert business_end <= calendar_end and NEW_YORK.is_end_of_month(business_end)
assert NEW_YORK.is_month_end_anchor(dt.date(2027, 1, 30)), "past the last open day still anchors the month end"
assert with_flag == NEW_YORK.last_business_day_of_month(with_flag)
assert without_flag == NEW_YORK.adjust(hlx.dates.add_period(business_end, "1M"), "Following")

# --- 8. A calendar of your own -------------------------------------------------------------
# Shipped calendars are never edited. Three routes for a closure the shipped
# data lacks (an exchange closing early on 24 December, a desk in a
# Friday-Saturday weekend jurisdiction):
#   amend: a new calendar derived from a shipped one, the source untouched;
#   build: a calendar outright from its holidays and weekend, passed by value;
#   ingest: a calendar stated as data and bound to a code process-wide, so
#           every later lookup of that code (alone or joined) reads it.
# Made-up closures for illustration, not a market record.
DESK_CLOSURE = dt.date(2026, 12, 24)
amended = NEW_YORK.amended(closing=[DESK_CLOSURE])
desk = hlx.Calendar.from_holidays("GULF-DESK", [dt.date(2026, 12, 3)], ["Friday", "Saturday"])
hlx.dates.ingest_calendars([hlx.dates.CalendarSpec("XFDN", [DESK_CLOSURE])])
ingested = hlx.Calendar("XFDN")
print(f"\n{DESK_CLOSURE}: {amended.name()} {state(amended, DESK_CLOSURE)}, {NEW_YORK.name()} {state(NEW_YORK, DESK_CLOSURE)}")
print(f"GULF-DESK after its 3 December closure opens {desk.next_business_day(dt.date(2026, 12, 3))}")
print(f"ingested codes: {', '.join(hlx.dates.ingested_calendars())}")
assert not amended.is_business_day(DESK_CLOSURE) and NEW_YORK.is_business_day(DESK_CLOSURE)
assert amended.business_days_between(YEAR_START, YEAR_END) == ny_days, "the closure is in 2026, not 2027"
assert desk.is_weekend(dt.date(2026, 12, 4)) and not desk.is_weekend(dt.date(2026, 12, 6))
assert desk.next_business_day(dt.date(2026, 12, 3)) == dt.date(2026, 12, 6)
assert "XFDN" in hlx.dates.ingested_calendars() and ingested.is_holiday(DESK_CLOSURE)
assert not hlx.Calendar("XFDN,USNY").is_business_day(DESK_CLOSURE)
assert not hlx.Calendar("XFDN,USNY").is_business_day(THANKSGIVING)
