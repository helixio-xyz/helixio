"""A book, a market and an instrument copy (they pickle too: see
`test_pickling.py`).

A book is the one of the three that changes in place (`attach_market`), so
its copy has to be a second book rather than a second name for the first.
"""

import copy
import datetime as dt
import pickle

import pytest

import helixio as hlx

V = dt.date(2026, 1, 1)


def _parts():
    flat = hlx.curves.DiscountCurve.flat(V, 0.04)
    market = hlx.MarketContext(V).with_discount("USD", flat).with_projection("USD-SOFR", flat)
    swap = hlx.products.vanilla_swap(
        "USD", V, dt.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )
    return market, swap


@pytest.mark.parametrize("duplicate", [copy.copy, copy.deepcopy], ids=["copy", "deepcopy"])
def test_the_three_containers_copy(duplicate):
    market, swap = _parts()
    book = hlx.Book().add("T", swap).attach_market(market)
    assert duplicate(market) == market and duplicate(market) is not market
    assert duplicate(swap).npv(market) == swap.npv(market)
    twin = duplicate(book)
    assert twin is not book and twin.npv() == book.npv()
    assert [t.id for t in twin] == ["T"]


def test_a_copied_book_is_its_own_book():
    market, swap = _parts()
    book = hlx.Book().add("T", swap)
    twin = copy.copy(book)
    twin.attach_market(market)
    assert twin.market_context() == market and book.market_context() is None
    held = copy.deepcopy({"desk": book, "trades": [swap], "close": market})
    assert held["close"] == market and len(held["desk"]) == 1


def test_a_result_table_pickles_back_to_the_same_table():
    """A `Records` is what a worker process hands back, so it pickles: the
    same columns, kinds and cells, a date column's gaps included."""
    market, swap = _parts()
    book = hlx.Book().add("T", swap).attach_market(market)
    for table in (
        book.report(["npv", "delta:rate:zero:ladder"]),
        swap.cashflow_records(market),
        book.npv_by_trade(),
        book.report("npv").where(measure="CS01"),
    ):
        back = pickle.loads(pickle.dumps(table))
        assert back.columns == table.columns and back.column_kinds == table.column_kinds
        assert back.to_rows() == table.to_rows()
        assert copy.deepcopy(table).to_rows() == table.to_rows()
    with pytest.raises(ValueError, match="holds a different number of rows"):
        hlx.Records._from_columns([("a", "number", [1.0]), ("b", "number", [])])
