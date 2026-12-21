"""Sibling rate functions take their shared arguments in one order.

The CMS analytics and the caplet strips name the contract first — index or
template, tenor, dates — and take the market and every option by keyword, so
no call depends on where a market happens to sit among the positionals.
"""

import ast
import datetime as dt

import pytest

import helixio as hlx
from source_seam import stub_text

CMS = ("cms_rate", "cms_coupon_rate", "cms_option")
CMS_SPREAD = ("cms_spread_coupon_rate", "cms_spread_option")
STRIPS = {
    "caplet_forwards": ["index", "effective", "termination"],
    "strip_caplet_vols": ["index", "effective", "quotes"],
    "strip_caplet_smile": ["index", "effective", "terminations", "strikes", "vols"],
}


def _signatures():
    found = {}
    for node in ast.parse(stub_text(200_000)).body:
        if isinstance(node, ast.FunctionDef):
            found[node.name] = (
                [a.arg for a in node.args.args],
                {a.arg: d for a, d in zip(node.args.kwonlyargs, node.args.kw_defaults)},
            )
    return found


SIGNATURES = _signatures()


@pytest.mark.parametrize("name", CMS + CMS_SPREAD)
def test_a_cms_reading_names_the_index_then_the_dates_then_options_by_keyword(name):
    positional, keyword = SIGNATURES[name]
    middle = ["minus_tenor"] if name in CMS_SPREAD else []
    assert positional == ["template", "tenor", *middle, "fixing_date", "payment_date"]
    assert keyword["market"] is None, "the market is required, and stated by name"
    assert ast.literal_eval(keyword["mean_reversion"]) == 0.01, "as the coupon builders default it"


@pytest.mark.parametrize("name", sorted(STRIPS))
def test_a_caplet_strip_takes_its_market_and_options_by_keyword(name):
    positional, keyword = SIGNATURES[name]
    assert positional == STRIPS[name]
    assert keyword["market"] is None
    assert "first_caplet_excluded" in keyword


def test_the_date_names_match_the_coupon_builders():
    coupon, _ = SIGNATURES["cms_coupon"]
    assert "payment_date" in coupon
    for name in CMS + CMS_SPREAD:
        assert not {"fixing", "payment"} & set(SIGNATURES[name][0])


def test_a_market_given_by_position_is_refused():
    as_of = dt.date(2026, 11, 4)
    market = hlx.MarketContext(as_of)
    dates = (dt.date(2028, 1, 3), dt.date(2029, 1, 5))
    with pytest.raises(TypeError):
        hlx.rates.cms_rate(market, "EUR-EURIBOR-6M-IRS", "10Y", *dates)
    with pytest.raises(TypeError):
        hlx.rates.cms_rate("EUR-EURIBOR-6M-IRS", "10Y", *dates, market, 0.01)
    with pytest.raises(TypeError, match="market"):
        hlx.rates.cms_rate("EUR-EURIBOR-6M-IRS", "10Y", *dates)


def test_the_two_basis_swaption_builders_have_two_names():
    """The free function takes a drafted swap; the template method takes dates.
    One name for both hid which shape a call was."""
    assert hasattr(hlx.products, "float_float_swaption_on")
    assert not hasattr(hlx.products, "float_float_swaption")
    assert SIGNATURES["float_float_swaption_on"][0] == ["swap", "expiry"]
    assert hasattr(hlx.templates.get("EUR-EURIBOR-6M-3M-SWAPTION"), "float_float_swaption")
