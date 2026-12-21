"""A report read without taking it apart: several values at once, one column by another.

`where` keeps the rows matching any of a list of values, and `to_map` hands
back one column keyed by another — the two readings a caller otherwise builds
by zipping `to_dict()` columns together.
"""

import datetime

import pytest

import helixio as hlx

VAL = datetime.date(2026, 9, 25)
QUOTES = {"1Y": 0.0400, "2Y": 0.0410, "5Y": 0.0430, "10Y": 0.0440}


@pytest.fixture(scope="module")
def report():
    curve = hlx.calibration.curve(VAL, hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VAL, QUOTES)).curve()
    market = hlx.MarketContext(VAL).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    swap = hlx.templates.get("USD-SOFR-OIS").vanilla_swap(VAL, "5Y", fixed_rate=0.047, notional=1e7, side="receiver")
    book = hlx.Book([("RCV-5Y", swap, 1.0)], market=market)
    return book.report([hlx.risk.NPV, hlx.risk.rates.DV01, hlx.risk.rates.PAR_DV01, hlx.risk.rates.PAR_LADDER])


def test_where_keeps_the_rows_matching_any_of_several_values(report):
    both = report.where(measure=["DV01", "PAR_DV01"])
    assert both["measure"] == ["DV01", "PAR_DV01"]
    assert report.where(measure=("NPV",))["measure"] == report.where(measure="NPV")["measure"]
    assert len(report.where(measure={"DV01", "NO-SUCH"})) == 1
    assert len(report.where(measure=[])) == 0, "no value admits no row"
    two = report.where(measure="PAR_LADDER", label=["1Y", "5Y"])
    assert two["label"] == ["1Y", "5Y"], "several columns are still matched together"


def test_where_names_a_value_of_the_wrong_kind_inside_a_list(report):
    with pytest.raises(TypeError, match="measure is a text column"):
        report.where(measure=["DV01", 1.0])
    with pytest.raises(TypeError, match="value is a number column"):
        report.where(value=[1.0, "DV01"])


def test_to_map_keys_one_column_by_another(report):
    ladder = report.where(measure="PAR_LADDER").to_map("label", "value")
    assert list(ladder) == list(QUOTES), "in row order"
    assert ladder["5Y"] == report.where(measure="PAR_LADDER", label="5Y").one("value")
    scalars = report.where(measure=["NPV", "DV01", "PAR_DV01"]).to_map("measure", "value")
    assert scalars["DV01"] == report.where(measure="DV01").one("value")
    assert abs(sum(ladder.values()) - scalars["PAR_DV01"]) < 1e-6


def test_to_map_refuses_a_key_that_repeats_and_a_column_it_does_not_hold(report):
    with pytest.raises(ValueError, match="PAR_LADDER repeats"):
        report.to_map("measure", "value")
    with pytest.raises(KeyError, match="held: measure"):
        report.to_map("tenor", "value")
