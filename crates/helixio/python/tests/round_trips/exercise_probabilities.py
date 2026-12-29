"""Exercise diagnostics of Bermudan swaptions and callable swaps."""

from round_trips import OPEN

ROWS = [
    ("Instrument.exercise_probabilities", (OPEN, "the keys are exercise probability column names", None)),
    ("Instrument.exercise_boundaries", (OPEN, "the keys are exercise region column names", None)),
]
