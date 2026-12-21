"""`Book.extend` books a list of trades in one copy of the book.

`add` copies the book — every trade already booked and the attached market —
per call, so a book of thousands of trades is quadratic to build. `extend`
is the same book, built once.
"""

import copy
import datetime
import math

import pytest

import helixio as hlx
from helixio.curves import DiscountCurve

D = datetime.date
V = D(2026, 1, 1)


def _swap(years: int, rate: float) -> hlx.Instrument:
    return hlx.products.vanilla_swap(
        "USD", V, D(2026 + years, 1, 1), fixed_rate=rate, index="USD-SOFR", notional=1e7, side="receiver"
    )


def _market() -> hlx.MarketContext:
    flat = DiscountCurve.flat(V, 0.04)
    return hlx.MarketContext(V).with_discount("USD", flat).with_projection("USD-SOFR", flat)


def test_extend_books_the_same_book_as_a_chain_of_adds():
    trades = [(f"SWAP-{k:03d}", _swap(1 + k, 0.03 + 0.001 * k), 1.0 + k) for k in range(5)]
    chained = hlx.Book()
    for id_, instrument, quantity in trades:
        chained = chained.add(id_, instrument, quantity)
    extended = hlx.Book().extend(trades)
    assert len(extended) == len(chained) == 5
    m = _market()
    chained.attach_market(m)
    extended.attach_market(m)
    assert extended.npv() == chained.npv()
    # It extends a book that already holds trades, in place, and hands the
    # same book back; a copy is the book to extend without touching this one.
    before = copy.copy(extended)
    more = extended.extend([("SWAP-005", _swap(7, 0.035), 2.0)])
    assert more is extended and len(extended) == 6
    assert len(before) == 5


def test_a_bare_add_books_the_trade():
    """`book.add(...)` books into the book itself, so a call whose result is
    dropped still books the trade rather than a copy nobody keeps."""
    swap = _swap(5, 0.04)
    book = hlx.Book()
    book.add("T1", swap)
    book.add("T2", swap, -1.0)
    book.extend([("T3", swap, 2.0)])
    assert [(t.id, t.quantity) for t in book] == [("T1", 1.0), ("T2", -1.0), ("T3", 2.0)]
    assert book.add("T4", swap) is book
    derived = book.through(hlx.Lens.id_prefix("T1"))
    assert derived is not book and len(derived) == 1 and len(book) == 4


def test_extend_refuses_a_non_finite_quantity_naming_the_trade():
    good = ("SWAP-000", _swap(2, 0.03), 1.0)
    for bad in (math.nan, math.inf, -math.inf):
        with pytest.raises(ValueError, match="SWAP-001"):
            hlx.Book().extend([good, ("SWAP-001", _swap(3, 0.03), bad)])
    assert len(hlx.Book().extend([good])) == 1


def test_an_id_is_a_label_and_a_second_booking_under_it_is_a_second_position():
    swap = _swap(5, 0.04)
    book = hlx.Book().add("T", swap, 1.0).add("T", swap, 2.0).attach_market(_market())
    assert [(i, q) for i, _, q in book.trades()] == [("T", 1.0), ("T", 2.0)]
    rows = book.npv_by_trade().to_dict()
    assert rows["trade"] == ["T", "T"]
    assert sum(rows["npv_pnl"]) == pytest.approx(book.npv(), abs=1e-6)
    assert rows["npv_pnl"][1] == pytest.approx(2.0 * rows["npv_pnl"][0], abs=1e-6)
    assert "not a key" in hlx.Book.add.__doc__


def test_a_trade_is_a_tuple_read_by_name_and_a_book_is_read_by_id():
    five, ten = _swap(5, 0.04), _swap(10, 0.041)
    book = hlx.Book().add("FIVE", five, 1.0).add("TEN", ten, -2.0)
    first, second = book.trades()
    assert isinstance(first, hlx.Trade) and isinstance(first, tuple)
    assert (first.id, first.quantity) == ("FIVE", 1.0) and second.quantity == -2.0
    trade_id, instrument, quantity = second
    assert (trade_id, quantity) == ("TEN", -2.0) and instrument.product() == second.instrument.product()
    assert [(t.id, t.quantity) for t in book] == [(t.id, t.quantity) for t in book.trades()]
    assert [t.id for t in book] == ["FIVE", "TEN"]
    assert book["TEN"][::2] == second[::2] and book["TEN"].instrument.product() == ten.product()
    assert "FIVE" in book and "NINE" not in book and 5 not in book
    assert [t.id for t in hlx.Book().extend(book.trades())] == ["FIVE", "TEN"]
    with pytest.raises(KeyError, match="no trade is booked under NINE"):
        book["NINE"]
    with pytest.raises(TypeError, match="indexed by trade id, not by int"):
        book[0]
    twice = book.add("TEN", ten, 1.0)
    with pytest.raises(KeyError, match="2 positions are booked under TEN"):
        twice["TEN"]


def test_a_lens_takes_the_three_set_operators():
    five, ten = _swap(5, 0.04), _swap(10, 0.041)
    book = hlx.Book().add("RATES-5", five, 1.0).add("RATES-10", ten, 1.0).add("HEDGE-1", five, -1.0)
    rates, five_year = hlx.Lens.id_prefix("RATES-"), hlx.Lens.id_prefix("RATES-5")

    def ids(lens):
        return [trade.id for trade in book.through(lens)]

    assert ids(~rates) == ids(rates.excluding()) == ["HEDGE-1"]
    assert ids(rates & ~five_year) == ["RATES-10"]
    assert ids(~rates | five_year) == ["RATES-5", "HEDGE-1"]
    assert ids(~~rates) == ids(rates)


def test_a_trade_booked_without_a_quantity_is_one_of_it():
    swap = _swap(5, 0.04)
    one = hlx.Book().add("T", swap)
    assert one["T"].quantity == 1.0
    stated = hlx.Book().add("T", swap, 1.0).attach_market(_market())
    assert one.attach_market(_market()).npv() == stated.npv()
    assert hlx.Book().add("T", swap, quantity=-2.0)["T"].quantity == -2.0
    with pytest.raises(ValueError):
        hlx.Book().add("T", swap, math.nan)
