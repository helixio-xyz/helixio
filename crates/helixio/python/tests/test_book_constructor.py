"""A book stated in one call: its trades, its market and its reporting currency.

`Book(trades, market=..., reporting_currency=...)` is the three building verbs in one
expression, so a caller does not have to remember that `add`, `extend` and
`attach_market` change the book in place while `reporting_in` hands back
another. It builds the book those verbs build.
"""

import datetime

import pytest

import helixio as hlx

VAL = datetime.date(2026, 9, 25)


def _market():
    quotes = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430, "10Y": 0.0440}
    curve = hlx.calibration.curve(VAL, hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VAL, quotes)).curve()
    return hlx.MarketContext(VAL).with_discount("USD", curve).with_projection("USD-SOFR", curve)


def _rows(book):
    """A book's positions by id and quantity: an instrument has no equality."""
    return [(trade.id, trade.quantity) for trade in book.trades()]


def _trades():
    sofr = hlx.templates.get("USD-SOFR-OIS")
    return [
        ("RCV-5Y", sofr.vanilla_swap(VAL, "5Y", fixed_rate=0.047, notional=1e7, side="receiver"), 1.0),
        ("PAY-2Y", sofr.vanilla_swap(VAL, "2Y", fixed_rate=0.046, notional=2e7, side="receiver"), -1.0),
    ]


def test_a_bare_book_is_still_empty():
    book = hlx.Book()
    assert len(book) == 0 and book.market_context() is None


def test_the_constructor_builds_the_book_the_verbs_build():
    trades, market = _trades(), _market()
    by_verbs = hlx.Book().extend(trades).reporting_in("USD")
    by_verbs.attach_market(market)
    book = hlx.Book(trades, market=market, reporting_currency="USD")
    assert _rows(book) == _rows(by_verbs) == [("RCV-5Y", 1.0), ("PAY-2Y", -1.0)]
    assert book.market_context() == market
    assert book.npv() == by_verbs.npv()
    assert book.npv_by_trade().to_dict() == by_verbs.npv_by_trade().to_dict()


def test_each_argument_stands_alone():
    trades, market = _trades(), _market()
    assert len(hlx.Book(trades)) == 2 and hlx.Book(trades).market_context() is None
    assert hlx.Book(market=market).market_context() == market
    assert _rows(hlx.Book(hlx.Book(trades).trades())) == _rows(hlx.Book(trades)), "trades() goes back in"
    later = hlx.Book(trades)
    later.attach_market(market)
    assert later.npv() == hlx.Book(trades, market=market).npv()


def test_the_constructor_refuses_what_the_verbs_refuse():
    swap = _trades()[0][1]
    with pytest.raises(ValueError, match="RCV-5Y"):
        hlx.Book([("RCV-5Y", swap, float("nan"))])
    with pytest.raises(ValueError):
        hlx.Book(_trades(), reporting_currency="DOLLARS")
