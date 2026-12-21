"""Schedules: the accrual grid every coupon sits on, in ten steps.

What it is
    The dates a trade accrues and pays on are not typed in by hand: they are
    generated from a handful of terms on the confirmation (effective date,
    termination date, frequency, calendar, business-day convention, roll, stub
    and end-of-month rule). This example varies one term at a time and checks
    each grid against the rule the term names, then turns to the dates a market
    names rather than counts: IMM dates, CDS dates and central-bank meetings.

Convention
    A schedule is generated from unadjusted anchors and only then adjusted to
    business days, so a holiday moves one date, never the grid. Generated
    backward (the swap-market default), the termination is the seed and any
    odd period falls at the front; generated forward, the effective date is
    the seed and the odd period falls at the back. Payment follows accrual by a
    lag, and a policy decision takes effect by its bank's own rule.

What it shows
    1. a regular grid is the termination stepped back whole periods, adjusted;
    2. a term that is not whole periods leaves a stub, short or long, front or back;
    3. a confirmation can state where the regular periods start and end;
    4. the end-of-month rule keeps a month-end grid on month ends;
    5. IMM dates, the futures that settle on them, and a grid rolled onto them;
    6. a period pays a lag after it ends;
    7. a CDS grid steps on the twentieth of the IMM months;
    8. dates stated on a confirmation are taken as they are;
    9. central-bank meetings: when a decision is taken and when it takes effect;
    10. pinning a meeting schedule of your own so a quote past the seed marks.

Market
    `MARKET_DATE` (the 2 November 2026 close), `USD_SOFR_CLOSE` and
    `USD_SOFR_LADDER` from the shared `market` module. Every trade date and term
    below is made up for illustration; the provisional 2028 Fed decision in
    step 10 is a desk assumption, not a published date.

Run (from examples/python)
    python -m foundations.schedules
    cargo run -p helixio-examples --example foundations-schedules
"""

from datetime import date, timedelta

import helixio as hlx
from market import MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_LADDER

dates = hlx.dates
NEW_YORK = hlx.Calendar("USNY")


def show(label, boundaries):
    print(f"{label:<15} " + " ".join(d.isoformat() for d in boundaries))


def lengths(grid):
    return [(end - start).days for start, end in grid.periods()]


# --- 1. A regular grid -------------------------------------------------------
# A three-year quarterly swap starting at spot, Wednesday 4 November 2026 (two
# New York business days after the close). Generated backward, every boundary
# is the termination date stepped back a whole number of quarters, and only
# then rolled to a business day under modified following: roll forward, unless
# that crosses into the next month, then roll back. Measuring every date from
# one anchor (rather than chaining quarter on quarter) is what keeps a 31st
# from decaying to a 28th after one February.
EFFECTIVE = date(2026, 11, 4)
TERMINATION = date(2029, 11, 4)
grid = dates.schedule(
    EFFECTIVE, TERMINATION, dates.Frequency.Quarterly, NEW_YORK, dates.BusinessDayConvention.ModifiedFollowing
)
boundaries = grid.dates()
show("quarterly", boundaries)
print(f"{len(grid)} boundaries delimit {len(grid.periods())} periods")
assert len(grid.periods()) == len(grid) - 1 == 4 * (TERMINATION.year - EFFECTIVE.year)
for k, boundary in enumerate(reversed(boundaries)):
    assert boundary == NEW_YORK.adjust(dates.add_period(TERMINATION, f"{-3 * k}M"), "ModFollowing")
# The spelled tenor and convention name the same grid as the typed members.
assert dates.schedule(EFFECTIVE, TERMINATION, hlx.dates.Frequency.Quarterly, NEW_YORK, hlx.dates.BusinessDayConvention.ModifiedFollowing).dates() == boundaries

# --- 2. Stubs, short and long, front and back ----------------------------------
# A semiannual trade to 20 August 2029 is five whole half-years plus three and
# a half months. The odd piece is a stub, and the confirmation says where it
# goes: short at the front (the swap default), absorbed into a long first
# period, or the same at the back. A long stub swallows the short one, so it
# leaves one period fewer.
STUB_END = date(2029, 8, 20)
stubbed = {}
for stub in ("ShortInitial", "LongInitial", "ShortFinal", "LongFinal"):
    stubbed[stub] = dates.schedule(EFFECTIVE, STUB_END, hlx.dates.Frequency.SemiAnnual, NEW_YORK, hlx.dates.BusinessDayConvention.ModifiedFollowing, hlx.dates.RollConvention.Unadjusted, stub)
    show(stub, stubbed[stub].dates())
