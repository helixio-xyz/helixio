"""CMS coupons in a leg, from Python.

A CMS coupon lives in a leg. A strip of CMS coupons against a
fixed leg, booked through `swap_from_legs`, is the CMS swap on the same
terms; a collar reaches it as it reaches an IBOR coupon; a market without
swaption vols refuses it by name.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VALUATION = D(2026, 1, 2)
TEMPLATE, TENOR = "EUR-EURIBOR-6M-IRS", "10Y"


def market(with_vols: bool = True) -> hlx.MarketContext:
    pillars = [D(2027, 1, 2), D(2045, 1, 2)]
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.024, pillars))
        .with_projection("EUR-EURIBOR-6M", flat_curve(VALUATION, 0.027, pillars))
    )
    if not with_vols:
        return m
    grid = [[0.0080] * 2 for _ in range(3)]
    return m.with_swaption_vols("EUR", hlx.vols.RateVolSurface([0.25, 1.0, 5.0], [1.0, 30.0], grid, "normal"))


SCHEDULE = hlx.dates.Schedule.from_dates([D(2027 + y, 1, 5) for y in range(6)])
ENDS = [end for _, end in SCHEDULE.periods()]


def fixed() -> hlx.Leg:
    strip = hlx.legs.fixed_rate_coupons(SCHEDULE, ENDS, "EUR", notional=1e7, fixed_rate=0.03, day_count="30/360")
    return hlx.Leg(strip, "pay", "EUR")


def cms(**payoff) -> hlx.Leg:
    strip = hlx.legs.cms_coupons(SCHEDULE, ENDS, TEMPLATE, TENOR, notional=1e7, day_count="ACT/360")
    leg = hlx.Leg(strip, "receive", "EUR")
    return leg.with_collar(**payoff) if payoff else leg


def cms_swap(**payoff) -> hlx.Instrument:
    return hlx.products.cms_swap(TEMPLATE, TENOR, SCHEDULE, "ACT/360", notional=1e7, other=fixed(), **payoff)


@pytest.mark.parametrize("payoff", [{}, {"cap": 0.031, "floor": 0.02}])
def test_a_swap_from_legs_is_the_cms_swap(payoff):
    m = market()
    legs = hlx.products.swap_from_legs(fixed(), cms(**payoff))
    assert legs.npv(m) == pytest.approx(cms_swap(**payoff).npv(m), abs=1e-3)


def test_a_cms_leg_declares_the_swaption_vols_and_lists_its_coupons():
    legs = hlx.products.swap_from_legs(fixed(), cms())
    with pytest.raises(hlx.PricingError, match="swaption"):
        legs.npv(market(with_vols=False))
    kinds = cms().cashflow_records(market())["kind"]
    assert set(kinds) == {"Cms"}
