"""Solving curve parameters from instruments. The module is the verb, so an
entry point is named for the object it solves: ``curve`` solves one curve
from one ladder, ``joint_curves`` several curves at once from several.

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    CalibratedBaseCorrelation,
    CalibratedInflation,
    CalibratedSurvival,
    Calibration,
    HullWhiteFit,
    JointCalibration,
    JacobianEngine,
    QuoteKind,
    CalibrationInstrument,
    SigmaShape,
    SmoothedCalibration,
    Tolerance,
    calibrate_base_correlation as base_correlation,
    bond_calibration_instrument,
    calibrate_cross_currency as cross_currency,
    cross_currency_calibration_instruments,
    par_calibration_instruments,
    calibrate as curve,
    calibrate_jointly as joint_curves,
    calibrate_hull_white as hull_white,
    calibrate_hull_white_joint as hull_white_joint,
    calibrate_hull_white_to_strip as hull_white_strip,
    calibrate_hull_white_and_pin as hull_white_pinned,
    calibrate_inflation as inflation,
    calibrate_smoothed as smoothed_curve,
    calibrate_survival as survival,
    calibrate_survival_density as survival_density,
    Role,
    Overlap,
)
from helixio._core import curve_helpers as helpers

__all__ = [
    "CalibratedBaseCorrelation",
    "CalibratedInflation",
    "CalibratedSurvival",
    "Calibration",
    "HullWhiteFit",
    "JointCalibration",
    "JacobianEngine",
    "QuoteKind",
    "CalibrationInstrument",
    "SigmaShape",
    "SmoothedCalibration",
    "Tolerance",
    "base_correlation",
    "bond_calibration_instrument",
    "cross_currency",
    "cross_currency_calibration_instruments",
    "helpers",
    "par_calibration_instruments",
    "curve",
    "joint_curves",
    "hull_white",
    "hull_white_pinned",
    "hull_white_joint",
    "hull_white_strip",
    "inflation",
    "smoothed_curve",
    "survival",
    "survival_density",
    "Role",
    "Overlap",
]