assert len(stubbed["LongInitial"].periods()) == len(stubbed["ShortInitial"].periods()) - 1
assert len(stubbed["LongFinal"].periods()) == len(stubbed["ShortFinal"].periods()) - 1
short_front, long_front = lengths(stubbed["ShortInitial"]), lengths(stubbed["LongInitial"])
short_back, long_back = lengths(stubbed["ShortFinal"]), lengths(stubbed["LongFinal"])
assert short_front[0] < short_front[1] and long_front[0] > long_front[1]
assert short_back[-1] < short_back[-2] and long_back[-1] > long_back[-2]

# --- 3. Stated stub dates -----------------------------------------------------
# A confirmation can name the first regular period start and the last regular
# period end outright. The regular periods run between the two, a front stub
# runs from the effective date and a back stub to the termination: a double
# stub. A stated date outside the term is a booking error and is refused.
FIRST_REGULAR = date(2027, 1, 15)
LAST_REGULAR = date(2029, 1, 15)
DOUBLE_END = date(2029, 3, 4)
double = dates.schedule(
    EFFECTIVE,
    DOUBLE_END,
    hlx.dates.Frequency.SemiAnnual,
    NEW_YORK,
    hlx.dates.BusinessDayConvention.ModifiedFollowing,
    first_regular_start=FIRST_REGULAR,
    last_regular_end=LAST_REGULAR,
)
show("double stub", double.dates())
unadjusted = [EFFECTIVE, *(dates.add_period(LAST_REGULAR, f"{-6 * k}M") for k in (4, 3, 2, 1, 0)), DOUBLE_END]
assert unadjusted[1] == FIRST_REGULAR
assert double.dates() == [NEW_YORK.adjust(day, "ModFollowing") for day in unadjusted]
try:
    dates.schedule(EFFECTIVE, DOUBLE_END, hlx.dates.Frequency.SemiAnnual, NEW_YORK, first_regular_start=date(2026, 10, 15))
except ValueError as refused:
    print("a first regular start before the effective date:", refused)
else:
    raise AssertionError("a stated stub date outside the term must be refused")

# --- 4. The end-of-month rule ---------------------------------------------------
# A trade from 30 November 2026 to 30 November 2028 is seeded on a month end.
# With the end-of-month flag every interior boundary goes to its month's last
# calendar day before adjustment (31 August, 29 February); without it the day of
# the month is kept, so the grid sits on the 30th, a day short of a 31-day
# month end. Bond and deposit conventions set the flag; it changes accruals.
EOM_START = date(2026, 11, 30)
EOM_END = date(2028, 11, 30)
with_flag = dates.schedule(EOM_START, EOM_END, hlx.dates.Frequency.Quarterly, NEW_YORK, hlx.dates.BusinessDayConvention.ModifiedFollowing, hlx.dates.RollConvention.Unadjusted, hlx.dates.StubPeriodType.ShortInitial, True)
without_flag = dates.schedule(EOM_START, EOM_END, hlx.dates.Frequency.Quarterly, NEW_YORK, hlx.dates.BusinessDayConvention.ModifiedFollowing, hlx.dates.RollConvention.Unadjusted, hlx.dates.StubPeriodType.ShortInitial, False)
show("end of month", with_flag.dates())
show("day kept", without_flag.dates())
for boundary in with_flag.dates()[1:-1]:
    assert boundary == NEW_YORK.adjust(dates.last_day_of_month(boundary), "ModFollowing")
assert with_flag.dates() != without_flag.dates()
assert len(with_flag) == len(without_flag)

