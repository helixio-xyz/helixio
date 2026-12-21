"""Inflation observations use monthly prints keyed to the first of the month.

A three-month lag maps 11 May to 11 February. The index convention selects
the relevant month-start prints and interpolation weight. A published base
observation anchors the swap so the forecast leg retains its curve sensitivity.
"""

from __future__ import annotations

import datetime as dtm

import pytest

import helixio as hlx

INDEX = "EUR-HICPXT"
MATURITY = dtm.date(2025, 5, 1)
#: Month-keyed, as a price index publishes.
PRINTS = [
    (dtm.date(2024, 1, 1), 123.60),
    (dtm.date(2024, 2, 1), 124.37),
    (dtm.date(2024, 3, 1), 125.31),
    (dtm.date(2024, 4, 1), 126.05),
]


def market(valuation: dtm.date) -> hlx.MarketContext:
    discount = hlx.curves.DiscountCurve(valuation, [(dtm.date(2040, 1, 1), 0.5)])
    return (
        hlx.MarketContext(valuation)
        .with_discount("EUR", discount)
        .with_fixings([(INDEX, d, level) for d, level in PRINTS])
    )


def curve(valuation: dtm.date, scale: float) -> hlx.curves.InflationCurve:
    return hlx.curves.InflationCurve(
        valuation, [(dtm.date(y, 1, 1), 126.05 * scale) for y in range(2025, 2031)]
    )


def swap(valuation: dtm.date):
    return hlx.products.zero_coupon_inflation_swap(
        "EUR", INDEX, valuation, MATURITY, notional=1_000_000.0, fixed_rate=0.0293, lag_months=3
    )


@pytest.mark.parametrize(
    "valuation",
    [dtm.date(2024, 5, 1), dtm.date(2024, 5, 11), dtm.date(2024, 5, 31)],
    ids=["month-first", "mid-month", "month-end"],
)
def test_an_inflation_swap_is_sensitive_to_its_curve_on_any_day(valuation):
    """Doubling every level on the curve must change what the swap is worth,
    on any day of the month.

    A ratio with both ends read off the curve would cancel the scaling; the
    base end is a published print, so it does not.
    """
    m, s = market(valuation), swap(valuation)
    at_one = float(s.npv(m.with_inflation_curve(INDEX, curve(valuation, 1.0))))
    at_two = float(s.npv(m.with_inflation_curve(INDEX, curve(valuation, 2.0))))
    assert at_one != at_two, (
        f"from {valuation} the swap's value does not depend on the inflation "
        "curve at all — its base is being projected rather than read from the "
        "published prints"
    )


def test_the_base_is_the_published_print_not_the_curve():
    """A curve that disagrees wildly with the prints cannot move the base.

    The base observation is historical: it is published, and the curve has no
    business supplying it. Two curves that differ enormously must still give
    the same answer *if* the only thing they could change is the base — which
    is what pinning the terminal by a print tests.
    """
    trade = dtm.date(2024, 5, 11)
    # Publish the terminal observation's months too, and value the swap after
    # they printed, so every observation the swap makes is historical and the
    # curve is reachable but unnecessary. A market only sees the prints dated
    # on or before its own date.
    valuation = dtm.date(2025, 3, 15)
    published = PRINTS + [
        (dtm.date(2025, 2, 1), 130.00),
        (dtm.date(2025, 3, 1), 130.50),
    ]
    discount = hlx.curves.DiscountCurve(valuation, [(dtm.date(2040, 1, 1), 0.5)])
    m = (
        hlx.MarketContext(valuation)
        .with_discount("EUR", discount)
        .with_fixings([(INDEX, d, level) for d, level in published])
    )
    s = swap(trade)
    values = {
        float(s.npv(m.with_inflation_curve(INDEX, curve(valuation, scale))))
        for scale in (1.0, 5.0)
    }
    assert len(values) == 1, (
        "the swap moved with the curve although every observation it makes is "
        "published — a print is not being preferred to the projection"
    )


def test_the_month_first_case_is_unchanged():
    """Pin the swap value for a base observation on the first of the month."""
    valuation = dtm.date(2024, 5, 1)
    value = float(
        swap(valuation).npv(market(valuation).with_inflation_curve(INDEX, curve(valuation, 1.0)))
    )
    assert value == pytest.approx(-15109.01, abs=0.01)
