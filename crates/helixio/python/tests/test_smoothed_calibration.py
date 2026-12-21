"""A smoothed global fit through the package.

`calibrate_smoothed` trades repricing error for
forward smoothness and reports both.
"""

import pytest

import helixio as hlx

from test_products_rates import ESTR, VALUATION, ladder


def test_the_trade_is_visible_from_python():
    calibration_instruments = ladder("EUR", "EUR-ESTR", ESTR)
    exact = hlx.calibration.smoothed_curve(VALUATION, calibration_instruments, smoothness=0.0)
    assert all(abs(r) < 1e-4 for r in exact.residuals()["residual"])
    assert exact.residuals()["pillar"] == [pillar for pillar, _, _ in calibration_instruments]
    assert exact.smoothness() == 0.0
    smooth = hlx.calibration.smoothed_curve(VALUATION, calibration_instruments, smoothness=1e3)
    assert smooth.roughness() < exact.roughness()
    assert smooth.curve().parameter_count() == len(calibration_instruments)
    assert smooth.iterations() >= 1


def test_the_fit_runs_under_any_scheme_that_reports_adjoints():
    calibration_instruments = ladder("EUR", "EUR-ESTR", ESTR)
    # Every scheme reports adjoints — the limiters solve their shape in the mode.
    for scheme in ("backwardflat", "linearzero", "naturalcubic", "monotoneconvex", "akima"):
        exact = hlx.calibration.smoothed_curve(VALUATION, calibration_instruments, smoothness=0.0, interpolation=scheme)
        assert exact.curve().interpolation().code() == scheme
        assert all(abs(r) < 1e-4 for r in exact.residuals()["residual"]), scheme
        smooth = hlx.calibration.smoothed_curve(VALUATION, calibration_instruments, smoothness=1e3, interpolation=scheme)
        assert smooth.roughness() < exact.roughness(), scheme
    with pytest.raises(ValueError):
        hlx.calibration.smoothed_curve(VALUATION, calibration_instruments, smoothness=1.0, interpolation="nonesuch")
