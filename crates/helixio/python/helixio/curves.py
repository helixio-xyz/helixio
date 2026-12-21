"""The curve families, the parametric fit, and the curve readings a caller
takes directly.

``DiscountCurve.nodes()`` reads a curve's pillars as one table. The fit's
form and weighting are the ``FittedFormKind`` and ``FitWeights`` classes,
taken beside their strings.

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    FittedFormKind,
    FitWeights,
    BaseCorrelation,
    BondFitRow,
    CmsSpreadCorrelationCurve,
    CurveRecipe,
    DiscountCurve,
    InflationCurve,
    Interpolation,
    LevelInterpolation,
    RepoSpreadCurve,
    SpreadCurve,
    SurvivalCurve,
    curve_yield_at as yield_at,
    fit_bond_curve,
    RecipeSpec,
    locator,
    Compounding,
)

__all__ = [
    "FittedFormKind",
    "FitWeights",
    "BaseCorrelation",
    "BondFitRow",
    "CmsSpreadCorrelationCurve",
    "CurveRecipe",
    "DiscountCurve",
    "InflationCurve",
    "Interpolation",
    "LevelInterpolation",
    "RepoSpreadCurve",
    "SpreadCurve",
    "SurvivalCurve",
    "yield_at",
    "fit_bond_curve",
    "RecipeSpec",
    "locator",
    "Compounding",
]
