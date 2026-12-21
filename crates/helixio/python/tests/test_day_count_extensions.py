"""Synthetic calendar boundaries with independently computed accruals."""
import datetime as dt

import pytest
from helixio.dates import DayCountFraction as DC


@pytest.mark.parametrize("dc", [DC.ActActAfb, DC.ActActIsda])
def test_signed_actual_actual(dc):
    a, b = "2032-02-27", "2032-03-02"
    assert dc.year_fraction(a, a) == 0
    assert dc.year_fraction(a, b) == 4 / 366
    assert dc.year_fraction(b, a) == -4 / 366
    expected = 3 / 365 if dc == DC.ActActAfb else 1 / 365 + 2 / 366
    assert dc.year_fraction("2032-01-03", "2031-12-31") == -expected


def test_day_count_members():
    assert len(DC.members()) == 22
    for dc in DC.members():
        assert DC(dc.code()) == dc
    assert DC("nasd").code() == "30/360"
    a, b = "2031-02-28", "2031-03-31"
    assert DC("NASD").days_between(a, b) == DC.Simple.days_between(a, b) == 33
    assert DC.Simple.year_fraction(a, b) == 1 / 12
    assert DC.Thirty360Italian.days_between(a, b) == 30
    assert DC.Thirty365.year_fraction(a, b) == 32 / 365
    assert DC.Thirty360Us.days_between_with_context(a, b, b, "1M", b, True) == 30
    assert DC.OneInclusive.days_between(a, a) == 1
    assert DC.OnePerPeriod.days_between(a, a) == 0
    assert DC.Nl365.days_between("2032-03-01", "2032-02-28") == -1


def test_calendar_and_recovery():
    import helixio as hlx

    a, b = "2032-03-01", "2032-03-02"
    cal = hlx.Calendar("BRBD").amended(closing=[a])
    assert DC.Bus252.days_between_with_calendar(a, "2032-02-29", hlx.Calendar("BRBD")) == -1
    assert DC.Bus252.days_between_with_calendar(a, b, cal) == 0
    assert DC.Bus252.days_between_with_calendar(a, b, hlx.Calendar("BRBD")) == 1
    assert DC.Bus252.year_fraction_to_date(a, 0, calendar=cal) == dt.date.fromisoformat(a)
    assert DC.Act364.year_fraction_to_date(a, -2 / 364) == dt.date(2032, 2, 28)
    assert DC.ActActIcma.year_fraction_to_date(
        a, 31 / 366, period_end="2032-07-01", frequency="6M",
        schedule_end="2034-07-01", reference_days=183,
    ) == dt.date(2032, 4, 1)
    for target in (float("nan"), float("inf"), 1e50):
        with pytest.raises(ValueError):
            DC.Act364.year_fraction_to_date(a, target)
    with pytest.raises(ValueError):
        DC.OneInclusive.year_fraction_to_date(a, 0)
    with pytest.raises(ValueError):
        DC.ActActIcma.year_fraction_to_date(a, 0, period_end=b)


@pytest.mark.parametrize("dc,k", [(DC.Act360Inclusive, 360), (DC.Act36525Inclusive, 365.25), (DC.Act366Inclusive, 366)])
def test_signed_inclusion(dc, k):
    a = dt.date(2032, 2, 29)
    for n in (-1, 0, 1):
        b = a + dt.timedelta(days=n)
        assert dc.days_between(a, b) == n + 1
        assert dc.year_fraction(a, b) == (n + 1) / k


def test_canadian_coupon_amounts():
    a, b, c, d = "2031-07-01", "2032-01-01", "2032-02-01", "2032-07-01"
    assert DC.canadian_year_fraction(a, a) == 0
    for args in [(), (a,), (b, a), (a, "2031-07-04"), (a, "2033-01-01")]:
        with pytest.raises(ValueError):
            DC.canadian_year_fraction(a, b, *args)
    with pytest.raises(ValueError):
        DC.canadian_accruals([a, b, c], [a], [b])
    assert [730 * f for f in DC.canadian_accruals([a, b, c], [a, b], [b, d])] == [365, 62]
