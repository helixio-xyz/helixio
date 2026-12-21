"""Day counts: one coupon period under twelve conventions, rebuilt by hand, in eight steps.

What it is
    A day count turns an accrual period into a year fraction, and the coupon
    is notional x rate x that fraction. Every fixed leg, floating leg, deposit
    and bond names its day count, and the same two dates give a different
    fraction (so a different cash amount) under each one.

Convention
    The original twelve conventions, by the codes trade confirmations use:
    ACT/360 (money markets, SOFR and €STR legs), ACT/365.FIXED (sterling and
    many curve times), NL/365 (actual days less any 29 February), the 30/360
    family (USD and EUR fixed legs and corporate bonds, which treat each month
    as thirty days and differ only in how they treat the 31st and February),
    ACT/ACT.ISDA (split at each year end), ACT/ACT.ICMA (government bonds,
    measured against the regular coupon period), ACT/ACT.AFB (the French
    variant), BUS/252 (Brazil, business days over 252) and 1/1 (one whole
    period). Most need only the two dates; ICMA needs the coupon schedule and
    BUS/252 a calendar.

What it shows
    1. one period, twelve conventions, beside its fraction worked out by hand;
    2. the 30/360 family differs only at month ends;
    3. across a leap day: ISDA splits the years, NL/365 drops 29 February;
    4. ACT/ACT.ICMA needs the coupon period, and so does the US February rule;
    5. BUS/252 counts business days on a calendar;
    6. a day count is named by its code, and a wrong code is refused;
    7. what the choice is worth on one coupon.
    8. inclusive counts, synthetic months, date recovery and Canadian references.

Market
    No prices: dates around the `MARKET_DATE` close from the shared `market`
    module. The bond and coupon terms are made up for illustration.

Run (from examples/python)
    python -m foundations.day_counts
    cargo run -p helixio-examples --example foundations-day_counts
"""

import datetime as dt

import helixio as hlx
from market import MARKET_DATE

DayCountFraction = hlx.dates.DayCountFraction
last_day = hlx.dates.last_day_of_month


def thirty_360(start: dt.date, end: dt.date, rule: str) -> float:
    """The 30/360 family: every month thirty days, then each rule's day fix."""
    d1, d2 = start.day, end.day
    if rule == "30/360":  # bond basis: the 31st is the 30th, the end only if the start was
        d1 = min(d1, 30)
        d2 = 30 if d2 == 31 and d1 == 30 else d2
    elif rule == "30E/360":  # Eurobond basis: every 31st is the 30th
        d1, d2 = min(d1, 30), min(d2, 30)
    else:  # 30E/360.ISDA: every month end, February's included, is the 30th
        d1 = 30 if start == last_day(start) else d1
        d2 = 30 if end == last_day(end) else d2
    return (360 * (end.year - start.year) + 30 * (end.month - start.month) + (d2 - d1)) / 360.0


def act_act_isda(start: dt.date, end: dt.date) -> float:
    """Actual days, each divided by the length of the year it falls in."""
    total, day = 0.0, start
    while day.year < end.year:
        year_end = dt.date(day.year + 1, 1, 1)
        total += (year_end - day).days / (year_end - dt.date(day.year, 1, 1)).days
        day = year_end
    return total + (end - day).days / (dt.date(end.year + 1, 1, 1) - dt.date(end.year, 1, 1)).days


# --- 1. One period, twelve conventions ------------------------------------------------
# A semiannual coupon accruing from Monday 31 August 2026 to Sunday 28
# February 2027: 181 actual days, one month end at each side, no leap day. The
# fraction worked out by hand from each convention's definition sits beside
# the library's. All but 1/1 sit near one half, a few days' accrual apart.
START, END = dt.date(2026, 8, 31), dt.date(2027, 2, 28)
assert START < MARKET_DATE < END, "a coupon period the close sits in"
DAYS = (END - START).days
BRAZIL = hlx.Calendar("BRBD")
members = [
    DayCountFraction.Act360,
    DayCountFraction.Act365Fixed,
    DayCountFraction.Nl365,
    DayCountFraction.Thirty360,
    DayCountFraction.Thirty360Us,
    DayCountFraction.ThirtyE360,
    DayCountFraction.ThirtyE360Isda,
    DayCountFraction.ActActIsda,
    DayCountFraction.ActActIcma,
    DayCountFraction.ActActAfb,
    DayCountFraction.Bus252,
    DayCountFraction.OnePerPeriod,
]
by_hand = {
    "ACT/360": DAYS / 360,
    "ACT/365.FIXED": DAYS / 365,
    "NL/365": DAYS / 365,  # no 29 February to drop in this period
    "30/360": thirty_360(START, END, "30/360"),
    "30U/360": thirty_360(START, END, "30/360"),  # from two dates alone, no February rule
    "30E/360": thirty_360(START, END, "30E/360"),
    "30E/360.ISDA": thirty_360(START, END, "30E/360.ISDA"),
    "ACT/ACT.ISDA": act_act_isda(START, END),
    "ACT/ACT.ICMA": round(12 * DAYS / 365) / 12,  # two dates alone: whole months over twelve
    "ACT/ACT.AFB": DAYS / 365,  # under a year, no 29 February: actual over 365
    "BUS/252": BRAZIL.business_days_between(START, END) / 252,  # Brazil's national calendar
    "1/1": 1.0,
}
print(f"{START} to {END}: {DAYS} actual days")
print(f"{'code':<14} {'library':>12} {'by hand':>12}")
fractions = {}
for member in members:
    fraction = member.year_fraction(START, END)
    fractions[member.code()] = fraction
    print(f"{member.code():<14} {fraction:>12.10f} {by_hand[member.code()]:>12.10f}")
    assert abs(fraction - by_hand[member.code()]) < 1e-15, member.code()
    assert fraction == DayCountFraction(member.code()).year_fraction(START, END)

