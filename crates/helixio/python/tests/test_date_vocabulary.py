"""Compound tenors, `1Y3M`, and the IMM date of a month."""

import datetime

import pytest

import helixio as hlx


def test_a_compound_tenor_steps_as_its_months():
    start = datetime.date(2026, 1, 15)
    assert hlx.dates.add_period(start, "1Y3M") == hlx.dates.add_period(start, "15M")
    with pytest.raises(ValueError):
        hlx.dates.add_period(start, "1M2D")



def test_an_imm_date_is_named_by_month_and_year():
    assert hlx.dates.imm_date(2027, 9) == datetime.date(2027, 9, 15)
    assert hlx.dates.imm_date(2027, 2, "Monthly") == datetime.date(2027, 2, 17)
    with pytest.raises(ValueError, match="IMM"):
        hlx.dates.imm_date(2027, 2)
    with pytest.raises(TypeError):
        hlx.dates.imm_date(2027, 9, day="ThirdWednesday")


def test_a_date_vocabulary_takes_its_class_or_its_string():
    """One spelling per concept: the member and the string reach the same core
    value, so the two calls are equal."""
    D = datetime.date
    cal = hlx.Calendar("USNY")
    by_string = hlx.dates.schedule(D(2026, 1, 15), D(2028, 1, 15), "6M", cal, date_generation="Backward")
    by_member = hlx.dates.schedule(
        D(2026, 1, 15), D(2028, 1, 15), "6M", cal, date_generation=hlx.dates.DateGenerationRule.Backward
    )
    assert by_string.dates() == by_member.dates()
    assert hlx.dates.imm_date(2028, 5, hlx.dates.ImmCycle.Monthly) == hlx.dates.imm_date(2028, 5, "Monthly")
    assert hlx.dates.next_weekday(D(2026, 1, 15), hlx.dates.DayOfWeek.Wednesday) == hlx.dates.next_weekday(
        D(2026, 1, 15), "Wednesday"
    )
    assert hlx.dates.is_imm_date(D(2022, 3, 16), hlx.dates.ImmCycle.Quarterly)
    assert hlx.dates.ImmCycle.Quarterly.code() == "quarterly"


def test_a_date_is_a_date_or_its_iso_spelling():
    """Every dated argument takes a `datetime.date` or `"YYYY-MM-DD"`, and the
    two spellings of one day build the same thing, whichever verb takes it —
    a single date, an optional one, a list, or dated pairs."""
    import datetime

    import pytest

    import helixio as hlx

    day = datetime.date(2026, 9, 25)
    sofr = hlx.templates.get("USD-SOFR-OIS")
    for verb in (
        lambda d: hlx.MarketContext(d),
        lambda d: sofr.swap(d),
        lambda d: sofr.spot_date(d),
        lambda d: hlx.Calendar("USNY").is_business_day(d),
        lambda d: sofr.vanilla_swap(d, "5Y", fixed_rate=0.04, notional=1e6, side="receiver").contract_dates(),
    ):
        assert repr(verb(day)) == repr(verb(day.isoformat()))
    assert hlx.MarketContext(datetime.datetime(2026, 9, 25, 17, 0)).as_of() == day
    pillars = [(datetime.date(2027, 9, 25), 0.96), (datetime.date(2031, 9, 25), 0.82)]
    spelled = [(d.isoformat(), v) for d, v in pillars]
    curve = hlx.curves.DiscountCurve(day, pillars)
    assert hlx.curves.DiscountCurve("2026-09-25", spelled).discount("2029-03-01") == curve.discount(
        datetime.date(2029, 3, 1)
    )
    assert hlx.MarketContext(day).on("2026-09-28").as_of() == datetime.date(2026, 9, 28)
    prints = hlx.MarketContext(day).with_fixings([("USD-SOFR", "2026-09-24", 0.043)])
    assert prints.fixing("USD-SOFR", "2026-09-24") == prints.fixing("USD-SOFR", datetime.date(2026, 9, 24))
    with pytest.raises(ValueError, match='"2026-13-01" is not a date .*write it as YYYY-MM-DD'):
        hlx.MarketContext("2026-13-01")
    with pytest.raises(ValueError, match='"25/09/2026" is not a date'):
        sofr.swap("25/09/2026")
    with pytest.raises(TypeError, match="a date is a datetime.date or its spelling") as exc:
        hlx.MarketContext(20260925)
    assert "while processing 'as_of'" in exc.value.__notes__
