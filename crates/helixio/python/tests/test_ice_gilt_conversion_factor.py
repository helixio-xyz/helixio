"""The ICE Long Gilt conversion factor from Python.

A gilt's clean price at the 4% notional coupon
on the delivery month's first day, so a 4% gilt priced on a coupon date is par.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def test_a_notional_coupon_gilt_on_a_coupon_date_is_par():
    gilt = hlx.products.fixed_rate_bond(
        "GBP", D(2020, 6, 1), D(2035, 6, 1), coupon=0.04, frequency="SemiAnnual", day_count="ACT/ACT.ICMA"
    )
    assert hlx.products.ice_gilt_conversion_factor(gilt, D(2025, 12, 1)) == pytest.approx(1.0, abs=1e-7)
