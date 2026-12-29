"""Typed calls that read when a Bermudan right is exercised."""

from typing import assert_type

import helixio as hlx


def exercise_timing(option: hlx.Instrument, market: hlx.MarketContext) -> None:
    assert_type(option.exercise_probabilities(market), hlx.Records)
    assert_type(option.exercise_boundaries(market, steps=300), hlx.Records)
