"""A product reading a third projection curve, from Python.

A declaration carries further projection curves in a basket.
A CMS swap on the 6M swap index against a 3M leg whose front stub
interpolates 1M and 3M reads three projection curves; it lists all three as
market data it needs, and a market lacking one is refused naming it.
"""

import math
import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VALUATION = D(2026, 1, 2)
PILLARS = [D(2027, 1, 2), D(2045, 1, 2)]


def market(with_one_month: bool = True) -> hlx.MarketContext:
    grid = [[0.0080] * 2 for _ in range(3)]
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.024, PILLARS))
        .with_projection("EUR-EURIBOR-6M", flat_curve(VALUATION, 0.027, PILLARS))
        .with_projection("EUR-EURIBOR-3M", flat_curve(VALUATION, 0.025, PILLARS))
        .with_swaption_vols("EUR", hlx.vols.RateVolSurface([0.25, 1.0, 5.0], [1.0, 30.0], grid, "normal"))
    )
    if with_one_month:
        m = m.with_projection("EUR-EURIBOR-1M", flat_curve(VALUATION, 0.022, PILLARS))
    return m


def swap() -> hlx.Instrument:
    # Quarterly back from March, so the front stub runs two months.
    quarterly = hlx.dates.schedule(
        D(2026, 1, 6), D(2031, 3, 6), "3M", hlx.templates.get("EUR-EURIBOR-6M-IRS").calendar(), "ModFollowing"
    )
    other = hlx.Leg(
        hlx.legs.ibor_coupons(
            quarterly, [end for _, end in quarterly.periods()], "EUR", notional=1e7,
            index="EUR-EURIBOR-3M", day_count="ACT/360",
            stub_rate=("EUR-EURIBOR-1M", "EUR-EURIBOR-3M"),
        ),
        "pay",
        "EUR",
    )
    annual = hlx.dates.Schedule.from_dates([D(2027 + y, 1, 5) for y in range(6)])
    return hlx.products.cms_swap("EUR-EURIBOR-6M-IRS", "10Y", annual, "ACT/360", notional=1e7, other=other)


def test_three_projections_are_declared_and_priced():
    s = swap()
    needs = s.market_data_needs()
    projections = {v for k, v in needs if k in ("projection", "second_projection", "projection_basket")}
    assert projections == {"EUR-EURIBOR-6M", "EUR-EURIBOR-3M", "EUR-EURIBOR-1M"}
    assert ("projection_basket", "EUR-EURIBOR-1M") in needs
    assert math.isfinite(s.npv(market()))
    with pytest.raises(hlx.PricingError, match="EUR-EURIBOR-1M"):
        s.npv(market(with_one_month=False))


def test_needs_are_pairs_because_a_kind_can_repeat():
    needs = swap().market_data_needs()
    assert all(isinstance(row, tuple) and len(row) == 2 for row in needs)
    doc = hlx.Instrument.market_data_needs.__doc__
    assert "pairs" in doc and "dictionary" not in doc
    # A product whose kinds are each declared once reads as a mapping.
    kinds = [kind for kind, _ in needs]
    if len(set(kinds)) == len(kinds):
        assert dict(needs)["projection_basket"] == "EUR-EURIBOR-1M"