# --- 5. IMM dates and the futures that roll on them --------------------------
# An IMM date is the third Wednesday of March, June, September or December.
# A three-month SOFR future references the quarter from its delivery month's
# IMM date to the next one, and stops trading before that quarter ends. An
# IMM-dated swap (the shape a futures strip hedges) rolls every interior
# boundary onto those Wednesdays; with no roll the start's day is kept and the
# grid drifts off them.
next_imm = dates.next_imm_date(MARKET_DATE)
sr3 = hlx.templates.get("USD-SOFR-3M-FUT")
start, end = sr3.reference_period(next_imm.year, next_imm.month)
last_trade = sr3.last_trading_day(next_imm.year, next_imm.month)
print(f"next IMM date {next_imm}; SOFR future references {start} to {end}, last trades {last_trade}")
assert next_imm == dates.nth_weekday(3, hlx.dates.DayOfWeek.Wednesday, next_imm.year, next_imm.month)
assert (start, end) == (next_imm, dates.next_imm_date(next_imm))
assert last_trade < end
IMM_END = dates.nth_weekday(3, hlx.dates.DayOfWeek.Wednesday, next_imm.year + 1, next_imm.month)
imm_grid = dates.schedule(next_imm, IMM_END, hlx.dates.Frequency.Quarterly, NEW_YORK, hlx.dates.BusinessDayConvention.ModifiedFollowing, dates.RollConvention.Imm, hlx.dates.StubPeriodType.ShortFinal)
day_kept = dates.schedule(next_imm, IMM_END, hlx.dates.Frequency.Quarterly, NEW_YORK, hlx.dates.BusinessDayConvention.ModifiedFollowing, hlx.dates.RollConvention.Unadjusted, hlx.dates.StubPeriodType.ShortFinal)
show("IMM roll", imm_grid.dates())
show("no roll", day_kept.dates())
assert all(dates.is_imm_date(boundary) for boundary in imm_grid.dates())
assert not all(dates.is_imm_date(boundary) for boundary in day_kept.dates())

# --- 6. A period pays a lag after it ends -------------------------------------
# An overnight-indexed coupon is only known once the period's last print is
# published, the next business morning, so the market pays it two business
# days after the accrual end. Accrual and payment are two different dates;
# discounting uses the payment date.
paid = grid.payment_dates(2, NEW_YORK)
for (_, accrual_end), pays in list(zip(grid.periods(), paid))[:3]:
    print(f"accrual ends {accrual_end}, pays {pays}")
assert len(paid) == len(grid.periods())
for (_, accrual_end), pays in zip(grid.periods(), paid):
    assert pays == NEW_YORK.add_business_days(accrual_end, 2) and pays > accrual_end

# --- 7. The CDS grid -----------------------------------------------------------
# A standard CDS accrues from the CDS date on or before the trade date and
# steps quarterly on the twentieth of March, June, September and December,
# each rolled under following; the maturity itself is not rolled. A 5Y trade
# struck at the close matures on the standard date, 20 December.
MATURITY = dates.cds_standard_maturity(MARKET_DATE, "5Y")
cds_grid = dates.schedule(
    MARKET_DATE,
    MATURITY,
    hlx.dates.Frequency.Quarterly,
    NEW_YORK,
    hlx.dates.BusinessDayConvention.Following,
    stub=hlx.dates.StubPeriodType.ShortFinal,
    terminal_business_day_convention=hlx.dates.BusinessDayConvention.Unadjusted,
    date_generation=hlx.dates.DateGenerationRule.Cds,
)
cds_dates = cds_grid.dates()
show("CDS grid", cds_dates[:4] + cds_dates[-2:])
on_or_before = dates.prior_cds_imm_date(MARKET_DATE + timedelta(days=1))
assert cds_dates[0] == NEW_YORK.adjust(on_or_before, "Following")
assert cds_dates[-1] == MATURITY and MATURITY.day == 20 and MATURITY.month in (6, 12)
for boundary in cds_dates[1:-1]:
    assert boundary.month in (3, 6, 9, 12)
    assert boundary == NEW_YORK.adjust(date(boundary.year, boundary.month, 20), "Following")

