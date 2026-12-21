"""Joint calendars under either rule."""

import datetime

import pytest

import helixio as hlx
from helixio.dates import JointCalendarRule

D = datetime.date
GB_HOLIDAY_US_OPEN = D(2026, 8, 31)  # the UK summer bank holiday
US_HOLIDAY_GB_OPEN = D(2026, 7, 3)  # Independence Day observed, a Friday


def test_joining_holidays_is_the_comma_and_joining_business_days_is_its_dual():
    gb, us = hlx.Calendar("GBLO"), hlx.Calendar("USNY")
    holidays = hlx.Calendar.join([gb, us])
    comma = hlx.Calendar("GBLO,USNY")
    either_open = hlx.Calendar.join([gb, us], JointCalendarRule.JoinBusinessDays)
    for day in (GB_HOLIDAY_US_OPEN, US_HOLIDAY_GB_OPEN):
        assert not holidays.is_business_day(day)
        assert holidays.is_business_day(day) == comma.is_business_day(day)
        assert either_open.is_business_day(day)
    # A weekend is closed under both rules.
    assert not either_open.is_business_day(D(2026, 8, 29))
    assert repr(either_open) == 'Calendar("join_business_days(GBLO, USNY)")'
    assert hlx.Calendar.join([gb, us], "join_business_days").is_business_day(GB_HOLIDAY_US_OPEN)


def test_a_join_needs_two_members_and_a_known_rule():
    with pytest.raises(ValueError, match="at least two"):
        hlx.Calendar.join([hlx.Calendar("GBLO")])
    with pytest.raises(ValueError, match="joint calendar rule"):
        hlx.Calendar.join([hlx.Calendar("GBLO"), hlx.Calendar("USNY")], "join_everything")