# --- 2. The 30/360 family at month ends ----------------------------------------------
# The three 30/360 rules agree mid-month and part ways only at the 31st and
# at the end of February, which is why a confirmation names the exact one.
# Read in thirty-day units: a 31st that becomes the 30th loses a day.
print(f"\n{'start':<11} {'end':<11} {'30/360':>7} {'30E/360':>8} {'30E.ISDA':>9}")
rules = ("30/360", "30E/360", "30E/360.ISDA")
for start, end in [
    (dt.date(2026, 11, 15), dt.date(2027, 5, 15)),
    (dt.date(2026, 11, 30), dt.date(2027, 3, 31)),
    (dt.date(2026, 12, 31), dt.date(2027, 2, 28)),
    (dt.date(2027, 2, 28), dt.date(2027, 8, 31)),
]:
    days = [360 * DayCountFraction(rule).year_fraction(start, end) for rule in rules]
    print(f"{start!s:<11} {end!s:<11} {days[0]:>7.0f} {days[1]:>8.0f} {days[2]:>9.0f}")
    for rule, counted in zip(rules, days):
        assert abs(counted - 360 * thirty_360(start, end, rule)) < 1e-9
    if start.day == 15:
        assert days[0] == days[1] == days[2], "mid-month the rules agree"

# --- 3. Across a leap day -----------------------------------------------------------------
# 15 December 2027 to 15 June 2028 spans 29 February 2028. ACT/ACT.ISDA
# divides the 2027 days by 365 and the 2028 days by 366; ACT/365.FIXED divides
# every day by 365; NL/365 does not count 29 February at all; ACT/ACT.AFB
# divides by 366 because the period contains a 29 February.
LEAP_START, LEAP_END = dt.date(2027, 12, 15), dt.date(2028, 6, 15)
in_2027 = (dt.date(2028, 1, 1) - LEAP_START).days
in_2028 = (LEAP_END - dt.date(2028, 1, 1)).days
isda = DayCountFraction.ActActIsda.year_fraction(LEAP_START, LEAP_END)
fixed = DayCountFraction.Act365Fixed.year_fraction(LEAP_START, LEAP_END)
no_leap = DayCountFraction.Nl365.year_fraction(LEAP_START, LEAP_END)
assert DayCountFraction.ActActIsda.year_fraction(LEAP_END, LEAP_START) == -isda
afb = DayCountFraction.ActActAfb.year_fraction(LEAP_START, LEAP_END)
print(f"\n{LEAP_START} to {LEAP_END}: {in_2027} days in 2027, {in_2028} in 2028")
print(f"ACT/ACT.ISDA {isda:.10f}  ACT/365.FIXED {fixed:.10f}  NL/365 {no_leap:.10f}  ACT/ACT.AFB {afb:.10f}")
assert abs(isda - (in_2027 / 365 + in_2028 / 366)) < 1e-15
assert no_leap == (in_2027 + in_2028 - 1) / 365 and no_leap < fixed
assert DayCountFraction.ActActAfb.year_fraction(LEAP_END, LEAP_START) == -afb
assert afb == (in_2027 + in_2028) / 366

# --- 4. Conventions that need the coupon schedule ------------------------------------------
# A government-style bond (made-up terms) issued Thursday 5 November 2026,
# paying semiannually on 15 February and 15 August to 2031. Its short first
# coupon runs from issue to 15 February 2027. ACT/ACT.ICMA measures it against
# the regular period it belongs to, 15 August 2026 to 15 February 2027: actual
# days over (frequency x days in that period). A regular period is exactly one
# half. From two dates alone the convention cannot see the schedule and reads
# whole months, which is not the accrual.
# 30U/360 has the same need: its February rule (the last day of February is
# the 30th) applies only in a schedule that rolls on month end.
ISSUE, FIRST_COUPON, MATURITY = dt.date(2026, 11, 5), dt.date(2027, 2, 15), dt.date(2031, 8, 15)
icma = DayCountFraction.ActActIcma
short_first = icma.year_fraction_with_context(ISSUE, FIRST_COUPON, FIRST_COUPON, hlx.dates.Frequency.SemiAnnual, MATURITY)
regular = icma.year_fraction_with_context(FIRST_COUPON, dt.date(2027, 8, 15), dt.date(2027, 8, 15), hlx.dates.Frequency.SemiAnnual, MATURITY)
notional_start = hlx.dates.add_period(FIRST_COUPON, "-6M")
alone = icma.year_fraction(ISSUE, FIRST_COUPON)
print(f"\nshort first coupon {short_first:.10f} (reference period {notional_start} to {FIRST_COUPON})")
print(f"regular coupon     {regular:.10f};  two dates alone {alone:.10f}")
assert short_first == (FIRST_COUPON - ISSUE).days / (2 * (FIRST_COUPON - notional_start).days)
assert regular == 0.5 and alone != short_first
FEB_END, AUG_END = dt.date(2027, 2, 28), dt.date(2027, 8, 31)
us = DayCountFraction.Thirty360Us
us_alone = us.year_fraction(FEB_END, AUG_END)
us_month_end = us.year_fraction_with_context(FEB_END, AUG_END, AUG_END, hlx.dates.Frequency.SemiAnnual, dt.date(2031, 8, 31), end_of_month=True)
print(f"30U/360 {FEB_END} to {AUG_END}: two dates alone {us_alone:.10f}, month-end schedule {us_month_end:.10f}")
assert us_alone == thirty_360(FEB_END, AUG_END, "30/360") and us_month_end == 0.5

