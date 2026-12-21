"""A book's risk by trade, from one call.

`report_by_trade` is `report` over each position alone, under a leading
`trade` column — what a caller otherwise builds by attaching the market to a
one-trade book per trade. A first-order measure's rows sum over the trades to
the book's own.
"""

import datetime

import pytest

import helixio as hlx

VAL = datetime.date(2026, 9, 25)
QUOTES = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430, "10Y": 0.0440}
MEASURES = [hlx.risk.NPV, hlx.risk.rates.PAR_DV01, hlx.risk.rates.PAR_LADDER]


def _market():
    curve = hlx.calibration.curve(VAL, hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VAL, QUOTES)).curve()
    return hlx.MarketContext(VAL).with_discount("USD", curve).with_projection("USD-SOFR", curve)


def _trades():
    sofr = hlx.templates.get("USD-SOFR-OIS")
    return [
        ("RCV-5Y", sofr.vanilla_swap(VAL, "5Y", fixed_rate=0.047, notional=1e7, side="receiver"), 1.0),
        ("PAY-2Y", sofr.vanilla_swap(VAL, "2Y", fixed_rate=0.046, notional=2e7, side="receiver"), -1.0),
    ]


def test_each_trades_rows_are_the_report_of_that_trade_alone():
    market = _market()
    by_trade = hlx.Book(_trades(), market=market).report_by_trade(MEASURES)
    assert by_trade.columns == ["trade", "measure", "label", "value", "scale", "curve", "date"]
    for trade in _trades():
        alone = hlx.Book([trade], market=market).report(MEASURES)
        own = by_trade.where(trade=trade[0])
        for column in alone.columns:
            assert own[column] == alone[column], (trade[0], column)


def test_a_first_order_measure_sums_over_the_trades_to_the_books():
    book = hlx.Book(_trades(), market=_market())
    whole, by_trade = book.report(MEASURES), book.report_by_trade(MEASURES)
    for measure in ("NPV", "PAR_DV01"):
        assert sum(by_trade.where(measure=measure)["value"]) == pytest.approx(whole.where(measure=measure).one("value"))
    for tenor in QUOTES:
        calibration_instrument = by_trade.where(measure="PAR_LADDER", label=tenor)["value"]
        assert sum(calibration_instrument) == pytest.approx(whole.where(measure="PAR_LADDER", label=tenor).one("value"), abs=1e-6)


def test_rows_come_in_booking_order_and_one_id_twice_is_two_blocks():
    swap = _trades()[0][1]
    book = hlx.Book([("B", swap, 1.0), ("A", swap, 2.0), ("B", swap, -1.0)], market=_market())
    npvs = book.report_by_trade(hlx.risk.NPV)
    assert npvs["trade"] == ["B", "A", "B"]
    one = npvs["value"][0]
    assert npvs["value"] == pytest.approx([one, 2.0 * one, -one])


def test_an_empty_book_reports_no_rows_and_a_stranger_is_refused_as_report_refuses_it():
    empty = hlx.Book(market=_market()).report_by_trade(MEASURES)
    assert len(empty) == 0 and empty.columns[0] == "trade"
    book = hlx.Book(_trades(), market=_market())
    with pytest.raises(ValueError):
        book.report_by_trade("no-such-measure")
