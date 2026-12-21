"""`DiscountCurve.from_zero_rates`: zero rates linear in time from a rate at
the reference date."""

import datetime
import math

import pytest

import helixio as hlx

REF = datetime.date(2026, 1, 2)


def test_the_reference_rate_sets_the_first_segment():
    one_year = REF + datetime.timedelta(days=365)
    curve = hlx.curves.DiscountCurve.from_zero_rates(REF, [(REF, 0.01), (one_year, 0.03)])
    half = REF + datetime.timedelta(days=182)
    assert curve.zero_rate(half) == pytest.approx(0.01 + 0.02 * 182 / 365, abs=1e-14)
    assert curve.discount(one_year) == pytest.approx(math.exp(-0.03), abs=1e-15)


def test_rates_read_back_on_the_stated_day_count():
    at = datetime.date(2027, 7, 2)
    curve = hlx.curves.DiscountCurve.from_zero_rates(REF, [(REF, 0.01), (at, 0.02)], day_count="ACT/360")
    assert curve.zero_rate(at) == pytest.approx(0.02, abs=1e-14)
    assert curve.rate_day_count().code() == "ACT/360"


def test_a_node_before_the_reference_raises():
    with pytest.raises(ValueError):
        hlx.curves.DiscountCurve.from_zero_rates(REF, [(datetime.date(2025, 12, 31), 0.01), (datetime.date(2027, 1, 4), 0.02)])


def test_the_anchored_scheme_needs_its_anchor():
    with pytest.raises(ValueError, match="anchor"):
        hlx.curves.Interpolation("anchoredlinearzero")
    scheme = hlx.curves.Interpolation.anchored_linear_zero(0.01)
    assert repr(scheme) == "Interpolation.anchored_linear_zero(0.01)"


def test_a_discount_curve_takes_its_anchor_as_a_pillar():
    """A factor list may open with 1.0 today: accepted and dropped."""
    today = datetime.date(2019, 5, 2)
    later = [(datetime.date(2019 + i, 5, 2), 1.0 - 0.01 * i) for i in range(1, 4)]
    anchored = hlx.curves.DiscountCurve(today, [(today, 1.0), *later])
    plain = hlx.curves.DiscountCurve(today, later)
    probe = datetime.date(2020, 11, 15)
    assert anchored.discount(probe) == plain.discount(probe)
    with pytest.raises(ValueError):
        hlx.curves.DiscountCurve(today, [(today, 0.99), *later])
