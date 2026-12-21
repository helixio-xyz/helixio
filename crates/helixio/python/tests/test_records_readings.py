"""A table with two axes refuses the reading that does not say which.

Left to Python, `for row in records` would fail with

    argument 'name': 'int' object cannot be converted to 'PyString'

because `__len__` and `__getitem__` are between them enough for Python's
sequence protocol, which reaches `__getitem__` with `0`. That message is
about the argument extractor, not about the table, and it sends a reader
looking for a string that was never passed.

Refusing is the choice rather than a failure to make one: pandas iterates
column *names* and polars iterates columns, so a meaning picked quietly here
surprises whichever of the two a caller arrived from.
"""

from __future__ import annotations

import datetime as dtm
import math

import pytest

import helixio as hlx

from support import on

VALUATION = dtm.date(2026, 1, 1)
HORIZON = dtm.date(2031, 1, 1)


@pytest.fixture(scope="module")
def records():
    curve = hlx.curves.DiscountCurve(
        VALUATION,
        [(HORIZON, math.exp(-0.04 * (HORIZON - VALUATION).days / 365.0))],
        "loglinear",
    )
    market = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
    )
    swap = hlx.products.vanilla_swap(
        "USD", VALUATION, HORIZON, fixed_rate=0.03, index="USD-SOFR", notional=1_000_000.0, side="receiver"
    )
    return on(hlx.Book().add("S", swap, 1.0), market).report(["npv"])


def test_iterating_is_refused_and_names_the_way_out(records):
    with pytest.raises(TypeError) as caught:
        list(records)
    message = str(caught.value)
    # The refusal is only worth having if it says what to call instead.
    for way_out in ("to_rows()", "columns", "to_dict()"):
        assert way_out in message, f"{way_out} is not named: {message}"
    assert "measure" in message, "the columns held are not listed"


def test_indexing_by_position_is_refused_by_the_table(records):
    with pytest.raises(TypeError) as caught:
        records[0]
    message = str(caught.value)
    assert "int" in message, f"the type given is not named: {message}"
    assert "to_rows()" in message, f"the way out is not named: {message}"
    # Keep internal extractor types out of caller-facing errors.
    assert "PyString" not in message, "the extractor's message is still reaching the caller"


def test_the_unambiguous_readings_still_work(records):
    """A refusal that broke these would have bought clarity with capability."""
    assert records["measure"] == ["NPV"]
    assert len(records) == 1
    assert records.columns == ["measure", "label", "value", "scale", "curve", "date"]
    assert [k.code() for k in records.column_kinds] == ["text", "text", "number", "text", "text", "date"]

    rows = records.to_rows()
    assert len(rows) == 1 and rows[0][0] == "NPV"

    as_dict = records.to_dict()
    assert as_dict["measure"] == ["NPV"]

    assert "1 rows" in repr(records)
