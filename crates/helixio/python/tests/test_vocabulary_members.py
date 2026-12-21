"""A vocabulary class lists its members, builds one from a spelling, and a
parameter taking it refuses any other type by naming the class and the string."""

import datetime

import pytest

import helixio as hlx


def test_business_day_conventions_list_in_declaration_order():
    members = hlx.dates.BusinessDayConvention.members()
    assert len(members) == 7
    assert members[0] == hlx.dates.BusinessDayConvention.Following
    assert all(hlx.dates.BusinessDayConvention.parse(m.code()) == m for m in members)


def test_a_misspelling_is_refused_with_the_list():
    with pytest.raises(ValueError, match="SemiAnnual"):
        hlx.dates.Frequency.parse("Fortnightly")


def test_a_wrong_type_names_the_class_and_the_string():
    with pytest.raises(ValueError, match="BusinessDayConvention.*string"):
        hlx.dates.schedule(
            datetime.date(2026, 1, 15),
            datetime.date(2027, 1, 15),
            "6M",
            hlx.Calendar("USNY"),
            business_day_convention=3,
        )