# --- 8. Dates stated on a confirmation --------------------------------------
# Dates read off a legacy confirmation are stated, not generated: no calendar,
# roll or adjustment touches them, even a Saturday. A list that does not
# ascend is not a schedule and is refused.
STATED = [date(2026, 11, 16), date(2027, 5, 15), date(2027, 11, 15)]
stated = dates.Schedule.from_dates(STATED)
show("stated", stated.dates())
assert stated.dates() == STATED and STATED[1].weekday() == 5
assert NEW_YORK.adjust(STATED[1], "Following") != STATED[1]
try:
    dates.Schedule.from_dates(list(reversed(STATED)))
except ValueError as refused:
    print("descending dates:", refused)
else:
    raise AssertionError("descending dates must be refused")

# --- 9. Central-bank meetings ------------------------------------------------
# A policy rate changes on the day a decision takes effect, by the bank's own
# rule: the Fed the next New York business day, the ECB the following
# Wednesday, the Bank of England the decision day itself. A meeting-dated OIS
# accrues between two effective dates, which is how a curve's short end steps
# exactly where the market expects the rate to move.
for bank in ("FED", "ECB", "BOE"):
    seeded = dates.MeetingSchedule.seeded(bank)
    decisions, effective = seeded.decisions(), seeded.effective_dates()
    print(f"{bank}  {len(decisions)} decisions, {decisions[0]} to {decisions[-1]}")
    assert len(decisions) == len(effective)
    for decided, takes_effect in zip(decisions, effective):
        if bank == "FED":
            assert takes_effect == NEW_YORK.adjust(decided + timedelta(days=1), "Following")
        elif bank == "ECB":
            assert takes_effect.weekday() == 2 and 0 < (takes_effect - decided).days <= 7
        else:
            assert takes_effect == decided
fed = dates.MeetingSchedule.seeded(hlx.dates.CentralBank.Fed)
HORIZON = date(2027, 6, 30)
knots = dates.meeting_dates(hlx.dates.CentralBank.Fed, MARKET_DATE, HORIZON)
print("Fed effective dates to the horizon:", ", ".join(d.isoformat() for d in knots))
assert knots == [d for d in fed.effective_dates() if MARKET_DATE <= d <= HORIZON]

# --- 10. Pinning a meeting schedule of your own -------------------------------
# The shared USD ladder quotes the 9 December 2026 meeting, whose window is
# closed by the next decision, so it marks one pillar like every other quote.
# A quote on the last seeded decision has no later decision to close its
# window and is refused, naming it. Pinning a provisional decision after the
# seed (the desk's assumption) closes the window, and the same sheet marks.
ladder = hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", USD_SOFR_LADDER)
quotes = sum(len(rows) for rows in USD_SOFR_LADDER.values())
assert ladder.curve("discount(USD)").parameter_count() == quotes, "one pillar per quote"
last = fed.decisions()[-1]
sheet = {"USD-SOFR-MeetingOIS": {last.isoformat(): 0.0352}, **USD_SOFR_CLOSE}
try:
    hlx.MarketContext(MARKET_DATE).with_recipe_quotes("USD", sheet)
except ValueError as refused:
    print("a quote on the last seeded decision:", refused)
    assert last.isoformat() in str(refused)
else:
    raise AssertionError("a meeting window with no closing decision must be refused")
PROVISIONAL = date(2028, 3, 15)
extended = dates.MeetingSchedule(hlx.dates.CentralBank.Fed, [*fed.decisions(), PROVISIONAL])
pinned = hlx.MarketContext(MARKET_DATE).with_meetings(extended).with_recipe_quotes("USD", sheet)
pillars = pinned.curve("discount(USD)").parameter_count()
print(f"with a provisional {PROVISIONAL} decision pinned: {pillars} pillars")
# The policy segment comes before the swaps, so the swaps maturing inside the
# meeting's window, which now runs to the provisional decision, give way to it.
dropped = pinned.dropped_quotes().to_dict()
print("swaps inside the meeting's window, dropped:", dropped["locator"])
assert set(dropped["template"]) == {"USD-SOFR-OIS"} and dropped["locator"] == ["1M", "3M", "6M", "1Y"]
assert pillars == 1 + len(USD_SOFR_CLOSE["USD-SOFR-OIS"]) - len(dropped["locator"])
assert extended.effective_dates()[-1] == NEW_YORK.adjust(PROVISIONAL + timedelta(days=1), "Following")
