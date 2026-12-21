"""Every curve calibrator reads `(reference, calibration_instruments, *, discount, market, ...)`.

The date the curve is as of and the quotes it solves come first, in that
order; everything a calibrator solves against or is told about is named, so
no caller remembers whether the discount curve came before the calibration instruments.
"""

import inspect

import pytest

import helixio as hlx

#: Each calibrator and the two things it takes by position.
CALIBRATORS = {
    "curve": ("reference", "calibration_instruments"),
    "smoothed_curve": ("reference", "calibration_instruments"),
    "survival": ("reference", "calibration_instruments"),
    "survival_density": ("reference", "calibration_instruments"),
    "inflation": ("reference", "calibration_instruments"),
    "cross_currency": ("reference", "calibration_instruments"),
    "joint_curves": ("reference", "curves"),
}


@pytest.mark.parametrize("name", sorted(CALIBRATORS))
def test_a_calibrator_takes_the_date_and_the_quotes_then_names_the_rest(name):
    parameters = inspect.signature(getattr(hlx.calibration, name)).parameters
    positional = [p.name for p in parameters.values() if p.kind is p.POSITIONAL_OR_KEYWORD]
    assert tuple(positional) == CALIBRATORS[name]
    named = [p.name for p in parameters.values() if p.kind is p.KEYWORD_ONLY]
    assert len(named) == len(parameters) - 2
    upstream = [n for n in named if n in ("discount", "pay_discount", "market")]
    assert upstream == sorted(upstream, key=("discount", "pay_discount", "market").index)


def test_the_hull_white_pin_says_what_it_calibrates():
    import helixio._core as core

    assert hlx.calibration.hull_white_pinned is core.calibrate_hull_white_and_pin
    assert not hasattr(core, "calibrate_and_pin")
