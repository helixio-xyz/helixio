"""The 1/1 day count: one per period whatever its length, as FpML's `1/1`
accrues."""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def test_one_per_period():
    one = hlx.dates.DayCountFraction("1/1")
    assert one == hlx.dates.DayCountFraction.OnePerPeriod
    assert one.year_fraction(D(2026, 1, 1), D(2036, 1, 1)) == 1.0
    assert one.year_fraction(D(2026, 1, 1), D(2026, 1, 1)) == 0.0


def test_a_zero_coupon_period_accrues_its_rate_once():
    coupon = hlx.legs.fixed_rate_coupon(
        "EUR", D(2026, 1, 1), D(2031, 1, 1), D(2031, 1, 1), notional=1e6, fixed_rate=0.10, day_count="1/1"
    )
    assert coupon.amount() == pytest.approx(1e5, rel=1e-15)
