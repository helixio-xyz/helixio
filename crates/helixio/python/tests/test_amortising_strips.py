"""A strip's `notional` as a ladder, one per period: an amortising leg
generated from a schedule."""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
LADDER = [100.0, 75.0, 50.0, 25.0]


def schedule():
    sch = hlx.dates.schedule(D(2026, 1, 6), D(2028, 1, 6), "6M", hlx.Calendar("EUTA"))
    return sch, sch.payment_dates(0, hlx.Calendar("EUTA"))


def test_an_amortising_fixed_strip_carries_each_notional():
    sch, pays = schedule()
    ladder = hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=LADDER, fixed_rate=0.04, day_count="ACT/360")
    flat = hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=100.0, fixed_rate=0.04, day_count="ACT/360")
    assert [c.notional() for c in ladder] == LADDER
    for a, f, n in zip(ladder, flat, LADDER):
        assert math.isclose(a.amount(), f.amount() * n / 100.0, rel_tol=1e-15)


def test_the_floating_strips_take_a_ladder():
    sch, pays = schedule()
    ibor = hlx.legs.ibor_coupons(sch, pays, "EUR", notional=LADDER, index="EUR-EURIBOR-6M", day_count="ACT/360")
    on = hlx.legs.overnight_coupons(
        sch, pays, "EUR", notional=LADDER, index="EUR-ESTR", day_count="ACT/360",
        calendar="EUTA", index_day_count="ACT/360",
    )
    assert [c.notional() for c in ibor] == LADDER
    assert [c.notional() for c in on] == LADDER


def test_a_ladder_that_does_not_cover_the_schedule_is_refused():
    sch, pays = schedule()
    with pytest.raises(ValueError, match="4 periods and 3 notionals"):
        hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=LADDER[:3], fixed_rate=0.04, day_count="ACT/360")
    with pytest.raises(ValueError, match="finite"):
        hlx.legs.fixed_rate_coupons(sch, pays, "EUR", notional=[100.0, math.nan, 50.0, 25.0], fixed_rate=0.04, day_count="ACT/360")