# --- 5. BUS/252 counts on a calendar --------------------------------------------------------
# Brazil's convention: business days in the period over 252. From two dates
# alone it counts the national calendar (BRBD); given a calendar it counts that
# one, so a city's extra closures (São Paulo, BRSP, closes on 24 and 31
# December too) can only make it smaller. Every other convention ignores the
# calendar it is handed.
YE_START, YE_END = dt.date(2026, 12, 1), dt.date(2027, 2, 1)
SAO_PAULO = hlx.Calendar("BRSP")
national = DayCountFraction.Bus252.year_fraction(YE_START, YE_END)
city = DayCountFraction.Bus252.year_fraction_with_calendar(YE_START, YE_END, SAO_PAULO)
print(f"\nBUS/252 {YE_START} to {YE_END}: BRBD {national:.10f}, BRSP {city:.10f}")
assert national == BRAZIL.business_days_between(YE_START, YE_END) / 252
assert city == SAO_PAULO.business_days_between(YE_START, YE_END) / 252 and city <= national
assert DayCountFraction.Act360.year_fraction_with_calendar(START, END, SAO_PAULO) == fractions["ACT/360"]

# --- 6. Naming a day count ------------------------------------------------------------------
# Every slot that takes a day count takes the typed member or its code. A code
# is matched ignoring case, and a spelling that is no code is refused with the
# list of codes that are: "ACT/365" is ambiguous (fixed or actual?) and is
# not accepted for ACT/365.FIXED. A member is not equal to its string;
# compare codes.
print(f"\n'act/360' -> {DayCountFraction('act/360').code()}")
try:
    DayCountFraction("ACT/365")
except ValueError as refused:
    print(f"'ACT/365' -> refused: {refused}")
    assert "ACT/365.FIXED" in str(refused)
else:
    raise AssertionError("an ambiguous code must be refused")
assert DayCountFraction.Act360 != "ACT/360" and DayCountFraction.Act360.code() == "ACT/360"

# --- 7. What the choice is worth on one coupon ----------------------------------------------
# A 50 million USD coupon at 3.80% (made-up terms) over the step 1 period.
# The cash is notional x rate x fraction, so the conventions rank exactly as
# their fractions do; ACT/360 pays most because it counts actual days over a
# short year.
NOTIONAL, RATE = 50e6, 0.038
coupons = {code: NOTIONAL * RATE * fractions[code] for code in ("ACT/360", "ACT/365.FIXED", "30/360", "30E/360.ISDA")}
print()
for code, amount in coupons.items():
    print(f"{code:<14} {amount:>14,.2f}")
assert max(coupons, key=coupons.get) == "ACT/360"
gap = coupons["ACT/360"] - coupons["ACT/365.FIXED"]
assert abs(gap - NOTIONAL * RATE * DAYS * (1 / 360 - 1 / 365)) < 1e-6, "the gap is the denominators' gap"


# --- 8. Counts, date recovery and Canadian references ---------------------------------------
# NASD uses bond basis. Only scheduled US month ends apply the February adjustment.
# Italian treats 28 and 29 February as 30. Simple uses whole months at month end.
left, right = dt.date(2031, 2, 28), dt.date(2031, 3, 31)
for code in ("ACT/364", "ACT/365.25", "ACT/366", "ACT/360.INC", "ACT/365.25.INC", "ACT/366.INC",
             "30/360.ITALIAN", "30/365", "SIMPLE", "NASD", "1/1.INCLUSIVE"):
    basis = DayCountFraction(code)
    print(f"{code} {basis.days_between(left, right)} {basis.year_fraction(left, right):.10f}")
assert DayCountFraction.Act364.year_fraction_to_date(left, 31 / 364) == right
# Canadian accrual needs the regular coupon reference even for a short first coupon.
canadian = DayCountFraction.canadian_year_fraction(left, right, "2031-01-01", "2031-07-01")
print(f"ACT/365.CANADIAN {canadian:.10f}")
