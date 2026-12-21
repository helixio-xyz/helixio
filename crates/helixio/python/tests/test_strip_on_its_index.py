"""An IBOR strip is the leg Rust's term builder makes over the same periods.

The strip fixes on its index's own lag and projects a
regular period over the index's own window, through the one constructor Rust's
`ibor_leg_on_index` uses — so a strip-built leg values after its first reset.
"""

import datetime
import math

import helixio as hlx

from support import euribor_market

D = datetime.date
SIX = "EUR-EURIBOR-6M"
EFFECTIVE, TERMINATION = D(2026, 1, 6), D(2031, 1, 6)
NOTIONAL = 1e7


def _swap_float_leg() -> hlx.Leg:
    swap = hlx.products.vanilla_swap(
        "EUR", EFFECTIVE, TERMINATION, fixed_rate=0.025, index=SIX, notional=NOTIONAL, side="receiver"
    )
    return next(leg for leg in swap.legs() if leg.coupons()[0].kind() == "Ibor")


def _strip(index: str = SIX) -> list[hlx.legs.AnyCoupon]:
    calendar = hlx.Calendar("EUTA")
    sch = hlx.dates.schedule(EFFECTIVE, TERMINATION, "6M", calendar)
    pays = [c.payment_date() for c in _swap_float_leg().coupons()]
    return hlx.legs.ibor_coupons(sch, pays, "EUR", notional=NOTIONAL, index=index, day_count="ACT/360")


def test_a_strip_is_the_rust_term_leg():
    """Coupon for coupon, and flow for flow on a market that projects them."""
    theirs = _swap_float_leg()
    ours = hlx.Leg(_strip(), theirs.direction(), "EUR")
    reading = lambda c: (
        c.accrual_start(), c.accrual_end(), c.payment_date(), c.fixing_date(), c.year_fraction()
    )
    assert [reading(c) for c in ours.coupons()] == [reading(c) for c in theirs.coupons()]
    m = euribor_market(D(2025, 12, 1))
    assert ours.cashflow_records(m).to_dict() == theirs.cashflow_records(m).to_dict()
    assert ours.npv(m) == theirs.npv(m)


def test_a_strip_fixes_two_target_days_before_its_start():
    strip = _strip()
    euribor = hlx.Index(SIX)
    for coupon in strip:
        assert coupon.fixing_date() == euribor.fixing_date(coupon.accrual_start())
    # Monday 6 July 2026 fixes on Thursday the 2nd.
    assert strip[1].accrual_start() == D(2026, 7, 6)
    assert strip[1].fixing_date() == D(2026, 7, 2)


def test_a_strip_values_after_its_first_reset():
    """The first period started before the valuation date: its stored fixing
    pays, and the strip does not refuse to project it."""
    valuation = D(2026, 3, 2)
    fixing = 0.0231
    m = euribor_market(valuation).with_fixings([(SIX, D(2026, 1, 2), fixing)])
    leg = hlx.Leg(_strip(), "receive", "EUR")
    rows = leg.cashflow_records(m).to_dict()
    assert rows["rate"][0] == fixing
    assert math.isfinite(leg.npv(m))


def test_an_unregistered_index_fixes_on_its_accrual_start():
    strip = _strip("EUR-HOUSE-6M")
    assert [c.fixing_date() for c in strip] == [c.accrual_start() for c in strip]
