"""Tel Aviv settlement holidays by rule, for the years the first source does
not list.

The first source lists Tel Aviv's holidays through 2050 and the second source
lacks the exchange's eve closures, so from 2051 the table is generated here
from the Hebrew calendar: the fixed-arithmetic calendar of Dershowitz and
Reingold, *Calendrical Calculations*, with the holidays the first source lists
and the day offsets it applies to them. Reproducing the first source's own
2000-2050 list from these rules is the check (`python3 hebrew.py` runs it
against the shipped table).

Two dates the first source lists are not what the rules give, and are left
as listed: its 2001 New Year entries, and its 2038 Independence Day, which it
leaves on the Monday where its own 2004 and 2011 entries (and the state) move
a Monday 5 Iyar to the Tuesday.

Pure Python; no third-party package.
"""

from __future__ import annotations

import datetime
import re
import sys
from pathlib import Path

# Rata Die of the Hebrew epoch (Julian 7 October 3761 BCE). Python's
# `date.toordinal()` uses the same Rata Die fixed-day numbering.
HEBREW_EPOCH = -1373427

TISHREI, NISAN, IYAR, SIVAN, AV, ADAR, ADAR_II = 7, 1, 2, 3, 5, 12, 13


def is_leap_year(year: int) -> bool:
    return (7 * year + 1) % 19 < 7


def _elapsed_days(year: int) -> int:
    months_elapsed = (235 * year - 234) // 19
    parts_elapsed = 12084 + 13753 * months_elapsed
    day = months_elapsed * 29 + parts_elapsed // 25920
    if (3 * (day + 1)) % 7 < 3:
        day += 1
    return day


def _new_year_delay(year: int) -> int:
    ny0 = _elapsed_days(year - 1)
    ny1 = _elapsed_days(year)
    ny2 = _elapsed_days(year + 1)
    if ny2 - ny1 == 356:
        return 2
    if ny1 - ny0 == 382:
        return 1
    return 0


def new_year(year: int) -> int:
    """Rata Die of 1 Tishrei of the Hebrew `year`."""
    return HEBREW_EPOCH + _elapsed_days(year) + _new_year_delay(year)


def _days_in_year(year: int) -> int:
    return new_year(year + 1) - new_year(year)


def _last_month(year: int) -> int:
    return ADAR_II if is_leap_year(year) else ADAR


def _days_in_month(year: int, month: int) -> int:
    long_marheshvan = _days_in_year(year) in (355, 385)
    short_kislev = _days_in_year(year) in (353, 383)
    if (
        month in (2, 4, 6, 10, 13)
        or (month == 12 and not is_leap_year(year))
        or (month == 8 and not long_marheshvan)
        or (month == 9 and short_kislev)
    ):
        return 29
    return 30


def to_date(year: int, month: int, day: int) -> datetime.date:
    """The Gregorian date of a Hebrew date; months count from Nisan = 1."""
    days = new_year(year) + day - 1
    if month < TISHREI:
        for m in range(TISHREI, _last_month(year) + 1):
            days += _days_in_month(year, m)
        for m in range(1, month):
            days += _days_in_month(year, m)
    else:
        for m in range(TISHREI, month):
            days += _days_in_month(year, m)
    return datetime.date.fromordinal(days)


# ─── the exchange's closures ─────────────────────────────────────────────────


def purim(g: int) -> datetime.date:
    """14 Adar, Adar II in a leap year, of the Hebrew year ending in `g`."""
    y = g + 3760
    return to_date(y, _last_month(y), 14)


def passover(g: int) -> datetime.date:
    return to_date(g + 3760, NISAN, 15)


def independence_day(g: int) -> datetime.date:
    """5 Iyar, moved off the weekend as the state does: a Friday or Saturday
    falls back to the Thursday before, a Monday forward to the Tuesday."""
    d = to_date(g + 3760, IYAR, 5)
    weekday = d.weekday()  # Mon=0
    if weekday == 4:
        return d - datetime.timedelta(days=1)
    if weekday == 5:
        return d - datetime.timedelta(days=2)
    if weekday == 0:
        return d + datetime.timedelta(days=1)
    return d


