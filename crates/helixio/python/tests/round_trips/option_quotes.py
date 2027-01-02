"""Spellings on chains built from raw quotes and the prices they imply."""

import datetime

import helixio as hlx

from round_trips import OPEN, _rt


def _weights(weighting) -> list[float]:
    now = datetime.datetime(2026, 12, 28, 8, tzinfo=datetime.timezone.utc)
    ready = hlx.vols.prepare_option_chain(
        now + datetime.timedelta(days=90), now, strikes=[90.0, 110.0], kinds=["put", "call"],
        bids=[1.0, 1.0], asks=[1.1, 1.4], volumes=[5.0, 50.0], forward=100.0, weighting=weighting)
    return ready.chain.records().to_dict()["weight"]


ROWS = [
    ("QuoteWeighting.code", _rt("prepare_option_chain", lambda: (
        _weights(hlx.vols.QuoteWeighting.Volume),
        _weights(hlx.vols.QuoteWeighting.Volume.code())))),
    ("OptionChain.records", (OPEN, "the quote's kind", None)),
    ("PreparedOptionChain.rejected_records", (OPEN, "the quote's kind, a reason, and times as RFC 3339 text", None)),
    ("ListedVolSurface.vol_records", (OPEN, "times as RFC 3339 text", None)),
    ("PriceDistribution.records", (OPEN, "no spelling to trip: every column is a number", None)),
    ("ListedVolSurface.quantile_records", (OPEN, "times as RFC 3339 text", None)),
]
