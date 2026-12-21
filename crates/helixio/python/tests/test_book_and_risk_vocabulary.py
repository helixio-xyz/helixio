"""The book and risk surface says each thing once.

A P&L runs from `start` to `end` whether the two are dates on a book or
markets handed to a free function; a report's table is read with `records()`;
the ask-and-supply pair is `market_data_demand` and `install_market_data`;
and reading FpML returns a result whose two parts are named.
"""

import inspect

import pytest

import helixio as hlx
import helixio._core as core

PNL = [
    hlx.Book.explain_pnl,
    hlx.Book.predicted_pnl,
    hlx.Book.reset_pnl,
    hlx.Portfolio.explain_pnl,
    hlx.risk.explain_pnl,
    hlx.risk.predicted_pnl,
    hlx.risk.reset_pnl,
]


@pytest.mark.parametrize("verb", PNL, ids=lambda v: v.__qualname__)
def test_a_pnl_runs_from_start_to_end(verb):
    names = list(inspect.signature(verb).parameters)
    assert names.index("end") == names.index("start") + 1, names
    assert not {"as_of1", "as_of2", "before", "after"} & set(names)


RENAMED = [
    (hlx.risk, "explain", "explain_pnl"),
    (hlx.Book, "fetch_report", "last_fetch"),
    (hlx.MarketContext, "fetch_report", "last_fetch"),
    (hlx.Book, "demand_for", "market_data_demand"),
    (hlx.Book, "install", "install_market_data"),
    (hlx.Instrument, "npv_ccy", "npv_currency"),
    (hlx.fpml.FpmlTrade, "us", "reporting_party"),
]


@pytest.mark.parametrize("owner, old, new", RENAMED, ids=lambda v: getattr(v, "__name__", v))
def test_a_renamed_verb_has_one_spelling(owner, old, new):
    assert hasattr(owner, new)
    assert not hasattr(owner, old)


REPORTS = [
    hlx.risk.ResetPnl,
    hlx.risk.ExplainReport,
    hlx.risk.PredictedPnl,
    hlx.risk.Reconciliation,
    core.CarryRollReport,
    core.PortfolioExplain,
    core.GapCharge,
]


@pytest.mark.parametrize("report", REPORTS, ids=lambda r: r.__name__)
def test_a_reports_table_is_read_with_records(report):
    assert callable(report.records)
    assert not hasattr(report, "rows") and not hasattr(report, "legs")


def test_the_reporting_currency_is_named_so():
    for owner in (hlx.Book, hlx.Portfolio):
        book = owner(reporting_currency="USD")
        assert book == owner().reporting_in(currency="USD")
        with pytest.raises(TypeError):
            owner(reporting="USD")
    assert "reporting_currency" in inspect.signature(hlx.Book.from_fpml).parameters
    assert "reporting_currency" in inspect.signature(hlx.Instrument.leg_npvs).parameters


def test_reading_fpml_returns_the_book_and_the_refusals_by_name():
    read = hlx.Book.from_fpml(["<notFpml/>"], reporting_currency="USD")
    assert isinstance(read, hlx.fpml.FpmlBook)
    assert isinstance(read.book, hlx.Book) and len(read.book.trades()) == 0
    assert read.book is read.book, "one book, not a copy a reading"
    assert list(read.refusals.to_dict()) == ["source", "position", "trade", "element", "reason"]
    assert len(read.refusals) == 1 and read.refusals["source"] == ["1"]
    assert repr(read) == "FpmlBook(book of 0 trades, 1 refusals)"
    with pytest.raises(TypeError):
        book, refusals = read
    with pytest.raises(ValueError):
        hlx.Book.from_fpml(["<notFpml/>"], strict=True)
