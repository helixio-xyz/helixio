"""The reset step through the package: a print the ending market holds and the
starting market does not is the reset step rather than a difference of shape,
`risk.reset_pnl` reads it per print, and `risk.explain_pnl` walks it first.

P&L attribution runs through the package — the
desk's reset table, and an explain that takes a new print.

The fixture is a synthetic seasoned SOFR receiver — traded Thursday 24
September 2026, effective Monday 28 September — at the 1 October close with
three illustrative fixings and a synthetic swap curve.
"""

import datetime

import pytest

import helixio as hlx

from support import on, risk_pair

D = datetime.date
VAL = D(2026, 10, 1)
SOFR = {
    "1M": 0.0380, "3M": 0.0390, "1Y": 0.0400, "2Y": 0.0410, "3Y": 0.0420, "4Y": 0.0425,
    "5Y": 0.0430, "7Y": 0.0435, "10Y": 0.0440, "15Y": 0.0445, "20Y": 0.0455, "30Y": 0.0450,
}
PRINTS = [
    ("USD-SOFR", D(2026, 9, 28), 0.0375),
    ("USD-SOFR", D(2026, 9, 29), 0.0370),
    ("USD-SOFR", D(2026, 9, 30), 0.0375),
]


def market(prints, quotes=SOFR, as_of=VAL):
    return hlx.MarketContext(as_of).with_fixings(prints).with_recipe_quotes("USD", {"USD-SOFR-OIS": quotes})


@pytest.fixture(scope="module")
def book():
    sofr = hlx.templates.get("USD-SOFR-OIS")
    seasoned = sofr.swap(D(2026, 9, 24)).with_maturity("5Y").with_notional(50e6).with_fixed_rate(0.0466).build()
    return hlx.Book().add("SOFR-5Y-RCV", seasoned, 1.0)


def test_the_desks_reset_table(book):
    before, after = market([]), market(PRINTS)
    # The market without the prints does not value: the trade has accrued them.
    with pytest.raises(hlx.MissingMarketInputError):
        on(book, before).npv()
    report = hlx.risk.reset_pnl(book, before, after)
    assert isinstance(report, hlx.risk.ResetPnl)
    rows = report.records()
    assert list(rows.to_dict()) == ["index", "date", "forecast", "print", "move_bp", "risk_bp", "pnl"]
    table = rows.to_dict()
    assert table["date"] == [D(2026, 9, 28), D(2026, 9, 29), D(2026, 9, 30)]
    assert table["index"] == ["USD-SOFR"] * 3
    assert table["print"] == [p for _, _, p in PRINTS]
    # The step is from the prints at their forecasts to the prints published;
    # its end is the valued market, and the rows sum to it.
    assert report.after() == on(book, after).npv()
    assert report.total() == report.after() - report.before()
    assert abs(sum(table["pnl"]) - report.total()) < 1e-9 * max(abs(report.before()), 1.0)
    # Each print is dated before the curve's reference, so its forecast is the
    # curve's front: the index's own forecast at the valuation date.
    front = hlx.Index("USD-SOFR").forecast(before.curve("projection(USD-SOFR)"), VAL)
    assert table["forecast"] == [front] * 3
    # One day's accrual on 50mm is about 14 per basis point, and the first
    # order is nearly all of each row; the rest is the compounding cross-term.
    _, risk = risk_pair(book, after)
    sens = dict(risk.to_rows())
    for i, (index, date, print_) in enumerate(PRINTS):
        assert table["move_bp"][i] == (print_ - front) * 1e4
        assert table["risk_bp"][i] == sens[f"fixing {index} {date}"] * 1e-4
        assert abs(table["risk_bp"][i]) > 10.0
        assert abs(table["move_bp"][i] * table["risk_bp"][i] - table["pnl"][i]) <= 1e-3 * max(abs(table["pnl"][i]), 1.0)
    assert "ResetPnl(prints=3" in repr(report)


def test_the_resets_leg_is_the_reports_total_and_walks_first(book):
    before, after = market(PRINTS[:2]), market(PRINTS)
    explained = hlx.risk.explain_pnl(book, before, after)
    legs = explained.records()
    assert legs["axis"][0] == "resets"
    assert legs["axis"][1:] == hlx.risk.default_order() + [""]
    report = hlx.risk.reset_pnl(book, before, after)
    assert legs["value"][0] == report.total()
    assert explained.before() == report.before()
    assert explained.after() == on(book, after).npv()
    assert all(v == 0.0 for axis, v in legs.to_rows() if axis != "resets")
    # Resets first, then a curve move: both legs carry, and the legs still
    # sum to the move.
    moved = market(PRINTS, {t: q + 0.0010 for t, q in SOFR.items()})
    explained = hlx.risk.explain_pnl(book, before, moved)
    legs = dict(explained.records().to_rows())
    assert legs["resets"] == report.total()
    assert abs(legs["rate"]) > 1_000.0
    assert abs(sum(explained.records()["value"]) - explained.actual()) < 1e-9 * abs(explained.before())


def test_a_published_print_is_a_resets_leg_and_a_curve_difference_refuses(book):
    before, after = market(PRINTS[:2]), market(PRINTS)
    predicted = hlx.risk.predicted_pnl(book, before, after)
    assert predicted.resets() == hlx.risk.reset_pnl(book, before, after).total()
    assert all(v == 0.0 for v in predicted.records()["value"])
    closing = predicted.resets() + predicted.first_order() + predicted.quadratic() + predicted.residual()
    assert abs(closing - predicted.actual()) < 1e-9 * abs(predicted.before())
    reconciled = hlx.risk.reconcile(predicted, hlx.risk.explain_pnl(book, before, after))
    rows = reconciled.records().to_dict()
    assert rows["axis"][0] == "resets"
    assert rows["predicted"][0] == rows["explained"][0] == predicted.resets()
    assert rows["difference"][0] == 0.0
    # No newly published print: no resets leg.
    same = hlx.risk.explain_pnl(book, after, after)
    assert "resets" not in same.records()["axis"]
    # A difference that is not a print is refused by shape.
    wider = market(PRINTS).with_projection("USD-EFFR", after.curve("discount(USD)"))
    with pytest.raises(ValueError):
        hlx.risk.explain_pnl(book, before, wider)
    with pytest.raises(ValueError):
        hlx.risk.reset_pnl(book, before, wider)
    # A print does not un-publish.
    with pytest.raises(ValueError):
        hlx.risk.reset_pnl(book, after, before)


def test_a_restated_print_is_a_row(book):
    before = market(PRINTS)
    restated = [PRINTS[0], ("USD-SOFR", D(2026, 9, 29), 0.0380), PRINTS[2]]
    after = market(restated)
    report = hlx.risk.reset_pnl(book, before, after)
    rows = report.records().to_dict()
    assert rows["date"] == [D(2026, 9, 29)]
    assert rows["forecast"] == [0.0370] and rows["print"] == [0.0380]
    assert report.total() == on(book, after).npv() - on(book, before).npv()
    assert report.before() == on(book, before).npv()


def test_markets_on_different_days_are_refused_by_name(book):
    before = market(PRINTS[:2], as_of=D(2026, 9, 30))
    after = market(PRINTS)
    with pytest.raises(ValueError, match="2026-09-30") as refused:
        hlx.risk.reset_pnl(book, before, after)
    assert "2026-10-01" in str(refused.value)
