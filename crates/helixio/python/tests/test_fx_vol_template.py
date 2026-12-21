"""The EUR/USD FX vol template from Python: its family, its conventions, the
locators it reads and the dates it gives a quoted tenor.

A Thursday trade spots on Monday. Delivery three months later falls
on a Tuesday. The US holiday on Monday pushes expiry back to Thursday.
"""

import datetime as dt

import pytest

import helixio as hlx

TEMPLATE = "EUR-USD-FXVOL"
MARKET_DATE = dt.date(2026, 10, 15)


def template():
    return hlx.templates.get(TEMPLATE)


def test_the_template_is_listed_under_fx_vol():
    catalogue = hlx.templates.catalogue().to_dict()
    rows = {code: family for code, family in zip(catalogue["code"], catalogue["family"], strict=True)}
    assert rows[TEMPLATE] == "FX vol"
    assert template().family() == hlx.templates.TemplateFamily.parse("FX vol")
    with pytest.raises(ValueError):
        hlx.templates.get("GBP-USD-FXVOL")


def test_the_conventions_are_the_pairs_own():
    table = template().conventions().to_dict()
    terms = dict(zip(table["term"], table["value"], strict=True))
    assert terms["delta_convention"] == "spot"
    assert terms["atm"] == "delta_neutral"
    assert terms["butterfly"] == "smile"
    assert terms["day_count"] == "ACT/365.FIXED"
    assert terms["spot_lag"] == "2D"
    assert terms["max_tenor"] == "1Y"
    assert template().spot_lag() == "2D"
    assert template().vol_quotes() == ["ATM", "25RR", "25BF", "10RR", "10BF"]


def test_locators_read_and_refuse_by_name():
    assert template().vol_locator("3M:25RR") == ("3M", "25RR")
    assert template().vol_locator("1Y:ATM") == ("1Y", "ATM")
    with pytest.raises(ValueError, match=r"EUR-USD-FXVOL.*15RR"):
        template().vol_locator("3M:15RR")
    with pytest.raises(ValueError, match=r"2Y"):
        template().vol_locator("2Y:ATM")


def test_a_tenor_is_dated_as_the_market_dates_it():
    t = template()
    assert t.spot_date(MARKET_DATE) == dt.date(2026, 10, 19)
    assert t.vol_dates(MARKET_DATE, "3M") == (dt.date(2027, 1, 14), dt.date(2027, 1, 19))
    assert t.vol_dates(MARKET_DATE, "2W") == (dt.date(2026, 10, 29), dt.date(2026, 11, 2))
    with pytest.raises(ValueError, match=r"2Y"):
        t.vol_dates(MARKET_DATE, "2Y")


def test_another_family_refuses_the_vol_verbs():
    with pytest.raises(ValueError, match="FX vol template"):
        hlx.templates.get("EUR-USD-FXSWAP").vol_locator("3M:ATM")
