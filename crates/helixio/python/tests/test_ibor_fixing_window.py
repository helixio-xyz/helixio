"""An IBOR coupon can fix on its index's own window rather than its accrual.

A coupon on a US schedule whose accrual starts on 1 May 2023 fixes, under
EURIBOR, on TARGET: 1 May is Labour Day, so the index's rate runs from 2 May.
A composed coupon that projects over its accrual period instead reads such a
coupon about 1e-5 away. The window changes where the forward is read and over
what year fraction; the amount accrues over the accrual period.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
TODAY = D(2023, 1, 2)
START, END = D(2023, 5, 1), D(2023, 7, 31)


def _market():
    pillars = [(D(2024, 1, 2), 0.97), (D(2026, 1, 2), 0.90)]
    curve = hlx.curves.DiscountCurve(TODAY, pillars)
    return (
        hlx.MarketContext(TODAY)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
    ), curve


def _coupon(window=None):
    return hlx.legs.ibor_coupon(
        "EUR", START, END, END, notional=1_000_000.0, index="EUR-EURIBOR-3M", day_count="ACT/360",
        fixing_window=window,
    )


def _value(coupon):
    market, _ = _market()
    return hlx.Leg([coupon], "receive", "EUR").npv(market)


def test_a_window_moves_the_forward_but_not_the_accrual():
    _, curve = _market()
    window = (D(2023, 5, 2), END)
    forward = (curve.discount(window[0]) / curve.discount(window[1]) - 1) / (90 / 360)
    expected = 1_000_000.0 * forward * (91 / 360) * curve.discount(END)
    assert math.isclose(_value(_coupon(window)), expected, rel_tol=1e-13)
    assert _value(_coupon(window)) != _value(_coupon())


def test_the_accrual_period_as_a_window_is_no_window():
    assert _value(_coupon((START, END))) == _value(_coupon())


def test_a_window_must_run_forward():
    with pytest.raises(ValueError, match="must end after it starts"):
        _coupon((END, START))


def test_a_window_needs_an_index_that_says_its_day_count():
    with pytest.raises(ValueError, match="registered IBOR index"):
        hlx.legs.ibor_coupon(
            "EUR", START, END, END, notional=1.0, index="EUR-ESTR", day_count="ACT/360",
            fixing_window=(START, END),
        )


def test_the_index_states_its_own_value_dates():
    """`"value_dates"` is the window derived from the index: 1 May is a
    TARGET holiday, so the rate runs from 2 May; 31 July is a business day."""
    assert _value(_coupon("value_dates")) == _value(_coupon((D(2023, 5, 2), END)))
    with pytest.raises(ValueError, match="value_dates"):
        _coupon("accrual")


def test_the_index_states_its_own_tenor():
    """`"index_tenor"` is the indexed coupon's window: from 2 May, the value date,
    three months of EURIBOR under Modified Following, to 2 August — past the
    accrual end of 31 July."""
    assert _value(_coupon("index_tenor")) == _value(_coupon((D(2023, 5, 2), D(2023, 8, 2))))
    with pytest.raises(ValueError, match="index_tenor"):
        _coupon("accrual")
