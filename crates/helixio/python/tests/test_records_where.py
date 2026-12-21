"""`Records.where` narrows a table to the rows a caller names, and `one`
reads the single cell that is left.

Without it, reading one measure out of a report is a loop
over `to_rows()` that unpacks a tuple by position. The filter is the table's
own verb: it keeps the columns and their kinds, so what comes back prints,
converts and filters again like the table it came from.
"""

import datetime as dt
import math

import pytest

import helixio as hlx

V = dt.date(2026, 1, 1)


@pytest.fixture(scope="module")
def report() -> hlx.Records:
    pillars = [dt.date(2027, 1, 1), dt.date(2029, 1, 1), dt.date(2031, 1, 1), dt.date(2036, 1, 1)]
    curve = hlx.curves.DiscountCurve(
        V, [(p, math.exp(-0.04 * (p - V).days / 365.0)) for p in pillars]
    )
    market = hlx.MarketContext(V).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    swap = hlx.products.vanilla_swap(
        "USD", V, dt.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )
    book = hlx.Book().add("T", swap, 1.0).attach_market(market)
    return book.report([hlx.risk.NPV, hlx.risk.rates.DV01, hlx.risk.rates.DV01_LADDER])


def test_where_keeps_the_matching_rows_and_every_column(report):
    ladder = report.where(measure="DV01_LADDER")
    assert isinstance(ladder, hlx.Records)
    assert ladder.columns == report.columns and ladder.column_kinds == report.column_kinds
    assert len(ladder) == report["measure"].count("DV01_LADDER") > 1
    assert set(ladder["measure"]) == {"DV01_LADDER"}
    kept = [row for row in report.to_rows() if row[0] == "DV01_LADDER"]
    assert ladder.to_rows() == kept, "rows keep their order"


def test_one_reads_the_cell_a_filter_narrowed_to(report):
    dv01 = report.where(measure="DV01").one("value")
    assert dv01 == next(v for m, _, v, *_ in report.to_rows() if m == "DV01")
    assert report.where(measure="NPV").one("scale") == "unit"


def test_several_columns_are_matched_together_and_none_keeps_all(report):
    first = report.where(measure="DV01_LADDER").to_rows()[0]
    row = report.where(measure="DV01_LADDER", label=first[1], date=first[5])
    assert row.to_rows() == [first]
    assert report.where().to_rows() == report.to_rows()
    assert len(report.where(measure="NPV", date=None)) == 1
    assert len(report.where(measure="NPV", scale="bp")) == 0
    assert len(report.where(value=report.where(measure="NPV").one("value"))) == 1


def test_a_filter_refuses_what_it_cannot_match(report):
    with pytest.raises(KeyError, match="measures is not a column; held: measure"):
        report.where(measures="DV01")
    with pytest.raises(TypeError, match="measure is a text column and cannot be matched by int"):
        report.where(measure=1)
    with pytest.raises(TypeError, match="value is a number column"):
        report.where(value="1.0")
    with pytest.raises(TypeError, match="value is a number column and cannot be matched by bool"):
        report.where(value=True)
    with pytest.raises(TypeError, match="date is a date column"):
        report.where(date="2026-01-01")


def test_one_refuses_a_table_that_is_not_one_row(report):
    with pytest.raises(ValueError, match="holds 0"):
        report.where(measure="CS01").one("value")
    with pytest.raises(ValueError, match=r"holds \d+; narrow it with where"):
        report.where(measure="DV01_LADDER").one("value")
    with pytest.raises(KeyError, match="held: measure"):
        report.where(measure="NPV").one("npv")
    assert not math.isnan(report.where(measure="NPV").one("value"))


def test_to_records_is_the_rows_keyed_by_column_name(report):
    records = report.to_records()
    assert len(records) == len(report)
    assert [list(r) for r in records] == [report.columns] * len(report)
    assert [tuple(r.values()) for r in records] == report.to_rows()
    by_measure = {r["measure"]: r["value"] for r in records if r["label"] == r["measure"].lower()}
    assert by_measure["DV01"] == report.where(measure="DV01").one("value")
    assert report.where(measure="CS01").to_records() == []


def test_a_spelling_and_its_preset_are_one_measure_told_apart_by_scale():
    pillars = [dt.date(2027, 1, 1), dt.date(2031, 1, 1)]
    curve = hlx.curves.DiscountCurve(V, [(p, math.exp(-0.04 * (p - V).days / 365.0)) for p in pillars])
    market = hlx.MarketContext(V).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    swap = hlx.products.vanilla_swap(
        "USD", V, dt.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )
    book = hlx.Book().add("T", swap, 1.0).attach_market(market)
    both = book.report([hlx.risk.rates.DV01, "delta:rate"])
    assert both["measure"] == ["DV01", "DV01"] and both["scale"] == ["bp", "unit"]
    per_bp = both.where(measure="DV01", scale="bp").one("value")
    per_unit = both.where(measure="DV01", scale="unit").one("value")
    assert per_unit == pytest.approx(per_bp * 1e4, rel=1e-12)
    with pytest.raises(ValueError, match="holds 2"):
        both.where(measure="DV01").one("value")
    assert "never the route" in hlx.Book.report.__doc__


def test_a_report_of_one_measure_takes_it_alone(report):
    flat = hlx.curves.DiscountCurve.flat(V, 0.04)
    market = hlx.MarketContext(V).with_discount("USD", flat).with_projection("USD-SOFR", flat)
    swap = hlx.products.vanilla_swap(
        "USD", V, dt.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )
    book = hlx.Book().add("T", swap).attach_market(market)
    dv01 = hlx.risk.rates.DV01
    for alone in (dv01, "DV01", hlx.risk.Measure("delta:rate:zero:total:bp")):
        assert book.report(alone).to_rows() == book.report([alone]).to_rows()
    assert book.report("npv").one("value") == book.npv()
    assert book.report((dv01, "npv"))["measure"] == ["DV01", "NPV"]
    assert book.report(m for m in ("npv", dv01))["measure"] == ["NPV", "DV01"]
    with pytest.raises(ValueError, match="a Preset, a Measure or its spelling as a string; got int"):
        book.report(7)
    with pytest.raises(ValueError, match="got int"):
        book.report([7])
