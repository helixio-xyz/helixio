"""Irregular first coupons from Python.

``FixedRateBond.with_first_coupon`` books a long
first period that accrues by the ICMA split — ISDA's 1998 *EMU and Market
Conventions* worked example.
"""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def test_a_long_first_coupon_accrues_by_the_icma_split():
    # 10% semi-annual from 15 Aug 2002, first coupon 15 Jul 2003, notional
    # payment date 15 Jan 2003.
    bond = hlx.products.fixed_rate_bond(
        "GBP", D(2002, 8, 15), D(2005, 7, 15), coupon=0.10, frequency="SemiAnnual", day_count="ACT/ACT.ICMA"
    ).with_first_coupon(D(2003, 7, 15))
    assert bond.accrued(D(2002, 10, 15)) == pytest.approx(5.0 * 61.0 / 184.0, abs=1e-12)
    assert bond.accrued(D(2003, 3, 15)) == pytest.approx(5.0 * (153.0 / 184.0 + 59.0 / 181.0), abs=1e-12)


def test_the_end_of_month_roll_moves_a_30_november_bonds_coupons_to_31_may():
    """With the roll, a bond maturing on 30
    November pays on 31 May, so 15 June is 15 days into a 183-day period
    rather than 16 days into a 184-day one. Off a month-end maturity the flag
    changes nothing."""
    plain = hlx.products.fixed_rate_bond(
        "USD", D(2024, 11, 30), D(2034, 11, 30), coupon=0.045, frequency="SemiAnnual", day_count="ACT/ACT.ICMA"
    )
    rolled = plain.with_end_of_month()
    assert plain.accrued(D(2026, 6, 15)) == pytest.approx(2.25 * 16.0 / 184.0, abs=1e-12)
    assert rolled.accrued(D(2026, 6, 15)) == pytest.approx(2.25 * 15.0 / 183.0, abs=1e-12)
    assert rolled.with_end_of_month(False).accrued(D(2026, 6, 15)) == plain.accrued(D(2026, 6, 15))
    mid_month = hlx.products.fixed_rate_bond(
        "USD", D(2024, 11, 15), D(2034, 11, 15), coupon=0.045, frequency="SemiAnnual", day_count="ACT/ACT.ICMA"
    )
    assert mid_month.with_end_of_month().accrued(D(2026, 6, 15)) == mid_month.accrued(D(2026, 6, 15))
