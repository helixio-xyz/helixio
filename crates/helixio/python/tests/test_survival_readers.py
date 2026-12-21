"""A survival curve reads its hazard rate and default density."""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
REF = D(2026, 1, 1)


def test_a_flat_hazard_reads_back():
    curve = hlx.curves.SurvivalCurve.flat_hazard(REF, 0.02)
    at = D(2027, 1, 1)
    assert curve.hazard_rate(at) == pytest.approx(0.02, abs=1e-12)
    assert curve.density_at(at) == pytest.approx(0.02 * curve.survival(at), abs=1e-14)
    assert curve.density_at(at) == pytest.approx(0.02 * math.exp(-0.02), abs=1e-12)


def test_a_piecewise_hazard_is_the_segments_log_slope():
    curve = hlx.curves.SurvivalCurve(REF, [(D(2027, 1, 1), 0.98), (D(2029, 1, 1), 0.90)])
    a, b = D(2027, 1, 1), D(2029, 1, 1)
    tau = (b - a).days / 365
    slope = -(math.log(curve.survival(b)) - math.log(curve.survival(a))) / tau
    assert curve.hazard_rate(D(2028, 1, 1)) == pytest.approx(slope, rel=1e-9)


def test_a_date_before_the_reference_is_refused():
    curve = hlx.curves.SurvivalCurve.flat_hazard(REF, 0.02)
    with pytest.raises(ValueError):
        curve.hazard_rate(D(2025, 12, 31))
    with pytest.raises(ValueError):
        curve.density_at(D(2025, 12, 31))
