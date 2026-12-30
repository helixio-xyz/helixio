"""Readings of the perpetual mark and impact-price classes, read back as text."""

from round_trips import OPEN

ROWS = [
    ("MarkComparison.reason", (OPEN, "the library's wording of why a mark could not be built", None)),
    ("MarkProfile.perp_price", (OPEN, "the perp price the caller names; reported back and never read", None)),
    ("ReconstructedMark.clamp", (OPEN, "one fixed word, \"lower\" or \"upper\", not a spelling taken back", None)),
    ("ImpactNotional.unit", (OPEN, "one fixed word, \"quote\" or \"contracts\", not a spelling taken back", None)),
]
