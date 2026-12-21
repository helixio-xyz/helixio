"""Capped and floored IBOR coupons from Python: `Leg.with_collar`."""

import datetime

import pytest

import helixio as hlx

D = datetime.date


def _leg() -> hlx.Leg:
    start, end = D(2026, 7, 6), D(2027, 1, 6)
    coupon = hlx.legs.ibor_coupon(
        "EUR", start, end, end, notional=1_000_000.0, index="EUR-EURIBOR-6M", day_count="ACT/360",
        fixing_date=D(2026, 7, 2),
    )
    return hlx.Leg([coupon], "receive", "EUR")


def test_a_collar_declares_the_cap_vols():
    plain = _leg()
    assert ("cap_vol", "EUR") not in plain.market_data_needs()
    collared = plain.with_collar(cap=0.03, floor=0.02)
    assert ("cap_vol", "EUR") in collared.market_data_needs()
    # The original leg is untouched.
    assert ("cap_vol", "EUR") not in plain.market_data_needs()


def test_a_collar_is_validated():
    with pytest.raises(ValueError, match="a cap, a floor, or both"):
        _leg().with_collar()
    with pytest.raises(ValueError, match="above its cap"):
        _leg().with_collar(cap=0.02, floor=0.03)


def test_a_digital_declares_the_cap_vols_and_is_validated():
    digital = _leg().with_digital(call=(0.025, 0.01, True))
    assert ("cap_vol", "EUR") in digital.market_data_needs()
    with pytest.raises(ValueError, match="a call, a put, or both"):
        _leg().with_digital()
    with pytest.raises(ValueError, match="gap must be positive"):
        _leg().with_digital(put=(0.02, None, False), gap=0.0)


def test_the_coupon_option_verbs_name_the_coupons_they_reach():
    """The payoff reaches IBOR, overnight, CMS and year-on-year inflation
    coupons alike — the overnight and year-on-year option fixtures pin the
    behaviour; this pins the words."""
    for verb in (hlx.Leg.with_collar, hlx.Leg.with_digital):
        doc = " ".join((verb.__doc__ or "").split())
        assert "IBOR, overnight, CMS and year-on-year inflation coupon" in doc, (verb.__name__, doc)