def shavuot(g: int) -> datetime.date:
    return to_date(g + 3760, SIVAN, 6)


def fast_of_av(g: int) -> datetime.date:
    """9 Av, or the Sunday after when it falls on the Sabbath."""
    d = to_date(g + 3760, AV, 9)
    return d + datetime.timedelta(days=1) if d.weekday() == 5 else d


def rosh_hashanah(g: int) -> datetime.date:
    return to_date(g + 3761, TISHREI, 1)


def closures(g: int) -> set[datetime.date]:
    """Every calendar day the exchange closes in Gregorian year `g` under the
    rules in force from 2026, weekends included; the caller drops those."""
    day = datetime.timedelta(days=1)
    pass1 = passover(g)
    indep = independence_day(g)
    ny = rosh_hashanah(g)
    yom_kippur = ny + 9 * day
    sukkot = yom_kippur + 5 * day
    simchat_torah = sukkot + 7 * day
    return {
        purim(g),
        pass1,
        pass1 + 5 * day,  # eve of Passover VII
        pass1 + 6 * day,  # Passover VII
        indep - day,  # Memorial Day
        indep,
        shavuot(g),
        fast_of_av(g),
        ny,
        ny + day,
        yom_kippur - day,
        yom_kippur,
        sukkot - day,
        sukkot,
        simchat_torah - day,
        simchat_torah,
    }


def tel_aviv_by_rule(first_year: int, last_year: int, weekmask: list[bool]) -> list[str]:
    """Sorted ISO dates of every weekday closure from `first_year` through
    `last_year`, `weekmask` naming the weekend (Mon=0)."""
    out: set[str] = set()
    for g in range(first_year, last_year + 1):
        for d in closures(g):
            if d.year == g and not weekmask[d.weekday()]:
                out.add(d.isoformat())
    return sorted(out)


def extend_tel_aviv(dates: list[str], weekmask: list[bool], last_year: int) -> list[str]:
    """`dates` — the first source's list — continued by rule from the year
    after its last through `last_year`."""
    listed_through = int(dates[-1][:4])
    return dates + tel_aviv_by_rule(listed_through + 1, last_year, weekmask)


# The first source's entries the rules do not reproduce; see the module doc.
KNOWN_DIFFERENCES = {2001, 2038}


def _check_against_shipped_table(path: Path) -> None:
    """The rules reproduce the first source's own 2000-2050 list, Fridays
    aside (closed until 2026, listed as holidays under the shipped mask), but
    for the two known differences."""
    day = datetime.timedelta(days=1)
    text = path.read_text()
    # Rust stores dates as YYYYMMDD integers. Parse only the HOLIDAYS array.
    rows = text.split("pub const HOLIDAYS: &[u32] = &[", 1)[1].split("];", 1)[0]
    shipped = {datetime.date.fromisoformat(raw) for raw in re.findall(r"\b[0-9]{8}\b", rows)}
    failed = False
    for g in range(2000, 2051):
        closed = closures(g)
        if g <= 2020:  # eve closures the exchange dropped
            closed |= {passover(g) - day, shavuot(g) - day}
        if g <= 2019:
            closed |= {rosh_hashanah(g) - day}
        ruled = {d for d in closed if d.year == g and d.weekday() < 4}
        listed = {d for d in shipped if d.year == g and d.weekday() < 4}
        if ruled != listed and g not in KNOWN_DIFFERENCES:
            failed = True
            print(f"{g}: only shipped {sorted(listed - ruled)}, only by rule {sorted(ruled - listed)}")
    if failed:
        sys.exit(1)
    print("ok: the rules reproduce the shipped 2000-2050 list")


if __name__ == "__main__":
    here = Path(__file__).resolve().parents[2]
    _check_against_shipped_table(here / "crates/helixrs/src/statics/calendars/data/ilta.rs")
