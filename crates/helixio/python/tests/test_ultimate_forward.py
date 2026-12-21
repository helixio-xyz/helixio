"""Discount continuity and the terminal assumptions survive market storage."""

import math
import pickle

import pytest

import helixio as hlx


def test_terminal_discount_and_market_round_trip():
    base = hlx.curves.DiscountCurve("2026-01-01", [("2027-01-01", 0.97), ("2031-01-01", 0.85)])
    cutoff = "2028-01-01"
    tail = base.with_ultimate_forward(cutoff, -0.01, 0.04, 0.25)
    assert tail.parameter_count() == base.parameter_count() + 3
    assert tail.discount(cutoff) == base.discount(cutoff)
    assert tail.discount("2027-02-01") == base.discount("2027-02-01")
    expected = base.discount(cutoff) * math.exp(-0.04 - 0.05 * math.expm1(-0.25) / 0.25)
    assert tail.discount("2028-12-31") == pytest.approx(expected, abs=1e-14)
    market = hlx.MarketContext("2026-01-01").with_discount("USD", tail)
    back = pickle.loads(pickle.dumps(market))
    assert back.discount_factor("USD", "2080-01-01") == tail.discount("2080-01-01")
    shocked = tail.with_zero_spread(0.0001, "ACT/365.FIXED")
    assert shocked.discount("2080-01-01") < tail.discount("2080-01-01")
    with pytest.raises(ValueError, match="alpha"):
        base.with_ultimate_forward(cutoff, 0.03, 0.04, -1.0)
