"""Coupons and legs compare by value."""

import datetime

import helixio as hlx

D = datetime.date


def _fixed(rate=0.03):
    return hlx.legs.fixed_rate_coupon(
        "USD", D(2026, 1, 5), D(2026, 7, 5), D(2026, 7, 6), notional=1e6, fixed_rate=rate, day_count="30/360"
    )


def test_a_coupon_is_equal_to_its_twin_and_not_to_another():
    assert _fixed() == _fixed()
    assert _fixed() != _fixed(0.031)
    assert _fixed() != hlx.legs.redemption("USD", D(2026, 7, 6), amount=1e6)


def test_a_leg_rebuilt_from_its_coupons_is_the_same_leg():
    swap = hlx.products.vanilla_swap("USD", D(2026, 1, 5), D(2029, 1, 5), fixed_rate=0.03, index="USD-SOFR", notional=1e6, side="receiver")
    for leg in swap.legs():
        rebuilt = hlx.Leg(leg.coupons(), leg.direction(), "USD")
        assert rebuilt == leg
        assert hlx.Leg(leg.coupons(), "pay" if leg.direction().code() == "receive" else "receive", "USD") != leg
        assert hlx.Leg(leg.coupons(), leg.direction(), "EUR") != leg
