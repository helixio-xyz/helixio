"""`DiscountCurve.with_zero_spread`:
a flat continuous spread on a stated day count over any curve."""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
TODAY = D(2024, 5, 15)


def test_a_zero_spread_scales_every_discount_factor():
    base = hlx.curves.DiscountCurve(TODAY, [(D(2026, 5, 15), 0.93), (D(2034, 5, 15), 0.70)])
    spread = base.with_zero_spread(0.01, "ACT/360")
    for at in (D(2025, 5, 10), D(2027, 1, 1), D(2033, 6, 30)):
        tau = (at - TODAY).days / 360.0
        assert math.isclose(spread.discount(at), base.discount(at) * math.exp(-0.01 * tau),
                            rel_tol=1e-15)
    assert spread.discount(TODAY) == 1.0


def test_a_zero_spread_must_be_finite():
    with pytest.raises(ValueError):
        hlx.curves.DiscountCurve.flat(TODAY, 0.03, "ACT/365.FIXED").with_zero_spread(
            math.nan, "ACT/360")


def test_a_spread_curve_multiplies_the_discount_factors():
    """A zero spread linear in time on Act/360, from today, added
    to the curve."""
    base = hlx.curves.DiscountCurve(TODAY, [(D(2026, 5, 15), 0.93), (D(2034, 5, 15), 0.70)])
    end = D(2044, 5, 15)
    tilt = hlx.curves.DiscountCurve.from_zero_rates(
        TODAY, [(TODAY, 0.002), (end, -0.002)], "ACT/360")
    tilted = base.with_spread(tilt)
    for at in (D(2025, 5, 10), D(2030, 1, 1), D(2040, 6, 30)):
        tau = (at - TODAY).days / 360.0
        s = 0.002 - 0.004 * (at - TODAY).days / (end - TODAY).days
        assert math.isclose(tilted.discount(at), base.discount(at) * math.exp(-s * tau),
                            rel_tol=1e-13)


def test_a_spread_curve_shares_the_reference():
    base = hlx.curves.DiscountCurve.flat(TODAY, 0.03, "ACT/365.FIXED")
    other = hlx.curves.DiscountCurve.flat(D(2024, 5, 16), 0.01, "ACT/360")
    with pytest.raises(ValueError, match="reference date"):
        base.with_spread(other)


def test_a_curve_rebases_forward():
    """An old zero curve read from today."""
    anchor, today = D(2021, 10, 27), D(2025, 4, 27)
    old = hlx.curves.DiscountCurve.from_zero_rates(
        anchor, [(anchor, 0.01), (D(2031, 10, 27), 0.02), (D(2041, 10, 27), 0.025)])
    rebased = old.rebased(today)
    assert rebased.discount(today) == 1.0
    at = D(2033, 1, 1)
    assert math.isclose(rebased.discount(at), old.discount(at) / old.discount(today), rel_tol=1e-15)
    with pytest.raises(ValueError, match="re-anchors forward"):
        old.rebased(D(2020, 1, 1))
