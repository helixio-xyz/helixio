"""A callable bond paid on a business-day calendar, from Python.

A bond maturing on a non-business day pays on the next one,
which is *after* its maturity — and the lattice grid keeps only the anchors
inside its horizon, so the horizon has to reach the rolled payment rather than
stop at the maturity.

The flow-level proof is in Rust (`tests/callable_lattice.rs`). What this adds
is that the bond values through the Python surface.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
VALUATION = D(2026, 3, 16)
ISSUE = D(2020, 5, 26)
#: A Saturday, so a following-convention calendar pays on the Monday after.
MATURITY = D(2040, 5, 26)
CALL = D(2035, 5, 28)
PRICE = 98.08


def market() -> hlx.MarketContext:
    horizon = D(2046, 1, 1)
    factor = math.exp(-0.015 * (horizon - VALUATION).days / 365.0)
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", hlx.curves.DiscountCurve(VALUATION, [(horizon, factor)]))
        .with_hull_white("USD", 0.1, 0.01)
    )


def bullet(calendar: str | None) -> hlx.products.FixedRateBond:
    bond = hlx.products.fixed_rate_bond(
        "USD", ISSUE, MATURITY, coupon=0.02, frequency="Annual", day_count="30/360", face=1_000_000.0
    )
    return bond.with_payment_calendar(hlx.Calendar(calendar), "following") if calendar else bond


@pytest.fixture(scope="module")
def rolled() -> hlx.products.FixedRateBond:
    bond = bullet("USNY.GOVBOND")
    assert bond.payment_date(MATURITY) > MATURITY, (
        "the final payment did not roll, so these tests would prove nothing"
    )
    return bond


def test_the_roll_is_not_free(rolled):
    """Paying the final flow later is worth less, so the calendar reaches the
    lattice rather than being accepted and ignored."""
    on = market()
    plain = hlx.products.callable_bond(bullet(None), [{"date": CALL, "price": 100.0, "kind": "call"}])
    late = hlx.products.callable_bond(rolled, [{"date": CALL, "price": 100.0, "kind": "call"}])
    assert late.npv(on) < plain.npv(on)


def test_the_oas_reprices_the_quote(rolled):
    """The spread that comes back is the one that reproduces the price."""
    callable_ = hlx.products.callable_bond(rolled, [{"date": CALL, "price": 100.0, "kind": "call"}])
    on = market()
    oas = hlx.bonds.callable_oas(callable_, on, PRICE)
    assert abs(hlx.bonds.clean_price_at_oas(callable_, on, oas) - PRICE) < 1e-7
