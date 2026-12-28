"""Rows of the table in `test_round_trips.py`, one file per class or feature.

Each file sets `ROWS`, a list of `(reading, (mark, target, probe))` as that
module describes. A new file is picked up by being here.
"""

import importlib
import pkgutil

ROUND_TRIP, OPEN, GAP = "round_trip", "open", "gap"


def _rt(target, probe):
    return (ROUND_TRIP, target, probe)


def filed_rows() -> list:
    """The rows of every file in this folder, in file order."""
    names = sorted(module.name for module in pkgutil.iter_modules(__path__))
    assert names, "no round-trip files were found"
    return [row for name in names for row in importlib.import_module(f"{__name__}.{name}").ROWS]
