"""A swap's conventions, read before it is booked, are the swap booked."""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def _read(table):
    return dict(zip(table["field"], table["value"]))


def test_an_index_names_its_swap_and_its_legs():
    c = _read(hlx.templates.swap_conventions(D(2026, 1, 6), D(2031, 1, 6), index="EUR-EURIBOR-6M"))
    assert c["family"] == "VanillaSwap" and c["index"] == "EUR-EURIBOR-6M" and c["currency"] == "EUR"
    assert c["fixed_frequency"] == "1Y" and c["float_frequency"] == "6M"
    assert c["effective"] == "2026-01-06" and c["termination"] == "2031-01-06"
    assert "accumulation" not in c
    # The booked swap's legs pay on the frequencies the table stated.
    swap = hlx.products.vanilla_swap("EUR", D(2026, 1, 6), D(2031, 1, 6), fixed_rate=0.03, index="EUR-EURIBOR-6M", notional=1e6, side="receiver")
    fixed, floating = swap.legs()
    assert len(fixed) == 5 and len(floating) == 10


def test_a_template_names_its_overnight_accumulation():
    c = _read(hlx.templates.swap_conventions(D(2026, 1, 5), D(2028, 1, 5), template="USD-SOFR-OIS"))
    assert c["family"] == "OvernightIndexedSwap" and c["accumulation"] in {"compounded", "simple"}


def test_exactly_one_source_is_named():
    with pytest.raises(ValueError, match="exactly one"):
        hlx.templates.swap_conventions(D(2026, 1, 5), D(2028, 1, 5))
    with pytest.raises(ValueError, match="exactly one"):
        hlx.templates.swap_conventions(D(2026, 1, 5), D(2028, 1, 5), template="USD-SOFR-OIS", index="USD-SOFR")
    with pytest.raises(ValueError):
        hlx.templates.swap_conventions(D(2026, 1, 5), D(2028, 1, 5), index="NOT-AN-INDEX")
