"""A measure ending in ``:bp`` is the same reading per basis point.

The report returns each sensitivity per unit move of the axis's quote, which
is the derivative as differentiated and, next to a notional, a number nobody
reads. The scale is the last segment of the spelling, and a row states it in
its ``scale`` column.
"""

import datetime

import pytest

import helixio as hlx

from support import on


VALUATION = datetime.date(2026, 9, 25)


def book_and_market():
    sofr = hlx.templates.get("USD-SOFR-OIS")
    spot = sofr.spot_date(VALUATION)
    quotes = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430, "10Y": 0.0440}
    calibration_instruments = [
        (hlx.dates.add_period(spot, t), sofr.vanilla_swap(VALUATION, t, fixed_rate=q, notional=1.0, side="receiver"), q)
        for t, q in quotes.items()
    ]
    curve = hlx.calibration.curve(VALUATION, calibration_instruments).curve()
    market = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", curve)
        .with_projection("USD-SOFR", curve)
    )
    book = hlx.Book().add("S", sofr.vanilla_swap(VALUATION, "2Y2Y", fixed_rate=0.048, notional=100_000_000, side="receiver"), 1.0)
    return book, market


def test_the_par_ladder_per_basis_point_is_the_natural_ladder_over_ten_thousand():
    book, market = book_and_market()
    rows = on(book, market).report(["delta:rate:par:ladder", "delta:rate:par:ladder:bp"]).to_rows()
    # Both spellings name PAR_LADDER's point; the scale column tells them apart.
    natural = [r for r in rows if r[0] == "PAR_LADDER" and r[3] == "unit"]
    per_bp = [r for r in rows if r[0] == "PAR_LADDER" and r[3] == "bp"]
    assert len(natural) == len(per_bp) == 4
    for (_, label, v, _, _, _), (_, label_bp, v_bp, _, _, _) in zip(natural, per_bp):
        assert label == label_bp
        assert v_bp == pytest.approx(v / 10_000, rel=1e-12)


def test_the_unit_after_an_omitted_basis_and_aggregation():
    book, market = book_and_market()
    rows = on(book, market).report(["delta:rate", "delta:rate:bp"]).to_rows()
    assert [(r[0], r[3]) for r in rows] == [("DV01", "unit"), ("DV01", "bp")]
    assert rows[1][2] == pytest.approx(rows[0][2] / 10_000, rel=1e-12)


def test_a_misplaced_unit_is_refused_naming_the_grammar():
    book, market = book_and_market()
    with pytest.raises(ValueError, match=r"\[:<scale>\]"):
        on(book, market).report(["delta:bp:rate"])
    with pytest.raises(ValueError, match="a scale in unit"):
        on(book, market).report(["delta:rate:par:ladder:pip"])
