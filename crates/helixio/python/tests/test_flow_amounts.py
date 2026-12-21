"""Check the contractual amount independently of the accrual notional.

A redemption pays its stated amount and has zero accrual notional.
A fixed coupon pays notional times rate times year fraction.
"""

from __future__ import annotations

import datetime as dtm

import helixio as hlx

START, END = dtm.date(2025, 2, 8), dtm.date(2025, 8, 8)


def test_a_redemptions_amount_round_trips():
    """What the constructor was given is what the reading returns."""
    given = 2_000.0
    flow = hlx.legs.redemption("EUR", END, amount=given)
    assert flow.amount() == given
    # And it is still not a notional, which is the distinction that made the
    # amount unreachable in the first place.
    assert flow.notional() == 0.0


def test_a_fixed_coupons_amount_is_the_product_callers_were_writing():
    coupon = hlx.legs.fixed_rate_coupon("EUR", START, END, END, notional=2_000.0, fixed_rate=0.03, day_count="30/360")
    by_hand = coupon.notional() * coupon.contract_rate() * coupon.year_fraction()
    assert coupon.amount() == by_hand, "the reading is not the formula it replaces"
    assert coupon.amount() == 30.0


def test_a_floating_coupon_has_no_amount_until_a_market_supplies_one():
    """`None`, not zero.

    Zero would be indistinguishable from a coupon that genuinely pays nothing,
    which is the redemption defect in the other direction.
    """
    coupon = hlx.legs.ibor_coupon(
        "USD", START, END, END, notional=1_000_000.0, index="USD-SOFR", day_count="ACT/360"
    )
    assert coupon.amount() is None


def test_the_amount_follows_the_notional_it_is_built_on():
    """An amortising schedule steps the notional, and the amount steps with it.

    Two coupons over the same dates at the same rate differ only by notional,
    so a reading that ignored it would return the same number twice.
    """
    amounts = [
        hlx.legs.fixed_rate_coupon(
            "EUR", START, END, END, notional=nominal, fixed_rate=0.03, day_count="30/360"
        ).amount()
        for nominal in (10_000.0, 8_000.0)
    ]
    assert amounts == [150.0, 120.0]
