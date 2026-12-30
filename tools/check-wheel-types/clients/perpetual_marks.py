"""Typed calls that rebuild a perpetual's mark and its impact prices."""

from datetime import datetime, timedelta
from typing import assert_type

import helixio as hlx


def mark_and_impact(time: datetime, later: datetime) -> None:
    book = hlx.risk.OrderBook(
        time,
        [hlx.risk.BookLevel(100., 2.), hlx.risk.BookLevel(99., 3.)],
        [hlx.risk.BookLevel(101., 1.), hlx.risk.BookLevel(102., 4.)],
    )
    prices = hlx.risk.impact_prices(book, hlx.risk.ImpactNotional.quote(300., multiplier=1.))
    assert_type(prices.impact_bid, float)
    profile = hlx.risk.MarkProfile(
        perp_price="mid", window=timedelta(minutes=30), lower_ratio=0.94, upper_ratio=1.06,
    )
    observations = [hlx.risk.MarkObservation(time, 101., 100.)]
    mark = hlx.risk.reconstruct_mark(observations, later, profile)
    assert_type(mark.mark, float)
    assert_type(mark.clamp, str | None)
    rows = hlx.risk.reconcile_marks(observations, profile, [(later, 101.)])
    assert_type(rows[0].difference, float | None)
