"""Spellings on the margin of a subaccount and what explains it."""

from round_trips import OPEN

ROWS = [
    ("EffectiveManager.manager", (OPEN, "the caller's manager id", None)),
    ("EffectiveManager.method", (OPEN, "a code for how the manager margins", None)),
    ("AccountMargin.method", (OPEN, "a code for how the manager margins", None)),
    ("AccountMargin.settlement", (OPEN, "the caller's cash asset", None)),
    ("AccountMargin.records", (OPEN, "the caller's names and what each row is", None)),
    ("StressedAccountMargin.records", (OPEN, "which move a row is for", None)),
    ("MarginComparison.base_name", (OPEN, "the caller's subaccount in a title", None)),
    ("MarginComparison.other_name", (OPEN, "the caller's subaccount in a title", None)),
    ("MarginComparison.explanation", (OPEN, "a sentence describing the result", None)),
    ("MarginComparison.records", (OPEN, "the caller's names and what each row is", None)),
    ("MarginComparison.item_records", (OPEN, "the caller's names and what each row is", None)),
]
