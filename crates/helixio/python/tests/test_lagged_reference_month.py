"""A price index names the month its readings are lagged to.

`calibration.inflation` puts each calibration instrument's pillar at
the swap's *lagged observation*, and this is how a Python caller finds
one. The lag rule lives on the index, so computing it in
caller code would be the library's own knowledge written down twice.

A zero-coupon inflation swap helper turns the same date into a choice: it
takes the inflation period containing the lagged maturity and places its
pillar at one of that period's two ends, which differ by about a month. A
ladder built on the wrong end still reprices, with every node a month off.
"""

from __future__ import annotations

import datetime as dtm

import pytest

import helixio as hlx


def index(lag: int) -> hlx.Index:
    return hlx.Index.inflation("X", "EU", "EUR", "monthly", lag, "interp")


def test_the_month_moves_with_the_indexs_own_lag():
    """Two lags, one date. A reading that ignored the lag could not do this."""
    date = dtm.date(2026, 7, 15)
    assert index(3).reference_month(date) == dtm.date(2026, 4, 1)
    assert index(2).reference_month(date) == dtm.date(2026, 5, 1)
    assert index(0).reference_month(date) == dtm.date(2026, 7, 1)


def test_the_month_is_snapped_to_the_first_whatever_the_day():
    """The print is keyed by the month, so the day of the query cannot reach it."""
    lagged = {index(3).reference_month(dtm.date(2026, 7, day)) for day in (1, 15, 31)}
    assert lagged == {dtm.date(2026, 4, 1)}


def test_the_lag_crosses_a_year_boundary():
    assert index(3).reference_month(dtm.date(2026, 2, 10)) == dtm.date(2025, 11, 1)
    assert index(12).reference_month(dtm.date(2026, 2, 10)) == dtm.date(2025, 2, 1)


def test_the_registered_index_answers_on_its_registered_lag():
    """`EUR-HICPXT` is registered at a three-month lag; the reading is not a
    property of a hand-built index."""
    registered = hlx.Index("EUR-HICPXT")
    assert registered.observation_lag_months() == 3
    assert registered.reference_month(dtm.date(2026, 7, 15)) == dtm.date(2026, 4, 1)


def test_a_non_price_index_refuses_by_name():
    overnight = hlx.Index("USD-SOFR")
    with pytest.raises(ValueError) as caught:
        overnight.reference_month(dtm.date(2026, 7, 15))
    message = str(caught.value)
    assert "lagged reference month" in message, message
