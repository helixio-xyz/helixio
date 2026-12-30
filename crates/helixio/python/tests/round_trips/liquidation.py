"""Spellings on liquidation boundaries and partial closeouts."""

from round_trips import OPEN

ROWS = [
    ("LiquidationBoundary.records", (OPEN, "which factor moved and which way coverage changed", None)),
    ("LiquidationBoundary.factor_records", (OPEN, "which factor a row is for", None)),
    ("LiquidationBoundary.surface_records", (OPEN, "which way coverage changed", None)),
    ("LiquidationBoundary.reasons", (OPEN, "codes for why no threshold is given", None)),
    ("LiquidationBoundary.threshold", (OPEN, "the factor that breaches, a keyword of the verb", None)),
    ("LiquidationBoundary.explanation", (OPEN, "a sentence describing the result", None)),
    ("PartialCloseout.records", (OPEN, "the caller's underlying and the label of each position", None)),
    ("PartialCloseout.outcome", (OPEN, "a code for whether coverage is restored", None)),
    ("PartialCloseout.explanation", (OPEN, "a sentence describing the result", None)),
]
