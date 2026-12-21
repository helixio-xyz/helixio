"""A linker paid on a business-day calendar, from Python.

The seam rolls the date each flow is paid and
discounted on and leaves the index observation where it was, at the accrual
end. Both halves are asserted here: that the calendar reaches the core at all,
and that it does not move the amounts on the way.

The flow-level proof is in Rust (`tests/inflation_linked_bond.rs`), which can
read the accrual end and the payment date apart. What this file adds is that
the Python constructor is wired to it — a keyword accepted and dropped would
pass every test on the other side.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
VALUATION = D(2026, 7, 1)
ISSUE = D(2026, 1, 15)
MATURITY = D(2036, 1, 15)
INDEX = "USCPI"
BASE = 250.0


def inflation() -> hlx.curves.InflationCurve:
    return hlx.curves.InflationCurve(
        VALUATION,
        [(D(2026 + i, 1, 1), BASE * 1.02 ** (i - 0.5)) for i in range(14)],
    )


def linker(**kwargs) -> hlx.Instrument:
    return hlx.products.inflation_linked_bond(
        "USD", INDEX, base_index=BASE, real_coupon=0.01875, lag_months=3, frequency="SemiAnnual", day_count="ACT/ACT.ICMA",
        face=100.0, issue=ISSUE, maturity=MATURITY, **kwargs,
    )


def market(discount_rate: float) -> hlx.MarketContext:
    horizon = D(2040, 1, 1)
    factor = math.exp(-discount_rate * (horizon - VALUATION).days / 365.0)
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", hlx.curves.DiscountCurve(VALUATION, [(horizon, factor)]))
        .with_inflation_curve(INDEX, inflation())
    )


@pytest.fixture(scope="module")
def rolled() -> hlx.Instrument:
    return linker(payment_calendar=hlx.Calendar("TARGET"), payment_convention="following")


def test_the_calendar_reaches_the_core(rolled):
    """Not a no-op: under a curve that discounts, paying later is worth less.

    Without this the test below would pass on a keyword that was accepted and
    thrown away.
    """
    on = market(0.04)
    assert rolled.npv(on) < linker().npv(on)


def test_the_roll_does_not_re_observe_the_index(rolled):
    """With `DF ≡ 1` a later payment cannot move the value by itself, so an
    equal NPV is the observation having stayed at the accrual end."""
    flat = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", hlx.curves.DiscountCurve(VALUATION, [(D(2040, 1, 1), 1.0)]))
        .with_inflation_curve(INDEX, inflation())
    )
    assert rolled.npv(flat) == linker().npv(flat)


def test_an_unknown_convention_is_refused():
    with pytest.raises(ValueError):
        linker(payment_calendar=hlx.Calendar("TARGET"), payment_convention="sideways")
